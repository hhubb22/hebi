//! Original, self-contained EPUB controls shared by the Rust and DOM probes.

use hebi::{
    epub::{
        chapter::{Access, Chapter},
        publication::{OccurrenceId, Publication},
    },
    session::{Event, Notice, Outcome, Session},
    source::Cancellation,
};

pub fn mount<T>(
    publication: &Publication<'_, '_>,
    occurrence: usize,
    use_chapter: impl FnOnce(&Chapter) -> T,
) -> T {
    let mut session = Session::default();
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    let root = session
        .step(Event::Complete(probe.id, Outcome::Public))
        .effect
        .unwrap();
    let ready = session.step(Event::Complete(root.id, Outcome::RootReady));
    assert_eq!(ready.notice, Some(Notice::Ready));
    let access = Access::Public(&session);
    let mut view = publication.static_view(access).unwrap();
    let id = view
        .mount(access, OccurrenceId(occurrence), &Cancellation::default())
        .unwrap();
    use_chapter(view.chapter(access, id).unwrap())
}

pub fn epub(body: &str, repeat: bool) -> Vec<u8> {
    let container = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
        <rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/>
        </rootfiles></container>"#;
    let extra = if repeat {
        r#"<itemref linear="no" idref="c"/>"#
    } else {
        ""
    };
    let opf = format!(
        r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
        <metadata/><manifest>
          <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
          <item id="c" href="ch%201.xhtml" media-type="application/xhtml+xml"/>
        </manifest>
        <spine id="order" page-progression-direction="rtl">{extra}<!-- not an element -->
          <itemref idref="c" id="main"/>
        </spine></package>"#
    );
    let xhtml = format!(
        r#"<html xmlns="http://www.w3.org/1999/xhtml">
        <head><title>Sky</title></head>
        <body>{body}</body></html>"#
    );
    let mut bytes = Vec::new();
    let mut directory = Vec::new();
    let members = [
        ("mimetype", "application/epub+zip"),
        ("META-INF/container.xml", container),
        ("OPS/book.opf", &opf),
        (
            "OPS/nav.xhtml",
            "<html xmlns='http://www.w3.org/1999/xhtml'><head/><body/></html>",
        ),
        ("OPS/ch 1.xhtml", &xhtml),
    ];
    for (name, content) in members {
        let offset = bytes.len() as u32;
        let mut header = [0; 30];
        header[..4].copy_from_slice(b"PK\x03\x04");
        header[4] = 20;
        header[14..18].copy_from_slice(&crc32fast::hash(content.as_bytes()).to_le_bytes());
        for start in [18, 22] {
            header[start..start + 4].copy_from_slice(&(content.len() as u32).to_le_bytes());
        }
        header[26] = name.len() as u8;
        bytes.extend(header);
        bytes.extend(name.as_bytes());
        bytes.extend(content.as_bytes());
        directory.extend(b"PK\x01\x02\x14\x00");
        directory.extend(&header[4..]);
        directory.extend([0; 10]);
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let mut footer = [0; 22];
    footer[..4].copy_from_slice(b"PK\x05\x06");
    footer[8] = members.len() as u8;
    footer[10] = footer[8];
    footer[12..16].copy_from_slice(&(directory.len() as u32).to_le_bytes());
    footer[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    bytes.extend(directory);
    bytes.extend(footer);
    bytes
}
