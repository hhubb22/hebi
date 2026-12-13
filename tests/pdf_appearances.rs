#[path = "support/pdf.rs"]
mod pdf;

use hebi::pdf::graphics::{
    ColorSpace, MarkedContent, Operation, PreparedPage, Viewport, glyphs::Extraction,
};
use hebi::pdf::{Bootstrap, Error, Limits, Page};
use hebi::raster::{self, Format, Layout, Surface};
use hebi::source::{ByteSource, Cancellation, MemorySource, ReadError};
use pdf::document;

const CATALOG: &str = "<</Type/Catalog/Pages 2 0 R>>";
const PAGES: &str = "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 12 8]/Resources<<>>>>";
const PAGE: &str = "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</XObject<</I 5 0 R>>>>>>";
const GRAY: &str = "/Subtype/Image/ColorSpace/DeviceGray/BitsPerComponent 8";
const WHITE: [u8; 4] = [255; 4];
const YELLOW: [u8; 4] = [255, 255, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn stream(dict: &str, data: &str) -> String {
    format!(
        "<</Length {}{dict}>>\nstream\n{data}\nendstream",
        data.len()
    )
}

fn prepare(source: &MemorySource, limits: Limits) -> Result<(Page, PreparedPage), Error> {
    let c = Cancellation::default();
    let pdf = Bootstrap::open(source, &c, limits)?;
    let page = pdf.page_tree(&c)?.page(0, &c)?;
    let list = pdf.display_list(&page, &c)?;
    let prepared = pdf.prepare_page(&page, list, &c)?;
    Ok((page, prepared))
}

fn tile(
    page: &PreparedPage,
    view: &Viewport,
    origin: [u32; 2],
    [width, height]: [u32; 2],
    format: Format,
) -> Surface {
    let channels = if format == Format::Rgba8 { 4 } else { 1 };
    let stride = width as usize * channels + 3;
    let layout = Layout {
        width,
        height,
        stride,
        format,
    };
    let mut surface = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into())
        .unwrap()
        .with_origin(origin);
    page.render(&mut surface, view, &Cancellation::default())
        .unwrap();
    for row in surface.bytes().chunks_exact(stride) {
        assert_eq!(&row[stride - 3..], &[255; 3]);
    }
    surface
}

fn pixel(surface: &Surface, x: usize, y: usize) -> [u8; 4] {
    let i = surface.layout().stride * y + x * 4;
    surface.bytes()[i..i + 4].try_into().unwrap()
}

fn example(name: &str) -> MemorySource {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_PDF_EXAMPLES").unwrap());
    MemorySource::from_file(dir.join(name), 1 << 20, &Cancellation::default()).unwrap()
}

// PDF Association, pdf20examples c20f2c1, CC BY-SA 4.0; see docs/m1-fixtures.md.
#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn real_logo_glyphs_and_default_off_forms_share_the_same_tiles() {
    let source = example("pdf20-utf8-test.pdf");
    let c = Cancellation::default();
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    let page = pdf.page_tree(&c).unwrap().page(0, &c).unwrap();
    assert_eq!(page.reference, (12, 0));
    let (list, text) = pdf.glyphs(&page, Extraction::Allowed, &c).unwrap();
    assert_eq!(text.glyphs()[0].marked.unwrap().structure, Some((20, 0)));
    let prepared = pdf.prepare_page(&page, list, &c).unwrap();
    let image = prepared.image((19, 0)).unwrap();
    assert_eq!((image.width, image.height), (468, 234));
    assert_eq!(image.color_space, ColorSpace::DeviceRgb);
    assert_eq!(image.samples.len(), 468 * 234 * 3);
    assert_eq!(crc32fast::hash(&image.samples), 0x3575319a);
    let mut calls = vec![];
    for task in prepared.tasks() {
        match task.operation {
            Operation::Image { reference, .. } => {
                assert_eq!(task.stream, (15, 0));
                assert_eq!(
                    task.state.marked,
                    Some(MarkedContent {
                        page: page.reference,
                        form: None,
                        mcid: 4,
                        structure: Some((24, 0))
                    })
                );
                assert_eq!(task.state.ctm.apply([0., 0.]), [72., 590.]);
                assert_eq!(task.state.ctm.apply([1., 1.]), [247.7, 677.85]);
                calls.push((reference.0, task.state.visible));
            }
            Operation::BeginForm { reference, .. } => calls.push((reference.0, task.state.visible)),
            _ => (),
        }
    }
    assert_eq!(calls, [(19, true), (17, false), (18, false)]);
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let full = tile(&prepared, &view, [0; 2], [596, 842], Format::Rgba8);
    assert!((84..104).any(|y| (72..250).any(|x| pixel(&full, x, y) == [0, 0, 0, 255])));
    assert_eq!(pixel(&full, 76, 209), [196, 60, 67, 255]);
    assert_eq!(pixel(&full, 121, 177), [188, 139, 43, 255]);
    assert_eq!(pixel(&full, 106, 209), [68, 130, 157, 255]);
    assert_eq!(pixel(&full, 204, 201), [28, 28, 26, 255]);
    assert_eq!(pixel(&full, 100, 600), WHITE);
    assert_eq!(pixel(&full, 300, 400), WHITE);
    let cropped = tile(&prepared, &view, [97, 169], [160, 101], Format::Rgba8);
    for y in 0..101 {
        for x in 0..160 {
            assert_eq!(pixel(&cropped, x, y), pixel(&full, x + 97, y + 169));
        }
    }
    let tight = Limits {
        decoded_bytes: image.samples.len() - 1,
        ..Limits::default()
    };
    assert_eq!(prepare(&source, tight).unwrap_err(), Error::Limit);

    // Change only the default configuration in a private copy. Keep all
    // offsets, page operators, clipping rectangles and Form bytes unchanged.
    let mut bytes = source.read(0..source.size(), &c).unwrap();
    let at = bytes.windows(4).position(|w| w == b"/OFF").unwrap();
    bytes[at..at + 4].copy_from_slice(b"/ON ");
    let (_, on) = prepare(&MemorySource::new(bytes), Limits::default()).unwrap();
    let both = tile(&on, &view, [0; 2], [596, 842], Format::Rgba8);
    assert_eq!(pixel(&both, 100, 600), RED);
    assert_eq!(pixel(&both, 274, 540), RED);
    assert_eq!(pixel(&both, 275, 540), BLUE);
    assert_eq!(pixel(&both, 559, 400), BLUE);
    assert_eq!(pixel(&both, 560, 400), WHITE);
    assert_eq!(pixel(&both, 300, 281), WHITE);
    assert_eq!(pixel(&both, 300, 282), BLUE);
}

#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn real_annotation_only_page_has_a_normal_appearance_and_a_thai_hit() {
    let source = example("PDF 2.0 UTF-8 string and annotation.pdf");
    let c = Cancellation::default();
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    let page = pdf.page_tree(&c).unwrap().page(0, &c).unwrap();
    assert_eq!(page.reference, (5, 0));
    assert!(pdf.page_contents(page.reference, &c).unwrap().is_empty());
    let (list, text) = pdf.glyphs(&page, Extraction::Allowed, &c).unwrap();
    assert!(list.tasks().is_empty() && text.glyphs().is_empty());
    let prepared = pdf.prepare_page(&page, list, &c).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let surface = tile(&prepared, &view, [98, 158], [304, 40], Format::Rgba8);
    for y in 0..40 {
        for x in 0..304 {
            let inside = (2..302).contains(&x) && (2..38).contains(&y);
            assert_eq!(pixel(&surface, x, y), if inside { YELLOW } else { WHITE });
        }
    }
    let point = view.to_user([152., 20.], surface.origin());
    assert_eq!(point, [250., 218.]);
    let note = prepared.hit_test(point).unwrap();
    assert_eq!(note.reference, Some((2, 0)));
    assert_eq!(note.normal_appearance, Some((3, 0)));
    assert_eq!(note.contents.as_ref().unwrap().text, "ไฮไลต์ข้อความ");
    assert_eq!(note.rect, [100., 200., 400., 236.]);
    assert_eq!(
        note.quads,
        [[[100., 200.], [400., 200.], [400., 236.], [100., 236.]]]
    );
    assert_eq!(prepared.hit_test([99., 218.]), None);
    assert_eq!(prepared.hit_test([f64::NAN, 218.]), None);
}

#[test]
fn scanned_gray_page_is_available_as_top_down_ocr_rows_and_rotated_tiles() {
    // A page containing only one image, no text or vector commands.
    let rows = [
        "............",
        ".#..#.####..",
        ".#..#.#.....",
        ".####.###...",
        ".#..#.#.....",
        ".#..#.####..",
        "............",
        "............",
    ];
    let samples = rows.concat().replace('#', "\0").replace('.', "\x7f");
    let source = document(&[
        CATALOG,
        PAGES,
        PAGE,
        &stream("", "12 0 0 8 0 0 cm /I Do"),
        &stream(&format!("{GRAY}/Width 12/Height 8"), &samples),
    ]);
    let (mut page, prepared) = prepare(&source, Limits::default()).unwrap();
    assert_eq!(prepared.image((5, 0)).unwrap().samples, samples.as_bytes());
    for rotation in [0, 90, 180, 270] {
        page.rotation = rotation;
        let view = Viewport::new(&page, 1., 1.).unwrap();
        let dimensions = view.size().map(|v| v as u32);
        let full = tile(&prepared, &view, [0; 2], dimensions, Format::Gray8);
        for (i, sample) in samples.bytes().enumerate() {
            let [x, y] = view.to_tile([(i % 12) as f64 + 0.5, 7.5 - (i / 12) as f64], [0; 2]);
            assert_eq!(
                full.bytes()[y as usize * full.layout().stride + x as usize],
                sample
            );
        }
        let sub = tile(&prepared, &view, [2, 3], [5, 4], Format::Gray8);
        for y in 0..4 {
            let from = (3 + y) * full.layout().stride + 2;
            let to = y * sub.layout().stride;
            assert_eq!(&sub.bytes()[to..to + 5], &full.bytes()[from..from + 5]);
        }
    }
}

#[test]
fn downsampling_uses_half_open_image_rows_and_even_odd_clip() {
    let source = document(&[
        CATALOG,
        PAGES,
        PAGE,
        &stream("", "0 3 2 5 re 1 3 1 5 re W* n 2 0 0 5 0 3 cm /I Do"),
        &stream(&format!("{GRAY}/Width 1/Height 10"), "0123456789"),
    ]);
    let (page, prepared) = prepare(&source, Limits::default()).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let surface = tile(&prepared, &view, [0; 2], [2, 5], Format::Gray8);
    for (row, sample) in surface
        .bytes()
        .chunks_exact(surface.layout().stride)
        .zip(b"13579")
    {
        assert_eq!(&row[..2], &[*sample, 255]);
    }
}

#[test]
fn local_resources_and_struct_parents_shadow_page_and_restore_after_the_call() {
    let data = |owner: &str| {
        document(&[
            "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 8 0 R>>",
            PAGES,
            "<</Type/Page/Parent 2 0 R/Contents[4 0 R 11 0 R]/StructParents 0/Resources<</Properties<</M<</MCID 0>>>>/XObject<</I 5 0 R/F 6 0 R>>>>>>",
            &stream("", "/Figure /M BDC q 12 0 0 8 0 0 cm /I Do Q /F Do"),
            &stream(&format!("{GRAY}/Width 1/Height 1"), "A"),
            &stream(
                "/Subtype/Form/StructParents 1/BBox[0 0 3 4]/Matrix[2 0 0 1 3 2]/Resources<</Properties<</M 12 0 R>>/XObject<</I 7 0 R>>>>",
                "0 0 1 1 re f /Figure /M BDC q /Artifact BMC -1 -1 6 6 re W n 6 0 0 6 0 0 cm /I Do EMC Q EMC",
            ),
            &stream(&format!("{GRAY}/Width 1/Height 1"), "B"),
            &format!(
                "<</Type/StructTreeRoot/K[9 0 R 10 0 R]/ParentTree<</Nums[0 [9 0 R] 1 [{owner}]]>>>>"
            ),
            "<</Type/StructElem/P 8 0 R/S/Figure/Pg 3 0 R/K 0>>",
            "<</Type/StructElem/P 8 0 R/S/Figure/Pg 3 0 R/K<</Type/MCR/Stm 6 0 R/MCID 0>>>>",
            &stream("", "q 1 0 0 1 5 3 cm /I Do Q EMC"),
            "<</MCID 0>>",
        ])
    };
    let (page, prepared) = prepare(&data("10 0 R"), Limits::default()).unwrap();
    let mut calls = Vec::new();
    for task in prepared.tasks() {
        match task.operation {
            Operation::Image { reference, .. } => {
                let mark = task.state.marked.unwrap();
                assert_eq!(mark.mcid, 0);
                calls.push((task.stream.0, reference.0, mark.form, mark.structure));
            }
            Operation::Fill(..) => assert_eq!(task.state.marked, None),
            _ => (),
        }
    }
    assert_eq!(
        calls,
        [
            (4, 5, None, Some((9, 0))),
            (6, 7, Some((6, 0)), Some((10, 0))),
            (11, 5, None, Some((9, 0)))
        ]
    );
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let full = tile(&prepared, &view, [0; 2], [12, 8], Format::Gray8);
    for y in 0..8 {
        for x in 0..12 {
            let inside = (3..9).contains(&x) && (2..6).contains(&y) && (x, y) != (5, 4);
            assert_eq!(
                full.bytes()[y * full.layout().stride + x],
                if inside { b'B' } else { b'A' }
            );
        }
    }
    assert_eq!(
        prepare(&data("9 0 R"), Limits::default()).unwrap_err(),
        Error::Invalid
    );
}

#[test]
fn appearance_fits_transformed_bbox_and_does_not_inherit_the_final_page_clip() {
    let source = document(&[
        CATALOG,
        PAGES,
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Annots[5 0 R 7 0 R]>>",
        &stream("", "0 0 1 rg 0 0 12 8 re f 0 0 1 1 re W n 3 0 0 3 0 0 cm"),
        "<</Subtype/Highlight/Contents(ok)/Rect[10 6 2 2]/QuadPoints[2 4 6 2 10 4 6 6]/AP<</N 6 0 R>>>>",
        &stream(
            "/Subtype/Form/BBox[1 2 3 6]/Matrix[0 1 -1 0 30 40]",
            "1 0 0 rg -1 -1 10 10 re f 1 1 0 rg 1 2 1 4 re f",
        ),
        "<</Subtype/Highlight/F 32/Rect[0 0 12 8]/AP<</N 6 0 R>>>>",
    ]);
    let (page, prepared) = prepare(&source, Limits::default()).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let full = tile(&prepared, &view, [0; 2], [12, 8], Format::Rgba8);
    assert_eq!(pixel(&full, 1, 4), BLUE);
    assert_eq!(pixel(&full, 2, 2), RED);
    assert_eq!(pixel(&full, 9, 5), YELLOW);
    assert_eq!(pixel(&full, 10, 4), BLUE);
    assert_eq!(prepared.highlights().len(), 1);
    assert_eq!(prepared.hit_test([6., 4.]).unwrap().rect, [10., 6., 2., 2.]);
    assert!(prepared.hit_test([2.1, 2.1]).is_none());
}

#[test]
fn named_ocg_and_membership_policies_suppress_only_their_paint() {
    let source = document(&[
        "<</Type/Catalog/Pages 2 0 R/OCProperties<</OCGs[6 0 R 7 0 R]/D<</BaseState/OFF/ON[7 0 R]>>>>>>",
        PAGES,
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</XObject<</I 5 0 R>>/Properties<</A 6 0 R/B 7 0 R/C 8 0 R>>>>>>",
        &stream(
            "",
            "/OC /A BDC 1 0 0 rg /I Do 0 0 12 8 re f EMC /OC /B BDC 2 2 4 4 re f EMC /OC /C BDC 0 0 1 rg 0 0 12 8 re f EMC",
        ),
        &stream("/Subtype/Image/Filter/DCTDecode", "deferred"),
        "<</Type/OCG/Name(a)>>",
        "<</Type/OCG/Name(b)>>",
        "<</Type/OCMD/P/AllOn/OCGs[6 0 R 7 0 R]>>",
    ]);
    let (page, prepared) = prepare(&source, Limits::default()).unwrap();
    assert!(prepared.image((5, 0)).is_none());
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let full = tile(&prepared, &view, [0; 2], [12, 8], Format::Rgba8);
    assert_eq!(pixel(&full, 0, 0), WHITE);
    assert_eq!(pixel(&full, 3, 3), RED);
}

#[test]
fn invalid_dimensions_lengths_cycles_and_unsupported_images_are_diagnosed_before_publication() {
    for (attrs, data, error) in [
        ("/Width 0/Height 1", "", Error::Invalid),
        ("/Width 4294967296/Height 1", "", Error::Bounds),
        ("/Width 2/Height 1", "A", Error::Bounds),
        ("/Width 1/Height 1", "AB", Error::Bounds),
        ("/Width 1/Height 1/SMask 6 0 R", "A", Error::Unsupported),
        (
            "/Width 1/Height 1/Filter/DCTDecode",
            "A",
            Error::Unsupported,
        ),
        (
            "/Width 1/Height 1/Filter/FlateDecode",
            "bad",
            Error::Invalid,
        ),
        ("/Width 5 0 R/Height 1", "A", Error::Cycle),
    ] {
        let source = document(&[
            CATALOG,
            PAGES,
            PAGE,
            &stream("", "/I Do"),
            &stream(&format!("{GRAY}{attrs}"), data),
        ]);
        assert_eq!(
            prepare(&source, Limits::default()).unwrap_err(),
            error,
            "{attrs}"
        );
    }
    for (resources, error) in [
        ("<</XObject<</I 5 0 R>>>>", Error::Cycle),
        ("<<>>", Error::Invalid),
    ] {
        let form = stream(
            &format!("/Subtype/Form/BBox[0 0 2 2]/Resources{resources}"),
            "/I Do",
        );
        let source = document(&[CATALOG, PAGES, PAGE, &stream("", "/I Do"), &form]);
        assert_eq!(prepare(&source, Limits::default()).unwrap_err(), error);
    }
    let recursive = document(&[
        CATALOG,
        PAGES,
        "<</Type/Page/Parent 2 0 R/Annots[4 0 R]>>",
        "<</Subtype/Highlight/Rect[0 0 12 8]/AP<</N 5 0 R>>>>",
        &stream(
            "/Subtype/Form/BBox[0 0 1 1]/Resources<</XObject<</R 5 0 R>>>>",
            "/R Do",
        ),
    ]);
    assert_eq!(
        prepare(&recursive, Limits::default()).unwrap_err(),
        Error::Cycle
    );
}

#[test]
fn decoded_images_share_a_budget_and_preparation_and_replay_are_cancellable() {
    let image = stream(&format!("{GRAY}/Width 16/Height 16"), &"a".repeat(256));
    let source = document(&[
        CATALOG,
        PAGES,
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</XObject<</I 5 0 R/J 6 0 R>>>>>>",
        &stream("", "/I Do /I Do /J Do"),
        &image,
        &image,
    ]);
    let limits = |decoded_bytes| Limits {
        decoded_bytes,
        ..Limits::default()
    };
    assert_eq!(prepare(&source, limits(511)).unwrap_err(), Error::Limit);
    let (page, prepared) = prepare(&source, limits(512)).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let mut surface = tile(&prepared, &view, [0; 2], [12, 8], Format::Gray8);
    let c = Cancellation::default();
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    let list = pdf.display_list(&page, &c).unwrap();
    c.cancel();
    assert_eq!(
        pdf.prepare_page(&page, list, &c).unwrap_err(),
        Error::Read(ReadError::Cancelled)
    );
    assert_eq!(
        prepared.render(&mut surface, &view, &c),
        Err(raster::Error::Cancelled)
    );
}

#[test]
fn many_highlight_appearances_on_large_surface_do_not_exhaust_mask_budget() {
    let count = 20usize;
    let mut objects = vec![
        CATALOG.to_owned(),
        "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 1404 1872]/Resources<<>>>>".to_owned(),
        String::new(), // placeholder for page
        stream("", "0 0 1 1 re W n"),
        stream("/Subtype/Form/BBox[0 0 10 20]", "0 g -5 -5 30 30 re f"),
    ];
    let mut annots = String::new();
    for i in 0..count {
        let id = objects.len() + 1;
        annots.push_str(&format!("{id} 0 R "));
        let x = i * 20;
        objects.push(format!(
            "<</Subtype/Highlight/Rect[{x} 10 {} 30]/AP<</N 5 0 R>>>>",
            x + 10
        ));
    }
    objects[2] = format!("<</Type/Page/Parent 2 0 R/Contents 4 0 R/Annots[{annots}]>>");
    let refs: Vec<&str> = objects.iter().map(String::as_str).collect();
    let source = document(&refs);
    let (page, prepared) = prepare(&source, Limits::default()).unwrap();
    assert_eq!(prepared.highlights().len(), count);
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let surface = tile(&prepared, &view, [0; 2], [1404, 1872], Format::Gray8);
    let row = 1850 * surface.layout().stride;
    for i in 0..count {
        assert_eq!(surface.bytes()[row + i * 20 + 5], 0, "inside highlight {i}");
        assert_eq!(
            surface.bytes()[row + i * 20 + 15],
            255,
            "outside highlight {i}"
        );
    }
}
