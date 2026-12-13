#[path = "../examples/web/cfi_fixture.rs"]
mod fixture;

use hebi::{
    epub::{
        Container,
        cfi::Index,
        chapter::{self, Access},
        lines::{self, Rect, WritingMode::*},
        pages::{Error, Options, PageView, Pager},
        publication::{OccurrenceId, Publication, Slot},
    },
    locator::{Anchor, Bias, Identity, Locator, Record, Revision},
    raster::Format,
    session::{Event, Notice, Outcome, Session},
    source::{ByteSource, Cancellation, MemorySource, ReadError},
};
use std::{cell::Cell, ops::Range};

const CJK: &[u8] = include_bytes!("fixtures/cjk/NotoSansJP-test.ttf");

fn identity() -> Identity {
    Identity {
        document_id: "book".into(),
        revision: Revision::Stable("v1".into()),
    }
}

fn ready() -> Session {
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
    session
}

fn open(
    source: &dyn ByteSource,
    test: impl FnOnce(&Publication<'_, '_>, Access<'_>, &Cancellation),
) {
    let c = Cancellation::default();
    let container = Container::open(source, Default::default(), &c).unwrap();
    let book = Publication::open(&container, &c).unwrap();
    test(&book, Access::Public(&ready()), &c);
}

fn w3c(name: &str) -> MemorySource {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_EPUB_EXAMPLES").unwrap());
    MemorySource::from_file(
        dir.join(format!("{name}.epub")),
        64 << 20,
        &Cancellation::default(),
    )
    .unwrap()
}

fn options(size: [u32; 2]) -> Options<'static> {
    Options {
        size,
        fallback: Some(CJK),
        font_size: 20.,
        ..Default::default()
    }
}

fn present(pager: &mut Pager<'_>, access: Access<'_>, c: &Cancellation) {
    let id = pager.render(access, [73, 41], c).unwrap().unwrap();
    assert_eq!(pager.view(access).unwrap().pending().unwrap().id, id);
    assert!(pager.confirm(access, id).unwrap());
}

fn center(r: Rect) -> [f64; 2] {
    std::array::from_fn(|i| f64::midpoint(r.min[i], r.max[i]))
}

fn pixels(view: &PageView, [w, h]: [u32; 2]) -> Vec<u8> {
    let mut canvas = vec![None; (w * h) as usize];
    for tile in &view.displayed().unwrap().pixels {
        let spec = tile.layout();
        assert_eq!(spec.format, Format::Gray8);
        let [ox, oy] = tile.origin();
        assert!(ox + spec.width <= w && oy + spec.height <= h);
        for y in 0..spec.height {
            for x in 0..spec.width {
                let sample = tile.bytes()[y as usize * spec.stride + x as usize];
                let dest = ((oy + y) * w + ox + x) as usize;
                assert!(canvas[dest].replace(sample).is_none());
            }
        }
    }
    canvas.into_iter().map(Option::unwrap).collect()
}

fn first_offset(view: &PageView) -> u32 {
    view.displayed().unwrap().position[0]
        .source
        .as_ref()
        .unwrap()
        .start
        .utf16
}

#[test]
fn rapid_input_resolves_both_breaks_but_commits_only_the_final_frame() {
    let source = MemorySource::new(fixture::epub("<p>一</p><p>B</p><p>C</p><p>D</p>", true));
    open(&source, |book, a, c| {
        let mut pager = Pager::new(book, a, identity(), options([60, 30]), c).unwrap();
        assert!(pager.progress(a, c).unwrap().is_none());
        present(&mut pager, a, c);
        let start = pager.progress(a, c).unwrap().unwrap();
        // Non-linear occurrence zero is not in the navigation sequence.
        assert!(
            matches!(&start.anchor, Anchor::Epub {start, ..} if start.occurrence == 1 && start.node_path == [3,0,0])
        );
        pager.next_page();
        let step = pager.view(a).unwrap().boundary().unwrap().0;
        pager.next_page();
        assert_eq!(pager.view(a).unwrap().boundary().unwrap().0, step);
        assert_eq!(pager.view(a).unwrap().target_index(), Some(2));
        let third = pager.render(a, [17, 13], c).unwrap().unwrap();
        assert_eq!(pager.progress(a, c).unwrap().unwrap(), start);
        let pending = pager.view(a).unwrap().pending().unwrap();
        assert_eq!(
            &*pending.position[0].source.as_ref().unwrap().start.path,
            [3, 2, 0]
        );
        assert!(pager.confirm(a, third).unwrap());
        assert!(!pager.confirm(a, third).unwrap());
        pager.previous_page();
        let superseded = pager.render(a, [17, 13], c).unwrap().unwrap();
        pager.previous_page();
        assert!(!pager.confirm(a, superseded).unwrap());
        present(&mut pager, a, c);
        assert_eq!(pager.progress(a, c).unwrap().unwrap(), start);
        pager.previous_page();
        assert!(pager.render(a, [17, 13], c).unwrap().is_none());
        pager.suspend_hits();
        assert!(pager.hit_test(a, [2., 2.], c).unwrap().is_none());
        assert!(pager.view(Access::Public(&ready())).is_err());
    });
}

#[test]
fn every_reflow_partitions_the_original_text_at_the_same_locator() {
    let body = "中文日本語漢字国".repeat(7);
    let source = MemorySource::new(fixture::epub(&format!("<p>{body}</p>"), false));
    open(&source, |book, a, c| {
        let mut pager = Pager::new(book, a, identity(), options([83, 75]), c).unwrap();
        pager.next_page();
        present(&mut pager, a, c);
        let cut = first_offset(pager.view(a).unwrap());
        assert!(cut > 0);
        let progress = pager.progress(a, c).unwrap().unwrap();
        let original = pager.project(a, &progress, c).unwrap()[0];
        let hit = pager.hit_test(a, center(original), c).unwrap().unwrap();
        let Record::V1(saved) = Locator::decode(&hit.encode().unwrap()).unwrap() else {
            panic!()
        };
        for opts in [
            Options {
                font_size: 26.,
                ..options([83, 75])
            },
            options([121, 49]),
            Options {
                mode: Some(VerticalRl),
                ..options([49, 121])
            },
            Options {
                mode: Some(VerticalLr),
                cache_bytes: 0,
                ..options([71, 104])
            },
            Options {
                fallback: None,
                ..options([90, 55])
            },
        ] {
            pager.redraw();
            let stale = pager.render(a, [50, 50], c).unwrap().unwrap();
            pager.reflow(a, opts, &progress, c).unwrap();
            assert!(!pager.confirm(a, stale).unwrap());
            present(&mut pager, a, c);
            assert_eq!(pager.progress(a, c).unwrap().unwrap(), progress);
            let rects = pager.project(a, &saved, c).unwrap();
            assert_eq!(rects.len(), 1);
            assert_eq!(
                pager.hit_test(a, center(rects[0]), c).unwrap().unwrap(),
                *saved
            );
            assert_eq!(first_offset(pager.view(a).unwrap()), cut);
            let index = pager.view(a).unwrap().target_index().unwrap();
            for _ in 0..index {
                pager.previous_page();
            }
            present(&mut pager, a, c);
            let mut offset = 0;
            while offset < body.encode_utf16().count() as u32 {
                let view = pager.view(a).unwrap();
                assert_eq!(first_offset(view), offset);
                let page = &view.hit_geometry().unwrap().pages[0];
                assert!(!page.cells.is_empty());
                assert_eq!(page.missing.glyphs, opts.fallback.is_none());
                for cell in &page.cells {
                    assert_eq!(cell.mode, opts.mode.unwrap_or(HorizontalTb));
                    assert_eq!(cell.source.start.utf16, offset);
                    offset += 1;
                    assert_eq!(cell.source.end.utf16, offset);
                    assert!(page.bounds.contains(center(cell.bounds)));
                }
                if offset < body.encode_utf16().count() as u32 {
                    pager.next_page();
                    present(&mut pager, a, c);
                }
            }
            assert_eq!(offset, body.encode_utf16().count() as u32);
        }
    });
}

#[test]
fn range_over_inline_nodes_and_pages_reprojects_from_verified_cfi() {
    let source = MemorySource::new(fixture::epub(
        "<p>e<span>\u{301}</span>🌙<b>ABC</b></p>",
        false,
    ));
    open(&source, |book, a, c| {
        let mut pager = Pager::new(book, a, identity(), options([120, 48]), c).unwrap();
        present(&mut pager, a, c);
        let (selection, before) = fixture::mount(book, 0, |chapter| {
            let index = Index::new(book, chapter, c).unwrap();
            let start = index.point(0, Bias::After).unwrap();
            let end = index.point("e\u{301}🌙A".len(), Bias::Before).unwrap();
            let span = index.anchor(&start, Some(&end)).unwrap();
            let before = index.anchor(&end, None).unwrap();
            (
                index.locator(identity(), span, true).unwrap(),
                index.locator(identity(), before, false).unwrap(),
            )
        });
        let boxes = pager.project(a, &selection, c).unwrap();
        assert_eq!(boxes.len(), 3);
        assert_eq!(pager.project(a, &before, c).unwrap(), [boxes[2]]);
        let first = pager.hit_test(a, center(boxes[0]), c).unwrap().unwrap();
        assert!(
            matches!(&first.anchor, Anchor::Epub {start, end: Some(end), ..}
            if start.node_path == [3,0,0] && end.node_path == [3,0,1,0] && end.offset == 1)
        );
        let moon = pager.hit_test(a, center(boxes[1]), c).unwrap().unwrap();
        assert!(
            matches!(&moon.anchor, Anchor::Epub {start, end: Some(end), ..}
            if (start.offset, end.offset) == (0, 2))
        );
        pager
            .reflow(
                a,
                Options {
                    mode: Some(VerticalRl),
                    ..options([25, 13])
                },
                &selection,
                c,
            )
            .unwrap();
        for (i, original) in boxes.into_iter().enumerate() {
            if i > 0 {
                pager.next_page();
            }
            present(&mut pager, a, c);
            let new = pager.project(a, &selection, c).unwrap();
            assert_eq!(new.len(), 1);
            assert_ne!(new[0], original);
            let hit = pager.hit_test(a, center(new[0]), c).unwrap().unwrap();
            if i == 0 {
                assert_eq!(hit, first);
            }
            if i == 1 {
                assert_eq!(hit, moon);
            }
        }
        let mut bad = selection.clone();
        bad.identity.revision = Revision::Stable("other".into());
        assert_eq!(pager.project(a, &bad, c), Err(Error::InvalidLocator));
        bad = selection;
        let Anchor::Epub { start, .. } = &mut bad.anchor else {
            panic!()
        };
        start.offset += 1;
        assert_eq!(
            pager.reflow(a, options([40, 30]), &bad, c),
            Err(Error::InvalidLocator)
        );
        assert_eq!(pager.project(a, &before, c).unwrap().len(), 1);
    });
}

struct Counting(MemorySource, Cell<usize>);

impl ByteSource for Counting {
    fn size(&self) -> u64 {
        self.0.size()
    }
    fn read(&self, range: Range<u64>, c: &Cancellation) -> Result<Vec<u8>, ReadError> {
        self.1.set(self.1.get() + 1);
        self.0.read(range, c)
    }
}

#[test]
fn evicted_layout_is_read_again_and_irregular_tiles_match_one_surface() {
    let source = Counting(
        MemorySource::new(fixture::epub("<p>AVWWテTest</p>", false)),
        Cell::new(0),
    );
    open(&source, |book, a, c| {
        let size = [87, 93];
        let mut pager = Pager::new(book, a, identity(), options(size), c).unwrap();
        let reads = source.1.get();
        assert!(pager.cached_bytes() > 0);
        let id = pager.render(a, size, c).unwrap().unwrap();
        assert!(pager.confirm(a, id).unwrap());
        assert_eq!(source.1.get(), reads);
        let expected = pixels(pager.view(a).unwrap(), size);
        assert!(expected.contains(&0));
        pager.set_cache_bytes(pager.cached_bytes() - 1);
        assert_eq!(pager.cached_bytes(), 0);
        pager.redraw();
        let cancelled = Cancellation::default();
        cancelled.cancel();
        assert_eq!(
            pager.render(a, [11, 7], &cancelled),
            Err(Error::Lines(lines::Error::Cancelled))
        );
        assert_eq!(pager.render(a, [1, 1], c), Err(Error::LimitExceeded));
        assert_eq!(pager.render(a, [0, 1], c), Err(Error::InvalidOptions));
        let id = pager.render(a, [11, 7], c).unwrap().unwrap();
        assert!(source.1.get() > reads);
        assert!(pager.confirm(a, id).unwrap());
        assert_eq!(pager.cached_bytes(), 0);
        assert_eq!(pixels(pager.view(a).unwrap(), size), expected);
        let at = expected.iter().position(|&gray| gray == 0).unwrap() as u32;
        let point = [(at % size[0]) as f64 + 0.5, (at / size[0]) as f64 + 0.5];
        let hit = pager.hit_test(a, point, c).unwrap().unwrap();
        assert!(pager.project(a, &hit, c).unwrap()[0].contains(point));
        let mut limited = Pager::new(
            book,
            a,
            identity(),
            Options {
                frame_bytes: 1024,
                ..options(size)
            },
            c,
        )
        .unwrap();
        assert_eq!(limited.render(a, [11, 7], c), Err(Error::LimitExceeded));
        assert!(limited.view(a).unwrap().pending().is_none());
    });
}

#[test]
fn only_static_text_is_read_and_dropped_features_are_reported() {
    let body = r#"<script>NOT_READ</script><noscript><p style="filter:blur(2px)">ABC</p></noscript><img src="lost.png"/>"#;
    open(
        &MemorySource::new(fixture::epub(body, false)),
        |book, a, c| {
            let mut pager = Pager::new(book, a, identity(), options([100, 80]), c).unwrap();
            present(&mut pager, a, c);
            let page = &pager.view(a).unwrap().hit_geometry().unwrap().pages[0];
            assert_eq!(page.cells.len(), 3);
            assert!(page.missing.css && page.missing.images && page.missing.scripting);
            assert_eq!(
                page.missing.resources["OPS/lost.png"],
                chapter::Missing::ManifestItem
            );
        },
    );
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to packaged W3C EPUBs"]
fn w3c_rapid_rtl_turns_and_reflow_preserve_logical_spine_order() {
    open(&w3c("pkg-spine-progression_rtl"), |book, a, c| {
        let mut pager = Pager::new(book, a, identity(), options([600, 400]), c).unwrap();
        present(&mut pager, a, c);
        let old = pager.progress(a, c).unwrap().unwrap();
        pager.next_page();
        pager.next_page();
        let id = pager.render(a, [120, 100], c).unwrap().unwrap();
        assert_eq!(pager.progress(a, c).unwrap().unwrap(), old);
        assert!(pager.confirm(a, id).unwrap());
        let third = pager.progress(a, c).unwrap().unwrap();
        assert!(matches!(&third.anchor, Anchor::Epub {start, ..} if start.occurrence == 2));
        pager.reflow(a, options([120, 80]), &third, c).unwrap();
        present(&mut pager, a, c);
        assert_eq!(pager.progress(a, c).unwrap().unwrap(), third);
        pager.previous_page();
        present(&mut pager, a, c);
        let page = &pager.view(a).unwrap().hit_geometry().unwrap().pages[0];
        assert_eq!(page.occurrence, OccurrenceId(1));
        assert!(page.cells.iter().all(|cell| cell.mode == HorizontalTb));
        pager.next_page();
        present(&mut pager, a, c);
        assert_eq!(pager.progress(a, c).unwrap().unwrap(), third);
    });
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to packaged W3C EPUBs"]
fn w3c_real_lines_cross_chapters_in_both_directions() {
    open(&w3c("css-epub-writing-mode"), |book, a, c| {
        let size = [128, 112];
        let mut pager = Pager::new(book, a, identity(), options(size), c).unwrap();
        let mut history = Vec::new();
        for item in book.reading_order() {
            let mode = [HorizontalTb, VerticalRl, VerticalLr][item.id.0];
            let expected = fixture::mount(book, item.id.0, |chapter| {
                let opts = lines::Options {
                    width: 128.,
                    height: 112.,
                    font_size: 20.,
                    fallback: Some(CJK),
                    ..Default::default()
                };
                lines::layout(chapter, opts, c)
                    .unwrap()
                    .lines
                    .into_iter()
                    .flat_map(|l| l.clusters)
                    .map(|g| (g.source.start.path.to_vec(), g.source.start.utf16))
                    .collect::<Vec<_>>()
            });
            let mut actual = Vec::new();
            let mut count = 0;
            while actual.len() < expected.len() {
                if !history.is_empty() {
                    pager.next_page();
                }
                present(&mut pager, a, c);
                let view = pager.view(a).unwrap();
                let page = &view.hit_geometry().unwrap().pages[0];
                assert_eq!(page.occurrence, item.id);
                assert!(pixels(view, size).contains(&0));
                assert!(!page.cells.is_empty());
                let first = page.cells[0].bounds;
                assert_eq!(first.min[1], 0.);
                if mode == VerticalRl {
                    assert_eq!(first.max[0], 128.);
                } else {
                    assert_eq!(first.min[0], 0.);
                }
                for cell in &page.cells {
                    assert_eq!(cell.mode, mode);
                    actual.push((cell.source.start.path.to_vec(), cell.source.start.utf16));
                }
                history.push(view.displayed().unwrap().position.clone());
                count += 1;
            }
            assert!(count >= 2);
            assert_eq!(actual, expected);
        }
        pager.set_cache_bytes(0);
        history.pop();
        for expected in history.into_iter().rev() {
            pager.previous_page();
            present(&mut pager, a, c);
            assert_eq!(
                pager.view(a).unwrap().displayed().unwrap().position,
                expected
            );
        }
    });
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to packaged W3C EPUBs"]
fn w3c_fixed_right_empty_slot_seam_and_single_pages() {
    open(&w3c("lay-fxl-page-spread-right"), |book, a, c| {
        let size = [1001, 300];
        let opts = Options {
            spreads: true,
            ..options(size)
        };
        let mut pager = Pager::new(book, a, identity(), opts, c).unwrap();
        present(&mut pager, a, c);
        let view = pager.view(a).unwrap();
        let [first] = view.hit_geometry().unwrap().pages.as_slice() else {
            panic!()
        };
        assert_eq!(
            (first.occurrence, first.slot),
            (OccurrenceId(0), Slot::Right)
        );
        assert_eq!(
            first.bounds,
            Rect {
                min: [500.5, 0.],
                max: [950.5, 300.]
            }
        );
        assert_eq!(first.cells[0].bounds.min, [520.5, 40.]);
        assert!(first.missing.css);
        assert_eq!(view.displayed().unwrap().position.len(), 1);
        assert!(pager.hit_test(a, [70., 45.], c).unwrap().is_none());
        let canvas = pixels(view, size);
        assert!(
            canvas
                .chunks(1001)
                .all(|row| row[..500].iter().chain(&row[950..]).all(|v| *v == 255))
        );
        let green = canvas[500];
        assert_ne!(green, 255);
        assert!(canvas.contains(&0));
        let hit = pager
            .hit_test(a, center(first.cells[0].bounds), c)
            .unwrap()
            .unwrap();
        pager.next_page();
        present(&mut pager, a, c);
        let view = pager.view(a).unwrap();
        let [left, right] = view.hit_geometry().unwrap().pages.as_slice() else {
            panic!()
        };
        assert_eq!((left.slot, right.slot), (Slot::Left, Slot::Right));
        assert_eq!((left.occurrence.0, right.occurrence.0), (1, 2));
        assert_eq!(left.bounds.max[0], right.bounds.min[0]);
        let canvas = pixels(view, size);
        let pink = canvas[499];
        assert_ne!(pink, green);
        assert_ne!(pink, 255);
        for row in canvas.chunks(1001) {
            assert_ne!(row[499], 255);
            assert_ne!(row[500], 255);
        }
        assert!(pager.project(a, &hit, c).unwrap().is_empty());
        pager.next_page();
        present(&mut pager, a, c);
        assert_eq!(
            pager.view(a).unwrap().displayed().unwrap().position[0]
                .occurrence
                .0,
            3
        );
        pager.reflow(a, options([450, 400]), &hit, c).unwrap();
        for id in 0..4 {
            if id > 0 {
                pager.next_page();
            }
            present(&mut pager, a, c);
            let [page] = pager
                .view(a)
                .unwrap()
                .hit_geometry()
                .unwrap()
                .pages
                .as_slice()
            else {
                panic!()
            };
            assert_eq!((page.slot, page.occurrence.0), (Slot::Center, id));
            assert_eq!(
                page.bounds,
                Rect {
                    min: [0., 50.],
                    max: [450., 350.]
                }
            );
            assert_eq!(page.cells[0].bounds.min, [20., 90.]);
            let canvas = pixels(pager.view(a).unwrap(), [450, 400]);
            assert!(
                canvas[..50 * 450]
                    .iter()
                    .chain(&canvas[350 * 450..])
                    .all(|v| *v == 255)
            );
            if id == 0 {
                assert_eq!(pager.project(a, &hit, c).unwrap(), [page.cells[0].bounds]);
            }
        }
    });
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to packaged W3C EPUBs"]
fn w3c_no_fake_text_for_unsupported_documents() {
    for (name, mime) in [
        ("cnt-svg-css", "image/svg+xml"),
        ("cnt-mathml-support", "application/mathml+xml"),
    ] {
        open(&w3c(name), |book, a, c| {
            assert!(
                matches!(Pager::new(book, a, identity(), options([100, 80]), c),
                Err(Error::Chapter(chapter::Error::Unavailable(chapter::Missing::MediaType(value)))) if value == mime)
            );
        });
    }
}
