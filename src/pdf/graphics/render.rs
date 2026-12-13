use super::{
    Aabb, Affine, Cancellation, DisplayList, Error, MAX_DASH, Operation, Page, Point, PreparedPage,
    State,
};
use crate::raster::{self, Clip, Format, Layout, Paint, Surface};
use std::rc::Rc;

#[derive(Clone)]
enum ClipState {
    Unclipped,
    Mask(Rc<Surface>),
    Empty,
}

const IMAGE_UNIT_AABB: Aabb = Aabb {
    min_x: 0.,
    min_y: 0.,
    max_x: 1.,
    max_y: 1.,
};

/// Transform a conservative local AABB through `matrix`, expanding in local
/// space by `local_pad` before transforming and in device space by `device_pad`
/// after. Adds a 1px rounding margin for 1/256 fixed-point conversion.
/// Returns `None` if any coordinate is non-finite or exceeds `u32::MAX as f64`,
/// so callers fall through to `draw_clipped` and preserve error results.
fn device_aabb(aabb: Aabb, matrix: Affine, local_pad: f64, device_pad: f64) -> Option<Aabb> {
    const LIMIT: f64 = u32::MAX as f64;
    if !local_pad.is_finite() || local_pad < 0. || !device_pad.is_finite() || device_pad < 0. {
        return None;
    }
    let x0 = aabb.min_x - local_pad;
    let y0 = aabb.min_y - local_pad;
    let x1 = aabb.max_x + local_pad;
    let y1 = aabb.max_y + local_pad;
    if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
        return None;
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for corner in [[x0, y0], [x0, y1], [x1, y0], [x1, y1]] {
        let [px, py] = matrix.apply(corner);
        if !(px.abs() <= LIMIT && py.abs() <= LIMIT) {
            return None;
        }
        min_x = min_x.min(px);
        min_y = min_y.min(py);
        max_x = max_x.max(px);
        max_y = max_y.max(py);
    }
    if device_pad > 0.
        && !((min_x - device_pad).abs() <= LIMIT
            && (min_y - device_pad).abs() <= LIMIT
            && (max_x + device_pad).abs() <= LIMIT
            && (max_y + device_pad).abs() <= LIMIT)
    {
        return None;
    }
    let margin = device_pad + 1.;
    Some(Aabb {
        min_x: min_x - margin,
        min_y: min_y - margin,
        max_x: max_x + margin,
        max_y: max_y + margin,
    })
}

fn intersects_tile(dev: Aabb, tile: Aabb, tile_empty: bool) -> bool {
    !tile_empty
        && dev.max_x >= tile.min_x
        && dev.min_x < tile.max_x
        && dev.max_y >= tile.min_y
        && dev.min_y < tile.max_y
}

fn stroke_params_valid(state: &State) -> bool {
    if state.width < 0. || !state.width.is_finite() || !state.phase.is_finite() {
        return false;
    }
    if state.dash.len() > MAX_DASH {
        return false;
    }
    if !state.dash.is_empty() {
        if state.dash.iter().any(|&d| !d.is_finite() || d < 0.) {
            return false;
        }
        let period =
            state.dash.iter().sum::<f64>() * if state.dash.len() % 2 == 1 { 2. } else { 1. };
        if period == 0. || !period.is_finite() {
            return false;
        }
    }
    true
}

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
        let bounds = viewport
            .size
            .map(|v| 0..((v * 256.).round() / 256. - 0.5).ceil() as u32);
        let [ox, oy] = surface.origin();
        let Layout { width, height, .. } = surface.layout();
        let left = bounds[0].start.max(ox);
        let right = bounds[0].end.min(ox.saturating_add(width));
        let clip_y_start = bounds[1].start.max(oy);
        let clip_y_end = bounds[1].end.min(oy.saturating_add(height));
        let tile_empty = left >= right || clip_y_start >= clip_y_end;
        let tile = Aabb {
            min_x: f64::from(left),
            min_y: f64::from(clip_y_start),
            max_x: f64::from(right),
            max_y: f64::from(clip_y_end),
        };
        let mut clip_state = ClipState::Unclipped;
        let mut stack = Vec::new();
        let mut mask_budget = 16 * 1024 * 1024usize;
        let mut hidden_forms = 0;
        for (i, (task, &task_aabb)) in self.tasks.iter().zip(&self.bounds).enumerate() {
            cancel.check().map_err(|_| Cancelled)?;
            // A page's final clip does not apply to its annotations.
            if prepared.is_some_and(|p| i == p.overlay_start) {
                clip_state = ClipState::Unclipped;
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
                mask: match &clip_state {
                    ClipState::Mask(m) => Some(m.bytes()),
                    ClipState::Unclipped | ClipState::Empty => None,
                },
            };
            match &task.operation {
                Operation::Save | Operation::BeginForm { .. } => stack.push(clip_state.clone()),
                Operation::Restore | Operation::EndForm => {
                    clip_state = stack.pop().ok_or(InvalidPath)?;
                }
                Operation::Fill(..) | Operation::Stroke(_) | Operation::Image { .. }
                    if prepared.is_some() && !state.visible =>
                {
                    continue;
                }
                Operation::Fill(path, rule) => {
                    if matches!(clip_state, ClipState::Empty) {
                        continue;
                    }
                    if task_aabb
                        .and_then(|aabb| device_aabb(aabb, matrix, 0., 0.))
                        .is_some_and(|dev| !intersects_tile(dev, tile, tile_empty))
                    {
                        continue;
                    }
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
                    if matches!(clip_state, ClipState::Empty) {
                        continue;
                    }
                    if stroke_params_valid(state)
                        && let Some(aabb) = task_aabb
                        && ((aabb.max_x - aabb.min_x).powi(2) + (aabb.max_y - aabb.min_y).powi(2))
                            .is_finite()
                    {
                        let (local_pad, device_pad) = if state.width == 0. {
                            (0., 5.)
                        } else {
                            (5. * state.width, 0.)
                        };
                        if device_aabb(aabb, matrix, local_pad, device_pad)
                            .is_some_and(|dev| !intersects_tile(dev, tile, tile_empty))
                        {
                            continue;
                        }
                    }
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
                    let layout = Layout {
                        width,
                        height,
                        stride: width as usize,
                        format: Format::Gray8,
                    };
                    let len = layout.byte_len()?;
                    mask_budget = mask_budget.checked_sub(len).ok_or(LimitExceeded)?;
                    if matches!(clip_state, ClipState::Empty) {
                        continue;
                    }
                    if task_aabb
                        .and_then(|aabb| device_aabb(aabb, matrix, 0., 0.))
                        .is_some_and(|dev| !intersects_tile(dev, tile, tile_empty))
                    {
                        clip_state = ClipState::Empty;
                        continue;
                    }
                    let mut data = Vec::new();
                    data.try_reserve_exact(len).map_err(|_| Allocation)?;
                    data.resize(len, 0);
                    let mut next = Surface::new(layout, data.into())?.with_origin(surface.origin());
                    next.draw_clipped(path, Paint::Fill(*rule), matrix, clip, [255; 4], cancel)?;
                    clip_state = ClipState::Mask(Rc::new(next));
                }
                Operation::Image { reference, .. } => {
                    if matches!(clip_state, ClipState::Empty) {
                        continue;
                    }
                    if let Some(page) = prepared {
                        let image = page.image(*reference).ok_or(InvalidPath)?;
                        let [a, b, c, d, _, _] = matrix.concat(Affine([1., 0., 0., -1., 0., 1.])).0;
                        let det = a * d - b * c;
                        if det.is_finite()
                            && det.recip().is_finite()
                            && device_aabb(IMAGE_UNIT_AABB, matrix, 0., 0.)
                                .is_some_and(|dev| !intersects_tile(dev, tile, tile_empty))
                        {
                            continue;
                        }
                        image.draw(surface, matrix, clip, cancel)?;
                    }
                }
                Operation::Text { .. } | Operation::Marked { .. } => (),
            }
        }
        cancel.check().map_err(|_| Cancelled)
    }
}
