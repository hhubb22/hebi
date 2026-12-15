use super::*;
use crate::epub::publication::{HTML, child, target, xml};
use roxmltree::Node;
use std::fmt::Write;

fn viewport(head: Node<'_, '_>) -> Option<(u32, u32)> {
    let meta = head.children().find(|n| {
        n.has_tag_name((HTML, "meta"))
            && n.attribute("name")
                .is_some_and(|s| s.eq_ignore_ascii_case("viewport"))
    })?;
    let (mut width, mut height) = (None, None);
    for field in meta.attribute("content")?.split([',', ';']) {
        let Some((key, value)) = field.split_once('=') else {
            continue;
        };
        let dimension = value.trim().parse::<u32>().ok().filter(|n| *n > 0);
        match key.trim().to_ascii_lowercase().as_str() {
            "width" if width.is_none() => width = dimension,
            "height" if height.is_none() => height = dimension,
            _ => (),
        }
    }
    width.zip(height)
}

fn escape(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(c),
        }
    }
}

fn attribute(out: &mut String, name: &str, value: &str) {
    write!(out, " {name}=\"").unwrap();
    escape(out, value);
    out.push('"');
}

fn is_static_role(token: &str) -> bool {
    matches!(
        token,
        // WAI-ARIA landmark roles
        "banner"
            | "complementary"
            | "contentinfo"
            | "main"
            | "navigation"
            | "region"
            | "search"
            // WAI-ARIA document-structure roles
            | "article"
            | "blockquote"
            | "caption"
            | "code"
            | "definition"
            | "deletion"
            | "directory"
            | "document"
            | "emphasis"
            | "feed"
            | "figure"
            | "generic"
            | "group"
            | "heading"
            | "img"
            | "insertion"
            | "list"
            | "listitem"
            | "mark"
            | "math"
            | "none"
            | "note"
            | "paragraph"
            | "presentation"
            | "separator"
            | "strong"
            | "subscript"
            | "superscript"
            | "term"
            | "time"
            // WAI-ARIA static table roles
            | "table"
            | "rowgroup"
            | "row"
            | "columnheader"
            | "rowheader"
            | "cell"
            // Graphics-ARIA roles
            | "graphics-document"
            | "graphics-object"
            | "graphics-symbol"
            // DPUB-ARIA roles
            | "doc-abstract"
            | "doc-acknowledgments"
            | "doc-afterword"
            | "doc-appendix"
            | "doc-backlink"
            | "doc-biblioentry"
            | "doc-bibliography"
            | "doc-biblioref"
            | "doc-chapter"
            | "doc-colophon"
            | "doc-conclusion"
            | "doc-cover"
            | "doc-credit"
            | "doc-credits"
            | "doc-dedication"
            | "doc-endnote"
            | "doc-endnotes"
            | "doc-epigraph"
            | "doc-epilogue"
            | "doc-errata"
            | "doc-example"
            | "doc-footnote"
            | "doc-foreword"
            | "doc-glossary"
            | "doc-glossref"
            | "doc-index"
            | "doc-introduction"
            | "doc-noteref"
            | "doc-notice"
            | "doc-pagebreak"
            | "doc-pagefooter"
            | "doc-pageheader"
            | "doc-pagelist"
            | "doc-part"
            | "doc-preface"
            | "doc-prologue"
            | "doc-pullquote"
            | "doc-qna"
            | "doc-subtitle"
            | "doc-tip"
            | "doc-toc"
    )
}

fn valid_role(value: &str) -> bool {
    let mut tokens = value.split_whitespace().peekable();
    tokens.peek().is_some() && tokens.all(is_static_role)
}

// Regenerate markup from a positive list. Neither foreign namespaces nor
// unknown attributes (including xml:base, events and URL lists) pass through.
fn body_tag(name: &str) -> Option<&str> {
    match name {
        "article" | "aside" | "section" | "main" | "nav" | "header" | "footer" | "figure"
        | "figcaption" | "address" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "div" | "p"
        | "pre" | "blockquote" | "hr" | "br" | "wbr" | "span" | "a" | "abbr" | "b" | "bdi"
        | "bdo" | "cite" | "code" | "del" | "dfn" | "em" | "i" | "ins" | "kbd" | "mark" | "q"
        | "ruby" | "rb" | "rp" | "rt" | "rtc" | "s" | "samp" | "small" | "strong" | "sub"
        | "sup" | "time" | "u" | "var" | "ol" | "ul" | "li" | "dl" | "dt" | "dd" | "table"
        | "caption" | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td" | "img" => Some(name),
        "noscript" | "object" | "canvas" | "picture" | "audio" | "video" => Some("div"),
        _ => None,
    }
}

impl Build<'_> {
    pub(super) fn xhtml(&mut self, occurrence: OccurrenceId, item: &Resource) -> Result<Chapter> {
        let standalone = item.media_type == "image/svg+xml";
        if !standalone && item.media_type != "application/xhtml+xml" {
            return Err(Error::Unavailable(Missing::MediaType(
                item.media_type.clone(),
            )));
        }
        let scripted = item.properties.iter().any(|p| p == "scripted");
        self.omitted.script |= scripted;
        if scripted && item.fallback.is_some() {
            return Err(Error::Unavailable(Missing::Scripting));
        }
        let book = self.publication.book;
        let size = book.members[&item.path].size;
        self.charge(size)?;
        let bytes = self.publication.read_content(&item.path, self.cancel)?;
        self.charge((bytes.len() as u64).saturating_sub(size))?;
        let doc = xml(&bytes)?;
        let root = doc.root_element();
        // A rejected primary must leave no URLs available to its fallback.
        self.urls.clear();
        self.assets.clear();
        self.missing.clear();
        self.omitted.media_alias = false;
        let viewport = if standalone {
            Some(svg::cover(root)?.size)
        } else {
            self.check_xhtml(root, item, scripted)?
        };
        let entry = &self.publication.spine()[occurrence.0];
        if entry.layout == Layout::PrePaginated && viewport.is_none() {
            return Err(Error::Unavailable(Missing::Viewport));
        }
        let mut chapter = Chapter {
            occurrence,
            path: item.path.clone(),
            progression: self.publication.progression(),
            layout: entry.layout,
            spread: entry.spread,
            slot: entry.slot,
            viewport,
            xhtml: String::new(),
            texts: Vec::new(),
            fragments: BTreeMap::new(),
            links: Vec::new(),
            assets: BTreeMap::new(),
            missing: BTreeMap::new(),
        };
        if standalone {
            write!(
                chapter.xhtml,
                "<html xmlns=\"{HTML}\"><head></head><body style=\"margin:0\">"
            )
            .unwrap();
            self.emit(root, "img", &mut chapter, &mut Vec::new())?;
            chapter.xhtml.push_str("</body></html>");
        } else {
            self.emit(root, "html", &mut chapter, &mut Vec::new())?;
        }
        bitmap::check(
            &self.assets,
            chapter.texts.iter().all(|t| t.text.trim().is_empty()),
        )?;
        chapter.assets = std::mem::take(&mut self.assets);
        Ok(chapter)
    }

    fn check_xhtml(
        &mut self,
        root: Node<'_, '_>,
        item: &Resource,
        scripted: bool,
    ) -> Result<Option<(u32, u32)>> {
        if !root.has_tag_name((HTML, "html")) {
            return Err(EpubError::InvalidPublication.into());
        }
        let head = child(root, HTML, "head")?;
        let body = child(root, HTML, "body")?;
        let script = root.descendants().any(|n| n.has_tag_name((HTML, "script")));
        self.omitted.script |= script;
        if item.fallback.is_some() && script {
            return Err(Error::Unavailable(Missing::Scripting));
        }
        if scripted
            && !body
                .descendants()
                .any(|n| n.has_tag_name((HTML, "noscript")))
        {
            return Err(Error::Unavailable(Missing::Scripting));
        }
        if body
            .descendants()
            .any(|n| n.tag_name().namespace() == Some("http://www.w3.org/1998/Math/MathML"))
        {
            return Err(Error::Unavailable(Missing::MediaType(
                "application/mathml+xml".into(),
            )));
        }
        Ok(viewport(head))
    }

    fn emit(
        &mut self,
        node: Node<'_, '_>,
        tag: &str,
        chapter: &mut Chapter,
        path: &mut Vec<u32>,
    ) -> Result<()> {
        self.cancel.check().map_err(EpubError::from)?;
        let out = &mut chapter.xhtml;
        self.omitted.image |= tag == "img";
        write!(out, "<{tag}").unwrap();
        if tag == "html" {
            attribute(out, "xmlns", HTML);
        }
        let svg = node.tag_name().namespace() == Some(svg::SVG);
        if svg {
            let cover = svg::cover(node)?;
            resolve(&chapter.path, cover.href)?;
            let url = self
                .asset(&chapter.path, cover.href, Kind::Image)?
                .ok_or(Error::Unavailable(Missing::Member))?;
            self.charge(cover.alt.len() as u64)?;
            let (w, h) = cover.size;
            attribute(out, "src", &url);
            attribute(out, "alt", &cover.alt);
            if let Some(role) = cover.role.filter(|r| valid_role(r)) {
                attribute(out, "role", role);
            }
            for (name, val) in [
                ("aria-labelledby", cover.aria_labelledby),
                ("aria-describedby", cover.aria_describedby),
                ("aria-hidden", cover.aria_hidden),
                ("aria-roledescription", cover.aria_roledescription),
                ("lang", cover.lang),
                ("xml:lang", cover.xml_lang),
            ] {
                if let Some(v) = val {
                    attribute(out, name, v);
                }
            }
            let width = if chapter.layout == Layout::PrePaginated {
                "100%".to_owned()
            } else {
                format!("min(100%,calc(100vh * {w} / {h}))")
            };
            attribute(
                out,
                "style",
                &format!(
                    "display:block;margin:auto;width:{width};height:auto;aspect-ratio:{w}/{h};object-fit:{}",
                    cover.fit
                ),
            );
        }
        for attr in node.attributes().filter(|a| !svg || a.name() == "id") {
            let value = attr.value();
            match (attr.namespace(), attr.name()) {
                (None, "id") => {
                    self.charge((path.len() * 4) as u64)?;
                    if chapter
                        .fragments
                        .insert(value.to_owned(), path.clone())
                        .is_some()
                    {
                        return Err(EpubError::InvalidPublication.into());
                    }
                    attribute(out, "id", value);
                }
                (
                    None,
                    name @ ("class"
                    | "dir"
                    | "lang"
                    | "title"
                    | "alt"
                    | "height"
                    | "width"
                    | "colspan"
                    | "rowspan"
                    | "start"
                    | "aria-label"
                    | "aria-labelledby"
                    | "aria-describedby"
                    | "aria-description"
                    | "aria-details"
                    | "aria-hidden"
                    | "aria-level"
                    | "aria-roledescription"
                    | "aria-current"
                    | "aria-colcount"
                    | "aria-colindex"
                    | "aria-colspan"
                    | "aria-rowcount"
                    | "aria-rowindex"
                    | "aria-rowspan"
                    | "aria-posinset"
                    | "aria-setsize"
                    | "aria-sort"
                    | "aria-flowto"
                    | "aria-owns"),
                ) => attribute(out, name, value),
                (None, "role") if valid_role(value) => attribute(out, "role", value),
                (None, "scope") if tag == "th" => {
                    let lower = value.to_ascii_lowercase();
                    if matches!(lower.as_str(), "row" | "col" | "rowgroup" | "colgroup") {
                        attribute(out, "scope", &lower);
                    }
                }
                (None, "headers") if matches!(tag, "th" | "td") => attribute(out, "headers", value),
                (None, "abbr") if tag == "th" => attribute(out, "abbr", value),
                (Some("http://www.w3.org/XML/1998/namespace"), "lang") => {
                    attribute(out, "xml:lang", value)
                }
                (None, "style") => attribute(
                    out,
                    "style",
                    &self.declarations(&chapter.path, value, false)?,
                ),
                (None, "src") if tag == "img" => {
                    if let Some(url) = self.asset(&chapter.path, value, Kind::Image)? {
                        attribute(out, "src", &url);
                    }
                }
                (None, "href") if tag == "a" => {
                    self.charge(chapter.path.len() as u64)?;
                    let Ok((member, fragment)) = target(&chapter.path, value) else {
                        continue;
                    };
                    let occurrence = if value.starts_with('#') {
                        chapter.occurrence
                    } else if let Some(&id) = self.first.get(member.as_str()) {
                        id
                    } else {
                        continue;
                    };
                    attribute(out, "data-hebi-link", &chapter.links.len().to_string());
                    chapter.links.push(Link {
                        occurrence,
                        fragment,
                    });
                }
                _ => (),
            }
        }
        if matches!(tag, "img" | "br" | "hr" | "wbr") {
            out.push_str("/>");
            return Ok(());
        }
        out.push('>');
        for (index, child) in node.children().enumerate() {
            path.push(index as u32);
            if child.is_text() {
                let text = child.text().unwrap_or_default();
                escape(&mut chapter.xhtml, text);
                if tag != "html" && tag != "head" {
                    self.charge((path.len() * 4) as u64)?;
                    chapter.texts.push(SourceText {
                        path: path.clone(),
                        text: text.to_owned(),
                    });
                }
            } else if child.tag_name().namespace() == Some(svg::SVG) && tag != "head" {
                self.emit(child, "img", chapter, path)?;
            } else if child.tag_name().namespace() == Some(HTML) {
                let name = child.tag_name().name();
                match (tag, name) {
                    ("html", "head" | "body") => self.emit(child, name, chapter, path)?,
                    ("head", _) => self.head_item(child, chapter)?,
                    ("html", _) => chapter.xhtml.push_str("<!---->"),
                    _ => match body_tag(name) {
                        Some(tag) => self.emit(child, tag, chapter, path)?,
                        None => chapter.xhtml.push_str("<!---->"),
                    },
                }
            } else {
                // Keep XML child indices stable, including adjacent text runs.
                chapter.xhtml.push_str("<!---->");
            }
            path.pop();
        }
        write!(chapter.xhtml, "</{tag}>").unwrap();
        Ok(())
    }

    fn head_item(&mut self, node: Node<'_, '_>, chapter: &mut Chapter) -> Result<()> {
        let out = &mut chapter.xhtml;
        match node.tag_name().name() {
            "title" | "style" => {
                let tag = node.tag_name().name();
                let mut text = node
                    .children()
                    .filter(Node::is_text)
                    .filter_map(|n| n.text())
                    .collect::<String>();
                if tag == "style" {
                    text = self.sheet(&chapter.path, &text)?;
                }
                write!(out, "<{tag}>").unwrap();
                escape(out, &text);
                write!(out, "</{tag}>").unwrap();
            }
            "link"
                if node
                    .attribute("rel")
                    .is_some_and(|rel| rel.eq_ignore_ascii_case("stylesheet")) =>
            {
                let href = node.attribute("href").unwrap_or_default();
                if let Some(url) = self.asset(&chapter.path, href, Kind::Stylesheet)? {
                    write!(out, "<link rel=\"stylesheet\" href=\"{url}\"/>").unwrap();
                } else {
                    out.push_str("<!---->");
                }
            }
            "meta"
                if node
                    .attribute("name")
                    .is_some_and(|s| s.eq_ignore_ascii_case("viewport")) =>
            {
                if let Some((w, h)) = chapter.viewport {
                    write!(
                        out,
                        "<meta name=\"viewport\" content=\"width={w}, height={h}\"/>"
                    )
                    .unwrap();
                } else {
                    out.push_str("<!---->");
                }
            }
            _ => out.push_str("<!---->"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::valid_role;

    #[test]
    fn valid_role_allows_static_and_dpub_roles_and_rejects_widgets() {
        for allowed in [
            "navigation",
            "region",
            "heading",
            "img",
            "presentation",
            "none",
            "table",
            "columnheader",
            "rowheader",
            "cell",
            "graphics-document",
            "doc-chapter",
            "doc-footnote",
            "doc-noteref",
            "doc-backlink",
            "doc-cover",
            "doc-chapter region",
            "  doc-toc   navigation  ",
        ] {
            assert!(valid_role(allowed), "expected role {allowed:?} to be valid");
        }
        for disallowed in [
            "",
            "   ",
            "button",
            "dialog",
            "textbox",
            "link",
            "grid",
            "application",
            "alert",
            "doc-chapter button",
            "NAVIGATION",
            "unknown-role",
        ] {
            assert!(
                !valid_role(disallowed),
                "expected role {disallowed:?} to be rejected"
            );
        }
    }
}
