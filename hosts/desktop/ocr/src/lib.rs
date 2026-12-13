//! Single-slot, host-side OCR for trusted local installs on Ubuntu x86-64.
//! Use `DesktopOcr::recognize` with a live lease, not raw `submit`.

use futures_channel::oneshot;
use hebi::access::{AccessError, AccessLease, GrayPage, OcrInput, OfflineOcr, Protected, Region};
use hebi::locator::Identity;
use hebi::raster::Affine;
use hebi::session::Session;
use hebi::source::Cancellation;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::task::{Context, Poll};

mod engine;
pub mod pdf;
mod tsv;

/// Immutable host metadata for exactly one (page, raster) pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Raster {
    pub identity: Identity,
    pub page: u64,
    pub raster: u64,
    pub dpi: u16,
    pub page_to_pixels: Affine,
}

pub struct Word {
    pub text: String,
    /// One-based block, paragraph, line and word numbers, in engine order.
    pub order: [u32; 4],
    /// Full raster coordinates, not crop-relative coordinates.
    pub region: Region,
    /// Tesseract's word confidence, in [0, 100].
    pub confidence: f32,
}

pub struct Recognition {
    pub raster: Raster,
    pub crop: Region,
    /// SHA-256 over the tightly packed crop only, excluding the PGM header.
    pub pixels_sha256: [u8; 32],
    pub engine: &'static str,
    pub language: &'static str,
    pub model_sha256: &'static str,
    pub words: Vec<Word>,
}

#[derive(Default)]
struct Work {
    cancel: Cancellation,
    running: AtomicBool,
}

type Answer = Result<Recognition, AccessError>;

pub struct Job {
    work: Arc<Work>,
    result: oneshot::Receiver<Answer>,
    finished: bool,
}

impl Future for Job {
    type Output = Answer;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Answer> {
        let result = std::task::ready!(Pin::new(&mut self.result).poll(cx));
        self.finished = true;
        // A page turn can overtake an already posted completion.
        if self.work.cancel.check().is_err() {
            return Poll::Ready(Err(AccessError::Stale));
        }
        Poll::Ready(result.unwrap_or(Err(AccessError::MissingHostSupport)))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // A completed PDF job hands the same cancellation token to commit.
        if !self.finished {
            self.work.cancel.cancel();
        }
    }
}

/// Keep one instance per scheduling queue. There is no backlog of crops.
pub struct DesktopOcr {
    root: PathBuf,
    max_pixels: usize,
    foreground: bool,
    active: Weak<Work>,
    crop: Weak<OcrInput>,
    /// Replace only with metadata for a new immutable page raster.
    pub raster: Raster,
}

impl DesktopOcr {
    pub fn new(root: PathBuf, raster: Raster, max_pixels: usize) -> Self {
        Self {
            root,
            raster,
            max_pixels,
            foreground: false,
            active: Weak::new(),
            crop: Weak::new(),
        }
    }

    /// Cancel on navigation, revocation or close, without blocking the caller.
    pub fn cancel(&self) {
        if let Some(work) = self.active.upgrade() {
            work.cancel.cancel();
        }
    }

    /// Foreground work preempts OCR. Retry with a fresh lease check when idle.
    pub fn set_foreground(&mut self, busy: bool) {
        self.foreground = busy;
        if busy {
            self.cancel();
        }
    }

    /// True after submitting the last pixel and until the process is reaped.
    pub fn running(&self) -> bool {
        self.active
            .upgrade()
            .is_some_and(|w| w.running.load(Ordering::Relaxed))
    }

    /// The worker, future or a pending PDF commit still owns the slot.
    pub fn occupied(&self) -> bool {
        self.active.strong_count() != 0
    }

    /// Live Gray8 input bytes, excluding the host page and child process.
    pub fn crop_bytes(&self) -> usize {
        self.crop.upgrade().map_or(0, |input| input.pixels.len())
    }

    fn admit(&self, region: Region) -> Result<(), AccessError> {
        if self.foreground {
            return Err(AccessError::Stale);
        }
        let [a, b, c, d, _, _] = self.raster.page_to_pixels.0;
        let determinant = a * d - b * c;
        if (region.page, region.raster) != (self.raster.page, self.raster.raster)
            || !(70..=2400).contains(&self.raster.dpi)
            || determinant == 0.0
            || !determinant.is_finite()
            || !self.raster.page_to_pixels.0.iter().all(|n| n.is_finite())
            || region.width == 0
            || region.height == 0
            || region.x.checked_add(region.width).is_none()
            || region.y.checked_add(region.height).is_none()
        {
            return Err(AccessError::InvalidRegion);
        }
        if self.occupied()
            || region.width.max(region.height) > 32767
            || region.width * region.height > self.max_pixels.min(4 << 20)
        {
            return Err(AccessError::OverBudget);
        }
        Ok(())
    }

    /// Reject before the core allocates the crop. Deliver only via the lease at
    /// the actual commit point on the session queue, never in the worker.
    pub fn recognize(
        &mut self,
        lease: &AccessLease,
        session: &Session,
        now: u64,
        page: &Protected<GrayPage>,
        region: Region,
    ) -> Result<
        impl Future<Output = Result<Protected<Recognition>, AccessError>> + use<>,
        AccessError,
    > {
        self.admit(region)?;
        lease.recognize(session, now, page, region, self)
    }
}

impl OfflineOcr for DesktopOcr {
    type Output = Recognition;
    type Job = Job;

    fn submit(&mut self, input: OcrInput) -> Job {
        let (send, result) = oneshot::channel();
        let work = Arc::new(Work::default());
        let job = Job {
            work: work.clone(),
            result,
            finished: false,
        };
        if let Err(error) = self.admit(input.region) {
            let _ = send.send(Err(error));
        } else if input.pixels.len() != input.region.width * input.region.height {
            let _ = send.send(Err(AccessError::InvalidRegion));
        } else {
            self.active = Arc::downgrade(&work);
            let input = Arc::new(input);
            self.crop = Arc::downgrade(&input);
            let root = self.root.clone();
            let raster = self.raster.clone();
            // A failed spawn closes the channel and resolves to MissingHostSupport.
            let _ = std::thread::Builder::new().spawn(move || {
                let answer = engine::run(&root, raster, &input, &work);
                drop(input);
                drop(work);
                let _ = send.send(answer);
            });
        }
        job
    }
}
