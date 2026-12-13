//! Opaque 8-bit PDF image XObjects. Decode once, never per tile.

use super::*;
use crate::raster::{self, Clip, Surface};

#[derive(Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub color_space: ColorSpace,
    /// Tightly packed Gray8 or RGB8 rows, top first.
    pub samples: Vec<u8>,
}

impl Interpreter<'_, '_> {
    pub(super) fn images(&mut self, tasks: &[Task]) -> Result<BTreeMap<ObjectRef, Image>> {
        let mut images = BTreeMap::new();
        let mut encoded = self.pdf.limits.section_bytes;
        for task in tasks {
            self.cancel.check()?;
            if let Operation::Image { reference, .. } = task.operation
                && task.state.visible
                && let std::collections::btree_map::Entry::Vacant(entry) = images.entry(reference)
            {
                entry.insert(self.image(reference, &mut encoded)?);
            }
        }
        Ok(images)
    }

    fn image(&mut self, id: ObjectRef, encoded: &mut usize) -> Result<Image> {
        let Object::Stream { dictionary, .. } =
            self.pdf
                .read_object(id, &mut self.references, self.cancel)?
        else {
            return Err(Error::Invalid);
        };
        charge(&mut self.resource_bytes, dictionary.len())?;
        let dict = Cursor(&dictionary).dict()?;
        if dict.get(b"/Subtype") != Some(b"/Image") {
            return Err(Error::Invalid);
        }
        if !matches!(dict.get(b"/ImageMask"), None | Some(b"false" | b"null"))
            || [b"/SMask".as_slice(), b"/Mask", b"/Decode"]
                .iter()
                .any(|key| dict.get(key).is_some_and(|v| v != b"null"))
        {
            return Err(Error::Unsupported);
        }
        let mut field = |key: &[u8]| self.resolve(dict.get(key).ok_or(Error::Invalid)?, Some(id));
        let (color_space, channels) = match field(b"/ColorSpace")?.as_slice() {
            b"/DeviceGray" => (ColorSpace::DeviceGray, 1),
            b"/DeviceRGB" => (ColorSpace::DeviceRgb, 3),
            _ => return Err(Error::Unsupported),
        };
        let mut number = |key: &[u8]| Cursor(&field(key)?).number();
        if number(b"/BitsPerComponent")? != 8 {
            return Err(Error::Unsupported);
        }
        let width = u32::try_from(number(b"/Width")?)?;
        let height = u32::try_from(number(b"/Height")?)?;
        if width == 0 || height == 0 {
            return Err(Error::Invalid);
        }
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(channels))
            .ok_or(Error::Bounds)?;
        let length = number(b"/Length")?.try_into()?;
        charge(encoded, length)?;
        charge(&mut self.content_bytes, len)?;
        let samples = self.pdf.stream(id, self.cancel)?.data;
        if samples.len() != len {
            return Err(Error::Bounds);
        }
        Ok(Image {
            width,
            height,
            color_space,
            samples,
        })
    }
}

impl Image {
    pub(super) fn draw(
        &self,
        surface: &mut Surface,
        matrix: Affine,
        clip: Clip<'_>,
        cancel: &Cancellation,
    ) -> std::result::Result<(), raster::Error> {
        // Invert from the top-left image origin. Computing 1 - v after
        // division would round some exact row boundaries into the prior row.
        let [a, b, c, d, e, f] = matrix.concat(Affine([1., 0., 0., -1., 0., 1.])).0;
        let det = a * d - b * c;
        if !det.is_finite() || !det.recip().is_finite() {
            return Err(raster::Error::InvalidPath);
        }
        // Quantised scan edges can put a sample just beyond the unit square.
        let index = |t: f64, n: u32| ((t * f64::from(n) / det) as u32).min(n - 1) as usize;
        let sample = |[x, y]: Point| {
            let (x, y) = (x - e, y - f);
            let col = index(x * d - y * c, self.width);
            let row = index(y * a - x * b, self.height);
            let i = row * self.width as usize + col;
            match self.color_space {
                ColorSpace::DeviceGray => {
                    let g = self.samples[i];
                    [g, g, g, 255]
                }
                ColorSpace::DeviceRgb => {
                    let j = i * 3;
                    [
                        self.samples[j],
                        self.samples[j + 1],
                        self.samples[j + 2],
                        255,
                    ]
                }
            }
        };
        surface.draw_sampled(&rectangle([0., 0., 1., 1.]), matrix, clip, sample, cancel)
    }
}
