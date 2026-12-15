use super::*;
use hebi::{
    epub::cfi::Index,
    locator::{Anchor, Identity, Locator, Record, Resolution, Revision, Unit},
};

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100%" height="100%" viewBox="0 0 400 600" preserveAspectRatio="xMidYMid meet">
    <image width="400" height="600" xlink:href="img.png"/>
</svg>"#;
// Header-only control for the static resource boundary. Browser tests use real pixels.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\x90\0\0\x02\x58";

fn sample(body: &str, png: &[u8], standalone: bool, fallback: bool) -> MemorySource {
    let (mime, content) = if standalone {
        ("image/svg+xml", body.to_owned())
    } else {
        (
            "application/xhtml+xml",
            format!(
                r#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body>{body}</body></html>"#
            ),
        )
    };
    let fallback = if fallback { r#" fallback="safe""# } else { "" };
    chapter_book(
        &format!(r#"<item id="x" href="chapter.xhtml" media-type="{mime}"{fallback}/>
        <item id="safe" href="safe.xhtml" media-type="application/xhtml+xml"/>
        <item id="img" href="img.png" media-type="image/png"/>"#),
        r#"<itemref idref="x"/><itemref idref="x" id="again"/>"#,
        &[
            (CHAPTER, content.as_bytes()),
            ("EPUB/img.png", png),
            ("EPUB/safe.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body>Fallback</body></html>"#),
        ],
    )
}

#[test]
fn chapter_progress_keeps_occurrence_member_and_verified_revision() {
    for (body, standalone, fallback) in [
        (SVG, false, false),
        (SVG, true, false),
        (&SVG.replace("xMidYMid meet", "none"), false, false),
        (r#" <img src="img.png" alt="Cover"/> "#, false, false),
        (
            r#"<svg xmlns="http://www.w3.org/2000/svg"><path/></svg>"#,
            false,
            true,
        ),
    ] {
        let source = sample(body, PNG, standalone, fallback);
        let c = Cancellation::default();
        let book = Container::open(&source, Limits::default(), &c).unwrap();
        let p = Publication::open(&book, &c).unwrap();
        let session = public_session();
        let access = Access::Public(&session);
        let mut view = p.static_view(access).unwrap();
        let id = view.mount(access, OccurrenceId(1), &c).unwrap();
        let chapter = view.chapter(access, id).unwrap();
        if fallback {
            assert_eq!(chapter.path, "EPUB/safe.xhtml");
            assert_eq!(Index::new(&p, chapter, &c).err(), Some(Error::Unsupported));
        } else {
            assert_eq!(chapter.path, CHAPTER);
            assert!(chapter.texts.iter().all(|t| t.text.trim().is_empty()));
            assert_eq!(chapter.assets.len(), 1);
            assert_eq!(chapter.assets.values().next().unwrap().bytes, PNG);
            assert!(chapter.xhtml.contains("src=\"hebi-resource:"));
            assert!(!chapter.xhtml.contains("svg"));
            if body == SVG {
                assert!(
                    chapter
                        .xhtml
                        .contains("aspect-ratio:400/600;object-fit:contain")
                );
            }
        }
        let identity = Identity {
            document_id: "sample".into(),
            revision: Revision::Stable("digest".into()),
        };
        let loc = Locator {
            identity: identity.clone(),
            anchor: p.chapter_anchor(chapter, &c).unwrap(),
            context: None,
        };
        assert!(matches!(&loc.anchor, Anchor::Epub { cfi, start, end: None }
            if cfi == "epubcfi(/6/4[again])" && start.occurrence == 1
                && start.resource == chapter.path && start.node_path.is_empty() && start.unit == Unit::ChildIndex));
        view.unmount();
        let Record::V1(saved) = Locator::decode(&loc.encode().unwrap()).unwrap() else {
            panic!()
        };
        let hits = p.cfi_candidates(&saved, &identity, &c).unwrap();
        assert_eq!(
            saved.resolve(&identity, &hits),
            Resolution::Exact(&loc.anchor)
        );
        let mut stripped = saved.clone();
        if let Anchor::Epub { cfi, .. } = &mut stripped.anchor {
            *cfi = "epubcfi(/6/4)".to_owned();
        }
        assert_eq!(p.cfi_candidates(&stripped, &identity, &c).unwrap().len(), 1);
        let mut other = identity.clone();
        other.revision = Revision::Stable("edited".into());
        assert!(p.cfi_candidates(&saved, &other, &c).unwrap().is_empty());
        for i in 0..5 {
            let mut changed = saved.clone();
            let Anchor::Epub { start, cfi, .. } = &mut changed.anchor else {
                panic!()
            };
            match i {
                0 => start.occurrence = 0,
                1 => start.resource.push('x'),
                2 => start.offset = 1,
                3 => *cfi = "epubcfi(/6/4[other])".to_owned(),
                _ => cfi.push('!'),
            }
            assert!(
                p.cfi_candidates(&changed, &identity, &c)
                    .unwrap()
                    .is_empty()
            );
        }
    }
}

#[test]
fn reject_unsafe_or_unrepresentable_images_and_never_fallback_on_limit() {
    let mount = |body: &str, png: &[u8], fallback| {
        let source = sample(body, png, false, fallback);
        let c = Cancellation::default();
        let book = Container::open(&source, Limits::default(), &c).unwrap();
        let p = Publication::open(&book, &c).unwrap();
        let session = public_session();
        let access = Access::Public(&session);
        let mut view = p.static_view(access).unwrap();
        view.mount(access, OccurrenceId(0), &c).unwrap_err()
    };
    for replacement in ["<script/>", "<path/>", "<image/>", "<foreignObject/>"] {
        assert_eq!(
            mount(
                &SVG.replace("</svg>", &format!("{replacement}</svg>")),
                PNG,
                false
            ),
            ChapterError::Unavailable(Missing::MediaType("image/svg+xml".into()))
        );
    }
    for (path, reason) in [
        ("https://outside.test/img.png", Error::Unsupported),
        ("../../outside.png", Error::InvalidPath),
    ] {
        assert_eq!(
            mount(&SVG.replace("img.png", path), PNG, true),
            ChapterError::Epub(reason)
        );
    }
    for bad in [
        SVG.replace("<image", "<image onload=\"run()\""),
        SVG.replace("<image", "<image transform=\"scale(2)\""),
        SVG.replace("400 600", "0 600"),
        SVG.replace("400 600", "500 600"),
    ] {
        mount(&bad, PNG, false);
    }
    assert_eq!(
        mount(SVG, b"\x89PNG\r\n\x1a\n", false),
        ChapterError::Unavailable(Missing::Encoding)
    );
    for (body, png) in [
        (SVG.replace("400", "99999"), PNG),
        (
            SVG.to_owned(),
            &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x20\0\0\0\x20\0"[..],
        ),
    ] {
        assert_eq!(
            mount(&body, png, true),
            ChapterError::Epub(Error::LimitExceeded)
        );
    }
}

#[test]
fn inline_cover_keeps_real_text_indices() {
    let source = sample(&format!("Before{SVG}<p>After</p>"), PNG, false, false);
    let c = Cancellation::default();
    let book = Container::open(&source, Limits::default(), &c).unwrap();
    let p = Publication::open(&book, &c).unwrap();
    let session = public_session();
    let access = Access::Public(&session);
    let mut view = p.static_view(access).unwrap();
    let id = view.mount(access, OccurrenceId(0), &c).unwrap();
    let index = Index::new(&p, view.chapter(access, id).unwrap(), &c).unwrap();
    assert_eq!(index.text(), "BeforeAfter");
    assert!(index.parse("epubcfi(/6/2!/4/4/1:0)").is_some());
}

fn with_mounted<R>(
    body: &str,
    standalone: bool,
    f: impl FnOnce(&Publication<'_, '_>, &hebi::epub::chapter::Chapter) -> R,
) -> R {
    let source = sample(body, PNG, standalone, false);
    let c = Cancellation::default();
    let book = Container::open(&source, Limits::default(), &c).unwrap();
    let p = Publication::open(&book, &c).unwrap();
    let session = public_session();
    let access = Access::Public(&session);
    let mut view = p.static_view(access).unwrap();
    let id = view.mount(access, OccurrenceId(0), &c).unwrap();
    f(&p, view.chapter(access, id).unwrap())
}

#[test]
fn accessible_svg_covers_map_metadata_to_img_alt_and_keep_texts_empty() {
    let cases = [
        (
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" id="cover" role="img" viewBox="0 0 400 600" aria-labelledby="cap" aria-describedby="note" xml:lang="en">
                <title>  The   &lt;Great&gt; &amp; &quot;Final&quot; Cover </title>
                <desc>  A ship at sea  </desc>
                <image width="400" height="600" xlink:href="img.png"/>
            </svg>"#,
            "The <Great> & \"Final\" Cover: A ship at sea",
            Some("img"),
            Some("cap"),
            Some("note"),
            None,
        ),
        (
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 400 600" aria-label="  SVG   Label ">
                <title>Title</title>
                <image width="400" height="600" xlink:href="img.png" aria-label="Image Label"/>
            </svg>"#,
            "SVG Label",
            None,
            None,
            None,
            None,
        ),
        (
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 400 600">
                <title>Title</title>
                <image width="400" height="600" xlink:href="img.png" aria-label="Image Label"/>
            </svg>"#,
            "Image Label",
            None,
            None,
            None,
            None,
        ),
        (
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 400 600">
                <image width="400" height="600" xlink:href="img.png">
                    <title>Nested Title</title>
                </image>
            </svg>"#,
            "Nested Title",
            None,
            None,
            None,
            None,
        ),
    ];

    for (svg_markup, expected_alt, expected_role, expected_lb, expected_db, expected_hidden) in
        cases
    {
        for standalone in [false, true] {
            with_mounted(svg_markup, standalone, |_p, chapter| {
                assert!(
                    chapter.texts.iter().all(|t| t.text.trim().is_empty()),
                    "image-only SVG cover must not push text into chapter.texts"
                );
                assert!(!chapter.xhtml.contains("<svg"));
                assert!(!chapter.xhtml.contains("</svg"));
                let dom = roxmltree::Document::parse(&chapter.xhtml).unwrap();
                let img = dom.descendants().find(|n| n.has_tag_name("img")).unwrap();
                assert_eq!(img.attribute("alt"), Some(expected_alt));
                assert_eq!(img.attribute("role"), expected_role);
                assert_eq!(img.attribute("aria-labelledby"), expected_lb);
                assert_eq!(img.attribute("aria-describedby"), expected_db);
                assert_eq!(img.attribute("aria-hidden"), expected_hidden);
            });
        }
    }
}

#[test]
fn decorative_svg_covers_emit_empty_alt_and_preserve_decorative_attrs() {
    let cases = [
        (
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 400 600" aria-hidden="true">
                <title>Should not appear</title>
                <image width="400" height="600" xlink:href="img.png"/>
            </svg>"#,
            None,
            Some("true"),
        ),
        (
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 400 600" role="presentation">
                <title>Should not appear</title>
                <image width="400" height="600" xlink:href="img.png"/>
            </svg>"#,
            Some("presentation"),
            None,
        ),
        (
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 400 600">
                <image width="400" height="600" xlink:href="img.png" role="none"/>
            </svg>"#,
            Some("none"),
            None,
        ),
    ];

    for (svg_markup, expected_role, expected_hidden) in cases {
        for standalone in [false, true] {
            with_mounted(svg_markup, standalone, |_p, chapter| {
                assert!(chapter.texts.iter().all(|t| t.text.trim().is_empty()));
                assert!(!chapter.xhtml.contains("<svg"));
                let dom = roxmltree::Document::parse(&chapter.xhtml).unwrap();
                let img = dom.descendants().find(|n| n.has_tag_name("img")).unwrap();
                assert_eq!(img.attribute("alt"), Some(""));
                assert_eq!(img.attribute("role"), expected_role);
                assert_eq!(img.attribute("aria-hidden"), expected_hidden);
            });
        }
    }
}

#[test]
fn inline_accessible_svg_cover_preserves_cfi_and_rejects_unsafe_metadata() {
    let accessible_svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" id="hero" viewBox="0 0 400 600" role="img">
        <title>Hero Cover</title>
        <desc>Illustration</desc>
        <image width="400" height="600" xlink:href="img.png"/>
    </svg>"#;
    let c = Cancellation::default();
    with_mounted(
        &format!("Before{accessible_svg}<p>After</p>"),
        false,
        |p, chapter| {
            let index = Index::new(p, chapter, &c).unwrap();
            assert_eq!(index.text(), "BeforeAfter");
            assert!(index.parse("epubcfi(/6/2!/4/4/1:0)").is_some());
            assert!(chapter.fragments.contains_key("hero"));
            let dom = roxmltree::Document::parse(&chapter.xhtml).unwrap();
            let img = dom.descendants().find(|n| n.has_tag_name("img")).unwrap();
            assert_eq!(img.attribute("id"), Some("hero"));
            assert_eq!(img.attribute("alt"), Some("Hero Cover: Illustration"));
        },
    );

    let mount_err = |body: &str| {
        let source = sample(body, PNG, false, false);
        let book = Container::open(&source, Limits::default(), &c).unwrap();
        let p = Publication::open(&book, &c).unwrap();
        let session = public_session();
        let access = Access::Public(&session);
        let mut view = p.static_view(access).unwrap();
        view.mount(access, OccurrenceId(0), &c).unwrap_err()
    };
    for bad in [
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 600"><title>Bad<script/></title><image width="400" height="600" href="img.png"/></svg>"#,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 600"><desc onload="run()">Bad</desc><image width="400" height="600" href="img.png"/></svg>"#,
        r#"<svg xmlns="http://www.w3.org/2000/svg" xml:base="https://outside/" viewBox="0 0 400 600"><image width="400" height="600" href="img.png"/></svg>"#,
    ] {
        assert_eq!(
            mount_err(bad),
            ChapterError::Unavailable(Missing::MediaType("image/svg+xml".into()))
        );
    }
}

#[test]
fn sanitizer_preserves_safe_aria_and_table_attrs_and_strips_disallowed() {
    let body = r##"<section role="doc-chapter region" aria-labelledby="h1" aria-describedby="desc" aria-roledescription="chapter" aria-owns="notes" onclick="run()" data-unknown="x">
        <div id="h1" role="heading" aria-level="2" aria-current="page" aria-label="Chapter &amp; &quot;1&quot;">Title</div>
        <p id="desc" role="button" aria-live="assertive" aria-description="Summary" aria-details="det">Text</p>
        <a href="#note1" role="doc-noteref" aria-flowto="note1">1</a>
        <aside id="note1" role="doc-footnote" aria-hidden="false" aria-posinset="1" aria-setsize="2">Note</aside>
        <table role="table" aria-colcount="2" aria-rowcount="2">
            <thead>
                <tr aria-rowindex="1">
                    <th id="c1" scope="COL" abbr="Name" aria-colindex="1" aria-sort="ascending">Full Name</th>
                    <th id="c2" scope="invalid" abbr="Val" aria-colindex="2" aria-colspan="1">Value</th>
                </tr>
            </thead>
            <tbody>
                <tr aria-rowindex="2">
                    <th id="r1" scope="row" headers="c1" aria-rowspan="1">Row 1</th>
                    <td headers="r1 c2" scope="col" abbr="No" role="doc-chapter button">42</td>
                </tr>
            </tbody>
        </table>
    </section>"##;

    with_mounted(body, false, |_p, chapter| {
        assert!(!chapter.xhtml.contains("onclick"));
        assert!(!chapter.xhtml.contains("data-unknown"));
        assert!(!chapter.xhtml.contains("aria-live"));

        let dom = roxmltree::Document::parse(&chapter.xhtml).unwrap();
        let section = dom
            .descendants()
            .find(|n| n.has_tag_name("section"))
            .unwrap();
        assert_eq!(section.attribute("role"), Some("doc-chapter region"));
        assert_eq!(section.attribute("aria-labelledby"), Some("h1"));
        assert_eq!(section.attribute("aria-describedby"), Some("desc"));
        assert_eq!(section.attribute("aria-roledescription"), Some("chapter"));
        assert_eq!(section.attribute("aria-owns"), Some("notes"));
        assert_eq!(section.attribute("onclick"), None);
        assert_eq!(section.attribute("data-unknown"), None);

        let heading = dom.descendants().find(|n| n.has_tag_name("div")).unwrap();
        assert_eq!(heading.attribute("role"), Some("heading"));
        assert_eq!(heading.attribute("aria-level"), Some("2"));
        assert_eq!(heading.attribute("aria-current"), Some("page"));
        assert_eq!(heading.attribute("aria-label"), Some("Chapter & \"1\""));

        let p = dom.descendants().find(|n| n.has_tag_name("p")).unwrap();
        assert_eq!(p.attribute("role"), None);
        assert_eq!(p.attribute("aria-live"), None);
        assert_eq!(p.attribute("aria-description"), Some("Summary"));
        assert_eq!(p.attribute("aria-details"), Some("det"));

        let link = dom.descendants().find(|n| n.has_tag_name("a")).unwrap();
        assert_eq!(link.attribute("role"), Some("doc-noteref"));
        assert_eq!(link.attribute("aria-flowto"), Some("note1"));

        let aside = dom.descendants().find(|n| n.has_tag_name("aside")).unwrap();
        assert_eq!(aside.attribute("role"), Some("doc-footnote"));
        assert_eq!(aside.attribute("aria-hidden"), Some("false"));
        assert_eq!(aside.attribute("aria-posinset"), Some("1"));
        assert_eq!(aside.attribute("aria-setsize"), Some("2"));

        let table = dom.descendants().find(|n| n.has_tag_name("table")).unwrap();
        assert_eq!(table.attribute("role"), Some("table"));
        assert_eq!(table.attribute("aria-colcount"), Some("2"));
        assert_eq!(table.attribute("aria-rowcount"), Some("2"));

        let ths: Vec<_> = dom.descendants().filter(|n| n.has_tag_name("th")).collect();
        assert_eq!(ths.len(), 3);
        assert_eq!(ths[0].attribute("scope"), Some("col"));
        assert_eq!(ths[0].attribute("abbr"), Some("Name"));
        assert_eq!(ths[0].attribute("aria-colindex"), Some("1"));
        assert_eq!(ths[0].attribute("aria-sort"), Some("ascending"));

        assert_eq!(ths[1].attribute("scope"), None);
        assert_eq!(ths[1].attribute("abbr"), Some("Val"));
        assert_eq!(ths[1].attribute("aria-colspan"), Some("1"));

        assert_eq!(ths[2].attribute("scope"), Some("row"));
        assert_eq!(ths[2].attribute("headers"), Some("c1"));
        assert_eq!(ths[2].attribute("aria-rowspan"), Some("1"));

        let td = dom.descendants().find(|n| n.has_tag_name("td")).unwrap();
        assert_eq!(td.attribute("headers"), Some("r1 c2"));
        assert_eq!(td.attribute("scope"), None);
        assert_eq!(td.attribute("abbr"), None);
        assert_eq!(td.attribute("role"), None);
    });
}
