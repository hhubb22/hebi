//! EPUB 2 and 3 default rendition. Logical spine order is independent of physical
//! page progression. The table of contents stays unloaded until requested.

use super::{Cancellation, Container, Error, Result};
use crate::compat::{Cause, Location, Mode, Options, Outcome, Stage};
use Error::InvalidPublication as Invalid;
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::BTreeMap;

mod epub2;
mod obfuscation;

pub use epub2::{GuideKind, GuideLink};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    Epub2,
    Epub3,
}

const OCF: &str = "urn:oasis:names:tc:opendocument:xmlns:container";
const OPF: &str = "http://www.idpf.org/2007/opf";
const DC: &str = "http://purl.org/dc/elements/1.1/";
pub(super) const HTML: &str = "http://www.w3.org/1999/xhtml";
const OPS: &str = "http://www.idpf.org/2007/ops";
const XML_LIMIT: u64 = 4 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progression {
    Default,
    Ltr,
    Rtl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Reflowable,
    PrePaginated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spread {
    Auto,
    None,
    Both,
    Landscape,
    Portrait,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Left,
    Right,
    Center,
}

#[derive(Debug)]
pub struct Resource {
    pub id: String,
    pub path: String,
    pub media_type: String,
    pub properties: Vec<String>,
    pub fallback: Option<String>,
}

/// Zero-based position scoped to this package, including non-linear items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OccurrenceId(pub usize);

#[derive(Debug)]
pub struct Occurrence {
    pub id: OccurrenceId,
    pub idref: String,
    pub linear: bool,
    pub properties: Vec<String>,
    pub layout: Layout,
    pub spread: Spread,
    pub slot: Option<Slot>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TocLink {
    pub label: String,
    pub depth: usize,
    pub occurrence: OccurrenceId,
    pub fragment: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    pub title: Option<String>,
    pub language: Option<String>,
}

pub(super) struct Package {
    version: Version,
    metadata: Metadata,
    manifest: BTreeMap<String, Resource>,
    spine: Vec<Occurrence>,
    progression: Progression,
    nav: String,
    pub(super) fonts: Option<obfuscation::Fonts>,
}

/// Borrow the original container so lazy navigation cannot mix snapshots.
pub struct Publication<'book, 'source> {
    pub(super) book: &'book Container<'source>,
    rootfile: String,
    pub(super) package: Package,
}

impl<'book, 'source> Publication<'book, 'source> {
    pub fn open(book: &'book Container<'source>, cancel: &Cancellation) -> Result<Self> {
        Self::load(book, cancel)
            .inspect_err(|e| book.options.reject(Stage::LoadRoot, Location::Package, e))
    }

    fn load(book: &'book Container<'source>, cancel: &Cancellation) -> Result<Self> {
        let (rootfile, primary) = rootfile(&read_xml(book, "META-INF/container.xml", cancel)?)?;
        let encryption = "META-INF/encryption.xml";
        let declarations = book
            .members
            .contains_key(encryption)
            .then(|| read_xml(book, encryption, cancel))
            .transpose()?;
        let package = Package::parse(
            &rootfile,
            &read_xml(book, &rootfile, cancel)?,
            declarations.as_deref(),
            book.options,
        )?;
        cancel.check()?;
        // Only EPUB 2 selects the first matching OPF after other media types.
        if !primary && package.version == Version::Epub3 {
            return Err(Error::Unsupported);
        }
        // A missing content member is local to its occurrence. The author may
        // provide a fallback, and the TOC must remain usable either way.
        if !book.members.contains_key(&package.nav) {
            return Err(Error::MissingMember);
        }
        Ok(Self {
            book,
            rootfile,
            package,
        })
    }

    pub fn version(&self) -> Version {
        self.package.version
    }

    pub(super) fn read_content(&self, path: &str, cancel: &Cancellation) -> Result<Vec<u8>> {
        let mut bytes = read_xml(self.book, path, cancel)?;
        if self.version() == Version::Epub2 {
            epub2::strip_doctype(&mut bytes, epub2::XHTML);
        }
        Ok(bytes)
    }

    pub fn rootfile(&self) -> &str {
        &self.rootfile
    }
    pub fn metadata(&self) -> &Metadata {
        &self.package.metadata
    }
    pub fn manifest(&self) -> &BTreeMap<String, Resource> {
        &self.package.manifest
    }
    pub fn spine(&self) -> &[Occurrence] {
        &self.package.spine
    }
    pub fn progression(&self) -> Progression {
        self.package.progression
    }
    pub fn nav_path(&self) -> &str {
        &self.package.nav
    }
    pub fn resource(&self, id: OccurrenceId) -> Option<&Resource> {
        self.manifest().get(&self.spine().get(id.0)?.idref)
    }
    pub fn reading_order(&self) -> impl Iterator<Item = &Occurrence> {
        self.spine().iter().filter(|entry| entry.linear)
    }
    pub fn toc(&self, cancel: &Cancellation) -> Result<Vec<TocLink>> {
        self.read_toc(cancel).inspect_err(|e| {
            self.book
                .options
                .reject(Stage::Navigation, Location::Navigation, e)
        })
    }

    fn read_toc(&self, cancel: &Cancellation) -> Result<Vec<TocLink>> {
        let mut bytes = read_xml(self.book, self.nav_path(), cancel)?;
        let links = match self.version() {
            Version::Epub2 => {
                epub2::strip_doctype(&mut bytes, epub2::NCX);
                self.package.ncx(&bytes)?
            }
            Version::Epub3 => self.package.toc(&bytes)?,
        };
        cancel.check()?;
        Ok(links)
    }
}

pub(super) fn read_xml(book: &Container<'_>, path: &str, cancel: &Cancellation) -> Result<Vec<u8>> {
    cancel.check()?;
    if book.members.get(path).ok_or(Error::MissingMember)?.size > XML_LIMIT {
        return Err(Error::LimitExceeded);
    }
    book.read(path, cancel)
}

pub(super) fn xml(bytes: &[u8]) -> Result<Document<'_>> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Unsupported)?;
    let doc = Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 100_000,
            ..Default::default()
        },
    )
    .map_err(|e| match e {
        roxmltree::Error::NodesLimitReached => Error::LimitExceeded,
        _ => Invalid,
    })?;
    if doc
        .descendants()
        .any(|node| node.ancestors().nth(128).is_some())
    {
        return Err(Error::LimitExceeded);
    }
    Ok(doc)
}

fn attr<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name)
        .filter(|s| !s.trim().is_empty())
        .ok_or(Invalid)
}

pub(super) fn child<'a, 'i>(parent: Node<'a, 'i>, ns: &str, tag: &str) -> Result<Node<'a, 'i>> {
    let mut children = parent.children().filter(|n| n.has_tag_name((ns, tag)));
    let first = children.next().ok_or(Invalid)?;
    if children.next().is_some() {
        return Err(Invalid);
    }
    Ok(first)
}

fn properties(node: Node<'_, '_>) -> Vec<String> {
    node.attribute("properties")
        .unwrap_or_default()
        .split_ascii_whitespace()
        .map(str::to_owned)
        .collect()
}

fn rootfile(bytes: &[u8]) -> Result<(String, bool)> {
    let doc = xml(bytes)?;
    let root = doc.root_element();
    if !root.has_tag_name((OCF, "container")) {
        return Err(Invalid);
    }
    let mut files = child(root, OCF, "rootfiles")?
        .children()
        .filter(|n| n.has_tag_name((OCF, "rootfile")))
        .peekable();
    files.peek().ok_or(Invalid)?;
    let (index, first) = files
        .enumerate()
        .find(|(_, n)| n.attribute("media-type") == Some("application/oebps-package+xml"))
        .ok_or(Error::Unsupported)?;
    // full-path is a literal OCF member name, not an href.
    let path = attr(first, "full-path")?;
    if !super::is_valid_relative_path(path) {
        return Err(Error::InvalidPath);
    }
    Ok((path.to_owned(), index == 0))
}

impl Package {
    fn parse(
        base: &str,
        bytes: &[u8],
        encryption: Option<&[u8]>,
        options: Options<'_>,
    ) -> Result<Self> {
        let doc = xml(bytes)?;
        let root = doc.root_element();
        if !root.has_tag_name((OPF, "package")) {
            return Err(Invalid);
        }
        let raw_version = attr(root, "version")?;
        let version = match raw_version {
            "2.0" => Version::Epub2,
            "3.0" => Version::Epub3,
            value if value.trim_matches([' ', '\t', '\r', '\n']) == "3.0" => {
                if options.mode == Mode::Strict {
                    return Err(Error::VersionPadding);
                }
                Version::Epub3
            }
            _ => return Err(Error::UnsupportedVersion),
        };
        let mut default_layout = Layout::Reflowable;
        let mut default_spread = Spread::Auto;
        let mut metadata = Metadata::default();
        // Repeated expansion of a long base or large metadata must not exceed XML_LIMIT.
        let mut remaining = XML_LIMIT as usize;
        for entry in root
            .children()
            .filter(|n| n.has_tag_name((OPF, "metadata")))
            .flat_map(|n| n.children())
        {
            if entry.has_tag_name((OPF, "meta")) && !entry.has_attribute("refines") {
                let value = entry.text().unwrap_or_default().trim();
                match entry.attribute("property") {
                    Some("rendition:layout") => default_layout = layout(value)?,
                    Some("rendition:spread") => default_spread = spread(value)?,
                    _ => (),
                }
            } else if entry.has_tag_name((DC, "title")) {
                let text = element_text(entry);
                let value = text.trim();
                remaining = remaining
                    .checked_sub(value.len())
                    .ok_or(Error::LimitExceeded)?;
                if !value.is_empty() && metadata.title.is_none() {
                    metadata.title = Some(value.to_owned());
                }
            } else if entry.has_tag_name((DC, "language")) {
                let text = element_text(entry);
                let value = text.trim();
                remaining = remaining
                    .checked_sub(value.len())
                    .ok_or(Error::LimitExceeded)?;
                if !crate::html::is_valid_bcp47(value) {
                    return Err(Invalid);
                }
                if metadata.language.is_none() {
                    metadata.language = Some(value.to_owned());
                }
            }
        }
        let mut manifest = BTreeMap::new();
        let mut nav = None;
        let mut paths = std::collections::BTreeSet::new();
        for item in child(root, OPF, "manifest")?
            .children()
            .filter(|n| n.has_tag_name((OPF, "item")))
        {
            let id = attr(item, "id")?.to_owned();
            let path = resolve(base, attr(item, "href")?)?;
            remaining = remaining
                .checked_sub(path.len())
                .ok_or(Error::LimitExceeded)?;
            let media_type = attr(item, "media-type")?.to_owned();
            let properties = properties(item);
            if version == Version::Epub3
                && properties.iter().any(|p| p == "nav")
                && (media_type != "application/xhtml+xml" || nav.replace(path.clone()).is_some())
            {
                return Err(Invalid);
            }
            if !paths.insert(path.clone())
                || manifest
                    .insert(
                        id.clone(),
                        Resource {
                            id,
                            path,
                            media_type,
                            properties,
                            fallback: item.attribute("fallback").map(str::to_owned),
                        },
                    )
                    .is_some()
            {
                return Err(Invalid);
            }
        }
        let order = child(root, OPF, "spine")?;
        let progression = match order.attribute("page-progression-direction") {
            None | Some("default") => Progression::Default,
            Some("ltr") => Progression::Ltr,
            Some("rtl") => Progression::Rtl,
            _ => return Err(Invalid),
        };
        let mut spine = Vec::new();
        for item in order
            .children()
            .filter(|n| n.has_tag_name((OPF, "itemref")))
        {
            let idref = attr(item, "idref")?.to_owned();
            if !manifest.contains_key(&idref) {
                return Err(Invalid);
            }
            let linear = match item.attribute("linear") {
                None | Some("yes") => true,
                Some("no") => false,
                _ => return Err(Invalid),
            };
            let properties = properties(item);
            let (mut item_layout, mut item_spread, mut slot) =
                (default_layout, default_spread, None);
            for prop in &properties {
                if let Some(value) = prop.strip_prefix("rendition:layout-") {
                    item_layout = layout(value)?;
                } else if let Some(value) = prop.strip_prefix("rendition:spread-") {
                    item_spread = spread(value)?;
                } else {
                    match prop.strip_prefix("rendition:").unwrap_or(prop) {
                        "page-spread-left" => slot = Some(Slot::Left),
                        "page-spread-right" => slot = Some(Slot::Right),
                        "page-spread-center" => slot = Some(Slot::Center),
                        _ => (),
                    }
                }
            }
            spine.push(Occurrence {
                id: OccurrenceId(spine.len()),
                idref,
                linear,
                properties,
                layout: item_layout,
                spread: item_spread,
                slot,
            });
        }
        if !spine.iter().any(|o| o.linear) {
            return Err(Invalid);
        }
        let fonts = encryption
            .map(|data| obfuscation::Fonts::parse(root, &manifest, data))
            .transpose()?;
        let nav = match version {
            Version::Epub2 => manifest
                .get(attr(order, "toc")?)
                .filter(|item| item.media_type == "application/x-dtbncx+xml")
                .ok_or(Invalid)?
                .path
                .clone(),
            Version::Epub3 => nav.ok_or(Invalid)?,
        };
        if version == Version::Epub3
            && raw_version != "3.0"
            && let Some(log) = options.diagnostics
        {
            log.record(
                Stage::LoadRoot,
                Location::Package,
                Cause::VersionPadding,
                Outcome::Recovered,
            );
        }
        Ok(Self {
            version,
            metadata,
            manifest,
            spine,
            progression,
            nav,
            fonts,
        })
    }

    pub(super) fn first_occurrences(&self) -> BTreeMap<&str, OccurrenceId> {
        let mut first = BTreeMap::new();
        // Ordinary links land on the first linear occurrence. Non-linear
        // entries remain addressable when they have no linear counterpart.
        for item in self.spine.iter().filter(|o| o.linear).chain(&self.spine) {
            first
                .entry(self.manifest[&item.idref].path.as_str())
                .or_insert(item.id);
        }
        first
    }

    fn toc(&self, bytes: &[u8]) -> Result<Vec<TocLink>> {
        let doc = xml(bytes)?;
        let root = doc.root_element();
        if !root.has_tag_name((HTML, "html")) {
            return Err(Invalid);
        }
        let mut nav = child(root, HTML, "body")?.descendants().filter(|n| {
            n.has_tag_name((HTML, "nav"))
                && n.attribute((OPS, "type"))
                    .is_some_and(|t| t.split_ascii_whitespace().any(|p| p == "toc"))
        });
        let list = child(nav.next().ok_or(Invalid)?, HTML, "ol")?;
        if nav.next().is_some() {
            return Err(Invalid);
        }
        let first = self.first_occurrences();
        let mut links = Vec::new();
        let mut remaining = XML_LIMIT as usize;
        for a in list.descendants().filter(|n| n.has_tag_name((HTML, "a"))) {
            if a.ancestors().skip(1).any(|n| n.has_tag_name((HTML, "a"))) {
                return Err(Invalid);
            }
            let href = attr(a, "href")?;
            remaining = remaining
                .checked_sub(self.nav.len())
                .ok_or(Error::LimitExceeded)?;
            let (path, fragment) = target(&self.nav, href)?;
            let occurrence = *first.get(path.as_str()).ok_or(Invalid)?;
            let depth = a
                .ancestors()
                .take_while(|n| *n != list)
                .filter(|n| n.has_tag_name((HTML, "ol")))
                .count();
            let label = a
                .descendants()
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect::<String>()
                .trim()
                .to_owned();
            links.push(TocLink {
                label,
                depth,
                occurrence,
                fragment,
            });
        }
        if links.is_empty() {
            return Err(Invalid);
        }
        Ok(links)
    }
}

fn element_text(node: Node<'_, '_>) -> String {
    node.descendants()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect()
}

fn layout(value: &str) -> Result<Layout> {
    match value {
        "pre-paginated" => Ok(Layout::PrePaginated),
        "reflowable" => Ok(Layout::Reflowable),
        _ => Err(Invalid),
    }
}

fn spread(value: &str) -> Result<Spread> {
    match value {
        "auto" => Ok(Spread::Auto),
        "none" => Ok(Spread::None),
        "both" => Ok(Spread::Both),
        "landscape" => Ok(Spread::Landscape),
        "portrait" => Ok(Spread::Portrait),
        _ => Err(Invalid),
    }
}

pub(super) fn target(base: &str, href: &str) -> Result<(String, Option<String>)> {
    let (path, fragment) = match href.split_once('#') {
        Some((path, fragment)) => (path, Some(decode(fragment)?)),
        None => (href, None),
    };
    let path = if path.is_empty() {
        base.to_owned()
    } else {
        resolve(base, path)?
    };
    Ok((path, fragment))
}

// Resolve local URLs once. Encoded separators must never create path segments.
pub(super) fn resolve(base: &str, href: &str) -> Result<String> {
    if href.contains(['?', '#', ':']) {
        return Err(Error::Unsupported);
    }
    let mut path = base
        .rsplit_once('/')
        .map_or(String::new(), |(dir, _)| dir.to_owned());
    for segment in href.split('/') {
        let part = decode(segment)?;
        match part.as_str() {
            "" => return Err(Error::InvalidPath),
            "." => continue,
            ".." => {
                if path.is_empty() {
                    return Err(Error::InvalidPath);
                }
                path.truncate(path.rfind('/').unwrap_or(0));
            }
            s if s.contains(['/', '\\', ':']) || s.chars().any(char::is_control) => {
                return Err(Error::InvalidPath);
            }
            _ => {
                if !path.is_empty() {
                    path.push('/')
                }
                path.push_str(&part);
            }
        }
    }
    if path.is_empty() {
        return Err(Error::InvalidPath);
    }
    Ok(path)
}

fn decode(s: &str) -> Result<String> {
    let mut result = Vec::new();
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut digit = || {
                bytes
                    .next()
                    .and_then(|b| (b as char).to_digit(16))
                    .ok_or(Error::InvalidPath)
            };
            result.push((digit()? * 16 + digit()?) as u8);
        } else {
            result.push(b)
        }
    }
    String::from_utf8(result).map_err(|_| Error::InvalidPath)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGE: &str = r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
      <manifest>
        <item id="x" href="../text/a%20b.xhtml" media-type="application/xhtml+xml"/>
        <item id="n" href="nav.xhtml" properties="nav scripted" media-type="application/xhtml+xml"/>
      </manifest>
      <spine page-progression-direction="rtl">
        <itemref idref="x" linear="no"/>
        <itemref idref="x"/>
        <itemref idref="x"/>
      </spine>
    </package>"#;

    #[test]
    fn rtl_does_not_reverse_logical_order_or_merge_occurrences() {
        let pkg = Package::parse(
            "EPUB/opf/book.opf",
            PACKAGE.as_bytes(),
            None,
            Options::default(),
        )
        .unwrap();
        assert_eq!(pkg.progression, Progression::Rtl);
        assert_eq!(pkg.manifest["x"].path, "EPUB/text/a b.xhtml");
        let linear: Vec<_> = pkg
            .spine
            .iter()
            .filter(|o| o.linear)
            .map(|o| o.id)
            .collect();
        assert_eq!(linear, [OccurrenceId(1), OccurrenceId(2)]);
        let toc=pkg.toc(br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:e="http://www.idpf.org/2007/ops">
         <body><nav e:type="toc"><ol><li><span>Part</span><ol><li>
         <a href="../text/a%20b.xhtml#sec%201">A <b>chapter</b></a>
         </li></ol></li></ol></nav></body></html>"#).unwrap();
        assert_eq!(
            toc,
            [TocLink {
                label: "A chapter".into(),
                depth: 1,
                occurrence: OccurrenceId(1),
                fragment: Some("sec 1".into())
            }]
        );
    }

    #[test]
    fn rootfile_defaults_to_first_and_is_not_a_url() {
        let file = rootfile(
            br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
            <rootfiles>
             <rootfile full-path="first%20.opf" media-type="application/oebps-package+xml"/>
             <rootfile full-path="second.opf" media-type="application/oebps-package+xml"/>
            </rootfiles></container>"#,
        )
        .unwrap();
        assert_eq!(file, ("first%20.opf".into(), true));
        for invalid in [
            "a\\b.opf",
            "/a.opf",
            "a/",
            "a//b.opf",
            ".",
            "..",
            "a/./b.opf",
            "a/../b.opf",
        ] {
            let xml = format!(
                r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
                <rootfiles>
                 <rootfile full-path="{invalid}" media-type="application/oebps-package+xml"/>
                </rootfiles></container>"#
            );
            assert_eq!(
                rootfile(xml.as_bytes()),
                Err(Error::InvalidPath),
                "{invalid}"
            );
        }
    }

    #[test]
    fn rejects_ambiguous_or_unresolved_resources_and_unsafe_xml() {
        for (from, to) in [
            ("idref=\"x\"", "idref=\"missing\""),
            ("id=\"n\"", "id=\"x\""),
            ("nav scripted", "scripted"),
            ("nav.xhtml", "../text/a%20b.xhtml"),
            ("http://www.idpf.org/2007/opf", "wrong"),
        ] {
            let text = PACKAGE.replace(from, to);
            assert!(matches!(
                Package::parse("EPUB/opf/p.opf", text.as_bytes(), None, Options::default()),
                Err(Error::InvalidPublication)
            ));
        }
        let deep = format!("{}{}", "<a>".repeat(129), "</a>".repeat(129));
        assert!(matches!(xml(deep.as_bytes()), Err(Error::LimitExceeded)));
        assert!(xml(br#"<!DOCTYPE a [<!ENTITY b "bad">]><a>&b;</a>"#).is_err());
    }

    #[test]
    fn rejects_paths_outside_the_container_and_encoded_delimiters() {
        for path in [
            "../../x",
            "%2e%2e/../x",
            "a%2fb",
            "%5cx",
            "//host",
            "/x",
            "https://host/x",
            "a%",
            "a%00b",
        ] {
            assert!(resolve("a/p.opf", path).is_err(), "{path}");
        }
        assert_eq!(resolve("a/p.opf", "./%252f.xhtml").unwrap(), "a/%2f.xhtml");
    }

    #[test]
    fn parses_primary_dc_metadata_and_handles_missing_metadata() {
        let minimal = Package::parse(
            "EPUB/opf/book.opf",
            PACKAGE.as_bytes(),
            None,
            Options::default(),
        )
        .unwrap();
        assert_eq!(minimal.metadata, Metadata::default());

        let with_meta = r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
          <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
            <dc:title>   </dc:title>
            <dc:title>  The Moon &amp; Stars  </dc:title>
            <dc:title>Secondary Title</dc:title>
            <dc:language>  zh-Hans-CN  </dc:language>
            <dc:language>en-US</dc:language>
          </metadata>
          <manifest>
            <item id="x" href="../text/a%20b.xhtml" media-type="application/xhtml+xml"/>
            <item id="n" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>
          </manifest>
          <spine><itemref idref="x"/></spine>
        </package>"#;
        let pkg = Package::parse(
            "EPUB/opf/book.opf",
            with_meta.as_bytes(),
            None,
            Options::default(),
        )
        .unwrap();
        assert_eq!(pkg.metadata.title.as_deref(), Some("The Moon & Stars"));
        assert_eq!(pkg.metadata.language.as_deref(), Some("zh-Hans-CN"));
    }

    #[test]
    fn rejects_invalid_or_empty_dc_language() {
        for bad in ["", "   ", "en_US", "not a tag", "123", "en--US"] {
            let xml_text = format!(
                r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
                  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
                    <dc:language>{bad}</dc:language>
                  </metadata>
                  <manifest>
                    <item id="x" href="a.xhtml" media-type="application/xhtml+xml"/>
                    <item id="n" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>
                  </manifest>
                  <spine><itemref idref="x"/></spine>
                </package>"#
            );
            assert!(
                matches!(
                    Package::parse(
                        "EPUB/book.opf",
                        xml_text.as_bytes(),
                        None,
                        Options::default(),
                    ),
                    Err(Error::InvalidPublication)
                ),
                "expected InvalidPublication for dc:language={bad:?}"
            );
        }
    }
}
