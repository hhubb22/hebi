//! Bounded PDF bootstrap over one pinned source. Protected documents open locked.
mod eligibility;
mod filters;
pub mod font;
pub mod graphics;
mod pages;
pub mod standard;
mod stream;
mod syntax;
pub mod text;

pub use eligibility::{SignatureStatus, WritebackDenied, WritebackRequest};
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
    EarlyStartxref,
    RevisionConflict,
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
            Error::EarlyStartxref => Self::EarlyStartxref,
            Error::RevisionConflict => Self::RevisionConflict,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Recovery {
    TrailingNul,
    EarlyStartxref,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum XrefSource {
    Table,
    Stream,
    Hybrid { supplement: Logical },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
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
    declared_startxref: Logical,
    recovery: Option<Recovery>,
    revisions: Vec<Logical>,
    sources: Vec<XrefSource>,
    latest_size: u64,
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
        cancel.check()?;
        if limits.revisions == 0 || limits.entries == 0 || limits.section_bytes == 0 {
            return Err(Error::Limit);
        }
        let size = source.size();
        let prefix = read_exact(source, 0..size.min(1024), cancel)?;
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
        let tail_start = size.saturating_sub(4096);
        let tail = read_exact(source, tail_start..size, cancel)?;
        // Only consider the final EOF line, never any earlier revision.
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
        let marker = tail_start + pos as u64;
        let declared_startxref = Logical(input.number()?);
        let mut next = Some(declared_startxref.0);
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
            declared_startxref,
            recovery: unpadded.map(|_| Recovery::TrailingNul),
            revisions: vec![],
            sources: vec![],
            latest_size: 0,
            root: None,
            info: None,
            security: Security::Plain,
            entries: BTreeMap::new(),
            objstm_cache: RefCell::new(None),
        };
        let mut info_seen = false;
        let mut linearized_main = None;
        let mut visited = BTreeSet::new();
        let mut budget = limits.entries;
        while let Some(offset) = next {
            if !visited.insert(offset) {
                return Err(Error::Cycle);
            }
            if pdf.revisions.len() >= limits.revisions || budget == 0 {
                return Err(Error::Limit);
            }
            let latest = pdf.revisions.is_empty();
            let start = pdf.physical(Logical(offset))?;
            let bytes = pdf.window(start, cancel)?;
            let mut input = Cursor(&bytes);
            let early = bytes
                .strip_prefix(b"\nxref")
                .is_some_and(|rest| rest.first().is_some_and(|&c| space(c)));
            if early {
                if options.mode == Mode::Strict || !latest || pdf.recovery.is_some() {
                    return Err(Error::EarlyStartxref);
                }
                input.0 = &bytes[1..];
                pdf.recovery = Some(Recovery::EarlyStartxref);
            }
            let mut section = BTreeMap::new();
            let table = input.0.starts_with(b"xref");
            let trailer = if table {
                pdf.table(&mut input, &mut section, &mut budget)?
            } else {
                pdf.xref_stream(&mut input, &mut section, &mut budget, cancel)?
            };
            next = trailer.optional(b"/Prev")?;
            let supplement = trailer.optional(b"/XRefStm")?;
            if early
                && (next.is_some() || supplement.is_some() || trailer.get(b"/Encrypt").is_some())
            {
                return Err(Error::Invalid);
            }
            let size = trailer.number(b"/Size")?;
            if latest {
                pdf.latest_size = size;
            }
            // In a linearized PDF the first-page section points forward to
            // the main section. Only the latter adjoins the final marker.
            if latest
                && next
                    .is_some_and(|prev| prev > offset && prev < marker.saturating_sub(pdf.header.0))
                && linearized(&prefix[base..], source.size())
            {
                if pdf.recovery.is_some() {
                    return Err(Error::RevisionConflict);
                }
                linearized_main = next;
            } else if latest || linearized_main == Some(offset) {
                let end = start.0 + (bytes.len() - input.0.len()) as u64;
                verify_gap(input.0, end, marker, early)?;
            }
            pdf.revisions.push(Logical(offset + u64::from(early)));
            let origin = if let Some(supplement) = supplement {
                if !table {
                    return Err(Error::Invalid);
                }
                if !visited.insert(supplement) {
                    return Err(Error::Cycle);
                }
                if budget == 0 {
                    return Err(Error::Limit);
                }
                let extra = pdf.window(pdf.physical(Logical(supplement))?, cancel)?;
                let mut overrides = BTreeMap::new();
                let supplemental =
                    pdf.xref_stream(&mut Cursor(&extra), &mut overrides, &mut budget, cancel)?;
                if supplemental.get(b"/Encrypt").is_some() {
                    pdf.security = Security::Locked(None);
                }
                // Hybrid streams take precedence over the table in the same revision.
                section.extend(overrides);
                XrefSource::Hybrid {
                    supplement: Logical(supplement),
                }
            } else if table {
                XrefSource::Table
            } else {
                XrefSource::Stream
            };
            pdf.sources.push(origin);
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
            // Keep free entries as tombstones while walking newest to oldest.
            for (n, entry) in section {
                pdf.entries.entry(n).or_insert(entry);
            }
            cancel.check()?;
        }
        if let Some(recovery) = pdf.recovery {
            let (location, cause) = match recovery {
                Recovery::TrailingNul => (Location::PdfTrailer, Cause::TrailingNul),
                Recovery::EarlyStartxref => {
                    pdf.check_complete_table()?;
                    (Location::PdfXref, Cause::EarlyStartxref)
                }
            };
            cancel.check()?;
            if let Some(log) = options.diagnostics {
                log.record(Stage::Probe, location, cause, Outcome::Recovered);
            }
        }
        Ok(pdf)
    }

    pub fn header(&self) -> Physical {
        self.header
    }
    pub fn header_version(&self) -> (u8, u8) {
        self.version
    }
    pub fn declared_startxref(&self) -> Logical {
        self.declared_startxref
    }
    /// Independent of whether the caller supplied a diagnostics collector.
    pub fn recovery(&self) -> Option<Recovery> {
        self.recovery
    }
    /// Origin of each section, in the same order as `revisions()`.
    pub fn revision_sources(&self) -> &[XrefSource] {
        &self.sources
    }
    /// Actual logical offsets, newest first. Only EarlyStartxref adjusts one.
    pub fn revisions(&self) -> &[Logical] {
        &self.revisions
    }
    /// The newest revision's startxref offset, if any.
    pub fn latest_revision(&self) -> Option<Logical> {
        self.revisions.first().copied()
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
        read_exact(self.source, offset.0..end, cancel)
    }

    // Only standalone tables can establish these invariants without
    // consulting another section. Object identities are checked on fetch.
    fn check_complete_table(&self) -> Result<BTreeMap<u64, ObjectRef>> {
        let (root, expected) = self.root.ok_or(Error::Invalid)?;
        if self.latest_size != self.entries.len() as u64
            || self.entry(0)
                != Some(Entry::Free {
                    generation: u16::MAX,
                })
            || !matches!(self.entry(root), Some(Entry::Direct { generation, .. }) if generation == expected)
        {
            return Err(Error::Invalid);
        }
        let table = self.physical(self.revisions[0])?;
        let mut offsets = BTreeMap::new();
        for (&id, &entry) in &self.entries {
            if let Entry::Direct { offset, generation } = entry
                && (generation == u16::MAX
                    || offset.0 < self.header.0 + 9
                    || offset.0 >= table.0
                    || offsets.insert(offset.0, (id, generation)).is_some())
            {
                return Err(Error::Invalid);
            }
        }
        Ok(offsets)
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

fn read_exact(
    source: &dyn ByteSource,
    range: std::ops::Range<u64>,
    cancel: &Cancellation,
) -> Result<Vec<u8>> {
    cancel.check()?;
    let expected = range.end - range.start;
    let bytes = source.read(range, cancel)?;
    cancel.check()?;
    if bytes.len() as u64 != expected {
        return Err(Error::Read(ReadError::ShortRead));
    }
    Ok(bytes)
}

fn linearized(prefix: &[u8], size: u64) -> bool {
    let mut input = Cursor(prefix);
    input.number().is_ok()
        && input.number() == Ok(0)
        && input.expect(b"obj").is_ok()
        && input
            .dict()
            .is_ok_and(|dict| dict.get(b"/Linearized").is_some() && dict.number(b"/L") == Ok(size))
}

fn verify_gap(rest: &[u8], end: u64, marker: u64, early: bool) -> Result<()> {
    let len = marker.checked_sub(end).ok_or(Error::RevisionConflict)?;
    let mut gap = rest.get(..usize::try_from(len)?).ok_or(Error::Limit)?;
    // A comment must end before startxref. The recovery path allows
    // whitespace only, so a second anomaly cannot be masked.
    while let Some((&first, rest)) = gap.split_first() {
        gap = match first {
            c if space(c) => rest,
            b'%' if !early => {
                let eol = rest
                    .iter()
                    .position(|c| matches!(c, b'\n' | b'\r'))
                    .ok_or(Error::RevisionConflict)?;
                &rest[eol..]
            }
            _ => return Err(Error::RevisionConflict),
        };
    }
    Ok(())
}

fn subsection(first: u64, count: u64, budget: &mut usize) -> Result<std::ops::Range<u32>> {
    let end = first.checked_add(count).ok_or(Error::Bounds)?;
    *budget = budget.checked_sub(count.try_into()?).ok_or(Error::Limit)?;
    Ok(first.try_into()?..end.try_into()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemorySource;

    fn empty_bootstrap(source: &dyn ByteSource, revisions: Vec<Logical>) -> Bootstrap<'_> {
        Bootstrap {
            options: Options::default(),
            source,
            limits: Limits::default(),
            header: Physical(0),
            version: (1, 7),
            declared_startxref: Logical(0),
            recovery: None,
            revisions,
            sources: Vec::new(),
            latest_size: 0,
            root: None,
            info: None,
            security: Security::Plain,
            entries: BTreeMap::new(),
            objstm_cache: RefCell::new(None),
        }
    }

    #[test]
    fn latest_revision_handles_empty_and_non_empty() {
        let source = MemorySource::new(Vec::new());
        let empty = empty_bootstrap(&source, Vec::new());
        assert_eq!(empty.latest_revision(), None);

        let populated = empty_bootstrap(&source, vec![Logical(512), Logical(128)]);
        assert_eq!(populated.latest_revision(), Some(Logical(512)));
    }
}
