use super::*;
use hebi::{
    compat::{AssetKind, Cause, Diagnostics, Location, Mode, Options, Stage},
    epub::publication::TocSource,
};

fn book_with_ncx(ncx: Option<&str>) -> MemorySource {
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        (XML, br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
          <rootfiles><rootfile full-path="p.opf" media-type="application/oebps-package+xml"/></rootfiles>
        </container>"#),
        ("p.opf", br#"<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
          <manifest><item id="n" href="n.ncx" media-type="application/x-dtbncx+xml"/>
          <item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest>
          <spine toc="n"><itemref idref="a" linear="no"/><itemref idref="a"/><itemref idref="a"/></spine>
        </package>"#),
        ("a.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body><p id="s">Read</p></body></html>"#),
    ];
    if let Some(text) = ncx {
        entries.push(("n.ncx", text.as_bytes()));
    }
    MemorySource::new(archive(&entries, false))
}

const NCX: &str = r#"<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap>
  <navPoint><navLabel><text>Cover</text></navLabel><content src="missing.xhtml"/>
    <navPoint><navLabel><text>Part</text></navLabel><content src="a.xhtml"/>
      <navPoint><navLabel><text>Bad</text></navLabel><content src="not-in-spine"/>
        <navPoint><navLabel><text>Section</text></navLabel><content src="a.xhtml#s"/></navPoint>
      </navPoint>
    </navPoint>
  </navPoint>
  <navPoint><navLabel><text>End</text></navLabel><content src="a.xhtml"/></navPoint>
</navMap></ncx>"#;

#[test]
fn broken_parent_promotes_usable_children_without_reassigning_occurrences() {
    let source = book_with_ncx(Some(NCX));
    let c = Cancellation::default();
    for mode in [Mode::Strict, Mode::Compatible] {
        let log = Diagnostics::default();
        let options = Options {
            mode,
            diagnostics: Some(&log),
        };
        let book = Container::open_with_options(&source, Limits::default(), &c, options).unwrap();
        let publication = Publication::open(&book, &c).unwrap();
        let toc = publication.navigation(&c);
        let entry = log.entries()[0];
        assert_eq!(entry.stage, Stage::Navigation);
        assert_eq!(entry.cause, Cause::InvalidStructure);
        if mode == Mode::Strict {
            assert_eq!(toc, Err(Error::InvalidPublication));
            assert_eq!(entry.outcome, hebi::compat::Outcome::Rejected);
        } else {
            let toc = toc.unwrap();
            assert_eq!(toc.source, TocSource::Ncx);
            assert_eq!(entry.outcome, hebi::compat::Outcome::Degraded);
            assert_eq!(
                toc.links
                    .iter()
                    .map(|l| (l.label.as_str(), l.depth, l.occurrence.0))
                    .collect::<Vec<_>>(),
                [("Part", 0, 1), ("Section", 1, 1), ("End", 0, 1)]
            );
            assert_eq!(toc.links[1].fragment.as_deref(), Some("s"));
        }
    }
}

#[test]
fn absent_empty_or_malformed_navigation_uses_only_linear_spine_items() {
    let empty = NCX.replace("a.xhtml", "missing.xhtml");
    let conflict = format!(r#"<?xml version="1.0" encoding="UTF-16"?>{NCX}"#);
    for ncx in [
        None,
        Some(empty.as_str()),
        Some("<ncx>"),
        Some(conflict.as_str()),
    ] {
        let source = book_with_ncx(ncx);
        for mode in [Mode::Strict, Mode::Compatible] {
            let log = Diagnostics::default();
            let c = Cancellation::default();
            let options = Options {
                mode,
                diagnostics: Some(&log),
            };
            let book =
                Container::open_with_options(&source, Limits::default(), &c, options).unwrap();
            let result = Publication::open(&book, &c).and_then(|p| p.navigation(&c));
            if mode == Mode::Strict {
                assert!(result.is_err());
                continue;
            }
            let nav = result.unwrap();
            assert_eq!(nav.source, TocSource::Spine);
            if ncx == Some(conflict.as_str()) {
                assert_eq!(log.entries()[0].cause, Cause::BadEncoding);
            }
            assert_eq!(
                nav.links.iter().map(|l| l.occurrence.0).collect::<Vec<_>>(),
                [1, 2]
            );
            assert_eq!(log.entries()[0].outcome, hebi::compat::Outcome::Degraded);
        }
    }
}

#[test]
fn compatible_navigation_never_recovers_paths_limits_or_cancellation() {
    let deep = format!("{}{}", "<a>".repeat(129), "</a>".repeat(129));
    for (ncx, expected) in [
        (
            NCX.replace("missing.xhtml", "../a.xhtml"),
            Error::InvalidPath,
        ),
        (deep, Error::LimitExceeded),
    ] {
        let source = book_with_ncx(Some(&ncx));
        let c = Cancellation::default();
        let book = Container::open(&source, Limits::default(), &c).unwrap();
        let publication = Publication::open(&book, &c).unwrap();
        assert_eq!(publication.toc(&c), Err(expected));
        c.cancel();
        assert_eq!(
            publication.toc(&c),
            Err(Error::Source(ReadError::Cancelled))
        );
    }
}

#[test]
fn typed_assets_and_a_failed_chapter_do_not_hide_later_text() {
    let source = chapter_book(
        r#"<item id="a" href="chapter.xhtml" media-type="application/xhtml+xml"/>
        <item id="b" href="lost.xhtml" media-type="application/xhtml+xml" fallback="b"/>
        <item id="css" href="a.css" media-type="text/css"/>
        <item id="font" href="b.ttf" media-type="font/ttf"/>
        <item id="pic" href="c.png" media-type="image/png"/>
        <item id="old" href="old.css" media-type="text/css" fallback="new"/>
        <item id="new" href="new.css" media-type="text/css"/>"#,
        r#"<itemref idref="a"/><itemref idref="b"/><itemref idref="a"/>"#,
        &[
            (
                CHAPTER,
                br#"<html xmlns="http://www.w3.org/1999/xhtml"><head>
            <link rel="stylesheet" href="a.css"/><link rel="stylesheet" href="old.css"/>
            <style>@font-face {font-family: test; src: url(b.ttf)}</style>
            </head><body><img src="c.png"/><p>Read</p></body></html>"#,
            ),
            ("EPUB/new.css", b"p {color: black}"),
        ],
    );
    let c = Cancellation::default();
    let session = public_session();
    let access = Access::Public(&session);
    for mode in [Mode::Strict, Mode::Compatible] {
        let log = Diagnostics::default();
        let options = Options {
            mode,
            diagnostics: Some(&log),
        };
        let book = Container::open_with_options(&source, Limits::default(), &c, options).unwrap();
        let publication = Publication::open(&book, &c).unwrap();
        let mut view = publication.static_view(access).unwrap();
        let first = view.mount(access, OccurrenceId(0), &c).unwrap();
        let chapter = view.chapter(access, first).unwrap();
        assert_eq!(chapter.assets.values().next().unwrap().path, "EPUB/new.css");
        assert_eq!(chapter.missing.len(), 3);
        for (index, kind) in [AssetKind::Stylesheet, AssetKind::Font, AssetKind::Image]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                log.entries()[index].location,
                Location::Asset {
                    spine: 0,
                    index,
                    kind
                }
            );
        }
        assert_eq!(
            view.mount(access, OccurrenceId(1), &c),
            Err(ChapterError::Unavailable(Missing::FallbackCycle))
        );
        assert_eq!(log.entries().last().unwrap().cause, Cause::Cycle);
        assert!(view.chapter(access, first).is_err());
        let last = view.mount(access, OccurrenceId(2), &c).unwrap();
        assert_eq!(view.chapter(access, last).unwrap().texts[0].text, "Read");
    }
}
