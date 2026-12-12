use hebi::raster::{Affine, Error, Format, Layout, Surface};

const GRAY: Layout = Layout {
    width: 4,
    height: 3,
    stride: 6,
    format: Format::Gray8,
};
const RECT: [[f64; 2]; 4] = [[0., 0.], [2., 0.], [2., 2.], [0., 2.]];

#[test]
fn validates_layout_and_preserves_allocation() {
    assert_eq!(Layout { width: 0, ..GRAY }.byte_len(), Err(Error::Empty));
    assert_eq!(
        Layout {
            stride: usize::MAX,
            ..GRAY
        }
        .byte_len(),
        Err(Error::Overflow)
    );
    assert_eq!(
        Layout {
            format: Format::Rgba8,
            ..GRAY
        }
        .byte_len(),
        Err(Error::Stride)
    );
    for len in [17, 19] {
        assert!(matches!(
            Surface::new(GRAY, vec![0; len].into()),
            Err(Error::Length)
        ));
    }
    let bytes = vec![0; GRAY.byte_len().unwrap()].into_boxed_slice();
    let ptr = bytes.as_ptr();
    let target = Surface::new(GRAY, bytes).unwrap();
    assert_eq!(target.layout(), GRAY);
    let returned = target.into_bytes();
    assert_eq!(returned.as_ptr(), ptr);
}

#[test]
fn transformed_clipped_gray_is_reproducible_and_preserves_padding() {
    for _ in 0..2 {
        let mut s = Surface::new(GRAY, vec![255; 18].into()).unwrap();
        // Rotate by a quarter turn, scale and translate to [-1,3) x [1,5).
        s.fill(
            &RECT,
            Affine([0., 2., -2., 0., 3., 1.]),
            [1..9, 0..5],
            [255, 0, 0, 255],
        )
        .unwrap();
        assert_eq!(
            s.bytes(),
            &[
                255, 255, 255, 255, 255, 255, 255, 77, 77, 255, 255, 255, 255, 77, 77, 255, 255,
                255
            ]
        );
    }
}

#[test]
fn triangle_and_alpha_have_exact_reference_bytes() {
    let layout = Layout {
        width: 2,
        height: 2,
        stride: 8,
        format: Format::Rgba8,
    };
    let mut s = Surface::new(layout, vec![0; 16].into()).unwrap();
    s.fill(&RECT, Affine::IDENTITY, [0..2, 0..2], [0, 0, 255, 128])
        .unwrap();
    s.fill(
        &[[0., 0.], [2., 0.], [0., 2.]],
        Affine::IDENTITY,
        [0..2, 0..2],
        [255, 0, 0, 128],
    )
    .unwrap();
    assert_eq!(
        s.bytes(),
        &[
            170, 0, 85, 192, 0, 0, 255, 128, 0, 0, 255, 128, 0, 0, 255, 128
        ]
    );
}

#[test]
fn concave_path_splits_spans_and_respects_vertical_clip() {
    let mut s = Surface::new(GRAY, vec![0; 18].into()).unwrap();
    let path = [
        [0., 0.],
        [4., 0.],
        [4., 3.],
        [3., 3.],
        [3., 1.],
        [1., 1.],
        [1., 3.],
        [0., 3.],
    ];
    s.fill(&path, Affine::IDENTITY, [0..4, 0..2], [255, 255, 255, 128])
        .unwrap();
    assert_eq!(
        s.bytes(),
        &[
            128, 128, 128, 128, 0, 0, 128, 0, 0, 128, 0, 0, 0, 0, 0, 0, 0, 0
        ]
    );
}

#[test]
fn invalid_or_empty_draws_do_not_write() {
    let mut s = Surface::new(GRAY, vec![42; 18].into()).unwrap();
    for x in [f64::NAN, f64::INFINITY, 1e20] {
        assert_eq!(
            s.fill(
                &RECT,
                Affine([1., 0., 0., 1., x, 0.]),
                [0..4, 0..3],
                [255; 4]
            ),
            Err(Error::InvalidPath)
        );
    }
    assert_eq!(
        s.fill(&RECT[..2], Affine::IDENTITY, [0..4, 0..3], [255; 4]),
        Err(Error::InvalidPath)
    );
    s.fill(&RECT, Affine::IDENTITY, [2..2, 0..3], [255; 4])
        .unwrap();
    s.fill(&RECT, Affine::IDENTITY, [0..4, 0..3], [0; 4])
        .unwrap();
    assert_eq!(s.bytes(), &[42; 18]);
}

#[test]
fn padded_surface_stays_charged_until_host_release() {
    use hebi::session::{
        Event, Outcome,
        budget::{BudgetedSession, Reservation},
    };
    let size = GRAY.byte_len().unwrap();
    let mut session = BudgetedSession::new(size as u64, size as u64);
    let probe = session
        .step(Event::Open { source: 1 }, |_| Reservation::default())
        .unwrap()
        .effect
        .unwrap();
    let load = session
        .step(Event::Complete(probe.id, Outcome::Public), |_| {
            Reservation {
                in_flight: size as u64,
                ..Default::default()
            }
        })
        .unwrap()
        .effect
        .unwrap();
    let surface = Surface::new(GRAY, vec![0; size].into()).unwrap();
    let lease = session.lease(load.id).unwrap();
    let _ = session
        .step(
            Event::Complete(load.id, Outcome::RootReady),
            |_| unreachable!(),
        )
        .unwrap();
    let _ = session.step(Event::Close, |_| unreachable!()).unwrap();
    assert_eq!(session.reserved().in_flight, 18);
    drop(surface.into_bytes());
    assert!(session.release(lease));
    assert_eq!(session.reserved().total(), 0);
}
