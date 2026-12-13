use super::*;
use hebi::{
    compat::{Cause, Diagnostics, Mode, Options, Outcome, Stage},
    epub::{cfi::Index, chapter::Chapter},
    locator::{Bias, Identity, Locator, Record, Resolution, Revision, Unit},
};

const CONTAINER: &str = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
<rootfile full-path="EPUB/p.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
const OPF: &str = r#"<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<manifest>
<item id="n" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="a" href="chapter.xhtml" media-type="application/xhtml+xml"/>
<item id="s" href="style.css" media-type="text/css"/>
</manifest>
<spine toc="n"><itemref idref="a"/><itemref idref="a"/></spine></package>"#;
const NCX: &str = r#"<!-- before --><?check ok?>
<!DOCTYPE ncx PUBLIC '-//NISO//DTD ncx 2005-1//EN'
    "http://www.daisy.org/z3986/2005/ncx-2005-1.dtd" >
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1"><navMap>
<navPoint id="n1" playOrder="1"><navLabel><text>章一</text></navLabel>
<content src="chapter.xhtml"/></navPoint></navMap></ncx>"#;
const BODY: &str = r#"<!DOCTYPE html
PUBLIC "-//W3C//DTD XHTML 1.1//EN" 'http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd'>
<html xmlns="http://www.w3.org/1999/xhtml"><head><link rel="stylesheet" href="style.css"/></head><!-- gap --><body><p>左🌙&amp;右</p></body></html>"#;

fn book(opf: &[u8], ncx: &[u8], body: &[u8], extra: &[(&str, &[u8])]) -> MemorySource {
    let mut members: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        (XML, CONTAINER.as_bytes()),
        ("EPUB/p.opf", opf),
        ("EPUB/toc.ncx", ncx),
        (CHAPTER, body),
    ];
    members.extend_from_slice(extra);
    MemorySource::new(archive(&members, false))
}

fn utf16(s: &str, little: bool) -> Vec<u8> {
    let bytes = if little {
        u16::to_le_bytes
    } else {
        u16::to_be_bytes
    };
    std::iter::once(0xfeff)
        .chain(s.encode_utf16())
        .flat_map(bytes)
        .collect()
}

fn mount<T>(
    source: &MemorySource,
    mode: Mode,
    log: &Diagnostics,
    check: impl FnOnce(&Publication<'_, '_>, &Chapter, &Cancellation) -> T,
) -> Result<T, ChapterError> {
    let cancel = Cancellation::default();
    let options = Options {
        mode,
        diagnostics: Some(log),
    };
    let container = Container::open_with_options(source, Limits::default(), &cancel, options)?;
    let publication = Publication::open(&container, &cancel)?;
    let session = public_session();
    let access = Access::Public(&session);
    let mut view = publication.static_view(access)?;
    let key = view.mount(access, OccurrenceId(1), &cancel)?;
    Ok(check(&publication, view.chapter(access, key)?, &cancel))
}

#[test]
fn reopen_the_same_highlight_after_each_standard_decoding() {
    for mode in [Mode::Strict, Mode::Compatible] {
        for label in ["UTF-8", "UTF-16"] {
            for little in [false, true] {
                let encode = |s: &str| match label {
                    "UTF-16" => utf16(s, little),
                    "UTF-8" if little => format!("\u{feff}{s}").into_bytes(),
                    _ => s.as_bytes().to_vec(),
                };
                let xml = |s: &str| {
                    encode(&format!(
                        "<?xml\nversion='1.0' encoding = '{}' standalone='no'?>{s}",
                        label.to_ascii_lowercase()
                    ))
                };
                let css = encode(&format!("@charset \"{label}\";p {{ color: blue }}"));
                let source = book(
                    &xml(OPF),
                    &xml(NCX),
                    &xml(BODY),
                    &[("EPUB/style.css", &css)],
                );
                let log = Diagnostics::default();
                let bytes = mount(&source, mode, &log, |book, chapter, cancel| {
                    assert_eq!(book.toc(cancel).unwrap()[0].label, "章一");
                    assert_eq!(chapter.assets.len(), 1);
                    assert_eq!(
                        chapter.assets.values().next().unwrap().bytes,
                        b"p {color: blue;}\n"
                    );
                    let index = Index::new(book, chapter, cancel).unwrap();
                    assert_eq!(index.text(), "左🌙&右");
                    let start = index.point("左".len(), Bias::After).unwrap();
                    let end = index.point("左🌙".len(), Bias::Before).unwrap();
                    assert_eq!(start.resource, CHAPTER);
                    assert_eq!(start.occurrence, 1);
                    assert_eq!(start.node_path, [2, 0, 0]);
                    assert_eq!(end.offset, 3);
                    assert_eq!(end.unit, Unit::Utf16CodeUnit);
                    let anchor = index.anchor(&start, Some(&end)).unwrap();
                    let identity = Identity {
                        document_id: "legacy".into(),
                        revision: Revision::Stable("1".into()),
                    };
                    index
                        .locator(identity, anchor, true)
                        .unwrap()
                        .encode()
                        .unwrap()
                })
                .unwrap();
                let Record::V1(record) = Locator::decode(&bytes).unwrap() else {
                    panic!()
                };
                assert_eq!(record.context.as_ref().unwrap().quote, "🌙");
                mount(&source, mode, &log, |book, _, cancel| {
                    let hits = book
                        .cfi_candidates(&record, &record.identity, cancel)
                        .unwrap();
                    assert_eq!(
                        record.resolve(&record.identity, &hits),
                        Resolution::Exact(&record.anchor)
                    );
                })
                .unwrap();
                assert!(log.entries().is_empty());
            }
        }
    }
}

#[test]
fn encoding_conflicts_and_truncation_report_the_failing_stage() {
    let conflict = format!("<?xml version='1.0' encoding='UTF-16'?>{OPF}");
    let bad = [
        format!("<?xml version='1.0' encoding='latin1'?>{BODY}").into_bytes(),
        utf16(
            &format!("<?xml version='1.0' encoding='UTF-8'?>{BODY}"),
            true,
        ),
        utf16(BODY, false)[2..].to_vec(),
        vec![0xff, 0xfe, 0],
        vec![0xfe, 0xff, 0xd8, 0],
        vec![0xef, 0xbb],
        vec![0xef, 0xbb, 0xbf, 0xc2],
    ];
    for mode in [Mode::Strict, Mode::Compatible] {
        let log = Diagnostics::default();
        let src = book(conflict.as_bytes(), NCX.as_bytes(), BODY.as_bytes(), &[]);
        assert_eq!(
            mount(&src, mode, &log, |_, _, _| ()),
            Err(ChapterError::Epub(Error::BadEncoding))
        );
        assert_eq!(log.entries()[0].stage, Stage::LoadRoot);
        assert_eq!(log.entries()[0].cause, Cause::BadEncoding);
        for input in &bad {
            let log = Diagnostics::default();
            let src = book(OPF.as_bytes(), NCX.as_bytes(), input, &[]);
            assert_eq!(
                mount(&src, mode, &log, |_, _, _| ()),
                Err(ChapterError::Unavailable(Missing::Encoding))
            );
            let entry = log.entries()[0];
            assert_eq!(entry.stage, Stage::Chapter);
            assert_eq!(entry.cause, Cause::BadEncoding);
            assert_eq!(entry.outcome, Outcome::Rejected);
        }
        let css = utf16("@charset \"UTF-8\";p {color: red}", true);
        let src = book(
            OPF.as_bytes(),
            NCX.as_bytes(),
            BODY.as_bytes(),
            &[("EPUB/style.css", &css)],
        );
        mount(&src, mode, &log, |_, chapter, _| {
            assert_eq!(chapter.missing["EPUB/style.css"], Missing::Encoding);
            assert!(chapter.assets.is_empty());
        })
        .unwrap();
    }
}

#[test]
fn a_missing_declaration_uses_the_bom_but_an_ncx_conflict_is_diagnosed() {
    let source = book(
        &utf16(OPF, true),
        &utf16(
            &format!("<?xml version='1.0' encoding='UTF-8'?>{NCX}"),
            false,
        ),
        &utf16(BODY, false),
        &[("EPUB/style.css", b"p {color: blue}")],
    );
    let log = Diagnostics::default();
    mount(&source, Mode::Strict, &log, |book, chapter, cancel| {
        assert_eq!(chapter.texts[0].text, "左🌙&右");
        assert_eq!(book.toc(cancel), Err(Error::BadEncoding));
    })
    .unwrap();
    assert_eq!(log.entries()[0].stage, Stage::Navigation);
    assert_eq!(log.entries()[0].cause, Cause::BadEncoding);
}

#[test]
fn only_the_expected_prolog_is_ignored_and_no_dtd_entities_are_loaded() {
    let xhtml = BODY.split_once("<html").unwrap().0;
    let ncx = NCX.split_once("<ncx").unwrap().0;
    for input in [
        BODY.replace(xhtml, ncx),
        BODY.replace("xhtml11.dtd", "unknown.dtd"),
        BODY.replace("'>", "' [<!ENTITY x SYSTEM 'https://example.org/e'>]>"),
        BODY.replace("&amp;", "&nbsp;"),
        BODY.replace("&amp;", "&external;"),
        BODY.replace(
            xhtml,
            "<!DOCTYPE html [<!ENTITY a 'X'><!ENTITY b '&a;&a;'>]>",
        ),
        format!("<?xml version='1.0' encoding='UTF-16' encoding='UTF-8'?>{BODY}"),
        format!("<!-- test --><?xml\nversion='1.0' encoding='UTF-8'?>{BODY}"),
        format!("<?xml version='1.0' standalone='maybe'?>{BODY}"),
    ] {
        for mode in [Mode::Strict, Mode::Compatible] {
            let src = book(OPF.as_bytes(), NCX.as_bytes(), &utf16(&input, false), &[]);
            assert!(mount(&src, mode, &Diagnostics::default(), |_, _, _| ()).is_err());
        }
    }
    for input in [
        NCX.replace(ncx, xhtml),
        NCX.replace("2005-1.dtd", "other.dtd"),
    ] {
        let src = book(OPF.as_bytes(), &utf16(&input, true), BODY.as_bytes(), &[]);
        mount(
            &src,
            Mode::Strict,
            &Diagnostics::default(),
            |book, _, cancel| {
                assert!(book.toc(cancel).is_err());
            },
        )
        .unwrap();
    }
}

#[test]
fn expanded_xml_must_fit_the_same_limit_as_the_original() {
    let bytes = utf16(&"中".repeat(1_400_000), true);
    assert!(bytes.len() < 4 << 20);
    let source = book(&bytes, NCX.as_bytes(), BODY.as_bytes(), &[]);
    // Permit the deliberately repetitive ZIP input to reach the XML limit.
    let limits = Limits {
        expansion_ratio: 4096,
        ..Limits::default()
    };
    let log = Diagnostics::default();
    let options = Options {
        diagnostics: Some(&log),
        ..Options::default()
    };
    let cancel = Cancellation::default();
    let container = Container::open_with_options(&source, limits, &cancel, options).unwrap();
    assert!(matches!(
        Publication::open(&container, &cancel),
        Err(Error::LimitExceeded)
    ));
    assert_eq!(log.entries()[0].stage, Stage::LoadRoot);
    assert_eq!(log.entries()[0].cause, Cause::Limit);
}

// A one-pixel grayscale JPEG with one zero coefficient and an end-of-block code.
fn jpeg() -> Vec<u8> {
    let mut data = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    data.extend([1; 64]);
    data.extend([0xff, 0xc0, 0, 11, 8, 0, 1, 0, 1, 1, 1, 0x11, 0]);
    data.extend([0xff, 0xc4, 0, 38]);
    for table in [0, 0x10] {
        data.extend([table, 1]);
        data.extend([0; 16]);
    }
    data.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 0x3f, 0xff, 0xd9]);
    data
}

#[test]
fn aliases_require_epub2_compatibility_matching_use_and_checked_content() {
    let image = jpeg();
    let font = include_bytes!("../fixtures/cjk/NotoSansJP-test.ttf");
    let opf = OPF.replace(
        "</manifest>",
        r#"<item id="img" href="cover.bin" media-type="image/jpg"/>
<item id="font" href="face.bin" media-type="application/x-font-ttf"/>
</manifest>"#,
    );
    let body = BODY
        .replace(BODY.split_once("<html").unwrap().0, "")
        .replace("</p>", r#"<img src="cover.bin"/></p>"#);
    let css = b"@font-face {font-family: Demo;src: url(face.bin)}";
    let make = |opf: &str, body: &str, image: &[u8], font: &[u8]| {
        book(
            opf.as_bytes(),
            NCX.as_bytes(),
            body.as_bytes(),
            &[
                ("EPUB/toc.xhtml", body.as_bytes()),
                ("EPUB/style.css", css),
                ("EPUB/face.bin", font),
                ("EPUB/cover.bin", image),
            ],
        )
    };
    let log = Diagnostics::default();
    let src = make(&opf, &body, &image, font);
    mount(&src, Mode::Compatible, &log, |book, chapter, _| {
        assert_eq!(book.manifest()["img"].media_type, "image/jpg");
        assert_eq!(chapter.assets.len(), 3);
        assert!(chapter.missing.is_empty());
        assert!(chapter.assets.values().any(|a| a.media_type == "font/ttf"));
        assert!(
            chapter
                .assets
                .values()
                .any(|a| a.media_type == "image/jpeg")
        );
    })
    .unwrap();
    assert_eq!(log.entries().len(), 1);
    assert_eq!(log.entries()[0].cause, Cause::MediaType);
    assert_eq!(log.entries()[0].outcome, Outcome::Recovered);

    let v3 = opf.replace("2.0", "3.0").replace(
        "id=\"n\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"",
        "id=\"n\" href=\"toc.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"",
    );
    let v3 = make(&v3, &body, &image, font);
    for (src, mode) in [(&src, Mode::Strict), (&v3, Mode::Compatible)] {
        mount(src, mode, &Diagnostics::default(), |_, chapter, _| {
            assert_eq!(chapter.assets.len(), 1);
            assert_eq!(chapter.missing.len(), 2);
            assert!(
                chapter
                    .missing
                    .values()
                    .all(|m| matches!(m, Missing::MediaType(_)))
            );
        })
        .unwrap();
    }

    let forged = make(&opf, &body, b"\xff\xd8\xff\xd9", b"\0\x01\0\0");
    mount(
        &forged,
        Mode::Compatible,
        &Diagnostics::default(),
        |_, chapter, _| {
            assert_eq!(chapter.assets.len(), 1);
            assert_eq!(chapter.missing["EPUB/face.bin"], Missing::Encoding);
            assert_eq!(chapter.missing["EPUB/cover.bin"], Missing::Encoding);
        },
    )
    .unwrap();
    let misuse = make(&opf, &body.replace("cover.bin", "face.bin"), &image, font);
    mount(
        &misuse,
        Mode::Compatible,
        &Diagnostics::default(),
        |_, chapter, _| {
            assert!(matches!(
                chapter.missing["EPUB/face.bin"],
                Missing::MediaType(_)
            ));
            assert!(!chapter.xhtml.contains("<img src="));
        },
    )
    .unwrap();
}
