//! Bounded PDF bootstrap over one pinned source. Protected documents open locked.
mod filters;
pub mod font;
pub mod graphics;
mod pages;
pub mod standard;
mod stream;
mod syntax;
pub mod text;

pub use pages::{ObjectRef, Page, PageTree};
pub use stream::Stream;

use crate::compat::{Cause, Location, Mode, Options, Outcome, Stage};
use crate::source::{ByteSource, Cancellation, ReadError};
use standard::Security;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use stream::{Budget, ObjStmCache};
use syntax::{Cursor, Dict, space};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Read(ReadError),
    Invalid,
    Bounds,
    Cycle,
    Limit,
    Unsupported,
    UnsupportedVersion,
    TrailingNul,
    Encrypted,
}

impl From<&Error> for Cause {
    fn from(error: &Error) -> Self {
        match error {
            Error::Read(e) => e.into(),
            Error::Invalid => Self::InvalidStructure,
            Error::Bounds => Self::Bounds,
            Error::Cycle => Self::Cycle,
            Error::Limit => Self::Limit,
            Error::Unsupported => Self::UnsupportedFeature,
            Error::UnsupportedVersion => Self::Version,
            Error::TrailingNul => Self::TrailingNul,
            Error::Encrypted => Self::Access,
        }
    }
}
impl From<ReadError> for Error {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}
impl From<std::num::TryFromIntError> for Error {
    fn from(_: std::num::TryFromIntError) -> Self {
        Self::Bounds
    }
}
type Result<T> = std::result::Result<T, Error>;

fn check_version(version: (u8, u8)) -> Result<()> {
    match version {
        (1, 0..=7) | (2, 0) => Ok(()),
        _ => Err(Error::UnsupportedVersion),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Logical(pub u64);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Physical(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Free { generation: u16 },
    Direct { offset: Physical, generation: u16 },
    Compressed { stream: u32, index: u32 },
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub revisions: usize,
    /// Cumulative entry count across sections, including replaced entries.
    pub entries: usize,
    /// Bounds each section window and each filter's input and output. Also
    /// caps encoded payloads and retained stream dictionaries per page, separately.
    pub section_bytes: usize,
    /// Cumulative output across all filter stages in a stream or page read.
    /// Unfiltered streams count once, as do repeated uses of each stream.
    pub decoded_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            revisions: 64,
            entries: 250_000,
            section_bytes: 4 * 1024 * 1024,
            decoded_bytes: 16 * 1024 * 1024,
        }
    }
}

pub struct Bootstrap<'a> {
    pub(crate) options: Options<'a>,
    source: &'a dyn ByteSource,
    limits: Limits,
    header: Physical,
    version: (u8, u8),
    revisions: Vec<Logical>,
    root: Option<ObjectRef>,
    info: Option<ObjectRef>,
    security: Security,
    entries: BTreeMap<u32, Entry>,
    objstm_cache: RefCell<Option<Box<ObjStmCache>>>,
}

impl<'a> Bootstrap<'a> {
    pub fn open(source: &'a dyn ByteSource, cancel: &Cancellation, limits: Limits) -> Result<Self> {
        Self::open_with_options(source, cancel, limits, Options::default())
    }

    pub fn open_with_options(
        source: &'a dyn ByteSource,
        cancel: &Cancellation,
        limits: Limits,
        options: Options<'a>,
    ) -> Result<Self> {
        let mut location = Location::PdfHeader;
        Self::parse(source, cancel, limits, options, &mut location)
            .inspect_err(|e| options.reject(Stage::Probe, location, e))
    }

    fn parse(
        source: &'a dyn ByteSource,
        cancel: &Cancellation,
        limits: Limits,
        options: Options<'a>,
        location: &mut Location,
    ) -> Result<Self> {
        let size = source.size();
        let prefix = source.read(0..size.min(1024), cancel)?;
        let (base, version) = prefix
            .windows(9)
            .enumerate()
            .find_map(|(i, w)| {
                (w.starts_with(b"%PDF-")
                    && w[5].is_ascii_digit()
                    && w[6] == b'.'
                    && w[7].is_ascii_digit()
                    && space(w[8]))
                .then(|| (i, (w[5] - b'0', w[7] - b'0')))
            })
            .ok_or(Error::Invalid)?;
        check_version(version)?;
        *location = Location::PdfTrailer;
        let tail = source.read(size.saturating_sub(4096)..size, cancel)?;
        // Accept exactly one padding byte after the final EOF line. Never
        // scan back to an earlier revision or adjust any xref offsets.
        let end = tail.trim_ascii_end();
        let unpadded = end.strip_suffix(&[0]);
        let before_eof = unpadded
            .unwrap_or(end)
            .trim_ascii_end()
            .strip_suffix(b"%%EOF")
            .ok_or(Error::Invalid)?;
        if unpadded.is_some() && options.mode == Mode::Strict {
            return Err(Error::TrailingNul);
        }
        let pos = before_eof
            .windows(9)
            .rposition(|s| s == b"startxref")
            .ok_or(Error::Invalid)?;
        let mut input = Cursor(&before_eof[pos..]);
        input.expect(b"startxref")?;
        let mut next = Some(input.number()?);
        if !input.0.iter().copied().all(space) {
            return Err(Error::Invalid);
        }
        *location = Location::PdfXref;
        let mut pdf = Self {
            options,
            source,
            limits,
            header: Physical(base as u64),
            version,
            revisions: vec![],
            root: None,
            info: None,
            security: Security::Plain,
            entries: BTreeMap::new(),
            objstm_cache: RefCell::new(None),
        };
        let mut info_seen = false;
        let mut visited = BTreeSet::new();
        let mut budget = limits.entries;
        while let Some(offset) = next {
            if !visited.insert(offset) {
                return Err(Error::Cycle);
            }
            if pdf.revisions.len() >= limits.revisions {
                return Err(Error::Limit);
            }
            pdf.revisions.push(Logical(offset));
            let bytes = pdf.window(pdf.physical(Logical(offset))?, cancel)?;
            let mut input = Cursor(&bytes);
            let mut section = BTreeMap::new();
            let trailer = if bytes.starts_with(b"xref") {
                let trailer = pdf.table(&mut input, &mut section, &mut budget)?;
                // Hybrid streams take precedence over the table in the same revision.
                if let Some(supplement) = trailer.optional(b"/XRefStm")? {
                    if !visited.insert(supplement) {
                        return Err(Error::Cycle);
                    }
                    let extra = pdf.window(pdf.physical(Logical(supplement))?, cancel)?;
                    let mut overrides = BTreeMap::new();
                    let supplemental =
                        pdf.xref_stream(&extra, &mut overrides, &mut budget, cancel)?;
                    if supplemental.get(b"/Encrypt").is_some() {
                        pdf.security = Security::Locked(None);
                    }
                    section.extend(overrides);
                }
                trailer
            } else {
                pdf.xref_stream(&bytes, &mut section, &mut budget, cancel)?
            };
            let size = trailer.number(b"/Size")?;
            if section
                .keys()
                .next_back()
                .is_some_and(|&n| u64::from(n) >= size)
            {
                return Err(Error::Bounds);
            }
            if pdf.root.is_none()
                && let Some(value) = trailer.get(b"/Root")
            {
                pdf.root = Some(Cursor(value).reference()?);
            }
            if !info_seen && let Some(value) = trailer.get(b"/Info") {
                info_seen = true;
                if value != b"null" {
                    pdf.info = Some(Cursor(value).reference()?);
                }
            }
            if let Some(value) = trailer.get(b"/Encrypt") {
                // Any encryption declaration locks the document. Only a direct
                // reference in a single, non-hybrid revision is eligible for R6.
                let id = if trailer.get(b"/XRefStm").is_none() {
                    Cursor(value).reference().ok()
                } else {
                    None
                };
                pdf.security = Security::Locked(id);
            }
            next = trailer.optional(b"/Prev")?;
            // Keep free entries as tombstones while walking newest to oldest.
            for (n, entry) in section {
                pdf.entries.entry(n).or_insert(entry);
            }
            cancel.check()?;
        }
        if unpadded.is_some()
            && let Some(log) = options.diagnostics
        {
            log.record(
                Stage::Probe,
                Location::PdfTrailer,
                Cause::TrailingNul,
                Outcome::Recovered,
            );
        }
        Ok(pdf)
    }

    pub fn header(&self) -> Physical {
        self.header
    }
    pub fn header_version(&self) -> (u8, u8) {
        self.version
    }
    /// Newest first. The first offset is the final startxref value.
    pub fn revisions(&self) -> &[Logical] {
        &self.revisions
    }
    pub fn root(&self) -> Option<(u32, u16)> {
        self.root
    }
    pub fn info(&self) -> Option<ObjectRef> {
        self.info
    }
    pub fn encrypted(&self) -> bool {
        !matches!(self.security, Security::Plain)
    }
    pub fn entry(&self, n: u32) -> Option<Entry> {
        self.entries.get(&n).copied()
    }
    pub fn physical(&self, offset: Logical) -> Result<Physical> {
        self.header
            .0
            .checked_add(offset.0)
            .filter(|&p| p < self.source.size())
            .map(Physical)
            .ok_or(Error::Bounds)
    }
    fn window(&self, offset: Physical, cancel: &Cancellation) -> Result<Vec<u8>> {
        let end = self
            .source
            .size()
            .min(offset.0.saturating_add(self.limits.section_bytes as u64));
        Ok(self.source.read(offset.0..end, cancel)?)
    }

    fn table<'b>(
        &self,
        input: &mut Cursor<'b>,
        section: &mut BTreeMap<u32, Entry>,
        budget: &mut usize,
    ) -> Result<Dict<'b>> {
        input.expect(b"xref")?;
        loop {
            input.skip();
            if input.consume(b"trailer") {
                return input.dict();
            }
            let first = input.number()?;
            let count = input.number()?;
            for n in subsection(first, count, budget)? {
                let raw = input.number()?;
                let generation = input.number()?.try_into()?;
                let entry = match input.token()? {
                    b"n" => Entry::Direct {
                        offset: self.physical(Logical(raw))?,
                        generation,
                    },
                    b"f" => Entry::Free { generation },
                    _ => return Err(Error::Invalid),
                };
                if section.insert(n, entry).is_some() {
                    return Err(Error::Invalid);
                }
            }
        }
    }
}

fn subsection(first: u64, count: u64, budget: &mut usize) -> Result<std::ops::Range<u32>> {
    let end = first.checked_add(count).ok_or(Error::Bounds)?;
    *budget = budget.checked_sub(count.try_into()?).ok_or(Error::Limit)?;
    Ok(first.try_into()?..end.try_into()?)
}
