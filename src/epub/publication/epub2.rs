//! EPUB 2 navigation. NCX document order never changes spine order.
use super::*;
use std::collections::BTreeSet;

const DAISY: &str = "http://www.daisy.org/z3986/2005/ncx/";
pub(super) const XHTML: [&str; 3] = [
    "html",
    "-//W3C//DTD XHTML 1.1//EN",
    "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd",
];
pub(super) const NCX: [&str; 3] = [
    "ncx",
    "-//NISO//DTD ncx 2005-1//EN",
    "http://www.daisy.org/z3986/2005/ncx-2005-1.dtd",
];

const SPACE: [char; 4] = [' ', '\t', '\r', '\n'];

fn after_space(text: &str) -> Option<&str> {
    Some(text.strip_prefix(SPACE)?.trim_start_matches(SPACE))
}

fn doctype_end<'a>(text: &'a str, [root, public, system]: [&str; 3]) -> Option<&'a str> {
    let text = after_space(text.strip_prefix("<!DOCTYPE")?)?.strip_prefix(root)?;
    let mut text = after_space(text)?.strip_prefix("PUBLIC")?;
    for id in [public, system] {
        let field = after_space(text)?;
        let quote @ ('\'' | '"') = field.chars().next()? else {
            return None;
        };
        text = field[1..].strip_prefix(id)?.strip_prefix(quote)?;
    }
    text.trim_start_matches(SPACE).strip_prefix('>')
}

// Ignore just the allowlisted declaration. Keep comments, PIs and all
// unrecognized declarations for normal parsing with DTDs disabled.
pub(super) fn strip_doctype(bytes: &mut [u8], declaration: [&str; 3]) {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return;
    };
    let mut rest = text.trim_start_matches(SPACE);
    loop {
        let suffix = if rest.starts_with("<?") {
            rest.split_once("?>")
        } else if rest.starts_with("<!--") {
            rest.split_once("-->")
        } else {
            break;
        };
        let Some((_, suffix)) = suffix else {
            return;
        };
        rest = suffix.trim_start_matches(SPACE);
    }
    if let Some(tail) = doctype_end(rest, declaration) {
        let range = text.len() - rest.len()..text.len() - tail.len();
        bytes[range].fill(b' ');
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuideKind {
    Cover,
    Text,
    Toc,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GuideLink {
    pub kind: GuideKind,
    pub title: Option<String>,
    pub path: String,
    pub fragment: Option<String>,
    /// A manifest resource such as a cover may be outside the spine.
    pub occurrence: Option<OccurrenceId>,
}

impl Publication<'_, '_> {
    /// Read optional EPUB 2 landmarks independently of the main TOC.
    pub fn guide(&self, cancel: &Cancellation) -> Result<Vec<GuideLink>> {
        self.read_guide(cancel).inspect_err(|e| {
            self.book
                .options
                .reject(Stage::Navigation, Location::Package, e)
        })
    }

    fn read_guide(&self, cancel: &Cancellation) -> Result<Vec<GuideLink>> {
        cancel.check()?;
        if self.version() != Version::Epub2 {
            return Ok(vec![]);
        }
        let bytes = read_xml(self.book, self.rootfile(), cancel)?;
        let doc = xml(&bytes)?;
        let mut guides = doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((OPF, "guide")));
        let Some(guide) = guides.next() else {
            return Ok(vec![]);
        };
        if guides.next().is_some() {
            return Err(Invalid);
        }
        let paths: BTreeSet<_> = self.manifest().values().map(|r| r.path.as_str()).collect();
        let first = self.package.first_occurrences();
        let mut links = Vec::new();
        let mut remaining = XML_LIMIT as usize;
        for item in guide
            .children()
            .filter(|n| n.has_tag_name((OPF, "reference")))
        {
            cancel.check()?;
            let kind = match attr(item, "type")? {
                "cover" => GuideKind::Cover,
                "text" => GuideKind::Text,
                "toc" => GuideKind::Toc,
                _ => continue,
            };
            let (path, fragment) = target(self.rootfile(), attr(item, "href")?)?;
            remaining = remaining
                .checked_sub(path.len())
                .ok_or(Error::LimitExceeded)?;
            if !paths.contains(path.as_str()) {
                return Err(Invalid);
            }
            links.push(GuideLink {
                kind,
                title: item.attribute("title").map(str::to_owned),
                occurrence: first.get(path.as_str()).copied(),
                path,
                fragment,
            });
        }
        Ok(links)
    }
}

impl Package {
    pub(super) fn ncx(doc: &Document<'_>, links: &mut navigation::Links<'_>) -> Result<()> {
        let root = doc.root_element();
        if !root.has_tag_name((DAISY, "ncx")) {
            return Err(Invalid);
        }
        let Some(map) = optional_child(root, DAISY, "navMap")? else {
            return Ok(());
        };
        for point in map
            .descendants()
            .filter(|n| n.has_tag_name((DAISY, "navPoint")))
        {
            let mut depth = 0;
            for parent in point.ancestors().skip(1).take_while(|n| *n != map) {
                if !parent.has_tag_name((DAISY, "navPoint")) {
                    return Err(Invalid);
                }
                depth += 1;
            }
            let text: String = point
                .children()
                .find(|n| n.has_tag_name((DAISY, "navLabel")))
                .and_then(|label| child(label, DAISY, "text").ok())
                .into_iter()
                .flat_map(|n| n.children())
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect();
            let src = optional_child(point, DAISY, "content")?.and_then(|n| n.attribute("src"));
            links.push(text.trim().to_owned(), depth, src)?;
        }
        Ok(())
    }
}
