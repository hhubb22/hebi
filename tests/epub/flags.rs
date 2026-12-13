use super::*;
use hebi::compat::{Cause, Diagnostics, Location, Mode, Options, Outcome, Stage};

fn options(mode: Mode, log: &Diagnostics) -> Options<'_> {
    Options {
        mode,
        diagnostics: Some(log),
    }
}

fn headers(data: &[u8], path: &str) -> (usize, usize) {
    let central = data
        .windows(46 + path.len())
        .position(|h| {
            h.starts_with(b"PK\x01\x02")
                && u16::from_le_bytes([h[28], h[29]]) as usize == path.len()
                && &h[46..] == path.as_bytes()
        })
        .unwrap();
    let local = u32::from_le_bytes(data[central + 42..central + 46].try_into().unwrap());
    (local as usize, central)
}

fn set_flags(data: &mut [u8], path: &str, flags: u16) -> (usize, usize) {
    let (local, central) = headers(data, path);
    put16(data, local + 6, flags);
    put16(data, central + 8, flags);
    (local, central)
}

#[test]
fn only_report_recovery_after_reading_and_verifying_the_member_once() {
    let cancel = Cancellation::default();
    for (path, method, cause, expected) in [
        ("mimetype", 0, Cause::StoredFlags, "application/epub+zip"),
        (XML, 8, Cause::DeflateFlags, "<container/>"),
    ] {
        let mut bytes = fixture(&[], false);
        let (local, _) = set_flags(&mut bytes, path, 0x0816);
        let src = MemorySource::new(bytes);
        let location = Location::ZipMember {
            offset: local as u64,
            flags: 0x0816,
            method,
        };
        for mode in [Mode::Strict, Mode::Compatible] {
            let log = Diagnostics::default();
            let result =
                Container::open_with_options(&src, Limits::default(), &cancel, options(mode, &log));
            let (stage, outcome) = if mode == Mode::Strict {
                assert!(matches!(
                    result,
                    Err(Error::UnsupportedFlags { flags: 0x0816, .. })
                ));
                (Stage::Probe, Outcome::Rejected)
            } else {
                let book = result.unwrap();
                if method == 8 {
                    assert!(log.entries().is_empty());
                    let cancelled = Cancellation::default();
                    cancelled.cancel();
                    assert_eq!(
                        book.read(path, &cancelled),
                        Err(Error::Source(ReadError::Cancelled))
                    );
                    assert!(log.entries().is_empty());
                }
                for _ in 0..2 {
                    assert_eq!(book.read(path, &cancel).unwrap(), expected.as_bytes());
                }
                (Stage::Member, Outcome::Recovered)
            };
            let entries = log.entries();
            assert_eq!(entries.len(), 1);
            let e = entries[0];
            assert_eq!(
                (e.stage, e.location, e.outcome, e.cause),
                (stage, location, outcome, cause)
            );
        }
    }
}

#[test]
fn flagged_directories_require_an_exact_empty_block_and_matching_headers() {
    let path = "META-INF/";
    let mut bytes = fixture(&[(path, b"")], false);
    let (local, central) = set_flags(&mut bytes, path, 0x0816);
    let source = MemorySource::new(bytes.clone());
    let cancel = Cancellation::default();
    let log = Diagnostics::default();
    assert!(matches!(
        Container::open_with_options(
            &source,
            Limits::default(),
            &cancel,
            options(Mode::Strict, &log)
        ),
        Err(Error::UnsupportedFlags { method: 8, .. })
    ));
    let log = Diagnostics::default();
    let book = Container::open_with_options(
        &source,
        Limits::default(),
        &cancel,
        options(Mode::Compatible, &log),
    )
    .unwrap();
    assert_eq!(book.read(path, &cancel), Err(Error::MissingMember));
    assert_eq!(log.entries().len(), 1);
    assert_eq!(log.entries()[0].cause, Cause::DeflateFlags);
    assert_eq!(log.entries()[0].outcome, Outcome::Recovered);
    let limits = Limits {
        compressed_bytes: 1,
        ..Limits::default()
    };
    rejects(bytes.clone(), XML, limits, Error::LimitExceeded);
    let mut wrong = bytes.clone();
    put16(&mut wrong, local + 6, 0x0806);
    rejects(wrong, XML, Limits::default(), Error::InvalidZip);
    let mut wrong = bytes.clone();
    put32(&mut wrong, central + 16, 1);
    rejects(wrong, XML, Limits::default(), Error::InvalidZip);
    bytes[local + 30 + path.len()] ^= 1;
    rejects(bytes, XML, Limits::default(), Error::CorruptMember);
    let mut file = fixture(&[(path, b"x")], false);
    set_flags(&mut file, path, 0x0816);
    rejects(file, XML, Limits::default(), Error::InvalidZip);
}

#[test]
fn unsupported_bits_encryption_methods_and_local_header_disagreement_still_fail() {
    for (path, method, flags) in [
        ("mimetype", 0, 0x0806),
        ("mimetype", 0, 0x0817),
        (XML, 8, 0x0817),
        (XML, 8, 0x0810),
        (XML, 8, 0x081e),
        (XML, 8, 0x0856),
        (XML, 8, 0x2816),
        (XML, 9, 0x0816),
        (XML, 0, 0x0816),
    ] {
        let mut bytes = fixture(&[], false);
        let (local, central) = set_flags(&mut bytes, path, flags);
        put16(&mut bytes, local + 8, method);
        put16(&mut bytes, central + 10, method);
        assert_eq!(
            extract(bytes, path, Limits::default()),
            Err(Error::Unsupported)
        );
    }
    for path in [XML, "mimetype"] {
        for (local_flag, central_flag) in [(0x0816, 0x0800), (0x0800, 0x0816)] {
            let mut bytes = fixture(&[], false);
            let (local, central) = headers(&bytes, path);
            put16(&mut bytes, local + 6, local_flag);
            put16(&mut bytes, central + 8, central_flag);
            assert_eq!(
                extract(bytes, path, Limits::default()),
                Err(Error::InvalidZip)
            );
        }
    }
    let mut bytes = fixture(&[], false);
    let (local, _) = set_flags(&mut bytes, XML, 0x0816);
    put16(&mut bytes, local + 8, 0);
    assert_eq!(
        extract(bytes, XML, Limits::default()),
        Err(Error::InvalidZip)
    );
}

fn rejects(bytes: Vec<u8>, path: &str, limits: Limits, expected: Error) {
    let source = MemorySource::new(bytes);
    let cancel = Cancellation::default();
    let log = Diagnostics::default();
    let result =
        Container::open_with_options(&source, limits, &cancel, options(Mode::Compatible, &log))
            .and_then(|book| book.read(path, &cancel));
    assert_eq!(result, Err(expected));
    assert!(
        log.entries()
            .iter()
            .all(|e| e.outcome != Outcome::Recovered)
    );
}

#[test]
fn corrupt_or_over_budget_candidates_never_succeed() {
    let limits = Limits::default();
    let mut base = fixture(&[], false);
    let (local, central) = set_flags(&mut base, XML, 0x0816);
    let start = local + 30 + XML.len();
    let mut stream = base.clone();
    stream[start] = 0xff;
    rejects(stream, XML, limits, Error::CorruptMember);
    for (field, value, error) in [
        (14, 0, Error::CorruptMember),
        (18, 1, Error::CorruptMember),
        (18, u32::MAX - 1, Error::InvalidZip),
        (22, 10, Error::LimitExceeded),
        (22, 15, Error::CorruptMember),
    ] {
        let mut bytes = base.clone();
        put32(&mut bytes, local + field, value);
        put32(&mut bytes, central + field + 2, value);
        rejects(bytes, XML, limits, error);
    }
    // Grow the last compressed member past stream end, keeping both headers
    // and the directory offset consistent. The output and CRC still match.
    let mut trailing = base;
    let (_, directory) = headers(&trailing, "mimetype");
    let packed = (directory - start + 1) as u32;
    put32(&mut trailing, local + 18, packed);
    put32(&mut trailing, central + 20, packed);
    let eocd = trailing.len() - 22;
    put32(&mut trailing, eocd + 16, directory as u32 + 1);
    trailing.insert(directory, 0);
    rejects(trailing, XML, limits, Error::CorruptMember);

    let mut extra = fixture(&[(CHAPTER, &[0; 16_384])], false);
    set_flags(&mut extra, CHAPTER, 0x0816);
    rejects(
        extra,
        CHAPTER,
        Limits {
            expansion_ratio: 2,
            ..limits
        },
        Error::LimitExceeded,
    );
    let mut duplicate = fixture(&[(XML, b"other")], false);
    set_flags(&mut duplicate, XML, 0x0816);
    rejects(duplicate, XML, limits, Error::DuplicatePath);

    let mut wrong = archive(&[("mimetype", b"application/epub+ziP"), (XML, b"")], false);
    set_flags(&mut wrong, "mimetype", 0x0816);
    rejects(wrong, XML, limits, Error::InvalidContainer);
}
