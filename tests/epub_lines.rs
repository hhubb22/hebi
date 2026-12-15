use hebi::{
    epub::{
        Container,
        chapter::{Access, Asset, Chapter, SourceText},
        lines::{
            Cluster, Error, Font, Limits, Lines, Options, Rect, Substitution, WritingMode::*,
            layout,
        },
        publication::{Layout, OccurrenceId, Progression, Publication, Spread},
    },
    raster::{self, Format, Surface},
    session::{Event, Notice, Outcome, Session},
    source::{Cancellation, MemorySource},
};

const CJK: &[u8] = include_bytes!("fixtures/cjk/NotoSansJP-test.ttf");

fn sample(head: &str, body: &str) -> Chapter {
    let xhtml = format!(
        r#"<html xmlns="http://www.w3.org/1999/xhtml"><head>{head}</head><body>{body}</body></html>"#
    );
    let doc = roxmltree::Document::parse(&xhtml).unwrap();
    let body = doc.root_element().last_element_child().unwrap();
    let texts = body
        .descendants()
        .filter(|n| n.is_text())
        .map(|n| {
            let mut path = n
                .ancestors()
                .take_while(|a| *a != doc.root_element())
                .map(|a| (a.prev_siblings().count() - 1) as u32)
                .collect::<Vec<_>>();
            path.reverse();
            SourceText {
                path,
                text: n.text().unwrap().into(),
            }
        })
        .collect();
    Chapter {
        occurrence: OccurrenceId(2),
        path: "EPUB/test.xhtml".into(),
        progression: Progression::Default,
        layout: Layout::Reflowable,
        spread: Spread::Auto,
        slot: None,
        viewport: None,
        xhtml,
        texts,
        fragments: Default::default(),
        links: Vec::new(),
        assets: Default::default(),
        missing: Default::default(),
    }
}

fn options() -> Options<'static> {
    Options {
        width: 640.,
        height: 256.,
        font_size: 32.,
        fallback: Some(CJK),
        ..Options::default()
    }
}

fn render(lines: &Lines<'_>, width: u32, height: u32) -> Surface {
    let spec = raster::Layout {
        width,
        height,
        stride: width as usize,
        format: Format::Gray8,
    };
    let mut surface = Surface::new(spec, vec![255; spec.byte_len().unwrap()].into()).unwrap();
    lines
        .draw(
            &mut surface,
            [0..width, 0..height],
            &Cancellation::default(),
        )
        .unwrap();
    surface
}

fn center(bounds: Rect) -> [f64; 2] {
    std::array::from_fn(|i| (bounds.min[i] + bounds.max[i]) / 2.)
}

// Hit a painted pixel, not just an inferred box center.
fn check_ink(lines: &Lines<'_>, image: &Surface, cluster: &Cluster<'_>) {
    let ink = cluster.glyphs[0].ink.unwrap();
    let stride = image.layout().stride;
    for y in ink.min[1] as usize..ink.max[1].ceil() as usize {
        for x in ink.min[0] as usize..ink.max[0].ceil() as usize {
            let p = [x as f64 + 0.5, y as f64 + 0.5];
            if cluster.bounds.contains(p) && image.bytes()[stride * y + x] < 255 {
                assert_eq!(lines.hit_test(p).unwrap().source, cluster.source);
                return;
            }
        }
    }
    panic!("no ink for {:?}", cluster.source);
}

#[test]
fn horizontal_metrics_kerning_and_word_breaks_not_character_counts() {
    let c = Cancellation::default();
    let book = sample("", "<p>iiii</p><p>WW</p><p>ii   iiii</p><p>AV</p>");
    let result = layout(
        &book,
        Options {
            width: 41.,
            ..options()
        },
        &c,
    )
    .unwrap();
    let lines = &result.lines;
    assert_eq!(
        lines.iter().map(|l| l.clusters.len()).collect::<Vec<_>>(),
        [4, 1, 1, 2, 4, 2]
    );
    // Liberation Sans Regular: 2048 units/em, i=455, W=1933, AV pair -152.
    assert_eq!(lines[0].bounds.max[0], 4. * 455. / 64.);
    assert_eq!(lines[1].bounds.max[0], 1933. / 64.);
    assert_eq!(lines[5].bounds.max[0], (2. * 1366. - 152.) / 64.);
    assert_eq!(lines[4].clusters[0].source.start.utf16, 5);
    assert_eq!(lines[0].bounds.max[1], lines[1].bounds.min[1]);
    let wide = layout(&book, options(), &c).unwrap();
    assert_eq!(wide.lines.len(), 4);
    let space = &wide.lines[2].clusters[2];
    assert_eq!((space.source.start.utf16, space.source.end.utf16), (2, 5));
    assert!(space.glyphs[0].ink.is_none());
    assert_eq!(
        wide.hit_test(center(space.bounds)).unwrap().source,
        space.source
    );
    assert_eq!(
        wide.lines[2].clusters[3].source,
        lines[4].clusters[0].source
    );
}

#[test]
fn very_narrow_lines_keep_graphemes_across_nodes_and_original_utf16() {
    let book = sample("", "<p>e<!--omitted--><span>\u{301}</span>👩‍💻a\u{301}x</p>");
    let lines = layout(
        &book,
        Options {
            width: 0.01,
            ..options()
        },
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(lines.lines.len(), 4);
    let first = &lines.lines[0].clusters[0];
    assert_eq!(first.source.start.path, [1, 0, 0]);
    assert_eq!(first.source.end.path, [1, 0, 2, 0]);
    assert_eq!(first.source.end.utf16, 1);
    assert_eq!(first.glyphs.len(), 1);
    assert!(!first.missing);
    let emoji = &lines.lines[1].clusters[0];
    assert_eq!(emoji.source.start.path, [1, 0, 3]);
    assert_eq!((emoji.source.start.utf16, emoji.source.end.utf16), (0, 5));
    assert!(emoji.missing && emoji.substitution == Some(Substitution::MissingGlyph));
    assert_eq!(emoji.glyphs.len(), 1);
    assert!(emoji.glyphs[0].ink.is_some());
    let accent = &lines.lines[2].clusters[0];
    assert_eq!((accent.source.start.utf16, accent.source.end.utf16), (5, 7));
    assert_eq!(lines.lines[3].clusters[0].source.start.utf16, 7);
    let image = render(&lines, 64, 180);
    for line in &lines.lines {
        assert_eq!(line.clusters.len(), 1);
        check_ink(&lines, &image, &line.clusters[0]);
    }
}

#[test]
fn hit_cells_are_half_open_and_include_ink_overhang() {
    let book = sample("", "<p>jW</p>");
    let lines = layout(&book, options(), &Cancellation::default()).unwrap();
    let pair = &lines.lines[0].clusters;
    let j = pair[0].glyphs[0].ink.unwrap();
    assert_eq!(j.min[0], -50. / 64.);
    assert_eq!(lines.hit_test(j.min).unwrap().source, pair[0].source);
    assert!(lines.hit_test([j.min[0] - 0.001, j.min[1]]).is_none());
    let boundary = [pair[0].bounds.max[0], center(pair[0].bounds)[1]];
    assert_eq!(lines.hit_test(boundary).unwrap().source, pair[1].source);
    assert!(
        lines
            .hit_test([pair[1].bounds.max[0], boundary[1]])
            .is_none()
    );
    assert!(lines.hit_test([0., pair[0].bounds.max[1]]).is_none());
    assert!(lines.hit_test([f64::NAN, 1.]).is_none());
}

#[test]
fn linked_css_inline_cascade_actual_font_and_substitution_diagnostics() {
    let mut book = sample(
        r#"<link rel="stylesheet" href="hebi-resource:1-0"/>
        <style>p {font-size: 30px;} .accent {color: #fff;} #blue {color: #00f !important;}</style>"#,
        r#"<p class="main">中<span class="accent" id="blue" style="color: #f00;font-size: 150%;">T</span><span style="display:none">hidden</span>日<br/>本</p>
        <p style="font-family: Broken;">A</p><p style="font-family: Unknown, CJK;">文</p>"#,
    );
    book.assets.insert(
        "hebi-resource:1-0".into(),
        Asset {
            path: "EPUB/a.css".into(),
            media_type: "text/css".into(),
            bytes: br#"
        @font-face {font-family: 'CJK'; src: url('hebi-resource:1-1');}
        @font-face {font-family: Broken; src: url('hebi-resource:1-2');}
        a, p.main {font-family: CJK; font-size: 20px;}"#
                .to_vec(),
        },
    );
    for (id, bytes) in [(1, CJK), (2, &b"OTTOinvalid"[..])] {
        book.assets.insert(
            format!("hebi-resource:1-{id}"),
            Asset {
                path: format!("EPUB/{id}.otf"),
                media_type: "font/otf".into(),
                bytes: bytes.to_vec(),
            },
        );
    }
    let result = layout(&book, Options::default(), &Cancellation::default()).unwrap();
    assert_eq!(result.lines.len(), 4);
    let p = &result.lines[0].clusters;
    assert_eq!(p.len(), 3);
    assert_eq!(p[0].font, Font::Embedded("EPUB/1.otf"));
    assert_eq!(p[0].substitution, None);
    assert_eq!(p[0].size, 20.);
    assert_eq!(p[0].bounds.max[0], 20.);
    assert_eq!(p[1].size, 30.);
    assert_eq!(p[1].color, [0, 0, 255, 255]);
    assert_eq!(p[1].font, Font::LiberationSans);
    assert_eq!(p[1].substitution, Some(Substitution::MissingGlyph));
    assert!(!p[1].missing);
    assert_eq!(p[2].source.start.path, [1, 0, 3]);
    assert_eq!(
        result.lines[2].clusters[0].substitution,
        Some(Substitution::UnsupportedFont)
    );
    let last = &result.lines[3].clusters[0];
    assert_eq!(last.substitution, Some(Substitution::UnavailableFamily));
    assert_eq!(last.font, p[0].font);
}

#[test]
fn both_vertical_directions_turn_the_outline_not_the_hit_axis() {
    let c = Cancellation::default();
    for (mode, value) in [(VerticalLr, "vertical-lr"), (VerticalRl, "vertical-rl")] {
        let mut book = sample(
            &format!("<style>html {{writing-mode: {value};}}</style>"),
            r#"<p>中テT<span style="text-orientation: upright;">T</span><span style="text-orientation: sideways;">文</span></p><p>日</p>"#,
        );
        for progression in [Progression::Rtl, Progression::Ltr] {
            book.progression = progression;
            let lines = layout(&book, options(), &c).unwrap();
            assert_eq!(lines.lines.len(), 2);
            let a = &lines.lines[0];
            let b = &lines.lines[1];
            assert_eq!(a.mode, mode);
            if mode == VerticalRl {
                assert_eq!(a.bounds.max[0], 640.);
                assert_eq!(a.bounds.min[0], b.bounds.max[0]);
            } else {
                assert_eq!(a.bounds.min[0], 0.);
                assert_eq!(a.bounds.max[0], b.bounds.min[0]);
            }
            assert_eq!(a.clusters[0].bounds.max[1], 32.);
            assert_eq!(a.clusters[1].bounds.max[1], 64.);
            // Noto's vertical GSUB substitutes glyph 31 for horizontal テ (9).
            assert_eq!(a.clusters[1].glyphs[0].id, 31);
            assert_eq!(a.clusters[2].bounds.max[1], 64. + 1251. / 64.);
            let image = render(&lines, 640, 256);
            for (g, expected) in a.clusters.iter().zip([false, false, true, false, true]) {
                assert_eq!(g.rotated, expected);
                assert_eq!(g.glyphs[0].transform.0[1] > 0., expected);
                assert!(!g.missing);
                check_ink(&lines, &image, g);
            }
            let narrow = layout(
                &book,
                Options {
                    height: 1.,
                    ..options()
                },
                &c,
            )
            .unwrap();
            assert_eq!(narrow.lines.len(), 6);
            assert_eq!(narrow.lines[2].clusters[0].source, a.clusters[2].source);
        }
    }
}

#[test]
fn local_writing_modes_and_clip_preserve_one_coordinate_system() {
    let c = Cancellation::default();
    let book = sample(
        "<style>.local { -epub-writing-mode: vertical-rl; }</style>",
        r#"<p>テ</p><p class="local">テ</p><p>テ</p>"#,
    );
    let lines = layout(&book, options(), &c).unwrap();
    let [a, b, d] = lines.lines.as_slice() else {
        panic!("expected three lines")
    };
    assert_eq!(
        [a.mode, b.mode, d.mode],
        [HorizontalTb, VerticalRl, HorizontalTb]
    );
    assert_eq!(a.clusters[0].glyphs[0].id, 9);
    assert_eq!(a.bounds.max[1], b.bounds.min[1]);
    assert_eq!(d.bounds.min[1], b.bounds.max[1]);
    let all = render(&lines, 640, 256);
    let gray = all.layout();
    let mut clipped = Surface::new(gray, vec![255; gray.byte_len().unwrap()].into()).unwrap();
    lines.draw(&mut clipped, [608..640, 0..256], &c).unwrap();
    check_ink(&lines, &clipped, &b.clusters[0]);
    for (row, expected) in clipped.bytes().chunks(640).zip(all.bytes().chunks(640)) {
        assert!(row[..608].iter().all(|&v| v == 255));
        assert_eq!(&row[608..], &expected[608..]);
    }
}

#[test]
fn budgets_fail_closed_and_cancel_disallows_drawing() {
    let book = sample("", "<p>TT</p>");
    let c = Cancellation::default();
    let defaults = Limits::default();
    for limits in [
        Limits {
            characters: 1,
            ..defaults
        },
        Limits {
            glyphs: 1,
            ..defaults
        },
        Limits {
            lines: 1,
            ..defaults
        },
        Limits {
            commands: 1,
            ..defaults
        },
        // T uses ten path commands. A cache hit must charge the second T too.
        Limits {
            commands: 19,
            ..defaults
        },
    ] {
        assert_eq!(
            layout(
                &book,
                Options {
                    width: 1.,
                    limits,
                    ..options()
                },
                &c
            )
            .unwrap_err(),
            Error::LimitExceeded
        );
    }
    for width in [0., -1., f64::NAN, f64::INFINITY] {
        assert_eq!(
            layout(&book, Options { width, ..options() }, &c).unwrap_err(),
            Error::InvalidOptions
        );
    }
    let bad = sample("", &format!("a{}", "\u{301}".repeat(64)));
    assert_eq!(
        layout(&bad, options(), &c).unwrap_err(),
        Error::LimitExceeded
    );
    let exact = Limits {
        characters: 2,
        glyphs: 2,
        commands: 20,
        lines: 1,
    };
    let result = layout(
        &book,
        Options {
            limits: exact,
            ..options()
        },
        &c,
    )
    .unwrap();
    c.cancel();
    assert_eq!(layout(&book, options(), &c).unwrap_err(), Error::Cancelled);
    let mut surface = render(&result, 64, 64);
    assert_eq!(
        result.draw(&mut surface, [0..64, 0..64], &c),
        Err(raster::Error::Cancelled)
    );
}

#[test]
fn css_cascade_order_duplicate_classes_and_case_insensitive_values() {
    let c = Cancellation::default();
    let book = sample(
        r#"<style>
            * { color: BLACK; font-size: 10PX; }
            p { color: RED; font-size: 12px; }
            .a { color: GREEN; font-size: 14px; }
            p.a { color: BLUE; }
            .a.b { color: #00FF00; font-size: 16px; }
            .a.b { color: #112233; }
            #hero { color: #445566; font-size: 20px; }
            .imp { color: #ABCDEF !IMPORTANT; }
            #imp_id { color: #123456 !important; }
        </style>"#,
        concat!(
            r#"<p>T</p>"#,
            r#"<p class="a a">A</p>"#,
            r#"<p class="b a a">B</p>"#,
            r#"<p id="hero" class="a b">H</p>"#,
            r#"<p id="hero" class="a b" style="color: #778899; font-size: 1.5EM;">I</p>"#,
            r#"<p id="imp_id" class="imp" style="color: #010203;">S</p>"#,
            r#"<p id="imp_id" class="imp" style="color: #FEDBCA !IMPORTANT; font-size: 200%;">N</p>"#,
        ),
    );
    let result = layout(&book, Options::default(), &c).unwrap();
    assert_eq!(result.lines.len(), 7);
    let first = |i: usize| &result.lines[i].clusters[0];
    // Tag beats universal.
    assert_eq!(first(0).color, [255, 0, 0, 255]);
    assert_eq!(first(0).size, 12.);
    // Tag+class beats single class; duplicate class attribute does not break cascade.
    assert_eq!(first(1).color, [0, 0, 255, 255]);
    assert_eq!(first(1).size, 14.);
    // Multi-class beats tag+class; later source order wins on equal specificity.
    assert_eq!(first(2).color, [0x11, 0x22, 0x33, 255]);
    assert_eq!(first(2).size, 16.);
    // ID beats multi-class.
    assert_eq!(first(3).color, [0x44, 0x55, 0x66, 255]);
    assert_eq!(first(3).size, 20.);
    // Inline style beats ID; relative em resolves against parent (body -> 10px from *).
    assert_eq!(first(4).color, [0x77, 0x88, 0x99, 255]);
    assert_eq!(first(4).size, 15.);
    // Stylesheet !important (higher specificity #imp_id over .imp) beats normal inline style.
    assert_eq!(first(5).color, [0x12, 0x34, 0x56, 255]);
    // Inline !important beats stylesheet !important; % resolves against parent (10px -> 20px).
    assert_eq!(first(6).color, [0xFE, 0xDB, 0xCA, 255]);
    assert_eq!(first(6).size, 20.);
}

#[test]
fn large_class_stylesheet_stays_within_work_budget() {
    let c = Cancellation::default();
    let num_rules = 1_000;
    let num_elements = 2_000;
    let mut css = String::new();
    for r in 0..num_rules {
        css.push_str(&format!(
            ".cls{r} {{ color: #{:06x}; font-size: 16px; }}\n",
            (r * 7919) & 0xffffff
        ));
    }
    let mut body = String::new();
    for e in 0..num_elements {
        let cls = e % num_rules;
        body.push_str(&format!(r#"<p class="cls{cls}">a</p>"#));
    }
    let mut book = sample(
        r#"<link rel="stylesheet" href="hebi-resource:1-0"/>"#,
        &body,
    );
    book.assets.insert(
        "hebi-resource:1-0".into(),
        Asset {
            path: "EPUB/large.css".into(),
            media_type: "text/css".into(),
            bytes: css.into_bytes(),
        },
    );
    let result = layout(&book, Options::default(), &c).unwrap();
    assert_eq!(result.lines.len(), num_elements);
    assert_eq!(result.lines[0].clusters[0].color, [0, 0, 0, 255]);
    let expected_rgb = (3 * 7919) & 0xffffff;
    assert_eq!(
        result.lines[3].clusters[0].color,
        [
            ((expected_rgb >> 16) & 0xff) as u8,
            ((expected_rgb >> 8) & 0xff) as u8,
            (expected_rgb & 0xff) as u8,
            255,
        ]
    );
}

#[test]
fn pathological_universal_rules_still_exceed_work_budget() {
    let c = Cancellation::default();
    let css = "* { color: red; }\n".repeat(4096);
    let body = "<p>a</p>".repeat(500);
    let mut book = sample(
        r#"<link rel="stylesheet" href="hebi-resource:1-0"/>"#,
        &body,
    );
    book.assets.insert(
        "hebi-resource:1-0".into(),
        Asset {
            path: "EPUB/hostile.css".into(),
            media_type: "text/css".into(),
            bytes: css.into_bytes(),
        },
    );
    assert_eq!(
        layout(&book, Options::default(), &c).unwrap_err(),
        Error::LimitExceeded
    );
}

fn w3c(name: &str, expected: usize, inspect: impl Fn(&Chapter)) {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_EPUB_EXAMPLES").unwrap());
    let c = Cancellation::default();
    let source = MemorySource::from_file(dir.join(format!("{name}.epub")), 64 << 20, &c).unwrap();
    let book = Container::open(&source, Default::default(), &c).unwrap();
    let publication = Publication::open(&book, &c).unwrap();
    let mut session = Session::default();
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    let root = session
        .step(Event::Complete(probe.id, Outcome::Public))
        .effect
        .unwrap();
    assert_eq!(
        session
            .step(Event::Complete(root.id, Outcome::RootReady))
            .notice,
        Some(Notice::Ready)
    );
    let access = Access::Public(&session);
    let mut view = publication.static_view(access).unwrap();
    assert_eq!(publication.reading_order().count(), expected);
    for item in publication.reading_order() {
        let mount = view.mount(access, item.id, &c).unwrap();
        inspect(view.chapter(access, mount).unwrap());
    }
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to the W3C books packaged by verify_m0.py"]
fn w3c_franky_toys_glyf_metrics_ink_and_source() {
    w3c("cnt-css-fonts_ot", 1, |chapter| {
        let font = chapter.assets.values().next().unwrap();
        let face = ttf_parser::Face::parse(&font.bytes, 0).unwrap();
        assert!(face.tables().glyf.is_some() && face.tables().cff.is_none());
        let lines = layout(
            chapter,
            Options {
                width: 1280.,
                ..options()
            },
            &Cancellation::default(),
        )
        .unwrap();
        assert_eq!(lines.lines.len(), 2);
        let item = &lines.lines[1].clusters;
        assert_eq!(item.len(), 50);
        assert!(
            item.iter()
                .all(|g| g.font == Font::Embedded("EPUB/fonts/FrankyToys.otf")
                    && !g.missing
                    && g.substitution.is_none()
                    && g.source.start.path == [3, 3, 1, 0])
        );
        assert_eq!(item[0].glyphs[0].id, 55);
        // hmtx advance plus the GPOS pair adjustment for 'Th'.
        assert_eq!(item[0].bounds.max[0], (1116. - 65.) / 64.);
        let image = render(&lines, 1280, 128);
        // Intersections of Franky T's quadratic contours at pixel centers,
        // computed independently from the fontTools glyf points at 32px.
        for (y, span) in [
            (47, 1..17),
            (52, 6..12),
            (61, 7..12),
            (66, 8..11),
            (67, 9..10),
        ] {
            let row = &image.bytes()[y * 1280..][..17];
            for (x, &gray) in row.iter().enumerate() {
                assert_eq!(gray == 0, span.contains(&x), "Franky T ({x},{y})");
            }
        }
        for i in [18, 34, 43] {
            assert_eq!(item[i].source.start.utf16, i as u32);
            check_ink(&lines, &image, &item[i]);
        }
    });
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to the W3C books packaged by verify_m0.py"]
fn w3c_rtl_writing_modes_and_eight_orientation_hits() {
    let c = Cancellation::default();
    w3c("pkg-spine-progression_rtl", 4, |chapter| {
        assert_eq!(chapter.progression, Progression::Rtl);
        let result = layout(chapter, options(), &c).unwrap();
        assert_eq!(result.occurrence, chapter.occurrence);
        assert!(result.lines.iter().all(|l| l.mode == HorizontalTb));
    });
    w3c("css-epub-writing-mode", 3, |chapter| {
        let result = layout(chapter, options(), &c).unwrap();
        let mode = [HorizontalTb, VerticalRl, VerticalLr][chapter.occurrence.0];
        assert!(result.lines.iter().all(|l| l.mode == mode));
        let (a, b) = (&result.lines[0].bounds, &result.lines[1].bounds);
        match mode {
            HorizontalTb => assert!(a.min[1] < b.min[1]),
            VerticalRl => assert!(a.min[0] > b.min[0]),
            VerticalLr => assert!(a.min[0] < b.min[0]),
        }
    });
    w3c("css-epub-text-orientation", 2, |chapter| {
        if chapter.occurrence != OccurrenceId(1) {
            return;
        }
        let opts = Options {
            width: 1200.,
            height: 1000.,
            ..options()
        };
        let result = layout(chapter, opts, &c).unwrap();
        let image = render(&result, 1200, 1000);
        for (n, pair) in [[false, true], [false, false], [true, true], [true, true]]
            .into_iter()
            .enumerate()
        {
            for (offset, rotated) in [6, 12].into_iter().zip(pair) {
                let cluster = result
                    .lines
                    .iter()
                    .flat_map(|line| &line.clusters)
                    .find(|g| {
                        g.source.start.path == [3, 5 + n as u32 * 2, 0]
                            && g.source.start.utf16 == offset
                    })
                    .unwrap();
                assert_eq!(cluster.source.end.utf16, offset + 1);
                assert_eq!(cluster.rotated, rotated);
                assert_eq!(
                    cluster.font,
                    if offset == 6 {
                        Font::Host
                    } else {
                        Font::LiberationSans
                    }
                );
                assert!(!cluster.missing);
                check_ink(&result, &image, cluster);
            }
        }
    });
}
