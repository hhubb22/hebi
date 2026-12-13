use hebi::eink::{Error, Mono, Panel, Rect, Refresh, Waveform};
use hebi::raster::{Format, Layout, Surface};

fn gray(width: u32, height: u32, values: &[u8]) -> Surface {
    let stride = width as usize + 3;
    let mut bytes = vec![255; stride * height as usize];
    for (row, src) in bytes
        .chunks_exact_mut(stride)
        .zip(values.chunks_exact(width as usize))
    {
        row[..src.len()].copy_from_slice(src);
    }
    Surface::new(
        Layout {
            width,
            height,
            stride,
            format: Format::Gray8,
        },
        bytes.into(),
    )
    .unwrap()
}

// Copy only submitted bits to an independent device, preserving neighbors
// when the controller's alignment does not coincide with byte boundaries.
fn apply(panel: &mut Panel<u32>, expected: Waveform, device: &mut [u8]) -> (u64, Rect) {
    let Refresh::Submit {
        id,
        waveform,
        rect,
        pixels,
    } = panel.poll().unwrap()
    else {
        panic!("expected a submission");
    };
    assert_eq!(waveform, expected);
    for y in rect.top..rect.bottom {
        for x in rect.left..rect.right {
            let i = y as usize * pixels.stride() + x as usize / 8;
            let mask = 0x80 >> (x % 8);
            device[i] = (device[i] & !mask) | (pixels.bytes()[i] & mask);
        }
    }
    (id, rect)
}

#[test]
fn device_anchored_dither_ignores_stride_padding() {
    let mono = Mono::from_gray(&gray(9, 4, &[128; 36])).unwrap();
    assert_eq!((mono.width(), mono.height(), mono.stride()), (9, 4, 2));
    assert_eq!(mono.bytes(), &[0xaa, 0x80, 0x55, 0, 0xaa, 0x80, 0x55, 0]);
}

#[test]
fn gray8_keeps_a_one_level_change_that_monochrome_skips() {
    let mut panel = Panel::gray8(5, 3, 1).unwrap();
    let mut mono = Panel::new(5, 3, 1).unwrap();
    let mut values = [128; 36];
    let initial = gray(9, 4, &values);
    panel.queue(0, &initial, 1).unwrap();
    mono.queue(0, &initial, 1).unwrap();
    let Refresh::Submit { id, pixels, .. } = panel.poll().unwrap() else {
        panic!("expected Gray8");
    };
    assert_eq!(pixels.stride(), 9);
    assert_eq!(pixels.bytes(), values);
    let (other, _) = apply(&mut mono, Waveform::Full, &mut [0; 8]);
    assert_eq!(panel.confirm(other), None);
    assert_eq!(panel.confirm(id), Some(1));
    assert_eq!(mono.confirm(other), Some(1));

    values[35] += 1;
    let changed = gray(9, 4, &values);
    mono.queue(0, &changed, 2).unwrap();
    assert!(matches!(mono.poll().unwrap(), Refresh::NoUpdate(2)));
    panel.queue(0, &changed, 2).unwrap();
    let Refresh::Submit {
        id,
        rect,
        waveform,
        pixels,
    } = panel.poll().unwrap()
    else {
        panic!("expected one changed gray sample");
    };
    assert_eq!(waveform, Waveform::Partial);
    assert_eq!(
        rect,
        Rect {
            left: 5,
            top: 3,
            right: 9,
            bottom: 4
        }
    );
    assert_eq!(pixels.bytes(), values);
    panel.queue(0, &changed, 3).unwrap();
    assert_eq!(panel.pixel_bytes(), 3 * values.len());
    assert_eq!(panel.confirm(id), Some(2));
    assert!(matches!(panel.poll().unwrap(), Refresh::NoUpdate(3)));
    assert_eq!(panel.pixel_bytes(), values.len());
}

#[test]
fn partial_scanout_matches_full_at_every_edge_and_skips_identical_output() {
    let mut panel = Panel::new(5, 3, 50).unwrap();
    let mut values = [128; 17 * 10];
    let mut device = [0; 30];
    panel.queue(1, &gray(17, 10, &values), 0).unwrap();
    let (id, full) = apply(&mut panel, Waveform::Full, &mut device);
    println!("Full {full:?}: {device:02x?}");
    assert_eq!(panel.confirm(id), Some(0));
    assert_eq!(
        device.as_slice(),
        Mono::from_gray(&gray(17, 10, &values)).unwrap().bytes()
    );
    for step in 1..=50 {
        // Start at the clipped lower right and visit all four corners.
        let i = match step {
            1 => 169,
            2 => 16,
            3 => 0,
            4 => 153,
            _ => (step as usize * 23) % 170,
        };
        let (x, y) = (i as u32 % 17, i as u32 / 17);
        let before = device;
        values[i] = if device[y as usize * 3 + (x / 8) as usize] & (0x80 >> (x % 8)) == 0 {
            255
        } else {
            0
        };
        let next = gray(17, 10, &values);
        panel.queue(1, &next, step).unwrap();
        let (id, rect) = apply(&mut panel, Waveform::Partial, &mut device);
        if step == 1 {
            println!("Partial {rect:?}: {device:02x?}");
        }
        assert_eq!(
            rect,
            Rect {
                left: x / 5 * 5,
                top: y / 3 * 3,
                right: (x / 5 * 5 + 5).min(17),
                bottom: (y / 3 * 3 + 3).min(10)
            }
        );
        assert_ne!(before, device);
        assert_eq!(device.as_slice(), Mono::from_gray(&next).unwrap().bytes());
        assert_eq!(panel.confirm(id), Some(step));
        panel.queue(1, &next, step).unwrap();
        assert!(matches!(panel.poll().unwrap(), Refresh::NoUpdate(t) if t == step));
    }
    // After the last permitted partial update the next change must be full.
    values[0] = 255;
    panel.queue(1, &gray(17, 10, &values), 51).unwrap();
    apply(&mut panel, Waveform::Full, &mut device);
}

#[test]
fn late_ack_changes_baseline_and_latest_waiting_target_wins() {
    let mut panel = Panel::new(1, 1, 5).unwrap();
    let mut device = [0];
    let white = gray(8, 1, &[255; 8]);
    let black_left = gray(8, 1, &[0, 255, 255, 255, 255, 255, 255, 255]);
    panel.queue(1, &white, 0).unwrap();
    let (a, _) = apply(&mut panel, Waveform::Full, &mut device);
    panel.confirm(a).unwrap();
    panel.queue(1, &black_left, 1).unwrap();
    let (b, _) = apply(&mut panel, Waveform::Partial, &mut device);
    assert_eq!(device, [0x7f]);
    assert_eq!(panel.queue(1, &black_left, 2), Ok(None));
    assert_eq!(panel.queue(1, &white, 3), Ok(Some(2)));
    assert_eq!(panel.confirm(a), None);
    assert!(!panel.timeout(a));
    assert!(matches!(panel.poll().unwrap(), Refresh::Busy));
    assert_eq!(panel.confirm(b), Some(1));
    let (c, _) = apply(&mut panel, Waveform::Partial, &mut device);
    assert_eq!(device, [255]);
    assert_eq!(panel.confirm(c), Some(3));
    assert!(matches!(panel.poll().unwrap(), Refresh::Idle));
}

#[test]
fn lost_ack_requires_drain_and_full_recovery_even_for_identical_target() {
    for replace in [true, false] {
        let mut panel = Panel::new(2, 1, 2).unwrap();
        let mut device = [0];
        let white = gray(8, 1, &[255; 8]);
        let changed = gray(8, 1, &[0, 255, 255, 255, 255, 255, 255, 255]);
        panel.queue(1, &white, 0).unwrap();
        let (a, _) = apply(&mut panel, Waveform::Full, &mut device);
        panel.confirm(a).unwrap();
        panel.queue(1, &changed, 1).unwrap();
        let (b, _) = apply(&mut panel, Waveform::Partial, &mut device);
        if replace {
            panel.queue(1, &white, 2).unwrap();
        }
        assert!(panel.timeout(b));
        assert_eq!(panel.confirm(b), None);
        assert!(matches!(panel.poll().unwrap(), Refresh::NeedsResync));
        device[0] = 0x52;
        panel.resynchronized();
        let (c, _) = apply(&mut panel, Waveform::Full, &mut device);
        assert_eq!(panel.confirm(b), None);
        assert_eq!(panel.confirm(c), Some(if replace { 2 } else { 1 }));
        assert_eq!(device, [if replace { 255 } else { 0x7f }]);
    }
}

#[test]
fn panel_receipts_are_isolated_and_new_epochs_force_full_refresh() {
    let mut p = Panel::new(1, 1, 1).unwrap();
    let mut q = Panel::new(1, 1, 1).unwrap();
    let white = gray(8, 1, &[255; 8]);
    p.queue(0, &white, 1).unwrap();
    q.queue(0, &white, 2).unwrap();
    let (a, _) = apply(&mut p, Waveform::Full, &mut [0]);
    let (b, _) = apply(&mut q, Waveform::Full, &mut [0]);
    assert_eq!(p.confirm(b), None);
    assert!(!q.timeout(a));
    assert_eq!(p.confirm(a), Some(1));
    assert_eq!(q.confirm(b), Some(2));
    p.queue(1, &white, 3).unwrap();
    let (c, _) = apply(&mut p, Waveform::Full, &mut [0]);
    p.confirm(c).unwrap();
    p.queue(1, &gray(7, 1, &[255; 7]), 4).unwrap();
    apply(&mut p, Waveform::Full, &mut [0]);
}

#[test]
fn invalid_inputs_do_not_displace_the_waiting_target() {
    assert!(matches!(
        Panel::<u32>::new(1, 0, 1),
        Err(Error::InvalidAlignment)
    ));
    let mut p = Panel::new(u32::MAX, u32::MAX, 1).unwrap();
    p.queue(0, &gray(3, 1, &[255; 3]), 0).unwrap();
    let rgba = Surface::new(
        Layout {
            width: 1,
            height: 1,
            stride: 4,
            format: Format::Rgba8,
        },
        vec![0; 4].into(),
    )
    .unwrap();
    assert_eq!(p.queue(1, &rgba, 1), Err(Error::ExpectedGray8));
    let (id, _) = apply(&mut p, Waveform::Full, &mut [0]);
    assert_eq!(p.confirm(id), Some(0));
    p.queue(0, &gray(3, 1, &[255, 255, 0]), 2).unwrap();
    apply(&mut p, Waveform::Full, &mut [0]);
}
