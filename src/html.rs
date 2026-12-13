//! Shared host HTML document shell and BCP 47 language validation.
//!
//! Ensures every host HTML document declares a valid `<html lang="...">`
//! attribute (WCAG 2.2 SC 3.1.1) and a descriptive `<title>` element
//! (WCAG 2.2 SC 2.4.2) with safe attribute and text escaping.

use std::fmt::Write;

/// Default BCP 47 language tag used when publication metadata is absent or invalid.
pub const DEFAULT_LANG: &str = "en";

/// Default document title used when publication metadata is absent or empty.
pub const DEFAULT_TITLE: &str = "Hebi Reader";

const MAX_BCP47_LEN: usize = 128;

const GRANDFATHERED_IRREGULAR: &[&str] = &[
    "en-gb-oed",
    "i-ami",
    "i-bnn",
    "i-default",
    "i-enochian",
    "i-hak",
    "i-klingon",
    "i-lux",
    "i-mingo",
    "i-navajo",
    "i-pwn",
    "i-tao",
    "i-tay",
    "i-tsu",
    "sgn-be-fr",
    "sgn-be-nl",
    "sgn-ch-de",
];

/// Validates whether `tag` conforms to RFC 5646 / BCP 47 language-tag syntax.
///
/// Callers should trim surrounding whitespace before calling this function.
pub fn is_valid_bcp47(tag: &str) -> bool {
    if tag.is_empty() || tag.len() > MAX_BCP47_LEN || !tag.is_ascii() {
        return false;
    }
    if GRANDFATHERED_IRREGULAR
        .iter()
        .any(|g| tag.eq_ignore_ascii_case(g))
    {
        return true;
    }

    let subtags: Vec<&str> = tag.split('-').collect();
    if subtags
        .iter()
        .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return false;
    }

    let mut i = 0;

    // Private-use tag: "x" 1*("-" 1*8alphanum)
    if subtags[0].eq_ignore_ascii_case("x") {
        return subtags.len() >= 2 && subtags[1..].iter().all(|s| (1..=8).contains(&s.len()));
    }

    // Primary language: 2*3ALPHA [extlang] / 4ALPHA / 5*8ALPHA
    let primary = subtags[0];
    if !primary.bytes().all(|b| b.is_ascii_alphabetic()) || !(2..=8).contains(&primary.len()) {
        return false;
    }
    i += 1;

    // Optional extlang (only after 2..=3 letter primary language): up to 3 subtags of 3ALPHA.
    if primary.len() <= 3 {
        let mut extlang_count = 0;
        while i < subtags.len()
            && extlang_count < 3
            && subtags[i].len() == 3
            && subtags[i].bytes().all(|b| b.is_ascii_alphabetic())
        {
            i += 1;
            extlang_count += 1;
        }
    }

    // Optional script: 4ALPHA
    if i < subtags.len()
        && subtags[i].len() == 4
        && subtags[i].bytes().all(|b| b.is_ascii_alphabetic())
    {
        i += 1;
    }

    // Optional region: 2ALPHA / 3DIGIT
    if i < subtags.len()
        && ((subtags[i].len() == 2 && subtags[i].bytes().all(|b| b.is_ascii_alphabetic()))
            || (subtags[i].len() == 3 && subtags[i].bytes().all(|b| b.is_ascii_digit())))
    {
        i += 1;
    }

    // Optional variants: 5*8alphanum / (DIGIT 3alphanum)
    while i < subtags.len() {
        let s = subtags[i];
        let is_variant =
            (5..=8).contains(&s.len()) || (s.len() == 4 && s.as_bytes()[0].is_ascii_digit());
        if is_variant {
            i += 1;
        } else {
            break;
        }
    }

    // Optional extensions: singleton 1*("-" 2*8alphanum)
    let mut seen_singletons = [false; 36];
    while i < subtags.len() && subtags[i].len() == 1 && !subtags[i].eq_ignore_ascii_case("x") {
        let singleton = subtags[i].as_bytes()[0].to_ascii_lowercase();
        let slot = if singleton.is_ascii_digit() {
            (singleton - b'0') as usize
        } else {
            10 + (singleton - b'a') as usize
        };
        if seen_singletons[slot] {
            return false;
        }
        seen_singletons[slot] = true;
        i += 1;
        let start = i;
        while i < subtags.len() && (2..=8).contains(&subtags[i].len()) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }

    // Optional private-use: "x" 1*("-" 1*8alphanum)
    if i < subtags.len() && subtags[i].eq_ignore_ascii_case("x") {
        i += 1;
        let start = i;
        while i < subtags.len() && (1..=8).contains(&subtags[i].len()) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }

    i == subtags.len()
}

/// Appends HTML text content with `&`, `<`, and `>` escaped.
pub fn escape_text(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

/// Appends a double-quoted HTML attribute value with `&`, `<`, `>`, and `"` escaped.
pub fn escape_attr(out: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

/// Shared host HTML document shell specification.
///
/// Emits a complete HTML5 document with a validated `lang` attribute,
/// UTF-8 charset declaration, optional viewport and CSP `<meta>` tags,
/// escaped `<title>`, optional `<style>`, and verbatim `body` markup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostDocument<'a> {
    pub lang: Option<&'a str>,
    pub title: Option<&'a str>,
    pub viewport: Option<&'a str>,
    pub csp: Option<&'a str>,
    pub style: Option<&'a str>,
    pub body: &'a str,
}

impl<'a> HostDocument<'a> {
    /// Returns the trimmed BCP 47 language tag, or [`DEFAULT_LANG`] if absent or invalid.
    pub fn resolved_lang(&self) -> &'a str {
        self.lang
            .map(str::trim)
            .filter(|tag| is_valid_bcp47(tag))
            .unwrap_or(DEFAULT_LANG)
    }

    /// Returns the trimmed document title, or [`DEFAULT_TITLE`] if absent or empty.
    pub fn resolved_title(&self) -> &'a str {
        self.title
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or(DEFAULT_TITLE)
    }

    /// Renders the complete HTML5 document string.
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(256 + self.body.len());
        out.push_str("<!doctype html>\n<html lang=\"");
        escape_attr(&mut out, self.resolved_lang());
        out.push_str("\">\n<head>\n<meta charset=\"utf-8\">\n");
        if let Some(viewport) = self.viewport.map(str::trim).filter(|v| !v.is_empty()) {
            out.push_str("<meta name=\"viewport\" content=\"");
            escape_attr(&mut out, viewport);
            out.push_str("\">\n");
        }
        if let Some(csp) = self.csp.map(str::trim).filter(|v| !v.is_empty()) {
            out.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"");
            escape_attr(&mut out, csp);
            out.push_str("\">\n");
        }
        out.push_str("<title>");
        escape_text(&mut out, self.resolved_title());
        out.push_str("</title>\n");
        if let Some(style) = self.style.filter(|s| !s.is_empty()) {
            let _ = writeln!(out, "<style>{style}</style>");
        }
        out.push_str("</head>\n<body>\n");
        out.push_str(self.body);
        if !self.body.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("</body>\n</html>\n");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_bcp47_tags() {
        for valid in [
            "en",
            "en-US",
            "zh-Hans-CN",
            "zh-Hant-TW",
            "es-419",
            "ja",
            "ar",
            "de-CH-1996",
            "en-u-ca-gregory",
            "x-custom-1",
            "i-default",
        ] {
            assert!(is_valid_bcp47(valid), "expected valid: {valid}");
        }

        for invalid in [
            "",
            " ",
            "e",
            "123",
            "en-",
            "-en",
            "en--US",
            "en_US",
            "en US",
            "en\" onclick=\"x",
            "<script>",
            "en-x",
            "en-t",
            "en-a-bb-a-cc",
            "abcdefghi",
        ] {
            assert!(!is_valid_bcp47(invalid), "expected invalid: {invalid}");
        }
    }

    #[test]
    fn renders_host_document_with_escaped_metadata_and_fallbacks() {
        let doc = HostDocument {
            lang: Some("  zh-Hans-CN  "),
            title: Some("A <Book> & \"More\" </title><script>x</script>"),
            viewport: Some("width=device-width, initial-scale=1"),
            csp: Some("default-src 'none'; style-src 'unsafe-inline'"),
            style: Some("body{margin:0}"),
            body: r#"<p id="source">Read this short line and follow the anchor</p>"#,
        }
        .render();

        assert!(doc.starts_with("<!doctype html>\n<html lang=\"zh-Hans-CN\">\n"));
        assert!(doc.contains("<meta charset=\"utf-8\">\n"));
        assert!(doc.contains(
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n"
        ));
        assert!(doc.contains(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\n"
        ));
        assert!(doc.contains(
            "<title>A &lt;Book&gt; &amp; \"More\" &lt;/title&gt;&lt;script&gt;x&lt;/script&gt;</title>\n"
        ));
        assert!(doc.contains("<style>body{margin:0}</style>\n"));
        assert!(!doc.contains("<script>"));

        let fallback = HostDocument {
            lang: Some("bad\"lang"),
            title: Some("   "),
            body: "<p id='p'>Hello anchor</p>",
            ..Default::default()
        }
        .render();
        assert!(fallback.contains("<html lang=\"en\">\n"));
        assert!(fallback.contains("<title>Hebi Reader</title>\n"));
    }

    #[test]
    fn preserves_utf16_anchor_offsets_in_body() {
        let body = r#"<p id="source">Read this short line and follow the anchor</p>"#;
        let doc = HostDocument {
            lang: Some("en"),
            title: Some("Hebi Reader"),
            body,
            ..Default::default()
        }
        .render();

        let prefix = doc
            .split_once(r#"id="source">"#)
            .unwrap()
            .1
            .split_once("anchor")
            .unwrap()
            .0;
        assert_eq!(prefix.encode_utf16().count(), 36);

        let desktop_body = "<p id='p'>Hello 🐍 target</p>";
        let desktop_doc = HostDocument {
            lang: Some("en"),
            title: Some("Hebi Desktop"),
            body: desktop_body,
            ..Default::default()
        }
        .render();
        let desktop_prefix = desktop_doc
            .split_once("<p id='p'>")
            .unwrap()
            .1
            .split_once("target")
            .unwrap()
            .0;
        // "Hello " (6) + 🐍 (2 UTF-16 code units) + " " (1) = 9
        assert_eq!(desktop_prefix.encode_utf16().count(), 9);
    }
}
