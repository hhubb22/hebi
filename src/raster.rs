//! CPU reference rasterizer. Device coordinates start at the top left.
//! Rows run downward. Source and destination RGBA use straight alpha.

use std::ops::Range;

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
}

/// Maps (x,y) to (a*x + c*y + e, b*x + d*y + f).
#[derive(Clone, Copy, Debug)]
pub struct Affine(pub [f64; 6]);

impl Affine {
    pub const IDENTITY: Self = Self([1., 0., 0., 1., 0., 0.]);

    fn map(self, [x, y]: [f64; 2]) -> Result<[i64; 2], Error> {
        let [a, b, c, d, e, f] = self.0;
        let point = [a * x + c * y + e, b * x + d * y + f];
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
        Ok(Self { layout, bytes })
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
        let mut vertices = Vec::new();
        vertices
            .try_reserve_exact(path.len())
            .map_err(|_| Error::Allocation)?;
        let mut crossings = Vec::new();
        crossings
            .try_reserve_exact(path.len())
            .map_err(|_| Error::Allocation)?;
        let mut top = i64::MAX;
        let mut bottom = i64::MIN;
        for &point in path {
            let [x, y] = transform.map(point)?;
            top = top.min(y);
            bottom = bottom.max(y);
            vertices.push([x, y]);
        }
        let [xs, ys] = clip;
        let right = xs.end.min(self.layout.width);
        let first = ys.start.max(top.div_euclid(256).max(0) as u32);
        let last = ys
            .end
            .min(self.layout.height)
            .min((bottom.div_euclid(256) + 1).clamp(0, u32::MAX as i64) as u32);
        if xs.start >= right || rgba[3] == 0 {
            return Ok(());
        }
        let channels = self.layout.format.channels();
        for row in first..last {
            let sample = i64::from(row) * 256 + 128;
            crossings.clear();
            let mut prev = vertices[vertices.len() - 1];
            for &next in &vertices {
                let ([x0, y0], [x1, y1]) = if prev[1] <= next[1] {
                    (prev, next)
                } else {
                    (next, prev)
                };
                prev = next;
                if !(y0..y1).contains(&sample) {
                    continue;
                }
                // First pixel whose center is at or to the right of the edge.
                // Evaluate ceil((x_intersection - 128) / 256) without floats.
                let dy = i128::from(y1 - y0);
                let num = i128::from(x0 - 128) * dy + i128::from(x1 - x0) * i128::from(sample - y0);
                let x = -(-num).div_euclid(256 * dy);
                crossings.push(x.clamp(i128::from(xs.start), i128::from(right)) as usize);
            }
            crossings.sort_unstable();
            let offset = row as usize * self.layout.stride;
            for pair in crossings.as_chunks::<2>().0 {
                let span =
                    &mut self.bytes[offset + pair[0] * channels..offset + pair[1] * channels];
                for pixel in span.chunks_exact_mut(channels) {
                    over(pixel, rgba);
                }
            }
        }
        Ok(())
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
