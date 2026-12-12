use hebi::source::*;
use std::{cell::Cell, ops::Range};

#[test]
fn exact_or_error() {
    let source = MemorySource::new(b"reader".to_vec());
    let cancel = Cancellation::default();
    let source: &dyn ByteSource = &source;
    assert_eq!(source.read(2..6, &cancel).unwrap(), b"ader");
    assert_eq!(source.read(0..2, &cancel).unwrap(), b"re");
    assert_eq!(source.read(6..6, &cancel), Ok(vec![]));
    for range in [7..7, 5..7, Range { start: 5, end: 4 }, 0..u64::MAX] {
        assert_eq!(source.read(range, &cancel), Err(ReadError::OutOfBounds));
    }
    cancel.cancel();
    assert_eq!(source.read(0..1, &cancel), Err(ReadError::Cancelled));
}

#[test]
fn file_copy_survives_overwrite() {
    let path = std::env::temp_dir().join(format!("hebi-source-{}", std::process::id()));
    std::fs::File::create_new(&path).unwrap();
    std::fs::write(&path, b"old").unwrap();
    let cancel = Cancellation::default();
    assert!(matches!(
        MemorySource::from_file(&path, 2, &cancel),
        Err(ReadError::TooLarge)
    ));
    let source = MemorySource::from_file(&path, 3, &cancel).unwrap();
    std::fs::write(&path, b"new").unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(source.read(0..3, &cancel).unwrap(), b"old");
}

const OFFSET: u64 = 1 << 32;

fn snapshot() -> Snapshot {
    Snapshot {
        resource: "book".into(),
        version: "v1".into(),
        size: OFFSET + 2,
    }
}

struct Mock<'a>(&'a Cell<u8>);
impl RangeFetcher for Mock<'_> {
    fn fetch(
        &self,
        expected: &Snapshot,
        range: Range<u64>,
        cancel: &Cancellation,
    ) -> Result<Response, ReadError> {
        assert_eq!(expected, &snapshot());
        assert_eq!(range, OFFSET..OFFSET + 2);
        let mut response = Response {
            snapshot: expected.clone(),
            range,
            bytes: vec![1, 2],
        };
        match self.0.get() {
            0 => (),
            1 => response.snapshot.version = "v2".into(),
            2 => response.snapshot.size += 1,
            3 => response.snapshot.resource = "other".into(),
            4 => response.range = 0..2,
            5 => response.bytes.truncate(1),
            6 => response.bytes.push(3),
            7 => cancel.cancel(),
            _ => panic!("unexpected fetch"),
        }
        Ok(response)
    }
}

#[test]
fn conditional_reads_never_accept_mixed_versions() {
    use ReadError::*;
    let mode = Cell::new(0);
    let source = RemoteSource::new(snapshot(), Mock(&mode)).unwrap();
    let cancel = Cancellation::default();
    let read = || source.read(OFFSET..OFFSET + 2, &cancel);
    assert_eq!(read(), Ok(vec![1, 2]));
    for (index, error) in [
        SourceChanged,
        SourceChanged,
        SourceChanged,
        InvalidResponse,
        ShortRead,
        InvalidResponse,
        Cancelled,
    ]
    .into_iter()
    .enumerate()
    {
        mode.set(index as u8 + 1);
        assert_eq!(read(), Err(error));
    }
    mode.set(8);
    assert_eq!(read(), Err(Cancelled));
    assert_eq!(source.read(0..0, &Cancellation::default()), Ok(vec![]));
    assert_eq!(
        source.read(OFFSET..OFFSET + 3, &Cancellation::default()),
        Err(OutOfBounds)
    );
    for version in ["", "W/\"weak\"", "*"] {
        assert!(matches!(
            RemoteSource::new(
                Snapshot {
                    version: version.into(),
                    ..snapshot()
                },
                Mock(&mode)
            ),
            Err(Unpinned)
        ));
    }
}
