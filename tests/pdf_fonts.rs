#[path = "../examples/pdf_font_probe/fixture.rs"]
mod fixture;

use fixture::{CHARTER, SANS, document, raster};
use hebi::pdf::{
    Bootstrap, Error,
    font::{Font, Limits, Source},
};
use hebi::raster::PathCommand::*;
use hebi::source::{Cancellation, MemorySource, ReadError};

const SUBSTITUTE: Source = Source::Substitute {
    requested: "Helvetica",
    actual: "LiberationSans",
};

fn load(source: &MemorySource, resource: &str, limits: Limits) -> Result<Font, Error> {
    let c = Cancellation::default();
    let pdf = Bootstrap::open(source, &c, Default::default())?;
    let page = pdf.page_tree(&c)?.page(0, &c)?;
    pdf.simple_font(&page.resources, resource.as_bytes(), limits, &c)
}

fn direct(pdf: &Bootstrap<'_>, body: &str) -> Result<Font, Error> {
    let resources = format!("<</Font<</F<</Type/Font{body}>>>>>>");
    pdf.simple_font(
        resources.as_bytes(),
        b"/F",
        Limits::default(),
        &Cancellation::default(),
    )
}

// Independent vectors from FontTools T1Font/TTFont and PointInsidePen; see docs/pdf-fonts.md.
#[test]
fn real_programs_select_named_glyphs_and_keep_both_contours() {
    let source = document(CHARTER, SANS);
    for (resource, origin, upem, gid, advance, initial, right) in [
        (
            "/Charter",
            Source::EmbeddedType1,
            1000.,
            48,
            731.,
            [366., 688.],
            49,
        ),
        (
            "/Sans",
            Source::EmbeddedTrueType,
            2048.,
            50,
            1593.,
            [1495., 711.],
            56,
        ),
    ] {
        let font = load(&source, resource, Limits::default()).unwrap();
        assert_eq!(font.source(), origin);
        // Type 1 parses FontMatrix operands at single precision. 1/2048 is exact.
        let scale = f64::from(1_f32 / upem);
        assert_eq!(font.font_matrix().0, [scale, 0., 0., scale, 0., 0.]);
        let o = font.glyph(b'A').unwrap(); // /Differences maps A to /O.
        assert!(!o.missing);
        assert_eq!((o.id, o.design_advance, o.width), (gid, advance, 501.5));
        assert_eq!(o.path[0], MoveTo(initial));
        assert_eq!(o.path.iter().filter(|cmd| matches!(cmd, Close)).count(), 2);
        assert_eq!(
            o.path.iter().filter(|cmd| matches!(cmd, MoveTo(_))).count(),
            2
        );
        if origin == Source::EmbeddedType1 {
            assert_eq!(o.path[1], CubicTo([280., 688.], [205., 658.], [145., 600.]));
        } else {
            assert_eq!(o.path[1], QuadTo([1495., 490.], [1410.5, 324.]));
        }
        let surface = raster(&font);
        let pixel = |x: usize, y: usize| surface.bytes()[64 * y + x];
        for (x, y) in [(7, 34), (right, 34), (30, 7), (30, 59)] {
            assert_eq!(pixel(x, y), 255, "{resource} ink at {x},{y}");
        }
        for (x, y) in [(0, 34), (63, 34), (30, 34), (30, 12)] {
            assert_eq!(pixel(x, y), 0, "{resource} paper at {x},{y}");
        }
        assert_eq!(pixel(49, 34), if right == 49 { 255 } else { 0 });
    }
}

#[test]
fn win_ansi_differences_spaces_and_missing_glyphs_do_not_change_pdf_metrics() {
    let source = document(CHARTER, SANS);
    for (resource, space, a, quote, acute, notdef_width) in [
        ("/Charter", 1, 34, 104, 185, 278.),
        ("/Sans", 3, 36, 10, 171, 1536.),
    ] {
        let font = load(&source, resource, Limits::default()).unwrap();
        let blank = font.glyph(b'B').unwrap();
        assert!(blank.path.is_empty() && !blank.missing);
        assert_eq!((blank.id, blank.width), (space, 0.));
        let missing = font.glyph(b'C').unwrap();
        assert!(missing.missing);
        assert_eq!(
            (missing.id, missing.width, missing.design_advance),
            (0, 401., notdef_width)
        );
        assert_eq!(font.glyph(255).unwrap().id, a);
        assert_eq!(font.glyph(39).unwrap().id, quote);
        assert_eq!(font.glyph(0xa0).unwrap().id, space);
        let accented = font.glyph(0xe9).unwrap();
        assert_eq!((accented.id, accented.width), (acute, 239.));
        assert!(!accented.path.is_empty());
        let euro = font.glyph(0x80).unwrap();
        assert_eq!(euro.missing, resource == "/Charter");
        assert_eq!(euro.id, if euro.missing { 0 } else { 2088 });
    }
}

#[test]
fn no_encoding_uses_program_mapping_and_named_mac_roman_is_not_win_ansi() {
    let source = document(CHARTER, SANS);
    let pdf = Bootstrap::open(&source, &Cancellation::default(), Default::default()).unwrap();
    let charter = direct(&pdf, "/Subtype/Type1/BaseFont/CharterBT-Roman/FontDescriptor 8 0 R/FirstChar 39/LastChar 39/Widths[201]").unwrap();
    assert_eq!(charter.glyph(39).unwrap().id, 8); // StandardEncoding quoteright.
    assert!(charter.glyph(0x80).unwrap().missing);
    let sans = "/Subtype/TrueType/BaseFont/LiberationSans/FontDescriptor 9 0 R/FirstChar 128/LastChar 128/Widths[667]";
    let mac = direct(&pdf, &format!("{sans}/Encoding/MacRomanEncoding")).unwrap();
    assert_eq!(mac.glyph(0x80).unwrap().id, 134); // Adieresis.
    assert_eq!(mac.glyph(0x8e).unwrap().id, 171);
    assert!(mac.glyph(173).unwrap().missing);
    let mac_dict = direct(
        &pdf,
        &format!("{sans}/Encoding<</BaseEncoding/MacRomanEncoding>>"),
    )
    .unwrap();
    assert_eq!(mac_dict.glyph(173).unwrap().id, 2043); // StandardEncoding guilsinglright.
    assert_eq!(direct(&pdf, sans).unwrap().glyph(0x80).unwrap().id, 134); // Built-in (1,0).
}

#[test]
fn helvetica_substitution_uses_pdf_displacements_even_for_missing_or_empty_glyphs() {
    let source = document(CHARTER, SANS);
    let font = load(&source, "/Legacy", Limits::default()).unwrap();
    assert_eq!(font.source(), SUBSTITUTE);
    let advances = (*b"ABCD").map(|code| font.glyph(code).unwrap().width);
    assert_eq!(advances, [501.5, 0., 401., 239.]);
    assert_eq!(advances.iter().sum::<f64>() * 20. / 1000., 22.83);
    let embedded = load(&source, "/Sans", Limits::default()).unwrap();
    assert_eq!(font.glyph(b'A').unwrap(), embedded.glyph(b'A').unwrap());
    let pdf = Bootstrap::open(&source, &Cancellation::default(), Default::default()).unwrap();
    let legacy = direct(&pdf, "/Subtype/Type1/BaseFont/Helvetica/ToUnicode 999 0 R").unwrap();
    assert_eq!(legacy.source(), SUBSTITUTE);
    assert_eq!(legacy.glyph(b' ').unwrap().width, 278.);
    assert_eq!(legacy.glyph(b'O').unwrap().width, 778.);
    assert_eq!(legacy.glyph(39).unwrap().id, 2021);
    assert!(legacy.glyph(0x80).unwrap().missing);
}

#[test]
fn reject_damaged_programs_and_partial_paths_instead_of_substituting() {
    let source = document(&CHARTER[..1510], &SANS[..64]);
    for name in ["/Charter", "/Sans"] {
        assert!(matches!(
            load(&source, name, Limits::default()),
            Err(Error::Invalid)
        ));
    }
    let pdf = Bootstrap::open(&source, &Cancellation::default(), Default::default()).unwrap();
    let bad = direct(
        &pdf,
        "/Subtype/Type1/BaseFont/Helvetica/FontDescriptor 8 0 R/FirstChar 65/LastChar 65/Widths[500]",
    );
    assert!(matches!(bad, Err(Error::Invalid)));

    // A truncated private dictionary can contain many complete glyphs, including .notdef.
    let source = document(&CHARTER[..24000], SANS);
    assert!(matches!(
        load(&source, "/Charter", Limits::default()),
        Err(Error::Invalid)
    ));

    // FontTools locates O's glyf record at byte 34308. Corrupt only that record.
    let mut sans = SANS.to_vec();
    sans[34308..34310].copy_from_slice(&(-2_i16).to_be_bytes());
    // Replace O's endchar with a number in the Type 1 program. Keep all lengths intact.
    let mut charter = CHARTER.to_vec();
    let private = &mut charter[1504..1504 + 32825];
    let mut plain = pdfrum_type1::decrypt(private, pdfrum_type1::EEXEC_SEED, 0);
    let header = b"/O 112 RD ";
    let start = plain
        .windows(header.len())
        .position(|w| w == header)
        .unwrap()
        + header.len();
    plain[start + 111] ^= 14 ^ 139;
    private.copy_from_slice(&pdfrum_type1::encrypt(&plain, pdfrum_type1::EEXEC_SEED));
    let source = document(&charter, &sans);
    for name in ["/Charter", "/Sans"] {
        let font = load(&source, name, Limits::default()).unwrap();
        assert_eq!(font.glyph(b'A'), Err(Error::Invalid));
        assert!(!font.glyph(255).unwrap().missing);
    }
}

#[test]
fn program_and_path_limits_are_independent() {
    let source = document(CHARTER, SANS);
    let pdf = Bootstrap::open(
        &source,
        &Cancellation::default(),
        hebi::pdf::Limits {
            decoded_bytes: 64,
            ..Default::default()
        },
    )
    .unwrap();
    // The direct Helvetica dictionary fits by itself, but not with its nested values.
    assert!(matches!(
        direct(&pdf, "/Subtype/Type1/BaseFont/Helvetica"),
        Err(Error::Limit)
    ));
    for (name, bytes) in [("/Charter", 34849), ("/Sans", 410820), ("/Legacy", 410820)] {
        let mut limits = Limits {
            program_bytes: bytes - 1,
            ..Limits::default()
        };
        assert!(matches!(load(&source, name, limits), Err(Error::Limit)));
        limits.program_bytes += 1;
        let commands = load(&source, name, limits)
            .unwrap()
            .glyph(b'A')
            .unwrap()
            .path
            .len();
        limits.glyph_commands = commands - 1;
        let font = load(&source, name, limits).unwrap();
        assert_eq!(font.glyph(b'A'), Err(Error::Limit));
        assert!(font.glyph(b'B').unwrap().path.is_empty());
        limits.glyph_commands += 1;
        assert_eq!(
            load(&source, name, limits)
                .unwrap()
                .glyph(b'A')
                .unwrap()
                .path
                .len(),
            commands
        );
    }
}

#[test]
fn unsupported_types_and_malformed_resources_are_not_missing_glyphs() {
    let source = document(CHARTER, SANS);
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(&source, &cancel, Default::default()).unwrap();
    for body in [
        "/Subtype/Type0/BaseFont/Helvetica",
        "/Subtype/Type3",
        "/Subtype/Type1/BaseFont/Other",
        "/Subtype/Type1/BaseFont/Helvetica/Encoding/MacExpertEncoding",
        "/Subtype/Type1/BaseFont/Helvetica/FontDescriptor<</FontFile3 14 0 R>>",
    ] {
        assert!(
            matches!(direct(&pdf, body), Err(Error::Unsupported)),
            "{body}"
        );
    }
    for bad in [
        "/FirstChar 65/LastChar 66/Widths[1]",
        "/FirstChar 65/LastChar 65/Widths[1 2]",
        "/FirstChar 65/LastChar 65/Widths[1e9]",
        "/Widths[500]",
        "/Encoding<</Differences[/A]>>",
        "/Encoding<</Differences[255 /A /B]>>",
        "/Encoding<</Differences[1 /#G1]>>",
        "/Encoding<</Differences[65]>>",
        "/FontDescriptor 8 1 R",
    ] {
        assert!(
            matches!(
                direct(&pdf, &format!("/Subtype/Type1/BaseFont/Helvetica{bad}")),
                Err(Error::Invalid)
            ),
            "{bad}"
        );
    }
    cancel.cancel();
    assert!(matches!(
        pdf.simple_font(b"<<>>", b"/F", Limits::default(), &cancel),
        Err(Error::Read(ReadError::Cancelled))
    ));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn standard_examples_use_the_latest_descriptor_even_for_an_out_of_range_space() {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_PDF_EXAMPLES").unwrap());
    for (file, space) in [
        ("Simple PDF 2.0 file.pdf", 0.),
        ("PDF 2.0 with offset start.pdf", 278.),
        ("PDF 2.0 via incremental save.pdf", 278.),
    ] {
        let source =
            MemorySource::from_file(dir.join(file), 1 << 20, &Cancellation::default()).unwrap();
        let font = load(&source, "/F1", Limits::default()).unwrap();
        assert_eq!(font.source(), SUBSTITUTE);
        assert_eq!(font.glyph(b' ').unwrap().width, space, "{file}");
        assert_eq!(font.glyph(b'W').unwrap().width, 944.);
    }
}
