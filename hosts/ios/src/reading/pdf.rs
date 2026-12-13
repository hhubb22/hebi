use super::{Hits, Invalid, Result, failed};
use hebi::{
    locator::Anchor,
    pdf::{
        Bootstrap, Page,
        graphics::{
            Viewport,
            glyphs::{Extraction, TextLayer},
        },
    },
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
    page: Page,
    layout: PageLayout,
    cancel: &Cancellation,
) -> Result<(PageSurface, Hits)> {
    let fitted = Viewport::fit(
        &page,
        [layout.width, layout.height],
        layout.zoom,
        layout.rotation,
        layout.dpr,
    )
    .map_err(|e| match e {
        hebi::pdf::Error::Invalid | hebi::pdf::Error::Limit => Invalid,
        other => failed(other),
    })?;
    let viewport = fitted.viewport;
    let [width, height] = fitted.size;
    let (list, text) = pdf
        .glyphs(&page, Extraction::Allowed, cancel)
        .map_err(failed)?;
    let prepared = pdf.prepare_page(&page, list, cancel).map_err(failed)?;
    let (rgba, tiles) = prepared
        .render_rgba8(&viewport, fitted.size, 256, cancel)
        .map_err(failed)?;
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
    let xref = pdf
        .latest_revision()
        .ok_or_else(|| failed("missing revision"))?;
    let surface = PageSurface {
        page: page.reference.0,
        header: pdf.header().0,
        physical_xref: pdf.physical(xref).map_err(failed)?.0,
        glyphs,
        width,
        height,
        stride: width * 4,
        dpr: fitted.dpr,
        tiles,
        matrix: viewport.transform().0.to_vec(),
        details: metadata::details(pdf, &page, &prepared, cancel)
            .map_err(failed)?
            .to_string(),
        rgba,
    };
    let position = Anchor::pdf_page(page.reference);
    Ok((
        surface,
        Hits {
            position,
            pdf: Some(Layer { viewport, text }),
        },
    ))
}
