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

struct CountingSource {
    inner: MemorySource,
    reads: std::sync::atomic::AtomicUsize,
}

impl CountingSource {
    fn new(inner: MemorySource) -> Self {
        Self {
            inner,
            reads: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn take_reads(&self) -> usize {
        self.reads.swap(0, std::sync::atomic::Ordering::Relaxed)
    }
}

impl ByteSource for CountingSource {
    fn size(&self) -> u64 {
        self.inner.size()
    }

    fn read(
        &self,
        range: std::ops::Range<u64>,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>, ReadError> {
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.read(range, cancel)
    }
}

#[test]
fn tagged_multipage_turns_use_cached_parent_tree_without_scanning_other_pages() {
    let page_count: u32 = 200;
    let mcids_per_page: u32 = 5;
    let padding = "x".repeat(1024);

    // Object numbering:
    // 1: Catalog
    // 2: Pages
    // 3: StructTreeRoot
    // 4: Document StructElem
    // 5: ParentTree
    // 6: Shared Form XObject (used on page 0)
    // 7: Form StructElem (owns Form 6 MCID 0 on page 0)
    // For each page p in 0..page_count:
    //   page_obj = 8 + p * (2 + mcids_per_page)
    //   content_obj = page_obj + 1
    //   elem_obj(m) = page_obj + 2 + m
    let base: u32 = 8;
    let stride: u32 = 2 + mcids_per_page;
    let page_id = |p: u32| base + p * stride;
    let content_id = |p: u32| page_id(p) + 1;
    let elem_id = |p: u32, m: u32| page_id(p) + 2 + m;

    let mut page_kids = String::new();
    let mut doc_kids = String::from("7 0 R ");
    let mut nums = String::new();
    for p in 0..page_count {
        page_kids.push_str(&format!("{} 0 R ", page_id(p)));
        nums.push_str(&format!("{p} ["));
        for m in 0..mcids_per_page {
            let e = elem_id(p, m);
            doc_kids.push_str(&format!("{e} 0 R "));
            nums.push_str(&format!("{e} 0 R "));
        }
        nums.push_str("] ");
    }
    // StructParents key `page_count` belongs to Form 6.
    nums.push_str(&format!("{page_count} [7 0 R]"));

    let mut objects: Vec<String> = vec![
        "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 3 0 R>>".into(),
        format!("<</Type/Pages/Count {page_count}/Kids[{page_kids}]/MediaBox[0 0 12 8]>>"),
        "<</Type/StructTreeRoot/K 4 0 R/ParentTree 5 0 R>>".into(),
        format!("<</Type/StructElem/P 3 0 R/S/Document/K[{doc_kids}]>>"),
        format!("<</Nums[{nums}]>>"),
        stream(
            &format!("/Subtype/Form/StructParents {page_count}/BBox[0 0 4 4]"),
            "/Span<</MCID 0>>BDC 0 0 1 1 re f EMC",
        ),
        format!(
            "<</Type/StructElem/P 4 0 R/S/Span/Pg {} 0 R/K<</Type/MCR/Stm 6 0 R/MCID 0>>>>",
            page_id(0)
        ),
    ];

    for p in 0..page_count {
        let mut ops = String::new();
        for m in 0..mcids_per_page {
            ops.push_str(&format!("/P<</MCID {m}>>BDC 0 0 1 1 re f EMC "));
        }
        // Repeat MCID 0 to exercise Interpreter's per-page target cache.
        ops.push_str("/P<</MCID 0>>BDC 0 0 1 1 re f EMC ");
        let resources = if p == 0 {
            ops.push_str("/F Do");
            "/Resources<</XObject<</F 6 0 R>>>>"
        } else {
            "/Resources<<>>"
        };
        objects.push(format!(
            "<</Type/Page/Parent 2 0 R/Contents {} 0 R/StructParents {p}{resources}/Pad({padding})>>",
            content_id(p)
        ));
        objects.push(stream("", &ops));
        for m in 0..mcids_per_page {
            objects.push(format!(
                "<</Type/StructElem/P 4 0 R/S/P/Pg {} 0 R/K {m}>>",
                page_id(p)
            ));
        }
    }

    let refs: Vec<&str> = objects.iter().map(String::as_str).collect();
    let source = CountingSource::new(document(&refs));
    let c = Cancellation::default();
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    let tree = pdf.page_tree(&c).unwrap();
    let _ = source.take_reads();

    let mut turn_reads = Vec::new();
    for p in 0..5u32 {
        let page = tree.page(p as usize, &c).unwrap();
        let list = pdf.display_list(&page, &c).unwrap();
        turn_reads.push(source.take_reads());

        let mut seen = Vec::new();
        for task in list.tasks() {
            if matches!(task.operation, Operation::Fill(..)) {
                let mark = task.state.marked.unwrap();
                seen.push((mark.form, mark.mcid, mark.structure));
            }
        }
        let mut expected: Vec<_> = (0..mcids_per_page)
            .map(|m| (None, m, Some((elem_id(p, m), 0))))
            .collect();
        expected.push((None, 0, Some((elem_id(p, 0), 0))));
        if p == 0 {
            expected.push((Some((6, 0)), 0, Some((7, 0))));
        }
        assert_eq!(seen, expected);
    }

    // Turn 0 loads /ParentTree once; subsequent turns reuse it and read only
    // the rendered page's objects (near-constant, never scanning all 200 pages).
    assert!(turn_reads[0] < 100, "first turn reads: {:?}", turn_reads);
    for &reads in &turn_reads[1..] {
        assert!(reads < 25, "subsequent turn reads: {:?}", turn_reads);
    }
}

#[test]
fn marked_content_fallbacks_and_structure_errors_match_spec() {
    let c = Cancellation::default();
    let run = |objs: &[&str]| -> Result<Vec<Option<(u32, u16)>>, Error> {
        let source = document(objs);
        let pdf = Bootstrap::open(&source, &c, Limits::default())?;
        let page = pdf.page_tree(&c)?.page(0, &c)?;
        let list = pdf.display_list(&page, &c)?;
        Ok(list
            .tasks()
            .iter()
            .filter(|t| matches!(t.operation, Operation::Fill(..)))
            .map(|t| t.state.marked.unwrap().structure)
            .collect())
    };

    // Absent /StructTreeRoot -> structure = None.
    assert_eq!(
        run(&[
            CATALOG,
            PAGES,
            "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
            &stream("", "/P<</MCID 0>>BDC 0 0 1 1 re f EMC"),
        ])
        .unwrap(),
        [None]
    );

    // Absent /ParentTree -> structure = None.
    assert_eq!(
        run(&[
            "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 5 0 R>>",
            PAGES,
            "<</Type/Page/Parent 2 0 R/Contents 4 0 R/StructParents 0>>",
            &stream("", "/P<</MCID 0>>BDC 0 0 1 1 re f EMC"),
            "<</Type/StructTreeRoot>>",
        ])
        .unwrap(),
        [None]
    );

    // Absent /StructParents -> structure = None.
    assert_eq!(
        run(&[
            "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 5 0 R>>",
            PAGES,
            "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
            &stream("", "/P<</MCID 0>>BDC 0 0 1 1 re f EMC"),
            "<</Type/StructTreeRoot/ParentTree<</Nums[0 [6 0 R]]>>>>",
            "<</Type/StructElem/P 5 0 R/S/P/Pg 3 0 R/K 0>>",
        ])
        .unwrap(),
        [None]
    );

    // Null and out-of-bounds MCID entries -> structure = None.
    assert_eq!(
        run(&[
            "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 5 0 R>>",
            PAGES,
            "<</Type/Page/Parent 2 0 R/Contents 4 0 R/StructParents 0>>",
            &stream(
                "",
                "/P<</MCID 0>>BDC 0 0 1 1 re f EMC /P<</MCID 5>>BDC 0 0 1 1 re f EMC"
            ),
            "<</Type/StructTreeRoot/ParentTree<</Nums[0 [null]]>>>>",
        ])
        .unwrap(),
        [None, None]
    );

    // /StructElem /P cycle -> Error::Cycle.
    assert_eq!(
        run(&[
            "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 5 0 R>>",
            PAGES,
            "<</Type/Page/Parent 2 0 R/Contents 4 0 R/StructParents 0>>",
            &stream("", "/P<</MCID 0>>BDC 0 0 1 1 re f EMC"),
            "<</Type/StructTreeRoot/ParentTree<</Nums[0 [6 0 R]]>>>>",
            "<</Type/StructElem/P 6 0 R/S/P/Pg 3 0 R/K 0>>",
        ])
        .unwrap_err(),
        Error::Cycle
    );

    // /ParentTree cycle -> Error::Cycle and not cached across calls.
    let cycle_source = document(&[
        "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 5 0 R>>",
        PAGES,
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R/StructParents 0>>",
        &stream("", "/P<</MCID 0>>BDC 0 0 1 1 re f EMC"),
        "<</Type/StructTreeRoot/ParentTree 6 0 R>>",
        "<</Kids[6 0 R]>>",
    ]);
    let pdf = Bootstrap::open(&cycle_source, &c, Limits::default()).unwrap();
    let page = pdf.page_tree(&c).unwrap().page(0, &c).unwrap();
    assert_eq!(pdf.display_list(&page, &c).unwrap_err(), Error::Cycle);
    assert_eq!(pdf.display_list(&page, &c).unwrap_err(), Error::Cycle);

    // /MCR with /StmOwn -> Error::Unsupported.
    assert_eq!(
        run(&[
            "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 5 0 R>>",
            PAGES,
            "<</Type/Page/Parent 2 0 R/Contents 4 0 R/StructParents 0>>",
            &stream("", "/P<</MCID 0>>BDC 0 0 1 1 re f EMC"),
            "<</Type/StructTreeRoot/ParentTree<</Nums[0 [6 0 R]]>>>>",
            "<</Type/StructElem/P 5 0 R/S/P/Pg 3 0 R/K<</Type/MCR/StmOwn 3 0 R/MCID 0>>>>",
        ])
        .unwrap_err(),
        Error::Unsupported
    );

    // Nesting past MAX_DEPTH (64) -> Error::Limit.
    let mut deep: Vec<String> = vec![
        "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 5 0 R>>".into(),
        PAGES.into(),
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R/StructParents 0>>".into(),
        stream("", "/P<</MCID 0>>BDC 0 0 1 1 re f EMC"),
        "<</Type/StructTreeRoot/ParentTree<</Nums[0 [69 0 R]]>>>>".into(),
    ];
    // 64 StructElems (ids 6..=69): id 69 is at depth 64 >= MAX_DEPTH.
    for id in 6..=69u32 {
        let parent = id - 1;
        let k = if id == 69 {
            "/Pg 3 0 R/K 0".to_string()
        } else {
            format!("/K {} 0 R", id + 1)
        };
        deep.push(format!("<</Type/StructElem/P {parent} 0 R/S/Div{k}>>"));
    }
    let deep_refs: Vec<&str> = deep.iter().map(String::as_str).collect();
    assert_eq!(run(&deep_refs).unwrap_err(), Error::Limit);
}
