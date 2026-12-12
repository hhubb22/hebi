//! Authorized PDF 2.0 reading. Only the checked worker sees a readable
//! bootstrap. The host binds the effect's source handle to the pinned source.
mod crypto;

use super::{
    Bootstrap, Cancellation, Cursor, Dict, Entry, Error, ObjectRef, ReadError, Result,
    pages::{self, Object},
    text::string_bytes,
};
use crate::{
    access::{AccessError, AccessLease, Grant, Operation, Policy, Protected, Provider, Reply},
    session::{Effect, Event, InstanceId, Output, Session},
};
pub(super) use crypto::FileKey;

type Access<T> = std::result::Result<T, AccessError>;

impl From<Error> for AccessError {
    fn from(error: Error) -> Self {
        match error {
            Error::Limit => Self::OverBudget,
            Error::Unsupported => Self::UnsupportedScheme,
            Error::Read(ReadError::SourceChanged | ReadError::Cancelled | ReadError::Unpinned) => {
                Self::Stale
            }
            _ => Self::Corrupt,
        }
    }
}

/// Borrow the credential for one request only. Never infer a more privileged role.
#[derive(Clone, Copy)]
pub enum Credential<'a> {
    User(&'a str),
    Owner(&'a str),
}

pub(super) enum Security {
    Plain,
    Locked(Option<ObjectRef>),
    Licensed(ObjectRef, FileKey),
}

impl Security {
    pub(super) fn key(&self) -> Result<Option<&FileKey>> {
        match self {
            Self::Plain => Ok(None),
            Self::Locked(_) => Err(Error::Encrypted),
            Self::Licensed(_, key) => Ok(Some(key)),
        }
    }
}

pub struct Pending<'s> {
    reply: Reply,
    pdf: Bootstrap<'s>,
}

pub struct LicensedPdf<'s> {
    lease: AccessLease,
    pdf: Bootstrap<'s>,
}

impl<'s> Pending<'s> {
    /// Serialize the response with expiry, cancellation and all other events.
    pub fn complete<E>(
        self,
        now: u64,
        policy: Policy,
        dispatch: impl FnOnce(Event) -> std::result::Result<Output, E>,
    ) -> std::result::Result<(Output, Access<LicensedPdf<'s>>), E> {
        let (output, lease) = self.reply.complete(now, policy, dispatch)?;
        Ok((
            output,
            lease.map(|lease| LicensedPdf {
                lease,
                pdf: self.pdf,
            }),
        ))
    }
}

impl LicensedPdf<'_> {
    pub fn lease(&self) -> &AccessLease {
        &self.lease
    }

    /// The trusted worker may compute an owned result, never commit it here.
    /// Deliver only via the current lease at the actual destination.
    pub fn decode<T>(
        &self,
        session: &Session,
        now: u64,
        worker: impl FnOnce(&Bootstrap<'_>) -> T,
    ) -> Access<Protected<T>> {
        self.lease.decode(session, now, || worker(&self.pdf))
    }

    /// Drop the document key and give the host the event that invalidates jobs.
    #[must_use]
    pub fn revoke(mut self) -> Event {
        self.lease.revoke()
    }
}

struct Standard<'a, 's> {
    pdf: &'a mut Bootstrap<'s>,
    host: &'a mut dyn Provider,
    credential: Credential<'a>,
    cancel: &'a Cancellation,
}

impl<'s> Bootstrap<'s> {
    /// Consume a locked probe during RequestGrant. A retry needs a fresh probe
    /// of the same snapshot, never the previous generation's decoded content.
    pub fn request_access(
        mut self,
        effect: Effect,
        host: &mut dyn Provider,
        credential: Credential<'_>,
        cancel: &Cancellation,
    ) -> Access<Pending<'s>> {
        let reply = Reply::request(
            effect,
            &mut Standard {
                pdf: &mut self,
                host,
                credential,
                cancel,
            },
        )?;
        Ok(Pending { reply, pdf: self })
    }
}

impl Provider for Standard<'_, '_> {
    fn authorize(&mut self, instance: InstanceId, source: u64) -> Access<Grant> {
        let Security::Locked(Some(id)) = self.pdf.security else {
            return Err(AccessError::UnsupportedScheme);
        };
        if self.pdf.header_version() != (2, 0) || self.pdf.revisions().len() != 1 {
            return Err(AccessError::UnsupportedScheme);
        }
        let mut grant = self.host.authorize(instance, source)?;
        if !grant.permissions.contains(&Operation::Read) {
            return Err(AccessError::Denied);
        }
        let Some(Entry::Direct { offset, generation }) = self.pdf.entry(id.0) else {
            return Err(AccessError::Corrupt);
        };
        if generation != id.1 {
            return Err(AccessError::Corrupt);
        }
        let bytes = self.pdf.window(offset, self.cancel)?;
        let Object::Value(value) = pages::direct(
            &bytes,
            id,
            offset,
            offset.0 + bytes.len() as u64 == self.pdf.source.size(),
        )?
        else {
            return Err(AccessError::Corrupt);
        };
        let dict = Cursor(&value).dict()?;
        let permissions = profile(&dict)?;
        let key = crypto::authenticate(&dict, self.credential, permissions, self.cancel)?;
        let owner = matches!(self.credential, Credential::Owner(_));
        grant.permissions.retain(|op| match op {
            Operation::Read => true,
            Operation::Copy | Operation::Index | Operation::Ocr | Operation::Export => {
                owner || permissions & 0x10 != 0
            }
            Operation::Annotate => owner || permissions & 0x20 != 0,
            Operation::Script | Operation::ModifyOriginal => false,
        });
        self.pdf.security = Security::Licensed(id, key);
        Ok(grant)
    }
}

fn profile(dict: &Dict<'_>) -> Result<i32> {
    if dict.get(b"/Filter") != Some(b"/Standard")
        || dict.get(b"/SubFilter").is_some()
        || dict.number(b"/V")? != 5
        || dict.number(b"/R")? != 6
        || dict.number(b"/Length")? != 256
        || dict.get(b"/StmF") != Some(b"/StdCF")
        || dict.get(b"/StrF") != Some(b"/StdCF")
        || dict.get(b"/EFF").is_some()
        || dict.get(b"/EncryptMetadata").is_some_and(|s| s != b"true")
    {
        return Err(Error::Unsupported);
    }
    let filters = Cursor(dict.get(b"/CF").ok_or(Error::Invalid)?).dict()?;
    let filter = Cursor(filters.get(b"/StdCF").ok_or(Error::Invalid)?).dict()?;
    if filter.get(b"/CFM") != Some(b"/AESV3")
        || filter.number(b"/Length")? != 32
        || filter.get(b"/AuthEvent").is_some_and(|s| s != b"/DocOpen")
    {
        return Err(Error::Unsupported);
    }
    let p = std::str::from_utf8(dict.get(b"/P").ok_or(Error::Invalid)?)
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .ok_or(Error::Invalid)?;
    if (p as u32) & 0xffff_f0c3 != 0xffff_f0c0 {
        return Err(Error::Invalid);
    }
    Ok(p)
}

impl FileKey {
    // Only direct objects need string processing. Strings in an object stream
    // were already decrypted with their container. Re-encode as hex so binary
    // plaintext cannot introduce PDF delimiters into the surrounding syntax.
    pub(super) fn strings(
        &self,
        object: &mut Object,
        limit: usize,
        cancel: &Cancellation,
    ) -> Result<()> {
        let value = match object {
            Object::Value(v) => v,
            Object::Stream { dictionary, .. } => dictionary,
        };
        let mut input = Cursor(value);
        let mut out = Vec::new();
        let mut start = 0;
        while !input.0.is_empty() {
            cancel.check()?;
            let token = input.token()?;
            match token {
                b"/Sig" | b"/ByteRange" | b"/XRef" | b"/Crypt" => return Err(Error::Unsupported),
                b"<<" => continue,
                [b'(' | b'<', ..] => (),
                _ => continue,
            }
            let end = value.len() - input.0.len();
            let clear = self.decrypt(&string_bytes(token)?)?;
            let prefix = &value[start..end - token.len()];
            if out
                .len()
                .saturating_add(prefix.len())
                .saturating_add(2 + 2 * clear.len())
                > limit
            {
                return Err(Error::Limit);
            }
            out.extend_from_slice(prefix);
            out.push(b'<');
            for &byte in clear.iter() {
                const HEX: &[u8] = b"0123456789abcdef";
                out.extend([HEX[(byte >> 4) as usize], HEX[(byte & 15) as usize]]);
            }
            out.push(b'>');
            start = end;
        }
        if start != 0 {
            if out.len() + (value.len() - start) > limit {
                return Err(Error::Limit);
            }
            out.extend_from_slice(&value[start..]);
            *value = out;
        }
        Ok(())
    }
}
