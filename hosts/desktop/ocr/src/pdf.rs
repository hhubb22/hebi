//! One live PDF page. Drop the index on navigation, revocation or revision change.
//! Only a tightly packed, explicitly granted crop leaves the host renderer.

use super::{DesktopOcr, Raster, Recognition, Word, Work};
use hebi::access::{
    AccessError, AccessError::*, AccessLease, Destination, GrayPage, Operation, Protected, Region,
};
use hebi::locator::{Anchor, Context, Identity, Locator, PdfPoint};
use hebi::pdf::graphics::{
    Operation::Image,
    Viewport,
    glyphs::{Extraction, Glyph, TextLayer},
};
use hebi::pdf::{self, Bootstrap, ObjectRef, Page};
use hebi::raster::{self, Format, Layout, Point, Surface};
use hebi::session::{Session, State};
use hebi::source::{Cancellation, ReadError};
use std::sync::{Arc, Weak};

/// Supply fresh values on the serial session queue, including after awaiting a job.
#[derive(Clone, Copy)]
pub struct Access<'a> {
    pub lease: &'a AccessLease,
    pub session: &'a Session,
    pub now: u64,
}

impl Access<'_> {
    fn index<T>(self, item: &Protected<T>, f: impl FnOnce(&T)) -> Result<(), AccessError> {
        self.lease
            .deliver(self.session, self.now, item, Destination::Index, f)
    }
}

/// Host-supplied snapshot and rendering budget. Never reuse a raster handle.
pub struct PageSpec {
    pub identity: Identity,
    pub raster: u64,
    pub logical_dpi: f64,
    pub dpr: f64,
    pub max_pixels: usize,
}

pub struct PdfIndex {
    raster: Raster,
    reference: ObjectRef,
    view: Viewport,
    images: Vec<[f64; 4]>,
    native: Protected<TextLayer>,
    batches: Vec<(Region, Protected<Recognition>)>,
    pending: Weak<Work>,
}

/// Holds the queue slot through delivery. Drop without committing to discard.
pub struct Completion {
    work: Arc<Work>,
    output: Protected<Recognition>,
}

impl Drop for PdfIndex {
    fn drop(&mut self) {
        if let Some(work) = self.pending.upgrade() {
            work.cancel.cancel();
        }
    }
}

fn pdf_error(error: pdf::Error) -> AccessError {
    match error {
        pdf::Error::Read(ReadError::Cancelled | ReadError::SourceChanged) => Stale,
        pdf::Error::Limit => OverBudget,
        pdf::Error::Unsupported => MissingBuildSupport,
        pdf::Error::Encrypted => Locked,
        _ => Corrupt,
    }
}

fn bounds(points: &[Point]) -> [f64; 4] {
    let [x, y] = points[0];
    points.iter().fold([x, y, x, y], |[l, t, r, b], &[x, y]| {
        [l.min(x), t.min(y), r.max(x), b.max(y)]
    })
}

fn reliable(glyph: &Glyph) -> bool {
    !glyph.missing && glyph.unicode.is_some_and(|c| !c.is_whitespace())
}

// Only used after admission has checked both additions.
fn edges(region: Region) -> [f64; 4] {
    [
        region.x as f64,
        region.y as f64,
        (region.x + region.width) as f64,
        (region.y + region.height) as f64,
    ]
}

impl PdfIndex {
    /// Render the page from the same pinned document that supplied its metadata.
    /// The returned Gray8 buffer can be dropped immediately after the last submit.
    pub fn render(
        access: Access<'_>,
        pdf: &Bootstrap<'_>,
        page: &Page,
        spec: PageSpec,
        cancel: &Cancellation,
    ) -> Result<(Self, Protected<GrayPage>), AccessError> {
        let Access {
            lease,
            session,
            now,
        } = access;
        lease.check(session, now, Operation::Read)?;
        lease.check(session, now, Operation::Index)?;
        if session.state() != State::Ready {
            return Err(Locked);
        }
        let dpi = spec.logical_dpi * spec.dpr;
        if !(70.0..=2400.0).contains(&dpi) {
            return Err(InvalidRegion);
        }
        let view =
            Viewport::new(page, spec.logical_dpi / 72., spec.dpr).map_err(|_| InvalidRegion)?;
        let [width, height] = view.size().map(|n| n.ceil() as u32);
        let layout = Layout {
            width,
            height,
            stride: width as usize,
            format: Format::Gray8,
        };
        let len = layout.byte_len().map_err(|_| OverBudget)?;
        if len > spec.max_pixels {
            return Err(OverBudget);
        }
        let (list, native) = pdf
            .glyphs(page, Extraction::Allowed, cancel)
            .map_err(pdf_error)?;
        // Use page images only, not annotation appearances. For skewed images
        // an enclosing rectangle could include unrelated content; skip them.
        let mut images = Vec::new();
        for task in list.tasks() {
            if task.state.visible && matches!(task.operation, Image { .. }) {
                let matrix = view.transform().concat(task.state.ctm);
                let [a, b, c, d, _, _] = matrix.0;
                if (b == 0. && c == 0.) || (a == 0. && d == 0.) {
                    images.push(bounds(&[matrix.apply([0., 0.]), matrix.apply([1., 1.])]));
                }
            }
        }
        let prepared = pdf.prepare_page(page, list, cancel).map_err(pdf_error)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| OverBudget)?;
        bytes.resize(len, 255);
        let mut surface = Surface::new(layout, bytes.into()).map_err(|_| InvalidRegion)?;
        prepared
            .render(&mut surface, &view, cancel)
            .map_err(|e| match e {
                raster::Error::Cancelled => Stale,
                raster::Error::Allocation | raster::Error::LimitExceeded => OverBudget,
                _ => Corrupt,
            })?;
        let raster = Raster {
            identity: spec.identity,
            page: u64::from(page.reference.0),
            raster: spec.raster,
            dpi: dpi.round() as u16,
            page_to_pixels: view.transform(),
        };
        let pixels = lease.decode(session, now, || GrayPage {
            page: raster.page,
            raster: raster.raster,
            width: width as usize,
            height: height as usize,
            pixels: surface.into_bytes().into_vec(),
        })?;
        let index = Self {
            raster,
            reference: page.reference,
            view,
            images,
            native: lease.decode(session, now, || native)?,
            batches: Vec::new(),
            pending: Weak::new(),
        };
        Ok((index, pixels))
    }

    pub fn raster(&self) -> &Raster {
        &self.raster
    }

    /// Admit only an image subregion with no reliable native text and no
    /// previously indexed overlap. Never enlarge or split an exact grant.
    pub fn recognize(
        &mut self,
        executor: &mut DesktopOcr,
        access: Access<'_>,
        page: &Protected<GrayPage>,
        crop: Region,
    ) -> Result<impl Future<Output = Result<Completion, AccessError>> + use<>, AccessError> {
        if executor.raster != self.raster {
            return Err(Stale);
        }
        executor.admit(crop)?;
        if self.pending.strong_count() != 0 {
            return Err(OverBudget);
        }
        let [x, y, u, v] = edges(crop);
        let overlaps = |[l, t, r, b]: [f64; 4]| l < u && x < r && t < v && y < b;
        let mut covered = false;
        access.index(&self.native, |layer| {
            covered = layer.glyphs().iter().any(|g| {
                reliable(g) && overlaps(bounds(&g.quad.map(|p| self.view.to_tile(p, [0, 0]))))
            });
        })?;
        if covered
            || self
                .batches
                .iter()
                .any(|(region, _)| overlaps(edges(*region)))
            || !self
                .images
                .iter()
                .any(|&[l, t, r, b]| l <= x && t <= y && u <= r && v <= b)
        {
            return Err(InvalidRegion);
        }
        let job = executor.recognize(access.lease, access.session, access.now, page, crop)?;
        self.pending = executor.active.clone();
        let work = self.pending.upgrade().ok_or(Stale)?;
        Ok(async move {
            Ok(Completion {
                work,
                output: job.await?,
            })
        })
    }

    /// Run on the same queue as revoke, cancel and raster replacement. The
    /// page, queue and result must all identify this same one-shot request.
    pub fn commit(
        &mut self,
        executor: &DesktopOcr,
        access: Access<'_>,
        completion: Completion,
    ) -> Result<(), AccessError> {
        let Completion { work, output } = completion;
        if !self.pending.ptr_eq(&Arc::downgrade(&work))
            || !self.pending.ptr_eq(&executor.active)
            || executor.raster != self.raster
            || work.cancel.check().is_err()
        {
            return Err(Stale);
        }
        let mut crop = None;
        access.index(&output, |batch| {
            if batch.raster == self.raster {
                crop = Some(batch.crop);
            }
        })?;
        self.batches.push((crop.ok_or(Stale)?, output));
        Ok(())
    }

    /// Search the native layer unchanged, then the OCR words. Clicks are in
    /// default user space, e.g. display_view.to_user(local, tile_origin).
    pub fn lookup(
        &self,
        access: Access<'_>,
        query: Query<'_>,
        mut emit: impl FnMut(Hit<'_>),
    ) -> Result<(), AccessError> {
        let mut clicked = false;
        access.index(&self.native, |layer| {
            let ranges = match query {
                Query::Search(s) => layer.search(s),
                Query::At(p) => layer
                    .hit_test(p)
                    .filter(|&i| reliable(&layer.glyphs()[i]))
                    .into_iter()
                    .map(|i| i..i + 1)
                    .collect(),
            };
            for range in ranges {
                if let Some(locator) = layer.locator(self.raster.identity.clone(), range) {
                    clicked = matches!(query, Query::At(_));
                    emit(Hit {
                        locator,
                        source: Source::Native,
                    });
                }
            }
        })?;
        for (_, output) in &self.batches {
            if clicked {
                break;
            }
            access.index(output, |batch| {
                for word in &batch.words {
                    let [l, t, r, b] = edges(word.region);
                    let matches = match query {
                        Query::Search(s) => !s.trim().is_empty() && word.text.contains(s),
                        Query::At(p) => {
                            let [x, y] = self.view.to_tile(p, [0, 0]);
                            (l..r).contains(&x) && (t..b).contains(&y)
                        }
                    };
                    if !matches {
                        continue;
                    }
                    // TSV already added the crop offset. Preserve the four
                    // corners rather than sorting the projected page axes.
                    let quad =
                        [[l, b], [r, b], [r, t], [l, t]].map(|p| self.view.to_user(p, [0, 0]));
                    let start = PdfPoint {
                        page: self.reference,
                        destination: None,
                        quads: vec![quad],
                        structure: None,
                        mcid: None,
                        glyph: None,
                    };
                    let locator = Locator {
                        identity: self.raster.identity.clone(),
                        anchor: Anchor::Pdf { start, end: None },
                        context: Some(Context {
                            prefix: String::new(),
                            quote: word.text.clone(),
                            suffix: String::new(),
                        }),
                    };
                    emit(Hit {
                        locator,
                        source: Source::Ocr { batch, word },
                    });
                    if matches!(query, Query::At(_)) {
                        clicked = true;
                        break;
                    }
                }
            })?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub enum Query<'a> {
    Search(&'a str),
    At(Point),
}

pub enum Source<'a> {
    Native,
    Ocr {
        batch: &'a Recognition,
        word: &'a Word,
    },
}

pub struct Hit<'a> {
    pub locator: Locator,
    pub source: Source<'a>,
}

impl Hit<'_> {
    /// Paint a transient selection on the current tile, never into the OCR input.
    pub fn highlight(
        &self,
        surface: &mut Surface,
        display: &Viewport,
        color: [u8; 4],
    ) -> Result<(), raster::Error> {
        let Anchor::Pdf { start, .. } = &self.locator.anchor else {
            return Err(raster::Error::InvalidPath);
        };
        let clip = display.size().map(|n| 0..n.ceil() as u32);
        for quad in &start.quads {
            surface.fill(quad, display.transform(), clip.clone(), color)?;
        }
        Ok(())
    }
}
