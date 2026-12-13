//! Exercise the real opening and format paths with a controlled presenter.
#[path = "support/pdf.rs"]
mod pdf;

use hebi::{
    access::{AccessError, Grant, Operation, Policy, Provider, Reply},
    compat::{Cause, Diagnostics, Mode, Options},
    epub::publication::OccurrenceId,
    locator::Revision,
    session::{
        Event, InstanceId, Notice, Outcome, State,
        budget::{BudgetedSession, Reservation},
        reading::{Content, Document, Error, Input, Navigate, Reader, Target},
    },
    source::{ByteSource, Cancellation, MemorySource, ReadError},
};

type Presenter = Reader<u32, u16>;
const BUFFER_LIMIT: u64 = 2 << 20;
const COST: Reservation = Reservation {
    input: 1,
    workspace: 2,
    output: 3,
    in_flight: 6,
};

fn pages(last: &str) -> MemorySource {
    let page = "<</Type/Page/Parent 2 0 R>>";
    pdf::document(&[
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Count 3/Kids[4 0 R 3 0 R 5 0 R]/MediaBox[0 0 100 200]/Resources<<>>>>",
        page,
        page,
        last,
    ])
}

const LAST: &str = "<</Type/Page/Parent 2 0 R/Rotate 90>>";

fn probe(src: &dyn ByteSource, outcome: Outcome) -> (BudgetedSession, Document<'_>) {
    probe_with_options(src, outcome, Options::default())
}

fn probe_with_options<'a>(
    src: &'a dyn ByteSource,
    outcome: Outcome,
    options: Options<'a>,
) -> (BudgetedSession, Document<'a>) {
    let mut budget = BudgetedSession::new(128 << 20, BUFFER_LIMIT);
    let start = budget
        .step(Event::Open { source: 9 }, |_| COST)
        .unwrap()
        .effect
        .unwrap();
    let document = Document::probe_with_options(&budget, src, options).unwrap();
    let _ = budget
        .step(Event::Complete(start.id, outcome), |_| COST)
        .unwrap();
    (budget, document)
}

fn open<'a>(budget: BudgetedSession, document: &'a Document<'_>) -> (Presenter, Content<'a>) {
    document
        .load(budget, "library:book".into(), None, None, 0)
        .unwrap()
}

#[test]
fn format_root_belongs_to_one_live_open_even_for_identical_bytes() {
    let src = pages(LAST);
    let (budget, doc) = probe(&src, Outcome::Public);
    let (mut reader, content) = open(budget, &doc);
    let (budget, other) = probe(&src, Outcome::Public);
    let (_, foreign) = open(budget, &other);
    assert!(reader.root(&content, 0).is_some());
    assert!(reader.root(&foreign, 0).is_none());
    reader.invalidate(Event::Close);
    assert!(reader.root(&content, 0).is_none());
}

#[test]
fn concurrent_views_cancel_independently_and_confirm_real_page_order() {
    let src = pages(LAST);
    let (budget, doc) = probe(&src, Outcome::Public);
    let (mut reader, content) = open(budget, &doc);
    assert_eq!(reader.session().state(), State::Ready);
    let left = reader.attach(0).unwrap();
    let right = reader.attach(0).unwrap();
    let a = reader.dispatch(left, COST, 0).unwrap().unwrap();
    assert!(reader.dispatch(left, COST, 0).unwrap().is_none());
    let other = reader.dispatch(right, COST, 0).unwrap().unwrap();
    let Input::Pdf { page, .. } = content.read(&a).unwrap() else {
        panic!()
    };
    assert_eq!(page.reference, (4, 0));
    assert!(reader.complete(&a, Some((page.reference.0, page.rotation)), 1));
    assert!(!reader.complete(&a, Some((9, 9)), 1));
    let view = reader.view(left, 1).unwrap();
    assert!(view.displayed().is_none() && view.hit_geometry().is_none());
    let first = view.pending().unwrap().id;
    assert!(!reader.confirm(right, first, 1));
    assert!(reader.confirm(left, first, 1));
    assert!(reader.navigate(left, Navigate::Next));
    let b = reader.dispatch(left, COST, 1).unwrap().unwrap();
    let holder = reader.lease(&b).unwrap();
    assert!(reader.navigate(left, Navigate::Next));
    assert_eq!(
        content.read(&b).err(),
        Some(Error::Read(ReadError::Cancelled))
    );
    assert!(other.cancellation().check().is_ok());
    let c = reader.dispatch(left, COST, 1).unwrap().unwrap();
    let Input::Pdf { page, .. } = content.read(&c).unwrap() else {
        panic!()
    };
    assert_eq!(page.reference, (5, 0));
    assert!(reader.complete(&c, Some((page.reference.0, page.rotation)), 1));
    let view = reader.view(left, 1).unwrap();
    assert_eq!(view.hit_geometry(), Some(&0));
    let last = view.pending().unwrap().id;
    assert!(reader.confirm(left, last, 2));
    assert!(!reader.complete(&b, Some((3, 0)), 2));
    reader.detach(right);
    assert!(other.cancellation().check().is_err());
    assert!(!reader.complete(&other, None, 2));
    let shown = reader.view(left, 2).unwrap().displayed().unwrap();
    assert_eq!(
        (shown.position, shown.pixels, shown.geometry),
        (Target::Page(2), 5, 90)
    );
    assert_eq!(reader.reserved().total(), 12);
    assert_eq!(reader.invalidate(Event::Close), Some(Notice::Closed));
    assert_eq!(reader.reserved().total(), 6);
    assert!(reader.release(holder));
    assert!(!reader.release(holder));
    assert_eq!(reader.reserved().total(), 0);
}

#[test]
fn budget_failure_preserves_request_and_source_change_invalidates_work() {
    let src = pages(LAST);
    let (budget, doc) = probe(&src, Outcome::Public);
    let (mut reader, content) = open(budget, &doc);
    let id = reader.attach(0).unwrap();
    let bad = Reservation {
        in_flight: BUFFER_LIMIT + 1,
        ..COST
    };
    assert!(reader.dispatch(id, bad, 0).is_err());
    assert_eq!(reader.reserved().total(), 0);
    let job = reader.dispatch(id, COST, 0).unwrap().unwrap();
    let verification = reader.verify_revision(0).unwrap().unwrap();
    assert!(reader.verify_revision(0).unwrap().is_none());
    let instance = reader.session().instance().unwrap();
    assert_eq!(
        reader.invalidate(Event::SourceChanged(instance)),
        Some(Notice::Stale)
    );
    assert!(!reader.complete(&job, Some((1, 2)), 0));
    assert!(reader.view(id, 0).is_none());
    assert_eq!(
        reader.bind_revision(verification.run(&content), 0),
        Err(Error::Stale)
    );
    assert!(matches!(reader.identity().revision, Revision::Temporary(_)));
    assert_eq!(reader.reserved().total(), 0);
}

#[test]
fn revision_requires_the_pinned_bytes_even_for_the_same_name_and_length() {
    // The only changed byte is beyond the first 64 KiB digest chunk.
    let padding = " ".repeat(1 << 16);
    let original = pages(&format!("{padding}{LAST}"));
    let changed = pages(&format!("{padding}<</Type/Page/Parent 2 0 R/Rotate -0>>"));
    assert_eq!(original.size(), changed.size());
    let (b1, doc1) = probe(&original, Outcome::Public);
    let (b2, doc2) = probe(&changed, Outcome::Public);
    let (mut first, one) = open(b1, &doc1);
    let (mut second, two) = open(b2, &doc2);
    assert_ne!(first.identity(), second.identity());
    let other = first.verify_revision(0).unwrap().unwrap().run(&two);
    assert_eq!(
        first.bind_revision(other, 0),
        Err(Error::Read(ReadError::Unpinned))
    );
    for (reader, content) in [(&mut first, &one), (&mut second, &two)] {
        let digest = reader.verify_revision(1).unwrap().unwrap().run(content);
        reader.bind_revision(digest, 1).unwrap();
        assert!(reader.verify_revision(1).unwrap().is_none());
        assert!(matches!(reader.identity().revision, Revision::Stable(_)));
        assert_eq!(reader.reserved().total(), 0);
    }
    assert_ne!(first.identity(), second.identity());
    let (b3, doc3) = probe(&original, Outcome::Public);
    let (mut reopened, three) = open(b3, &doc3);
    let digest = reopened.verify_revision(2).unwrap().unwrap().run(&three);
    reopened.bind_revision(digest, 2).unwrap();
    assert_eq!(reopened.identity(), first.identity());
}

struct ProviderUntilTen;

impl Provider for ProviderUntilTen {
    fn authorize(&mut self, _: InstanceId, _: u64) -> Result<Grant, AccessError> {
        Ok(Grant {
            domain: 1,
            expires_at: 10,
            permissions: vec![Operation::Read],
            ocr_regions: vec![],
        })
    }
}

#[test]
fn revocation_or_expiry_between_submission_and_display_locks_every_view() {
    for (mode, explicit) in [
        (Mode::Strict, true),
        (Mode::Strict, false),
        (Mode::Compatible, true),
        (Mode::Compatible, false),
    ] {
        let src = pages(LAST);
        let log = Diagnostics::default();
        let options = Options {
            mode,
            diagnostics: Some(&log),
        };
        let (mut budget, doc) = probe_with_options(&src, Outcome::Protected, options);
        let request = budget
            .step(Event::Unlock, |_| COST)
            .unwrap()
            .effect
            .unwrap();
        let read = vec![Operation::Read];
        let policy = Policy {
            build: read.clone(),
            host: read.clone(),
            publication: read.clone(),
            user: read,
        };
        let (_, access) = Reply::request(request, &mut ProviderUntilTen)
            .unwrap()
            .complete(1, policy, |event| budget.step(event, |_| COST))
            .unwrap();
        let (mut reader, content) = doc
            .load::<u8, u8>(
                budget,
                "id".into(),
                Some("v1".into()),
                Some(access.unwrap()),
                1,
            )
            .unwrap();
        assert!(reader.verify_revision(1).unwrap().is_none());
        let id = reader.attach(1).unwrap();
        let right = reader.attach(1).unwrap();
        let job = reader.dispatch(id, COST, 2).unwrap().unwrap();
        let other = reader.dispatch(right, COST, 2).unwrap().unwrap();
        assert!(reader.complete(&job, Some((1, 2)), 3));
        let pending = reader.view(id, 3).unwrap().pending().unwrap().id;
        let instance = reader.session().instance().unwrap();
        assert_eq!(
            reader.invalidate(Event::Revoked {
                instance,
                generation: 0
            }),
            None
        );
        if explicit {
            assert_eq!(
                reader.invalidate(Event::Revoked {
                    instance,
                    generation: 1
                }),
                Some(Notice::Locked)
            );
        }
        let now = if explicit { 4 } else { 10 };
        assert!(reader.root(&content, now).is_none());
        assert!(!reader.confirm(id, pending, now));
        assert_eq!(reader.session().state(), State::Locked);
        assert!(reader.view(id, now).is_none());
        assert!(other.cancellation().check().is_err());
        assert_eq!(
            content.read(&other).err(),
            Some(Error::Read(ReadError::Cancelled))
        );
        assert_eq!(log.entries().len(), 1);
        assert_eq!(log.entries()[0].cause, Cause::Cancelled);
        assert!(!reader.complete(&other, Some((2, 3)), now));
        assert_eq!(reader.reserved().total(), 0);
    }
}

#[test]
#[ignore = "Requires W3C RTL and PDF Association offset examples"]
fn read_real_chapter_and_pdf_streams_before_presentation() {
    for (env, name) in [
        ("HEBI_EPUB_EXAMPLES", "pkg-spine-progression_rtl.epub"),
        ("HEBI_PDF_EXAMPLES", "PDF 2.0 with offset start.pdf"),
    ] {
        let path = std::path::PathBuf::from(std::env::var_os(env).unwrap()).join(name);
        let (ready, session) = std::sync::mpsc::channel();
        let (dispatch, work) = std::sync::mpsc::channel();
        let executor = std::thread::spawn(move || {
            let src = MemorySource::from_file(path, 1 << 20, &Cancellation::default()).unwrap();
            let (budget, doc) = probe(&src, Outcome::Public);
            let (reader, content) = open(budget, &doc);
            ready.send(reader).unwrap();
            let job = work.recv().unwrap();
            let chapter = match content.read(&job).unwrap() {
                Input::Epub(input) => Some(input),
                Input::Pdf { pdf, page } => {
                    assert_eq!(page.reference, (4, 0));
                    let contents = pdf
                        .page_contents(page.reference, job.cancellation())
                        .unwrap();
                    assert_eq!(contents[0].reference, (6, 0));
                    assert!(
                        std::str::from_utf8(&contents[0].data)
                            .unwrap()
                            .contains("This is a PDF 2.0 document")
                    );
                    None
                }
            };
            (job, chapter)
        });
        let mut reader = session.recv().unwrap();
        let view = reader.attach(0).unwrap();
        if env == "HEBI_EPUB_EXAMPLES" {
            assert!(reader.navigate(view, Navigate::GoTo(2)));
        }
        let job = reader
            .dispatch(
                view,
                Reservation {
                    input: 1 << 20,
                    workspace: 1 << 20,
                    in_flight: 1 << 20,
                    ..COST
                },
                0,
            )
            .unwrap()
            .unwrap();
        let lease = reader.lease(&job).unwrap();
        dispatch.send(job).unwrap();
        let (job, input) = executor.join().unwrap();
        assert_eq!(input.is_some(), env == "HEBI_EPUB_EXAMPLES");
        if let Some(input) = &input {
            let other = reader.attach(1).unwrap();
            assert!(reader.chapter(other, input, 1).is_none());
            let chapter = reader.chapter(view, input, 1).unwrap();
            assert_eq!(chapter.occurrence, OccurrenceId(2));
            assert_eq!(chapter.path, "EPUB/content_003.xhtml");
            assert!(chapter.xhtml.contains("third"));
        }
        assert!(reader.complete(&job, Some((1, 2)), 1));
        let frame = reader.view(view, 1).unwrap().pending().unwrap().id;
        assert!(reader.confirm(view, frame, 2));
        assert_eq!(reader.view(view, 2).unwrap().hit_geometry(), Some(&2));
        if let Some(input) = &input {
            assert!(reader.chapter(view, input, 2).is_some());
            assert!(reader.navigate(view, Navigate::Redraw));
            assert!(reader.chapter(view, input, 2).is_none());
        }
        reader.detach(view);
        assert_eq!(reader.reserved().total(), 1 << 20);
        drop(input);
        assert!(reader.release(lease));
        assert_eq!(reader.reserved().total(), 0);
    }
}
