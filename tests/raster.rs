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
    for x in [f64::NAN, f64::INFINITY, 1e20] {
        assert_eq!(
            s.fill(
                &RECT,
                Affine([1., 0., 0., 1., x, 0.]),
                [2..2, 0..3],
                [255; 4]
            ),
            Err(Error::InvalidPath)
        );
        assert_eq!(
            s.fill(&RECT, Affine([1., 0., 0., 1., x, 0.]), [0..4, 0..3], [0; 4]),
            Err(Error::InvalidPath)
        );
    }
    assert_eq!(s.bytes(), &[42; 18]);
}

fn reference_over(dst: &mut [u8], src: [u8; 4]) {
    let [r, g, b, a] = src.map(u32::from);
    if let [gray] = dst {
        let value = (77 * r + 150 * g + 29 * b + 128) >> 8;
        *gray = ((value * a + u32::from(*gray) * (255 - a) + 127) / 255) as u8;
        return;
    }
    let old = u32::from(dst[3]) * (255 - a);
    let alpha = a * 255 + old;
    for (out, c) in dst.iter_mut().zip([r, g, b]) {
        *out = ((c * a * 255 + u32::from(*out) * old + alpha / 2) / alpha) as u8;
    }
    dst[3] = ((alpha + 127) / 255) as u8;
}

fn reference_fill(
    layout: Layout,
    origin: [u32; 2],
    bytes: &mut [u8],
    path: &[[f64; 2]],
    transform: Affine,
    clip: [std::ops::Range<u32>; 2],
    rgba: [u8; 4],
) {
    let vertices: Vec<[i64; 2]> = path
        .iter()
        .map(|&p| transform.apply(p).map(|v| (v * 256.).round() as i64))
        .collect();
    if rgba[3] == 0 {
        return;
    }
    let [ox, oy] = origin;
    let [xs, ys] = clip;
    let left = xs.start.max(ox);
    let right = xs.end.min(ox.saturating_add(layout.width));
    let first = ys.start.max(oy);
    let last = ys.end.min(oy.saturating_add(layout.height));
    if left >= right || first >= last {
        return;
    }
    let channels = match layout.format {
        Format::Rgba8 => 4,
        Format::Gray8 => 1,
    };
    let mut crossings = Vec::new();
    for row in first..last {
        let sample = i64::from(row) * 256 + 128;
        crossings.clear();
        for i in 0..vertices.len() {
            let a = vertices[i];
            let b = vertices[(i + 1) % vertices.len()];
            if a[1] == b[1] {
                continue;
            }
            let ([x0, y0], [x1, y1]) = if a[1] < b[1] { (a, b) } else { (b, a) };
            if !(y0..y1).contains(&sample) {
                continue;
            }
            let dy = i128::from(y1 - y0);
            let num = i128::from(x0 - 128) * dy + i128::from(x1 - x0) * i128::from(sample - y0);
            let x = -(-num).div_euclid(256 * dy);
            crossings.push(x.clamp(i128::from(left), i128::from(right)) as u32);
        }
        crossings.sort_unstable();
        let row_start = (row - oy) as usize * layout.stride;
        for &[x0, x1] in crossings.as_chunks::<2>().0 {
            let start = row_start + (x0 - ox) as usize * channels;
            let end = row_start + (x1 - ox) as usize * channels;
            for pixel in bytes[start..end].chunks_exact_mut(channels) {
                reference_over(pixel, rgba);
            }
        }
    }
}

#[test]
fn optimized_fill_matches_reference_across_slopes_concavity_ties_and_blending() {
    let polygons: &[&[[f64; 2]]] = &[
        // Steep positive and negative slopes with horizontal top/bottom edges.
        &[[2.0, 0.0], [3.0, 0.0], [18.0, 29.0], [1.0, 29.0]],
        // Shallow negative-slope diamond with subpixel ties on .5 and 1/256 boundaries.
        &[
            [15.5, 0.5],
            [31.0 + 1.0 / 256.0, 14.5],
            [15.5, 28.5],
            [-0.5 - 1.0 / 256.0, 14.5],
        ],
        // Concave comb with narrow teeth and edges strictly between scanline centers.
        &[
            [1.25, 1.6],
            [28.75, 1.7],
            [28.75, 2.3],
            [20.0, 2.2],
            [20.0, 15.4],
            [14.5, 5.5],
            [9.0, 26.5],
            [4.5, 12.0],
            [1.25, 24.4],
        ],
        // Self-intersecting hourglass exercising even-odd parity and negative slopes.
        &[[-3.5, -2.5], [34.25, 31.75], [34.25, -2.5], [-3.5, 31.75]],
        // Polygon strictly between two scanline centers (start_row >= end_row).
        &[[4.0, 5.51], [24.0, 5.52], [14.0, 6.49]],
    ];
    let colors = [
        [255, 0, 0, 255],
        [37, 189, 241, 128],
        [200, 100, 50, 1],
        [12, 234, 56, 254],
        [10, 20, 30, 0],
    ];
    let transforms = [
        Affine::IDENTITY,
        Affine([0.95, 0.25, -0.3, 1.05, 2.125, -1.375]),
    ];

    for format in [Format::Gray8, Format::Rgba8] {
        let channels = if format == Format::Gray8 { 1 } else { 4 };
        let width = 32;
        let height = 30;
        let active = width as usize * channels;
        let layout = Layout {
            width,
            height,
            stride: active + 7,
            format,
        };
        for origin in [[0, 0], [3, 2]] {
            let mut init = vec![0xa5; layout.byte_len().unwrap()];
            for row in init.chunks_exact_mut(layout.stride) {
                row[..active].fill(0);
            }
            let mut expected = init.clone();
            let mut surface = Surface::new(layout, init.into())
                .unwrap()
                .with_origin(origin);
            let clip = [
                origin[0] + 1..origin[0] + width - 1,
                origin[1] + 1..origin[1] + height - 1,
            ];

            // Run multiple draws on the same Surface to exercise scratch reuse and
            // translucent blending over transparent (dst[3] == 0) and non-zero pixels.
            for (idx, &poly) in polygons.iter().enumerate() {
                let transform = transforms[idx % transforms.len()];
                let rgba = colors[idx % colors.len()];
                surface.fill(poly, transform, clip.clone(), rgba).unwrap();
                reference_fill(
                    layout,
                    origin,
                    &mut expected,
                    poly,
                    transform,
                    clip.clone(),
                    rgba,
                );
                assert_eq!(
                    surface.bytes(),
                    expected.as_slice(),
                    "mismatch for format={format:?} origin={origin:?} poly={idx}"
                );
                for row in surface.bytes().chunks_exact(layout.stride) {
                    assert_eq!(&row[active..], &[0xa5; 7]);
                }
            }
        }
    }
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
