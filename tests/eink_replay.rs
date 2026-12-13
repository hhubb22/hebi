//! End-to-end native page turns and overlays on one software panel at a time.

#[path = "eink_replay/display.rs"]
mod display;
#[path = "../examples/web/cfi_fixture.rs"]
pub mod fixture;
#[path = "eink_replay/meter.rs"]
mod meter;

use display::{Display, Quad, SIZE, Step, TILE, Tiled, tile_bytes};
use hebi::{
    eink::{Panel, Refresh},
    epub::{
        Container,
        chapter::Access,
        pages::{Options, Pager},
        publication::Publication,
    },
    locator::{Identity, Revision},
    pdf::{
        Bootstrap, ObjectRef, PageTree,
        graphics::{
            Viewport,
            glyphs::{Extraction, TextLayer},
        },
    },
    raster::{Format, Layout, Surface},
    session::{Event, Notice, Outcome, Session},
    source::{Cancellation, MemorySource},
};
use meter::{cpu, decode};
use std::sync::Mutex;

// Keep the process-wide heap meter and the single decode slot isolated even
// when the test harness runs both cases with --include-ignored.
static SERIAL: Mutex<()> = Mutex::new(());

fn identity(name: &str) -> Identity {
    Identity {
        document_id: name.into(),
        revision: Revision::Stable("v1".into()),
    }
}

fn epub<const G: bool>(mut d: Display<G>, input: Vec<u8>, n: usize, rtl: bool) {
    let c = &Cancellation::default();
    let source = MemorySource::new(input);
    let container = decode(|| Container::open(&source, Default::default(), c).unwrap());
    let book = decode(|| Publication::open(&container, c).unwrap());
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
    let a = Access::Public(&session);
    let opts = Options {
        size: SIZE,
        font_size: 24.,
        ..Default::default()
    };
    let mut pager = decode(|| Pager::new(&book, a, identity("epub"), opts, c).unwrap());
    let render = |p: &mut Pager<'_>| decode(|| p.render(a, TILE, c).unwrap().unwrap());
    let mut history = [None, None];
    for i in 0..=n {
        let start = cpu();
        let step = if i == 0 {
            Step::Setup
        } else {
            if i % 2 == 1 {
                pager.next_page()
            } else {
                pager.previous_page()
            }
            Step::Turn(start)
        };
        let id = render(&mut pager);
        let view = pager.view(a).unwrap();
        let pos = &view.pending().unwrap().position[0];
        if rtl {
            assert_eq!(pos.occurrence.0, i % 2);
        }
        assert_ne!(view.displayed().map(|old| &old.position[0]), Some(pos));
        let ticket = d.present(view, None, step);
        assert_eq!(ticket, id);
        let sample = (pos.clone(), crc32fast::hash(&d.screen));
        assert_eq!(&sample, history[i % 2].get_or_insert(sample.clone()));
        assert!(pager.confirm(a, ticket).unwrap());
    }

    // The same source point has a different device cell after reflow.
    let anchor = decode(|| pager.progress(a, c).unwrap().unwrap());
    let before = decode(|| pager.project(a, &anchor, c).unwrap());
    decode(|| {
        pager
            .reflow(
                a,
                Options {
                    font_size: 32.,
                    ..opts
                },
                &anchor,
                c,
            )
            .unwrap()
    });
    render(&mut pager);
    let ticket = d.present(pager.view(a).unwrap(), None, Step::Setup);
    assert!(pager.confirm(a, ticket).unwrap());
    assert_eq!(decode(|| pager.progress(a, c).unwrap().unwrap()), anchor);
    assert_ne!(decode(|| pager.project(a, &anchor, c).unwrap()), before);

    let shown = pager.view(a).unwrap().displayed().unwrap().id;
    for i in 0..n {
        let start = cpu();
        let page = &pager.view(a).unwrap().hit_geometry().unwrap().pages[0];
        let cell = page.cells[i % page.cells.len()].bounds;
        let point = std::array::from_fn(|j| f64::midpoint(cell.min[j], cell.max[j]));
        let bounds = decode(|| {
            let hit = pager.hit_test(a, point, c).unwrap().unwrap();
            pager.project(a, &hit, c).unwrap()
        });
        assert_eq!(bounds, [cell]);
        let [x, y] = bounds[0].min;
        let [r, b] = bounds[0].max;
        let quad = [[x, y], [r, y], [r, b], [x, b]];
        assert_eq!(
            d.present(pager.view(a).unwrap(), Some(quad), Step::Highlight(start)),
            shown
        );
    }

    // B reached scanout, but the user has already requested C (back to A).
    pager.next_page();
    let b = render(&mut pager);
    let delayed = {
        let gray = d.stage(pager.view(a).unwrap(), None);
        d.scan(&gray, Step::Setup)
    };
    pager.previous_page();
    let latest = render(&mut pager);
    let gray = d.stage(pager.view(a).unwrap(), None);
    assert!(matches!(d.panel.poll().unwrap(), Refresh::Busy));
    assert_eq!(d.panel.confirm(delayed), Some(b));
    assert!(!pager.confirm(a, b).unwrap());
    pager.suspend_hits();
    assert_eq!(pager.view(a).unwrap().displayed().unwrap().id, shown);
    assert!(pager.view(a).unwrap().hit_geometry().is_none());

    // Lose C's acknowledgement. Drain and clear the simulated device to white.
    let lost = d.scan(&gray, Step::Setup);
    assert!(d.panel.timeout(lost));
    assert!(matches!(d.panel.poll().unwrap(), Refresh::NeedsResync));
    assert!(d.panel.confirm(lost).is_none());
    d.screen.fill(255);
    d.panel.resynchronized();
    let restore = d.scan(&gray, Step::Setup);
    assert!(d.panel.confirm(lost).is_none());
    assert!(pager.view(a).unwrap().hit_geometry().is_none());
    let receipt = d.panel.confirm(restore).unwrap();
    assert_eq!(receipt, latest);
    assert!(pager.confirm(a, receipt).unwrap());
    assert!(pager.view(a).unwrap().hit_geometry().is_some());
    assert_eq!(decode(|| pager.progress(a, c).unwrap().unwrap()), anchor);
    d.report(if rtl { "W3C-RTL" } else { "EPUB" }, n);
}

type PdfView = Tiled<ObjectRef, (Viewport, TextLayer)>;

fn pdf_page<const G: bool>(
    d: &mut Display<G>,
    view: &mut PdfView,
    pdf: &Bootstrap<'_>,
    tree: &PageTree<'_, '_>,
    rotation: u16,
    step: Step,
    c: &Cancellation,
) {
    let id = view.request().unwrap();
    let index = view.target_index().unwrap();
    let (tiles, geometry) = decode(|| {
        let mut page = tree.page(index, c).unwrap();
        assert_eq!(Some(&page.reference), view.target());
        page.rotation = rotation;
        let viewport = Viewport::new(&page, 1.5, 1.).unwrap();
        let (list, text) = pdf.glyphs(&page, Extraction::Allowed, c).unwrap();
        let prepared = pdf.prepare_page(&page, list, c).unwrap();
        let image = prepared.image((7 + index as u32, 0)).unwrap();
        assert_eq!(image.samples.len(), (image.width * image.height) as usize);
        let mut tiles = vec![];
        for y in (0..SIZE[1]).step_by(TILE[1] as usize) {
            for x in (0..SIZE[0]).step_by(TILE[0] as usize) {
                let width = TILE[0].min(SIZE[0] - x);
                let layout = Layout {
                    width,
                    height: TILE[1].min(SIZE[1] - y),
                    stride: width as usize + 3,
                    format: Format::Gray8,
                };
                let mut tile = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into())
                    .unwrap()
                    .with_origin([x, y]);
                prepared.render(&mut tile, &viewport, c).unwrap();
                tiles.push(tile);
            }
        }
        let previous = view.displayed().map_or(0, |f| tile_bytes(&f.pixels));
        d.account(previous + tile_bytes(&tiles) + image.samples.len());
        (tiles, (viewport, text))
    });
    assert!(view.submit(id, tiles, geometry));
    let ticket = d.present(view, None, step);
    assert!(view.confirm(ticket));
    assert_eq!(view.displayed().unwrap().position, (3 + index as u32, 0));
    assert!(d.screen.iter().any(|&v| v != 255));
}

fn pdf<const G: bool>(mut d: Display<G>, n: usize) {
    let c = &Cancellation::default();
    let source = MemorySource::new(include_bytes!("fixtures/ocr/controls.pdf").to_vec());
    let pdf = decode(|| Bootstrap::open(&source, c, Default::default()).unwrap());
    let tree = decode(|| pdf.page_tree(c).unwrap());
    assert_eq!(tree.page_count(), 2);
    let mut view = PdfView::new([(3, 0), (4, 0)]);
    let mut history = [None, None];
    for i in 0..=n {
        let start = cpu();
        let step = if i == 0 {
            Step::Setup
        } else {
            if i % 2 == 1 {
                view.next_page()
            } else {
                view.previous_page()
            }
            .unwrap();
            Step::Turn(start)
        };
        pdf_page(&mut d, &mut view, &pdf, &tree, 0, step, c);
        let hash = crc32fast::hash(&d.screen);
        assert_eq!(hash, *history[i % 2].get_or_insert(hash));
    }

    view.next_page().unwrap();
    pdf_page(&mut d, &mut view, &pdf, &tree, 0, Step::Setup, c);
    let (viewport, text) = view.hit_geometry().unwrap();
    let range = text.search("Native heading").pop().unwrap();
    let saved = text.locator(identity("pdf"), range.clone()).unwrap();
    let old = viewport.to_tile(text.glyphs()[range.start].origin, [0; 2]);
    view.redraw().unwrap();
    pdf_page(&mut d, &mut view, &pdf, &tree, 90, Step::Setup, c);
    let (viewport, text) = view.hit_geometry().unwrap();
    assert_eq!(text.range(&saved.anchor), Some(range.clone()));
    assert_ne!(
        old,
        viewport.to_tile(text.glyphs()[range.start].origin, [0; 2])
    );
    for i in 0..n {
        let start = cpu();
        let j = range.start + i % range.len();
        let quad: Quad = text.glyphs()[j].quad.map(|p| viewport.to_tile(p, [0; 2]));
        let center = std::array::from_fn(|k| f64::midpoint(quad[0][k], quad[2][k]));
        assert_eq!(text.hit_test(viewport.to_user(center, [0; 2])), Some(j));
        let ticket = d.present(&view, Some(quad), Step::Highlight(start));
        assert_eq!(ticket, view.displayed().unwrap().id);
    }
    d.report("controls.pdf", n);
}

fn replay(input: &[u8], n: usize, rtl: bool) {
    let gray = || Display::new(Panel::gray8(5, 3, 50).unwrap());
    let mono = || Display::new(Panel::new(5, 3, 50).unwrap());
    epub(gray(), input.to_vec(), n, rtl);
    pdf(gray(), n);
    epub(mono(), input.to_vec(), n, rtl);
    pdf(mono(), n);
}

#[test]
fn offline_pages_and_acknowledgements() {
    let _guard = SERIAL.lock().unwrap();
    let body: String = (1..=50)
        .map(|i| format!("<p>Crossing the river at mile {i}.</p>"))
        .collect();
    // A round trip for debug CI; run the complete sample even without W3C files in release.
    let n = if cfg!(debug_assertions) { 2 } else { 50 };
    replay(&fixture::epub(&body, false), n, false);
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to packaged W3C EPUBs and run in release mode"]
fn reference_replay() {
    let _guard = SERIAL.lock().unwrap();
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_EPUB_EXAMPLES").unwrap());
    let input = std::fs::read(dir.join("pkg-spine-progression_rtl.epub")).unwrap();
    replay(&input, 50, true);
}
