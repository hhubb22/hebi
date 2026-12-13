//! Reduce a compound path to directed edges before clipping or compositing.

use super::{Affine, Cancellation, Edge, Error, check};

pub type Point = [f64; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCommand {
    MoveTo(Point),
    LineTo(Point),
    QuadTo(Point, Point),
    CubicTo(Point, Point, Point),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillRule {
    EvenOdd,
    NonZero,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint<'a> {
    /// Open contours are implicitly closed for filling only.
    Fill(FillRule),
    /// Positive width, butt caps and miter joins. All distances are in user
    /// units. An empty dash array is solid; phase restarts at each subpath.
    Stroke {
        width: f64,
        dash: &'a [f64],
        phase: f64,
    },
    /// A one-device-pixel pen with dash distances still in user units.
    Hairline { dash: &'a [f64], phase: f64 },
}

pub(crate) const MAX_COMMANDS: usize = 16_384;
pub(crate) const MAX_DASH: usize = 256;
const MAX_PIECES: usize = 65_536;
const MAX_EDGES: usize = 65_536;

pub(super) fn edges(
    mut commands: impl ExactSizeIterator<Item = PathCommand>,
    paint: Paint<'_>,
    transform: Affine,
    cancel: &Cancellation,
    out_edges: &mut Vec<Edge>,
) -> Result<(), Error> {
    use PathCommand::*;
    out_edges.clear();
    check(cancel)?;
    if commands.len() > MAX_COMMANDS {
        return Err(Error::LimitExceeded);
    }
    let Some(MoveTo(mut start)) = commands.next() else {
        return Err(Error::InvalidPath);
    };
    transform.map(start)?;
    let initial = match paint {
        Paint::Fill(_) => None,
        Paint::Stroke { width, dash, phase } => Some(Stroke::new(width, dash, phase)?),
        Paint::Hairline { dash, phase } => Some(Stroke::new(1., dash, phase)?),
    };
    let mut stroke = initial;
    let mut at = start;
    let mut out = Outline {
        transform,
        hairline: matches!(paint, Paint::Hairline { .. }),
        cancel,
        pieces: 0,
        edges: out_edges,
    };
    for cmd in commands {
        check(cancel)?;
        at = match cmd {
            MoveTo(p) => {
                transform.map(p)?;
                if stroke.is_none() && at != start {
                    out.line(at, start, &mut stroke)?;
                }
                stroke = initial;
                start = p;
                p
            }
            LineTo(p) => {
                out.line(at, p, &mut stroke)?;
                p
            }
            QuadTo(b, p) => {
                transform.map(b)?;
                transform.map(p)?;
                out.cubic(
                    [at, lerp(at, b, 2. / 3.), lerp(p, b, 2. / 3.), p],
                    &mut stroke,
                    0,
                )?;
                p
            }
            CubicTo(b, c, p) => {
                transform.map(b)?;
                transform.map(c)?;
                transform.map(p)?;
                out.cubic([at, b, c, p], &mut stroke, 0)?;
                p
            }
            Close => {
                out.line(at, start, &mut stroke)?;
                if let Some(s) = stroke
                    && let (Some(last), Some(first)) = (s.previous, s.first)
                {
                    let p = if out.hairline {
                        transform.apply(start)
                    } else {
                        start
                    };
                    out.join(p, last, first, s.radius)?;
                }
                stroke = initial;
                start
            }
        };
    }
    if stroke.is_none() && at != start {
        out.line(at, start, &mut stroke)?;
    }
    Ok(())
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn offset(p: Point, n: Point, distance: f64) -> Point {
    [p[0] + n[0] * distance, p[1] + n[1] * distance]
}

struct Outline<'a> {
    transform: Affine,
    hairline: bool,
    cancel: &'a Cancellation,
    pieces: usize,
    edges: &'a mut Vec<Edge>,
}

impl Outline<'_> {
    fn step(&mut self) -> Result<(), Error> {
        check(self.cancel)?;
        self.pieces += 1;
        if self.pieces > MAX_PIECES {
            return Err(Error::LimitExceeded);
        }
        Ok(())
    }

    fn edge(&mut self, a: Point, b: Point) -> Result<(), Error> {
        let matrix = if self.hairline {
            Affine::IDENTITY
        } else {
            self.transform
        };
        let edge = [matrix.map(a)?, matrix.map(b)?];
        if edge[0][1] == edge[1][1] {
            return Ok(());
        }
        if self.edges.len() == MAX_EDGES {
            return Err(Error::LimitExceeded);
        }
        if self.edges.len() == self.edges.capacity() {
            self.edges
                .try_reserve_exact(self.edges.len().max(8))
                .map_err(|_| Error::Allocation)?;
        }
        self.edges.push(edge);
        Ok(())
    }

    fn cubic(
        &mut self,
        [a, b, c, d]: [Point; 4],
        stroke: &mut Option<Stroke<'_>>,
        depth: u8,
    ) -> Result<(), Error> {
        // Bound the deviation from the straight cubic, not just distance to
        // its supporting line: collinear curves can reverse direction.
        let [xx, yx, xy, yy, _, _] = self.transform.0;
        let scale = (xx.abs() + xy.abs()).max(yx.abs() + yy.abs());
        let flat = (0..2).all(|i| {
            let chord = d[i] - a[i];
            let u = (3. * (b[i] - a[i]) - chord).abs();
            let v = (3. * (d[i] - c[i]) - chord).abs();
            u.max(v) * scale <= 3. / 32.
        });
        if flat {
            return self.line(a, d, stroke);
        }
        if depth == 16 {
            return Err(Error::LimitExceeded);
        }
        let ab = lerp(a, b, 0.5);
        let bc = lerp(b, c, 0.5);
        let cd = lerp(c, d, 0.5);
        let abc = lerp(ab, bc, 0.5);
        let bcd = lerp(bc, cd, 0.5);
        let mid = lerp(abc, bcd, 0.5);
        self.cubic([a, ab, abc, mid], stroke, depth + 1)?;
        self.cubic([mid, bcd, cd, d], stroke, depth + 1)
    }

    fn line(&mut self, a: Point, b: Point, stroke: &mut Option<Stroke<'_>>) -> Result<(), Error> {
        self.step()?;
        let Some(s) = stroke else {
            return self.edge(a, b);
        };
        self.transform.map(b)?;
        let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
        let length = (dx * dx + dy * dy).sqrt();
        if !length.is_finite() {
            return Err(Error::InvalidPath);
        }
        if length == 0. {
            return Ok(());
        }
        // Keep length for dash progression. A hairline's outline, including
        // joins, is constructed after the potentially non-uniform transform.
        let (a, b, normal) = if self.hairline {
            let a = self.transform.apply(a);
            let b = self.transform.apply(b);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let device_length = dx.hypot(dy);
            if device_length == 0. {
                return Ok(());
            }
            (a, b, [-dy / device_length, dx / device_length])
        } else {
            (a, b, [-dy / length, dx / length])
        };
        let mut pos = 0.;
        let mut from = a;
        while pos < length {
            if s.left == 0. {
                self.step()?;
                s.advance();
                continue;
            }
            let remaining = length - pos;
            let n = s.left.min(remaining);
            if pos + n == pos {
                return Err(Error::LimitExceeded);
            }
            pos = if n == remaining { length } else { pos + n };
            s.left -= n;
            let to = if pos >= length {
                b
            } else {
                lerp(a, b, pos / length)
            };
            if s.ink {
                if s.at_start {
                    s.first = Some(normal);
                }
                if let Some(prev) = s.previous {
                    self.join(from, prev, normal, s.radius)?;
                }
                self.quad([
                    offset(from, normal, -s.radius),
                    offset(to, normal, -s.radius),
                    offset(to, normal, s.radius),
                    offset(from, normal, s.radius),
                ])?;
            }
            s.previous = s.ink.then_some(normal);
            s.at_start = false;
            from = to;
        }
        Ok(())
    }

    // Emit every piece with the same winding, so intersections get one
    // source-over operation even for translucent strokes.
    fn quad(&mut self, [a, b, c, d]: [Point; 4]) -> Result<(), Error> {
        self.edge(a, b)?;
        self.edge(b, c)?;
        self.edge(c, d)?;
        self.edge(d, a)
    }

    fn join(&mut self, p: Point, a: Point, b: Point, radius: f64) -> Result<(), Error> {
        let cross = a[0] * b[1] - a[1] * b[0];
        if cross == 0. {
            return Ok(());
        }
        let (a, b, r) = if cross > 0. {
            (a, b, -radius)
        } else {
            (b, a, radius)
        };
        let dot = a[0] * b[0] + a[1] * b[1];
        // Miter length / radius = sqrt(2 / (1 + dot)). Bevel above 10.
        let tip = if 1. + dot >= 0.02 {
            offset(p, [a[0] + b[0], a[1] + b[1]], r / (1. + dot))
        } else {
            offset(p, a, r)
        };
        self.quad([p, offset(p, a, r), tip, offset(p, b, r)])
    }
}

#[derive(Clone, Copy)]
struct Stroke<'a> {
    radius: f64,
    dash: &'a [f64],
    index: usize,
    left: f64,
    ink: bool,
    at_start: bool,
    first: Option<Point>,
    previous: Option<Point>,
}

impl<'a> Stroke<'a> {
    fn new(width: f64, dash: &'a [f64], phase: f64) -> Result<Self, Error> {
        if dash.len() > MAX_DASH {
            return Err(Error::LimitExceeded);
        }
        if !width.is_finite() || width <= 0. || !phase.is_finite() || dash.iter().any(|&d| d < 0.) {
            return Err(Error::InvalidPath);
        }
        let mut s = Self {
            radius: width / 2.,
            dash,
            index: 0,
            left: f64::INFINITY,
            ink: true,
            at_start: true,
            first: None,
            previous: None,
        };
        if dash.is_empty() {
            return Ok(s);
        }
        // An odd pattern swaps ink and gap on its second repetition.
        let period = dash.iter().sum::<f64>() * if dash.len() % 2 == 1 { 2. } else { 1. };
        if period == 0. || !period.is_finite() {
            return Err(Error::InvalidPath);
        }
        s.left = dash[0];
        let mut skip = phase.rem_euclid(period);
        // A tiny negative phase can round up to a whole period.
        if skip == period {
            skip = 0.;
        }
        for _ in 0..=2 * dash.len() {
            if skip < s.left {
                s.left -= skip;
                return Ok(s);
            }
            skip -= s.left;
            s.advance();
        }
        Err(Error::InvalidPath)
    }

    fn advance(&mut self) {
        self.index = (self.index + 1) % self.dash.len();
        self.left = self.dash[self.index];
        self.ink = !self.ink;
    }
}
