#[path = "support/pdf.rs"]
mod pdf;

use hebi::pdf::graphics::{DisplayList, Operation::*, Viewport};
use hebi::pdf::{Bootstrap, Error, Limits, Page};
use hebi::raster::{self, Affine, FillRule, Format, Layout, PathCommand::*, Surface};
use hebi::source::{Cancellation, MemorySource, ReadError};
use pdf::document;

const CATALOG: &str = "<</Type/Catalog/Pages 2 0 R>>";
const PAGES: &str = "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 48 32]/Resources<<>>>>";
const BLACK: [u8; 4] = [0, 0, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255; 4];

fn stream(dict: &str, data: &str) -> String {
    format!(
        "<</Length {}{dict}>>\nstream\n{data}\nendstream",
        data.len()
    )
}

fn interpret(source: &MemorySource) -> Result<(Page, DisplayList), Error> {
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(source, &cancel, Limits::default())?;
    let page = pdf.page_tree(&cancel)?.page(0, &cancel)?;
    let list = pdf.display_list(&page, &cancel)?;
    Ok((page, list))
}

fn program(first: &str, second: &str) -> Result<(Page, DisplayList), Error> {
    interpret(&document(&[
        CATALOG,
        PAGES,
        "<</Type/Page/Parent 2 0 R/Contents[4 0 R 5 0 R]>>",
        &stream("", first),
        &stream("", second),
    ]))
}

fn draw(list: &DisplayList, view: &Viewport, origin: [u32; 2], width: u32, height: u32) -> Surface {
    let layout = Layout {
        width,
        height,
        stride: width as usize * 4 + 3,
        format: Format::Rgba8,
    };
    let mut surface = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into())
        .unwrap()
        .with_origin(origin);
    list.render_paths(&mut surface, view, &Cancellation::default())
        .unwrap();
    for row in surface.bytes().chunks_exact(layout.stride) {
        assert_eq!(&row[layout.stride - 3..], &[255; 3]);
    }
    surface
}

fn pixel(surface: &Surface, x: usize, y: usize) -> [u8; 4] {
    let i = y * surface.layout().stride + x * 4;
    surface.bytes()[i..i + 4].try_into().unwrap()
}

#[test]
fn stream_boundaries_preserve_pending_operands_path_ctm_and_state_stack() {
    let (page, list) = program(
        "q 1 0 0 1 3 4 cm 2 0 0 1 0 0 cm .5 G 2 w [2 2] 1 d 0 0 m 10",
        "0 l S Q 0 10 m 10 10 l S",
    )
    .unwrap();
    let tasks = list.tasks();
    assert_eq!(tasks.len(), 4);
    assert_eq!(tasks[0].stream, (4, 0));
    assert_eq!(tasks[1].stream, (5, 0));
    assert_eq!(tasks[1].offset, 4);
    assert_eq!(tasks[1].state.ctm.apply([10., 0.]), [23., 4.]);
    assert_eq!(tasks[3].state.ctm, Affine::IDENTITY);
    assert!(tasks[3].state.dash.is_empty());
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let image = draw(&list, &view, [0; 2], 48, 32);
    for y in 0..32 {
        for x in 0..48 {
            let expected = if (27..29).contains(&y) && (3..23).contains(&x) && (x - 1) % 8 < 4 {
                [128, 128, 128, 255]
            } else if y == 21 && x < 10 {
                BLACK
            } else {
                WHITE
            };
            assert_eq!(pixel(&image, x, y), expected, "{x},{y}");
        }
    }
}

#[test]
fn clip_is_deferred_intersects_compound_paths_and_restores_on_q() {
    let (page, list) = program(
        "2 w 1 0 0 RG 4 4 28 24 re W S q 5 5 m 30 5 l 5 30 l h 8 8 4 4 re W*",
        "n 0 0 1 rg 0 0 48 32 re f Q 0 12 48 2 re f",
    )
    .unwrap();
    assert!(matches!(list.tasks()[0].operation, Stroke(_)));
    assert!(matches!(
        list.tasks()[1].operation,
        Clip(_, FillRule::NonZero)
    ));
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let image = draw(&list, &view, [0; 2], 48, 32);
    assert_eq!(pixel(&image, 3, 9), RED);
    assert_eq!(pixel(&image, 6, 21), BLUE);
    assert_eq!(pixel(&image, 10, 21), WHITE);
    assert_eq!(pixel(&image, 22, 10), WHITE);
    assert_eq!(pixel(&image, 31, 19), BLACK);
    assert_eq!(pixel(&image, 32, 19), RED);
    assert_eq!(pixel(&image, 33, 19), WHITE);
    let tile = draw(&list, &view, [3, 7], 31, 20);
    for y in 0..20 {
        for x in 0..31 {
            assert_eq!(pixel(&tile, x, y), pixel(&image, x + 3, y + 7));
        }
    }
}

#[test]
fn explicit_color_spaces_are_independent_and_later_paint_covers_earlier_ink() {
    let (page, list) = program(
        "/DeviceRGB cs 1 0 0 sc /DeviceGray CS .2 SC 2 w 2 2 14 12 re B q /DeviceGray cs .5 scn 4 4 8 8 re f",
        "Q 0 0 1 scn 8 8 8 8 re W b 0 1 0 sc 10 10 20 20 re f",
    ).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let image = draw(&list, &view, [0; 2], 48, 32);
    assert_eq!(pixel(&image, 6, 19), RED);
    assert_eq!(pixel(&image, 5, 24), [128, 128, 128, 255]);
    assert_eq!(pixel(&image, 9, 21), BLUE);
    assert_eq!(pixel(&image, 15, 18), [0, 255, 0, 255]);
    assert_eq!(pixel(&image, 16, 18), [51, 51, 51, 255]);
    assert_eq!(pixel(&image, 17, 18), WHITE);
    assert_eq!(
        program("/DeviceRGB cs", "1 sc").unwrap_err(),
        Error::Invalid
    );
    assert_eq!(
        program("/DeviceCMYK CS", "").unwrap_err(),
        Error::Unsupported
    );
}

#[test]
fn abbreviated_cubics_close_and_hairlines_keep_user_space_dashes() {
    let (page, list) = program(
        "0 0 m 1 2 3 4 v 5 6 7 8 y b*",
        "3 0 0 4 0 0 cm [1] 0 d 0 w 0 5 m 10 5 l S",
    )
    .unwrap();
    let Fill(commands, FillRule::EvenOdd) = &list.tasks()[0].operation else {
        panic!()
    };
    assert_eq!(
        &**commands,
        &[
            MoveTo([0., 0.]),
            CubicTo([0., 0.], [1., 2.], [3., 4.]),
            CubicTo([5., 6.], [7., 8.], [7., 8.]),
            Close,
        ]
    );
    let image = draw(
        &list,
        &Viewport::new(&page, 1., 1.).unwrap(),
        [0; 2],
        48,
        32,
    );
    for x in 0..30 {
        assert_eq!(pixel(&image, x, 10), WHITE);
        assert_eq!(pixel(&image, x, 11), if x % 6 < 3 { BLACK } else { WHITE });
        assert_eq!(pixel(&image, x, 12), WHITE);
    }
}

fn form_source(program: &str, form: &str, resources: &str) -> MemorySource {
    document(&[
        CATALOG,
        PAGES,
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</XObject 8 0 R/Font<</F 10 0 R>>>>>>",
        &stream("", program),
        &stream(
            &format!("/Subtype/Form/BBox[0 0 4 5]/Matrix[2 0 0 1 3 1]{resources}"),
            form,
        ),
        &stream("/Subtype/Image/Filter/DCTDecode", "deferred"),
        &stream("/Subtype/Image", ""),
        "<</Child 5 0 R/Im 6 0 R>>",
        "<</XObject<</Im 7 0 R>>/Font<</F 11 0 R>>>>",
        "<</Type/Font>>",
        "<</Type/Font>>",
    ])
}

#[test]
fn form_bbox_matrix_and_shadowed_resources_stay_between_the_callers_tasks() {
    let source = form_source(
        "2 0 0 1 1 2 cm 1 0 0 rg /Im Do /Child Do BT /F 10 Tf 1 2 Td (Q) Tj ET /Im Do 0 0 2 2 re f",
        "0 0 1 rg -10 -10 30 30 re f /Im Do BT /F 12 Tf [(x) 2 <79>] TJ ET",
        "/Resources 9 0 R",
    );
    let (page, list) = interpret(&source).unwrap();
    let mut order = Vec::new();
    for task in list.tasks() {
        match &task.operation {
            BeginForm { reference, .. } => order.push(reference.0),
            EndForm => order.push(0),
            Image { reference, .. } => {
                order.push(reference.0);
                if reference.0 == 7 {
                    assert_eq!(task.stream, (5, 0));
                    assert_eq!(task.state.ctm.apply([4., 5.]), [23., 8.]);
                } else {
                    assert_eq!(task.state.ctm.apply([4., 5.]), [9., 7.]);
                    assert_eq!(*task.state.resources, page.resources);
                }
            }
            Text { operator, operands } if operator == b"TJ" || operator == b"Tj" => {
                order.push(task.stream.0);
                if operator == b"TJ" {
                    assert_eq!(operands[0], b"[(x) 2 <79>]");
                    assert!(task.state.resources.windows(9).any(|w| w == b"/F 11 0 R"));
                } else {
                    assert_eq!(operands[0], b"(Q)");
                    assert_eq!(*task.state.resources, page.resources);
                }
            }
            _ => (),
        }
    }
    assert_eq!(order, [6, 5, 7, 5, 0, 4, 6]);
    let image = draw(
        &list,
        &Viewport::new(&page, 1., 1.).unwrap(),
        [0; 2],
        48,
        32,
    );
    for y in 0..32 {
        for x in 0..48 {
            let color = if (7..23).contains(&x) && (24..29).contains(&y) {
                BLUE
            } else if (1..5).contains(&x) && (28..30).contains(&y) {
                RED
            } else {
                WHITE
            };
            assert_eq!(pixel(&image, x, y), color, "{x},{y}");
        }
    }
}

#[test]
fn page_rotation_crop_unit_zoom_dpr_and_tile_use_the_same_mapping() {
    for (rotation, size, corner) in [
        (0, [90., 45.], [0., 45.]),
        (90, [45., 90.], [0., 0.]),
        (180, [90., 45.], [90., 0.]),
        (270, [45., 90.], [45., 90.]),
    ] {
        let (page, list) = interpret(&document(&[
            CATALOG, PAGES,
            &format!("<</Type/Page/Parent 2 0 R/CropBox[5 8 37 24]/UserUnit 1.5/Rotate {rotation}/Contents 4 0 R>>"),
            &stream("", "0 0 48 32 re f 1 0 0 rg 8 10 8 6 re f"),
        ])).unwrap();
        let view = Viewport::new(&page, 1.25, 1.5).unwrap();
        assert_eq!(view.size(), size);
        assert_eq!(view.to_tile([5., 8.], [0; 2]), corner);
        let origin = [9, 11];
        for user in [[5., 8.], [37., 24.], [5., 24.], [37., 8.], [13.125, 14.25]] {
            let local = view.to_tile(user, origin);
            let global = view.transform().apply(user);
            assert_eq!(local, [global[0] - 9., global[1] - 11.]);
            let back = view.to_user(local.map(f64::round), origin);
            let error = (back[0] - user[0]).hypot(back[1] - user[1]) * 2.8125;
            assert!(error <= 1., "{rotation} {user:?}: {error}");
        }
        let full = draw(&list, &view, [0; 2], 92, 92);
        let tile = draw(&list, &view, origin, 80, 80);
        let [x, y] = view.transform().apply([12., 13.]);
        assert_eq!(pixel(&full, x as usize, y as usize), RED);
        for y in 0..92 {
            for x in 0..92 {
                let p = pixel(&full, x, y);
                assert_eq!(p == WHITE, x >= size[0] as usize || y >= size[1] as usize);
                if (9..89).contains(&x) && (11..91).contains(&y) {
                    assert_eq!(p, pixel(&tile, x - 9, y - 11));
                }
            }
        }
        assert!(Viewport::new(&page, 0., 1.).is_err());
        assert!(Viewport::new(&page, 1., f64::INFINITY).is_err());
    }
}

#[test]
fn malformed_truncated_excessive_and_cancelled_programs_do_not_publish() {
    for code in [
        "1 2",
        "0 0 m 3 l",
        "1 0 0 1 5 cm",
        "1 2 rg",
        "[1 2] d",
        "[0 0] 1 d",
        "-1 w",
        "1 2 l S",
        "q",
        "Q",
        "BT (oops) Tj",
        "BT (oops Tj ET",
        "0 0 1 2 re W",
    ] {
        assert_eq!(
            program("0 0 1 1 re f", code).unwrap_err(),
            Error::Invalid,
            "{code}"
        );
    }
    assert_eq!(program("", "BI").unwrap_err(), Error::Unsupported);
    assert_eq!(program(&"q ".repeat(65), "").unwrap_err(), Error::Limit);
    assert!(program(&"q ".repeat(64), &"Q ".repeat(64)).is_ok());
    assert_eq!(
        program(&"0 0 m ".repeat(16_385), "S").unwrap_err(),
        Error::Limit
    );
    let recursive = form_source("/Child Do", "/Child Do", "");
    assert_eq!(interpret(&recursive).unwrap_err(), Error::Cycle);
    assert_eq!(
        interpret(&form_source("q /Child Do Q", "Q", "")).unwrap_err(),
        Error::Invalid
    );
    let source = form_source("/Child Do /Child Do", "0 0 1 1 re f", "");
    let (page, list) = interpret(&source).unwrap();
    let c = Cancellation::default();
    let limits = Limits {
        decoded_bytes: 37,
        ..Limits::default()
    };
    let pdf = Bootstrap::open(&source, &c, limits).unwrap();
    assert_eq!(pdf.display_list(&page, &c).unwrap_err(), Error::Limit);
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let mut tile = draw(&list, &view, [0; 2], 8, 8);
    c.cancel();
    assert_eq!(
        pdf.display_list(&page, &c).unwrap_err(),
        Error::Read(ReadError::Cancelled)
    );
    assert_eq!(
        list.render_paths(&mut tile, &view, &c),
        Err(raster::Error::Cancelled)
    );
}

#[test]
fn distinct_form_references_still_have_a_depth_limit() {
    for depth in [16, 17] {
        let mut objects = vec![
            CATALOG.to_owned(),
            PAGES.to_owned(),
            "<</Type/Page/Parent 2 0 R/Resources<</XObject<</N 5 0 R>>>>/Contents 4 0 R>>"
                .to_owned(),
            stream("", "/N Do"),
        ];
        for id in 5..(depth + 4) {
            objects.push(stream(
                &format!(
                    "/Subtype/Form/BBox[0 0 5 5]/Resources<</XObject<</N {} 0 R>>>>",
                    id + 1
                ),
                "/N Do",
            ));
        }
        objects.push(stream("/Subtype/Form/BBox[0 0 5 5]", "0 0 5 5 re f"));
        let result = interpret(&document(
            &objects.iter().map(String::as_str).collect::<Vec<_>>(),
        ));
        if depth == 16 {
            let (page, list) = result.unwrap();
            let view = Viewport::new(&page, 1., 1.).unwrap();
            assert_eq!(pixel(&draw(&list, &view, [0; 2], 48, 32), 4, 27), BLACK);
        } else {
            assert_eq!(result.unwrap_err(), Error::Limit);
        }
    }
}

fn example(file: &str) -> (Page, DisplayList) {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_PDF_EXAMPLES").unwrap());
    let source =
        MemorySource::from_file(dir.join(file), 1 << 20, &Cancellation::default()).unwrap();
    interpret(&source).unwrap()
}

#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn simple_real_page_line_dashes_rectangle_curve_then_text() {
    let (page, list) = example("Simple PDF 2.0 file.pdf");
    assert_eq!(page.reference, (4, 0));
    let tasks = list.tasks();
    assert_eq!(tasks.len(), 13);
    assert!(tasks[..8].iter().all(|task| task.stream == (5, 0)));
    assert!(tasks[8..].iter().all(|task| task.stream == (6, 0)));
    assert!(matches!(tasks[1].operation, Stroke(_)));
    assert!(matches!(tasks[2].operation, Stroke(_)));
    assert_eq!(&*tasks[2].state.dash, &[4., 6.]);
    for i in [3, 5] {
        assert!(matches!(tasks[i].operation, Fill(_, FillRule::NonZero)));
        assert!(matches!(tasks[i + 1].operation, Stroke(_)));
        assert_eq!(tasks[i].offset, tasks[i + 1].offset);
    }
    assert!(
        matches!(&tasks[10].operation, Text { operator, operands } if operator == b"Td" && operands == &[b"100", b"100"])
    );
    assert!(
        matches!(&tasks[11].operation, Text { operator, operands } if operator == b"Tj" && operands[0] == b"(Hello World)")
    );
    assert_eq!(tasks[11].state.fill, BLACK);
    let view = Viewport::new(&page, 2., 1.).unwrap();
    let image = draw(&list, &view, [0; 2], 1224, 792);
    let gray = [179, 179, 179, 255];
    let border = [128, 26, 51, 255];
    let mut curve = [usize::MAX, usize::MAX, 0, 0];
    for y in 0..792 {
        for x in 0..1224 {
            let actual = pixel(&image, x, y);
            let line = (299..301).contains(&x) && (92..292).contains(&y);
            let dash = (300..800).contains(&x) && (288..296).contains(&y) && x % 20 < 8;
            let expected = if line || dash {
                BLACK
            } else if (401..499).contains(&x) && (43..191).contains(&y) {
                [128, 191, 255, 255]
            } else if (399..501).contains(&x) && (41..193).contains(&y) {
                RED
            } else if actual == gray || actual == border {
                curve = [
                    x.min(curve[0]),
                    y.min(curve[1]),
                    x.max(curve[2]),
                    y.max(curve[3]),
                ];
                continue;
            } else {
                WHITE
            };
            assert_eq!(actual, expected, "{x},{y}");
        }
    }
    assert_eq!(curve, [599, 41, 800, 192]);
    assert_eq!(pixel(&image, 700, 41), border);
    assert_eq!(pixel(&image, 700, 60), gray);
    assert_eq!(pixel(&image, 620, 60), WHITE);
    assert_eq!(pixel(&image, 620, 150), gray);
    assert_eq!(pixel(&image, 700, 192), border);
}

#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn utf8_real_marked_text_image_then_two_forms_with_clipped_paths() {
    let (page, list) = example("pdf20-utf8-test.pdf");
    let calls: Vec<_> = list
        .tasks()
        .iter()
        .filter_map(|task| match &task.operation {
            Text { operator, .. } if operator == b"TJ" => Some(task.stream.0),
            Image { reference, .. } | BeginForm { reference, .. } => Some(reference.0),
            _ => None,
        })
        .collect();
    assert_eq!(calls, [15, 15, 15, 15, 15, 19, 17, 18]);
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let image = draw(&list, &view, [0; 2], 596, 842);
    assert_eq!(pixel(&image, 100, 600), RED);
    assert_eq!(pixel(&image, 300, 400), BLUE);
    assert_eq!(pixel(&image, 560, 400), WHITE);
}

#[test]
fn sequential_rectangular_clips_and_forms_do_not_exhaust_mask_budget() {
    let mut ops = String::new();
    for i in 0..24 {
        let x = i * 20;
        ops.push_str(&format!("q {x} 10 10 20 re W n 0 g 0 0 1404 1872 re f Q "));
    }
    let source = document(&[
        CATALOG,
        "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 1404 1872]/Resources<<>>>>",
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
        &stream("", &ops),
    ]);
    let (page, list) = interpret(&source).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let layout = Layout {
        width: 1404,
        height: 1872,
        stride: 1404,
        format: Format::Gray8,
    };
    let mut surface = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into()).unwrap();
    list.render_paths(&mut surface, &view, &Cancellation::default())
        .unwrap();
    // Device y for PDF y in [10, 30] on height 1872 is [1842, 1862).
    let row = 1850 * 1404;
    for i in 0..24 {
        assert_eq!(surface.bytes()[row + i * 20 + 5], 0, "inside clip {i}");
        assert_eq!(surface.bytes()[row + i * 20 + 15], 255, "outside clip {i}");
    }

    let mut form_ops = String::new();
    for i in 0..24 {
        form_ops.push_str(&format!("q 1 0 0 1 {} 10 cm /Child Do Q ", i * 20));
    }
    let form_doc = document(&[
        CATALOG,
        "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 1404 1872]/Resources<</XObject<</Child 5 0 R>>>>>>",
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
        &stream("", &form_ops),
        &stream("/Subtype/Form/BBox[0 0 10 20]", "0 g -5 -5 30 30 re f"),
    ]);
    let (page, list) = interpret(&form_doc).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let mut surface = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into()).unwrap();
    list.render_paths(&mut surface, &view, &Cancellation::default())
        .unwrap();
    for i in 0..24 {
        assert_eq!(surface.bytes()[row + i * 20 + 5], 0, "inside form {i}");
        assert_eq!(surface.bytes()[row + i * 20 + 15], 255, "outside form {i}");
    }
}

#[test]
fn rotated_empty_and_mixed_rectangular_clips_match_exact_bounds_and_tiles() {
    // 1. 90-degree rotated rectangle clip (axis-aligned after transform).
    // 2. 45-degree rotated rectangle clip (non-axis-aligned, uses mask).
    // 3. Disjoint and zero-area rectangular clip intersections, restored by Q.
    // 4. Rectangular clip combined with a triangular clip mask.
    let (page, list) = program(
        "q 0 1 -1 0 12 4 cm 0 0 10 8 re W n 1 0 0 rg -20 -20 60 60 re f Q \
         q 0.70710678 0.70710678 -0.70710678 0.70710678 24 8 cm 0 0 8 8 re W n 0 0 1 rg -20 -20 60 60 re f Q \
         q 2 2 10 10 re W n q 20 20 10 10 re W n 0 g 0 0 48 32 re f Q \
         q 2 2 0 10 re W n 0 g 0 0 48 32 re f Q Q",
        "q 30 2 m 46 2 l 30 18 l h W n 32 4 10 10 re W n 0 g 0 0 48 32 re f Q",
    )
    .unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let full = draw(&list, &view, [0; 2], 48, 32);
    // 90-degree rotated [0,10]x[0,8] -> PDF x in [4,12], y in [4,14] -> device x in [4,12), y in [18,28).
    assert_eq!(pixel(&full, 8, 22), RED);
    assert_eq!(pixel(&full, 3, 22), WHITE);
    assert_eq!(pixel(&full, 12, 22), WHITE);
    // 45-degree rotated square centered around PDF (24, 13.66) -> device (24, 18).
    assert_eq!(pixel(&full, 24, 18), BLUE);
    // Disjoint/zero-area clips painted nothing in PDF [2,12]x[2,12] (device x in [2,12), y in [20,30)).
    assert_eq!(pixel(&full, 2, 29), WHITE);
    // Triangle (30,2)-(46,2)-(30,18) intersected with rect [32,42]x[4,14]:
    // PDF (34, 6) is inside both -> device (34, 25).
    // PDF (40, 12) is inside rect but outside triangle (x+y = 52 > 48) -> device (40, 19).
    // PDF (31, 4) is inside triangle but outside rect -> device (31, 27).
    assert_eq!(pixel(&full, 34, 25), BLACK);
    assert_eq!(pixel(&full, 40, 19), WHITE);
    assert_eq!(pixel(&full, 31, 27), WHITE);

    let tile = draw(&list, &view, [5, 7], 38, 22);
    for y in 0..22 {
        for x in 0..38 {
            assert_eq!(pixel(&tile, x, y), pixel(&full, x + 5, y + 7), "{x},{y}");
        }
    }
}

#[test]
fn sequential_non_rectangular_clips_refund_budget_while_nested_respect_peak_limit() {
    let layout = Layout {
        width: 1404,
        height: 1872,
        stride: 1404,
        format: Format::Gray8,
    };
    let make_doc = |ops: &str| {
        document(&[
            CATALOG,
            "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 1404 1872]/Resources<<>>>>",
            "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
            &stream("", ops),
        ])
    };

    // 20 sequential q ... <triangle> W n ... Q clips refund budget on Restore.
    let mut seq_q = String::new();
    for i in 0..20 {
        let x = i * 30;
        seq_q.push_str(&format!(
            "q {x} 10 m {} 10 l {x} 30 l h W n 0 g 0 0 1404 1872 re f Q ",
            x + 20
        ));
    }
    let (page, list) = interpret(&make_doc(&seq_q)).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let mut surface = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into()).unwrap();
    list.render_paths(&mut surface, &view, &Cancellation::default())
        .unwrap();
    let row = 1858 * 1404; // PDF y = 14
    for i in 0..20 {
        assert_eq!(surface.bytes()[row + i * 30 + 2], 0, "inside tri {i}");
        assert_eq!(surface.bytes()[row + i * 30 + 25], 255, "outside tri {i}");
    }

    // 20 sequential unstacked non-rectangular clips refund budget on mask replacement.
    let mut seq_replace = String::new();
    for _ in 0..20 {
        seq_replace.push_str("0 0 m 200 0 l 0 200 l h W n ");
    }
    seq_replace.push_str("0 g 0 0 1404 1872 re f");
    let (page, list) = interpret(&make_doc(&seq_replace)).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let mut surface = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into()).unwrap();
    list.render_paths(&mut surface, &view, &Cancellation::default())
        .unwrap();
    assert_eq!(surface.bytes()[1860 * 1404 + 10], 0);

    // 7 nested live non-rectangular clips exceed the 16 MiB peak mask budget.
    let nested = format!(
        "{} {}",
        "q 0 0 m 200 0 l 0 200 l h W n ".repeat(7),
        "Q ".repeat(7)
    );
    let (page, list) = interpret(&make_doc(&nested)).unwrap();
    let view = Viewport::new(&page, 1., 1.).unwrap();
    let mut surface = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into()).unwrap();
    assert_eq!(
        list.render_paths(&mut surface, &view, &Cancellation::default()),
        Err(raster::Error::LimitExceeded)
    );
}
