//! Discrete, native EPUB screens. A view position describes logical pages;
//! only a confirmed frame supplies device coordinates for interaction.

use super::{
    Cancellation,
    cfi::Index,
    chapter::{self, Access},
    lines::{self, Rect, WritingMode},
    publication::{Layout, Occurrence, OccurrenceId, Progression, Publication, Slot, Spread},
};
use crate::{
    access::AccessError,
    locator::{Anchor, Bias, EpubPoint, Identity, Locator, Revision, Unit},
    navigation::{FrameId, View},
    raster::{self, Point, Surface},
    session::InstanceId,
};
use std::{ops::Range, sync::Arc};

mod layout;
mod render;
use layout::Cache;

#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    /// Physical pixels. Reflow uses one CSS pixel per device pixel.
    pub size: [u32; 2],
    pub font_size: f64,
    pub fallback: Option<&'a [u8]>,
    /// Override author writing modes only on reflowable pages.
    pub mode: Option<WritingMode>,
    /// Opt in to synthetic spreads for eligible fixed-layout items.
    pub spreads: bool,
    pub limits: lines::Limits,
    pub cache_bytes: usize,
    /// Maximum total Gray8 payload of one submission, not a process limit.
    pub frame_bytes: usize,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            size: [600, 800],
            font_size: 16.,
            fallback: None,
            mode: None,
            spreads: false,
            limits: lines::Limits::default(),
            cache_bytes: 8 << 20,
            frame_bytes: 16 << 20,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Chapter(chapter::Error),
    Lines(lines::Error),
    Raster(raster::Error),
    InvalidOptions,
    InvalidLocator,
    LimitExceeded,
}

impl From<chapter::Error> for Error {
    fn from(error: chapter::Error) -> Self {
        Self::Chapter(error)
    }
}

impl From<raster::Error> for Error {
    fn from(error: raster::Error) -> Self {
        Self::Raster(error)
    }
}

type Result<T> = std::result::Result<T, Error>;

fn check(cancel: &Cancellation) -> Result<()> {
    cancel
        .check()
        .map_err(|_| Error::Lines(lines::Error::Cancelled))
}

/// Local to the original XHTML resource, never the filtered DOM.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Mark {
    pub path: Arc<[u32]>,
    pub utf16: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Boundary {
    pub occurrence: OccurrenceId,
    pub slot: Slot,
    pub source: Option<Range<Mark>>,
    ordinal: usize,
    last: bool,
}

/// One entry per occupied slot, in reading order, never a placeholder anchor.
pub type Screen = Vec<Boundary>;
pub type PageView = View<Screen, Vec<Surface>, Geometry>;

#[derive(Debug, Default)]
pub struct Missing {
    pub css: bool,
    pub scripting: bool,
    pub images: bool,
    pub substituted_font: bool,
    pub glyphs: bool,
    /// Reason for switching to an author fallback with no primary CFI.
    pub fallback: Option<chapter::Missing>,
    pub resources: std::collections::BTreeMap<String, chapter::Missing>,
}

#[derive(Debug)]
pub struct Cell {
    pub source: Range<Mark>,
    pub bounds: Rect,
    pub mode: WritingMode,
    ink: Vec<Rect>,
}

#[derive(Debug)]
pub struct Page {
    pub occurrence: OccurrenceId,
    /// Actual package member, including when reading an author fallback.
    pub path: Arc<str>,
    pub slot: Slot,
    /// Fitted viewport, excluding letterboxing and any empty slot.
    pub bounds: Rect,
    pub cells: Vec<Cell>,
    pub missing: Arc<Missing>,
}

#[derive(Debug, Default)]
pub struct Geometry {
    pub pages: Vec<Page>,
}

impl Geometry {
    pub fn hit_test(&self, point: Point) -> Option<(&Page, &Cell)> {
        let page = self.pages.iter().find(|p| p.bounds.contains(point))?;
        let cell = page
            .cells
            .iter()
            .rev()
            .find(|c| c.bounds.contains(point))
            .or_else(|| {
                page.cells
                    .iter()
                    .rev()
                    .find(|c| c.ink.iter().any(|b| b.contains(point)))
            })?;
        Some((page, cell))
    }
}

/// A single serial presentation queue. Drop this object on revocation,
/// closing, or changing the underlying pinned snapshot.
pub struct Pager<'a> {
    scope: (InstanceId, u64),
    identity: Identity,
    cache: Cache<'a>,
    view: PageView,
}

impl<'a> Pager<'a> {
    pub fn new(
        book: &'a Publication<'a, 'a>,
        access: Access<'_>,
        identity: Identity,
        options: Options<'a>,
        cancel: &Cancellation,
    ) -> Result<Self> {
        Self::open(book, access, identity, options, None, cancel)
    }

    fn open(
        book: &'a Publication<'a, 'a>,
        access: Access<'_>,
        identity: Identity,
        options: Options<'a>,
        focus: Option<(OccurrenceId, Mark)>,
        cancel: &Cancellation,
    ) -> Result<Self> {
        let scope = access.scope()?;
        let (Revision::Temporary(token) | Revision::Stable(token)) = &identity.revision;
        if identity.document_id.is_empty() || token.is_empty() {
            return Err(Error::InvalidLocator);
        }
        if options.size.iter().any(|n| !(1..=1_000_000).contains(n))
            || !(1.0..=1024.).contains(&options.font_size)
        {
            return Err(Error::InvalidOptions);
        }
        let mut cache = Cache::new(book, options, focus);
        let first = cache.successor(&[], cancel)?.ok_or(Error::InvalidLocator)?;
        Ok(Self {
            scope,
            identity,
            cache,
            view: View::paginating(first),
        })
    }

    pub fn view<'s>(&'s self, access: Access<'s>) -> Result<&'s PageView> {
        if access.scope()? != self.scope {
            return Err(chapter::Error::Access(AccessError::Stale).into());
        }
        Ok(&self.view)
    }

    pub fn next_page(&mut self) {
        self.view.next_page();
    }

    pub fn previous_page(&mut self) {
        self.view.previous_page();
    }

    fn paginate(&mut self, cancel: &Cancellation) -> Result<()> {
        while let Some((id, from)) = self.view.boundary() {
            check(cancel)?;
            if self.view.target_index().unwrap() >= 65_536 {
                return Err(Error::LimitExceeded);
            }
            let next = self.cache.successor(from, cancel)?;
            self.view.resolve(id, next);
        }
        Ok(())
    }

    /// Resolve as many boundaries as requested, then render only the final
    /// target. A failed job leaves its render request available for retry.
    pub fn render(
        &mut self,
        access: Access<'_>,
        tile: [u32; 2],
        cancel: &Cancellation,
    ) -> Result<Option<FrameId>> {
        self.view(access)?;
        check(cancel)?;
        self.paginate(cancel)?;
        let Some(id) = self.view.request() else {
            return Ok(None);
        };
        let (pixels, geometry) = self
            .cache
            .render(self.view.target().unwrap(), tile, cancel)?;
        check(cancel)?;
        self.view.submit(id, pixels, geometry);
        Ok(Some(id))
    }

    pub fn confirm(&mut self, access: Access<'_>, id: FrameId) -> Result<bool> {
        self.view(access)?;
        Ok(self.view.confirm(id))
    }

    pub fn redraw(&mut self) {
        self.view.redraw();
    }

    pub fn suspend_hits(&mut self) {
        self.view.suspend_hits();
    }

    pub fn cached_bytes(&self) -> usize {
        self.cache.bytes
    }

    pub fn set_cache_bytes(&mut self, bytes: usize) {
        self.cache.options.cache_bytes = bytes;
        self.cache.trim(bytes);
    }

    /// Point at the first displayed text cluster. Never use a pending screen
    /// to update progress. An image-only page has no textual locator.
    pub fn progress(&self, access: Access<'_>, cancel: &Cancellation) -> Result<Option<Locator>> {
        let Some(frame) = self.view(access)?.displayed() else {
            return Ok(None);
        };
        for page in &frame.geometry.pages {
            if let Some(cell) = page.cells.first() {
                return self.locator(page, cell, false, cancel);
            }
        }
        Ok(None)
    }

    /// Return the half-open source range of a hit, without quoted context.
    pub fn hit_test(
        &self,
        access: Access<'_>,
        point: Point,
        cancel: &Cancellation,
    ) -> Result<Option<Locator>> {
        let Some((page, cell)) = self
            .view(access)?
            .hit_geometry()
            .and_then(|g| g.hit_test(point))
        else {
            return Ok(None);
        };
        self.locator(page, cell, true, cancel)
    }

    fn locator(
        &self,
        page: &Page,
        cell: &Cell,
        range: bool,
        cancel: &Cancellation,
    ) -> Result<Option<Locator>> {
        if page.missing.fallback.is_some() {
            return Ok(None);
        }
        let book = self.cache.book;
        let (_, chapter) = book.prepare_chapter(page.occurrence, cancel)?;
        let index = Index::new(book, &chapter, cancel).map_err(chapter::Error::from)?;
        let point = |mark: &Mark, bias| EpubPoint {
            occurrence: page.occurrence.0 as u32,
            resource: chapter.path.clone(),
            node_path: mark.path.to_vec(),
            offset: mark.utf16.into(),
            unit: Unit::Utf16CodeUnit,
            bias,
        };
        let start = point(&cell.source.start, Bias::After);
        let end = range.then(|| point(&cell.source.end, Bias::Before));
        let anchor = index
            .anchor(&start, end.as_ref())
            .ok_or(Error::InvalidLocator)?;
        Ok(index.locator(self.identity.clone(), anchor, false))
    }

    // Verify the raw CFI and both native endpoints before trusting source
    // order. Resolve a point to its attached scalar, including across nodes.
    fn selection(
        &self,
        locator: &Locator,
        cancel: &Cancellation,
    ) -> Result<(OccurrenceId, Range<Mark>)> {
        let Anchor::Epub { start, end, .. } = &locator.anchor else {
            return Err(Error::InvalidLocator);
        };
        let book = self.cache.book;
        let id = OccurrenceId(start.occurrence as usize);
        if locator.identity != self.identity || !book.spine().get(id.0).is_some_and(|o| o.linear) {
            return Err(Error::InvalidLocator);
        }
        let (_, chapter) = book.prepare_chapter(id, cancel)?;
        let index = Index::new(book, &chapter, cancel).map_err(chapter::Error::from)?;
        index
            .locator(self.identity.clone(), locator.anchor.clone(), false)
            .ok_or(Error::InvalidLocator)?;
        let mark = |point: &EpubPoint| Mark {
            path: Arc::from(point.node_path.as_slice()),
            utf16: point.offset as u32,
        };
        if let Some(end) = end {
            return Ok((id, mark(start)..mark(end)));
        }
        let (.., at) = index.position(start).ok_or(Error::InvalidLocator)?;
        let from = match start.bias {
            Bias::After => at,
            Bias::Before => {
                index.text()[..at]
                    .char_indices()
                    .next_back()
                    .ok_or(Error::InvalidLocator)?
                    .0
            }
        };
        let first = index
            .point(from, Bias::After)
            .ok_or(Error::InvalidLocator)?;
        let scalar = index.text()[from..]
            .chars()
            .next()
            .ok_or(Error::InvalidLocator)?;
        let mut last = mark(&first);
        last.utf16 += scalar.len_utf16() as u32;
        Ok((id, mark(&first)..last))
    }

    /// Project only on the confirmed, interactive frame, one rect per visible
    /// cluster. A valid range on another screen projects to an empty list.
    pub fn project(
        &self,
        access: Access<'_>,
        locator: &Locator,
        cancel: &Cancellation,
    ) -> Result<Vec<Rect>> {
        let Some(geometry) = self.view(access)?.hit_geometry() else {
            return Ok(vec![]);
        };
        let (id, range) = self.selection(locator, cancel)?;
        Ok(geometry
            .pages
            .iter()
            .filter(|p| p.occurrence == id)
            .flat_map(|p| &p.cells)
            .filter(|c| c.source.start < range.end && range.start < c.source.end)
            .map(|c| c.bounds)
            .collect())
    }

    /// Rebuild the navigation prefix to retain Previous. A forced break at
    /// the focus keeps the already-read prefix off the new first screen.
    /// On failure the old frame and layout are unchanged.
    pub fn reflow(
        &mut self,
        access: Access<'_>,
        options: Options<'a>,
        locator: &Locator,
        cancel: &Cancellation,
    ) -> Result<()> {
        self.view(access)?;
        let (id, selection) = self.selection(locator, cancel)?;
        let focus = Some((id, selection.start.clone()));
        let mut replacement = Self::open(
            self.cache.book,
            access,
            self.identity.clone(),
            options,
            focus,
            cancel,
        )?;
        loop {
            let screen = replacement.view.target().unwrap();
            if let Some(page) = screen.iter().find(|p| p.occurrence == id) {
                if page
                    .source
                    .as_ref()
                    .is_some_and(|r| r.end > selection.start && r.start < selection.end)
                {
                    break;
                }
                if page.last {
                    return Err(Error::InvalidLocator);
                }
            }
            let current = replacement.view.target_index();
            replacement.next_page();
            replacement.paginate(cancel)?;
            if replacement.view.target_index() == current {
                return Err(Error::InvalidLocator);
            }
        }
        check(cancel)?;
        *self = replacement;
        Ok(())
    }
}
