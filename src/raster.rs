//! CPU reference rasterizer. Device coordinates start at the top left.
//! Rows run downward. Source and destination RGBA use straight alpha.

mod path;
pub use path::{FillRule, Paint, PathCommand, Point};
pub(crate) use path::{MAX_COMMANDS, MAX_DASH};

use crate::source::Cancellation;
use std::ops::Range;

type Edge = [[i64; 2]; 2];

fn check(cancel: &Cancellation) -> Result<(), Error> {
    cancel.check().map_err(|_| Error::Cancelled)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Rgba8,
    Gray8,
}

impl Format {
    fn channels(self) -> usize {
        match self {
            Self::Rgba8 => 4,
            Self::Gray8 => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    /// Bytes per row, including padding.
    pub stride: usize,
    pub format: Format,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Empty,
    Overflow,
    Stride,
    Length,
    InvalidPath,
    LimitExceeded,
    Cancelled,
    Allocation,
}

impl Layout {
    /// Reserve this many bytes before allocating a surface.
    pub fn byte_len(self) -> Result<usize, Error> {
        if self.width == 0 || self.height == 0 {
            return Err(Error::Empty);
        }
        let row = (self.width as usize)
            .checked_mul(self.format.channels())
            .ok_or(Error::Overflow)?;
        if self.stride < row {
            return Err(Error::Stride);
        }
        self.stride
            .checked_mul(self.height as usize)
            .filter(|&len| len <= isize::MAX as usize)
            .ok_or(Error::Overflow)
    }
}

#[derive(Clone, Copy)]
struct ActiveEdge {
    start_row: u32,
    end_row: u32,
    x: i64,
    r: i64,
    step_x: i64,
    step_r: i64,
    d: i64,
    delta: i32,
}

/// Exclusive ownership of the complete allocation, including row padding.
pub struct Surface {
    layout: Layout,
    bytes: Box<[u8]>,
    origin: [u32; 2],
    raw_edges: Vec<Edge>,
    edges: Vec<ActiveEdge>,
    active: Vec<ActiveEdge>,
    crossings: Vec<(u32, i32)>,
}

pub(crate) struct Clip<'a> {
    pub bounds: [Range<u32>; 2],
    /// Optional binary mask in tightly packed tile-local coordinates.
    pub mask: Option<&'a [u8]>,
}

/// Maps (x,y) to (a*x + c*y + e, b*x + d*y + f).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f64; 6]);

impl Affine {
    pub const IDENTITY: Self = Self([1., 0., 0., 1., 0., 0.]);

    pub fn apply(self, [x, y]: Point) -> Point {
        let [a, b, c, d, e, f] = self.0;
        [a * x + c * y + e, b * x + d * y + f]
    }

    /// Apply `local` first, then this transform.
    pub fn concat(self, local: Self) -> Self {
        let [a, b, c, d, _, _] = self.0;
        let [u, v, w, x, y, z] = local.0;
        let [e, f] = self.apply([y, z]);
        Self([
            a * u + c * v,
            b * u + d * v,
            a * w + c * x,
            b * w + d * x,
            e,
            f,
        ])
    }

    fn map(self, p: Point) -> Result<[i64; 2], Error> {
        let point = self.apply(p);
        // Bound coordinates before fixed-point conversion and edge products.
        if !point.iter().all(|v| v.abs() <= u32::MAX as f64) {
            return Err(Error::InvalidPath);
        }
        Ok(point.map(|v| (v * 256.).round() as i64))
    }
}

impl Surface {
    pub fn new(layout: Layout, bytes: Box<[u8]>) -> Result<Self, Error> {
        if layout.byte_len()? != bytes.len() {
            return Err(Error::Length);
        }
        Ok(Self {
            layout,
            bytes,
            origin: [0, 0],
            raw_edges: Vec::new(),
            edges: Vec::new(),
            active: Vec::new(),
            crossings: Vec::new(),
        })
    }

    /// Position this tile on the device. Use the same transform, clip and
    /// complete path as for the full image, including off-tile segments.
    pub fn with_origin(mut self, origin: [u32; 2]) -> Self {
        self.origin = origin;
        self
    }

    pub fn origin(&self) -> [u32; 2] {
        self.origin
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Box<[u8]> {
        self.bytes
    }

    /// Fill one implicitly closed polygon using the even-odd rule. The clip
    /// is half-open in device pixels. Samples lie at pixel centers. All
    /// validation and scratch allocation precede writes to the surface.
    pub fn fill(
        &mut self,
        path: &[[f64; 2]],
        transform: Affine,
        clip: [Range<u32>; 2],
        rgba: [u8; 4],
    ) -> Result<(), Error> {
        if path.len() < 3 {
            return Err(Error::InvalidPath);
        }
        let commands = path.iter().enumerate().map(|(i, &p)| {
            if i == 0 {
                PathCommand::MoveTo(p)
            } else {
                PathCommand::LineTo(p)
            }
        });
        let cancel = Cancellation::default();
        let rule = FillRule::EvenOdd;
        path::edges(
            commands,
            Paint::Fill(rule),
            transform,
            &cancel,
            &mut self.raw_edges,
        )?;
        self.scan_solid(
            rule,
            Clip {
                bounds: clip,
                mask: None,
            },
            rgba,
            &cancel,
        )
    }

    /// Paint one compound path. Clip ranges are half-open device coordinates.
    /// Invalid or excessive geometry fails before painting. Discard the tile
    /// on cancellation: scan conversion can stop after partial writes.
    pub fn draw_path(
        &mut self,
        commands: &[PathCommand],
        paint: Paint<'_>,
        transform: Affine,
        clip: [Range<u32>; 2],
        rgba: [u8; 4],
        cancel: &Cancellation,
    ) -> Result<(), Error> {
        self.draw_clipped(
            commands,
            paint,
            transform,
            Clip {
                bounds: clip,
                mask: None,
            },
            rgba,
            cancel,
        )
    }

    pub(crate) fn draw_clipped(
        &mut self,
        commands: &[PathCommand],
        paint: Paint<'_>,
        transform: Affine,
        clip: Clip<'_>,
        rgba: [u8; 4],
        cancel: &Cancellation,
    ) -> Result<(), Error> {
        path::edges(
            commands.iter().copied(),
            paint,
            transform,
            cancel,
            &mut self.raw_edges,
        )?;
        let rule = match paint {
            Paint::Fill(rule) => rule,
            Paint::Stroke { .. } | Paint::Hairline { .. } => FillRule::NonZero,
        };
        self.scan_solid(rule, clip, rgba, cancel)
    }

    /// Sample at global pixel centers, with the same edge rules as a solid fill.
    pub(crate) fn draw_sampled(
        &mut self,
        commands: &[PathCommand],
        transform: Affine,
        clip: Clip<'_>,
        sample: impl Fn(Point) -> [u8; 4],
        cancel: &Cancellation,
    ) -> Result<(), Error> {
        let rule = FillRule::NonZero;
        path::edges(
            commands.iter().copied(),
            Paint::Fill(rule),
            transform,
            cancel,
            &mut self.raw_edges,
        )?;
        self.scan_sampled(rule, clip, sample, cancel)
    }

    fn validate_clip(&self, clip: &Clip<'_>, cancel: &Cancellation) -> Result<(), Error> {
        check(cancel)?;
        let expected = self.layout.width as usize * self.layout.height as usize;
        if clip.mask.is_some_and(|m| m.len() != expected) {
            return Err(Error::Length);
        }
        Ok(())
    }

    fn scan_solid(
        &mut self,
        rule: FillRule,
        clip: Clip<'_>,
        rgba: [u8; 4],
        cancel: &Cancellation,
    ) -> Result<(), Error> {
        self.validate_clip(&clip, cancel)?;
        if rgba[3] == 0 {
            return Ok(());
        }
        match (self.layout.format, rgba[3] == 255) {
            (Format::Gray8, true) => {
                let value = luma(rgba);
                self.scan_with(rule, clip, cancel, |span, _, _, span_mask| {
                    fill_gray_opaque(span, value, span_mask, cancel)
                })
            }
            (Format::Gray8, false) => {
                let a = u32::from(rgba[3]);
                let src_term = u32::from(luma(rgba)) * a + 127;
                let inv_a = 255 - a;
                self.scan_with(rule, clip, cancel, |span, _, _, span_mask| {
                    fill_gray_translucent(span, src_term, inv_a, span_mask, cancel)
                })
            }
            (Format::Rgba8, true) => self.scan_with(rule, clip, cancel, |span, _, _, span_mask| {
                fill_rgba_opaque(span, rgba, span_mask, cancel)
            }),
            (Format::Rgba8, false) => {
                let [r, g, b, a] = rgba.map(u32::from);
                let a255 = a * 255;
                let inv_a = 255 - a;
                let premul = [r * a255, g * a255, b * a255];
                self.scan_with(rule, clip, cancel, |span, _, _, span_mask| {
                    fill_rgba_translucent(span, rgba, premul, a255, inv_a, span_mask, cancel)
                })
            }
        }
    }

    fn scan_sampled(
        &mut self,
        rule: FillRule,
        clip: Clip<'_>,
        sample: impl Fn(Point) -> [u8; 4],
        cancel: &Cancellation,
    ) -> Result<(), Error> {
        self.validate_clip(&clip, cancel)?;
        let ox = f64::from(self.origin[0]);
        let channels = self.layout.format.channels();
        self.scan_with(rule, clip, cancel, |span, row, col, span_mask| {
            let y = f64::from(row) + 0.5;
            let mut x = ox + col as f64 + 0.5;
            let blend_at = |pixel: &mut [u8], x: f64| {
                let rgba = sample([x, y]);
                if rgba[3] != 0 {
                    over(pixel, rgba);
                }
            };
            for_each_span_chunk(span, channels, span_mask, cancel, |block, mblock| {
                if let Some(mblock) = mblock {
                    for (pixel, &mv) in block.chunks_exact_mut(channels).zip(mblock) {
                        if mv != 0 {
                            blend_at(pixel, x);
                        }
                        x += 1.;
                    }
                } else {
                    for pixel in block.chunks_exact_mut(channels) {
                        blend_at(pixel, x);
                        x += 1.;
                    }
                }
            })
        })
    }

    fn scan_with(
        &mut self,
        rule: FillRule,
        Clip {
            bounds: [xs, ys],
            mask,
        }: Clip<'_>,
        cancel: &Cancellation,
        mut fill_span: impl FnMut(&mut [u8], u32, usize, Option<&[u8]>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let [ox, oy] = self.origin;
        let left = xs.start.max(ox);
        let right = xs.end.min(ox.saturating_add(self.layout.width));
        let clip_y_start = ys.start.max(oy);
        let clip_y_end = ys.end.min(oy.saturating_add(self.layout.height));
        if self.raw_edges.is_empty() || left >= right || clip_y_start >= clip_y_end {
            return Ok(());
        }

        self.edges.clear();
        self.active.clear();
        self.crossings.clear();
        self.edges
            .try_reserve(self.raw_edges.len())
            .map_err(|_| Error::Allocation)?;

        let y_min = i64::from(clip_y_start);
        let y_max = i64::from(clip_y_end);
        for &[a, b] in &self.raw_edges {
            if a[1] == b[1] {
                continue;
            }
            let ([x0, y0], [x1, y1], delta) = if a[1] < b[1] { (a, b, 1) } else { (b, a, -1) };
            let start_row = (y0 + 127).div_euclid(256).max(y_min);
            let end_row = (y1 + 127).div_euclid(256).min(y_max);
            if start_row >= end_row {
                continue;
            }
            // First pixel whose center is at or to the right of the edge:
            // ceil((x_intersection - 128) / 256) = floor((num + D - 1) / D), D = 256 * dy.
            let dy = y1 - y0;
            let dx = x1 - x0;
            let d = 256 * dy;
            let sample0 = i128::from(start_row) * 256 + 128;
            let n0 = i128::from(x0 - 128) * i128::from(dy)
                + i128::from(dx) * (sample0 - i128::from(y0))
                + i128::from(d - 1);
            let d128 = i128::from(d);
            let x = n0.div_euclid(d128) as i64;
            let r = n0.rem_euclid(d128) as i64;
            let step_x = dx.div_euclid(dy);
            let step_r = 256 * dx.rem_euclid(dy);
            self.edges.push(ActiveEdge {
                start_row: start_row as u32,
                end_row: end_row as u32,
                x,
                r,
                step_x,
                step_r,
                d,
                delta,
            });
        }
        if self.edges.is_empty() {
            return Ok(());
        }
        self.active
            .try_reserve(self.edges.len())
            .map_err(|_| Error::Allocation)?;
        self.crossings
            .try_reserve(self.edges.len())
            .map_err(|_| Error::Allocation)?;
        self.edges.sort_unstable_by_key(|e| e.start_row);

        let width = self.layout.width as usize;
        let stride = self.layout.stride;
        let channels = self.layout.format.channels();
        let left_i64 = i64::from(left);
        let right_i64 = i64::from(right);
        let mut next_edge = 0usize;
        let mut row = self.edges[0].start_row;

        while next_edge < self.edges.len() || !self.active.is_empty() {
            if self.active.is_empty() {
                row = self.edges[next_edge].start_row;
            }
            check(cancel)?;
            while next_edge < self.edges.len() && self.edges[next_edge].start_row == row {
                self.active.push(self.edges[next_edge]);
                next_edge += 1;
            }
            self.crossings.clear();
            let mut i = 0;
            while i < self.active.len() {
                let e = &mut self.active[i];
                let cx = e.x.clamp(left_i64, right_i64) as u32;
                self.crossings.push((cx, e.delta));
                if row + 1 >= e.end_row {
                    self.active.swap_remove(i);
                } else {
                    e.x += e.step_x;
                    e.r += e.step_r;
                    if e.r >= e.d {
                        e.r -= e.d;
                        e.x += 1;
                    }
                    i += 1;
                }
            }
            self.crossings.sort_unstable_by_key(|&(x, _)| x);
            let row_start = (row - oy) as usize * stride;
            let mut start = row_start;
            let mut winding = 0i32;
            for &(x, delta) in &self.crossings {
                let end = row_start + (x - ox) as usize * channels;
                let inside = match rule {
                    FillRule::EvenOdd => winding % 2 != 0,
                    FillRule::NonZero => winding != 0,
                };
                if inside && start < end {
                    let col = (start - row_start) / channels;
                    let span_mask = mask.map(|m| {
                        let m_start = (row - oy) as usize * width + col;
                        let len = (end - start) / channels;
                        &m[m_start..m_start + len]
                    });
                    fill_span(&mut self.bytes[start..end], row, col, span_mask)?;
                }
                winding += delta;
                start = end;
            }
            if !self.active.is_empty() {
                row += 1;
            }
        }
        check(cancel)
    }
}

const SPAN_CHUNK_PIXELS: usize = 4096;

#[inline]
fn luma([r, g, b, _]: [u8; 4]) -> u8 {
    ((77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b) + 128) >> 8) as u8
}

#[inline(always)]
fn for_each_span_chunk(
    span: &mut [u8],
    channels: usize,
    span_mask: Option<&[u8]>,
    cancel: &Cancellation,
    mut f: impl FnMut(&mut [u8], Option<&[u8]>),
) -> Result<(), Error> {
    let chunk_bytes = SPAN_CHUNK_PIXELS * channels;
    if let Some(m) = span_mask {
        for (block, mblock) in span
            .chunks_mut(chunk_bytes)
            .zip(m.chunks(SPAN_CHUNK_PIXELS))
        {
            check(cancel)?;
            f(block, Some(mblock));
        }
    } else {
        for block in span.chunks_mut(chunk_bytes) {
            check(cancel)?;
            f(block, None);
        }
    }
    Ok(())
}

#[inline(always)]
fn fill_span_pixels<const N: usize>(
    span: &mut [u8],
    span_mask: Option<&[u8]>,
    cancel: &Cancellation,
    mut paint: impl FnMut(&mut [u8; N]),
) -> Result<(), Error> {
    for_each_span_chunk(span, N, span_mask, cancel, |block, mblock| {
        let pixels = block.as_chunks_mut::<N>().0;
        if let Some(mblock) = mblock {
            for (px, &mv) in pixels.iter_mut().zip(mblock) {
                if mv != 0 {
                    paint(px);
                }
            }
        } else {
            for px in pixels {
                paint(px);
            }
        }
    })
}

fn fill_gray_opaque(
    span: &mut [u8],
    value: u8,
    span_mask: Option<&[u8]>,
    cancel: &Cancellation,
) -> Result<(), Error> {
    for_each_span_chunk(span, 1, span_mask, cancel, |block, mblock| {
        if let Some(mblock) = mblock {
            for (dst, &mv) in block.iter_mut().zip(mblock) {
                if mv != 0 {
                    *dst = value;
                }
            }
        } else {
            block.fill(value);
        }
    })
}

fn fill_gray_translucent(
    span: &mut [u8],
    src_term: u32,
    inv_a: u32,
    span_mask: Option<&[u8]>,
    cancel: &Cancellation,
) -> Result<(), Error> {
    fill_span_pixels::<1>(span, span_mask, cancel, |[dst]| {
        *dst = ((src_term + u32::from(*dst) * inv_a) / 255) as u8;
    })
}

fn fill_rgba_opaque(
    span: &mut [u8],
    rgba: [u8; 4],
    span_mask: Option<&[u8]>,
    cancel: &Cancellation,
) -> Result<(), Error> {
    fill_span_pixels::<4>(span, span_mask, cancel, |px| {
        *px = rgba;
    })
}

#[inline(always)]
fn blend_rgba_translucent(
    px: &mut [u8; 4],
    rgba: [u8; 4],
    [ra, ga, ba]: [u32; 3],
    a255: u32,
    inv_a: u32,
) {
    if px[3] == 0 {
        *px = rgba;
    } else {
        let old = u32::from(px[3]) * inv_a;
        let alpha = a255 + old;
        let half = alpha >> 1;
        px[0] = ((ra + u32::from(px[0]) * old + half) / alpha) as u8;
        px[1] = ((ga + u32::from(px[1]) * old + half) / alpha) as u8;
        px[2] = ((ba + u32::from(px[2]) * old + half) / alpha) as u8;
        px[3] = ((alpha + 127) / 255) as u8;
    }
}

fn fill_rgba_translucent(
    span: &mut [u8],
    rgba: [u8; 4],
    premul: [u32; 3],
    a255: u32,
    inv_a: u32,
    span_mask: Option<&[u8]>,
    cancel: &Cancellation,
) -> Result<(), Error> {
    fill_span_pixels::<4>(span, span_mask, cancel, |px| {
        blend_rgba_translucent(px, rgba, premul, a255, inv_a);
    })
}

// Source-over in encoded sRGB channels. Gray8 is opaque with integer luma.
fn over(dst: &mut [u8], src: [u8; 4]) {
    let [r, g, b, a] = src.map(u32::from);
    if let [gray] = dst {
        let value = u32::from(luma(src));
        *gray = ((value * a + u32::from(*gray) * (255 - a) + 127) / 255) as u8;
        return;
    }
    let old = u32::from(dst[3]) * (255 - a);
    let alpha = a * 255 + old;
    for (out, c) in dst.iter_mut().zip([r, g, b]) {
        *out = ((c * a * 255 + u32::from(*out) * old + alpha / 2) / alpha) as u8;
    }
    dst[3] = ((alpha + 127) / 255) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn rect_commands(w: f64, h: f64) -> [PathCommand; 5] {
        [
            PathCommand::MoveTo([0., 0.]),
            PathCommand::LineTo([w, 0.]),
            PathCommand::LineTo([w, h]),
            PathCommand::LineTo([0., h]),
            PathCommand::Close,
        ]
    }

    #[test]
    fn draw_clipped_masked_and_unmasked_gray8_and_rgba8() {
        let cmds = rect_commands(4., 2.);
        let mask = [1, 0, 1, 0, 0, 1, 0, 1];
        let cancel = Cancellation::default();

        // Gray8: opaque and translucent, unmasked and masked.
        let gray_layout = Layout {
            width: 4,
            height: 2,
            stride: 4,
            format: Format::Gray8,
        };
        let mut gray = Surface::new(gray_layout, vec![20; 8].into()).unwrap();
        let opaque = [255, 0, 0, 255];
        let translucent = [0, 255, 0, 128];
        gray.draw_clipped(
            &cmds,
            Paint::Fill(FillRule::NonZero),
            Affine::IDENTITY,
            Clip {
                bounds: [0..4, 0..2],
                mask: None,
            },
            opaque,
            &cancel,
        )
        .unwrap();
        assert_eq!(gray.bytes(), &[luma(opaque); 8]);

        gray.draw_clipped(
            &cmds,
            Paint::Fill(FillRule::NonZero),
            Affine::IDENTITY,
            Clip {
                bounds: [0..4, 0..2],
                mask: Some(&mask),
            },
            translucent,
            &cancel,
        )
        .unwrap();
        let mut expected_gray = [luma(opaque); 8];
        for (dst, &mv) in expected_gray.iter_mut().zip(&mask) {
            if mv != 0 {
                over(std::slice::from_mut(dst), translucent);
            }
        }
        assert_eq!(gray.bytes(), &expected_gray);

        // Masked opaque Gray8 leaves unmasked pixels untouched.
        let mut gray_masked_opaque = Surface::new(gray_layout, vec![10; 8].into()).unwrap();
        gray_masked_opaque
            .draw_clipped(
                &cmds,
                Paint::Fill(FillRule::NonZero),
                Affine::IDENTITY,
                Clip {
                    bounds: [0..4, 0..2],
                    mask: Some(&mask),
                },
                opaque,
                &cancel,
            )
            .unwrap();
        let expected_masked_opaque: Vec<u8> = mask
            .iter()
            .map(|&mv| if mv != 0 { luma(opaque) } else { 10 })
            .collect();
        assert_eq!(
            gray_masked_opaque.bytes(),
            expected_masked_opaque.as_slice()
        );

        // Rgba8: translucent over transparent (dst[3] == 0) and non-zero pixels, unmasked and masked.
        let rgba_layout = Layout {
            width: 4,
            height: 2,
            stride: 16,
            format: Format::Rgba8,
        };
        let mut rgba_surface = Surface::new(rgba_layout, vec![0; 32].into()).unwrap();
        let base = [10, 20, 200, 128];
        let overlay = [220, 40, 10, 128];
        let solid = [5, 15, 25, 255];

        // Unmasked translucent over transparent destination.
        rgba_surface
            .draw_clipped(
                &cmds,
                Paint::Fill(FillRule::NonZero),
                Affine::IDENTITY,
                Clip {
                    bounds: [0..4, 0..2],
                    mask: None,
                },
                base,
                &cancel,
            )
            .unwrap();
        let mut expected_rgba = [0u8; 32];
        for px in expected_rgba.as_chunks_mut::<4>().0 {
            over(px, base);
        }
        assert_eq!(rgba_surface.bytes(), &expected_rgba);

        // Masked translucent over non-zero destination.
        rgba_surface
            .draw_clipped(
                &cmds,
                Paint::Fill(FillRule::NonZero),
                Affine::IDENTITY,
                Clip {
                    bounds: [0..4, 0..2],
                    mask: Some(&mask),
                },
                overlay,
                &cancel,
            )
            .unwrap();
        for (px, &mv) in expected_rgba.as_chunks_mut::<4>().0.iter_mut().zip(&mask) {
            if mv != 0 {
                over(px, overlay);
            }
        }
        assert_eq!(rgba_surface.bytes(), &expected_rgba);

        // Masked opaque Rgba8.
        rgba_surface
            .draw_clipped(
                &cmds,
                Paint::Fill(FillRule::NonZero),
                Affine::IDENTITY,
                Clip {
                    bounds: [0..4, 0..2],
                    mask: Some(&mask),
                },
                solid,
                &cancel,
            )
            .unwrap();
        for (px, &mv) in expected_rgba.as_chunks_mut::<4>().0.iter_mut().zip(&mask) {
            if mv != 0 {
                *px = solid;
            }
        }
        assert_eq!(rgba_surface.bytes(), &expected_rgba);
    }

    #[test]
    fn draw_sampled_masked_and_unmasked_skips_zero_mask_and_advances_x() {
        let cmds = rect_commands(4., 2.);
        let mask = [0, 1, 0, 1, 1, 0, 1, 0];
        let cancel = Cancellation::default();
        let sample_color = |[x, y]: Point| -> [u8; 4] {
            let xi = x.floor() as u8;
            let yi = y.floor() as u8;
            [xi * 40, yi * 80, 120, 192]
        };

        for format in [Format::Gray8, Format::Rgba8] {
            let channels = format.channels();
            let layout = Layout {
                width: 4,
                height: 2,
                stride: 4 * channels,
                format,
            };

            // Unmasked draw_sampled.
            let mut unmasked = Surface::new(layout, vec![30; 8 * channels].into()).unwrap();
            let mut expected_unmasked = vec![30u8; 8 * channels];
            unmasked
                .draw_sampled(
                    &cmds,
                    Affine::IDENTITY,
                    Clip {
                        bounds: [0..4, 0..2],
                        mask: None,
                    },
                    sample_color,
                    &cancel,
                )
                .unwrap();
            for y in 0..2usize {
                for x in 0..4usize {
                    let i = (y * 4 + x) * channels;
                    over(
                        &mut expected_unmasked[i..i + channels],
                        sample_color([x as f64 + 0.5, y as f64 + 0.5]),
                    );
                }
            }
            assert_eq!(unmasked.bytes(), expected_unmasked.as_slice());

            // Masked draw_sampled: skips sample() when mv == 0 and still advances x.
            let mut masked = Surface::new(layout, vec![30; 8 * channels].into()).unwrap();
            let mut expected_masked = vec![30u8; 8 * channels];
            let visited = RefCell::new(Vec::new());
            masked
                .draw_sampled(
                    &cmds,
                    Affine::IDENTITY,
                    Clip {
                        bounds: [0..4, 0..2],
                        mask: Some(&mask),
                    },
                    |pt| {
                        visited.borrow_mut().push(pt);
                        sample_color(pt)
                    },
                    &cancel,
                )
                .unwrap();
            let mut expected_visited = Vec::new();
            for y in 0..2usize {
                for x in 0..4usize {
                    let idx = y * 4 + x;
                    if mask[idx] != 0 {
                        let pt = [x as f64 + 0.5, y as f64 + 0.5];
                        expected_visited.push(pt);
                        let i = idx * channels;
                        over(&mut expected_masked[i..i + channels], sample_color(pt));
                    }
                }
            }
            assert_eq!(*visited.borrow(), expected_visited);
            assert_eq!(masked.bytes(), expected_masked.as_slice());
        }
    }

    #[test]
    fn draw_sampled_and_solid_span_multiple_chunks() {
        let width = SPAN_CHUNK_PIXELS as u32 + 17;
        let cmds = rect_commands(f64::from(width), 1.);
        let cancel = Cancellation::default();
        let mask: Vec<u8> = (0..width as usize).map(|i| u8::from(i % 2 == 0)).collect();
        let layout = Layout {
            width,
            height: 1,
            stride: width as usize,
            format: Format::Gray8,
        };

        let mut solid = Surface::new(layout, vec![0; width as usize].into()).unwrap();
        solid
            .draw_clipped(
                &cmds,
                Paint::Fill(FillRule::NonZero),
                Affine::IDENTITY,
                Clip {
                    bounds: [0..width, 0..1],
                    mask: Some(&mask),
                },
                [255, 255, 255, 255],
                &cancel,
            )
            .unwrap();
        let expected_solid: Vec<u8> = mask
            .iter()
            .map(|&mv| if mv != 0 { 255 } else { 0 })
            .collect();
        assert_eq!(solid.bytes(), expected_solid.as_slice());

        let mut sampled = Surface::new(layout, vec![0; width as usize].into()).unwrap();
        sampled
            .draw_sampled(
                &cmds,
                Affine::IDENTITY,
                Clip {
                    bounds: [0..width, 0..1],
                    mask: Some(&mask),
                },
                |[x, _]| {
                    let v = (x.floor() as u32 % 251) as u8;
                    [v, v, v, 255]
                },
                &cancel,
            )
            .unwrap();
        let expected_sampled: Vec<u8> = (0..width as usize)
            .map(|i| {
                if mask[i] != 0 {
                    let v = (i as u32 % 251) as u8;
                    luma([v, v, v, 255])
                } else {
                    0
                }
            })
            .collect();
        assert_eq!(sampled.bytes(), expected_sampled.as_slice());
    }

    #[test]
    fn validate_clip_orders_cancelled_before_length_even_when_transparent() {
        let layout = Layout {
            width: 2,
            height: 2,
            stride: 8,
            format: Format::Rgba8,
        };
        let cmds = rect_commands(2., 2.);
        let bad_mask = [1u8; 3];
        let good_mask = [1u8; 4];
        let transparent = [255, 0, 0, 0];

        let mut surface = Surface::new(layout, vec![9; 16].into()).unwrap();

        // Cancelled takes precedence over bad mask length and transparent paint.
        let cancelled = Cancellation::default();
        cancelled.cancel();
        assert_eq!(
            surface.draw_clipped(
                &cmds,
                Paint::Fill(FillRule::NonZero),
                Affine::IDENTITY,
                Clip {
                    bounds: [0..2, 0..2],
                    mask: Some(&bad_mask),
                },
                transparent,
                &cancelled,
            ),
            Err(Error::Cancelled)
        );
        assert_eq!(
            surface.scan_solid(
                FillRule::NonZero,
                Clip {
                    bounds: [0..2, 0..2],
                    mask: Some(&bad_mask),
                },
                transparent,
                &cancelled,
            ),
            Err(Error::Cancelled)
        );

        // Bad mask length still errors when alpha == 0.
        let active = Cancellation::default();
        assert_eq!(
            surface.draw_clipped(
                &cmds,
                Paint::Fill(FillRule::NonZero),
                Affine::IDENTITY,
                Clip {
                    bounds: [0..2, 0..2],
                    mask: Some(&bad_mask),
                },
                transparent,
                &active,
            ),
            Err(Error::Length)
        );
        assert_eq!(
            surface.draw_sampled(
                &cmds,
                Affine::IDENTITY,
                Clip {
                    bounds: [0..2, 0..2],
                    mask: Some(&bad_mask),
                },
                |_| [255; 4],
                &active,
            ),
            Err(Error::Length)
        );

        // Valid mask with alpha == 0 succeeds without modifying surface bytes.
        surface
            .draw_clipped(
                &cmds,
                Paint::Fill(FillRule::NonZero),
                Affine::IDENTITY,
                Clip {
                    bounds: [0..2, 0..2],
                    mask: Some(&good_mask),
                },
                transparent,
                &active,
            )
            .unwrap();
        assert_eq!(surface.bytes(), &[9; 16]);
    }

    #[test]
    fn over_gray8_matches_luma() {
        let samples = [
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [37, 189, 241, 128],
            [200, 100, 50, 1],
            [12, 234, 56, 254],
        ];
        for src in samples {
            for init in [0u8, 77, 128, 255] {
                let mut dst = [init];
                over(&mut dst, src);
                let a = u32::from(src[3]);
                let expected =
                    ((u32::from(luma(src)) * a + u32::from(init) * (255 - a) + 127) / 255) as u8;
                assert_eq!(dst[0], expected, "src={src:?} init={init}");
            }
        }
    }
}
