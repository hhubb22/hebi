use super::{Result, error};
use hebi::{
    pdf::graphics::{PreparedPage, Viewport},
    raster::{Format, Layout, Surface},
    source::Cancellation,
};

#[path = "../../hosts/pdf_details.rs"]
mod metadata;
pub(super) use metadata::details;

pub(super) fn paint(
    prepared: &PreparedPage,
    viewport: &Viewport,
    width: u32,
    height: u32,
    rows: u32,
    cancel: &Cancellation,
) -> Result<Vec<u8>> {
    let stride = width as usize * 4;
    let mut pixels = Vec::with_capacity(stride * height as usize);
    for y in (0..height).step_by(rows as usize) {
        let tile = Layout {
            width,
            height: (height - y).min(rows),
            stride,
            format: Format::Rgba8,
        };
        let bytes = vec![255; tile.byte_len().map_err(error)?];
        let mut surface = Surface::new(tile, bytes.into())
            .map_err(error)?
            .with_origin([0, y]);
        prepared
            .render(&mut surface, viewport, cancel)
            .map_err(error)?;
        pixels.extend_from_slice(surface.bytes());
    }
    Ok(pixels)
}
