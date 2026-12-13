//! File-backed reading sessions and a small offline ABI control.

mod reading;
pub use reading::*;

use hebi::{
    html::HostDocument,
    raster::{Affine, Format, Layout, Surface},
};
use std::sync::{Arc, Mutex};

uniffi::setup_scaffolding!();

// Only instrument the test host. The default library uses its normal allocator.
#[cfg(feature = "simulator-metrics")]
#[allow(dead_code)]
#[path = "../../../tests/eink_replay/meter.rs"]
mod meter;

/// Peak requested Rust heap bytes since the last reset in the serial simulator suite.
#[cfg(feature = "simulator-metrics")]
#[uniffi::export]
pub fn simulator_heap(reset: bool) -> u64 {
    if reset {
        meter::reset();
    }
    meter::peaks().0 as u64
}

const URL: &str = "hebi-reader://book/chapter.html";

fn html() -> String {
    HostDocument {
        lang: Some("en"),
        title: Some("Hebi Reader"),
        viewport: Some("width=device-width, initial-scale=1"),
        csp: Some("default-src 'none'; style-src 'unsafe-inline'"),
        style: Some("body{font:16px/24px monospace;margin:0}p{margin:0}"),
        body: r#"<p id="source">Read this short line and follow the anchor</p>"#,
    }
    .render()
}

#[derive(uniffi::Record)]
pub struct Anchor {
    pub element: String,
    pub start: u32,
    pub end: u32,
}

#[derive(uniffi::Record)]
pub struct Frame {
    pub lease: u64,
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

#[derive(Default)]
struct State {
    closed: bool,
    rendering: bool,
    sequence: u64,
    outstanding: Option<u64>,
}

struct RenderGuard<'a>(Option<&'a Mutex<State>>);

impl RenderGuard<'_> {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for RenderGuard<'_> {
    fn drop(&mut self) {
        if let Some(lock) = self.0
            && let Ok(mut state) = lock.lock()
        {
            state.rendering = false;
        }
    }
}

fn render_surface(width: u32, height: u32) -> Option<(Layout, Vec<u8>)> {
    let stride = (width as usize).checked_mul(4)?;
    let layout = Layout {
        width,
        height,
        stride,
        format: Format::Rgba8,
    };
    let byte_len = layout.byte_len().ok()?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(byte_len).ok()?;
    bytes.resize(byte_len, 255);
    let mut surface = Surface::new(layout, bytes.into_boxed_slice()).ok()?;
    surface
        .fill(
            &[
                [0., 0.],
                [f64::from(width) * 0.5, 0.],
                [f64::from(width) * 0.5, f64::from(height)],
                [0., f64::from(height)],
            ],
            Affine::IDENTITY,
            [0..width, 0..height],
            [10, 20, 30, 255],
        )
        .ok()?;
    Some((layout, surface.into_bytes().into_vec()))
}

/// Each WebView gets a distinct object. Closing stops new work; it does
/// not acknowledge a host-held frame on the host's behalf.
#[derive(uniffi::Object, Default)]
pub struct ReaderView(Mutex<State>);

impl ReaderView {
    fn frame_with<F>(&self, render: F) -> Option<Frame>
    where
        F: FnOnce() -> Option<(Layout, Vec<u8>)>,
    {
        {
            let mut state = self.0.lock().ok()?;
            if state.closed || state.outstanding.is_some() || state.rendering {
                return None;
            }
            state.rendering = true;
        }
        let mut guard = RenderGuard(Some(&self.0));
        let (layout, rgba) = render()?;
        let mut state = self.0.lock().ok()?;
        state.rendering = false;
        guard.disarm();
        if state.closed || state.outstanding.is_some() {
            return None;
        }
        let stride = u32::try_from(layout.stride).ok()?;
        let lease = state.sequence.checked_add(1)?;
        state.sequence = lease;
        state.outstanding = Some(lease);
        drop(state);
        Some(Frame {
            lease,
            rgba,
            width: layout.width,
            height: layout.height,
            stride,
        })
    }
}

#[uniffi::export]
impl ReaderView {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    pub fn resource(&self, url: String) -> Option<Vec<u8>> {
        let state = self.0.lock().ok()?;
        (!state.closed && url == URL).then(|| html().into_bytes())
    }

    pub fn anchor(&self) -> Option<Anchor> {
        if self.0.lock().ok()?.closed {
            return None;
        }
        let doc = html();
        let prefix = doc.split_once(r#"id="source">"#)?.1.split_once("anchor")?.0;
        let start = u32::try_from(prefix.encode_utf16().count()).ok()?;
        Some(Anchor {
            element: "source".into(),
            start,
            end: start + 6,
        })
    }

    /// One in-flight copy. UniFFI transfers owned bytes, never a borrowed slice.
    pub fn frame(&self) -> Option<Frame> {
        self.frame_with(|| render_surface(2, 2))
    }

    pub fn release_frame(&self, lease: u64) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        if state.outstanding != Some(lease) {
            return false;
        }
        state.outstanding = None;
        true
    }

    pub fn close(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.closed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        sync::Barrier,
        sync::mpsc,
        thread,
    };

    #[test]
    fn late_release_cannot_free_a_new_frame() {
        let view = ReaderView::new();
        let f = view.frame().unwrap();
        assert!(view.frame().is_none());
        assert!(view.release_frame(f.lease));
        let current = view.frame().unwrap();
        assert!(!view.release_frame(f.lease));
        assert!(view.frame().is_none());
        view.close();
        view.close();
        assert!(view.frame().is_none());
        assert!(view.resource(URL.into()).is_none());
        assert!(view.release_frame(current.lease));
        assert!(!view.release_frame(current.lease));
    }

    #[test]
    fn resource_uses_accessible_host_shell_and_preserves_anchor_offsets() {
        let view = ReaderView::new();
        let bytes = view.resource(URL.into()).unwrap();
        let doc = std::str::from_utf8(&bytes).unwrap();
        assert!(doc.starts_with("<!doctype html>\n<html lang=\"en\">\n"));
        assert!(doc.contains("<title>Hebi Reader</title>"));
        assert!(doc.contains("default-src 'none'; style-src 'unsafe-inline'"));
        assert!(doc.contains("width=device-width, initial-scale=1"));

        let anchor = view.anchor().unwrap();
        assert_eq!(anchor.element, "source");
        assert_eq!(anchor.start, 36);
        assert_eq!(anchor.end, 42);
        let text = doc
            .split_once(r#"id="source">"#)
            .unwrap()
            .1
            .split_once("</p>")
            .unwrap()
            .0;
        let units: Vec<u16> = text.encode_utf16().collect();
        let slice = String::from_utf16(&units[anchor.start as usize..anchor.end as usize]).unwrap();
        assert_eq!(slice, "anchor");
    }

    #[test]
    fn concurrent_calls_complete_while_rendering_pauses() {
        let view = ReaderView::new();
        let entered = Arc::new(Barrier::new(2));
        let resume = Arc::new(Barrier::new(2));

        let render_view = Arc::clone(&view);
        let render_entered = Arc::clone(&entered);
        let render_resume = Arc::clone(&resume);
        let worker = thread::spawn(move || {
            render_view.frame_with(|| {
                render_entered.wait();
                render_resume.wait();
                render_surface(2, 2)
            })
        });

        entered.wait();
        assert!(view.anchor().is_some());
        assert!(view.resource(URL.into()).is_some());
        assert!(!view.release_frame(1));
        assert!(view.frame().is_none());
        resume.wait();

        let frame = worker.join().unwrap().unwrap();
        assert_eq!(frame.lease, 1);
        assert_eq!((frame.width, frame.height, frame.stride), (2, 2, 8));
        assert_eq!(frame.rgba, [10, 20, 30, 255, 255, 255, 255, 255].repeat(2));
        assert!(view.release_frame(frame.lease));
    }

    #[test]
    fn close_during_render_drops_frame_without_advancing_sequence() {
        let view = ReaderView::new();
        let entered = Arc::new(Barrier::new(2));
        let resume = Arc::new(Barrier::new(2));

        let render_view = Arc::clone(&view);
        let render_entered = Arc::clone(&entered);
        let render_resume = Arc::clone(&resume);
        let worker = thread::spawn(move || {
            render_view.frame_with(|| {
                render_entered.wait();
                render_resume.wait();
                render_surface(2, 2)
            })
        });

        entered.wait();
        view.close();
        resume.wait();

        assert!(worker.join().unwrap().is_none());
        let state = view.0.lock().unwrap();
        assert!(state.closed);
        assert!(!state.rendering);
        assert_eq!(state.sequence, 0);
        assert_eq!(state.outstanding, None);
    }

    #[test]
    fn render_error_and_panic_clear_rendering_flag() {
        let view = ReaderView::new();

        assert!(view.frame_with(|| None).is_none());
        assert!(!view.0.lock().unwrap().rendering);
        let first = view.frame().unwrap();
        assert_eq!(first.lease, 1);
        assert!(view.release_frame(first.lease));

        let panicked = catch_unwind(AssertUnwindSafe(|| {
            let _ = view.frame_with(|| panic!("simulated raster panic"));
        }));
        assert!(panicked.is_err());
        assert!(!view.0.lock().unwrap().rendering);

        let second = view.frame().unwrap();
        assert_eq!(second.lease, 2);
        assert!(view.release_frame(second.lease));
    }

    #[test]
    fn close_before_large_frame_commit_discards_completed_raster() {
        let view = ReaderView::new();
        let (ready, rasterized) = mpsc::sync_channel(0);
        let (resume, commit) = mpsc::sync_channel(0);
        let render_view = Arc::clone(&view);
        let worker = thread::spawn(move || {
            render_view.frame_with(|| {
                let surface = render_surface(1440, 1920).expect("large raster");
                // Hold the completed raster until the host has closed the view.
                ready.send(()).unwrap();
                commit.recv().unwrap();
                Some(surface)
            })
        });

        rasterized.recv().unwrap();
        assert!(view.0.try_lock().unwrap().rendering);
        assert!(view.anchor().is_some());
        view.close();
        resume.send(()).unwrap();
        assert!(worker.join().unwrap().is_none());
        assert!(view.anchor().is_none());
        assert!(!view.release_frame(1));
    }
}
