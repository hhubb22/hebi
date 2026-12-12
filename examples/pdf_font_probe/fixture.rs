//! The same self-contained page exercises both Rust targets. No system fonts.
use hebi::pdf::font::Font;
use hebi::raster::{Affine, FillRule, Format, Layout, Paint, Surface};
use hebi::source::{Cancellation, MemorySource};
use std::io::Write;

pub const CHARTER: &[u8] = include_bytes!("../../tests/fixtures/type1/c0648bt_.pfb");
pub const SANS: &[u8] = include_bytes!("../../assets/fonts/LiberationSans-Regular.ttf");

pub fn document(charter: &[u8], sans: &[u8]) -> MemorySource {
    let t1 = pdfrum_type1::font_file(charter);
    let mut data = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |body: &str, stream: Option<&[u8]>| {
        offsets.push(data.len());
        writeln!(data, "{} 0 obj", offsets.len()).unwrap();
        if let Some(bytes) = stream {
            writeln!(data, "<</Length {} {body}>>\nstream", bytes.len()).unwrap();
            data.extend_from_slice(bytes);
            writeln!(data, "\nendstream").unwrap();
        } else {
            writeln!(data, "{body}").unwrap();
        }
        writeln!(data, "endobj").unwrap();
    };
    object("<</Type/Catalog/Pages 2 0 R>>", None);
    object(
        "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 64 64]/Resources<</Font 4 0 R>>>>",
        None,
    );
    object("<</Type/Page/Parent 2 0 R>>", None);
    object("<</Charter 5 0 R/Sans 6 0 R/Legacy 7 0 R>>", None);
    for (subtype, base, descriptor) in [
        ("Type1", "CharterBT-Roman", 8),
        ("TrueType", "LiberationSans", 9),
        ("Type1", "Helvetica", 10),
    ] {
        object(
            &format!(
                "<</Type/Font/Subtype/{subtype}/BaseFont/{base}/FontDescriptor {descriptor} 0 R/FirstChar 65/LastChar 67/Widths 11 0 R/Encoding 12 0 R>>"
            ),
            None,
        );
    }
    object(
        "<</Type/FontDescriptor/Flags 32/MissingWidth 239/FontFile 14 0 R>>",
        None,
    );
    object(
        "<</Type/FontDescriptor/Flags 32/MissingWidth 239/FontFile2 15 0 R>>",
        None,
    );
    object("<</Type/FontDescriptor/Flags 32/MissingWidth 239>>", None);
    // Deliberately different from all three intrinsic metrics.
    object("[501.5 0 401]", None);
    object(
        "<</Type/Encoding/BaseEncoding/WinAnsiEncoding/Differences 13 0 R>>",
        None,
    );
    object("[65 /#4F /space /uniE001 255 /A]", None);
    object(
        &format!(
            "/Length1 {}/Length2 {}/Length3 {}",
            t1.length1, t1.length2, t1.length3
        ),
        Some(&t1.program),
    );
    object(&format!("/Length1 {}", sans.len()), Some(sans));
    let xref = data.len();
    let size = offsets.len() + 1;
    writeln!(data, "xref\n0 {size}\n0000000000 65535 f\r").unwrap();
    for offset in offsets {
        writeln!(data, "{offset:010} 00000 n\r").unwrap();
    }
    writeln!(
        data,
        "trailer\n<</Root 1 0 R/Size {size}>>\nstartxref\n{xref}\n%%EOF"
    )
    .unwrap();
    MemorySource::new(data)
}

pub fn raster(font: &Font) -> Surface {
    let layout = Layout {
        width: 64,
        height: 64,
        stride: 64,
        format: Format::Gray8,
    };
    let mut surface = Surface::new(layout, vec![0; 4096].into()).unwrap();
    let [a, b, c, d, e, f] = font.font_matrix().0;
    let transform = Affine([80. * a, -80. * b, 80. * c, -80. * d, 80. * e, 60. - 80. * f]);
    surface
        .draw_path(
            &font.glyph(b'A').unwrap().path,
            Paint::Fill(FillRule::NonZero),
            transform,
            [0..64, 0..64],
            [255; 4],
            &Cancellation::default(),
        )
        .unwrap();
    surface
}
