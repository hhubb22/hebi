//! Exercise the UniFFI-facing session. WKWebView presentation needs a simulator.
use hebi_ios::{BookSelection, Endpoint, PageLayout, ReadingSession, SessionClock};
use std::{env, fs};

struct Clock;
impl SessionClock for Clock {
    fn now(&self) -> u64 {
        1
    }
}

#[test]
#[ignore = "set HEBI_EPUB_32 to a 32-item EPUB 2 test book"]
fn epub_order_and_resume() {
    let path = env::var("HEBI_EPUB_32").unwrap();
    let store = env::temp_dir().join(format!("ios-epub-{}", std::process::id()));
    fs::create_dir(&store).unwrap();
    for (start, order) in [
        (0, (0..32).collect::<Vec<_>>()),
        (31, vec![31, 1]),
        (1, vec![1]),
    ] {
        let session = ReadingSession::new(
            1,
            path.clone(),
            store.to_str().unwrap().to_string(),
            Box::new(Clock),
            1000,
        )
        .unwrap();
        let info = session.info().unwrap();
        assert_eq!(info.toc.len(), 32);
        assert_eq!(info.initial, start);
        assert_eq!(info.restored, start != 0);
        for i in order {
            let layout = PageLayout {
                width: if start == 31 { 360. } else { 414. },
                height: 800.,
                dpr: 2.,
                zoom: 1.,
                rotation: 0,
            };
            let frame = session.render(i, layout, None).unwrap();
            let id = frame.lease;
            let chapter = frame.chapter.unwrap();
            assert_eq!(chapter.occurrence, i);
            let doc = session.resource(id, chapter.url).unwrap();
            assert_eq!(doc.mime, "application/xhtml+xml");
            let run = chapter.texts.iter().find(|t| !t.text.trim().is_empty());
            if i == 0 || i == 31 {
                assert!(run.is_none());
                let markup = std::str::from_utf8(&doc.bytes).unwrap();
                let url = markup
                    .split_once("src=\"")
                    .unwrap()
                    .1
                    .split('"')
                    .next()
                    .unwrap();
                let image = session.resource(id, url.to_string()).unwrap();
                assert!(image.mime.starts_with("image/") && !image.bytes.is_empty());
            } else {
                assert!(run.is_some());
            }
            let marks = session.confirm(id).unwrap();
            assert_eq!(marks.len(), usize::from(start != 0 && i == 1));
            if start == 0 && i == 1 {
                let run = run.unwrap();
                let at = run.text.find(|c: char| !c.is_whitespace()).unwrap();
                let offset = run.text[..at].encode_utf16().count();
                let endpoint = |n: usize| Endpoint {
                    path: run.path.clone(),
                    offset: n as u64,
                };
                let selection = BookSelection::Epub {
                    start: endpoint(offset),
                    end: endpoint(offset + run.text[at..].chars().next().unwrap().len_utf16()),
                };
                assert_eq!(
                    session
                        .highlight(id, selection, "mark".into())
                        .unwrap()
                        .len(),
                    1
                );
            }
            assert!(session.release_frame(id));
        }
        session.close();
        assert_eq!(session.usage().unwrap().reserved, 0);
    }
    fs::remove_dir_all(store).unwrap();
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let len = data.len() as u32;
        let nlen = name.len() as u16;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&nlen.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn links_and_fragment_focus() {
    let dir = env::temp_dir().join(format!("ios-links-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let book_path = dir.join("links.epub");
    let store = dir.join("store");
    fs::create_dir_all(&store).unwrap();

    let epub = stored_zip(&[
        ("mimetype", b"application/epub+zip"),
        (
            "META-INF/container.xml",
            br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
                <rootfile full-path="EPUB/package.opf" media-type="application/oebps-package+xml"/>
                </rootfiles></container>"#,
        ),
        (
            "EPUB/package.opf",
            br#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
                <metadata><dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">Links</dc:title></metadata>
                <manifest>
                    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
                    <item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/>
                    <item id="c2" href="c2.xhtml" media-type="application/xhtml+xml"/>
                    <item id="nl" href="nl.xhtml" media-type="application/xhtml+xml"/>
                </manifest>
                <spine>
                    <itemref idref="c1"/>
                    <itemref idref="c2"/>
                    <itemref idref="nl" linear="no"/>
                </spine></package>"#,
        ),
        (
            "EPUB/nav.xhtml",
            br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:e="http://www.idpf.org/2007/ops">
                <body><nav e:type="toc"><ol><li><a href="c1.xhtml">One</a></li><li><a href="c2.xhtml">Two</a></li></ol></nav></body></html>"#,
        ),
        (
            "EPUB/c1.xhtml",
            br##"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>One</title></head><body>
                <p><a href="c2.xhtml#target">Jump</a> <a href="nl.xhtml">Appendix</a> <a href="https://example.com">External</a></p>
                </body></html>"##,
        ),
        (
            "EPUB/c2.xhtml",
            br#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Two</title></head><body>
                <p>Intro</p><p id="target">Destination</p>
                </body></html>"#,
        ),
        (
            "EPUB/nl.xhtml",
            br#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Appendix</title></head><body><p>Non-linear</p></body></html>"#,
        ),
    ]);
    fs::write(&book_path, epub).unwrap();

    let session = ReadingSession::new(
        1,
        book_path.to_str().unwrap().to_string(),
        store.to_str().unwrap().to_string(),
        Box::new(Clock),
        1000,
    )
    .unwrap();
    let layout = || PageLayout {
        width: 390.,
        height: 844.,
        dpr: 2.,
        zoom: 1.,
        rotation: 0,
    };

    let frame0 = session.render(0, layout(), None).unwrap();
    let ch0 = frame0.chapter.unwrap();
    assert_eq!(ch0.links.len(), 2);
    assert_eq!(ch0.links[0].index, Some(1));
    assert_eq!(ch0.links[0].fragment.as_deref(), Some("target"));
    assert_eq!(ch0.links[1].index, None);
    assert_eq!(ch0.links[1].fragment, None);
    assert!(ch0.focus.is_none());
    let html0 = String::from_utf8(session.resource(frame0.lease, ch0.url).unwrap().bytes).unwrap();
    assert!(html0.contains(r##"data-hebi-link="0" href="#hebi-link-0""##));
    assert!(html0.contains(r##"data-hebi-link="1" href="#hebi-link-1""##));
    assert!(!html0.contains("https://example.com"));
    assert!(session.release_frame(frame0.lease));

    let frame1 = session
        .render(1, layout(), Some("target".to_string()))
        .unwrap();
    let ch1 = frame1.chapter.unwrap();
    assert_eq!(ch1.occurrence, 1);
    let focus = ch1.focus.expect("fragment focus should be resolved");
    let focused_run = ch1.texts.iter().find(|t| t.path == focus.path).unwrap();
    assert_eq!(focused_run.text, "Destination");
    assert!(session.release_frame(frame1.lease));

    session.close();
    fs::remove_dir_all(&dir).unwrap();
}
