//! One panel, several logical anchors on the same physical page.
use hebi::{
    eink::{Panel, Refresh, Waveform},
    navigation::{FrameId, View},
    raster::{Format, Layout, Surface},
};

type Reader = View<&'static str, Surface, usize>;

fn stage(view: &mut Reader, panel: &mut Panel<FrameId>, id: FrameId, x: usize, shade: u8) {
    let layout = Layout {
        width: 32,
        height: 8,
        stride: 32,
        format: Format::Gray8,
    };
    let mut gray = vec![255; layout.byte_len().unwrap()];
    gray[x] = shade;
    assert!(view.submit(
        id,
        Surface::new(layout, gray.into_boxed_slice()).unwrap(),
        x
    ));
    assert!(
        panel
            .queue(1, &view.pending().unwrap().pixels, id)
            .unwrap()
            .is_none()
    );
}

// Apply only the advertised byte-aligned region to an independent device buffer.
fn refresh(panel: &mut Panel<FrameId>, screen: &mut [u8], expected: Waveform) -> u64 {
    let Refresh::Submit {
        id,
        waveform,
        rect,
        pixels,
    } = panel.poll().unwrap()
    else {
        panic!("expected a device write");
    };
    assert_eq!(waveform, expected);
    assert_eq!(pixels.stride(), 4);
    for row in rect.top..rect.bottom {
        let bytes = (row * 4 + rect.left / 8) as usize..(row * 4 + rect.right / 8) as usize;
        screen[bytes.clone()].copy_from_slice(&pixels.bytes()[bytes]);
    }
    id
}

#[test]
fn superseded_panel_write_changes_the_physical_base_but_not_reading_progress() {
    let mut view = Reader::new(vec!["A", "B", "C", "D"]);
    let mut panel = Panel::new(8, 1, 8).unwrap();
    let mut screen = [0; 32];
    let a = view.request().unwrap();
    stage(&mut view, &mut panel, a, 1, 255);
    let first = refresh(&mut panel, &mut screen, Waveform::Full);
    assert!(view.confirm(panel.confirm(first).unwrap()));
    assert_eq!(screen, [255; 32]);

    let b = view.next_page().unwrap();
    stage(&mut view, &mut panel, b, 7, 0);
    let delayed = refresh(&mut panel, &mut screen, Waveform::Partial);
    assert_eq!(screen[0], 0xfe);
    let c = view.next_page().unwrap();
    stage(&mut view, &mut panel, c, 12, 255);
    assert!(matches!(panel.poll().unwrap(), Refresh::Busy));
    assert!(!view.confirm(panel.confirm(delayed).unwrap()));
    view.suspend_hits();
    assert_eq!(view.displayed().unwrap().position, "A");
    assert!(view.hit_geometry().is_none());

    // A and C look identical. Comparing C to A would skip erasing B's mark.
    let restore = refresh(&mut panel, &mut screen, Waveform::Partial);
    assert_eq!(screen, [255; 32]);
    assert!(panel.confirm(delayed).is_none());
    assert!(view.confirm(panel.confirm(restore).unwrap()));
    assert_eq!(view.displayed().unwrap().position, "C");
    assert_eq!(view.hit_geometry(), Some(&12));

    // Identical pixels still require a logical commit for the new hit geometry.
    let d = view.next_page().unwrap();
    stage(&mut view, &mut panel, d, 21, 255);
    let Refresh::NoUpdate(ticket) = panel.poll().unwrap() else {
        panic!("unchanged device pixels should require no write");
    };
    assert!(view.confirm(ticket));
    assert_eq!(view.displayed().unwrap().position, "D");
    assert_eq!(view.hit_geometry(), Some(&21));
}

#[test]
fn lost_ack_requires_a_barrier_and_a_confirmed_full_refresh_before_hits_resume() {
    let mut view = Reader::new(vec!["A", "B"]);
    let mut panel = Panel::new(8, 1, 8).unwrap();
    let mut screen = [0; 32];
    let a = view.request().unwrap();
    stage(&mut view, &mut panel, a, 1, 255);
    let first = refresh(&mut panel, &mut screen, Waveform::Full);
    assert!(view.confirm(panel.confirm(first).unwrap()));
    let b = view.next_page().unwrap();
    stage(&mut view, &mut panel, b, 8, 0);
    let lost = refresh(&mut panel, &mut screen, Waveform::Partial);
    assert!(panel.timeout(lost));
    view.suspend_hits();
    assert!(matches!(panel.poll().unwrap(), Refresh::NeedsResync));
    screen.fill(0);
    panel.resynchronized();
    let retry = refresh(&mut panel, &mut screen, Waveform::Full);
    assert!(panel.confirm(lost).is_none());
    assert_eq!(view.displayed().unwrap().position, "A");
    assert!(view.hit_geometry().is_none());
    assert!(view.confirm(panel.confirm(retry).unwrap()));
    assert_eq!(view.hit_geometry(), Some(&8));
    let mut expected = [255; 32];
    expected[1] = 0x7f;
    assert_eq!(screen, expected);
}
