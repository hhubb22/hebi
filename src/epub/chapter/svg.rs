//! Recognize only an origin-aligned bitmap filling a finite SVG viewBox.
//! The host receives a regenerated XHTML image, never any SVG source.

use super::*;
use roxmltree::Node;

pub(super) const SVG: &str = "http://www.w3.org/2000/svg";
const XLINK: &str = "http://www.w3.org/1999/xlink";

pub(super) struct Cover<'a> {
    pub href: &'a str,
    pub size: (u32, u32),
    pub fit: &'static str,
}

fn unsupported() -> Error {
    Error::Unavailable(Missing::MediaType("image/svg+xml".into()))
}

fn length(value: &str) -> Result<u32> {
    let n = value.strip_suffix("px").unwrap_or(value);
    n.parse().ok().filter(|&n| n > 0).ok_or_else(unsupported)
}

fn attributes(node: Node<'_, '_>, allowed: &[&str]) -> Result<()> {
    for attr in node.attributes() {
        if attr.namespace().is_none() && allowed.contains(&attr.name())
            || attr.namespace() == Some(XLINK) && attr.name() == "href" && allowed.contains(&"href")
        {
            continue;
        }
        return Err(unsupported());
    }
    Ok(())
}

pub(super) fn cover<'a>(root: Node<'a, '_>) -> Result<Cover<'a>> {
    if !root.has_tag_name((SVG, "svg")) {
        return Err(unsupported());
    }
    attributes(
        root,
        &[
            "id",
            "version",
            "width",
            "height",
            "viewBox",
            "preserveAspectRatio",
        ],
    )?;
    let mut children = root.children().filter(Node::is_element);
    let image = children
        .next()
        .filter(|node| node.has_tag_name((SVG, "image")))
        .ok_or_else(unsupported)?;
    if children.next().is_some()
        || image.children().any(|child| child.is_element())
        || root
            .descendants()
            .any(|n| n.is_text() && !n.text().unwrap_or_default().trim().is_empty())
    {
        return Err(unsupported());
    }
    attributes(
        image,
        &["x", "y", "width", "height", "href", "preserveAspectRatio"],
    )?;
    for key in ["x", "y"] {
        if !matches!(image.attribute(key), None | Some("0" | "0px" | "0%")) {
            return Err(unsupported());
        }
    }
    let size = if let Some(raw) = root.attribute("viewBox") {
        let mut fields = raw
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty());
        if fields.next() != Some("0") || fields.next() != Some("0") {
            return Err(unsupported());
        }
        let w = length(fields.next().ok_or_else(unsupported)?)?;
        let h = length(fields.next().ok_or_else(unsupported)?)?;
        if fields.next().is_some() {
            return Err(unsupported());
        }
        (w, h)
    } else {
        (
            length(root.attribute("width").ok_or_else(unsupported)?)?,
            length(root.attribute("height").ok_or_else(unsupported)?)?,
        )
    };
    if size.0 > 16384 || size.1 > 16384 || size.0 * size.1 > 16 << 20 {
        return Err(EpubError::LimitExceeded.into());
    }
    for (name, dimension) in [("width", size.0), ("height", size.1)] {
        for value in [
            root.attribute(name).unwrap_or("100%"),
            image.attribute(name).ok_or_else(unsupported)?,
        ] {
            if value != "100%" && length(value)? != dimension {
                return Err(unsupported());
            }
        }
    }
    let mut fit = "contain";
    for node in [root, image] {
        match node.attribute("preserveAspectRatio") {
            None | Some("xMidYMid" | "xMidYMid meet") => (),
            // The output viewport already follows the root viewBox ratio.
            Some("none") if node == root => (),
            Some("none") => fit = "fill",
            _ => return Err(unsupported()),
        }
    }
    let mut links = image.attributes().filter(|attr| attr.name() == "href");
    let href = links.next().ok_or_else(unsupported)?.value();
    if links.next().is_some() {
        return Err(unsupported());
    }
    Ok(Cover { href, size, fit })
}
