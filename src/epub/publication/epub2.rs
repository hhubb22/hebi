//! EPUB 2 navigation. NCX document order never changes spine order.
use super::*;
use std::collections::BTreeSet;

const DAISY: &str = "http://www.daisy.org/z3986/2005/ncx/";
pub(super) const XHTML: &str = r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd">"#;
pub(super) const NCX: &str = r#"<!DOCTYPE ncx PUBLIC "-//NISO//DTD ncx 2005-1//EN" "http://www.daisy.org/z3986/2005/ncx-2005-1.dtd">"#;

// Remove only a known external declaration in the prolog. Keep the XML
// declaration for validation and leave DTD parsing and entity loading off.
pub(super) fn strip_doctype(bytes: &mut [u8], declaration: &str) {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return;
    };
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    if rest.starts_with("<?xml ")
        && let Some((_, suffix)) = rest.split_once("?>")
    {
        rest = suffix;
    }
    rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
    if rest.starts_with(declaration) {
        let start = text.len() - rest.len();
        bytes[start..start + declaration.len()].fill(b' ');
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
    pub(super) fn ncx(&self, bytes: &[u8]) -> Result<Vec<TocLink>> {
        let doc = xml(bytes)?;
        let root = doc.root_element();
        if !root.has_tag_name((DAISY, "ncx")) {
            return Err(Invalid);
        }
        let map = child(root, DAISY, "navMap")?;
        let first = self.first_occurrences();
        let mut links = Vec::new();
        let mut remaining = XML_LIMIT as usize;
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
            let label = point
                .children()
                .find(|n| n.has_tag_name((DAISY, "navLabel")))
                .ok_or(Invalid)?;
            let text: String = child(label, DAISY, "text")?
                .children()
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect();
            if text.trim().is_empty() {
                return Err(Invalid);
            }
            let src = attr(child(point, DAISY, "content")?, "src")?;
            remaining = remaining
                .checked_sub(self.nav.len())
                .ok_or(Error::LimitExceeded)?;
            let (path, fragment) = target(&self.nav, src)?;
            links.push(TocLink {
                label: text.trim().to_owned(),
                depth,
                occurrence: *first.get(path.as_str()).ok_or(Invalid)?,
                fragment,
            });
        }
        if links.is_empty() {
            return Err(Invalid);
        }
        Ok(links)
    }
}
