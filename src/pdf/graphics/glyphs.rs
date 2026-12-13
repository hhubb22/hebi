//! PDF text layout in page coordinates.

mod layout;

use super::{Bootstrap, Cancellation, DisplayList, MarkedContent, ObjectRef, Page, Point, Result};
use crate::compat::{Location, Stage};
use crate::locator::{Anchor, Context, Identity, Locator, PdfPoint, Scope};
use std::ops::Range;

/// A decision by the trusted caller, not a replacement for lease checks at delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extraction {
    Denied,
    Allowed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    /// No guess from the original byte when the font has no known mapping.
    pub unicode: Option<char>,
    /// Baseline (including text rise) in default user space.
    pub origin: Point,
    /// Lower left, lower right, upper right, upper left before transformation.
    pub quad: [Point; 4],
    pub stream: ObjectRef,
    pub marked: Option<MarkedContent>,
    /// Zero-based within the stream and optional MCID, across invocations on this page.
    pub index: u32,
    /// PDF width in thousandths, excluding text state and TJ adjustments.
    pub width: f64,
    pub missing: bool,
}

impl Glyph {
    fn mcid(&self) -> Option<(Scope, u32)> {
        self.marked
            .map(|m| (m.form.map_or(Scope::Page, Scope::Form), m.mcid))
    }
}

/// All ranges into this layer are half-open, in page glyph order, not UTF-8 bytes.
#[derive(Debug)]
pub struct TextLayer {
    page: ObjectRef,
    glyphs: Vec<Glyph>,
}

impl Bootstrap<'_> {
    /// Consume this page's display list once. Only text tasks are replaced;
    /// `render_paths` replays the result at any scale. Denial yields an empty layer.
    pub fn glyphs(
        &self,
        page: &Page,
        extraction: Extraction,
        cancel: &Cancellation,
    ) -> Result<(DisplayList, TextLayer)> {
        self.display_list(page, cancel)
            .and_then(|list| list.layout_text(self, page, extraction, cancel))
            .inspect_err(|error| {
                let (number, generation) = page.reference;
                self.options
                    .reject(Stage::Page, Location::PdfObject(number, generation), error);
            })
    }
}

impl DisplayList {
    /// Expand an existing list from the same page and pinned document.
    pub fn layout_text(
        self,
        pdf: &Bootstrap<'_>,
        page: &Page,
        extraction: Extraction,
        cancel: &Cancellation,
    ) -> Result<(Self, TextLayer)> {
        layout::expand(self, pdf, page.reference, extraction, cancel)
    }
}

impl TextLayer {
    pub fn glyphs(&self) -> &[Glyph] {
        &self.glyphs
    }

    /// Preserve source spaces, including zero-width spaces. Unknown codes occupy one slot.
    pub fn text(&self, range: Range<usize>) -> Option<String> {
        let glyphs = self.glyphs.get(range)?;
        (!glyphs.is_empty()).then(|| string(glyphs))
    }

    /// Non-overlapping, case-sensitive matches ignoring ASCII spaces. Keep
    /// intervening spaces in the source range. Never bridge an unmapped code.
    pub fn search(&self, query: &str) -> Vec<Range<usize>> {
        let needle = query.replace(' ', "");
        if needle.is_empty() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        let mut text = String::new();
        let mut positions = Vec::new();
        let source = self.glyphs.iter().map(|g| g.unicode).chain([None]);
        for (i, ch) in source.enumerate() {
            match ch {
                Some(' ') => (),
                Some(ch) => {
                    text.push(ch);
                    positions.resize(text.len(), i);
                }
                None => {
                    if text.len() >= needle.len() {
                        for (n, _) in text.match_indices(&needle) {
                            matches.push(positions[n]..positions[n + needle.len() - 1] + 1);
                        }
                    }
                    positions.clear();
                    text.clear();
                }
            }
        }
        matches
    }

    /// Test a default-user-space point, e.g. `view.to_user(local, tile_origin)`.
    /// If cells overlap the last shown glyph wins. Zero-area cells cannot be hit.
    pub fn hit_test(&self, point: Point) -> Option<usize> {
        self.glyphs.iter().rposition(|g| {
            let [a, b, _, d] = g.quad;
            let from_a = |p: Point| [p[0] - a[0], p[1] - a[1]];
            let cross = |u: Point, v: Point| u[0] * v[1] - u[1] * v[0];
            let (u, v, p) = (from_a(b), from_a(d), from_a(point));
            let det = cross(u, v);
            det != 0.
                && (0.0..=1.).contains(&(cross(p, v) / det))
                && (0.0..=1.).contains(&(cross(u, p) / det))
        })
    }

    fn anchor(&self, range: Range<usize>) -> Option<Anchor> {
        let glyphs = self.glyphs.get(range)?;
        let first = glyphs.first()?;
        let last = glyphs.last()?;
        let point = |glyph: &Glyph, index, quads| PdfPoint {
            page: self.page,
            destination: None,
            quads,
            structure: glyph.marked.and_then(|m| m.structure),
            mcid: glyph.mcid(),
            glyph: Some((glyph.stream, index)),
        };
        Some(Anchor::Pdf {
            start: point(first, first.index, glyphs.iter().map(|g| g.quad).collect()),
            end: Some(point(last, last.index + 1, Vec::new())),
        })
    }

    /// The start point carries all selection quads; the end index is exclusive.
    pub fn locator(&self, identity: Identity, range: Range<usize>) -> Option<Locator> {
        let anchor = self.anchor(range.clone())?;
        let context = Context {
            prefix: string(&self.glyphs[range.start.saturating_sub(16)..range.start]),
            quote: self.text(range.clone())?,
            suffix: string(&self.glyphs[range.end..self.glyphs.len().min(range.end + 16)]),
        };
        Some(Locator {
            identity,
            anchor,
            context: Some(context),
        })
    }

    /// Revalidate a saved anchor against this page, including all original
    /// quads. The host must also verify document identity and revision.
    pub fn range(&self, anchor: &Anchor) -> Option<Range<usize>> {
        let Anchor::Pdf {
            start,
            end: Some(end),
        } = anchor
        else {
            return None;
        };
        let find = |point: &PdfPoint, offset| {
            let (stream, index) = point.glyph?;
            let index = index.checked_sub(offset)?;
            self.glyphs
                .iter()
                .position(|g| g.stream == stream && g.index == index && g.mcid() == point.mcid)
        };
        let range = find(start, 0)?..find(end, 1)? + 1;
        (self.anchor(range.clone())? == *anchor).then_some(range)
    }
}

fn string(glyphs: &[Glyph]) -> String {
    glyphs
        .iter()
        .map(|g| g.unicode.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}
