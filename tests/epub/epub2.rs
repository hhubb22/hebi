use super::*;
use hebi::{
    compat::{Diagnostics, Mode, Options, Stage},
    epub::{
        cfi::Index,
        publication::{GuideKind, Version},
    },
    locator::Anchor,
};

const OPF: &str = r#"<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<manifest>
 <item id="n" href="nav/toc.ncx" media-type="application/x-dtbncx+xml"/>
 <item id="a" href="chapter.xhtml" media-type="application/xhtml+xml"/>
 <item id="b" href="front.xhtml" media-type="application/xhtml+xml"/>
 <item id="t" href="index.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine toc="n"><itemref idref="b" linear="no"/><itemref idref="a"/><itemref idref="a"/></spine>
<guide><reference type="cover" href="front.xhtml" title="Cover"/>
<reference type="text" href="chapter.xhtml#s%32"/><reference type="toc" href="index.xhtml"/>
<reference type="other.notes" href="notes.xhtml"/></guide></package>"#;
const NCX: &str = r#"<!DOCTYPE ncx PUBLIC "-//NISO//DTD ncx 2005-1//EN" "http://www.daisy.org/z3986/2005/ncx-2005-1.dtd">
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1"><navMap>
 <navPoint id="a" playOrder="3"><navLabel><text>A &amp; <!-- note -->B</text></navLabel>
 <content src="../chapter.xhtml#s1"/>
  <navPoint id="b" playOrder="2"><navLabel><text> Section </text></navLabel>
  <content src="../chapter.xhtml#s%32"/>
   <navPoint id="c" playOrder="1"><navLabel><text>Front</text></navLabel>
   <content src="../front.xhtml"/></navPoint>
  </navPoint>
 </navPoint>
</navMap></ncx>"#;
const BODY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd">
<html xmlns="http://www.w3.org/1999/xhtml"><head/><body>
<p id="s1">Start</p><a id="empty"/><div id="s2"> <p>Second</p></div></body></html>"#;

fn source(opf: &str, ncx: &str, body: &str) -> MemorySource {
    MemorySource::new(archive(
        &[
            ("mimetype", b"application/epub+zip"),
            (
                XML,
                br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
         <rootfile full-path="EPUB/p.opf" media-type="application/oebps-package+xml"/>
         </rootfiles></container>"#,
            ),
            ("EPUB/p.opf", opf.as_bytes()),
            ("EPUB/nav/toc.ncx", ncx.as_bytes()),
            (CHAPTER, body.as_bytes()),
            ("EPUB/front.xhtml", BODY.as_bytes()),
            ("EPUB/index.xhtml", BODY.as_bytes()),
        ],
        false,
    ))
}

#[test]
fn nested_ncx_guide_and_cfi_share_spine_identity_in_both_modes() {
    let cancel = Cancellation::default();
    let src = source(OPF, NCX, BODY);
    for mode in [Mode::Strict, Mode::Compatible] {
        let log = Diagnostics::default();
        let options = Options {
            mode,
            diagnostics: Some(&log),
        };
        let container =
            Container::open_with_options(&src, Limits::default(), &cancel, options).unwrap();
        let book = Publication::open(&container, &cancel).unwrap();
        assert_eq!(book.version(), Version::Epub2);
        assert_eq!(book.nav_path(), "EPUB/nav/toc.ncx");
        assert_eq!(
            book.reading_order().map(|o| o.id.0).collect::<Vec<_>>(),
            [1, 2]
        );
        let links = book.toc(&cancel).unwrap();
        let items: Vec<_> = links
            .iter()
            .map(|l| {
                (
                    l.label.as_str(),
                    l.depth,
                    l.occurrence.0,
                    l.fragment.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            items,
            [
                ("A & B", 0, 1, Some("s1")),
                ("Section", 1, 1, Some("s2")),
                ("Front", 2, 0, None)
            ]
        );

        let guide = book.guide(&cancel).unwrap();
        assert_eq!(guide.len(), 3);
        assert_eq!(guide[0].kind, GuideKind::Cover);
        assert_eq!(guide[0].title.as_deref(), Some("Cover"));
        assert_eq!(guide[0].occurrence, Some(OccurrenceId(0)));
        assert_eq!(guide[1].kind, GuideKind::Text);
        assert_eq!(guide[1].path, CHAPTER);
        assert_eq!(guide[1].fragment, links[1].fragment);
        assert_eq!(guide[1].occurrence, Some(links[1].occurrence));
        assert_eq!(guide[2].kind, GuideKind::Toc);
        assert_eq!(guide[2].occurrence, None);

        let session = public_session();
        let access = Access::Public(&session);
        let mut view = book.static_view(access).unwrap();
        let mut anchors = Vec::new();
        for item in book.reading_order() {
            let key = view.mount(access, item.id, &cancel).unwrap();
            let chapter = view.chapter(access, key).unwrap();
            let index = Index::new(&book, chapter, &cancel).unwrap();
            let point = index.fragment_point("s2").unwrap();
            assert_eq!(point.occurrence as usize, item.id.0);
            assert_ne!(index.fragment_point("s1").unwrap(), point);
            assert_eq!(index.fragment_point("empty").unwrap(), point);
            assert!(index.fragment_point("unknown").is_none());
            let anchor = index.anchor(&point, None).unwrap();
            let Anchor::Epub { cfi, .. } = &anchor else {
                unreachable!()
            };
            assert_eq!(index.parse(cfi), Some(anchor.clone()));
            anchors.push(cfi.clone());
        }
        assert_ne!(anchors[0], anchors[1]);
        assert!(log.entries().is_empty());
    }
}

#[test]
fn require_the_declared_ncx_and_validate_optional_guide_only_on_request() {
    let cancel = Cancellation::default();
    for opf in [
        OPF.replace("toc=\"n\"", ""),
        OPF.replace("toc=\"n\"", "toc=\"missing\""),
        OPF.replace("application/x-dtbncx+xml", "application/xhtml+xml"),
    ] {
        let src = source(&opf, NCX, BODY);
        let container = Container::open(&src, Limits::default(), &cancel).unwrap();
        assert!(matches!(
            Publication::open(&container, &cancel),
            Err(Error::InvalidPublication)
        ));
    }
    let src = source(
        &OPF.replace("chapter.xhtml#s%32", "../../outside"),
        NCX,
        BODY,
    );
    let log = Diagnostics::default();
    let container = Container::open_with_options(
        &src,
        Limits::default(),
        &cancel,
        Options {
            diagnostics: Some(&log),
            ..Options::default()
        },
    )
    .unwrap();
    let book = Publication::open(&container, &cancel).unwrap();
    assert!(book.toc(&cancel).is_ok());
    assert!(log.entries().is_empty());
    assert_eq!(book.guide(&cancel), Err(Error::InvalidPath));
    assert_eq!(log.entries()[0].stage, Stage::Navigation);
}

#[test]
fn no_external_targets_internal_subsets_or_arbitrary_doctypes() {
    let cancel = Cancellation::default();
    for ncx in [
        NCX.replace("../front.xhtml", "https://example.org/front.xhtml"),
        NCX.replace("../front.xhtml", "../../../front.xhtml"),
        NCX.replace("<navMap>", "<navMap/><navMap>"),
        NCX.replace("2005/ncx/", "other/"),
        NCX.replace("ncx-2005-1.dtd", "other.dtd"),
        NCX.replace("1.dtd\">", "1.dtd\" [<!ENTITY e 'Text'>]>"),
    ] {
        let src = source(OPF, &ncx, BODY);
        let container = Container::open(&src, Limits::default(), &cancel).unwrap();
        let book = Publication::open(&container, &cancel).unwrap();
        assert!(book.toc(&cancel).is_err());
    }
    let src = source(
        OPF,
        NCX,
        &BODY.replace("html11.dtd\">", "html11.dtd\" [<!ENTITY e 'Text'>]>"),
    );
    let container = Container::open(&src, Limits::default(), &cancel).unwrap();
    let book = Publication::open(&container, &cancel).unwrap();
    let session = public_session();
    let access = Access::Public(&session);
    let mut view = book.static_view(access).unwrap();
    assert!(view.mount(access, OccurrenceId(1), &cancel).is_err());
}

#[test]
fn only_epub2_can_skip_a_non_package_rootfile() {
    let cancel = Cancellation::default();
    for version in ["2.0", "3.0"] {
        let opf = OPF
            .replace("2.0", version)
            .replace("id=\"t\"", "id=\"t\" properties=\"nav\"");
        let src = MemorySource::new(archive(&[
            ("mimetype", b"application/epub+zip"),
            (XML, br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
             <rootfile full-path="alternate.pdf" media-type="application/pdf"/>
             <rootfile full-path="EPUB/p.opf" media-type="application/oebps-package+xml"/>
             </rootfiles></container>"#),
            ("EPUB/p.opf", opf.as_bytes()),
            ("EPUB/nav/toc.ncx", NCX.as_bytes()),
            ("EPUB/index.xhtml", BODY.as_bytes()),
        ], false));
        let container = Container::open(&src, Limits::default(), &cancel).unwrap();
        let book = Publication::open(&container, &cancel);
        if version == "2.0" {
            assert_eq!(book.unwrap().rootfile(), "EPUB/p.opf");
        } else {
            assert!(matches!(book, Err(Error::Unsupported)));
        }
    }
}
