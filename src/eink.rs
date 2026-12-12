//! Serial, acknowledgement-driven monochrome display model.
//! The physical display and the reader's logical position have separate clocks.

use crate::raster::{Format, Surface};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidAlignment,
    ExpectedGray8,
    Allocation,
    IdExhausted,
}

/// Half-open device coordinates. The last row and column may be clipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waveform {
    Full,
    Partial,
}

/// MSB first, one is white. Unused low bits of the last byte are zero.
#[derive(Debug, PartialEq, Eq)]
pub struct Mono {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

impl Mono {
    /// The input is a complete opaque device canvas, including any row padding.
    pub fn from_gray(gray: &Surface) -> Result<Self, Error> {
        let layout = gray.layout();
        if layout.format != Format::Gray8 {
            return Err(Error::ExpectedGray8);
        }
        let width = layout.width as usize;
        let stride = width.div_ceil(8);
        // A validated Gray8 surface is at least as large as this packed frame.
        let len = stride * layout.height as usize;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(len)
            .map_err(|_| Error::Allocation)?;
        bytes.resize(len, 0);

        // Midpoints of the 16 Bayer intervals, anchored at device (0, 0).
        const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        for (y, row) in gray.bytes().chunks_exact(layout.stride).enumerate() {
            let out = &mut bytes[y * stride..][..stride];
            for (x, &value) in row[..width].iter().enumerate() {
                if value >= BAYER[y % 4][x % 4] * 16 + 8 {
                    out[x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        Ok(Self {
            width: layout.width,
            height: layout.height,
            bytes,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn stride(&self) -> usize {
        self.width.div_ceil(8) as usize
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn bounds(&self) -> Rect {
        Rect {
            left: 0,
            top: 0,
            right: self.width,
            bottom: self.height,
        }
    }

    /// Merge all changed bits into one rectangle before panel alignment.
    fn dirty(&self, old: &Self, ax: u32, ay: u32) -> Option<Rect> {
        let mut left = self.width;
        let mut top = self.height;
        let mut right = 0;
        let mut bottom = 0;
        let stride = self.stride();
        for (i, (&new, &prev)) in self.bytes.iter().zip(&old.bytes).enumerate() {
            let diff = new ^ prev;
            if diff == 0 {
                continue;
            }
            let x = (i % stride) as u32 * 8;
            let y = (i / stride) as u32;
            left = left.min(x + diff.leading_zeros());
            right = right.max(x + (8 - diff.trailing_zeros()));
            top = top.min(y);
            bottom = y + 1;
        }
        if bottom == 0 {
            return None;
        }
        Some(Rect {
            left: left / ax * ax,
            top: top / ay * ay,
            right: right.div_ceil(ax).saturating_mul(ax).min(self.width),
            bottom: bottom.div_ceil(ay).saturating_mul(ay).min(self.height),
        })
    }
}

#[derive(Debug)]
#[must_use]
pub enum Refresh<'a, T> {
    Idle,
    Busy,
    NeedsResync,
    /// The confirmed pixels already represent this ticket.
    NoUpdate(T),
    /// Copy from the full canvas at the given device coordinates.
    Submit {
        id: u64,
        waveform: Waveform,
        rect: Rect,
        pixels: &'a Mono,
    },
}

struct Canvas {
    epoch: u64,
    pixels: Mono,
}

struct Target<T> {
    canvas: Canvas,
    ticket: T,
}

struct Flight<T> {
    id: u64,
    waveform: Waveform,
    target: Target<T>,
}

/// One instance per physical panel. T identifies the view's candidate frame.
pub struct Panel<T> {
    align_x: u32,
    align_y: u32,
    partial_limit: u32,
    partial_count: u32,
    confirmed: Option<Canvas>,
    flight: Option<Flight<T>>,
    queued: Option<Target<T>>,
    needs_resync: bool,
}

impl<T> Panel<T> {
    /// A zero partial limit requests full refreshes for every change.
    pub fn new(align_x: u32, align_y: u32, partial_limit: u32) -> Result<Self, Error> {
        if align_x == 0 || align_y == 0 {
            return Err(Error::InvalidAlignment);
        }
        Ok(Self {
            align_x,
            align_y,
            partial_limit,
            partial_count: 0,
            confirmed: None,
            flight: None,
            queued: None,
            needs_resync: false,
        })
    }

    /// Change epoch on navigation, rotation, zoom or calibration changes.
    /// Only the newest waiting frame survives; return any displaced ticket.
    pub fn queue(&mut self, epoch: u64, gray: &Surface, ticket: T) -> Result<Option<T>, Error> {
        let canvas = Canvas {
            epoch,
            pixels: Mono::from_gray(gray)?,
        };
        Ok(self
            .queued
            .replace(Target { canvas, ticket })
            .map(|old| old.ticket))
    }

    /// Compare only against acknowledged output, even if logically superseded.
    pub fn poll(&mut self) -> Result<Refresh<'_, T>, Error> {
        if self.needs_resync {
            return Ok(Refresh::NeedsResync);
        }
        if self.flight.is_some() {
            return Ok(Refresh::Busy);
        }
        let Some(next) = self.queued.as_ref() else {
            return Ok(Refresh::Idle);
        };
        let pixels = &next.canvas.pixels;
        let bounds = pixels.bounds();
        let mut rect = bounds;
        if let Some(old) = &self.confirmed
            && old.epoch == next.canvas.epoch
            && old.pixels.bounds() == bounds
        {
            let Some(dirty) = pixels.dirty(&old.pixels, self.align_x, self.align_y) else {
                return Ok(Refresh::NoUpdate(self.queued.take().unwrap().ticket));
            };
            if self.partial_count < self.partial_limit {
                rect = dirty;
            }
        }
        let waveform = if rect == bounds {
            Waveform::Full
        } else {
            Waveform::Partial
        };
        // A callback from another panel or a destroyed instance must never match.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::IdExhausted)?;
        let flight = self.flight.insert(Flight {
            id,
            waveform,
            target: self.queued.take().unwrap(),
        });
        Ok(Refresh::Submit {
            id,
            waveform,
            rect,
            pixels: &flight.target.canvas.pixels,
        })
    }

    /// Record what was displayed. The caller still checks the returned ticket
    /// against the current view before publishing its geometry or progress.
    pub fn confirm(&mut self, id: u64) -> Option<T> {
        let flight = self.flight.take_if(|f| f.id == id)?;
        self.partial_count = match flight.waveform {
            Waveform::Full => 0,
            Waveform::Partial => self.partial_count + 1,
        };
        self.confirmed = Some(flight.target.canvas);
        Some(flight.target.ticket)
    }

    /// Lost acknowledgements and uncertain panel failures require a host barrier.
    /// Retry the failed target unless a newer one has already superseded it.
    pub fn timeout(&mut self, id: u64) -> bool {
        let Some(flight) = self.flight.take_if(|f| f.id == id) else {
            return false;
        };
        self.queued.get_or_insert(flight.target);
        self.confirmed = None;
        self.needs_resync = true;
        true
    }

    /// Call only after draining or resetting the device so no timed-out work
    /// can still write. The next submission restores the complete canvas.
    pub fn resynchronized(&mut self) {
        self.needs_resync = false;
    }
}
