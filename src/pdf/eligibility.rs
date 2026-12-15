//! Point-in-time eligibility for an annotation update. Never writes the source.
use super::{
    Bootstrap, Cancellation, Cursor, Dict, Error, Logical, ObjectRef, Physical, ReadError,
};
use super::{XrefSource, pages, read_exact, stream};
use crate::access::{AccessLease, Operation};
use crate::locator::Identity;
use crate::session::{InstanceId, Session, State};
use sha2::{Digest, Sha256};
use std::borrow::Cow;

const MAX_SCAN_DEPTH: u8 = 32;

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
                pages::Object::Value(value) => {
                    scan_value_for_signature(&value, 0, cancel)?;
                }
                pages::Object::Stream { dictionary, .. } => {
                    let dict = scan_dict_for_signature(&dictionary, 0, cancel)?;
                    let len = dict.number(b"/Length")?;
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

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_name(raw: &[u8]) -> Result<Cow<'_, [u8]>, Error> {
    if !raw.starts_with(b"/") || !raw.contains(&b'#') {
        return Ok(Cow::Borrowed(raw));
    }
    let mut out = Vec::with_capacity(raw.len());
    out.push(b'/');
    let mut i = 1;
    while i < raw.len() {
        if raw[i] == b'#' {
            let hi = raw
                .get(i + 1)
                .copied()
                .and_then(hex_nibble)
                .ok_or(Error::Invalid)?;
            let lo = raw
                .get(i + 2)
                .copied()
                .and_then(hex_nibble)
                .ok_or(Error::Invalid)?;
            let byte = (hi << 4) | lo;
            if byte == 0 {
                return Err(Error::Invalid);
            }
            out.push(byte);
            i += 3;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    Ok(Cow::Owned(out))
}

fn scan_dict_for_signature<'a>(
    bytes: &'a [u8],
    depth: u8,
    cancel: &Cancellation,
) -> Result<Dict<'a>, WritebackDenied> {
    cancel.check().map_err(|_| WritebackDenied::Cancelled)?;
    if depth >= MAX_SCAN_DEPTH {
        return Err(WritebackDenied::Limit);
    }
    let dict = Cursor(bytes).dict()?;
    // Reject form, LTV, and signature indicators even when the host
    // reported an unsigned file. No cryptographic validation here.
    if dict.get(b"/AcroForm").is_some()
        || dict.get(b"/Perms").is_some()
        || dict.get(b"/DSS").is_some()
        || dict.get(b"/ByteRange").is_some()
        || dict.get(b"/FT").map(decode_name).transpose()?.as_deref() == Some(b"/Sig")
        || matches!(
            dict.get(b"/Type").map(decode_name).transpose()?.as_deref(),
            Some(b"/Sig" | b"/DocTimeStamp")
        )
    {
        return Err(WritebackDenied::Signature);
    }
    for value in dict.values() {
        scan_value_for_signature(value, depth + 1, cancel)?;
    }
    Ok(dict)
}

fn scan_value_for_signature(bytes: &[u8], depth: u8, cancel: &Cancellation) -> Check {
    cancel.check().map_err(|_| WritebackDenied::Cancelled)?;
    if depth >= MAX_SCAN_DEPTH {
        return Err(WritebackDenied::Limit);
    }
    let mut cursor = Cursor(bytes);
    cursor.skip();
    if cursor.0.starts_with(b"<<") {
        scan_dict_for_signature(cursor.0, depth, cancel)?;
    } else if cursor.0.starts_with(b"[") {
        cursor.expect(b"[")?;
        loop {
            cancel.check().map_err(|_| WritebackDenied::Cancelled)?;
            cursor.skip();
            if cursor.consume(b"]") {
                break;
            }
            let elem = cursor.value(depth + 1)?;
            scan_value_for_signature(elem, depth + 1, cancel)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_name_handles_plain_and_hex_escaped_names() {
        assert_eq!(decode_name(b"/Sig").unwrap().as_ref(), b"/Sig");
        assert_eq!(decode_name(b"/#53ig").unwrap().as_ref(), b"/Sig");
        assert_eq!(
            decode_name(b"/#44oc#54imeStamp").unwrap().as_ref(),
            b"/DocTimeStamp"
        );
        assert_eq!(decode_name(b"/#5").unwrap_err(), Error::Invalid);
        assert_eq!(decode_name(b"/#ZZ").unwrap_err(), Error::Invalid);
        assert_eq!(decode_name(b"/#00").unwrap_err(), Error::Invalid);
    }

    #[test]
    fn scan_value_enforces_depth_limit_and_cancellation() {
        let cancel = Cancellation::default();
        let deep = format!("{}1{}", "[".repeat(33), "]".repeat(33));
        assert_eq!(
            scan_value_for_signature(deep.as_bytes(), 0, &cancel),
            Err(WritebackDenied::Limit)
        );
        assert_eq!(
            scan_value_for_signature(b"<<>>", MAX_SCAN_DEPTH, &cancel),
            Err(WritebackDenied::Limit)
        );
        cancel.cancel();
        assert_eq!(
            scan_value_for_signature(b"[1 2 3]", 0, &cancel),
            Err(WritebackDenied::Cancelled)
        );
    }
}
