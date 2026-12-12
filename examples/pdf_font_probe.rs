//! Compare the same Gray8 glyphs, selection and widths on native and wasm32.
#[path = "pdf_font_probe/fixture.rs"]
mod fixture;

use hebi::pdf::{Bootstrap, font::Source};
use hebi::source::Cancellation;

// SAFETY: This standalone example exports a unique symbol with no pointer arguments.
#[unsafe(no_mangle)]
pub extern "C" fn pdf_font_probe() -> u32 {
    let cancel = Cancellation::default();
    let source = fixture::document(fixture::CHARTER, fixture::SANS);
    let pdf = Bootstrap::open(&source, &cancel, Default::default()).unwrap();
    let page = pdf.page_tree(&cancel).unwrap().page(0, &cancel).unwrap();
    let mut output = crc32fast::Hasher::new();
    for (name, expected) in [
        ("/Charter", Source::EmbeddedType1),
        ("/Sans", Source::EmbeddedTrueType),
        (
            "/Legacy",
            Source::Substitute {
                requested: "Helvetica",
                actual: "LiberationSans",
            },
        ),
    ] {
        let font = pdf
            .simple_font(
                &page.resources,
                name.as_bytes(),
                Default::default(),
                &cancel,
            )
            .unwrap();
        assert_eq!(font.source(), expected);
        for code in [b'A', b'B', b'C', 0x80, 0xe9] {
            let glyph = font.glyph(code).unwrap();
            output.update(&glyph.id.to_le_bytes());
            output.update(&[glyph.missing.into()]);
            output.update(&glyph.width.to_le_bytes());
            output.update(&glyph.design_advance.to_le_bytes());
        }
        output.update(fixture::raster(&font).bytes());
    }
    output.finalize()
}

fn main() {
    println!("{:08x}", pdf_font_probe());
}
