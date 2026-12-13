#[path = "support/pdf.rs"]
mod pdf;

use hebi::locator::{Anchor, Identity, Locator, Record, Resolution, Revision};
use hebi::pdf::graphics::{
    DisplayList, Operation, Viewport,
    glyphs::{Extraction, TextLayer},
};
use hebi::pdf::{Bootstrap, Error, Page};
use hebi::raster::{Format, Layout, PathCommand, Point, Surface};
use hebi::source::{ByteSource, Cancellation, MemorySource, ReadError};
use pdf::document;

const CATALOG: &str = "<</Type/Catalog/Pages 2 0 R>>";
const PAGES: &str = "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 256 256]>>";
const PAGE: &str =
    "<</Type/Page/Parent 2 0 R/Contents[4 0 R 5 0 R]/Resources<</Font<</F 6 0 R>>>>>>";
const FONT: &str = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/FirstChar 65/LastChar 66/Widths[500 600]/FontDescriptor<</Ascent 800/Descent -200/MissingWidth 250>>>>";

fn stream(dict: &str, content: &str) -> String {
    format!(
        "<</Length {}{dict}>>\nstream\n{content}\nendstream",
        content.len()
    )
}

fn program(first: &str, second: &str) -> MemorySource {
    document(&[
        CATALOG,
        PAGES,
        PAGE,
        &stream("", first),
        &stream("", second),
        FONT,
    ])
}

fn page(
    source: &MemorySource,
    extraction: Extraction,
) -> Result<(Page, DisplayList, TextLayer), Error> {
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(source, &cancel, Default::default())?;
    let page = pdf.page_tree(&cancel)?.page(0, &cancel)?;
    let (list, layer) = pdf.glyphs(&page, extraction, &cancel)?;
    Ok((page, list, layer))
}

fn identity() -> Identity {
    Identity {
        document_id: "test".into(),
        revision: Revision::Stable("v1".into()),
    }
}

fn close(actual: Point, expected: Point) {
    for (a, b) in actual.into_iter().zip(expected) {
        assert!((a - b).abs() < 1e-7, "{actual:?} != {expected:?}");
    }
}

fn draw(list: &DisplayList, view: &Viewport, origin: [u32; 2], width: u32, height: u32) -> Surface {
    let layout = Layout {
        width,
        height,
        stride: width as usize,
        format: Format::Gray8,
    };
    let mut surface = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into())
        .unwrap()
        .with_origin(origin);
    list.render_paths(&mut surface, view, &Cancellation::default())
        .unwrap();
    surface
}

#[test]
fn tj_adjustments_advance_only_the_text_matrix_and_preserve_stream_ranges() {
    let source = program(
        r"2 0 0 3 10 20 cm BT /F 20 Tf 2 Tc 4 Tw 50 Tz 3 Ts 0 1 -1 0 30 40 Tm [(\101) 100 <42> -200 ( A)] TJ",
        r#"3 -10 TD (B) Tj T* (A) Tj (A) ' 5 1 (A B) " 4 TL T* (A) Tj ET BT (B) Tj ET"#,
    );
    let (_, list, layer) = page(&source, Extraction::Allowed).unwrap();
    assert_eq!(layer.text(0..12).unwrap(), "AB ABAAA BAB");
    // Horizontal displacements: 6 - 1, 7 + 2, 5.5. Tm turns x into y, then cm triples y.
    let expected = [
        [64., 140.],
        [64., 155.],
        [64., 182.],
        [64., 198.5],
        [84., 149.],
        [104., 149.],
        [124., 149.],
        [144., 149.],
        [144., 165.5],
        [144., 182.],
        [152., 149.],
        [10., 29.],
    ];
    for (g, point) in layer.glyphs().iter().zip(expected) {
        close(g.origin, point);
    }
    let g = &layer.glyphs()[0];
    assert_eq!(g.quad, [[72., 140.], [72., 155.], [32., 155.], [32., 140.]]);
    assert_eq!(layer.hit_test([50., 144.]), Some(0));
    assert_eq!(list.tasks().len(), 10);
    let saved = layer.locator(identity(), 2..6).unwrap();
    let Anchor::Pdf {
        start,
        end: Some(end),
    } = &saved.anchor
    else {
        panic!()
    };
    assert_eq!(start.glyph, Some(((4, 0), 2)));
    assert_eq!(end.glyph, Some(((5, 0), 2)));
    assert_eq!(start.quads.len(), 4);
    assert_eq!(layer.range(&saved.anchor), Some(2..6));
    assert_eq!(saved.context.unwrap().quote, " ABA");
}

#[test]
fn embedded_truetype_differences_and_missing_codes_preserve_width_and_outline() {
    let font = include_bytes!("../assets/fonts/LiberationSans-Regular.ttf");
    // Reserve an exact-size binary stream in the shared ASCII PDF builder.
    let data = document(&[
        CATALOG,
        PAGES,
        PAGE,
        // Tw must not apply to code B even though Differences maps it to /space.
        &stream("", "BT /F 20 Tf 4 Tw 30 80 Td (ABC) Tj <4444> Tj ET"),
        &stream("", ""),
        "<</Type/Font/Subtype/TrueType/BaseFont/LiberationSans/FirstChar 65/LastChar 68/Widths[500 250 600 500]/Encoding<</BaseEncoding/WinAnsiEncoding/Differences[65 /#4F /space /NoSuchGlyph /eacute]>>/FontDescriptor<</Flags 32/FontFile2 7 0 R>>>>",
        &stream(&format!("/Length1 {}", font.len()), &"!".repeat(font.len())),
    ]);
    let mut data = data.read(0..data.size(), &Cancellation::default()).unwrap();
    let start = data.windows(4).position(|p| p == b"!!!!").unwrap();
    data[start..start + font.len()].copy_from_slice(font);
    let (page, list, layer) = page(&MemorySource::new(data), Extraction::Allowed).unwrap();
    assert_eq!(layer.text(0..5).unwrap(), "O �éé");
    let glyphs = layer.glyphs();
    assert!(glyphs[2].missing && glyphs[2].unicode.is_none());
    assert_eq!(glyphs[2].width, 600.);
    assert_eq!(glyphs[3].origin, [57., 80.]);
    assert_eq!(layer.hit_test([50., 82.]), Some(2));
    assert_eq!(layer.search("é"), [3..4, 4..5]);
    assert!(layer.search("Oé").is_empty());
    assert!(layer.search("ABC").is_empty());
    let Operation::Fill(path, _) = &list.tasks()[0].operation else {
        panic!()
    };
    // Independent FontTools coordinates for Liberation Sans O, see pdf-fonts.md.
    assert_eq!(path[0], PathCommand::MoveTo([1495., 711.]));
    close(list.tasks()[0].state.ctm.apply([2048., 2048.]), [50., 100.]);
    let tile = draw(
        &list,
        &Viewport::new(&page, 1., 1.).unwrap(),
        [30, 160],
        16,
        16,
    );
    assert!(tile.bytes().contains(&0));
    assert_eq!(tile.bytes()[8 * 16 + 7], 255);
}

#[test]
fn unknown_mapping_is_not_a_string_terminator_or_guessed_from_the_byte() {
    let source = program(r"BT /F 20 Tf (A\000B) Tj ET", "");
    let (_, _, text) = page(&source, Extraction::Allowed).unwrap();
    assert_eq!(text.text(0..3).unwrap(), "A�B");
    assert_eq!(text.glyphs()[1].unicode, None);
    assert_eq!(text.glyphs()[2].origin, [15., 0.]);
    assert!(text.search("AB").is_empty());
    assert!(text.search("�").is_empty());
}

#[test]
fn denial_returns_identical_ink_without_letters_hits_search_or_context() {
    let source = program("BT /F 50 Tf 50 100 Td (AB) Tj ET", "");
    let (p, public, text) = page(&source, Extraction::Allowed).unwrap();
    let (_, private, denied) = page(&source, Extraction::Denied).unwrap();
    let view = Viewport::new(&p, 1., 1.).unwrap();
    let ink = draw(&public, &view, [0; 2], 256, 256);
    assert!(ink.bytes().contains(&0));
    assert_eq!(ink.bytes(), draw(&private, &view, [0; 2], 256, 256).bytes());
    assert!(
        private
            .tasks()
            .iter()
            .all(|t| matches!(t.operation, Operation::Fill(..)))
    );
    assert_eq!(text.hit_test([60., 110.]), Some(0));
    assert!(denied.glyphs().is_empty());
    assert!(denied.hit_test([60., 110.]).is_none());
    assert!(denied.search("AB").is_empty());
    assert!(denied.text(0..2).is_none());
    assert!(denied.locator(identity(), 0..2).is_none());
    assert!(
        denied
            .range(&text.locator(identity(), 0..2).unwrap().anchor)
            .is_none()
    );
}

#[test]
fn saved_selection_tracks_a_sheared_cell_across_rotated_tile_boundaries() {
    let source = program("BT /F 48 Tf 1 .25 .25 1 93 99 Tm (AB) Tj ET", "");
    let (_, _, text) = page(&source, Extraction::Allowed).unwrap();
    let saved = text.locator(identity(), 0..2).unwrap().encode().unwrap();
    let Record::V1(saved) = Locator::decode(&saved).unwrap() else {
        panic!()
    };
    let (mut p, list, reopened) = page(&source, Extraction::Allowed).unwrap();
    let range = reopened.range(&saved.anchor).unwrap();
    let current = reopened.locator(identity(), range.clone()).unwrap();
    assert_eq!(
        saved.resolve(&identity(), [&current]),
        Resolution::Exact(&current.anchor)
    );
    assert_eq!(reopened.text(range).unwrap(), "AB");
    let mut wrong = saved.anchor.clone();
    let Anchor::Pdf { start, .. } = &mut wrong else {
        panic!()
    };
    start.quads[0][0][1] += 1.;
    assert_eq!(reopened.range(&wrong), None);
    // Inside the axis-aligned bounding box but outside the slanted parallelogram.
    assert_eq!(reopened.hit_test([91., 136.]), None);
    for rotation in [0, 90, 180, 270] {
        p.rotation = rotation;
        let view = Viewport::new(&p, 1.5, 2.).unwrap();
        let center = view.to_tile([108., 114.], [0; 2]).map(|v| v.round() as u32);
        let origin = center.map(|v| v - 44);
        let both = draw(&list, &view, origin, 88, 88);
        for x in [0, 44] {
            let tile_origin = [origin[0] + x, origin[1]];
            let tile = draw(&list, &view, tile_origin, 44, 88);
            assert!(tile.bytes().contains(&0));
            let rows = tile.bytes().as_chunks::<44>().0;
            for (row, full) in rows.iter().zip(both.bytes().as_chunks::<88>().0) {
                assert_eq!(row.as_slice(), &full[x as usize..x as usize + 44]);
            }
            let local = [if x == 0 { 43.5 } else { 0.5 }, 44.5];
            let i = reopened.hit_test(view.to_user(local, tile_origin)).unwrap();
            assert_eq!(reopened.text(i..i + 1).unwrap(), "A");
        }
    }
}

#[test]
fn paths_and_nested_forms_keep_order_resources_and_text_state() {
    let source = document(&[
        CATALOG,
        PAGES,
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</Font<</F 6 0 R>>/XObject<</X 5 0 R>>>>>>",
        &stream(
            "",
            "1 g 0 0 256 256 re f 0 g BT /F 20 Tf 10 100 Td (A) Tj ET q /F 8 Tf /X Do /X Do Q BT 10 100 Td (B) Tj ET 1 g 0 0 256 256 re f",
        ),
        &stream(
            "/Subtype/Form/BBox[0 0 128 128]/Matrix[1 0 0 1 80 30]/Resources<</Font<</F 7 0 R>>>>",
            "BT /F 12 Tf 1 2 Td (A) Tj ET",
        ),
        FONT,
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding<</Differences[65 /Z]>>>>",
    ]);
    let (p, list, layer) = page(&source, Extraction::Allowed).unwrap();
    assert_eq!(layer.text(0..4).unwrap(), "AZZB");
    assert_eq!(layer.glyphs()[1].origin, [81., 32.]);
    assert_eq!(layer.glyphs()[2].index, 1);
    assert_eq!(layer.glyphs()[3].index, 1);
    assert_eq!(layer.glyphs()[3].quad[1], [22., 96.]);
    assert_eq!(layer.hit_test([15., 110.]), Some(3));
    let streams: Vec<_> = list
        .tasks()
        .iter()
        .filter(|t| matches!(t.operation, Operation::Fill(..)))
        .map(|t| t.stream.0)
        .collect();
    assert_eq!(streams, [4, 4, 5, 5, 4, 4]);
    let pixels = draw(&list, &Viewport::new(&p, 1., 1.).unwrap(), [0; 2], 256, 256);
    assert!(pixels.bytes().iter().all(|&v| v == 255));
}

#[test]
fn rendering_modes_respect_user_space_stroke_and_invisible_text() {
    let src = program("2 w BT /F 20 Tf 1 Tr (A) Tj 2 Tr (A) Tj 3 Tr (B) Tj ET", "");
    let (_, list, layer) = page(&src, Extraction::Allowed).unwrap();
    assert_eq!(layer.text(0..3).unwrap(), "AAB");
    assert_eq!(list.tasks().len(), 3);
    assert!(matches!(list.tasks()[0].operation, Operation::Stroke(_)));
    assert!(matches!(list.tasks()[1].operation, Operation::Fill(..)));
    assert!(matches!(list.tasks()[2].operation, Operation::Stroke(_)));
    assert_eq!(list.tasks()[2].state.width, 2.);
    assert_eq!(list.tasks()[2].state.ctm, hebi::raster::Affine::IDENTITY);
}

#[test]
fn restore_inside_text_recovers_pen_line_and_leading_together() {
    let src = program(
        "BT /F 20 Tf 12 TL 20 60 Td (A) Tj q 40 -20 TD (A) Tj",
        "Q (B) Tj T* (A) Tj ET",
    );
    let (_, _, text) = page(&src, Extraction::Allowed).unwrap();
    assert_eq!(text.glyphs()[1].origin, [60., 40.]);
    assert_eq!(text.glyphs()[2].origin, [30., 60.]);
    assert_eq!(text.glyphs()[3].origin, [20., 48.]);
}

#[test]
fn errors_and_cancellation_do_not_return_partial_layout() {
    for (content, error) in [
        ("BT (A) Tj ET", Error::Invalid),
        ("BT q ET Q", Error::Invalid),
        ("q BT Q ET", Error::Invalid),
        ("BT /F 12 Tf (A) Tj <qx> Tj ET", Error::Invalid),
        ("BT /F 12 Tf 8 Tr (A) Tj ET", Error::Invalid),
        ("BT /F 12 Tf 4 Tr (A) Tj ET", Error::Unsupported),
    ] {
        assert_eq!(
            page(&program(content, ""), Extraction::Allowed).unwrap_err(),
            error
        );
    }
    let source = program(&format!("BT /F 10 Tf ({}) Tj ET", " ".repeat(65_537)), "");
    assert_eq!(page(&source, Extraction::Denied).unwrap_err(), Error::Limit);
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(&source, &cancel, Default::default()).unwrap();
    let p = pdf.page_tree(&cancel).unwrap().page(0, &cancel).unwrap();
    cancel.cancel();
    assert_eq!(
        pdf.glyphs(&p, Extraction::Allowed, &cancel).unwrap_err(),
        Error::Read(ReadError::Cancelled)
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn fixture(name: &str) -> (serde_json::Value, MemorySource) {
    use sha2::{Digest, Sha256};
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_PDF_EXAMPLES").unwrap());
    let mut manifest: serde_json::Value =
        serde_json::from_str(include_str!("../scripts/m1.json")).unwrap();
    let case = manifest["cases"][name].take();
    let bytes = std::fs::read(dir.join(case["file"].as_str().unwrap())).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        case["sourceSha256"]
    );
    (case, MemorySource::new(bytes))
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn marked_headings_retain_mcid_local_indices_before_image_and_forms() {
    let (case, source) = fixture("utf8");
    let (_, list, text) = page(&source, Extraction::Allowed).unwrap();
    let anchors = case["anchors"].as_array().unwrap();
    for anchor in anchors.iter().filter(|a| a["glyphs"].is_array()) {
        let mcid = anchor["mcid"].as_u64().unwrap() as u32;
        let [from, to]: [usize; 2] = serde_json::from_value(anchor["glyphs"].clone()).unwrap();
        let i = text
            .glyphs()
            .iter()
            .position(|g| g.marked.unwrap().mcid == mcid)
            .unwrap();
        let range = i + from..i + to;
        let loc = text.locator(identity(), range.clone()).unwrap();
        assert_eq!(text.range(&loc.anchor), Some(range.clone()));
        let Anchor::Pdf { start, .. } = loc.anchor else {
            panic!()
        };
        assert_eq!(start.mcid, Some((hebi::locator::Scope::Page, mcid)));
        assert_eq!(start.glyph, Some(((15, 0), from as u32)));
        assert_eq!(loc.context.unwrap().quote, anchor["text"]);
        close(
            text.glyphs()[range.start].origin,
            serde_json::from_value(anchor["origin"].clone()).unwrap(),
        );
    }
    let calls: Vec<_> = list
        .tasks()
        .iter()
        .filter_map(|t| match t.operation {
            Operation::Image { reference, .. } | Operation::BeginForm { reference, .. } => {
                Some(reference)
            }
            _ => None,
        })
        .collect();
    assert_eq!(calls, [(19, 0), (17, 0), (18, 0)]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn m1_latest_stream_matches_the_manifest_and_its_ink() {
    for name in ["simple", "offset", "incremental"] {
        let (case, source) = fixture(name);
        let (p, list, layer) = page(&source, Extraction::Allowed).unwrap();
        let glyphs = layer.glyphs();
        let line = case["screen"]["text"].as_str().unwrap();
        assert_eq!(layer.text(0..glyphs.len()).unwrap(), line);
        assert_eq!(
            layer.search(&line.replace(' ', "")),
            std::iter::once(0..glyphs.len()).collect::<Vec<_>>()
        );
        assert!(layer.search(" ").is_empty());
        for anchor in case["anchors"].as_array().unwrap() {
            let [from, to]: [usize; 2] = serde_json::from_value(anchor["glyphs"].clone()).unwrap();
            let origin: Point = serde_json::from_value(anchor["origin"].clone()).unwrap();
            close(glyphs[from].origin, origin);
            let loc = layer.locator(identity(), from..to).unwrap();
            assert_eq!(layer.range(&loc.anchor), Some(from..to));
            let Anchor::Pdf {
                start,
                end: Some(end),
            } = loc.anchor
            else {
                panic!()
            };
            assert_eq!(start.page, (anchor["page"].as_u64().unwrap() as u32, 0));
            let stream = (anchor["stream"].as_u64().unwrap() as u32, 0);
            assert_eq!(start.glyph, Some((stream, from as u32)));
            assert_eq!(end.glyph, Some((stream, to as u32)));
            assert_eq!(loc.context.unwrap().quote, anchor["text"]);
        }
        // Only the first example has graphics in stream 5, before all glyphs in 6.
        let (paths, letters) = list.tasks().split_at(if name == "simple" { 8 } else { 0 });
        assert!(paths.iter().all(|t| t.stream == (5, 0)));
        assert_eq!(letters.len(), line.chars().filter(|&c| c != ' ').count());
        let mut tasks = letters.iter();
        let view = Viewport::new(&p, 2., 1.).unwrap();
        let tile = draw(&list, &view, [190, 550], 800, 64);
        for (i, g) in glyphs.iter().enumerate() {
            let [x, y] = g.origin;
            assert_eq!(g.stream, (6, 0));
            assert_eq!(g.index, i as u32);
            close(g.quad[2], [x + g.width * 0.024, y + 17.232]);
            if g.unicode == Some(' ') {
                assert_eq!(g.width, if name == "simple" { 0. } else { 278. });
                continue;
            }
            let task = tasks.next().unwrap();
            assert_eq!(task.stream, g.stream);
            assert!(matches!(task.operation, Operation::Fill(..)));
            close(task.state.ctm.apply([0., 0.]), g.origin);
            let a = view.to_tile(g.quad[0], tile.origin())[0].ceil() as usize;
            let b = view.to_tile(g.quad[1], tile.origin())[0].floor() as usize;
            assert!(
                tile.bytes()
                    .as_chunks::<800>()
                    .0
                    .iter()
                    .any(|row| row[a..b].contains(&0)),
                "{name} {i}"
            );
            assert_eq!(layer.hit_test([x + g.width * 0.012, y + 4.]), Some(i));
        }
        match name {
            "simple" => {
                let hits = layer.search("HelloWorld");
                assert_eq!(hits.len(), 1);
                assert_eq!(layer.text(hits[0].clone()).unwrap(), "Hello World");
                assert_eq!(glyphs[6].width, 944.);
            }
            "offset" => {
                let hits = layer.search("PDF 2.0");
                assert_eq!(hits.len(), 1);
                assert_eq!(hits[0], 10..17);
                assert_eq!(
                    layer.text(hits[0].clone()).unwrap(),
                    case["operation"]["selection"]
                );
            }
            _ => {
                assert_eq!(layer.search("Have").len(), 1);
                assert!(layer.search("Need").is_empty());
                assert!(layer.search("PDF 1.7").is_empty());
            }
        }
    }
}
