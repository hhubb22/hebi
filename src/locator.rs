//! Persistent content coordinates, independent of views and layout.
//!
//! V1 is the ASCII magic HLOC, a little-endian u16 version, then one UTF-8
//! JSON value. Treat the record as bytes in JS (offsets may exceed 2^53).
//! Hosts supply only permission-cleared context and protect stored records.

use crate::pdf::ObjectRef;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};

const MAGIC: &[u8; 4] = b"HLOC";
const VERSION: u16 = 1;
pub const MAX_BYTES: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Revision {
    /// A trusted storage version or verified content digest.
    Stable(String),
    /// Scoped to an open snapshot. Equality alone never proves identity on reopen.
    Temporary(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub document_id: String,
    pub revision: Revision,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    pub prefix: String,
    pub quote: String,
    pub suffix: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    Utf8Byte,
    Utf16CodeUnit,
    UnicodeScalar,
    ChildIndex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bias {
    Before,
    After,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpubPoint {
    /// Zero-based spine position including non-linear items.
    pub occurrence: u32,
    pub resource: String,
    /// Zero-based source child indices from the document element.
    pub node_path: Vec<u32>,
    pub offset: u64,
    pub unit: Unit,
    pub bias: Bias,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    Page,
    Form(ObjectRef),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfPoint {
    /// Page object number and generation. Never a display-page index.
    pub page: ObjectRef,
    /// Native destination syntax, including non-UTF8 bytes.
    pub destination: Option<Vec<u8>>,
    /// Original vertex order in default user space, before crop or rotation.
    pub quads: Vec<[[f64; 2]; 4]>,
    pub structure: Option<ObjectRef>,
    pub mcid: Option<(Scope, u32)>,
    /// Content stream and zero-based glyph index.
    pub glyph: Option<(ObjectRef, u32)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Anchor {
    Epub {
        /// Preserve the complete native CFI, including escapes and assertions.
        cfi: String,
        start: EpubPoint,
        end: Option<EpubPoint>,
    },
    Pdf {
        start: PdfPoint,
        end: Option<PdfPoint>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locator {
    pub identity: Identity,
    pub anchor: Anchor,
    pub context: Option<Context>,
}

#[derive(Debug, PartialEq)]
pub enum Record<'a> {
    V1(Box<Locator>),
    /// Preserve the entire original record, including its envelope.
    Unknown {
        version: u16,
        bytes: &'a [u8],
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    TooLarge,
}

#[derive(Debug, PartialEq)]
pub enum Resolution<'a> {
    Exact(&'a Anchor),
    Relocated(&'a Anchor),
    Ambiguous,
    Missing,
}

impl Identity {
    fn valid(&self) -> bool {
        let (Revision::Stable(token) | Revision::Temporary(token)) = &self.revision;
        !self.document_id.is_empty() && !token.is_empty()
    }
}

impl EpubPoint {
    fn valid(&self) -> bool {
        crate::epub::is_valid_relative_path(&self.resource)
    }
}

impl PdfPoint {
    pub fn page(page: ObjectRef) -> Self {
        Self {
            page,
            destination: None,
            quads: Vec::new(),
            structure: None,
            mcid: None,
            glyph: None,
        }
    }

    fn valid(&self) -> bool {
        self.page.0 != 0
            && self.structure.is_none_or(|id| id.0 != 0)
            && self.glyph.is_none_or(|(id, _)| id.0 != 0)
            && !matches!(self.mcid, Some((Scope::Form((0, _)), _)))
            && self.quads.iter().flatten().flatten().all(|v| v.is_finite())
    }
}

impl Anchor {
    pub fn pdf_page(page: ObjectRef) -> Self {
        Self::Pdf {
            start: PdfPoint::page(page),
            end: None,
        }
    }

    // A quote must never convert a range into a point, or swap formats.
    fn compatible(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Epub { end: a, .. }, Self::Epub { end: b, .. }) => a.is_some() == b.is_some(),
            (Self::Pdf { end: a, .. }, Self::Pdf { end: b, .. }) => a.is_some() == b.is_some(),
            _ => false,
        }
    }
}

impl Locator {
    // Structural checks only. The format backend verifies native references.
    fn valid(&self) -> bool {
        self.identity.valid()
            && self
                .context
                .as_ref()
                .is_none_or(|ctx| !ctx.quote.is_empty())
            && match &self.anchor {
                Anchor::Epub { cfi, start, end } => {
                    !cfi.is_empty() && start.valid() && end.as_ref().is_none_or(EpubPoint::valid)
                }
                Anchor::Pdf { start, end } => {
                    start.valid() && end.as_ref().is_none_or(PdfPoint::valid)
                }
            }
    }

    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        if !self.valid() {
            return Err(Error::Invalid);
        }
        let mut wire = Wire(MAGIC.to_vec());
        wire.0.extend_from_slice(&VERSION.to_le_bytes());
        serde_json::to_writer(&mut wire, self).map_err(|_| Error::TooLarge)?;
        Ok(wire.0)
    }

    pub fn decode(bytes: &[u8]) -> Result<Record<'_>, Error> {
        if bytes.len() > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        let Some([lo, hi, body @ ..]) = bytes.strip_prefix(MAGIC) else {
            return Err(Error::Invalid);
        };
        let version = u16::from_le_bytes([*lo, *hi]);
        if version != VERSION {
            return Ok(Record::Unknown { version, bytes });
        }
        let locator: Self = serde_json::from_slice(body).map_err(|_| Error::Invalid)?;
        if !locator.valid() {
            return Err(Error::Invalid);
        }
        Ok(Record::V1(Box::new(locator)))
    }

    /// Candidates must be verified by the current format backend against the
    /// target snapshot. Never pass unverified saved records as candidates.
    /// A unique context match may relocate across revisions. Multiple distinct
    /// matches remain ambiguous unless the original stable anchor is verified.
    pub fn resolve<'a>(
        &self,
        target: &Identity,
        candidates: impl IntoIterator<Item = &'a Locator>,
    ) -> Resolution<'a> {
        use Resolution::*;
        if !self.valid() || !target.valid() || self.identity.document_id != target.document_id {
            return Missing;
        }
        let same = self.identity == *target && matches!(target.revision, Revision::Stable(_));
        let mut result = Missing;
        for current in candidates {
            if current.identity != *target
                || !current.valid()
                || !self.anchor.compatible(&current.anchor)
            {
                continue;
            }
            if same && self.anchor == current.anchor {
                return Exact(&current.anchor);
            }
            if self.context.is_some() && self.context == current.context {
                result = match result {
                    Missing => Relocated(&current.anchor),
                    Relocated(previous) if *previous == current.anchor => result,
                    _ => Ambiguous,
                };
            }
        }
        result
    }
}

// Stop serialization before a large field can grow the output without bound.
struct Wire(Vec<u8>);
impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_BYTES - self.0.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
