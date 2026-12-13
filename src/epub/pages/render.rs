//! Use one global transform and viewport clip for pixels and hit geometry.

use super::*;
use raster::{Affine, FillRule, Format, Paint, PathCommand};

fn fit([w, h]: Point, [width, height]: Point, slot: Slot) -> (Rect, Affine) {
    let available = if slot == Slot::Center { w } else { w / 2. };
    let scale = (available / width).min(h / height);
    let (dx, dy) = (width * scale, height * scale);
    // Center single pages, but pin both spread pages to the same seam.
    let (left, right) = match slot {
        Slot::Left => (w / 2. - dx, w / 2.),
        Slot::Right => (w / 2., w / 2. + dx),
        Slot::Center => ((w - dx) / 2., f64::midpoint(w, dx)),
    };
    let top = (h - dy) / 2.;
    let bounds = Rect {
        min: [left, top],
        max: [right, top + dy],
    };
    (bounds, Affine([scale, 0., 0., scale, left, top]))
}

fn visible(bounds: Rect, transform: Affine, clip: Rect) -> Option<Rect> {
    let mut min = transform.apply(bounds.min);
    let mut max = transform.apply(bounds.max);
    for i in 0..2 {
        min[i] = min[i].max(clip.min[i]);
        max[i] = max[i].min(clip.max[i]);
        if min[i] >= max[i] {
            return None;
        }
    }
    Some(Rect { min, max })
}

struct Tiles {
    pixels: Vec<Surface>,
    size: [u32; 2],
    columns: u32,
}

impl Tiles {
    fn new(options: Options<'_>, [tw, th]: [u32; 2], cancel: &Cancellation) -> Result<Self> {
        if tw == 0 || th == 0 {
            return Err(Error::InvalidOptions);
        }
        let [w, h] = options.size;
        let (columns, rows) = (w.div_ceil(tw), h.div_ceil(th));
        if u64::from(w) * u64::from(h) > options.frame_bytes as u64
            || u64::from(columns) * u64::from(rows) > 4096
        {
            return Err(Error::LimitExceeded);
        }
        let mut pixels = Vec::with_capacity((columns * rows) as usize);
        for y in (0..h).step_by(th as usize) {
            for x in (0..w).step_by(tw as usize) {
                check(cancel)?;
                let width = tw.min(w - x);
                let layout = raster::Layout {
                    width,
                    height: th.min(h - y),
                    stride: width as usize,
                    format: Format::Gray8,
                };
                let len = layout.byte_len()?;
                let mut buffer = Vec::new();
                buffer
                    .try_reserve_exact(len)
                    .map_err(|_| raster::Error::Allocation)?;
                buffer.resize(len, 255);
                pixels.push(Surface::new(layout, buffer.into())?.with_origin([x, y]));
            }
        }
        Ok(Self {
            pixels,
            size: [tw, th],
            columns,
        })
    }

    fn paint(
        &mut self,
        ink: Rect,
        commands: &[PathCommand],
        transform: Affine,
        clip: &[Range<u32>; 2],
        color: [u8; 4],
        cancel: &Cancellation,
    ) -> Result<()> {
        let [xs, ys] = std::array::from_fn(|i| {
            let from = clip[i].start.max(ink.min[i].floor() as u32);
            let to = clip[i].end.min(ink.max[i].ceil() as u32);
            from / self.size[i]..to.div_ceil(self.size[i])
        });
        for row in ys {
            for col in xs.clone() {
                self.pixels[(row * self.columns + col) as usize].draw_path(
                    commands,
                    Paint::Fill(FillRule::NonZero),
                    transform,
                    clip.clone(),
                    color,
                    cancel,
                )?;
            }
        }
        Ok(())
    }
}

impl Cache<'_> {
    pub(super) fn render(
        &mut self,
        screen: &[Boundary],
        tile: [u32; 2],
        cancel: &Cancellation,
    ) -> Result<(Vec<Surface>, Geometry)> {
        let mut tiles = Tiles::new(self.options, tile, cancel)?;
        let mut geometry = Geometry::default();
        for pos in screen {
            let layout = self.load(pos.occurrence, cancel)?;
            let sheet = &layout.sheets[pos.ordinal];
            let (bounds, viewport) = fit(self.options.size.map(f64::from), layout.size, pos.slot);
            // The first pixel center on or after each half-open edge.
            let edge = |v: f64| (v - 0.5).ceil() as u32;
            let clip = std::array::from_fn(|i| edge(bounds.min[i])..edge(bounds.max[i]));
            if let Some(color) = layout.background {
                let [x, y] = bounds.min;
                let [r, b] = bounds.max;
                let path = [
                    PathCommand::MoveTo([x, y]),
                    PathCommand::LineTo([r, y]),
                    PathCommand::LineTo([r, b]),
                    PathCommand::LineTo([x, b]),
                    PathCommand::Close,
                ];
                tiles.paint(bounds, &path, Affine::IDENTITY, &clip, color, cancel)?;
            }
            let transform = viewport.concat(sheet.local);
            let mut cells = Vec::new();
            for cluster in &sheet.clusters {
                check(cancel)?;
                let mut ink = Vec::new();
                for glyph in &cluster.glyphs {
                    if let Some(rect) = glyph.ink.and_then(|r| visible(r, transform, bounds)) {
                        tiles.paint(
                            rect,
                            &glyph.commands,
                            transform.concat(glyph.transform),
                            &clip,
                            cluster.color,
                            cancel,
                        )?;
                        ink.push(rect);
                    }
                }
                if let Some(cell) =
                    visible(cluster.bounds, transform, bounds).or_else(|| ink.first().copied())
                {
                    cells.push(Cell {
                        source: cluster.source.clone(),
                        bounds: cell,
                        mode: cluster.mode,
                        ink,
                    });
                }
            }
            geometry.pages.push(Page {
                occurrence: pos.occurrence,
                path: layout.path.clone(),
                slot: pos.slot,
                bounds,
                cells,
                missing: layout.missing.clone(),
            });
        }
        Ok((tiles.pixels, geometry))
    }
}
