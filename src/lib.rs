//! Hebi's cross-platform reader core.

pub mod access;
pub mod compat;
pub mod eink;
pub mod epub;
mod font;
pub mod locator;
pub mod navigation;
pub mod pdf;
pub mod raster;
pub mod session;
pub mod sidecar;
pub mod source;

/// Shared responsive viewport and typography stylesheet consumed by all reader hosts.
pub const READER_BASE_CSS: &str = include_str!("../assets/reader-base.css");

#[cfg(test)]
mod reader_base_css_tests {
    use super::READER_BASE_CSS;

    #[test]
    fn shared_stylesheet_enforces_reflow_and_relative_typography() {
        assert!(READER_BASE_CSS.contains("box-sizing: border-box"));
        assert!(READER_BASE_CSS.contains("width: 100%"));
        assert!(READER_BASE_CSS.contains("max-width: 100%"));
        assert!(READER_BASE_CSS.contains("overflow-wrap: anywhere"));
        assert!(READER_BASE_CSS.contains("font-size: var(--hebi-font-size, 1rem)"));
        assert!(READER_BASE_CSS.contains("line-height: var(--hebi-line-height, 1.5)"));
        assert!(
            !READER_BASE_CSS.contains("px"),
            "shared base stylesheet must not hardcode fixed pixel units"
        );
    }
}
