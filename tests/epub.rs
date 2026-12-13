use hebi::{
    access::{AccessError, AccessLease, Grant, Operation, Policy, Provider, Reply},
    epub::{
        Container, Error, Limits,
        chapter::{Access, Error as ChapterError, Missing},
        publication::{Layout, OccurrenceId, Progression, Publication, Slot, Spread},
    },
    session::{Event, InstanceId, Notice, Outcome, Session},
    source::{ByteSource, Cancellation, MemorySource, ReadError},
};
use std::{cell::RefCell, ops::Range};

#[path = "epub/images.rs"]
mod images;

const XML: &str = "META-INF/container.xml";
const CHAPTER: &str = "EPUB/chapter.xhtml";

fn put16(bytes: &mut [u8], i: usize, value: u16) {
    bytes[i..i + 2].copy_from_slice(&value.to_le_bytes())
}
fn put32(bytes: &mut [u8], i: usize, value: u32) {
    bytes[i..i + 4].copy_from_slice(&value.to_le_bytes())
}
fn put64(bytes: &mut [u8], i: usize, value: u64) {
    bytes[i..i + 8].copy_from_slice(&value.to_le_bytes())
}

// Generate small fixtures with optional ZIP64 offsets, sizes and descriptors.
fn fixture(extra: &[(&str, &[u8])], wide: bool) -> Vec<u8> {
    let mut members: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        (XML, b"<container/>"),
    ];
    members.extend_from_slice(extra);
    archive(&members, wide)
}

fn archive(members: &[(&str, &[u8])], wide: bool) -> Vec<u8> {
    let mut body = Vec::new();
    let mut directory = Vec::new();
    for (index, &(path, bytes)) in members.iter().enumerate() {
        let mut local = [0; 30];
        let mut central = [0; 46];
        let offset = body.len() as u64;
        let crc = crc32fast::hash(bytes);
        let compressed = index > 0;
        let zip64 = wide && compressed;
        let packed = if compressed {
            miniz_oxide::deflate::compress_to_vec(bytes, 6)
        } else {
            bytes.to_vec()
        };
        local[..4].copy_from_slice(b"PK\x03\x04");
        put16(&mut local, 4, if zip64 { 45 } else { 20 });
        if compressed {
            put16(&mut local, 8, 8)
        }
        put32(&mut local, 14, crc);
        put32(
            &mut local,
            18,
            if zip64 { u32::MAX } else { packed.len() as u32 },
        );
        put32(
            &mut local,
            22,
            if zip64 { u32::MAX } else { bytes.len() as u32 },
        );
        put16(&mut local, 26, path.len() as u16);
        if zip64 {
            put16(&mut local, 6, 8);
            put16(&mut local, 28, 20);
        }
        central[..4].copy_from_slice(b"PK\x01\x02");
        central[6..32].copy_from_slice(&local[4..]);
        put32(
            &mut central,
            42,
            if zip64 { u32::MAX } else { offset as u32 },
        );
        if zip64 {
            put16(&mut central, 30, 28)
        }
        body.extend(local);
        body.extend_from_slice(path.as_bytes());
        directory.extend(central);
        directory.extend_from_slice(path.as_bytes());
        if zip64 {
            let mut field = [0; 28];
            put16(&mut field, 0, 1);
            put16(&mut field, 2, 16);
            put64(&mut field, 4, bytes.len() as u64);
            put64(&mut field, 12, packed.len() as u64);
            body.extend_from_slice(&field[..20]);
            put16(&mut field, 2, 24);
            put64(&mut field, 20, offset);
            directory.extend(field);
        }
        body.extend_from_slice(&packed);
        if zip64 {
            body.extend(b"PK\x07\x08");
            body.extend(crc.to_le_bytes());
            body.extend((packed.len() as u64).to_le_bytes());
            body.extend((bytes.len() as u64).to_le_bytes());
        }
    }
    let start = body.len();
    let count = members.len();
    let len = directory.len();
    body.extend(directory);
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    if wide {
        let mut footer = [0; 76];
        footer[..4].copy_from_slice(b"PK\x06\x06");
        put64(&mut footer, 4, 44);
        put16(&mut footer, 14, 45);
        put64(&mut footer, 24, count as u64);
        put64(&mut footer, 32, count as u64);
        put64(&mut footer, 40, len as u64);
        put64(&mut footer, 48, start as u64);
        footer[56..60].copy_from_slice(b"PK\x06\x07");
        put64(&mut footer, 64, body.len() as u64);
        put32(&mut footer, 72, 1);
        body.extend(footer);
        end[8..20].fill(255);
    } else {
        put16(&mut end, 8, count as u16);
        put16(&mut end, 10, count as u16);
        put32(&mut end, 12, len as u32);
        put32(&mut end, 16, start as u32);
    }
    body.extend(end);
    body
}

fn extract(data: Vec<u8>, path: &str, limits: Limits) -> Result<Vec<u8>, Error> {
    let source = MemorySource::new(data);
    let cancel = Cancellation::default();
    Container::open(&source, limits, &cancel)?.read(path, &cancel)
}

#[test]
fn stored_deflate_zip64_and_descriptor() {
    let data: Vec<u8> = (0..30_000).map(|n| n as u8).collect();
    for wide in [false, true] {
        let archive = fixture(&[(CHAPTER, &data)], wide);
        assert_eq!(
            extract(archive.clone(), CHAPTER, Limits::default()).unwrap(),
            data
        );
        assert_eq!(
            extract(archive, "MIMETYPE", Limits::default()),
            Err(Error::MissingMember)
        );
    }
}

#[test]
fn paths_are_relative_and_unique() {
    for path in [
        "../file",
        "a/../file",
        "a/./file",
        "folder//file",
        "/root",
        "a\\b",
        "C:/book",
        "a\0b",
    ] {
        assert_eq!(
            extract(fixture(&[(path, b"")], false), XML, Limits::default()),
            Err(Error::InvalidPath)
        );
    }
    for (left, right) in [
        ("same", "same"),
        ("A/x", "a/y"),
        ("plain", "plain/nested"),
        ("A/", "a/foo"),
        ("é", "e\u{301}"),
        ("Straße", "STRASSE"),
    ] {
        assert_eq!(
            extract(
                fixture(&[(left, b""), (right, b"")], false),
                XML,
                Limits::default()
            ),
            Err(Error::DuplicatePath)
        );
    }
}

#[test]
fn bounded_even_when_declared_output_lies() {
    let mut archive = fixture(&[(CHAPTER, &[0; 100_000])], false);
    assert_eq!(
        extract(archive.clone(), CHAPTER, Limits::default()),
        Err(Error::LimitExceeded)
    );
    let local = archive
        .windows(4)
        .rposition(|s| s == b"PK\x03\x04")
        .unwrap();
    let central = archive
        .windows(4)
        .rposition(|s| s == b"PK\x01\x02")
        .unwrap();
    put32(&mut archive, local + 22, 1);
    put32(&mut archive, central + 24, 1);
    assert_eq!(
        extract(archive, CHAPTER, Limits::default()),
        Err(Error::LimitExceeded)
    );
    for limits in [
        Limits {
            entries: 1,
            ..Limits::default()
        },
        Limits {
            directory_bytes: 20,
            ..Limits::default()
        },
        Limits {
            output_bytes: 19,
            ..Limits::default()
        },
        Limits {
            compressed_bytes: 19,
            ..Limits::default()
        },
    ] {
        assert_eq!(
            extract(fixture(&[], false), XML, limits),
            Err(Error::LimitExceeded)
        );
    }
}

#[test]
fn invalid_boundaries_headers_and_integrity() {
    let archive = fixture(&[], false);
    let central = archive
        .windows(4)
        .rposition(|s| s == b"PK\x01\x02")
        .unwrap();
    let local = archive
        .windows(4)
        .rposition(|s| s == b"PK\x03\x04")
        .unwrap();
    for (offset, expected) in [
        (central + 8, Error::Unsupported),
        (central + 20, Error::InvalidZip),
        (local + 28, Error::InvalidZip),
        (local + 30, Error::InvalidZip),
        (38, Error::CorruptMember),
    ] {
        let mut bad = archive.clone();
        bad[offset] ^= 1;
        assert_eq!(extract(bad, XML, Limits::default()), Err(expected));
    }
    let mut wide = fixture(&[], true);
    let descriptor = wide.windows(4).position(|s| s == b"PK\x07\x08").unwrap();
    wide[descriptor + 4] ^= 1;
    assert_eq!(
        extract(wide, XML, Limits::default()),
        Err(Error::InvalidZip)
    );
    for len in 0..archive.len() {
        assert!(extract(archive[..len].to_vec(), XML, Limits::default()).is_err());
    }
}

#[test]
fn reads_tail_first_and_propagates_cancellation() {
    struct Trace(MemorySource, RefCell<Vec<Range<u64>>>);
    impl ByteSource for Trace {
        fn size(&self) -> u64 {
            self.0.size()
        }
        fn read(&self, r: Range<u64>, c: &Cancellation) -> Result<Vec<u8>, ReadError> {
            self.1.borrow_mut().push(r.clone());
            self.0.read(r, c)
        }
    }
    let mut archive = fixture(&[], true);
    let end = archive.len();
    put16(&mut archive, end - 2, u16::MAX);
    archive.resize(end + 65535, 0);
    let source = Trace(MemorySource::new(archive), RefCell::default());
    let cancel = Cancellation::default();
    let book = Container::open(&source, Limits::default(), &cancel).unwrap();
    assert_eq!(source.1.borrow()[0], source.size() - 65557..source.size());
    cancel.cancel();
    assert_eq!(
        book.read(XML, &cancel),
        Err(Error::Source(ReadError::Cancelled))
    );
}

#[test]
fn zip64_uses_full_width_member_and_directory_offsets() {
    // Insert a virtual 4 GiB gap after mimetype without allocating it.
    const GAP: u64 = 1 << 32;
    struct Sparse(MemorySource);
    impl ByteSource for Sparse {
        fn size(&self) -> u64 {
            GAP + self.0.size()
        }
        fn read(&self, r: Range<u64>, c: &Cancellation) -> Result<Vec<u8>, ReadError> {
            let r = if r.start >= GAP {
                r.start - GAP..r.end - GAP
            } else {
                r
            };
            self.0.read(r, c)
        }
    }
    let mut archive = fixture(&[], true);
    let footer = archive.len() - 22 - 76;
    // Last central record ends with the 64-bit local header offset.
    for field in [footer - 8, footer + 48, footer + 64] {
        archive[field + 4] = 1;
    }
    let end = archive.len();
    put16(&mut archive, end - 2, u16::MAX);
    archive.resize(end + 65535, 0);
    let source = Sparse(MemorySource::new(archive));
    let cancel = Cancellation::default();
    let book = Container::open(&source, Limits::default(), &cancel).unwrap();
    assert_eq!(book.read(XML, &cancel).unwrap(), b"<container/>");
}

struct CountingSource {
    inner: MemorySource,
    reads: RefCell<Vec<Range<u64>>>,
}

impl CountingSource {
    fn new(data: Vec<u8>) -> Self {
        Self {
            inner: MemorySource::new(data),
            reads: RefCell::default(),
        }
    }

    fn take_reads(&self) -> Vec<Range<u64>> {
        std::mem::take(&mut *self.reads.borrow_mut())
    }
}

impl ByteSource for CountingSource {
    fn size(&self) -> u64 {
        self.inner.size()
    }

    fn read(&self, range: Range<u64>, cancel: &Cancellation) -> Result<Vec<u8>, ReadError> {
        self.reads.borrow_mut().push(range.clone());
        self.inner.read(range, cancel)
    }
}

fn ten_chapter_epub(wide: bool) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let mut items = String::new();
    let mut spine = String::new();
    let mut chapters = Vec::new();
    for i in 0..10 {
        items.push_str(&format!(
            r#"<item id="c{i}" href="ch{i}.xhtml" media-type="application/xhtml+xml"/>"#
        ));
        spine.push_str(&format!(r#"<itemref idref="c{i}"/>"#));
        let path = format!("EPUB/ch{i}.xhtml");
        let body = format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body><p>Chapter {i} content</p></body></html>"#
        );
        chapters.push((path, body.into_bytes()));
    }
    let package = format!(
        r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
        <metadata/>
        <manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>{items}</manifest>
        <spine>{spine}</spine></package>"#
    );
    let mut members: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        (
            XML,
            br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
            <rootfile full-path="EPUB/package.opf" media-type="application/oebps-package+xml"/>
            </rootfiles></container>"#,
        ),
        ("EPUB/package.opf", package.as_bytes()),
        (
            "EPUB/nav.xhtml",
            br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:e="http://www.idpf.org/2007/ops">
            <body><nav e:type="toc"><ol><li><a href="ch0.xhtml">Ch 0</a></li></ol></nav></body></html>"#,
        ),
    ];
    for (path, bytes) in &chapters {
        members.push((path.as_str(), bytes.as_slice()));
    }
    (archive(&members, wide), chapters)
}

#[test]
fn coalesced_reads_and_eof_tail_reuse() {
    let cancel = Cancellation::default();
    for wide in [false, true] {
        let (data, chapters) = ten_chapter_epub(wide);
        let source = CountingSource::new(data);

        // Container::open reads EOF tail once (reusing it for ZIP64 EOCD and
        // central directory) and reads mimetype in one exact read.
        let book = Container::open(&source, Limits::default(), &cancel).unwrap();
        let open_reads = source.take_reads();
        assert_eq!(open_reads.len(), 2, "wide={wide}: {open_reads:?}");
        assert_eq!(open_reads[1], 0..58);

        // Publication::open reads container.xml and package.opf (1 read each).
        let publication = Publication::open(&book, &cancel).unwrap();
        let pub_reads = source.take_reads();
        assert_eq!(pub_reads.len(), 2, "wide={wide}: {pub_reads:?}");

        // Publication::toc reads nav.xhtml in 1 read (5 reads total for startup).
        let toc = publication.toc(&cancel).unwrap();
        assert_eq!(toc.len(), 1);
        let toc_reads = source.take_reads();
        assert_eq!(toc_reads.len(), 1, "wide={wide}: {toc_reads:?}");

        // Reading 10 chapters takes 10 reads (1 read per chapter).
        for (path, expected) in &chapters {
            assert_eq!(book.read(path, &cancel).unwrap(), *expected);
        }
        let chapter_reads = source.take_reads();
        assert_eq!(chapter_reads.len(), 10, "wide={wide}: {chapter_reads:?}");
    }

    // Partial overlap between EOF tail and central directory reads only the missing prefix.
    let mut partial = fixture(&[(CHAPTER, b"hello world")], false);
    let comment_len = u16::MAX - 40;
    let end = partial.len();
    put16(&mut partial, end - 2, comment_len);
    partial.resize(end + comment_len as usize, 0);
    let source = CountingSource::new(partial);
    let book = Container::open(&source, Limits::default(), &cancel).unwrap();
    let reads = source.take_reads();
    let tail_start = source.size() - (22 + u16::MAX as u64);
    assert_eq!(reads.len(), 3, "partial overlap reads: {reads:?}");
    assert_eq!(reads[0], tail_start..source.size());
    assert_eq!(reads[1].end, tail_start);
    assert_eq!(reads[2], 0..58);
    assert_eq!(book.read(CHAPTER, &cancel).unwrap(), b"hello world");
    assert_eq!(source.take_reads().len(), 1);
}

#[test]
fn oversized_extra_field_falls_back_to_two_reads_and_validates() {
    let payload = b"chapter body with oversized extra field".as_slice();
    let packed = miniz_oxide::deflate::compress_to_vec(payload, 6);
    let crc = crc32fast::hash(payload);

    // Build a ZIP64 archive with a data descriptor and a 300-byte local extra field (> 256 slack).
    let mut body = Vec::new();
    let mut directory = Vec::new();
    let members: [(&str, &[u8], bool); 3] = [
        ("mimetype", b"application/epub+zip", false),
        (XML, b"<container/>", false),
        (CHAPTER, payload, true),
    ];
    let mut chapter_extra_offset = 0usize;
    let mut chapter_desc_offset = 0usize;
    for (index, &(path, bytes, big_extra)) in members.iter().enumerate() {
        let offset = body.len() as u64;
        let compressed = index > 0;
        let zip64 = compressed;
        let member_packed = if !compressed {
            bytes.to_vec()
        } else if big_extra {
            packed.clone()
        } else {
            miniz_oxide::deflate::compress_to_vec(bytes, 6)
        };
        let member_crc = if big_extra {
            crc
        } else {
            crc32fast::hash(bytes)
        };

        let mut local_extra = Vec::new();
        if zip64 {
            let mut field = [0u8; 20];
            put16(&mut field, 0, 1);
            put16(&mut field, 2, 16);
            put64(&mut field, 4, bytes.len() as u64);
            put64(&mut field, 12, member_packed.len() as u64);
            local_extra.extend_from_slice(&field);
            if big_extra {
                // Add a 280-byte custom extra record so total extra_len == 300.
                let mut pad = [0u8; 4];
                put16(&mut pad, 0, 0x9999);
                put16(&mut pad, 2, 276);
                local_extra.extend_from_slice(&pad);
                local_extra.resize(300, 0x5a);
            }
        }

        let mut local = [0u8; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        put16(&mut local, 4, if zip64 { 45 } else { 20 });
        if compressed {
            put16(&mut local, 8, 8);
        }
        put32(&mut local, 14, member_crc);
        put32(
            &mut local,
            18,
            if zip64 {
                u32::MAX
            } else {
                member_packed.len() as u32
            },
        );
        put32(
            &mut local,
            22,
            if zip64 { u32::MAX } else { bytes.len() as u32 },
        );
        put16(&mut local, 26, path.len() as u16);
        if zip64 {
            put16(&mut local, 6, 8);
            put16(&mut local, 28, local_extra.len() as u16);
        }

        let mut central = [0u8; 46];
        central[..4].copy_from_slice(b"PK\x01\x02");
        central[6..32].copy_from_slice(&local[4..]);
        put32(
            &mut central,
            42,
            if zip64 { u32::MAX } else { offset as u32 },
        );
        if zip64 {
            put16(&mut central, 30, 28);
        }

        body.extend_from_slice(&local);
        body.extend_from_slice(path.as_bytes());
        if big_extra {
            chapter_extra_offset = body.len();
        }
        body.extend_from_slice(&local_extra);
        body.extend_from_slice(&member_packed);
        if zip64 {
            if big_extra {
                chapter_desc_offset = body.len();
            }
            body.extend_from_slice(b"PK\x07\x08");
            body.extend_from_slice(&member_crc.to_le_bytes());
            body.extend_from_slice(&(member_packed.len() as u64).to_le_bytes());
            body.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        }

        directory.extend_from_slice(&central);
        directory.extend_from_slice(path.as_bytes());
        if zip64 {
            let mut field = [0u8; 28];
            put16(&mut field, 0, 1);
            put16(&mut field, 2, 24);
            put64(&mut field, 4, bytes.len() as u64);
            put64(&mut field, 12, member_packed.len() as u64);
            put64(&mut field, 20, offset);
            directory.extend_from_slice(&field);
        }
    }

    let dir_start = body.len();
    let dir_len = directory.len();
    body.extend_from_slice(&directory);
    let mut footer = [0u8; 76];
    footer[..4].copy_from_slice(b"PK\x06\x06");
    put64(&mut footer, 4, 44);
    put16(&mut footer, 14, 45);
    put64(&mut footer, 24, members.len() as u64);
    put64(&mut footer, 32, members.len() as u64);
    put64(&mut footer, 40, dir_len as u64);
    put64(&mut footer, 48, dir_start as u64);
    footer[56..60].copy_from_slice(b"PK\x06\x07");
    put64(&mut footer, 64, body.len() as u64);
    put32(&mut footer, 72, 1);
    body.extend_from_slice(&footer);
    let mut end = [0u8; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    end[8..20].fill(255);
    body.extend_from_slice(&end);

    let cancel = Cancellation::default();
    let source = CountingSource::new(body.clone());
    let book = Container::open(&source, Limits::default(), &cancel).unwrap();
    let _ = source.take_reads();
    assert_eq!(book.read(CHAPTER, &cancel).unwrap(), payload);
    let reads = source.take_reads();
    assert_eq!(
        reads.len(),
        2,
        "expected 2 reads for extra_len=300: {reads:?}"
    );
    assert_eq!(reads[1].start, reads[0].end);

    // Corrupting the ZIP64 extra field inside the oversized extra area must fail.
    let mut bad_zip64 = body.clone();
    bad_zip64[chapter_extra_offset + 4] ^= 1;
    assert_eq!(
        extract(bad_zip64, CHAPTER, Limits::default()),
        Err(Error::InvalidZip)
    );

    // Corrupting the data descriptor after the oversized extra area must fail.
    let mut bad_desc = body;
    bad_desc[chapter_desc_offset + 4] ^= 1;
    assert_eq!(
        extract(bad_desc, CHAPTER, Limits::default()),
        Err(Error::InvalidZip)
    );
}

#[test]
fn repeat_member_read_uses_cached_payload_range_without_slack() {
    let payload = b"repeatedly read chapter content".as_slice();
    let packed_len = miniz_oxide::deflate::compress_to_vec(payload, 6).len() as u64;
    let cancel = Cancellation::default();

    for wide in [false, true] {
        // Place a trailing member after CHAPTER so initial read includes speculative slack.
        let data = fixture(
            &[(CHAPTER, payload), ("EPUB/tail.xhtml", &[0u8; 512])],
            wide,
        );
        let source = CountingSource::new(data);
        let book = Container::open(&source, Limits::default(), &cancel).unwrap();
        let _ = source.take_reads();

        assert_eq!(book.read(CHAPTER, &cancel).unwrap(), payload);
        let first_reads = source.take_reads();
        assert_eq!(first_reads.len(), 1);
        assert!(first_reads[0].end - first_reads[0].start > packed_len);

        // Repeat read uses cached Range<u64> with exact compressed payload length and zero slack.
        assert_eq!(book.read(CHAPTER, &cancel).unwrap(), payload);
        let repeat_reads = source.take_reads();
        assert_eq!(repeat_reads.len(), 1);
        assert_eq!(repeat_reads[0].end - repeat_reads[0].start, packed_len);

        // Cancellation is still enforced before issuing the cached read.
        let cancelled = Cancellation::default();
        cancelled.cancel();
        assert_eq!(
            book.read(CHAPTER, &cancelled),
            Err(Error::Source(ReadError::Cancelled))
        );
        assert!(source.take_reads().is_empty());
    }
}

fn public_session() -> Session {
    let mut session = Session::default();
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    let root = session
        .step(Event::Complete(probe.id, Outcome::Public))
        .effect
        .unwrap();
    assert_eq!(
        session
            .step(Event::Complete(root.id, Outcome::RootReady))
            .notice,
        Some(Notice::Ready)
    );
    session
}

// Synthetic inputs exercise rejection, stale handles and path resolution.
// The reading examples below use the actual W3C files, including the body.
fn chapter_book(items: &str, spine: &str, files: &[(&str, &[u8])]) -> MemorySource {
    let package = format!(
        r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
        <metadata><meta property="rendition:spread">both</meta></metadata>
        <manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>{items}</manifest>
        <spine>{spine}</spine></package>"#
    );
    let mut members: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        (XML, br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
            <rootfile full-path="EPUB/package.opf" media-type="application/oebps-package+xml"/>
            </rootfiles></container>"#),
        ("EPUB/package.opf", package.as_bytes()),
        ("EPUB/nav.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:e="http://www.idpf.org/2007/ops">
            <body><nav e:type="toc"><ol><li><a href="chapter.xhtml#s%31">Page</a></li></ol></nav></body></html>"#),
    ];
    members.extend_from_slice(files);
    MemorySource::new(archive(&members, false))
}

fn mixed_book() -> MemorySource {
    chapter_book(
        r#"<item id="x" href="chapter.xhtml" media-type="application/xhtml+xml"/>
           <item id="style" href="styles/main.css" media-type="text/css"/>
           <item id="font" href="fonts/a%20b.otf" media-type="font/otf"/>
           <item id="img" href="img.png" media-type="image/png"/>
           <item id="fake" href="fake.png" media-type="image/png"/>
           <item id="other" href="other.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<itemref idref="x"/><itemref idref="x" properties="rendition:layout-pre-paginated rendition:spread-none page-spread-left"/>
           <itemref idref="other" linear="no"/>"#,
        &[
            (CHAPTER, br##"<html xmlns="http://www.w3.org/1999/xhtml" xml:base="https://outside/">
                <head><base href="https://outside/"/><script src="other.xhtml"/>
                <meta name="viewport" content="height=480,width=640"/><meta http-equiv="refresh" content="0;url=https://outside"/>
                <link rel="stylesheet" href="./styles/main.css"/><link rel="stylesheet" href="//outside"/>
                <style>p { direction: rtl; background:url(https://outside); }</style></head>
                <body onload="run()"><p id="s1">A<script>run()</script>B &#x1F603; &amp; C</p>
                <a href="#s%31">local</a><a href="./chapter.xhtml#s1">ordinary</a><a href="other.xhtml">more</a>
                <a href="javascript:run()" ping="https://outside">blocked</a><iframe srcdoc="run()"/>
                <img src="img.png" onerror="run()" srcset="https://outside"/><img src="undeclared.png"/>
                <img src="%2e%2e/../img.png"/><img src="file:///outside"/><img src="fake.png"/>
                <span style="-epub-writing-mode: vertical-rl; background: image-set('https://outside');">D</span>
                </body></html>"##),
            ("EPUB/styles/main.css", br#"@import 'https://outside';
                @font-face {font-family: 'A B'; src: URL('../fonts/a%20b.otf') format('opentype')}
                @media print {p {width: 50em} div {display: none}}
                p {font-family:'A B'; /* safe */ margin: 1em; background-image: url(../img.png);}
                div {background:url(//outside);background-image:u\72l(https://outside);width:expression(run());}"#),
            ("EPUB/img.png", b"\x89PNG\r\n\x1a\n"),
            ("EPUB/fake.png", b"<svg><script>run()</script></svg>"),
            ("EPUB/undeclared.png", b"undeclared"),
            ("EPUB/fonts/a b.otf", b"OTTO"),
            ("EPUB/other.xhtml", b"not XML"),
        ],
    )
}

#[test]
fn static_chapter_rewrites_only_declared_local_resources_and_inert_links() {
    let source = mixed_book();
    let c = Cancellation::default();
    let book = Container::open(&source, Limits::default(), &c).unwrap();
    let p = Publication::open(&book, &c).unwrap();
    let session = public_session();
    let access = Access::Public(&session);
    let mut view = p.static_view(access).unwrap();
    let id = view.mount(access, OccurrenceId(1), &c).unwrap();
    let chapter = view.chapter(access, id).unwrap();
    assert_eq!(chapter.layout, Layout::PrePaginated);
    assert_eq!(chapter.slot, Some(Slot::Left));
    assert_eq!(chapter.viewport, Some((640, 480)));
    assert_eq!(chapter.spread, Spread::None);
    assert_eq!(p.spine()[0].spread, Spread::Both);
    assert_eq!(
        chapter.missing["EPUB/undeclared.png"],
        Missing::ManifestItem
    );
    assert_eq!(chapter.missing["EPUB/fake.png"], Missing::Encoding);
    assert_eq!(chapter.assets.len(), 3);
    assert_eq!(
        chapter
            .links
            .iter()
            .map(|l| l.occurrence.0)
            .collect::<Vec<_>>(),
        [1, 0, 2]
    );
    assert_eq!(chapter.links[0].fragment.as_deref(), Some("s1"));
    assert_eq!(chapter.fragments["s1"], [3, 0]);
    assert_eq!(chapter.texts[1].path, [3, 0, 2]);
    assert_eq!(chapter.texts[1].text, "B 😃 & C");
    let dom = roxmltree::Document::parse(&chapter.xhtml).unwrap();
    let link = dom.descendants().find(|n| n.has_tag_name("link")).unwrap();
    let css = view
        .resource(access, id, link.attribute("href").unwrap())
        .unwrap();
    let css = std::str::from_utf8(&css.bytes).unwrap();
    assert!(css.contains("margin: 1em") && css.contains("@font-face"));
    assert!(!css.contains("display: none"));
    assert!(
        chapter.xhtml.contains("direction: rtl")
            && chapter.xhtml.contains("-epub-writing-mode: vertical-rl")
    );
    for (url, asset) in &chapter.assets {
        if asset.media_type != "text/css" {
            assert!(css.contains(url))
        }
    }
    for forbidden in [
        "script",
        "run()",
        "outside",
        "onload",
        "iframe",
        "onerror",
        "srcset",
        "http-equiv",
        "@import",
        "expression",
        "undeclared",
        "file:",
    ] {
        assert!(
            !chapter.xhtml.contains(forbidden) && !css.contains(forbidden),
            "{forbidden}"
        );
    }
    assert!(view.resource(access, id, "EPUB/img.png").is_err());
    assert_eq!(
        view.mount(access, OccurrenceId(2), &c),
        Err(ChapterError::Epub(Error::InvalidPublication))
    );
    assert!(view.chapter(access, id).is_err());
}

#[test]
fn mounts_are_view_instance_and_occurrence_local() {
    let source = mixed_book();
    let c = Cancellation::default();
    let book = Container::open(&source, Limits::default(), &c).unwrap();
    let p = Publication::open(&book, &c).unwrap();
    let mut session = public_session();
    let access = Access::Public(&session);
    let mut view = p.static_view(access).unwrap();
    let first = view.mount(access, OccurrenceId(0), &c).unwrap();
    let url = view
        .chapter(access, first)
        .unwrap()
        .assets
        .keys()
        .next()
        .unwrap()
        .clone();
    let mut other = p.static_view(access).unwrap();
    let second = other.mount(access, OccurrenceId(0), &c).unwrap();
    assert!(other.resource(access, second, &url).is_err());
    assert!(
        view.resource(Access::Public(&public_session()), first, &url)
            .is_err()
    );
    let next = view.mount(access, OccurrenceId(1), &c).unwrap();
    assert!(view.resource(access, first, &url).is_err());
    assert!(view.resource(access, next, &url).is_err());
    view.unmount();
    assert!(view.chapter(access, next).is_err());
    c.cancel();
    assert_eq!(
        view.mount(access, OccurrenceId(0), &c),
        Err(ChapterError::Epub(Error::Source(ReadError::Cancelled)))
    );
    assert_eq!(session.step(Event::Close).notice, Some(Notice::Closed));
    assert!(other.chapter(Access::Public(&session), second).is_err());
}

fn unlock(session: &mut Session) -> AccessLease {
    struct Grants;
    impl Provider for Grants {
        fn authorize(&mut self, _: InstanceId, _: u64) -> Result<Grant, AccessError> {
            Ok(Grant {
                domain: 5,
                expires_at: 100,
                permissions: vec![Operation::Read],
                ocr_regions: vec![],
            })
        }
    }
    let policy = Policy {
        build: vec![Operation::Read],
        host: vec![Operation::Read],
        user: vec![Operation::Read],
        publication: vec![Operation::Read],
    };
    let reply = Reply::request(session.step(Event::Unlock).effect.unwrap(), &mut Grants).unwrap();
    let (out, lease) = reply
        .complete(1, policy, |event| Ok::<_, ()>(session.step(event)))
        .unwrap();
    assert_eq!(
        session
            .step(Event::Complete(out.effect.unwrap().id, Outcome::RootReady))
            .notice,
        Some(Notice::Ready)
    );
    lease.unwrap()
}

#[test]
fn expiry_local_revoke_and_regrant_cannot_deliver_old_references() {
    let source = mixed_book();
    let c = Cancellation::default();
    let book = Container::open(&source, Limits::default(), &c).unwrap();
    let p = Publication::open(&book, &c).unwrap();
    let mut s = Session::default();
    let probe = s.step(Event::Open { source: 1 }).effect.unwrap();
    assert_eq!(
        s.step(Event::Complete(probe.id, Outcome::Protected)).notice,
        Some(Notice::Locked)
    );
    let mut lease = unlock(&mut s);
    assert!(p.static_view(Access::Public(&s)).is_err());
    let access = Access::Licensed {
        session: &s,
        lease: &lease,
        now: 3,
    };
    let mut view = p.static_view(access).unwrap();
    let id = view.mount(access, OccurrenceId(0), &c).unwrap();
    let url = view
        .chapter(access, id)
        .unwrap()
        .assets
        .keys()
        .next()
        .unwrap()
        .clone();
    assert!(view.resource(access, id, &url).is_ok());
    let expired = Access::Licensed {
        session: &s,
        lease: &lease,
        now: 100,
    };
    assert_eq!(
        view.resource(expired, id, &url).err(),
        Some(ChapterError::Access(AccessError::Expired))
    );
    let event = lease.revoke();
    let revoked = Access::Licensed {
        session: &s,
        lease: &lease,
        now: 4,
    };
    assert_eq!(
        view.resource(revoked, id, &url).err(),
        Some(ChapterError::Access(AccessError::Revoked))
    );
    assert_eq!(s.step(event).notice, Some(Notice::Locked));
    let next = unlock(&mut s);
    let granted = Access::Licensed {
        session: &s,
        lease: &next,
        now: 5,
    };
    assert_eq!(
        view.resource(granted, id, &url).err(),
        Some(ChapterError::Access(AccessError::Stale))
    );
}

#[test]
fn missing_chapter_follows_author_fallback_or_returns_to_toc() {
    let chain: String = (0..9).map(|i| format!(r#"<item id="f{i}" href="missing{i}" media-type="application/xhtml+xml" fallback="f{}"/>"#,i+1)).collect();
    let items = format!(
        r#"<item id="x" href="chapter.xhtml" media-type="application/xhtml+xml" fallback="safe"/>
        <item id="safe" href="safe.xhtml" media-type="application/xhtml+xml" properties="scripted"/>
        <item id="lost" href="gone.xhtml" media-type="application/xhtml+xml"/>
        <item id="script" href="script.xhtml" properties="scripted" media-type="application/xhtml+xml"/>
        <item id="loop" href="loop" media-type="x/a" fallback="loop"/>{chain}"#
    );
    let source = chapter_book(&items, r#"<itemref idref="x"/><itemref idref="lost"/><itemref idref="script"/><itemref idref="loop"/><itemref idref="f0"/>"#,
        &[("EPUB/safe.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body><script>run()</script><noscript><p id="s1">safe</p></noscript></body></html>"#),
          ("EPUB/script.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body><script>run()</script></body></html>"#)]);
    let c = Cancellation::default();
    let book = Container::open(&source, Limits::default(), &c).unwrap();
    let p = Publication::open(&book, &c).unwrap();
    let session = public_session();
    let access = Access::Public(&session);
    let mut view = p.static_view(access).unwrap();
    let id = view.mount(access, OccurrenceId(0), &c).unwrap();
    let chapter = view.chapter(access, id).unwrap();
    assert_eq!(chapter.path, "EPUB/safe.xhtml");
    assert_eq!(chapter.texts[0].text, "safe");
    for (i, why) in [
        Missing::Member,
        Missing::Scripting,
        Missing::FallbackCycle,
        Missing::FallbackDepth,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            view.mount(access, OccurrenceId(i + 1), &c),
            Err(ChapterError::Unavailable(why))
        );
        assert_eq!(p.toc(&c).unwrap()[0].occurrence, OccurrenceId(0));
    }
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to the W3C font controls from verify_m0.py"]
fn w3c_obfuscation_uses_the_publications_own_identifier() {
    use hebi::epub::lines::{Font, Options, layout};
    use sha2::{Digest, Sha256};
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_EPUB_EXAMPLES").unwrap());
    let c = Cancellation::default();
    for name in ["ocf-font_obfuscation", "ocf-font_obfuscation_bis"] {
        let source =
            MemorySource::from_file(dir.join(format!("{name}.epub")), 64 << 20, &c).unwrap();
        let book = Container::open(&source, Limits::default(), &c).unwrap();
        let p = Publication::open(&book, &c).unwrap();
        let session = public_session();
        let access = Access::Public(&session);
        let mut view = p.static_view(access).unwrap();
        let id = view.mount(access, OccurrenceId(0), &c).unwrap();
        let chapter = view.chapter(access, id).unwrap();
        let path = "EPUB/fonts/Lobster.ttf";
        let image = chapter
            .assets
            .values()
            .find(|a| a.media_type == "image/png")
            .unwrap();
        assert_eq!(image.bytes, book.read(&image.path, &c).unwrap());
        let font = chapter.assets.iter().find(|(_, a)| a.path == path);
        let lines = layout(chapter, Options::default(), &c).unwrap();
        let target = &chapter
            .texts
            .iter()
            .find(|t| t.text.starts_with("This should"))
            .unwrap()
            .path;
        let initial = lines
            .lines
            .iter()
            .flat_map(|l| &l.clusters)
            .find(|cluster| cluster.source.start.path == target && cluster.source.start.utf16 == 0)
            .unwrap();
        if name.ends_with("_bis") {
            // The same obfuscated file is deliberately paired with another ID.
            assert_eq!(chapter.missing[path], Missing::ObfuscatedFont);
            assert!(font.is_none());
            assert_ne!(initial.font, Font::Embedded(path));
            continue;
        }
        assert!(chapter.missing.is_empty());
        assert_eq!(initial.font, Font::Embedded(path));
        // HarfBuzz shapes the initial Th as Lobster's T_h ligature, not T.
        assert_eq!((initial.glyphs[0].id, initial.source.end.utf16), (152, 2));
        assert!(initial.glyphs[0].ink.is_some());
        let (url, asset) = font.unwrap();
        assert!(chapter.xhtml.contains(url));
        assert_eq!(view.resource(access, id, url).unwrap().bytes, asset.bytes);
        // W3C cnt-css-fonts_tt carries the original clear Lobster file.
        assert_eq!(
            format!("{:x}", Sha256::digest(&asset.bytes)),
            "c2f345d8def97a3decaa32505b59cf060769da3845dec8629a9fc1f7de0600fe"
        );
        let face = ttf_parser::Face::parse(&asset.bytes, 0).unwrap();
        let glyph = face.glyph_index('T').unwrap();
        assert_eq!((glyph.0, face.glyph_hor_advance(glyph)), (51, Some(481)));
        assert!(face.glyph_bounding_box(glyph).is_some());
    }
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to the W3C baseline and chapter controls from verify_m0.py"]
fn w3c_static_chapters() {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_EPUB_EXAMPLES").unwrap());
    let c = Cancellation::default();
    for name in [
        "pkg-spine-progression_rtl",
        "pkg-spine-duplicate-item-ui",
        "css-epub-writing-mode",
        "css-epub-text-orientation",
        "cnt-css-fonts_ot",
        "lay-fxl-page-spread-right",
        "pub-foreign_image",
        "scr-support-fallback",
        "pub-foreign_json-spine",
        "pub-foreign_bad-fallback",
        "cnt-mathml-support",
        "cnt-svg-css",
    ] {
        let source =
            MemorySource::from_file(dir.join(format!("{name}.epub")), 64 << 20, &c).unwrap();
        let book = Container::open(&source, Limits::default(), &c).unwrap();
        let p = Publication::open(&book, &c).unwrap();
        if matches!(
            name,
            "pkg-spine-duplicate-item-ui" | "pkg-spine-progression_rtl"
        ) {
            assert_eq!(p.reading_order().count(), 4);
        }
        let session = public_session();
        let access = Access::Public(&session);
        let mut view = p.static_view(access).unwrap();
        for (index, item) in p.reading_order().enumerate() {
            let result = view.mount(access, item.id, &c);
            let missing = match name {
                "pub-foreign_bad-fallback" => Some("image/psd"),
                "cnt-mathml-support" => Some("application/mathml+xml"),
                "cnt-svg-css" => Some("image/svg+xml"),
                _ => None,
            };
            if let Some(mime) = missing {
                assert_eq!(
                    result,
                    Err(ChapterError::Unavailable(Missing::MediaType(
                        mime.to_owned()
                    )))
                );
                assert_eq!(p.toc(&c).unwrap()[0].occurrence, item.id);
                continue;
            }
            let id = result.unwrap();
            let chapter = view.chapter(access, id).unwrap();
            assert_eq!(chapter.occurrence.0, index);
            assert!(chapter.missing.is_empty());
            assert!(chapter.texts.iter().any(|t| !t.text.trim().is_empty()));
            let source = book.read(&chapter.path, &c).unwrap();
            for xml in [std::str::from_utf8(&source).unwrap(), &chapter.xhtml] {
                let doc = roxmltree::Document::parse(xml).unwrap();
                for text in &chapter.texts {
                    let node = text.path.iter().fold(doc.root_element(), |node, &i| {
                        node.children().nth(i as usize).unwrap()
                    });
                    assert!(node.is_text());
                    assert_eq!(node.text(), Some(text.text.as_str()));
                }
            }
            match name {
                "pkg-spine-progression_rtl" => {
                    assert_eq!(chapter.progression, Progression::Rtl);
                    assert_eq!(chapter.layout, Layout::Reflowable);
                    assert!(chapter.texts.iter().any(|t| t.path == [3, 3, 0]));
                }
                "pkg-spine-duplicate-item-ui" if index > 0 => {
                    assert_eq!(chapter.path, "EPUB/content_002.xhtml");
                    assert_eq!(p.toc(&c).unwrap()[1].occurrence, OccurrenceId(1));
                }
                "css-epub-writing-mode" => {
                    let value = ["horizontal-tb", "vertical-rl", "vertical-lr"][index];
                    assert!(
                        chapter
                            .xhtml
                            .contains(&format!("-epub-writing-mode: {value};"))
                    );
                }
                "css-epub-text-orientation" if index == 1 => {
                    for value in ["mixed", "upright", "sideways", "sideways-right"] {
                        assert!(
                            chapter
                                .xhtml
                                .contains(&format!("-epub-text-orientation: {value};"))
                        );
                    }
                }
                "cnt-css-fonts_ot" => {
                    let (url, font) = chapter.assets.first_key_value().unwrap();
                    assert_eq!(font.path, "EPUB/fonts/FrankyToys.otf");
                    assert_eq!(&font.bytes[..4], b"\0\x01\0\0");
                    assert_eq!(font.bytes, book.read(&font.path, &c).unwrap());
                    assert!(chapter.xhtml.contains(url) && chapter.xhtml.contains("@font-face"));
                    assert!(chapter.texts.iter().any(|t| t.path == [3, 3, 1, 0]));
                }
                "lay-fxl-page-spread-right" => {
                    assert_eq!(chapter.layout, Layout::PrePaginated);
                    assert_eq!(chapter.slot, (index == 0).then_some(Slot::Right));
                    assert_eq!(chapter.viewport, Some((900, 600)));
                    assert_eq!(chapter.assets.len(), 3);
                }
                "scr-support-fallback" => assert_eq!(chapter.path, "EPUB/content_fallback.xhtml"),
                "pub-foreign_json-spine" => assert_eq!(chapter.path, "EPUB/content_001.xhtml"),
                "pub-foreign_image" => assert_eq!(
                    chapter.assets.first_key_value().unwrap().1.path,
                    "EPUB/Snowflake.png"
                ),
                _ => (),
            }
        }
        eprintln!("{name}: {} occurrences", p.reading_order().count());
    }
}

#[test]
fn publication_metadata_and_host_document_contract() {
    let package = br#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
        <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
            <dc:title>  Botchan &amp; Friends  </dc:title>
            <dc:language> ja </dc:language>
        </metadata>
        <manifest>
            <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
            <item id="x" href="chapter.xhtml" media-type="application/xhtml+xml"/>
        </manifest>
        <spine><itemref idref="x"/></spine>
    </package>"#;
    let source = MemorySource::new(archive(
        &[
            ("mimetype", b"application/epub+zip"),
            (
                XML,
                br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
                <rootfile full-path="EPUB/package.opf" media-type="application/oebps-package+xml"/>
                </rootfiles></container>"#,
            ),
            ("EPUB/package.opf", package),
            (
                "EPUB/nav.xhtml",
                br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:e="http://www.idpf.org/2007/ops">
                <body><nav e:type="toc"><ol><li><a href="chapter.xhtml">Ch 1</a></li></ol></nav></body></html>"#,
            ),
            (
                CHAPTER,
                br#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Ch 1</title></head><body><p id="p">Hello</p></body></html>"#,
            ),
        ],
        false,
    ));
    let cancel = Cancellation::default();
    let book = Container::open(&source, Limits::default(), &cancel).unwrap();
    let publication = Publication::open(&book, &cancel).unwrap();
    let meta = publication.metadata();
    assert_eq!(meta.title.as_deref(), Some("Botchan & Friends"));
    assert_eq!(meta.language.as_deref(), Some("ja"));

    let session = public_session();
    let mut view = publication.static_view(Access::Public(&session)).unwrap();
    let mount = view
        .mount(Access::Public(&session), OccurrenceId(0), &cancel)
        .unwrap();
    let chapter = view.chapter(Access::Public(&session), mount).unwrap();
    assert!(chapter.xhtml.contains(r#"lang="ja""#));
    assert_eq!(chapter.texts.len(), 1);
    assert_eq!(chapter.texts[0].text, "Hello");

    let shell = hebi::html::HostDocument {
        lang: meta.language.as_deref(),
        title: meta.title.as_deref(),
        csp: Some("default-src 'none'"),
        body: r#"<p id="p">Hello</p>"#,
        ..Default::default()
    }
    .render();
    assert!(shell.contains(r#"<html lang="ja">"#));
    assert!(shell.contains("<title>Botchan &amp; Friends</title>"));
}

#[test]
fn diagnostic_limits_keep_the_rejection_and_never_copy_input_strings() {
    use hebi::compat::{Cause, Diagnostics, Location, Mode, Options, Outcome};

    let mut body = String::from(
        r#"<html xmlns="http://www.w3.org/1999/xhtml"><head/><body><p>private-text</p>"#,
    );
    for i in 0..40 {
        body.push_str(&format!(r#"<img src="sensitive-{i}.png"/>"#));
    }
    body.push_str("</body></html>");
    let source = chapter_book(
        r#"<item id="x" href="chapter.xhtml" media-type="application/xhtml+xml"/>
           <item id="y" href="other.xhtml" media-type="private-type"/>"#,
        r#"<itemref idref="x"/><itemref idref="y"/>"#,
        &[
            (CHAPTER, body.as_bytes()),
            ("EPUB/other.xhtml", b"private-content"),
        ],
    );
    for mode in [Mode::Strict, Mode::Compatible] {
        let c = Cancellation::default();
        let log = Diagnostics::default();
        let options = Options {
            mode,
            diagnostics: Some(&log),
        };
        let container =
            Container::open_with_options(&source, Limits::default(), &c, options).unwrap();
        let publication = Publication::open(&container, &c).unwrap();
        let session = public_session();
        let access = Access::Public(&session);
        let mut view = publication.static_view(access).unwrap();
        let id = view.mount(access, OccurrenceId(0), &c).unwrap();
        assert_eq!(view.chapter(access, id).unwrap().missing.len(), 40);
        assert!(log.truncated());
        assert!(view.mount(access, OccurrenceId(1), &c).is_err());
        let entries = log.entries();
        assert_eq!(entries.len(), Diagnostics::LIMIT);
        assert_eq!(entries[0].outcome, Outcome::Degraded);
        assert_eq!(
            entries[0].location,
            Location::Asset {
                spine: 0,
                index: 0,
                kind: hebi::compat::AssetKind::Image,
            }
        );
        let terminal = entries.last().unwrap();
        assert_eq!(terminal.outcome, Outcome::Rejected);
        assert_eq!(terminal.location, Location::Spine(1));
        assert_eq!(terminal.cause, Cause::MediaType);
        let json = serde_json::to_string(&log).unwrap();
        assert!(json.len() < 8192);
        assert!(!json.contains("private") && !json.contains("sensitive"));
    }
}

#[path = "epub/legacy.rs"]
mod legacy;

#[path = "epub/epub2.rs"]
mod epub2;
#[path = "epub/flags.rs"]
mod flags;
#[path = "epub/isolation.rs"]
mod isolation;
