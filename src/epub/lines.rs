//! Native, unpaginated text lines for a mounted static EPUB chapter.
//! Coordinates are CSS pixels, with +x to the right and +y down.

use super::{
    Cancellation,
    chapter::Chapter,
    publication::{self, OccurrenceId},
};
use crate::raster::{self, Affine, FillRule, Paint, PathCommand, Point, Surface};
use std::{collections::VecDeque, ops::Range, sync::Arc};
use unicode_linebreak::BreakOpportunity;

mod shape;
mod style;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub characters: usize,
    pub glyphs: usize,
    pub lines: usize,
    /// Total drawing work, including each use of a cached outline.
    pub commands: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            characters: 65_536,
            glyphs: 65_536,
            lines: 8192,
            commands: 524_288,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    pub width: f64,
    pub height: f64,
    pub font_size: f64,
    /// Optional host-provided TrueType face after the bundled Latin face.
    pub fallback: Option<&'a [u8]>,
    pub limits: Limits,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            width: 600.,
            height: 800.,
            font_size: 16.,
            fallback: None,
            limits: Limits::default(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidOptions,
    InvalidChapter,
    InvalidFont,
    Cancelled,
    LimitExceeded,
}

type Result<T> = std::result::Result<T, Error>;

fn charge(remaining: &mut usize, count: usize) -> Result<()> {
    *remaining = remaining.checked_sub(count).ok_or(Error::LimitExceeded)?;
    Ok(())
}

fn check(cancel: &Cancellation) -> Result<()> {
    cancel.check().map_err(|_| Error::Cancelled)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WritingMode {
    #[default]
    HorizontalTb,
    VerticalRl,
    VerticalLr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font<'a> {
    /// Resolved package member, not an opaque URL or a CSS alias.
    Embedded(&'a str),
    LiberationSans,
    Host,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Substitution {
    UnavailableFamily,
    UnsupportedFont,
    MissingGlyph,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position<'a> {
    /// Original child indices from html, as in Chapter::texts.
    pub path: &'a [u32],
    pub utf16: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub min: Point,
    pub max: Point,
}

impl Rect {
    pub fn contains(self, [x, y]: Point) -> bool {
        (self.min[0]..self.max[0]).contains(&x) && (self.min[1]..self.max[1]).contains(&y)
    }
}

#[derive(Debug)]
pub struct Glyph {
    pub id: u16,
    /// Maps the original y-up glyf coordinates to the same space as hit_test.
    pub transform: Affine,
    pub ink: Option<Rect>,
    pub(super) commands: Arc<[PathCommand]>,
}

#[derive(Debug)]
pub struct Cluster<'a> {
    /// Half-open. A grapheme or ligature can cross an inline node boundary.
    pub source: Range<Position<'a>>,
    pub font: Font<'a>,
    pub size: f64,
    pub color: [u8; 4],
    pub rotated: bool,
    /// Why the first choice was not used. `missing` indicates final failure.
    pub substitution: Option<Substitution>,
    pub missing: bool,
    pub bounds: Rect,
    pub glyphs: Vec<Glyph>,
}

#[derive(Debug)]
pub struct Line<'a> {
    pub mode: WritingMode,
    pub bounds: Rect,
    pub clusters: Vec<Cluster<'a>>,
}

#[derive(Debug)]
pub struct Lines<'a> {
    pub occurrence: OccurrenceId,
    pub path: &'a str,
    pub lines: Vec<Line<'a>>,
}

impl<'a> Lines<'a> {
    /// Prefer half-open advance cells (including spaces) at shared edges.
    /// Outside those cells, allow the overhang of a visible glyph.
    pub fn hit_test(&self, point: Point) -> Option<&Cluster<'a>> {
        let mut overhang = None;
        for cluster in self.lines.iter().flat_map(|line| &line.clusters) {
            if cluster.bounds.contains(point) {
                return Some(cluster);
            }
            if cluster
                .glyphs
                .iter()
                .any(|g| g.ink.is_some_and(|b| b.contains(point)))
            {
                overhang = Some(cluster);
            }
        }
        overhang
    }

    /// Use a global clip even for tiles. Discard the surface on error.
    pub fn draw(
        &self,
        surface: &mut Surface,
        clip: [Range<u32>; 2],
        cancel: &Cancellation,
    ) -> std::result::Result<(), raster::Error> {
        cancel.check().map_err(|_| raster::Error::Cancelled)?;
        for cluster in self.lines.iter().flat_map(|line| &line.clusters) {
            for glyph in &cluster.glyphs {
                if let Some(ink) = glyph.ink
                    && (0..2).all(|i| {
                        ink.max[i] > clip[i].start as f64 && ink.min[i] < clip[i].end as f64
                    })
                {
                    surface.draw_path(
                        &glyph.commands,
                        Paint::Fill(FillRule::NonZero),
                        glyph.transform,
                        clip.clone(),
                        cluster.color,
                        cancel,
                    )?;
                }
            }
        }
        Ok(())
    }
}

// Geometry is initially relative to the cluster's baseline origin. Only
// whole shaped clusters are moved, even for an oversized first grapheme.
struct Draft<'a> {
    cluster: Cluster<'a>,
    advance: f64,
    before: f64,
    after: f64,
    space: bool,
    break_after: Option<BreakOpportunity>,
}

fn line_end(rest: &VecDeque<Draft<'_>>, extent: f64) -> usize {
    let mut advance = 0.;
    let mut allowed = None;
    for (i, item) in rest.iter().enumerate() {
        advance += item.advance;
        if i != 0 && advance > extent {
            return if item.space { i } else { allowed.unwrap_or(i) };
        }
        match item.break_after {
            Some(BreakOpportunity::Mandatory) => return i + 1,
            Some(BreakOpportunity::Allowed) => allowed = Some(i + 1),
            None => (),
        }
    }
    rest.len()
}

#[derive(Default)]
struct Flow {
    mode: WritingMode,
    top: f64,
    bottom: f64,
    cross: f64,
    origin: Point,
}

impl Flow {
    fn place<'a>(
        &mut self,
        mode: WritingMode,
        width: f64,
        items: std::collections::vec_deque::Drain<'_, Draft<'a>>,
    ) -> Line<'a> {
        if mode != self.mode {
            self.mode = mode;
            self.top = self.bottom;
            self.cross = 0.;
        }
        let mut clusters = Vec::with_capacity(items.len());
        let (mut before, mut after) = (0_f64, 0_f64);
        let inline = usize::from(mode != WritingMode::HorizontalTb);
        let cross = 1 - inline;
        let mut cursor = 0.;
        for item in items {
            before = before.max(item.before);
            after = after.max(item.after);
            let mut cluster = item.cluster;
            cluster.bounds.min[inline] = cursor;
            cursor += item.advance;
            cluster.bounds.max[inline] = cursor;
            clusters.push(cluster);
        }
        let thickness = before + after;
        let mut min = match mode {
            WritingMode::HorizontalTb => [0., self.top + self.cross],
            WritingMode::VerticalLr => [self.cross, self.top],
            WritingMode::VerticalRl => [width - self.cross - thickness, self.top],
        };
        min[0] += self.origin[0];
        min[1] += self.origin[1];
        self.cross += thickness;
        let mut max = min;
        max[cross] += thickness;
        max[inline] += cursor;
        self.bottom = self.bottom.max(max[1]);
        for cluster in &mut clusters {
            cluster.bounds.min[inline] += min[inline];
            cluster.bounds.max[inline] += min[inline];
            cluster.bounds.min[cross] = min[cross];
            cluster.bounds.max[cross] = max[cross];
            let mut origin = cluster.bounds.min;
            origin[cross] += before;
            for glyph in &mut cluster.glyphs {
                for (i, delta) in origin.into_iter().enumerate() {
                    glyph.transform.0[4 + i] += delta;
                    if let Some(ink) = &mut glyph.ink {
                        ink.min[i] += delta;
                        ink.max[i] += delta;
                    }
                }
            }
        }
        Line {
            mode,
            bounds: Rect { min, max },
            clusters,
        }
    }
}

/// Layout reads only sanitized XHTML and the assets of this mount. Page
/// progression and spread slots are deliberately not inputs to line flow.
pub fn layout<'a>(
    chapter: &'a Chapter,
    options: Options<'_>,
    cancel: &Cancellation,
) -> Result<Lines<'a>> {
    layout_for_pages(chapter, options, &mut PageSettings::default(), cancel)
}

#[derive(Default)]
pub(super) struct PageSettings<'a> {
    pub mode: Option<WritingMode>,
    pub start: Option<Position<'a>>,
    pub fixed: bool,
    pub background: Option<[u8; 4]>,
    pub unsupported_css: bool,
}

pub(super) fn layout_for_pages<'a>(
    chapter: &'a Chapter,
    options: Options<'_>,
    page: &mut PageSettings<'_>,
    cancel: &Cancellation,
) -> Result<Lines<'a>> {
    check(cancel)?;
    if ![options.width, options.height]
        .iter()
        .all(|&n| n > 0. && n <= 1_000_000.)
        || !(1.0..=1024.).contains(&options.font_size)
    {
        return Err(Error::InvalidOptions);
    }
    if chapter.xhtml.len() > 4 << 20 {
        return Err(Error::LimitExceeded);
    }
    let doc = publication::xml(chapter.xhtml.as_bytes()).map_err(|err| match err {
        super::Error::LimitExceeded => Error::LimitExceeded,
        _ => Error::InvalidChapter,
    })?;
    let mut fonts = shape::Fonts::new(options.fallback)?;
    let mut limits = options.limits;
    let blocks = style::extract(
        chapter,
        &doc,
        options.font_size,
        &mut fonts,
        &mut limits,
        page,
        cancel,
    )?;
    let mut lines = Vec::new();
    let mut normal = Flow::default();
    for block in blocks {
        let mut positioned;
        let flow = if let Some(origin) = block.origin {
            positioned = Flow {
                origin,
                ..Flow::default()
            };
            &mut positioned
        } else {
            &mut normal
        };
        let mode = block.mode;
        let inline = usize::from(mode != WritingMode::HorizontalTb);
        let extent = [options.width, options.height][inline] - flow.origin[inline];
        let mut rest = fonts.shape(&block, page.start, &mut limits, cancel)?;
        while !rest.is_empty() {
            check(cancel)?;
            if rest[0].space {
                rest.pop_front();
                continue;
            }
            charge(&mut limits.lines, 1)?;
            let mut end = line_end(&rest, extent);
            while rest[end - 1].space {
                end -= 1;
            }
            lines.push(flow.place(mode, options.width, rest.drain(..end)));
        }
    }
    check(cancel)?;
    Ok(Lines {
        occurrence: chapter.occurrence,
        path: &chapter.path,
        lines,
    })
}
