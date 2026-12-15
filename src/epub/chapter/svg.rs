//! Recognize only an origin-aligned bitmap filling a finite SVG viewBox.
//! The host receives a regenerated XHTML image, never any SVG source.

use super::*;
use roxmltree::Node;

pub(super) const SVG: &str = "http://www.w3.org/2000/svg";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

pub(super) struct Cover<'a> {
    pub href: &'a str,
    pub size: (u32, u32),
    pub fit: &'static str,
    pub alt: String,
    pub role: Option<&'a str>,
    pub aria_labelledby: Option<&'a str>,
    pub aria_describedby: Option<&'a str>,
    pub aria_hidden: Option<&'a str>,
    pub aria_roledescription: Option<&'a str>,
    pub lang: Option<&'a str>,
    pub xml_lang: Option<&'a str>,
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
            || attr.namespace() == Some(XML) && attr.name() == "lang" && allowed.contains(&"lang")
        {
            continue;
        }
        return Err(unsupported());
    }
    Ok(())
}

fn normalize_text(raw: &str) -> Option<String> {
    let mut out = String::new();
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    (!out.is_empty()).then_some(out)
}

fn text_element(node: Node<'_, '_>) -> Result<Option<String>> {
    attributes(node, &["id", "lang"])?;
    let mut raw = String::new();
    for child in node.children() {
        if child.is_element() {
            return Err(unsupported());
        }
        if let Some(text) = child.text() {
            raw.push_str(text);
        }
    }
    Ok(normalize_text(&raw))
}

fn pick_attr<'a>(
    root: Node<'a, '_>,
    image: Node<'a, '_>,
    ns: Option<&str>,
    name: &str,
) -> Option<&'a str> {
    match ns {
        Some(uri) => root
            .attribute((uri, name))
            .or_else(|| image.attribute((uri, name))),
        None => root.attribute(name).or_else(|| image.attribute(name)),
    }
}

fn is_decorative_role(role: Option<&str>) -> bool {
    role.is_some_and(|value| {
        value
            .split_whitespace()
            .any(|token| matches!(token, "presentation" | "none"))
    })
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
            "role",
            "aria-label",
            "aria-labelledby",
            "aria-describedby",
            "aria-hidden",
            "aria-roledescription",
            "lang",
        ],
    )?;
    let mut image = None;
    let mut svg_title = None;
    let mut svg_desc = None;
    for child in root.children() {
        if child.is_text() {
            if !child.text().unwrap_or_default().trim().is_empty() {
                return Err(unsupported());
            }
            continue;
        }
        if !child.is_element() {
            continue;
        }
        if child.has_tag_name((SVG, "image")) {
            if image.is_some() {
                return Err(unsupported());
            }
            image = Some(child);
        } else if child.has_tag_name((SVG, "title")) {
            let text = text_element(child)?;
            if svg_title.is_none() {
                svg_title = text;
            }
        } else if child.has_tag_name((SVG, "desc")) {
            let text = text_element(child)?;
            if svg_desc.is_none() {
                svg_desc = text;
            }
        } else {
            return Err(unsupported());
        }
    }
    let image = image.ok_or_else(unsupported)?;
    let mut img_title = None;
    let mut img_desc = None;
    for child in image.children() {
        if child.is_text() {
            if !child.text().unwrap_or_default().trim().is_empty() {
                return Err(unsupported());
            }
            continue;
        }
        if !child.is_element() {
            continue;
        }
        if child.has_tag_name((SVG, "title")) {
            let text = text_element(child)?;
            if img_title.is_none() {
                img_title = text;
            }
        } else if child.has_tag_name((SVG, "desc")) {
            let text = text_element(child)?;
            if img_desc.is_none() {
                img_desc = text;
            }
        } else {
            return Err(unsupported());
        }
    }
    attributes(
        image,
        &[
            "x",
            "y",
            "width",
            "height",
            "href",
            "preserveAspectRatio",
            "role",
            "aria-label",
            "aria-labelledby",
            "aria-describedby",
            "aria-hidden",
            "aria-roledescription",
            "lang",
        ],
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
    let role = pick_attr(root, image, None, "role");
    let aria_labelledby = pick_attr(root, image, None, "aria-labelledby");
    let aria_describedby = pick_attr(root, image, None, "aria-describedby");
    let aria_hidden = pick_attr(root, image, None, "aria-hidden");
    let aria_roledescription = pick_attr(root, image, None, "aria-roledescription");
    let lang = pick_attr(root, image, None, "lang");
    let xml_lang = pick_attr(root, image, Some(XML), "lang");
    let decorative = aria_hidden == Some("true")
        || image.attribute("aria-hidden") == Some("true")
        || is_decorative_role(role)
        || is_decorative_role(image.attribute("role"));
    let alt = if decorative {
        String::new()
    } else if let Some(label) = root
        .attribute("aria-label")
        .and_then(normalize_text)
        .or_else(|| image.attribute("aria-label").and_then(normalize_text))
    {
        label
    } else {
        let title = svg_title.or(img_title);
        let desc = svg_desc.or(img_desc);
        match (title, desc) {
            (Some(t), Some(d)) if t != d => format!("{t}: {d}"),
            (Some(t), _) => t,
            (None, Some(d)) => d,
            (None, None) => String::new(),
        }
    };
    Ok(Cover {
        href,
        size,
        fit,
        alt,
        role,
        aria_labelledby,
        aria_describedby,
        aria_hidden,
        aria_roledescription,
        lang,
        xml_lang,
    })
}

#[cfg(test)]
mod tests {
    use super::cover;

    fn parse(xml: &str) -> roxmltree::Document<'_> {
        roxmltree::Document::parse(xml).unwrap()
    }

    #[test]
    fn alt_precedence_and_whitespace_normalization() {
        let doc = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200" aria-label="  SVG   Label ">
                <title>Title Text</title>
                <desc>Desc Text</desc>
                <image width="100" height="200" href="img.png" aria-label="Image Label"/>
            </svg>"#,
        );
        let c = cover(doc.root_element()).unwrap();
        assert_eq!(c.alt, "SVG Label");

        let doc = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200">
                <title>Title Text</title>
                <image width="100" height="200" href="img.png" aria-label="  Image  Label "/>
            </svg>"#,
        );
        let c = cover(doc.root_element()).unwrap();
        assert_eq!(c.alt, "Image Label");

        let doc = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200">
                <title>  Cover   Title </title>
                <desc>  Detailed
                    description </desc>
                <image width="100" height="200" href="img.png"/>
            </svg>"#,
        );
        let c = cover(doc.root_element()).unwrap();
        assert_eq!(c.alt, "Cover Title: Detailed description");

        let doc = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200">
                <title>Same</title>
                <desc>Same</desc>
                <image width="100" height="200" href="img.png"/>
            </svg>"#,
        );
        let c = cover(doc.root_element()).unwrap();
        assert_eq!(c.alt, "Same");

        let doc = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200">
                <image width="100" height="200" href="img.png">
                    <desc>Image desc only</desc>
                </image>
            </svg>"#,
        );
        let c = cover(doc.root_element()).unwrap();
        assert_eq!(c.alt, "Image desc only");
    }

    #[test]
    fn decorative_overrides_alt_and_rejects_nested_elements_in_title() {
        let doc = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200" aria-hidden="true">
                <title>Ignored</title>
                <image width="100" height="200" href="img.png"/>
            </svg>"#,
        );
        let c = cover(doc.root_element()).unwrap();
        assert_eq!(c.alt, "");
        assert_eq!(c.aria_hidden, Some("true"));

        let doc = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200" role="presentation">
                <title>Ignored</title>
                <image width="100" height="200" href="img.png"/>
            </svg>"#,
        );
        let c = cover(doc.root_element()).unwrap();
        assert_eq!(c.alt, "");
        assert_eq!(c.role, Some("presentation"));

        let bad = parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200">
                <title>Bad <script/></title>
                <image width="100" height="200" href="img.png"/>
            </svg>"#,
        );
        assert!(cover(bad.root_element()).is_err());
    }
}
