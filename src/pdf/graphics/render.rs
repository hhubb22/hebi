use super::{Affine, Cancellation, DisplayList, Error, Operation, Page, Point, PreparedPage};
use crate::raster::{self, Clip, Format, Layout, Paint, Surface};
use std::ops::Range;
use std::rc::Rc;

/// The page's visible rectangle in top-left, Y-down device pixels. Keep the
/// transform global for painting; only input and hit testing use tile offsets.
#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    forward: Affine,
    inverse: Affine,
    size: Point,
}

impl Viewport {
    /// `scale` is logical pixels per 1/72 inch, before UserUnit and DPR.
    pub fn new(page: &Page, scale: f64, dpr: f64) -> Result<Self, Error> {
        let s = page.user_unit * scale * dpr;
        if ![scale, dpr, page.user_unit, s, s.recip()]
            .iter()
            .all(|v| v.is_finite() && *v > 0.)
            || !page
                .media_box
                .iter()
                .chain(&page.crop_box)
                .all(|v| v.is_finite())
        {
            return Err(Error::Invalid);
        }
        let [a, b, c, d] = page.media_box;
        let [e, f, g, h] = page.crop_box;
        let x0 = a.min(c).max(e.min(g));
        let y0 = b.min(d).max(f.min(h));
        let x1 = a.max(c).min(e.max(g));
        let y1 = b.max(d).min(f.max(h));
        if x0 >= x1 || y0 >= y1 {
            return Err(Error::Invalid);
        }
        // Each quarter turn followed by the Y flip is a reflection: the
        // unit-scale linear part is its own inverse.
        let (xx, xy, x, y) = match page.rotation {
            0 => (1., 0., x0, y1),
            90 => (0., 1., x0, y0),
            180 => (-1., 0., x1, y0),
            270 => (0., -1., x1, y1),
            _ => return Err(Error::Invalid),
        };
        let mut size = [(x1 - x0) * s, (y1 - y0) * s];
        if xy != 0. {
            size.swap(0, 1);
        }
        // Leave fractional precision for subtraction at very large origins.
        if !size.iter().all(|&v| v > 0. && v <= u32::MAX as f64)
            || (x.abs().max(y.abs()) * s) > (1u64 << 48) as f64
        {
            return Err(Error::Bounds);
        }
        let forward = Affine([
            xx * s,
            xy * s,
            xy * s,
            -xx * s,
            -(xx * x + xy * y) * s,
            (xx * y - xy * x) * s,
        ]);
        let inverse = Affine([xx / s, xy / s, xy / s, -xx / s, x, y]);
        Ok(Self {
            forward,
            inverse,
            size,
        })
    }

    pub fn size(&self) -> Point {
        self.size
    }

    pub fn transform(&self) -> Affine {
        self.forward
    }

    pub fn to_tile(&self, user: Point, origin: [u32; 2]) -> Point {
        let [x, y] = self.forward.apply(user);
        [x - f64::from(origin[0]), y - f64::from(origin[1])]
    }

    pub fn to_user(&self, [x, y]: Point, origin: [u32; 2]) -> Point {
        self.inverse
            .apply([x + f64::from(origin[0]), y + f64::from(origin[1])])
    }
}

impl PreparedPage {
    /// Replay in PDF order under the default optional-content configuration.
    /// Discard the tile on any error or cancellation.
    pub fn render(
        &self,
        surface: &mut Surface,
        viewport: &Viewport,
        cancel: &Cancellation,
    ) -> Result<(), raster::Error> {
        self.list.replay(surface, viewport, Some(self), cancel)
    }
}

impl DisplayList {
    /// Diagnostic vector replay including all layers. Text and image slots
    /// are not painted. Use PreparedPage for default visibility and images.
    pub fn render_paths(
        &self,
        surface: &mut Surface,
        viewport: &Viewport,
        cancel: &Cancellation,
    ) -> Result<(), raster::Error> {
        self.replay(surface, viewport, None, cancel)
    }

    fn replay(
        &self,
        surface: &mut Surface,
        viewport: &Viewport,
        prepared: Option<&PreparedPage>,
        cancel: &Cancellation,
    ) -> Result<(), raster::Error> {
        use raster::Error::*;
        // Match the rasterizer's 1/256 rounding and half-open center samples.
        let initial_bounds = viewport
            .size
            .map(|v| 0..((v * 256.).round() / 256. - 0.5).ceil() as u32);
        let mut bounds = initial_bounds.clone();
        let mut mask: Option<Rc<Surface>> = None;
        let mut stack = Vec::new();
        let mut mask_budget = 16 * 1024 * 1024usize;
        let mut hidden_forms = 0;
        for (i, task) in self.tasks().iter().enumerate() {
            cancel.check().map_err(|_| Cancelled)?;
            // A page's final clip does not apply to its annotations.
            if prepared.is_some_and(|p| i == p.overlay_start) {
                bounds = initial_bounds.clone();
                release_mask(mask.take(), &mut mask_budget);
            }
            let state = &task.state;
            // A hidden Form is isolated: even its BBox mask is unnecessary.
            // In a hidden BDC sequence, by contrast, state changes still apply.
            if hidden_forms != 0
                || (prepared.is_some()
                    && !state.visible
                    && matches!(task.operation, Operation::BeginForm { .. }))
            {
                match task.operation {
                    Operation::BeginForm { .. } => hidden_forms += 1,
                    Operation::EndForm => hidden_forms -= 1,
                    _ => (),
                }
                continue;
            }
            let matrix = viewport.forward.concat(state.ctm);
            let clip = Clip {
                bounds: bounds.clone(),
                mask: mask.as_ref().map(|m| m.bytes()),
            };
            match &task.operation {
                Operation::Save | Operation::BeginForm { .. } => {
                    stack.push((bounds.clone(), mask.clone()));
                }
                Operation::Restore | Operation::EndForm => {
                    let (saved_bounds, saved_mask) = stack.pop().ok_or(InvalidPath)?;
                    bounds = saved_bounds;
                    let old = std::mem::replace(&mut mask, saved_mask);
                    release_mask(old, &mut mask_budget);
                }
                Operation::Fill(..) | Operation::Stroke(_) | Operation::Image { .. }
                    if prepared.is_some() && !state.visible =>
                {
                    continue;
                }
                Operation::Fill(path, rule) => {
                    surface.draw_clipped(
                        path,
                        Paint::Fill(*rule),
                        matrix,
                        clip,
                        state.fill,
                        cancel,
                    )?;
                }
                Operation::Stroke(path) => {
                    let dash = &state.dash;
                    let phase = state.phase;
                    let paint = if state.width == 0. {
                        Paint::Hairline { dash, phase }
                    } else {
                        Paint::Stroke {
                            width: state.width,
                            dash,
                            phase,
                        }
                    };
                    surface.draw_clipped(path, paint, matrix, clip, state.stroke, cancel)?;
                }
                Operation::Clip(path, rule) => {
                    if let Some(rect) = raster::rect_clip_bounds(path, matrix)? {
                        bounds = intersect_bounds(bounds, rect);
                        continue;
                    }
                    let Layout { width, height, .. } = surface.layout();
                    let layout = Layout {
                        width,
                        height,
                        stride: width as usize,
                        format: Format::Gray8,
                    };
                    let len = layout.byte_len()?;
                    mask_budget = mask_budget.checked_sub(len).ok_or(LimitExceeded)?;
                    let mut data = Vec::new();
                    data.try_reserve_exact(len).map_err(|_| Allocation)?;
                    data.resize(len, 0);
                    let mut next = Surface::new(layout, data.into())?.with_origin(surface.origin());
                    next.draw_clipped(path, Paint::Fill(*rule), matrix, clip, [255; 4], cancel)?;
                    let old = mask.replace(Rc::new(next));
                    release_mask(old, &mut mask_budget);
                }
                Operation::Image { reference, .. } => {
                    if let Some(page) = prepared {
                        page.image(*reference)
                            .ok_or(InvalidPath)?
                            .draw(surface, matrix, clip, cancel)?;
                    }
                }
                Operation::Text { .. } | Operation::Marked { .. } => (),
            }
        }
        cancel.check().map_err(|_| Cancelled)
    }
}

fn intersect_bounds(a: [Range<u32>; 2], b: [Range<u32>; 2]) -> [Range<u32>; 2] {
    [0, 1].map(|i| {
        let start = a[i].start.max(b[i].start);
        let end = a[i].end.min(b[i].end).max(start);
        start..end
    })
}

fn release_mask(mask: Option<Rc<Surface>>, budget: &mut usize) {
    if let Some(rc) = mask
        && Rc::strong_count(&rc) == 1
    {
        *budget += rc.bytes().len();
    }
}
