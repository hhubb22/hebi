use hebi::locator::{Anchor, Identity, Locator, PdfPoint, Record, Revision};
use hebi::navigation::{FrameId, View};
use hebi::raster::{Format, Layout, Surface};
use std::sync::Arc;

fn page(number: u32) -> Locator {
    Locator {
        identity: Identity {
            document_id: "book".into(),
            revision: Revision::Stable("v1".into()),
        },
        anchor: Anchor::Pdf {
            start: PdfPoint {
                page: (number, 0),
                destination: None,
                quads: vec![],
                structure: None,
                mcid: None,
                glyph: None,
            },
            end: None,
        },
        context: None,
    }
}

type Reader = View<Locator, Surface, std::ops::Range<u32>>;

fn submit(view: &mut Reader, id: FrameId, color: u8) -> bool {
    let layout = Layout {
        width: 1,
        height: 1,
        stride: 1,
        format: Format::Gray8,
    };
    let x = u32::from(color);
    view.submit(
        id,
        Surface::new(layout, Box::new([color])).unwrap(),
        x..x + 1,
    )
}

fn visible(view: &Reader, number: u8) {
    let frame = view.displayed().unwrap();
    let saved = frame.position.encode().unwrap();
    let Record::V1(restored) = Locator::decode(&saved).unwrap() else {
        panic!("expected a versioned locator")
    };
    assert_eq!(*restored, page(number.into()));
    assert_eq!(frame.pixels.bytes(), [number]);
    assert!(view.hit_geometry().unwrap().contains(&number.into()));
}

#[test]
fn rapid_navigation_commits_pixels_geometry_and_locator_together() {
    let mut view = Reader::new(vec![page(1), page(2), page(3)]);
    let a = view.request().unwrap();
    assert!(!view.confirm(a));
    assert!(submit(&mut view, a, 1));
    assert!(view.displayed().is_none());
    assert!(view.hit_geometry().is_none());
    assert!(view.confirm(a));
    let b = view.next_page().unwrap();
    assert!(submit(&mut view, b, 2));
    visible(&view, 1);
    let c = view.next_page().unwrap();
    assert_eq!(view.target(), Some(&page(3)));
    assert!(view.pending().is_none());
    assert!(!view.confirm(b));
    assert!(submit(&mut view, c, 3));
    assert!(!submit(&mut view, c, 42));
    assert!(!submit(&mut view, b, 2));
    assert_eq!(view.pending().unwrap().id, c);
    visible(&view, 1);
    assert!(view.confirm(c));
    assert!(!view.confirm(b));
    assert!(!view.confirm(c));
    assert!(!submit(&mut view, b, 2));
    visible(&view, 3);
}

#[test]
fn discover_each_page_break_once_even_when_inputs_overtake_layout() {
    let mut view = View::paginating("A");
    let a = view.request().unwrap();
    assert!(view.submit(a, 1, 'a') && view.confirm(a));
    assert_eq!(view.next_page(), None);
    let (first, &"A") = view.boundary().unwrap() else {
        panic!()
    };
    assert_eq!(view.next_page(), None);
    assert_eq!(view.target_index(), Some(2));
    assert_eq!(view.boundary().unwrap().0, first);
    assert!(view.resolve(first, Some("B")));
    assert_eq!(view.request(), None);
    assert!(!view.resolve(first, Some("wrong")));
    assert_eq!(view.hit_geometry(), Some(&'a'));
    let (second, &"B") = view.boundary().unwrap() else {
        panic!()
    };
    assert!(view.resolve(second, Some("C")));
    let c = view.request().unwrap();
    assert!(view.submit(c, 3, 'c') && view.confirm(c));
    assert_eq!(view.displayed().unwrap().position, "C");
    view.next_page();
    let end = view.boundary().unwrap().0;
    assert!(view.resolve(end, None));
    assert_eq!(view.target_index(), Some(2));
    assert_eq!(view.next_page(), None);
    assert!(view.boundary().is_none());
}

#[test]
fn cancelled_pagination_and_same_target_redraw_reject_obsolete_callbacks() {
    let mut view = View::paginating(1);
    view.next_page();
    let old = view.boundary().unwrap().0;
    let a = view.previous_page().unwrap();
    assert!(!view.resolve(old, Some(2)));
    assert!(view.submit(a, (), 10));
    let retry = view.redraw().unwrap();
    assert!(!view.confirm(a));
    assert!(!view.submit(a, (), 10));
    assert!(view.submit(retry, (), 20));
    assert!(view.confirm(retry));
    view.next_page();
    let pending = view.boundary().unwrap().0;
    view.close();
    assert!(!view.resolve(pending, Some(2)));
}

#[test]
fn two_views_share_content_but_never_accept_each_others_ids() {
    let pages: Arc<[_]> = vec![page(1), page(2)].into();
    let mut left = Reader::new(pages.clone());
    let mut right = Reader::new(pages.clone());
    let a = left.request().unwrap();
    let b = right.next_page().unwrap();
    assert!(!submit(&mut left, b, 2));
    assert!(submit(&mut left, a, 1));
    assert!(submit(&mut right, b, 2));
    assert!(!right.confirm(a));
    assert!(!left.confirm(b));
    assert!(left.confirm(a));
    assert!(right.confirm(b));
    visible(&left, 1);
    visible(&right, 2);
    let retired = left.next_page().unwrap();
    assert!(submit(&mut left, retired, 2));
    left.close();
    left.close();
    assert!(left.pending().is_none());
    assert!(left.displayed().is_none());
    assert!(left.previous_page().is_none());
    assert!(!left.confirm(retired));
    visible(&right, 2);
    let new_a = right.previous_page().unwrap();
    assert!(submit(&mut right, new_a, 1) && right.confirm(new_a));
    visible(&right, 1);

    left = Reader::new(pages);
    let new_b = left.next_page().unwrap();
    assert!(!submit(&mut left, retired, 2));
    assert!(submit(&mut left, new_b, 2));
    assert!(!left.confirm(retired));
    assert!(left.confirm(new_b));
}

#[test]
fn unknown_device_state_suspends_hits_without_guessing_progress() {
    let mut view = Reader::new(vec![page(1), page(2)]);
    let a = view.request().unwrap();
    assert!(submit(&mut view, a, 1) && view.confirm(a));
    let b = view.next_page().unwrap();
    assert!(submit(&mut view, b, 2));
    view.suspend_hits();
    assert!(view.hit_geometry().is_none());
    assert_eq!(view.displayed().unwrap().position, page(1));
    assert!(view.confirm(b));
    visible(&view, 2);
}

#[test]
fn boundaries_do_not_cancel_valid_work() {
    let mut empty = Reader::new(Vec::new());
    assert_eq!(empty.target_index(), None);
    assert_eq!(empty.request(), None);
    assert_eq!(empty.next_page(), None);
    let mut view = Reader::new(vec![page(1)]);
    let a = view.request().unwrap();
    assert_eq!(view.previous_page(), None);
    assert_eq!(view.next_page(), None);
    assert_eq!(view.go_to(usize::MAX), None);
    assert_eq!(view.request(), Some(a));
}
