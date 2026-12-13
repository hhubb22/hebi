use super::{Affine, Cancellation, DisplayList, Error, Operation, Page, Point, PreparedPage};
use crate::raster::{self, Clip, Format, Layout, Paint, Surface};
use std::rc::Rc;

/// The page's visible rectangle in top-left, Y-down device pixels. Keep the
/// transform global for painting; only input and hit testing use tile offsets.
#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    forward: Affine,
    inverse: Affine,
    size: Point,
}

/// Result of fitting a page into a logical box and clamping DPR to render limits.
#[derive(Clone, Copy, Debug)]
pub struct FittedViewport {
    pub viewport: Viewport,
    pub scale: f64,
    pub dpr: f64,
    pub size: [u32; 2],
}

impl Viewport {
    /// Target pixel budget used when clamping DPR to fit a logical box.
    pub const TARGET_PIXELS: f64 = 8_000_000.;
    /// Default maximum pixel dimension on either axis for bounded viewports.
    pub const MAX_EDGE: u32 = 8192;
    /// Default maximum total pixel count for bounded viewports.
    pub const MAX_PIXELS: u64 = 8 << 20;

    /// `scale` is logical pixels per 1/72 inch, before UserUnit and DPR.
    pub fn new(page: &Page, scale: f64, dpr: f64) -> Result<Self, Error> {
        Self::with_rotation(page, scale, dpr, page.rotation)
    }

    fn with_rotation(page: &Page, scale: f64, dpr: f64, rotation: u16) -> Result<Self, Error> {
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
        let (xx, xy, x, y) = match rotation {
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

    /// Compute ceiling pixel dimensions `[width, height]` while enforcing
    /// non-zero dimensions, `max_edge`, and `max_pixels` in `u64` arithmetic.
    pub fn bounded_size(&self, max_edge: u32, max_pixels: u64) -> Result<[u32; 2], Error> {
        let [w, h] = self.size;
        if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. {
            return Err(Error::Invalid);
        }
        let w = w.ceil();
        let h = h.ceil();
        if w > f64::from(u32::MAX) || h > f64::from(u32::MAX) {
            return Err(Error::Limit);
        }
        let width = w as u32;
        let height = h as u32;
        if width == 0 || height == 0 {
            return Err(Error::Invalid);
        }
        if width.max(height) > max_edge || u64::from(width) * u64::from(height) > max_pixels {
            return Err(Error::Limit);
        }
        Ok([width, height])
    }

    /// Construct a viewport and validate its ceiling pixel dimensions against
    /// `max_edge` and `max_pixels`.
    pub fn bounded(
        page: &Page,
        scale: f64,
        dpr: f64,
        max_edge: u32,
        max_pixels: u64,
    ) -> Result<(Self, [u32; 2]), Error> {
        let viewport = Self::new(page, scale, dpr)?;
        let size = viewport.bounded_size(max_edge, max_pixels)?;
        Ok((viewport, size))
    }

    /// Fit `page` into `bounds` (`[width, height]` in logical pixels) at `zoom`,
    /// applying quarter-turn `rotation`, and clamp `dpr` against `TARGET_PIXELS`
    /// and `MAX_EDGE` before returning the bounded viewport.
    pub fn fit(
        page: &Page,
        bounds: [f64; 2],
        zoom: f64,
        rotation: u16,
        dpr: f64,
    ) -> Result<FittedViewport, Error> {
        if !matches!(rotation, 0 | 90 | 180 | 270)
            || ![bounds[0], bounds[1], zoom, dpr]
                .iter()
                .all(|n| n.is_finite() && *n > 0.)
        {
            return Err(Error::Invalid);
        }
        let rotation = (page.rotation + rotation) % 360;
        let natural = Self::with_rotation(page, 1., 1., rotation)?.size();
        let fit = (bounds[0] / natural[0]).min(bounds[1] / natural[1]);
        // Reduce sampling density before changing the logical zoom on a HiDPI screen.
        let scale = fit * zoom;
        let [w, h] = natural.map(|n| n * scale);
        let dpr = dpr
            .min((Self::TARGET_PIXELS / (w * h)).sqrt())
            .min(f64::from(Self::MAX_EDGE) / w.max(h));
        let viewport = Self::with_rotation(page, scale, dpr, rotation)?;
        let size = viewport.bounded_size(Self::MAX_EDGE, Self::MAX_PIXELS)?;
        Ok(FittedViewport {
            viewport,
            scale,
            dpr,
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

    /// Render white-filled horizontal `Format::Rgba8` bands of up to `band_rows`
    /// rows across `size`, passing each rendered band to `emit` and returning
    /// the number of bands rendered.
    pub fn render_rgba8_bands(
        &self,
        viewport: &Viewport,
        size: [u32; 2],
        band_rows: u32,
        cancel: &Cancellation,
        mut emit: impl FnMut(Surface),
    ) -> Result<u32, raster::Error> {
        let [width, height] = size;
        if width == 0 || height == 0 || band_rows == 0 {
            return Err(raster::Error::Empty);
        }
        let stride = (width as usize)
            .checked_mul(4)
            .ok_or(raster::Error::Overflow)?;
        let mut bands = 0u32;
        for y in (0..height).step_by(band_rows as usize) {
            let layout = Layout {
                width,
                height: (height - y).min(band_rows),
                stride,
                format: Format::Rgba8,
            };
            let len = layout.byte_len()?;
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(len)
                .map_err(|_| raster::Error::Allocation)?;
            bytes.resize(len, 255);
            let mut surface = Surface::new(layout, bytes.into())?.with_origin([0, y]);
            self.render(&mut surface, viewport, cancel)?;
            emit(surface);
            bands += 1;
        }
        Ok(bands)
    }

    /// Render white-filled horizontal `Format::Rgba8` bands of up to `band_rows`
    /// rows into a contiguous RGBA8 pixel buffer, returning `(pixels, bands)`.
    pub fn render_rgba8(
        &self,
        viewport: &Viewport,
        size: [u32; 2],
        band_rows: u32,
        cancel: &Cancellation,
    ) -> Result<(Vec<u8>, u32), raster::Error> {
        let [width, height] = size;
        if width == 0 || height == 0 || band_rows == 0 {
            return Err(raster::Error::Empty);
        }
        let stride = (width as usize)
            .checked_mul(4)
            .ok_or(raster::Error::Overflow)?;
        let total = Layout {
            width,
            height,
            stride,
            format: Format::Rgba8,
        }
        .byte_len()?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(total)
            .map_err(|_| raster::Error::Allocation)?;
        let bands = self.render_rgba8_bands(viewport, size, band_rows, cancel, |surface| {
            pixels.extend_from_slice(surface.bytes());
        })?;
        Ok((pixels, bands))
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
        let mut mask: Option<Rc<Surface>> = None;
        let mut stack = Vec::new();
        let mut mask_budget = 16 * 1024 * 1024usize;
        let mut hidden_forms = 0;
        for (i, task) in self.tasks().iter().enumerate() {
            cancel.check().map_err(|_| Cancelled)?;
            // A page's final clip does not apply to its annotations.
            if prepared.is_some_and(|p| i == p.overlay_start) {
                mask = None;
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
                Operation::Save | Operation::BeginForm { .. } => stack.push(mask.clone()),
                Operation::Restore | Operation::EndForm => mask = stack.pop().ok_or(InvalidPath)?,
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
                    mask = Some(Rc::new(next));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_size_rejects_zero_and_non_finite_dimensions() {
        for size in [
            [0., 10.],
            [10., 0.],
            [-1., 10.],
            [f64::NAN, 10.],
            [10., f64::INFINITY],
        ] {
            let viewport = Viewport {
                forward: Affine::IDENTITY,
                inverse: Affine::IDENTITY,
                size,
            };
            assert_eq!(
                viewport.bounded_size(Viewport::MAX_EDGE, Viewport::MAX_PIXELS),
                Err(Error::Invalid)
            );
        }
    }
}
