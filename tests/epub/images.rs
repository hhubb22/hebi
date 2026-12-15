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

#[test]
fn text_chapter_rejects_oversized_jpeg_after_many_com_segments_and_omits_unreadable_headers() {
    let mut huge_jpeg = Vec::from(&b"\xff\xd8"[..]);
    for _ in 0..1025 {
        huge_jpeg.extend_from_slice(b"\xff\xfe\x00\x02");
    }
    huge_jpeg.extend_from_slice(b"\xff\xc0\x00\x0b\x08\x4e\x20\x4e\x20\x01\x01\x11\x00\xff\xd9");

    let oversized = chapter_book(
        r#"<item id="x" href="chapter.xhtml" media-type="application/xhtml+xml" fallback="safe"/>
        <item id="safe" href="safe.xhtml" media-type="application/xhtml+xml"/>
        <item id="huge" href="huge.jpg" media-type="image/jpeg"/>"#,
        r#"<itemref idref="x"/>"#,
        &[
            (
                CHAPTER,
                br#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body><p>x</p><img src="huge.jpg"/></body></html>"#,
            ),
            ("EPUB/huge.jpg", &huge_jpeg),
            (
                "EPUB/safe.xhtml",
                br#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body>Fallback</body></html>"#,
            ),
        ],
    );
    let c = Cancellation::default();
    let book = Container::open(&oversized, Limits::default(), &c).unwrap();
    let p = Publication::open(&book, &c).unwrap();
    let session = public_session();
    let access = Access::Public(&session);
    let mut view = p.static_view(access).unwrap();
    assert_eq!(
        view.mount(access, OccurrenceId(0), &c).unwrap_err(),
        ChapterError::Epub(Error::LimitExceeded)
    );

    let truncated_in_text = sample(
        r#"<p>x</p><img src="img.png"/>"#,
        b"\x89PNG\r\n\x1a\n",
        false,
        false,
    );
    let book = Container::open(&truncated_in_text, Limits::default(), &c).unwrap();
    let p = Publication::open(&book, &c).unwrap();
    let mut view = p.static_view(access).unwrap();
    let id = view.mount(access, OccurrenceId(0), &c).unwrap();
    let chapter = view.chapter(access, id).unwrap();
    assert!(chapter.assets.is_empty());
    assert_eq!(chapter.missing["EPUB/img.png"], Missing::Encoding);

    let truncated_image_only = sample(
        r#"<img src="img.png"/>"#,
        b"\x89PNG\r\n\x1a\n",
        false,
        false,
    );
    let book = Container::open(&truncated_image_only, Limits::default(), &c).unwrap();
    let p = Publication::open(&book, &c).unwrap();
    let mut view = p.static_view(access).unwrap();
    assert_eq!(
        view.mount(access, OccurrenceId(0), &c).unwrap_err(),
        ChapterError::Unavailable(Missing::Encoding)
    );
}
