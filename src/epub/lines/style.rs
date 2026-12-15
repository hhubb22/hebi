//! Consume the small, already sanitized grammar from chapter::css. Never
//! resolve a package path here: even a stylesheet must use a mount URL.

use super::{
    publication::{HTML, child},
    shape::Fonts,
    *,
};
use roxmltree::{Document, Node};
use std::collections::HashMap;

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

fn strip_suffix_ignore_ascii_case<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let prefix_len = s.len().checked_sub(suffix.len())?;
    if !s.is_char_boundary(prefix_len) {
        return None;
    }
    let (prefix, tail) = s.split_at(prefix_len);
    tail.eq_ignore_ascii_case(suffix).then_some(prefix)
}

fn color(value: &str) -> Option<[u8; 4]> {
    if value.eq_ignore_ascii_case("black") {
        return Some([0, 0, 0, 255]);
    }
    if value.eq_ignore_ascii_case("white") {
        return Some([255; 4]);
    }
    if value.eq_ignore_ascii_case("red") {
        return Some([255, 0, 0, 255]);
    }
    if value.eq_ignore_ascii_case("green") {
        return Some([0, 128, 0, 255]);
    }
    if value.eq_ignore_ascii_case("blue") {
        return Some([0, 0, 255, 255]);
    }
    if value.eq_ignore_ascii_case("palegreen") {
        return Some([152, 251, 152, 255]);
    }
    if value.eq_ignore_ascii_case("lightpink") {
        return Some([255, 182, 193, 255]);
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

#[derive(Clone, Copy)]
enum FontSize {
    Px(f64),
    Em(f64),
    Percent(f64),
}

#[derive(Clone, Copy)]
enum ParsedDecl<'d> {
    WritingMode(WritingMode),
    Orientation(Orientation),
    Hidden,
    DisplayBlock(bool),
    Bold(bool),
    Italic(bool),
    FontFamily(&'d str),
    LimitExceeded,
    FontSize(FontSize),
    Color([u8; 4]),
    Background([u8; 4]),
    Absolute,
    Offset(usize, f64),
    Noop,
    Unsupported,
}

fn parse_decl<'d>(name: &str, value: &'d str) -> ParsedDecl<'d> {
    let name = name
        .strip_prefix("-epub-")
        .or_else(|| name.strip_prefix("-webkit-"))
        .unwrap_or(name);
    match name {
        "font-family" => {
            if value.len() > 256 || value.split(',').count() > 8 {
                ParsedDecl::LimitExceeded
            } else {
                ParsedDecl::FontFamily(value)
            }
        }
        "writing-mode" => {
            if value.eq_ignore_ascii_case("horizontal-tb") {
                ParsedDecl::WritingMode(WritingMode::HorizontalTb)
            } else if value.eq_ignore_ascii_case("vertical-rl") {
                ParsedDecl::WritingMode(WritingMode::VerticalRl)
            } else if value.eq_ignore_ascii_case("vertical-lr") {
                ParsedDecl::WritingMode(WritingMode::VerticalLr)
            } else {
                ParsedDecl::Unsupported
            }
        }
        "text-orientation" => {
            if value.eq_ignore_ascii_case("mixed") {
                ParsedDecl::Orientation(Orientation::Mixed)
            } else if value.eq_ignore_ascii_case("upright") {
                ParsedDecl::Orientation(Orientation::Upright)
            } else if value.eq_ignore_ascii_case("sideways")
                || value.eq_ignore_ascii_case("sideways-right")
            {
                ParsedDecl::Orientation(Orientation::Sideways)
            } else {
                ParsedDecl::Unsupported
            }
        }
        "display" => {
            if value.eq_ignore_ascii_case("none") {
                ParsedDecl::Hidden
            } else if value.eq_ignore_ascii_case("block") {
                ParsedDecl::DisplayBlock(true)
            } else if value.eq_ignore_ascii_case("inline") {
                ParsedDecl::DisplayBlock(false)
            } else {
                ParsedDecl::Unsupported
            }
        }
        "font-weight" => {
            if value.eq_ignore_ascii_case("bold") || matches!(value, "600" | "700" | "800" | "900")
            {
                ParsedDecl::Bold(true)
            } else if value.eq_ignore_ascii_case("normal") || value == "400" {
                ParsedDecl::Bold(false)
            } else {
                ParsedDecl::Unsupported
            }
        }
        "font-style" => {
            if value.eq_ignore_ascii_case("italic") || value.eq_ignore_ascii_case("oblique") {
                ParsedDecl::Italic(true)
            } else if value.eq_ignore_ascii_case("normal") {
                ParsedDecl::Italic(false)
            } else {
                ParsedDecl::Unsupported
            }
        }
        "font-size" => {
            for (unit, build) in [
                ("px", FontSize::Px as fn(f64) -> FontSize),
                ("em", FontSize::Em),
                ("%", FontSize::Percent),
            ] {
                if let Some(n) =
                    strip_suffix_ignore_ascii_case(value, unit).and_then(|s| s.parse::<f64>().ok())
                    && n > 0.
                {
                    return ParsedDecl::FontSize(build(n));
                }
            }
            ParsedDecl::Unsupported
        }
        "color" | "background-color" => match color(value) {
            Some(c) if name == "color" => ParsedDecl::Color(c),
            Some(c) => ParsedDecl::Background(c),
            None => ParsedDecl::Unsupported,
        },
        "position" => {
            if value.eq_ignore_ascii_case("absolute") {
                ParsedDecl::Absolute
            } else {
                ParsedDecl::Unsupported
            }
        }
        "top" | "left" => {
            let px = strip_suffix_ignore_ascii_case(value, "px")
                .or_else(|| (value == "0").then_some(value));
            if let Some(n) = px
                .and_then(|n| n.parse::<f64>().ok())
                .filter(|n| n.abs() <= 1e6)
            {
                ParsedDecl::Offset(usize::from(name == "top"), n)
            } else {
                ParsedDecl::Unsupported
            }
        }
        "margin" | "padding" => {
            if value == "0" || value.eq_ignore_ascii_case("0px") {
                ParsedDecl::Noop
            } else {
                ParsedDecl::Unsupported
            }
        }
        _ => ParsedDecl::Unsupported,
    }
}

impl<'d> Style<'d> {
    fn apply_decl(&mut self, decl: ParsedDecl<'d>, parent_size: f64) -> Result<()> {
        match decl {
            ParsedDecl::WritingMode(mode) => self.mode = mode,
            ParsedDecl::Orientation(orientation) => self.orientation = orientation,
            ParsedDecl::Hidden => self.hidden = true,
            ParsedDecl::DisplayBlock(block) => {
                self.hidden = false;
                self.block = block;
            }
            ParsedDecl::Bold(bold) => self.variant.bold = bold,
            ParsedDecl::Italic(italic) => self.variant.italic = italic,
            ParsedDecl::FontFamily(family) => self.family = family,
            ParsedDecl::LimitExceeded => return Err(Error::LimitExceeded),
            ParsedDecl::FontSize(FontSize::Px(n)) => self.size = n,
            ParsedDecl::FontSize(FontSize::Em(n)) => self.size = n * parent_size,
            ParsedDecl::FontSize(FontSize::Percent(n)) => self.size = n * (parent_size / 100.),
            ParsedDecl::Color(c) => self.color = c,
            ParsedDecl::Background(c) => self.background = Some(c),
            ParsedDecl::Absolute => self.absolute = true,
            ParsedDecl::Offset(axis, n) => self.offset[axis] = n,
            ParsedDecl::Noop => (),
            ParsedDecl::Unsupported => self.unsupported = true,
        }
        Ok(())
    }
}

struct ParsedBody<'d> {
    normal: Vec<ParsedDecl<'d>>,
    important: Vec<ParsedDecl<'d>>,
}

fn parse_body<'d>(css: &'d str) -> ParsedBody<'d> {
    let mut normal = Vec::new();
    let mut important = Vec::new();
    for (key, value) in declarations(css) {
        let (v, priority) = value.split_once('!').unwrap_or((value, ""));
        let decl = parse_decl(key, v.trim());
        if matches!(decl, ParsedDecl::Noop) {
            continue;
        }
        if priority.trim().eq_ignore_ascii_case("important") {
            important.push(decl);
        } else {
            normal.push(decl);
        }
    }
    ParsedBody { normal, important }
}

struct CompiledSelector<'d> {
    tag: Option<&'d str>,
    ids: Vec<&'d str>,
    classes: Vec<&'d str>,
    specificity: (usize, usize, bool),
    len: usize,
}

impl<'d> CompiledSelector<'d> {
    fn parse(selector: &'d str) -> Self {
        let mut rest = selector;
        let raw_tag = &rest[..rest.find(['.', '#']).unwrap_or(rest.len())];
        let tag = (!matches!(raw_tag, "" | "*")).then_some(raw_tag);
        let has_tag = !selector.starts_with(['*', '.', '#']);
        rest = &rest[raw_tag.len()..];
        let mut ids = Vec::new();
        let mut classes = Vec::new();
        while !rest.is_empty() {
            let is_class = rest.starts_with('.');
            rest = &rest[1..];
            let key = &rest[..rest.find(['.', '#']).unwrap_or(rest.len())];
            if is_class {
                classes.push(key);
            } else {
                ids.push(key);
            }
            rest = &rest[key.len()..];
        }
        let specificity = (ids.len(), classes.len(), has_tag);
        Self {
            tag,
            ids,
            classes,
            specificity,
            len: selector.len(),
        }
    }

    fn matches(&self, tag: &str, id: Option<&str>, classes: &[&str]) -> bool {
        if let Some(expected_tag) = self.tag
            && expected_tag != tag
        {
            return false;
        }
        if !self.ids.iter().all(|&expected_id| id == Some(expected_id)) {
            return false;
        }
        self.classes
            .iter()
            .all(|&expected_class| classes.contains(&expected_class))
    }
}

struct CompiledRule<'d> {
    selector: CompiledSelector<'d>,
    body: usize,
    source_order: usize,
}

struct RuleIndex<'d> {
    rules: Vec<CompiledRule<'d>>,
    bodies: Vec<ParsedBody<'d>>,
    by_id: HashMap<&'d str, Vec<usize>>,
    by_class: HashMap<&'d str, Vec<usize>>,
    by_tag: HashMap<&'d str, Vec<usize>>,
    universal: Vec<usize>,
}

impl<'d> RuleIndex<'d> {
    fn build(mut rules: Vec<CompiledRule<'d>>, bodies: Vec<ParsedBody<'d>>) -> Self {
        rules.sort_by_key(|r| (r.selector.specificity, r.source_order));
        let mut by_id: HashMap<&'d str, Vec<usize>> = HashMap::new();
        let mut by_class: HashMap<&'d str, Vec<usize>> = HashMap::new();
        let mut by_tag: HashMap<&'d str, Vec<usize>> = HashMap::new();
        let mut universal = Vec::new();
        for (idx, rule) in rules.iter().enumerate() {
            if let Some(&id) = rule.selector.ids.first() {
                by_id.entry(id).or_default().push(idx);
            } else if let Some(&class) = rule.selector.classes.first() {
                by_class.entry(class).or_default().push(idx);
            } else if let Some(tag) = rule.selector.tag {
                by_tag.entry(tag).or_default().push(idx);
            } else {
                universal.push(idx);
            }
        }
        Self {
            rules,
            bodies,
            by_id,
            by_class,
            by_tag,
            universal,
        }
    }
}

#[derive(Default)]
struct Scratch<'d> {
    classes: Vec<&'d str>,
    matched: Vec<usize>,
    inline_important: Vec<ParsedDecl<'d>>,
}

const RULE_CHECK_OVERHEAD: usize = 16;
const DECL_APPLY_COST: usize = 16;

struct ElementMatch<'a> {
    tag: &'a str,
    id: Option<&'a str>,
    classes: &'a [&'a str],
    class_len: usize,
}

impl<'d> RuleIndex<'d> {
    fn check_candidates(
        &self,
        candidates: &[usize],
        el: &ElementMatch<'_>,
        matched: &mut Vec<usize>,
        work: &mut usize,
    ) -> Result<()> {
        for &idx in candidates {
            let rule = &self.rules[idx];
            charge(
                work,
                RULE_CHECK_OVERHEAD
                    + rule.selector.len
                    + rule.selector.classes.len() * el.class_len,
            )?;
            if rule.selector.matches(el.tag, el.id, el.classes) {
                matched.push(idx);
            }
        }
        Ok(())
    }
}

fn compute<'d>(
    node: Node<'d, '_>,
    parent: Style<'d>,
    index: &RuleIndex<'d>,
    scratch: &mut Scratch<'d>,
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

    scratch.classes.clear();
    scratch.matched.clear();
    scratch.inline_important.clear();

    let node_id = node.attribute("id");
    let class_attr = node.attribute("class");
    let class_len = class_attr.map_or(0, str::len);
    if let Some(attr) = class_attr {
        scratch.classes.extend(attr.split_ascii_whitespace());
    }

    let el = ElementMatch {
        tag,
        id: node_id,
        classes: &scratch.classes,
        class_len,
    };

    if let Some(id) = node_id
        && let Some(candidates) = index.by_id.get(id)
    {
        index.check_candidates(candidates, &el, &mut scratch.matched, work)?;
    }
    for (i, &class) in el.classes.iter().enumerate() {
        if el.classes[..i].contains(&class) {
            continue;
        }
        if let Some(candidates) = index.by_class.get(class) {
            index.check_candidates(candidates, &el, &mut scratch.matched, work)?;
        }
    }
    if let Some(candidates) = index.by_tag.get(tag) {
        index.check_candidates(candidates, &el, &mut scratch.matched, work)?;
    }
    if !index.universal.is_empty() {
        index.check_candidates(&index.universal, &el, &mut scratch.matched, work)?;
    }

    scratch.matched.sort_unstable();
    scratch.matched.dedup();

    for &idx in &scratch.matched {
        let normal = &index.bodies[index.rules[idx].body].normal;
        charge(work, normal.len() * DECL_APPLY_COST)?;
        for &decl in normal {
            style.apply_decl(decl, parent.size)?;
        }
    }
    if let Some(inline) = node.attribute("style") {
        charge(work, inline.len())?;
        for (key, value) in declarations(inline) {
            let (v, priority) = value.split_once('!').unwrap_or((value, ""));
            let decl = parse_decl(key, v.trim());
            if matches!(decl, ParsedDecl::Noop) {
                continue;
            }
            if priority.trim().eq_ignore_ascii_case("important") {
                scratch.inline_important.push(decl);
            } else {
                style.apply_decl(decl, parent.size)?;
            }
        }
    }
    for &idx in &scratch.matched {
        let important = &index.bodies[index.rules[idx].body].important;
        charge(work, important.len() * DECL_APPLY_COST)?;
        for &decl in important {
            style.apply_decl(decl, parent.size)?;
        }
    }
    for &decl in &scratch.inline_important {
        style.apply_decl(decl, parent.size)?;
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
    let mut bodies = Vec::new();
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
                        face.apply_decl(parse_decl(key, value), size)?;
                    }
                }
                fonts.register(unquote(face.family), face.variant, src)?;
                page.unsupported_css |= face.unsupported;
            } else {
                let mut body_idx = None;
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
                    let body_id = *body_idx.get_or_insert_with(|| {
                        let id = bodies.len();
                        bodies.push(parse_body(body));
                        id
                    });
                    let source_order = rules.len();
                    rules.push(CompiledRule {
                        selector: CompiledSelector::parse(selector),
                        body: body_id,
                        source_order,
                    });
                }
            }
        }
    }
    let index = RuleIndex::build(rules, bodies);
    let mut scratch = Scratch::default();
    let mut work = 8 << 20;
    let root_style = compute(root, initial, &index, &mut scratch, &mut work)?;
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
            let mut style = compute(n, parent, &index, &mut scratch, &mut work)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::{
        chapter::SourceText,
        publication::{Layout, OccurrenceId, Progression, Spread},
    };

    fn chapter_with_style(css: &str, body_html: &str) -> Chapter {
        let xhtml = format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><style>{css}</style></head><body>{body_html}</body></html>"#
        );
        let doc = roxmltree::Document::parse(&xhtml).unwrap();
        let body = doc.root_element().last_element_child().unwrap();
        let texts = body
            .descendants()
            .filter(|n| n.is_text())
            .map(|n| {
                let mut path = n
                    .ancestors()
                    .take_while(|a| *a != doc.root_element())
                    .map(|a| (a.prev_siblings().count() - 1) as u32)
                    .collect::<Vec<_>>();
                path.reverse();
                SourceText {
                    path,
                    text: n.text().unwrap().into(),
                }
            })
            .collect();
        Chapter {
            occurrence: OccurrenceId(0),
            path: "EPUB/test.xhtml".into(),
            progression: Progression::Default,
            layout: Layout::Reflowable,
            spread: Spread::Auto,
            slot: None,
            viewport: None,
            xhtml,
            texts,
            fragments: Default::default(),
            links: Vec::new(),
            assets: Default::default(),
            missing: Default::default(),
        }
    }

    #[test]
    fn unsupported_decl_flags_page_only_when_rule_matches() {
        let cancel = Cancellation::default();
        let unmatched = chapter_with_style(".never { filter: blur(2px); }", "<p>A</p>");
        let mut page = PageSettings::default();
        layout_for_pages(&unmatched, Options::default(), &mut page, &cancel).unwrap();
        assert!(!page.unsupported_css);

        let matched = chapter_with_style(".hit { filter: blur(2px); }", r#"<p class="hit">A</p>"#);
        let mut page = PageSettings::default();
        layout_for_pages(&matched, Options::default(), &mut page, &cancel).unwrap();
        assert!(page.unsupported_css);
    }
}
