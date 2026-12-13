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

/// Exclusive ownership of the complete allocation, including row padding.
pub struct Surface {
    layout: Layout,
    bytes: Box<[u8]>,
    origin: [u32; 2],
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
        let edges = path::edges(commands, Paint::Fill(rule), transform, &cancel)?;
        self.scan(
            &edges,
            rule,
            Clip {
                bounds: clip,
                mask: None,
            },
            |_| rgba,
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
        let edges = path::edges(commands.iter().copied(), paint, transform, cancel)?;
        let rule = match paint {
            Paint::Fill(rule) => rule,
            Paint::Stroke { .. } | Paint::Hairline { .. } => FillRule::NonZero,
        };
        self.scan(&edges, rule, clip, |_| rgba, cancel)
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
        let edges = path::edges(
            commands.iter().copied(),
            Paint::Fill(rule),
            transform,
            cancel,
        )?;
        self.scan(&edges, rule, clip, sample, cancel)
    }

    fn scan(
        &mut self,
        edges: &[Edge],
        rule: FillRule,
        Clip {
            bounds: [xs, ys],
            mask,
        }: Clip<'_>,
        color: impl Fn(Point) -> [u8; 4],
        cancel: &Cancellation,
    ) -> Result<(), Error> {
        check(cancel)?;
        let width = self.layout.width as usize;
        if mask.is_some_and(|m| m.len() != width * self.layout.height as usize) {
            return Err(Error::Length);
        }
        let [ox, oy] = self.origin;
        let left = xs.start.max(ox);
        let right = xs.end.min(ox.saturating_add(self.layout.width));
        if edges.is_empty() || left >= right {
            return Ok(());
        }
        let mut top = i64::MAX;
        let mut bottom = i64::MIN;
        for &[a, b] in edges {
            top = top.min(a[1]).min(b[1]);
            bottom = bottom.max(a[1]).max(b[1]);
        }
        let first = ys.start.max(oy).max(top.div_euclid(256).max(0) as u32);
        let last = ys
            .end
            .min(oy.saturating_add(self.layout.height))
            .min((bottom.div_euclid(256) + 1).clamp(0, u32::MAX as i64) as u32);
        if first >= last {
            return Ok(());
        }
        let mut crossings = Vec::new();
        crossings
            .try_reserve_exact(edges.len())
            .map_err(|_| Error::Allocation)?;
        let channels = self.layout.format.channels();
        for row in first..last {
            check(cancel)?;
            let sample = i64::from(row) * 256 + 128;
            crossings.clear();
            for &[a, b] in edges {
                let ([x0, y0], [x1, y1], delta) = if a[1] < b[1] { (a, b, 1) } else { (b, a, -1) };
                if !(y0..y1).contains(&sample) {
                    continue;
                }
                // First pixel whose center is at or to the right of the edge.
                // Evaluate ceil((x_intersection - 128) / 256) without floats.
                let dy = i128::from(y1 - y0);
                let num = i128::from(x0 - 128) * dy + i128::from(x1 - x0) * i128::from(sample - y0);
                let x = -(-num).div_euclid(256 * dy);
                crossings.push((x.clamp(i128::from(left), i128::from(right)) as u32, delta));
            }
            crossings.sort_unstable();
            let row_start = (row - oy) as usize * self.layout.stride;
            let mut start = row_start;
            let mut winding = 0i32;
            for &(x, delta) in &crossings {
                let end = row_start + (x - ox) as usize * channels;
                let inside = match rule {
                    FillRule::EvenOdd => winding % 2 != 0,
                    FillRule::NonZero => winding != 0,
                };
                if inside {
                    let col = (start - row_start) / channels;
                    let mut i = (row - oy) as usize * width + col;
                    let mut x = f64::from(ox) + col as f64 + 0.5;
                    for block in self.bytes[start..end].chunks_mut(4096 * channels) {
                        check(cancel)?;
                        for pixel in block.chunks_exact_mut(channels) {
                            if mask.is_none_or(|m| m[i] != 0) {
                                let rgba = color([x, f64::from(row) + 0.5]);
                                if rgba[3] != 0 {
                                    over(pixel, rgba);
                                }
                            }
                            x += 1.;
                            i += 1;
                        }
                    }
                }
                winding += delta;
                start = end;
            }
        }
        check(cancel)
    }
}

// Source-over in encoded sRGB channels. Gray8 is opaque with integer luma.
fn over(dst: &mut [u8], src: [u8; 4]) {
    let [r, g, b, a] = src.map(u32::from);
    if let [gray] = dst {
        let value = (77 * r + 150 * g + 29 * b + 128) >> 8;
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
