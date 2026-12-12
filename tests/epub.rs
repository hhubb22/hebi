use flate2::{Compression, write::DeflateEncoder};
use hebi::{
    epub::{Container, Error, Limits},
    source::{ByteSource, Cancellation, MemorySource, ReadError},
};
use std::{cell::RefCell, io::Write, ops::Range};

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
    let mut body = Vec::new();
    let mut directory = Vec::new();
    let base: [(&str, &[u8]); 2] = [
        ("mimetype", b"application/epub+zip"),
        (XML, b"<container/>"),
    ];
    for (index, &(path, bytes)) in base.iter().chain(extra).enumerate() {
        let mut local = [0; 30];
        let mut central = [0; 46];
        let offset = body.len() as u64;
        let crc = crc32fast::hash(bytes);
        let compressed = index > 0;
        let zip64 = wide && compressed;
        let packed = if compressed {
            let mut deflater = DeflateEncoder::new(Vec::new(), Compression::default());
            deflater.write_all(bytes).unwrap();
            deflater.finish().unwrap()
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
    let count = extra.len() + 2;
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
