//! Rebuild a small CSS grammar. Only the URL writer can emit functions;
//! strings, escapes and at-rules cannot introduce additional loads.

use super::{Build, Kind, Result};
use std::fmt::Write;

fn plain(c: char) -> bool {
    c.is_alphanumeric() || c.is_ascii_whitespace() || "-_.,#".contains(c)
}

fn property(name: &str) -> bool {
    matches!(
        name,
        "writing-mode"
            | "text-orientation"
            | "text-combine-upright"
            | "-epub-writing-mode"
            | "-epub-text-orientation"
            | "-epub-text-combine"
            | "-webkit-writing-mode"
            | "direction"
            | "unicode-bidi"
            | "ruby-position"
            | "line-break"
            | "word-break"
            | "overflow-wrap"
            | "white-space"
            | "hyphens"
            | "letter-spacing"
            | "word-spacing"
            | "text-align"
            | "text-indent"
            | "text-decoration"
            | "text-transform"
            | "vertical-align"
            | "font"
            | "font-size"
            | "font-family"
            | "font-weight"
            | "font-style"
            | "font-stretch"
            | "font-variant"
            | "font-feature-settings"
            | "line-height"
            | "color"
            | "background-color"
            | "background"
            | "background-size"
            | "background-repeat"
            | "background-position"
            | "margin"
            | "margin-left"
            | "margin-right"
            | "margin-top"
            | "margin-bottom"
            | "padding"
            | "padding-left"
            | "padding-right"
            | "padding-top"
            | "padding-bottom"
            | "width"
            | "height"
            | "min-width"
            | "min-height"
            | "max-width"
            | "max-height"
            | "display"
            | "position"
            | "overflow"
            | "top"
            | "right"
            | "bottom"
            | "left"
            | "z-index"
            | "float"
            | "clear"
            | "border"
            | "border-color"
            | "border-width"
            | "border-style"
            | "break-before"
            | "break-after"
            | "break-inside"
            | "page-break-before"
            | "page-break-after"
            | "page-break-inside"
            | "orphans"
            | "widows"
            | "list-style-type"
    )
}

fn literal(value: &str) -> bool {
    let mut quote = None;
    for c in value.chars() {
        match c {
            '\'' | '"' if quote == Some(c) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(c),
            _ if plain(c) || "%!/+".contains(c) => (),
            _ => return false,
        }
    }
    quote.is_none() && !value.is_empty()
}

fn unquote(text: &str) -> Option<&str> {
    let text = text.trim();
    match text.chars().next()? {
        q @ ('\'' | '"') => text[1..].strip_suffix(q),
        _ => Some(text),
    }
}

fn url(value: &str, font: bool) -> Option<&str> {
    let (function, rest) = value.split_once('(')?;
    if !function.eq_ignore_ascii_case("url") {
        return None;
    }
    let (path, suffix) = rest.split_once(')')?;
    let suffix = suffix.trim();
    if !suffix.is_empty() {
        let format = unquote(suffix.strip_prefix("format(")?.strip_suffix(')')?)?;
        if !font || !matches!(format, "opentype" | "truetype" | "woff" | "woff2") {
            return None;
        }
    }
    let path = unquote(path)?;
    (!path.contains(['\'', '"', '\\', '('])).then_some(path)
}

impl Build<'_> {
    pub(super) fn declarations(&mut self, base: &str, text: &str, face: bool) -> Result<String> {
        let mut out = String::new();
        for part in text.split(';') {
            let Some((name, value)) = part.split_once(':') else {
                self.omitted.css |= !part.trim().is_empty();
                continue;
            };
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            if property(&name) && literal(value) {
                write!(out, "{name}: {value};").unwrap();
                continue;
            }
            let kind = match name.as_str() {
                "src" if face => Kind::Font,
                "background" | "background-image" | "list-style-image" if !face => {
                    self.omitted.image = true;
                    Kind::Image
                }
                _ => {
                    self.omitted.css = true;
                    continue;
                }
            };
            if let Some(path) = url(value, face)
                && let Some(id) = self.asset(base, path, kind)?
            {
                // The fallback's format need not match the primary font hint.
                write!(out, "{name}: url('{id}');").unwrap();
            } else {
                self.omitted.css = true;
            }
        }
        Ok(out)
    }

    pub(super) fn sheet(&mut self, base: &str, css: &str) -> Result<String> {
        let mut clean = String::new();
        let mut rest = css.trim_start_matches('\u{feff}');
        while let Some((before, comment)) = rest.split_once("/*") {
            clean.push_str(before);
            clean.push(' ');
            rest = comment.split_once("*/").map_or("", |(_, tail)| tail);
        }
        clean.push_str(rest);
        let mut out = String::new();
        let mut nested = 0;
        for block in clean.split_terminator('}') {
            // Ignore an entire nested group rather than promoting its later
            // rules (for example print-only rules) to the top level.
            let opens = block.matches('{').count();
            if nested != 0 || opens != 1 {
                self.omitted.css |= !block.trim().is_empty();
                nested = (nested + opens).saturating_sub(1);
                continue;
            }
            let Some((prefix, body)) = block.split_once('{') else {
                continue;
            };
            let selector = prefix.rsplit(';').next().unwrap().trim();
            self.omitted.css |= prefix.contains(';');
            let face = selector.eq_ignore_ascii_case("@font-face");
            if selector.is_empty()
                || (!face && !selector.chars().all(|c| plain(c) || "*+>~:".contains(c)))
            {
                self.omitted.css = true;
                continue;
            }
            let rules = self.declarations(base, body, face)?;
            if !rules.is_empty() {
                writeln!(out, "{selector} {{{rules}}}").unwrap();
            }
        }
        Ok(out)
    }
}
