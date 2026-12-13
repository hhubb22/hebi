//! Read-only page composition: page program, then normal annotation appearances.

use super::*;
use crate::compat::{Location, Stage};
use crate::pdf::text::Annotation;

/// Decoded images and normal highlight appearances for repeated tile replay.
#[derive(Debug)]
pub struct PreparedPage {
    pub(super) list: DisplayList,
    pub(super) overlay_start: usize,
    images: BTreeMap<ObjectRef, Image>,
    highlights: Vec<Annotation>,
}

impl Bootstrap<'_> {
    /// Pass the display list or the glyph-expanded list for this same page
    /// and document. Unexpanded text slots remain unpainted.
    pub fn prepare_page(
        &self,
        page: &Page,
        list: DisplayList,
        cancel: &Cancellation,
    ) -> Result<PreparedPage> {
        self.compose(page, list, cancel).inspect_err(|error| {
            let (number, generation) = page.reference;
            self.options
                .reject(Stage::Page, Location::PdfObject(number, generation), error);
        })
    }

    fn compose(
        &self,
        page: &Page,
        list: DisplayList,
        cancel: &Cancellation,
    ) -> Result<PreparedPage> {
        cancel.check()?;
        let mut interpreter = Interpreter::new(self, page.reference, cancel);
        charge(&mut interpreter.resource_bytes, page.resources.len())?;
        let overlay_start = list.0.len();
        interpreter.tasks = list.0;
        let state = State::new(page);
        let mut highlights = Vec::new();
        for note in self.page_annotations(page.reference, cancel)? {
            cancel.check()?;
            let Some(id) = note.normal_appearance else {
                continue;
            };
            // Hidden and NoView suppress both painting and interaction.
            if note.subtype != b"/Highlight" || note.flags & (2 | 32) != 0 {
                continue;
            }
            if let Some(raw) = &note.optional_content
                && !interpreter.visible(raw)?
            {
                continue;
            }
            let start = interpreter.tasks.len();
            interpreter.invoke((id, 0), &state, b"/N", id, Some(note.rect))?;
            if interpreter.tasks[start].state.visible {
                highlights.push(note);
            }
        }
        let tasks = std::mem::take(&mut interpreter.tasks);
        let images = interpreter.images(&tasks)?;
        cancel.check()?;
        Ok(PreparedPage {
            list: DisplayList(tasks),
            overlay_start,
            images,
            highlights,
        })
    }
}

impl PreparedPage {
    /// Includes hidden calls for inspection and /AP /N tasks after the page.
    pub fn tasks(&self) -> &[Task] {
        self.list.tasks()
    }

    pub fn image(&self, reference: ObjectRef) -> Option<&Image> {
        self.images.get(&reference)
    }

    pub fn highlights(&self) -> &[Annotation] {
        &self.highlights
    }

    /// The frontmost visible native highlight in default user coordinates.
    pub fn hit_test(&self, [x, y]: Point) -> Option<&Annotation> {
        self.highlights.iter().rev().find(|note| {
            let [a, b, c, d] = note.rect;
            if !(a.min(c)..=a.max(c)).contains(&x) || !(b.min(d)..=b.max(d)).contains(&y) {
                return false;
            }
            note.quads.is_empty()
                || note.quads.iter().any(|quad| {
                    // Accept either winding of a convex ISO quad. Do not reorder
                    // vertices in the native annotation to perform hit testing.
                    let mut signs = (false, false);
                    for i in 0..4 {
                        let [a, b] = quad[i];
                        let [c, d] = quad[(i + 1) % 4];
                        let cross = (c - a) * (y - b) - (d - b) * (x - a);
                        signs.0 |= cross > 0.;
                        signs.1 |= cross < 0.;
                    }
                    signs.0 != signs.1
                })
        })
    }
}

/// Fit the axis-aligned bounds of all four transformed corners to /Rect,
/// then apply the original Form matrix and its local BBox clip as usual.
pub(super) fn placement(
    matrix: Affine,
    [x, y, r, t]: [f64; 4],
    [a, b, c, d]: [f64; 4],
) -> Result<Affine> {
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    for p in [[x, y], [x, t], [r, y], [r, t]] {
        let point = matrix.apply(p);
        for i in 0..2 {
            if !point[i].is_finite() {
                return Err(Error::Bounds);
            }
            min[i] = min[i].min(point[i]);
            max[i] = max[i].max(point[i]);
        }
    }
    if min[0] == max[0] || min[1] == max[1] || a == c || b == d {
        return Err(Error::Invalid);
    }
    let sx = (a - c).abs() / (max[0] - min[0]);
    let sy = (b - d).abs() / (max[1] - min[1]);
    let fit = Affine([
        sx,
        0.,
        0.,
        sy,
        a.min(c) - min[0] * sx,
        b.min(d) - min[1] * sy,
    ]);
    concat(fit, matrix.0)
}
