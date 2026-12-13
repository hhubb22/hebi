//! Chapter locations and text ranges in primary XHTML resources.
//! Source XML determines CFI steps. Fallbacks can only address their itemref.

use super::{
    Cancellation, Error, Result,
    chapter::{self, Chapter},
    publication::{OccurrenceId, Publication, child, read_xml, xml},
};
use crate::locator::{
    Anchor, Bias, Context, EpubPoint, Identity, Locator, MAX_BYTES, Revision, Unit,
};
use roxmltree::Node;
use std::{collections::BTreeMap, fmt::Write};

#[derive(Clone, PartialEq)]
struct Step {
    number: u32,
    id: Option<String>,
}

impl Step {
    fn element(node: Node<'_, '_>) -> Self {
        Self {
            number: 2 * node.prev_siblings().filter(Node::is_element).count() as u32,
            id: node.attribute("id").map(str::to_owned),
        }
    }

    fn matches(&self, source: &Self) -> bool {
        self.number == source.number && (self.id.is_none() || self.id == source.id)
    }

    fn emit(&self, out: &mut String) {
        write!(out, "/{}", self.number).unwrap();
        if let Some(id) = &self.id {
            out.push('[');
            for ch in id.chars() {
                if SPECIAL.contains(ch) {
                    out.push('^');
                }
                out.push(ch);
            }
            out.push(']');
        }
    }
}

const SPECIAL: &str = "^[](),;=";

fn number(input: &mut &str) -> Option<u32> {
    let n = input.bytes().take_while(u8::is_ascii_digit).count();
    let (digits, rest) = input.split_at(n);
    *input = rest;
    if n > 1 && digits.starts_with('0') {
        return None;
    }
    digits.parse().ok()
}

fn step(input: &mut &str) -> Option<Step> {
    *input = input.strip_prefix('/')?;
    let number = number(input)?;
    if number == 0 {
        return None;
    }
    let mut id = None;
    if let Some(assertion) = input.strip_prefix('[') {
        let mut chars = assertion.chars();
        let mut value = String::new();
        loop {
            match chars.next()? {
                ']' if !value.is_empty() => break,
                '^' => value.push(chars.next().filter(|&c| SPECIAL.contains(c))?),
                c if SPECIAL.contains(c) || c.is_control() => return None,
                c => value.push(c),
            }
        }
        *input = chars.as_str();
        id = Some(value);
    }
    Some(Step { number, id })
}

fn steps(input: &mut &str, mut path: Vec<Step>) -> Option<Vec<Step>> {
    while input.starts_with('/') {
        if path.len() >= 128 || path.last().is_some_and(|s| s.number % 2 == 1) {
            return None;
        }
        path.push(step(input)?);
    }
    Some(path)
}

struct Address {
    path: Vec<Step>,
    offset: u64,
    bias: Bias,
}

impl Address {
    fn read(input: &mut &str, parent: Vec<Step>, bias: Bias) -> Option<Self> {
        let path = steps(input, parent)?;
        let last = path.last()?;
        if last.number % 2 == 0 || last.id.is_some() {
            return None;
        }
        *input = input.strip_prefix(':')?;
        let offset = number(input)?.into();
        Some(Self { path, offset, bias })
    }

    fn emit(&self, out: &mut String, shared: usize) {
        for s in &self.path[shared..] {
            s.emit(out);
        }
        write!(out, ":{}", self.offset).unwrap();
    }
}

struct Parsed {
    package: [Step; 2],
    start: Address,
    end: Option<Address>,
}

impl Parsed {
    fn read(raw: &str, implicit_bias: Bias) -> Option<Self> {
        if raw.len() > MAX_BYTES {
            return None;
        }
        let mut input = raw.strip_prefix("epubcfi(")?.strip_suffix(')')?;
        let package = [step(&mut input)?, step(&mut input)?];
        if package.iter().any(|s| s.number % 2 != 0) {
            return None;
        }
        input = input.strip_prefix('!')?;
        let parent = steps(&mut input, vec![])?;
        if parent.is_empty() {
            return None;
        }
        let (start, end) = if let Some(subpaths) = input.strip_prefix(',') {
            input = subpaths;
            let start = Address::read(&mut input, parent.clone(), Bias::After)?;
            input = input.strip_prefix(',')?;
            let end = Address::read(&mut input, parent, Bias::Before)?;
            let order = start
                .path
                .iter()
                .map(|s| s.number)
                .cmp(end.path.iter().map(|s| s.number))
                .then(start.offset.cmp(&end.offset));
            if !input.is_empty() || !order.is_lt() {
                return None;
            }
            (start, Some(end))
        } else {
            let mut start = Address::read(&mut input, parent, Bias::After)?;
            start.bias = match input {
                "" => implicit_bias,
                "[;s=a]" => Bias::After,
                "[;s=b]" => Bias::Before,
                _ => return None,
            };
            (start, None)
        };
        Some(Self {
            package,
            start,
            end,
        })
    }
}

struct Run {
    steps: Vec<u32>,
    // Comments and processing instructions do not interrupt a CFI text chunk.
    preceding_units: u64,
    byte: usize,
}

/// Borrow the checked chapter for exactly as long as its mount remains valid.
pub struct Index<'a> {
    chapter: &'a Chapter,
    package: [Step; 2],
    ids: BTreeMap<&'a [u32], &'a str>,
    runs: Vec<Run>,
    text: String,
}

impl<'a> Index<'a> {
    /// Use a chapter mounted from this publication, not host-supplied markup.
    pub fn new(
        book: &Publication<'_, '_>,
        chapter: &'a Chapter,
        cancel: &Cancellation,
    ) -> Result<Self> {
        let resource = book
            .resource(chapter.occurrence)
            .ok_or(Error::InvalidPublication)?;
        if resource.path != chapter.path {
            // The OPF indirection points at the primary member, not its fallback.
            return Err(Error::Unsupported);
        }
        let mut index = Self {
            chapter,
            package: book.package_steps(chapter.occurrence, cancel)?,
            ids: chapter
                .fragments
                .iter()
                .map(|(id, p)| (p.as_slice(), id.as_str()))
                .collect(),
            runs: vec![],
            text: String::new(),
        };
        let bytes = book.read_content(&chapter.path, cancel)?;
        let source = xml(&bytes)?;
        index.visit(source.root_element(), &mut vec![], &mut vec![])?;
        if index.runs.len() != chapter.texts.len() {
            return Err(Error::InvalidPublication);
        }
        cancel.check()?;
        Ok(index)
    }

    fn visit(
        &mut self,
        parent: Node<'_, '_>,
        path: &mut Vec<u32>,
        steps: &mut Vec<u32>,
    ) -> Result<()> {
        let mut even = 0;
        let mut preceding_units = 0;
        for (i, node) in parent.children().enumerate() {
            let Some(text) = self.chapter.texts.get(self.runs.len()) else {
                break;
            };
            path.push(i as u32);
            if node.is_element() {
                even += 2;
                preceding_units = 0;
                if text.path.starts_with(path) {
                    if node.attribute("id") != self.ids.get(path.as_slice()).copied() {
                        return Err(Error::InvalidPublication);
                    }
                    steps.push(even);
                    self.visit(node, path, steps)?;
                    steps.pop();
                }
            } else if node.is_text() && text.path == *path {
                if node.text() != Some(&text.text) {
                    return Err(Error::InvalidPublication);
                }
                steps.push(even + 1);
                self.runs.push(Run {
                    steps: steps.clone(),
                    preceding_units,
                    byte: self.text.len(),
                });
                steps.pop();
                self.text.push_str(&text.text);
                preceding_units += text.text.encode_utf16().count() as u64;
            }
            path.pop();
        }
        Ok(())
    }

    /// Unnormalized source text in document order, without synthetic separators.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// First readable position at or after an element, including empty anchors.
    pub fn fragment_point(&self, fragment: &str) -> Option<EpubPoint> {
        let path = self.chapter.fragments.get(fragment)?;
        let i = self.chapter.texts.partition_point(|text| text.path < *path);
        let from = self.runs.get(i)?.byte;
        let offset = self.text[from..].find(|ch: char| !ch.is_whitespace())?;
        self.point(from + offset, Bias::After)
    }

    /// Convert a UTF-8 byte boundary in `text()` into a native source endpoint.
    pub fn point(&self, byte: usize, bias: Bias) -> Option<EpubPoint> {
        if !self.text.is_char_boundary(byte) || self.runs.is_empty() {
            return None;
        }
        let i = self
            .runs
            .partition_point(|r| r.byte < byte || r.byte == byte && bias == Bias::After)
            .saturating_sub(1);
        let offset = self.text[self.runs[i].byte..byte].encode_utf16().count() as u64;
        Some(self.endpoint(i, offset, bias))
    }

    fn endpoint(&self, i: usize, offset: u64, bias: Bias) -> EpubPoint {
        EpubPoint {
            occurrence: self.chapter.occurrence.0 as u32,
            resource: self.chapter.path.clone(),
            node_path: self.chapter.texts[i].path.clone(),
            offset,
            unit: Unit::Utf16CodeUnit,
            bias,
        }
    }

    pub(super) fn position(&self, point: &EpubPoint) -> Option<(usize, usize)> {
        if point.occurrence as usize != self.chapter.occurrence.0
            || point.resource != self.chapter.path
            || point.unit != Unit::Utf16CodeUnit
        {
            return None;
        }
        let i = self
            .chapter
            .texts
            .binary_search_by(|t| t.path.cmp(&point.node_path))
            .ok()?;
        let local = byte_offset(&self.chapter.texts[i].text, point.offset)?;
        Some((i, self.runs[i].byte + local))
    }

    fn address(&self, point: &EpubPoint) -> Option<Address> {
        let (i, _) = self.position(point)?;
        let run = &self.runs[i];
        let path = run
            .steps
            .iter()
            .enumerate()
            .map(|(d, &number)| Step {
                number,
                id: self
                    .ids
                    .get(&point.node_path[..=d])
                    .map(|s| (*s).to_owned()),
            })
            .collect();
        Some(Address {
            path,
            offset: run.preceding_units + point.offset,
            bias: point.bias,
        })
    }

    fn resolve(&self, address: &Address) -> Option<EpubPoint> {
        let numbers: Vec<_> = address.path.iter().map(|s| s.number).collect();
        // At a boundary inside a chunk, Before chooses the preceding node.
        let last = match address.bias {
            Bias::After => address.offset,
            Bias::Before => address.offset.saturating_sub(1),
        };
        let i = self
            .runs
            .partition_point(|r| {
                r.steps < numbers || r.steps == numbers && r.preceding_units <= last
            })
            .checked_sub(1)?;
        let run = self.runs.get(i)?;
        if run.steps != numbers {
            return None;
        }
        let path = &self.chapter.texts[i].path;
        for (d, s) in address.path.iter().enumerate() {
            if let Some(id) = &s.id
                && self.ids.get(&path[..=d]).copied() != Some(id)
            {
                return None;
            }
        }
        let offset = address.offset.checked_sub(run.preceding_units)?;
        byte_offset(&self.chapter.texts[i].text, offset)?;
        Some(self.endpoint(i, offset, address.bias))
    }

    /// Resolve a raw, already URI-decoded CFI. A standalone point without
    /// explicit affinity defaults to After. Never rewrite its assertions.
    pub fn parse(&self, cfi: &str) -> Option<Anchor> {
        self.bind(cfi, Parsed::read(cfi, Bias::After)?)
    }

    fn bind(&self, cfi: &str, parsed: Parsed) -> Option<Anchor> {
        if !parsed
            .package
            .iter()
            .zip(&self.package)
            .all(|(a, b)| a.matches(b))
        {
            return None;
        }
        let start = self.resolve(&parsed.start)?;
        let end = if let Some(address) = parsed.end {
            let end = self.resolve(&address)?;
            if self.position(&start)?.1 >= self.position(&end)?.1 {
                return None;
            }
            Some(end)
        } else {
            None
        };
        Some(Anchor::Epub {
            cfi: cfi.to_owned(),
            start,
            end,
        })
    }

    /// Reject endpoints that cannot be represented and recovered losslessly.
    pub fn anchor(&self, start: &EpubPoint, end: Option<&EpubPoint>) -> Option<Anchor> {
        let mut raw = String::from("epubcfi(");
        for s in &self.package {
            s.emit(&mut raw);
        }
        raw.push('!');
        let a = self.address(start)?;
        if let Some(point) = end {
            let b = self.address(point)?;
            let shared = a
                .path
                .iter()
                .zip(&b.path)
                .take_while(|(x, y)| x == y)
                .count();
            for s in &a.path[..shared] {
                s.emit(&mut raw);
            }
            raw.push(',');
            a.emit(&mut raw, shared);
            raw.push(',');
            b.emit(&mut raw, shared);
        } else {
            a.emit(&mut raw, 0);
            raw.push_str(match a.bias {
                Bias::After => "[;s=a]",
                Bias::Before => "[;s=b]",
            });
        }
        raw.push(')');
        self.parse(&raw).filter(|anchor| {
            matches!(anchor, Anchor::Epub { start: a, end: b, .. } if a == start && b.as_ref() == end)
        })
    }

    /// Recheck both representations. Request context only with extraction rights.
    pub fn locator(
        &self,
        identity: Identity,
        anchor: Anchor,
        include_context: bool,
    ) -> Option<Locator> {
        let Anchor::Epub { cfi, start, end } = &anchor else {
            return None;
        };
        // The sidecar can remove all bracketed data, including point bias.
        // Use the explicit source field only when the CFI makes no claim.
        if self.bind(cfi, Parsed::read(cfi, start.bias)?)? != anchor {
            return None;
        }
        let context = if include_context {
            self.context(start, end.as_ref())
        } else {
            None
        };
        Some(Locator {
            identity,
            anchor,
            context,
        })
    }

    fn context(&self, start: &EpubPoint, end: Option<&EpubPoint>) -> Option<Context> {
        let at = self.position(start)?.1;
        let (from, to) = match end {
            Some(end) => (at, self.position(end)?.1),
            None if start.bias == Bias::Before => {
                (self.text[..at].char_indices().next_back()?.0, at)
            }
            None => (at, at + self.text[at..].chars().next()?.len_utf8()),
        };
        if to - from > 16 << 10 {
            return None;
        }
        let prefix = self.text[..from]
            .char_indices()
            .rev()
            .nth(15)
            .map_or(0, |(i, _)| i);
        Some(Context {
            prefix: self.text[prefix..from].to_owned(),
            quote: self.text[from..to].to_owned(),
            suffix: self.text[to..].chars().take(16).collect(),
        })
    }
}

fn byte_offset(text: &str, mut units: u64) -> Option<usize> {
    for (byte, ch) in text.char_indices() {
        if units == 0 {
            return Some(byte);
        }
        units = units.checked_sub(ch.len_utf16() as u64)?;
    }
    (units == 0).then_some(text.len())
}

impl Publication<'_, '_> {
    fn package_steps(&self, id: OccurrenceId, cancel: &Cancellation) -> Result<[Step; 2]> {
        let resource = self.resource(id).ok_or(Error::InvalidPublication)?;
        let opf = read_xml(self.book, self.rootfile(), cancel)?;
        let doc = xml(&opf)?;
        let root = doc.root_element();
        let ns = root
            .tag_name()
            .namespace()
            .ok_or(Error::InvalidPublication)?;
        let spine = child(root, ns, "spine")?;
        let item = spine
            .children()
            .filter(|n| n.has_tag_name((ns, "itemref")))
            .nth(id.0)
            .ok_or(Error::InvalidPublication)?;
        if item.attribute("idref") != Some(resource.id.as_str()) {
            return Err(Error::InvalidPublication);
        }
        Ok([Step::element(spine), Step::element(item)])
    }

    /// Default progress position for a chapter opened without a fragment.
    /// Do not confirm an image page until the host has displayed it.
    pub fn reading_start(&self, chapter: &Chapter, cancel: &Cancellation) -> Result<Anchor> {
        if chapter.texts.iter().all(|t| t.text.trim().is_empty()) {
            if !chapter
                .assets
                .values()
                .any(|a| a.media_type.starts_with("image/"))
            {
                return Err(Error::Unsupported);
            }
            return self.chapter_anchor(chapter, cancel);
        }
        let index = Index::new(self, chapter, cancel)?;
        let start = index
            .text()
            .find(|c: char| !c.is_whitespace())
            .and_then(|byte| index.point(byte, Bias::After))
            .ok_or(Error::InvalidPublication)?;
        index.anchor(&start, None).ok_or(Error::InvalidPublication)
    }

    /// Address this mounted chapter's OPF itemref without entering text.
    /// The resource identifies the actual member, including an author fallback.
    pub fn chapter_anchor(&self, chapter: &Chapter, cancel: &Cancellation) -> Result<Anchor> {
        let mut cfi = String::from("epubcfi(");
        for step in self.package_steps(chapter.occurrence, cancel)? {
            step.emit(&mut cfi);
        }
        cfi.push(')');
        Ok(Self::chapter_position(chapter, cfi))
    }

    fn chapter_position(chapter: &Chapter, cfi: String) -> Anchor {
        Anchor::Epub {
            cfi,
            start: EpubPoint {
                occurrence: chapter.occurrence.0 as u32,
                resource: chapter.path.clone(),
                node_path: vec![],
                offset: 0,
                unit: Unit::ChildIndex,
                bias: Bias::After,
            },
            end: None,
        }
    }

    /// Rebuild verified inputs for `Locator::resolve`. Return at most two:
    /// a second distinct occurrence or overlapping match already proves ambiguity.
    pub fn cfi_candidates(
        &self,
        saved: &Locator,
        target: &Identity,
        cancel: &Cancellation,
    ) -> std::result::Result<Vec<Locator>, chapter::Error> {
        let mut found = Vec::new();
        let Anchor::Epub { cfi, start, end } = &saved.anchor else {
            return Ok(found);
        };
        // A chapter anchor never participates in text relocation.
        if start.unit == Unit::ChildIndex {
            let id = OccurrenceId(start.occurrence as usize);
            if saved.identity != *target
                || !matches!(target.revision, Revision::Stable(_))
                || self.resource(id).is_none()
                || saved.context.is_some()
                || end.is_some()
            {
                return Ok(found);
            }
            // Protected journals may omit both ID assertions, but any
            // assertion present must still match the source package.
            let Some(mut raw) = cfi
                .strip_prefix("epubcfi(")
                .filter(|_| cfi.len() <= MAX_BYTES)
            else {
                return Ok(found);
            };
            for expected in self.package_steps(id, cancel)? {
                if !step(&mut raw).is_some_and(|s| s.matches(&expected)) {
                    return Ok(found);
                }
            }
            if raw != ")" {
                return Ok(found);
            }
            let (_, chapter) = self.prepare_chapter(id, cancel)?;
            let anchor = Self::chapter_position(&chapter, cfi.clone());
            if anchor == saved.anchor {
                found.push(Locator {
                    identity: target.clone(),
                    anchor,
                    context: None,
                });
            }
            return Ok(found);
        }
        let Some(parsed) = Parsed::read(cfi, start.bias) else {
            return Ok(found);
        };
        let consistent = |p: &EpubPoint, a: &Address| {
            p.unit == Unit::Utf16CodeUnit
                && p.bias == a.bias
                && p.occurrence == start.occurrence
                && p.resource == start.resource
                && p.node_path.len() == a.path.len()
                && p.offset <= a.offset
        };
        if saved.identity.document_id != target.document_id
            || !consistent(start, &parsed.start)
            || end.is_some() != parsed.end.is_some()
            || end
                .as_ref()
                .zip(parsed.end.as_ref())
                .is_some_and(|(p, a)| !consistent(p, a))
        {
            return Ok(found);
        }
        if saved.identity == *target && matches!(target.revision, Revision::Stable(_)) {
            let id = OccurrenceId(start.occurrence as usize);
            if self.resource(id).is_none_or(|r| r.path != start.resource) {
                return Ok(found);
            }
            let (_, chapter) = self.prepare_chapter(id, cancel)?;
            let index = Index::new(self, &chapter, cancel)?;
            if let Some(anchor) = index.bind(cfi, parsed)
                && anchor == saved.anchor
            {
                found.push(Locator {
                    identity: target.clone(),
                    anchor,
                    context: None,
                });
            }
            return Ok(found);
        }
        let Some(context) = &saved.context else {
            return Ok(found);
        };
        if saved.encode().is_err() || end.is_none() && context.quote.chars().count() != 1 {
            return Ok(found);
        }
        let needle = format!("{}{}{}", context.prefix, context.quote, context.suffix);
        for occurrence in self.spine() {
            let (_, chapter) = self.prepare_chapter(occurrence.id, cancel)?;
            let index = Index::new(self, &chapter, cancel)?;
            let mut cursor = 0;
            while let Some(delta) = index.text[cursor..].find(&needle) {
                let hit = cursor + delta;
                let from = hit + context.prefix.len();
                let to = from + context.quote.len();
                let at = if start.bias == Bias::Before { to } else { from };
                // A match that cannot be represented still rules out uniqueness.
                let a = index.point(at, start.bias).ok_or(Error::Unsupported)?;
                let b = end
                    .as_ref()
                    .map(|p| index.point(to, p.bias).ok_or(Error::Unsupported))
                    .transpose()?;
                let anchor = index.anchor(&a, b.as_ref()).ok_or(Error::Unsupported)?;
                found.push(Locator {
                    identity: target.clone(),
                    anchor,
                    context: Some(context.clone()),
                });
                if found.len() == 2 {
                    return Ok(found);
                }
                cursor = hit + needle.chars().next().unwrap().len_utf8();
            }
        }
        Ok(found)
    }
}
