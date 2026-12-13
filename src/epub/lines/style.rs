//! Consume the small, already sanitized grammar from chapter::css. Never
//! resolve a package path here: even a stylesheet must use a mount URL.

use super::{
    publication::{HTML, child},
    shape::Fonts,
    *,
};
use roxmltree::{Document, Node};

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Orientation {
    #[default]
    Mixed,
    Upright,
    Sideways,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Variant {
    pub bold: bool,
    pub italic: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Style<'d> {
    pub mode: WritingMode,
    pub orientation: Orientation,
    pub variant: Variant,
    pub family: &'d str,
    pub size: f64,
    pub color: [u8; 4],
    block: bool,
    hidden: bool,
    background: Option<[u8; 4]>,
    absolute: bool,
    offset: Point,
    unsupported: bool,
}

pub(super) struct Unit<'a, 'd> {
    pub source: Range<Position<'a>>,
    pub byte: usize,
    pub style: Style<'d>,
}

#[derive(Default)]
pub(super) struct Block<'a, 'd> {
    pub mode: WritingMode,
    pub origin: Option<Point>,
    pub text: String,
    pub units: Vec<Unit<'a, 'd>>,
}

fn declarations(css: &str) -> impl Iterator<Item = (&str, &str)> {
    css.split(';').filter_map(|part| {
        let (k, v) = part.split_once(':')?;
        Some((k.trim(), v.trim()))
    })
}

pub(super) fn unquote(v: &str) -> &str {
    v.trim().trim_matches(['\'', '"'])
}

fn color(value: &str) -> Option<[u8; 4]> {
    match value {
        "black" => return Some([0, 0, 0, 255]),
        "white" => return Some([255; 4]),
        "red" => return Some([255, 0, 0, 255]),
        "green" => return Some([0, 128, 0, 255]),
        "blue" => return Some([0, 0, 255, 255]),
        "palegreen" => return Some([152, 251, 152, 255]),
        "lightpink" => return Some([255, 182, 193, 255]),
        _ => (),
    }
    let s = value.strip_prefix('#')?;
    let n = u32::from_str_radix(s, 16).ok()?;
    let [_, r, g, b] = n.to_be_bytes();
    match s.len() {
        3 => Some([g * 17, (b >> 4) * 17, (b & 15) * 17, 255]),
        6 => Some([r, g, b, 255]),
        _ => None,
    }
}

impl<'d> Style<'d> {
    fn apply(&mut self, name: &str, value: &'d str, parent_size: f64) -> Result<()> {
        let name = name
            .strip_prefix("-epub-")
            .or_else(|| name.strip_prefix("-webkit-"))
            .unwrap_or(name);
        if name == "font-family" {
            if value.len() > 256 || value.split(',').count() > 8 {
                return Err(Error::LimitExceeded);
            }
            self.family = value;
            return Ok(());
        }
        match (name, value.to_ascii_lowercase().as_str()) {
            ("writing-mode", "horizontal-tb") => self.mode = WritingMode::HorizontalTb,
            ("writing-mode", "vertical-rl") => self.mode = WritingMode::VerticalRl,
            ("writing-mode", "vertical-lr") => self.mode = WritingMode::VerticalLr,
            ("text-orientation", "mixed") => self.orientation = Orientation::Mixed,
            ("text-orientation", "upright") => self.orientation = Orientation::Upright,
            ("text-orientation", "sideways" | "sideways-right") => {
                self.orientation = Orientation::Sideways
            }
            ("display", "none") => self.hidden = true,
            ("display", v @ ("block" | "inline")) => {
                self.hidden = false;
                self.block = v == "block";
            }
            ("font-weight", "bold" | "600" | "700" | "800" | "900") => self.variant.bold = true,
            ("font-weight", "normal" | "400") => self.variant.bold = false,
            ("font-style", "italic" | "oblique") => self.variant.italic = true,
            ("font-style", "normal") => self.variant.italic = false,
            ("font-size", v) => {
                for (unit, factor) in [("px", 1.), ("em", parent_size), ("%", parent_size / 100.)] {
                    if let Some(n) = v.strip_suffix(unit).and_then(|s| s.parse::<f64>().ok())
                        && n > 0.
                    {
                        self.size = n * factor;
                        return Ok(());
                    }
                }
                self.unsupported = true;
            }
            ("color" | "background-color", v) => match color(v) {
                Some(c) if name == "color" => self.color = c,
                Some(c) => self.background = Some(c),
                None => self.unsupported = true,
            },
            ("position", "absolute") => self.absolute = true,
            ("top" | "left", v) => {
                let px = v.strip_suffix("px").or_else(|| (v == "0").then_some(v));
                if let Some(n) = px
                    .and_then(|n| n.parse::<f64>().ok())
                    .filter(|n| n.abs() <= 1e6)
                {
                    self.offset[usize::from(name == "top")] = n;
                } else {
                    self.unsupported = true;
                }
            }
            ("margin" | "padding", "0" | "0px") => (),
            _ => self.unsupported = true,
        }
        Ok(())
    }
}

struct Rule<'d> {
    selector: &'d str,
    body: &'d str,
}

impl Rule<'_> {
    fn matches(&self, node: Node<'_, '_>) -> bool {
        let mut rest = self.selector;
        let tag = &rest[..rest.find(['.', '#']).unwrap_or(rest.len())];
        if !matches!(tag, "" | "*") && tag != node.tag_name().name() {
            return false;
        }
        rest = &rest[tag.len()..];
        while !rest.is_empty() {
            let class = rest.starts_with('.');
            rest = &rest[1..];
            let key = &rest[..rest.find(['.', '#']).unwrap_or(rest.len())];
            let found = if class {
                node.attribute("class")
                    .is_some_and(|v| v.split_ascii_whitespace().any(|c| c == key))
            } else {
                node.attribute("id") == Some(key)
            };
            if !found {
                return false;
            }
            rest = &rest[key.len()..];
        }
        true
    }
}

fn compute<'d>(
    node: Node<'d, '_>,
    parent: Style<'d>,
    rules: &[Rule<'d>],
    work: &mut usize,
) -> Result<Style<'d>> {
    let tag = node.tag_name().name();
    let mut style = parent;
    style.background = None;
    style.absolute = false;
    style.offset = [0.; 2];
    style.block = matches!(
        tag,
        "body"
            | "article"
            | "aside"
            | "section"
            | "main"
            | "nav"
            | "header"
            | "footer"
            | "figure"
            | "figcaption"
            | "address"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "div"
            | "p"
            | "pre"
            | "blockquote"
            | "hr"
            | "br"
            | "ol"
            | "ul"
            | "li"
            | "dl"
            | "dt"
            | "dd"
            | "table"
            | "caption"
            | "tr"
            | "th"
            | "td"
    );
    style.variant.bold |= matches!(tag, "b" | "strong");
    style.variant.italic |= matches!(tag, "i" | "em");
    let class_len = node.attribute("class").map_or(0, str::len);
    let mut matched = Vec::new();
    for rule in rules {
        charge(
            work,
            rule.selector.len() + rule.selector.matches('.').count() * class_len,
        )?;
        if rule.matches(node) {
            matched.push(rule.body);
        }
    }
    matched.extend(node.attribute("style"));
    for important in [false, true] {
        for &css in &matched {
            charge(work, css.len())?;
            for (key, value) in declarations(css) {
                let (v, priority) = value.split_once('!').unwrap_or((value, ""));
                if priority.trim().eq_ignore_ascii_case("important") == important {
                    style.apply(key, v.trim(), parent.size)?;
                }
            }
        }
    }
    style.hidden |= parent.hidden;
    style.block |= style.mode != parent.mode;
    if !(1.0..=1024.).contains(&style.size) {
        return Err(Error::LimitExceeded);
    }
    Ok(style)
}

pub(super) fn extract<'a: 'd + 'f, 'd, 'f>(
    chapter: &'a Chapter,
    doc: &'d Document<'_>,
    size: f64,
    fonts: &mut Fonts<'a, 'f>,
    limits: &mut Limits,
    page: &mut PageSettings<'_>,
    cancel: &Cancellation,
) -> Result<Vec<Block<'a, 'd>>> {
    let root = doc.root_element();
    let head = child(root, HTML, "head").map_err(|_| Error::InvalidChapter)?;
    let body = child(root, HTML, "body").map_err(|_| Error::InvalidChapter)?;
    let initial = Style {
        size,
        family: "",
        color: [0, 0, 0, 255],
        mode: WritingMode::HorizontalTb,
        orientation: Orientation::Mixed,
        variant: Variant::default(),
        hidden: false,
        block: false,
        background: None,
        absolute: false,
        offset: [0.; 2],
        unsupported: false,
    };
    let mut rules = Vec::new();
    let mut css_bytes = 256 << 10;
    for node in head.children() {
        check(cancel)?;
        let css = match node.tag_name().name() {
            "style" => node.text().unwrap_or_default(),
            "link" => {
                let Some(asset) = node.attribute("href").and_then(|s| chapter.assets.get(s)) else {
                    continue;
                };
                if asset.media_type != "text/css" {
                    continue;
                }
                std::str::from_utf8(&asset.bytes).map_err(|_| Error::InvalidChapter)?
            }
            _ => continue,
        };
        charge(&mut css_bytes, css.len())?;
        for part in css.split_terminator('}') {
            let Some((selector, body)) = part.split_once('{') else {
                continue;
            };
            if selector.trim().eq_ignore_ascii_case("@font-face") {
                let mut face = initial;
                let mut src = None;
                for (key, value) in declarations(body) {
                    if key == "src" {
                        src = value
                            .strip_prefix("url(")
                            .and_then(|v| v.strip_suffix(')'))
                            .and_then(|v| chapter.assets.get(unquote(v)));
                    } else {
                        face.apply(key, value, size)?;
                    }
                }
                fonts.register(unquote(face.family), face.variant, src)?;
                page.unsupported_css |= face.unsupported;
            } else {
                for selector in selector.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if rules.len() >= 4096 || selector.len() > 256 {
                        return Err(Error::LimitExceeded);
                    }
                    if selector.contains(['+', '>', '~', ':'])
                        || selector.contains(char::is_whitespace)
                    {
                        page.unsupported_css = true;
                        continue;
                    }
                    rules.push(Rule { selector, body });
                }
            }
        }
    }
    rules.sort_by_key(|r| {
        (
            r.selector.matches('#').count(),
            r.selector.matches('.').count(),
            !r.selector.starts_with(['*', '.', '#']),
        )
    });
    let mut work = 8 << 20;
    let root_style = compute(root, initial, &rules, &mut work)?;
    page.background = root_style.background;
    let mut stack = vec![(root, root_style)];
    let mut texts = chapter.texts.iter();
    let mut blocks = Vec::new();
    let mut block = Block::default();
    for n in body.descendants() {
        check(cancel)?;
        let parent = loop {
            let &(element, style) = stack.last().ok_or(Error::InvalidChapter)?;
            if Some(element) == n.parent() {
                break style;
            }
            if !style.hidden && style.block && !block.text.is_empty() {
                blocks.push(std::mem::take(&mut block));
            }
            stack.pop();
        };
        if n.is_element() {
            let mut style = compute(n, parent, &rules, &mut work)?;
            if let Some(mode) = page.mode {
                style.mode = mode;
            }
            page.unsupported_css |= style.unsupported
                || (style.absolute && (!style.block || !page.fixed))
                || (style.background.is_some() && n != body);
            if n == body {
                page.background = style.background.or(page.background);
            }
            if !style.hidden && style.block && !block.text.is_empty() {
                blocks.push(std::mem::take(&mut block));
            }
            stack.push((n, style));
        } else if n.is_text() {
            let text = texts
                .next()
                .filter(|t| Some(t.text.as_str()) == n.text())
                .ok_or(Error::InvalidChapter)?;
            charge(&mut limits.characters, text.text.chars().count())?;
            if parent.hidden {
                continue;
            }
            if page.fixed && block.text.is_empty() {
                block.origin = stack
                    .iter()
                    .rev()
                    .find_map(|(_, style)| (style.absolute && style.block).then_some(style.offset));
            }
            let mut pos = Position {
                path: &text.path,
                utf16: 0,
            };
            for mut c in text.text.chars() {
                let start = pos;
                pos.utf16 += c.len_utf16() as u32;
                if matches!(c, '\n' | '\r' | '\t' | ' ') {
                    if block.text.is_empty() {
                        continue;
                    }
                    if block.text.ends_with(' ') {
                        block.units.last_mut().unwrap().source.end = pos;
                        continue;
                    }
                    c = ' ';
                }
                block.mode = parent.mode;
                block.units.push(Unit {
                    source: start..pos,
                    byte: block.text.len(),
                    style: parent,
                });
                block.text.push(c);
            }
        }
    }
    if texts.next().is_some() {
        return Err(Error::InvalidChapter);
    }
    if !block.text.is_empty() {
        blocks.push(block);
    }
    Ok(blocks)
}
