use hebi::raster::{
    Affine, Error,
    FillRule::*,
    Format, Layout, Paint,
    PathCommand::{self, *},
    Surface,
};
use hebi::source::Cancellation;

fn gray(width: u32, height: u32) -> Surface {
    let layout = Layout {
        width,
        height,
        stride: width as usize,
        format: Format::Gray8,
    };
    Surface::new(layout, vec![0; layout.byte_len().unwrap()].into()).unwrap()
}

fn render(path: &[PathCommand], paint: Paint<'_>, transform: Affine) -> Surface {
    let mut s = gray(16, 10);
    s.draw_path(
        path,
        paint,
        transform,
        [0..16, 0..10],
        [255, 255, 255, 128],
        &Cancellation::default(),
    )
    .unwrap();
    s
}

#[test]
fn glyph_counters_use_all_contours_and_include_only_left_and_top_edges() {
    for (rule, reversed, hole) in [
        (EvenOdd, false, true),
        (EvenOdd, true, true),
        (NonZero, false, false),
        (NonZero, true, true),
    ] {
        let (top, bottom) = if reversed { (7.2, 1.8) } else { (1.8, 7.2) };
        let glyph = [
            MoveTo([0.5, 0.5]),
            LineTo([8.5, 0.5]),
            LineTo([8.5, 8.5]),
            LineTo([0.5, 8.5]),
            // The next move implicitly closes the outer contour.
            MoveTo([2.5, 4.5]),
            CubicTo([2.5, top], [6.5, top], [6.5, 4.5]),
            CubicTo([6.5, bottom], [2.5, bottom], [2.5, 4.5]),
            Close,
        ];
        let s = render(&glyph, Paint::Fill(rule), Affine::IDENTITY);
        let mid = if hole { 0 } else { 128 };
        assert_eq!(&s.bytes()[..8], &[128; 8]);
        assert_eq!(
            &s.bytes()[64..73],
            &[128, 128, mid, mid, mid, mid, 128, 128, 0]
        );
        assert_eq!(&s.bytes()[128..], &[0; 32]);
    }
}

#[test]
fn open_quadratic_and_degree_elevated_cubic_fill_the_same_arch() {
    let start = MoveTo([1., 7.]);
    let quad = QuadTo([4., -5.], [7., 7.]);
    let cubic = CubicTo([3., -1.], [5., -1.], [7., 7.]);
    let fill = Paint::Fill(NonZero);
    let a = render(&[start, quad], fill, Affine::IDENTITY);
    let b = render(&[start, cubic, Close], fill, Affine::IDENTITY);
    assert_eq!(a.bytes(), b.bytes());
    assert_eq!(&a.bytes()[..16], &[0; 16]);
    assert_eq!(&a.bytes()[16..24], &[0, 0, 0, 128, 128, 0, 0, 0]);
    assert_eq!(&a.bytes()[96..104], &[0, 128, 128, 128, 128, 128, 128, 0]);
    assert_eq!(&a.bytes()[112..], &[0; 48]);
}

#[test]
fn stroke_expands_before_nonuniform_scale_and_blends_joins_once() {
    let path = [
        MoveTo([2., 2.]),
        LineTo([5., 2.]),
        LineTo([5., 6.]),
        LineTo([2., 6.]),
        Close,
    ];
    let paint = Paint::Stroke {
        width: 2.,
        dash: &[],
        phase: 0.,
    };
    for closed in [false, true] {
        let commands = if closed { &path[..] } else { &path[..4] };
        let s = render(commands, paint, Affine([2., 0., 0., 1., 1., 0.]));
        for (y, row) in s.bytes().as_chunks::<16>().0.iter().enumerate() {
            for (x, &value) in row.iter().enumerate() {
                let start = if closed { 3 } else { 5 };
                let covered = match y {
                    1 | 2 | 5 | 6 => (start..13).contains(&x),
                    3 | 4 => (9..13).contains(&x) || (closed && (3..7).contains(&x)),
                    _ => false,
                };
                assert_eq!(
                    value,
                    if covered { 128 } else { 0 },
                    "closed={closed} x={x} y={y}"
                );
            }
        }
    }
}

#[test]
fn dash_phase_continues_across_segments_but_restarts_on_move() {
    let path = [
        MoveTo([0., 0.5]),
        LineTo([2., 0.5]),
        LineTo([7., 0.5]),
        MoveTo([0., 1.5]),
        LineTo([7., 1.5]),
    ];
    for phase in [-3., 1., 5.] {
        let paint = Paint::Stroke {
            width: 1.,
            dash: &[2.],
            phase,
        };
        let s = render(&path, paint, Affine([2., 0., 0., 1., 0., 0.]));
        for row in s.bytes()[..32].as_chunks::<16>().0 {
            assert_eq!(
                row,
                &[128, 128, 0, 0, 0, 0, 128, 128, 128, 128, 0, 0, 0, 0, 0, 0]
            );
        }
    }
}

#[test]
fn backtracking_cubic_advances_dash_phase_by_both_legs() {
    // The collinear cubic travels three units out and three back. Its two
    // painted intervals overlap; the vertical line starts with a gap.
    let path = [
        MoveTo([1., 0.5]),
        CubicTo([5., 0.5], [5., 0.5], [1., 0.5]),
        LineTo([1., 8.5]),
    ];
    let paint = Paint::Stroke {
        width: 1.,
        dash: &[2., 2.],
        phase: 0.,
    };
    let s = render(&path, paint, Affine::IDENTITY);
    assert_eq!(&s.bytes()[..5], &[0, 128, 128, 0, 0]);
    let column: Vec<_> = s.bytes().iter().step_by(16).copied().collect();
    assert_eq!(column, [0, 0, 128, 128, 0, 0, 128, 128, 0, 0]);
}

fn scene(format: Format, origin: [u32; 2], width: u32, height: u32) -> Surface {
    let channels = if format == Format::Gray8 { 1 } else { 4 };
    let active = width as usize * channels;
    let layout = Layout {
        width,
        height,
        stride: active + 5,
        format,
    };
    let mut bytes = vec![0xa5; layout.byte_len().unwrap()];
    for row in bytes.chunks_exact_mut(layout.stride) {
        row[..active].fill(0);
    }
    let mut tile = Surface::new(layout, bytes.into())
        .unwrap()
        .with_origin(origin);
    let transform = Affine([1.5, 0.125, -0.25, 1.1, 1., 2.]);
    let path = [
        MoveTo([-3., 5.]),
        CubicTo([4., -7.], [13., 14.], [24., 2.]),
        LineTo([24., 14.]),
        QuadTo([9., 5.], [-3., 14.]),
        Close,
        MoveTo([8., 5.]),
        LineTo([12., 5.]),
        LineTo([12., 9.]),
        LineTo([8., 9.]),
        Close,
    ];
    let stroke = Paint::Stroke {
        width: 1.5,
        dash: &[3., 1.25, 2.],
        phase: 0.75,
    };
    for (paint, rgba) in [(Paint::Fill(EvenOdd), [255, 0, 0, 255]), (stroke, [255; 4])] {
        tile.draw_path(
            &path,
            paint,
            transform,
            [2..28, 1..16],
            rgba,
            &Cancellation::default(),
        )
        .unwrap();
    }
    for (y, row) in tile.bytes().chunks_exact(layout.stride).enumerate() {
        assert_eq!(&row[active..], &[0xa5; 5]);
        for (x, pixel) in row[..active].chunks_exact(channels).enumerate() {
            if !(2..28).contains(&(x as u32 + origin[0]))
                || !(1..16).contains(&(y as u32 + origin[1]))
            {
                assert!(pixel.iter().all(|&v| v == 0));
            }
        }
    }
    tile
}

#[test]
fn padded_clip_and_curve_dashes_match_full_image_across_both_tile_axes() {
    let gray = scene(Format::Gray8, [0, 0], 31, 19);
    let rgba = scene(Format::Rgba8, [0, 0], 31, 19);
    assert!(gray.bytes().contains(&77));
    assert!(gray.bytes().contains(&255));
    for (g, c) in gray
        .bytes()
        .chunks_exact(gray.layout().stride)
        .zip(rgba.bytes().chunks_exact(rgba.layout().stride))
    {
        for (&value, &pixel) in g[..31].iter().zip(c[..124].as_chunks::<4>().0) {
            assert_eq!(
                pixel,
                match value {
                    0 => [0; 4],
                    77 => [255, 0, 0, 255],
                    255 => [255; 4],
                    _ => panic!("unexpected gray {value}"),
                }
            );
        }
    }
    for (full, channels) in [(gray, 1), (rgba, 4)] {
        let layout = full.layout();
        assert_eq!(full.bytes(), scene(layout.format, [0, 0], 31, 19).bytes());
        for (x, w) in [(0, 11), (11, 7), (18, 13)] {
            for (y, h) in [(0, 8), (8, 11)] {
                let tile = scene(layout.format, [x, y], w, h);
                for (i, row) in tile.bytes().chunks_exact(tile.layout().stride).enumerate() {
                    let start = (y as usize + i) * layout.stride + x as usize * channels;
                    let len = w as usize * channels;
                    assert_eq!(&row[..len], &full.bytes()[start..start + len]);
                }
            }
        }
    }
}

#[test]
fn invalid_excessive_and_cancelled_paths_release_scratch_and_keep_the_buffer() {
    let mut s = gray(4, 4);
    let ptr = s.bytes().as_ptr();
    let cancel = Cancellation::default();
    let line = [MoveTo([0., 1.]), LineTo([4., 1.])];
    let fill = Paint::Fill(NonZero);
    let mut draw = |path: &[PathCommand], paint| {
        s.draw_path(
            path,
            paint,
            Affine::IDENTITY,
            [0..4, 0..4],
            [255; 4],
            &cancel,
        )
    };
    let invalid = [
        line[0],
        line[1],
        LineTo([2., 4.]),
        QuadTo([f64::NAN, 0.], [0., 1.]),
    ];
    assert_eq!(draw(&invalid, fill), Err(Error::InvalidPath));
    assert_eq!(draw(&[Close], fill), Err(Error::InvalidPath));
    for (width, dash, phase) in [
        (0., &[][..], 0.),
        (1., &[0., 0.], 0.),
        (1., &[1., -1.], 0.),
        (1., &[1.], f64::NAN),
    ] {
        assert_eq!(
            draw(&line, Paint::Stroke { width, dash, phase }),
            Err(Error::InvalidPath)
        );
    }
    assert_eq!(
        draw(&vec![line[0]; 16_385], fill),
        Err(Error::LimitExceeded)
    );
    for dash in [&[1.; 257][..], &[0.00001], &[0., 0.00001]] {
        assert_eq!(
            draw(
                &line,
                Paint::Stroke {
                    width: 1.,
                    dash,
                    phase: 0.
                }
            ),
            Err(Error::LimitExceeded)
        );
    }
    let huge = [line[0], CubicTo([4e9, 0.], [0., 4e9], [2., 2.])];
    assert_eq!(draw(&huge, fill), Err(Error::LimitExceeded));
    cancel.cancel();
    assert_eq!(draw(&invalid[..3], fill), Err(Error::Cancelled));
    assert_eq!(s.bytes(), &[0; 16]);
    s.draw_path(
        &invalid[..3],
        fill,
        Affine::IDENTITY,
        [0..4, 0..4],
        [255; 4],
        &Cancellation::default(),
    )
    .unwrap();
    assert!(s.bytes().contains(&255));
    let bytes = s.into_bytes();
    assert_eq!(bytes.as_ptr(), ptr);
}
