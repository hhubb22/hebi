//! File-backed reading sessions and a small offline ABI control.

mod reading;
pub use reading::*;

use hebi::raster::{Affine, Format, Layout, Surface};
use std::sync::{Arc, Mutex};

uniffi::setup_scaffolding!();

const URL: &str = "hebi-reader://book/chapter.html";
const HTML: &str = r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<title>Chapter</title>
<style>body{font:16px/24px monospace;margin:0}h1,p{margin:0}</style></head>
<body><main><article><h1>Chapter</h1><p id="source">Read this short line and follow the anchor</p></article></main></body></html>"#;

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
    sequence: u64,
    outstanding: Option<u64>,
}

/// Each WebView gets a distinct object. Closing stops new work; it does
/// not acknowledge a host-held frame on the host's behalf.
#[derive(uniffi::Object, Default)]
pub struct ReaderView(Mutex<State>);

#[uniffi::export]
impl ReaderView {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    pub fn resource(&self, url: String) -> Option<Vec<u8>> {
        let state = self.0.lock().ok()?;
        (!state.closed && url == URL).then(|| HTML.as_bytes().to_vec())
    }

    pub fn anchor(&self) -> Option<Anchor> {
        if self.0.lock().ok()?.closed {
            return None;
        }
        let prefix = HTML
            .split_once(r#"id="source">"#)?
            .1
            .split_once("anchor")?
            .0;
        let start = u32::try_from(prefix.encode_utf16().count()).ok()?;
        Some(Anchor {
            element: "source".into(),
            start,
            end: start + 6,
        })
    }

    /// One in-flight copy. UniFFI transfers owned bytes, never a borrowed slice.
    pub fn frame(&self) -> Option<Frame> {
        let mut state = self.0.lock().ok()?;
        if state.closed || state.outstanding.is_some() {
            return None;
        }
        let layout = Layout {
            width: 2,
            height: 2,
            stride: 8,
            format: Format::Rgba8,
        };
        let mut surface = Surface::new(layout, vec![255; layout.byte_len().ok()?].into()).ok()?;
        surface
            .fill(
                &[[0., 0.], [1., 0.], [1., 2.], [0., 2.]],
                Affine::IDENTITY,
                [0..2, 0..2],
                [10, 20, 30, 255],
            )
            .ok()?;
        state.sequence = state.sequence.checked_add(1)?;
        state.outstanding = Some(state.sequence);
        Some(Frame {
            lease: state.sequence,
            rgba: surface.into_bytes().into_vec(),
            width: layout.width,
            height: layout.height,
            stride: layout.stride as u32,
        })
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
    fn chapter_html_has_semantic_landmarks_and_valid_anchor() {
        let view = ReaderView::new();
        let html = String::from_utf8(view.resource(URL.into()).unwrap()).unwrap();
        assert!(html.contains("<main><article><h1>Chapter</h1>"));
        assert!(html.contains(r#"<p id="source">"#));
        let anchor = view.anchor().unwrap();
        assert_eq!(anchor.element, "source");
        let text = html
            .split_once(r#"id="source">"#)
            .unwrap()
            .1
            .split_once("</p>")
            .unwrap()
            .0;
        let units: Vec<u16> = text.encode_utf16().collect();
        let slice = &units[anchor.start as usize..anchor.end as usize];
        assert_eq!(String::from_utf16(slice).unwrap(), "anchor");
    }
}
