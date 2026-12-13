//! A software scanout, not a model of panel timing or physical waveforms.

use super::meter;
use hebi::{
    eink::{Panel, Rect, Refresh, Waveform},
    navigation::{FrameId, View},
    raster::{Affine, Format, Layout, Point, Surface},
};
use std::time::Duration;

pub const SIZE: [u32; 2] = [600, 800];
pub const TILE: [u32; 2] = [197, 127];
const CANVAS: Layout = Layout {
    width: SIZE[0],
    height: SIZE[1],
    stride: 608,
    format: Format::Gray8,
};
const FULL: Rect = Rect {
    left: 0,
    top: 0,
    right: SIZE[0],
    bottom: SIZE[1],
};
pub type Quad = [Point; 4];
pub type Tiled<L, G> = View<L, Vec<Surface>, G>;

pub fn tile_bytes(tiles: &[Surface]) -> usize {
    tiles.iter().map(|t| t.layout().byte_len().unwrap()).sum()
}

fn compose(tiles: &[Surface], mark: Option<Quad>) -> Surface {
    let mut buf = vec![255; CANVAS.byte_len().unwrap()];
    for tile in tiles {
        let [x, y] = tile.origin().map(|n| n as usize);
        let layout = tile.layout();
        assert_eq!(layout.format, Format::Gray8);
        for (dy, row) in tile.bytes().chunks_exact(layout.stride).enumerate() {
            let start = (y + dy) * CANVAS.stride + x;
            let w = layout.width as usize;
            buf[start..start + w].copy_from_slice(&row[..w]);
        }
    }
    let mut gray = Surface::new(CANVAS, buf.into()).unwrap();
    if let Some(quad) = mark {
        gray.fill(&quad, Affine::IDENTITY, SIZE.map(|n| 0..n), [0, 0, 0, 96])
            .unwrap();
    }
    gray
}

pub enum Step {
    Setup,
    Turn(Option<Duration>),
    Highlight(Option<Duration>),
}

pub struct Display<const GRAY8: bool> {
    pub panel: Panel<FrameId, GRAY8>,
    pub screen: Vec<u8>,
    epoch: u64,
    turns: Vec<Option<Duration>>,
    highlights: Vec<Option<Duration>>,
    partial: usize,
    skips: usize,
    outside: usize,
    pixel_peak: usize,
}

impl<const GRAY8: bool> Display<GRAY8> {
    pub fn new(panel: Panel<FrameId, GRAY8>) -> Self {
        meter::reset();
        let stride = if GRAY8 { SIZE[0] } else { SIZE[0].div_ceil(8) };
        Self {
            panel,
            screen: vec![0; (stride * SIZE[1]) as usize],
            epoch: 0,
            turns: vec![],
            highlights: vec![],
            partial: 0,
            skips: 0,
            outside: 0,
            pixel_peak: 0,
        }
    }

    pub fn account(&mut self, host_bytes: usize) {
        self.pixel_peak = self
            .pixel_peak
            .max(host_bytes + self.panel.pixel_bytes() + self.screen.len());
    }

    // A page change owns a pending frame; an overlay reuses the confirmed geometry.
    pub fn stage<L, G>(&mut self, view: &Tiled<L, G>, mark: Option<Quad>) -> Surface {
        let frame = if mark.is_some() {
            assert!(view.hit_geometry().is_some());
            view.displayed().unwrap()
        } else {
            self.epoch += 1;
            view.pending().unwrap()
        };
        let gray = compose(&frame.pixels, mark);
        assert_eq!(self.panel.queue(self.epoch, &gray, frame.id), Ok(None));
        let frames = view.displayed().into_iter().chain(view.pending());
        let tiles: usize = frames.map(|f| tile_bytes(&f.pixels)).sum();
        self.account(tiles + gray.layout().byte_len().unwrap());
        gray
    }

    // Stop CPU accounting at the driver boundary, before the independent oracle.
    pub fn scan(&mut self, gray: &Surface, step: Step) -> u64 {
        let Refresh::Submit {
            id,
            waveform,
            rect,
            pixels,
        } = self.panel.poll().unwrap()
        else {
            panic!("expected changed pixels");
        };
        let stop = meter::cpu();
        match step {
            Step::Setup => assert_eq!(waveform, Waveform::Full),
            Step::Turn(start) => {
                assert_eq!(waveform, Waveform::Full);
                self.turns.push(start.zip(stop).map(|(a, b)| b - a));
            }
            Step::Highlight(start) => {
                self.highlights.push(start.zip(stop).map(|(a, b)| b - a));
                self.partial += usize::from(waveform == Waveform::Partial);
            }
        }
        assert_eq!(rect == FULL, waveform == Waveform::Full);
        assert!(rect.left < rect.right && rect.right <= SIZE[0]);
        assert!(rect.top < rect.bottom && rect.bottom <= SIZE[1]);
        assert!(rect.left.is_multiple_of(5) && rect.right.is_multiple_of(5));
        assert!(
            rect.top.is_multiple_of(3) && (rect.bottom.is_multiple_of(3) || rect.bottom == SIZE[1])
        );
        assert_eq!(pixels.bytes().len(), self.screen.len());
        assert!(pixels.bytes() != self.screen, "no visible change");

        // Absolute device coordinates, never tile or dirty-rectangle coordinates.
        // Compare every pixel to a full refresh and write only the requested bits.
        const THRESHOLD: [u8; 16] = [
            8, 136, 40, 168, 200, 72, 232, 104, 56, 184, 24, 152, 248, 120, 216, 88,
        ];
        for (y, row) in gray
            .bytes()
            .as_chunks::<{ CANVAS.stride }>()
            .0
            .iter()
            .enumerate()
        {
            for (x, &value) in row[..SIZE[0] as usize].iter().enumerate() {
                let (byte, mask, expected) = if GRAY8 {
                    (x, 255, value)
                } else {
                    let mask = 128 >> (x % 8);
                    let white = value >= THRESHOLD[4 * (y % 4) + x % 4];
                    (x / 8, mask, if white { mask } else { 0 })
                };
                let i = y * pixels.stride() + byte;
                let src = pixels.bytes()[i] & mask;
                let dst = &mut self.screen[i];
                if (rect.left..rect.right).contains(&(x as u32))
                    && (rect.top..rect.bottom).contains(&(y as u32))
                {
                    *dst = (*dst & !mask) | src;
                } else if *dst & mask != expected {
                    self.outside += 1;
                }
                assert_eq!(src, expected, "incorrect device sample at {x},{y}");
            }
        }
        assert_eq!(self.outside, 0);
        assert!(
            self.screen == pixels.bytes(),
            "dirty scanout differs from full frame"
        );
        id
    }

    pub fn present<L, G>(&mut self, view: &Tiled<L, G>, mark: Option<Quad>, step: Step) -> FrameId {
        let gray = self.stage(view, mark);
        let measured = !matches!(step, Step::Setup);
        let id = self.scan(&gray, step);
        let ticket = self.panel.confirm(id).unwrap();
        if measured {
            assert_eq!(self.panel.queue(self.epoch, &gray, ticket), Ok(None));
            assert!(matches!(self.panel.poll().unwrap(), Refresh::NoUpdate(t) if t == ticket));
            self.skips += 1;
        }
        ticket
    }

    pub fn report(&mut self, name: &str, n: usize) {
        let (heap, job, active) = meter::peaks();
        assert_eq!(active, 1);
        assert_eq!((self.turns.len(), self.highlights.len()), (n, n));
        assert_eq!(self.skips, n * 2);
        assert!(self.partial * 100 >= 95 * n);
        println!(
            "{name} {} turns={n} highlights={n} partial={}/{n} skipped={}/{} outside={} \
             turn_cpu_p95={} highlight_cpu_p95={} heap_peak_B={heap} job_growth_B={job} \
             decode_peak={active} pixel_peak_B={} panel_time=unmeasured",
            if GRAY8 { "Gray8" } else { "1-bit" },
            self.partial,
            self.skips,
            2 * n,
            self.outside,
            meter::p95(&mut self.turns),
            meter::p95(&mut self.highlights),
            self.pixel_peak
        );
        assert!(heap <= 48 << 20 && self.pixel_peak <= 12 << 20);
    }
}
