//! The same pinned inputs and limits apply to both parser policies.
#[path = "support/pdf.rs"]
mod pdf;

use hebi::{
    compat::{Cause, Diagnostics, Location, Mode, Options, Outcome, Stage},
    pdf::{Bootstrap, Error, Limits, graphics::glyphs::Extraction},
    source::{ByteSource, Cancellation, MemorySource, ReadError},
};
use std::{cell::Cell, ops::Range};

const MODES: [Mode; 2] = [Mode::Strict, Mode::Compatible];

fn options(mode: Mode, log: &Diagnostics) -> Options<'_> {
    Options {
        mode,
        diagnostics: Some(log),
    }
}

fn input() -> MemorySource {
    pdf::document(&[
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 100 100]/Resources<<>>>>",
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
        "<</Length 1>>\nstream\nq\nendstream",
    ])
}

#[test]
fn only_one_padding_byte_can_be_recovered_and_offsets_are_unchanged() {
    let cancel = Cancellation::default();
    let src = input();
    let bytes = src.read(0..src.size(), &cancel).unwrap();
    let control = Bootstrap::open(&src, &cancel, Limits::default()).unwrap();
    assert_eq!(Options::default().mode, Mode::Compatible);
    for tail in [
        b"\0".as_slice(),
        b"\0\0",
        b"\0garbage",
        b"\nstartxref\n0\n%%EOF\n\0",
    ] {
        let padded = MemorySource::new([bytes.as_slice(), tail].concat());
        for mode in MODES {
            let log = Diagnostics::default();
            let result = Bootstrap::open_with_options(
                &padded,
                &cancel,
                Limits::default(),
                options(mode, &log),
            );
            let entries = log.entries();
            assert_eq!(entries.len(), 1);
            if tail == b"\0" && mode == Mode::Compatible {
                let pdf = result.unwrap();
                assert_eq!(pdf.revisions(), control.revisions());
                assert_eq!(pdf.entry(3), control.entry(3));
                assert_eq!(entries[0].outcome, Outcome::Recovered);
                assert_eq!(entries[0].location, Location::PdfTrailer);
            } else {
                assert!(result.is_err());
                assert_eq!(entries[0].outcome, Outcome::Rejected);
            }
        }
    }
}

#[test]
fn no_retry_on_budget_cancellation_or_snapshot_change() {
    struct Changed(Cell<usize>);
    impl ByteSource for Changed {
        fn size(&self) -> u64 {
            1024
        }
        fn read(&self, _: Range<u64>, _: &Cancellation) -> Result<Vec<u8>, ReadError> {
            self.0.set(self.0.get() + 1);
            Err(ReadError::SourceChanged)
        }
    }

    for mode in MODES {
        let changed = Changed(Cell::new(0));
        let log = Diagnostics::default();
        let options = options(mode, &log);
        let source = input();
        let cancel = Cancellation::default();
        let limited = Limits {
            entries: 1,
            ..Limits::default()
        };
        assert_eq!(
            Bootstrap::open_with_options(&source, &cancel, limited, options).err(),
            Some(Error::Limit)
        );
        assert_eq!(
            Bootstrap::open_with_options(&changed, &cancel, Limits::default(), options).err(),
            Some(Error::Read(ReadError::SourceChanged))
        );
        assert_eq!(changed.0.get(), 1);
        cancel.cancel();
        assert_eq!(
            Bootstrap::open_with_options(&source, &cancel, Limits::default(), options).err(),
            Some(Error::Read(ReadError::Cancelled))
        );
        let entries = log.entries();
        assert_eq!(
            entries.iter().map(|d| d.cause).collect::<Vec<_>>(),
            [Cause::Limit, Cause::Stale, Cause::Cancelled]
        );
        assert!(entries.iter().all(|d| d.outcome == Outcome::Rejected));
    }
}

#[test]
fn lazy_pdf_errors_keep_the_stage_and_object() {
    let cancel = Cancellation::default();
    for mode in MODES {
        let log = Diagnostics::default();
        let future = pdf::document(&["<</Type/Catalog/Version/9.9/Pages 2 0 R>>"]);
        let pdf =
            Bootstrap::open_with_options(&future, &cancel, Limits::default(), options(mode, &log))
                .unwrap();
        assert_eq!(
            pdf.page_tree(&cancel).err(),
            Some(Error::UnsupportedVersion)
        );
        let entry = log.entries()[0];
        assert_eq!(
            (entry.code, entry.location),
            ("unsupported_version", Location::Catalog)
        );

        let src = input();
        let pdf =
            Bootstrap::open_with_options(&src, &cancel, Limits::default(), options(mode, &log))
                .unwrap();
        let tree = pdf.page_tree(&cancel).unwrap();
        assert_eq!(tree.page(1, &cancel), Err(Error::Bounds));
        let page = tree.page(0, &cancel).unwrap();
        let stopped = Cancellation::default();
        stopped.cancel();
        assert_eq!(
            pdf.glyphs(&page, Extraction::Allowed, &stopped).err(),
            Some(Error::Read(ReadError::Cancelled))
        );
        let entries = log.entries();
        assert_eq!(entries[1].location, Location::Page(1));
        assert_eq!(entries[2].stage, Stage::Page);
        assert_eq!(entries[2].location, Location::PdfObject(3, 0));
        assert_eq!(entries[2].cause, Cause::Cancelled);
    }
}
