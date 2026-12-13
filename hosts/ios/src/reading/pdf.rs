use super::{Hits, Invalid, Result, failed};
use hebi::{
    locator::{Anchor, PdfPoint},
    pdf::{
        Bootstrap, Page,
        graphics::{
            Viewport,
            glyphs::{Extraction, TextLayer},
        },
    },
    raster::{Format, Layout, Surface},
    source::Cancellation,
};

#[path = "../../../pdf_details.rs"]
mod metadata;

pub(super) struct Layer {
    pub viewport: Viewport,
    pub text: TextLayer,
}

#[derive(uniffi::Record)]
pub struct PageLayout {
    pub width: f64,
    pub height: f64,
    pub zoom: f64,
    pub rotation: u16,
    pub dpr: f64,
}

#[derive(uniffi::Record)]
pub struct PixelPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(uniffi::Record)]
pub struct PageGlyph {
    pub text: String,
    pub stream: u32,
    pub index: u32,
    pub quad: Vec<PixelPoint>,
    pub origin: Vec<f64>,
    pub mcid: Option<u32>,
}

#[derive(uniffi::Record)]
pub struct PageSurface {
    pub page: u32,
    pub header: u64,
    pub physical_xref: u64,
    pub glyphs: Vec<PageGlyph>,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub dpr: f64,
    pub tiles: u32,
    pub rgba: Vec<u8>,
    pub matrix: Vec<f64>,
    pub details: String,
}

pub(super) fn render(
    pdf: &Bootstrap<'_>,
    mut page: Page,
    layout: PageLayout,
    cancel: &Cancellation,
) -> Result<(PageSurface, Hits)> {
    if !matches!(layout.rotation, 0 | 90 | 180 | 270)
        || ![layout.width, layout.height, layout.dpr, layout.zoom]
            .iter()
            .all(|n| n.is_finite() && *n > 0.)
    {
        return Err(Invalid);
    }
    page.rotation = (page.rotation + layout.rotation) % 360;
    let natural = Viewport::new(&page, 1., 1.).map_err(failed)?.size();
    let scale = layout.zoom * (layout.width / natural[0]).min(layout.height / natural[1]);
    let [w, h] = natural.map(|n| n * scale);
    let dpr = layout
        .dpr
        .min((8_000_000. / (w * h)).sqrt())
        .min(8192. / w.max(h));
    let viewport = Viewport::new(&page, scale, dpr).map_err(failed)?;
    let [width, height] = viewport.size().map(|n| n.ceil() as u32);
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 8 << 20 {
        return Err(Invalid);
    }
    let (list, text) = pdf
        .glyphs(&page, Extraction::Allowed, cancel)
        .map_err(failed)?;
    let prepared = pdf.prepare_page(&page, list, cancel).map_err(failed)?;
    let stride = width as usize * 4;
    let mut rgba = Vec::with_capacity(stride * height as usize);
    let mut tiles = 0;
    for y in (0..height).step_by(256) {
        let tile = Layout {
            width,
            height: (height - y).min(256),
            stride,
            format: Format::Rgba8,
        };
        let bytes = vec![255; tile.byte_len().map_err(failed)?];
        let mut surface = Surface::new(tile, bytes.into())
            .map_err(failed)?
            .with_origin([0, y]);
        prepared
            .render(&mut surface, &viewport, cancel)
            .map_err(failed)?;
        rgba.extend_from_slice(surface.bytes());
        tiles += 1;
    }
    let glyphs = text
        .glyphs()
        .iter()
        .map(|g| PageGlyph {
            text: g.unicode.unwrap_or(char::REPLACEMENT_CHARACTER).to_string(),
            stream: g.stream.0,
            index: g.index,
            origin: g.origin.to_vec(),
            mcid: g.marked.map(|m| m.mcid),
            quad: g
                .quad
                .iter()
                .map(|p| {
                    let [x, y] = viewport.to_tile(*p, [0, 0]);
                    PixelPoint { x, y }
                })
                .collect(),
        })
        .collect();
    let surface = PageSurface {
        page: page.reference.0,
        header: pdf.header().0,
        physical_xref: pdf.physical(pdf.revisions()[0]).map_err(failed)?.0,
        glyphs,
        width,
        height,
        stride: stride as u32,
        dpr,
        tiles,
        matrix: viewport.transform().0.to_vec(),
        details: metadata::details(pdf, &page, &prepared, cancel)
            .map_err(failed)?
            .to_string(),
        rgba,
    };
    let position = Anchor::Pdf {
        start: PdfPoint {
            page: page.reference,
            destination: None,
            quads: vec![],
            structure: None,
            mcid: None,
            glyph: None,
        },
        end: None,
    };
    Ok((
        surface,
        Hits {
            position,
            pdf: Some(Layer { viewport, text }),
        },
    ))
}
