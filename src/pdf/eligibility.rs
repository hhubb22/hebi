//! Point-in-time eligibility for an annotation update. Never writes the source.
use super::{Bootstrap, Cancellation, Cursor, Error, Logical, ObjectRef, Physical, ReadError};
use super::{XrefSource, pages, read_exact, stream};
use crate::access::{AccessLease, Operation};
use crate::locator::Identity;
use crate::session::{InstanceId, Session, State};
use sha2::{Digest, Sha256};

/// Evidence from a trusted host for this exact snapshot, never a PDF claim.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SignatureStatus {
    #[default]
    Unknown,
    Signed,
    VerifiedUnsigned,
}

/// The host binds the opening session to the pinned source. Capture the
/// baseline at edit time and obtain the current identity under the storage
/// lock. Both revisions must use the reader's full sha256 digest format.
#[derive(Clone, Copy)]
pub struct WritebackRequest<'a> {
    pub lease: &'a AccessLease,
    pub session: &'a Session,
    pub now: &'a dyn Fn() -> u64,
    pub opening_instance: InstanceId,
    pub baseline: &'a Identity,
    pub current: &'a Identity,
    pub startxref: Logical,
    pub signatures: SignatureStatus,
    /// Zero-based index and the page reference captured with the annotation.
    pub page: (usize, ObjectRef),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WritebackDenied {
    Permission,
    Encrypted,
    Recovered,
    Identity,
    Revision,
    Signature,
    UnverifiedRevision,
    Object,
    Cancelled,
    Limit,
    Read,
}

impl From<Error> for WritebackDenied {
    fn from(error: Error) -> Self {
        match error {
            Error::Read(ReadError::Cancelled) => Self::Cancelled,
            Error::Read(ReadError::SourceChanged | ReadError::Unpinned) => Self::Revision,
            Error::Limit | Error::Read(ReadError::TooLarge) => Self::Limit,
            Error::Read(_) => Self::Read,
            _ => Self::Object,
        }
    }
}

type Check = Result<(), WritebackDenied>;

impl WritebackRequest<'_> {
    fn authorize(self, cancel: &Cancellation) -> Check {
        cancel.check().map_err(|_| WritebackDenied::Cancelled)?;
        let now = (self.now)();
        if self.session.state() != State::Ready
            || self.session.instance() != Some(self.opening_instance)
            || [
                Operation::Read,
                Operation::Annotate,
                Operation::ModifyOriginal,
            ]
            .into_iter()
            .any(|op| self.lease.check(self.session, now, op).is_err())
        {
            return Err(WritebackDenied::Permission);
        }
        Ok(())
    }
}

impl Bootstrap<'_> {
    /// Check a proposed annotation update, independently of opening or rendering.
    /// None means no modification grant and never performs I/O. With a grant,
    /// the digest and object audit require a snapshot no larger than one section
    /// window. Recheck at the actual commit point. Success is not a capability.
    pub fn check_writeback(
        &self,
        request: Option<WritebackRequest<'_>>,
        cancel: &Cancellation,
    ) -> Check {
        use WritebackDenied::*;
        if self.recovery().is_some() {
            return Err(Recovered);
        }
        if self.encrypted() {
            return Err(Encrypted);
        }
        let request = request.ok_or(Permission)?;
        request.authorize(cancel)?;
        if request.baseline.document_id.is_empty()
            || request.baseline.document_id != request.current.document_id
        {
            return Err(Identity);
        }
        let crate::locator::Revision::Stable(digest) = &request.baseline.revision else {
            return Err(Revision);
        };
        if request.baseline.revision != request.current.revision
            || request.startxref != self.declared_startxref()
            || !digest
                .strip_prefix("sha256:")
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Revision);
        }
        if request.signatures != SignatureStatus::VerifiedUnsigned {
            return Err(Signature);
        }
        if self.revision_sources() != [XrefSource::Table] {
            return Err(UnverifiedRevision);
        }
        let size = self.source.size();
        if size > self.limits.section_bytes as u64 {
            return Err(Limit);
        }
        let offsets = self.check_complete_table()?;
        request.authorize(cancel)?;
        let bytes = read_exact(self.source, 0..size, cancel)?;
        if *digest != format!("sha256:{:x}", Sha256::digest(&bytes)) {
            return Err(Revision);
        }
        let mut cursor = Cursor(&bytes[self.header.0 as usize..]);
        for (offset, id) in offsets {
            cancel.check().map_err(|_| Cancelled)?;
            cursor.skip();
            if size - cursor.0.len() as u64 != offset {
                return Err(Object);
            }
            let (object, rest) = pages::direct_partial(cursor.0, id, Physical(offset), true)
                .map_err(|e| e.into_error())?;
            cursor.0 = rest;
            match object {
                pages::Object::Value(value) if value.starts_with(b"<<") => {
                    let dict = Cursor(&value).dict()?;
                    // Reject form and signature indicators even when the host
                    // reported an unsigned file. No cryptographic validation here.
                    if dict.get(b"/AcroForm").is_some()
                        || dict.get(b"/Perms").is_some()
                        || dict.get(b"/ByteRange").is_some()
                        || dict.get(b"/FT") == Some(b"/Sig")
                        || matches!(dict.get(b"/Type"), Some(b"/Sig" | b"/DocTimeStamp"))
                    {
                        return Err(Signature);
                    }
                }
                pages::Object::Value(_) => {}
                pages::Object::Stream { dictionary, .. } => {
                    let len = Cursor(&dictionary).dict()?.number(b"/Length")?;
                    let (_, rest) = stream::payload(rest, len.try_into().map_err(|_| Limit)?)?;
                    cursor.0 = rest;
                }
            }
        }
        cursor.skip();
        if size - cursor.0.len() as u64 != self.physical(request.startxref)?.0 {
            return Err(UnverifiedRevision);
        }
        request.authorize(cancel)?;
        let (index, expected) = request.page;
        if self.page_tree(cancel)?.page(index, cancel)?.reference != expected {
            return Err(Object);
        }
        request.authorize(cancel)
    }
}
