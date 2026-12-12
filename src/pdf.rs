//! Bounded PDF bootstrap over one pinned source. No heuristic repair or decryption.
mod pages;
mod stream;
mod syntax;

pub use pages::{ObjectRef, Page, PageTree};

use crate::source::{ByteSource, Cancellation, ReadError};
use std::collections::{BTreeMap, BTreeSet};
use syntax::{Cursor, Dict, space};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Read(ReadError),
    Invalid,
    Bounds,
    Cycle,
    Limit,
    Unsupported,
    Encrypted,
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
    /// Maximum encoded section window and decoded stream size, each in bytes.
    pub section_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            revisions: 64,
            entries: 250_000,
            section_bytes: 4 * 1024 * 1024,
        }
    }
}

pub struct Bootstrap<'a> {
    source: &'a dyn ByteSource,
    limits: Limits,
    header: Physical,
    version: (u8, u8),
    revisions: Vec<Logical>,
    root: Option<(u32, u16)>,
    encrypted: bool,
    entries: BTreeMap<u32, Entry>,
}

impl<'a> Bootstrap<'a> {
    pub fn open(source: &'a dyn ByteSource, cancel: &Cancellation, limits: Limits) -> Result<Self> {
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
        let tail = source.read(size.saturating_sub(4096)..size, cancel)?;
        let before_eof = tail
            .trim_ascii_end()
            .strip_suffix(b"%%EOF")
            .ok_or(Error::Invalid)?;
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
        let mut pdf = Self {
            source,
            limits,
            header: Physical(base as u64),
            version,
            revisions: vec![],
            root: None,
            encrypted: false,
            entries: BTreeMap::new(),
        };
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
                    pdf.xref_stream(&extra, &mut overrides, &mut budget)?;
                    section.extend(overrides);
                }
                trailer
            } else {
                pdf.xref_stream(&bytes, &mut section, &mut budget)?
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
                let mut r = Cursor(value);
                pdf.root = Some((r.number()?.try_into()?, r.number()?.try_into()?));
                r.expect(b"R")?;
            }
            pdf.encrypted |= trailer.get(b"/Encrypt").is_some();
            next = trailer.optional(b"/Prev")?;
            // Keep free entries as tombstones while walking newest to oldest.
            for (n, entry) in section {
                pdf.entries.entry(n).or_insert(entry);
            }
            cancel.check()?;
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
    pub fn encrypted(&self) -> bool {
        self.encrypted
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
