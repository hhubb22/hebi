use super::*;
use Event::*;
use Outcome::*;

const OPEN: Event = Open { source: 42 };

fn start(s: &mut Session) -> WorkId {
    let probe = s.step(OPEN).effect.unwrap();
    assert_eq!(probe.stage, Stage::Probe);
    assert_eq!(probe.source, 42);
    assert_eq!(s.state(), State::Probing);
    probe.id
}

#[test]
fn controlled_executor_replays_unlock_and_retry() {
    let mut s = Session::default();
    // Replay starts from the same identity in an isolated test executor.
    let mut replay = Session { ..s };
    let mut trace = Vec::new();
    let mut send = |event| {
        let output = s.step(event);
        trace.push((event, s.state(), s.generation(), output));
        output
    };
    let probe = send(OPEN).effect.unwrap();
    assert_eq!(
        send(Complete(probe.id, Protected)).notice,
        Some(Notice::Locked)
    );
    let grant = send(Unlock).effect.unwrap();
    assert_eq!(grant.stage, Stage::RequestGrant);
    assert_eq!(send(Unlock), Output::default());
    assert_eq!(
        send(Complete(grant.id, Failed(Failure::Denied))).notice,
        Some(Notice::Error {
            stage: Stage::RequestGrant,
            reason: Failure::Denied
        })
    );
    let retry = send(Unlock).effect.unwrap();
    assert_eq!(send(Complete(grant.id, Granted)), Output::default());
    let load = send(Complete(retry.id, Granted)).effect.unwrap();
    assert_eq!(load.generation, 1);
    assert_eq!(load.stage, Stage::LoadRoot);
    assert_eq!(
        send(Complete(load.id, RootReady)).notice,
        Some(Notice::Ready)
    );
    assert_eq!(send(Close).notice, Some(Notice::Closed));
    for (event, state, generation, expected) in trace {
        assert_eq!(replay.step(event), expected);
        assert_eq!((replay.state(), replay.generation()), (state, generation));
    }
}

#[test]
fn close_reopen_rejects_old_foreign_duplicate_and_wrong_stage_callbacks() {
    let mut s = Session::default();
    let old = start(&mut s);
    assert_eq!(s.step(Close).cancel, Some(old));
    assert_eq!(s.step(Complete(old, Public)), Output::default());
    assert_eq!(s.instance(), None);
    let current = start(&mut s);
    assert_ne!(current.instance, old.instance);
    let foreign = start(&mut Session::default());
    for event in [
        Complete(old, Public),
        Complete(foreign, Public),
        Complete(current, RootReady),
        SourceChanged(old.instance),
        OPEN,
    ] {
        assert_eq!(s.step(event), Output::default());
        assert_eq!(s.state(), State::Probing);
    }
    let load = s.step(Complete(current, Public)).effect.unwrap();
    assert_eq!(s.state(), State::Loading);
    assert_eq!(s.step(Complete(current, Protected)), Output::default());
    assert_eq!(
        s.step(Complete(load.id, RootReady)).notice,
        Some(Notice::Ready)
    );
    assert_eq!(
        s.step(Complete(load.id, Failed(Failure::Corrupt))),
        Output::default()
    );
    assert_eq!(s.state(), State::Ready);
}

#[test]
fn revoke_and_replace_invalidate_pending_results() {
    let mut s = Session::default();
    let probe = start(&mut s);
    let load = s.step(Complete(probe, Public)).effect.unwrap();
    let revoke = Revoked {
        instance: probe.instance,
        generation: 0,
    };
    assert_eq!(s.step(revoke).cancel, Some(load.id));
    assert_eq!(s.state(), State::Locked);
    assert_eq!(s.step(Complete(load.id, RootReady)), Output::default());
    let grant = s.step(Unlock).effect.unwrap();
    let retry = s.step(Complete(grant.id, Granted)).effect.unwrap();
    assert_eq!(retry.generation, 2);
    assert_eq!(s.step(revoke), Output::default());
    assert_eq!(s.step(SourceChanged(probe.instance)).cancel, Some(retry.id));
    assert_eq!(s.step(Complete(retry.id, RootReady)), Output::default());
    assert_eq!(s.state(), State::Stale);
}

#[test]
fn fatal_error_requires_fresh_instance() {
    let mut s = Session::default();
    let probe = start(&mut s);
    assert_eq!(
        s.step(Complete(probe, Failed(Failure::Corrupt))).notice,
        Some(Notice::Error {
            stage: Stage::Probe,
            reason: Failure::Corrupt
        })
    );
    assert_eq!(s.state(), State::Failed);
    assert_eq!(s.step(OPEN), Output::default());
    assert_eq!(s.step(Close).notice, Some(Notice::Closed));
    assert_ne!(start(&mut s).instance, probe.instance);
}

mod reading_helpers {
    use super::{
        Event, Outcome,
        budget::{BudgetedSession, Reservation},
        reading::{
            Content, Document, EpubRangeMatch, Error as ReadingError, FrameGeometry, FrameOverlay,
            Input, Navigate, Reader, Resume, ResumePolicy, Root,
        },
    };
    use crate::{
        epub::cfi::Index,
        locator::{Anchor, Bias, Context, EpubPoint, Identity, Locator, PdfPoint, Revision, Unit},
        pdf::{
            self,
            graphics::glyphs::{Extraction, TextLayer},
        },
        sidecar::{Edit, Geometry, SaveQueue, Scope},
        source::{ByteSource, Cancellation, MemorySource},
    };
    use std::ops::Range;

    const COST: Reservation = Reservation {
        input: 1 << 20,
        workspace: 1 << 20,
        output: 1 << 20,
        in_flight: 1 << 20,
    };

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum TestOverlay {
        Epub(u64, u64),
        Pdf(Range<usize>),
    }

    struct StartOnlyOverlay;

    impl FrameOverlay for StartOnlyOverlay {
        type Overlay = TestOverlay;
        type Pdf = TextLayer;
        const EPUB_RANGE: EpubRangeMatch = EpubRangeMatch::StartOnly;

        fn text_layer(pdf: &Self::Pdf) -> &TextLayer {
            pdf
        }

        fn epub(start: &EpubPoint, end: &EpubPoint) -> TestOverlay {
            TestOverlay::Epub(start.offset, end.offset)
        }

        fn pdf(range: Range<usize>) -> TestOverlay {
            TestOverlay::Pdf(range)
        }
    }

    struct BothEndpointsOverlay;

    impl FrameOverlay for BothEndpointsOverlay {
        type Overlay = TestOverlay;
        type Pdf = TextLayer;
        const EPUB_RANGE: EpubRangeMatch = EpubRangeMatch::BothEndpoints;

        fn text_layer(pdf: &Self::Pdf) -> &TextLayer {
            pdf
        }

        fn epub(start: &EpubPoint, end: &EpubPoint) -> TestOverlay {
            TestOverlay::Epub(start.offset, end.offset)
        }

        fn pdf(range: Range<usize>) -> TestOverlay {
            TestOverlay::Pdf(range)
        }
    }

    fn epub_point(occurrence: u32, resource: &str, offset: u64, bias: Bias) -> EpubPoint {
        EpubPoint {
            occurrence,
            resource: resource.into(),
            node_path: vec![1, 0],
            offset,
            unit: Unit::Utf16CodeUnit,
            bias,
        }
    }

    fn pdf_source(objects: &[&str]) -> MemorySource {
        let mut out = String::from("%PDF-1.7\n");
        let mut offsets = String::new();
        for (i, value) in objects.iter().enumerate() {
            offsets.push_str(&format!("{:010} 00000 n\r\n", out.len()));
            out.push_str(&format!("{} 0 obj\n{value}\nendobj\n", i + 1));
        }
        let xref = out.len();
        let size = objects.len() + 1;
        out.push_str(&format!(
            "xref\n0 {size}\n0000000000 65535 f\r\n{offsets}trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n"
        ));
        MemorySource::new(out.into_bytes())
    }

    fn epub_source(body: &str) -> MemorySource {
        let container = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
            <rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/>
            </rootfiles></container>"#;
        let opf = r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
            <metadata/><manifest>
              <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
              <item id="c" href="ch1.xhtml" media-type="application/xhtml+xml"/>
            </manifest>
            <spine id="order"><itemref idref="c" id="main"/></spine></package>"#;
        let xhtml = format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Test</title></head><body>{body}</body></html>"#
        );
        let mut bytes = Vec::new();
        let mut directory = Vec::new();
        let members = [
            ("mimetype", "application/epub+zip"),
            ("META-INF/container.xml", container),
            ("OPS/book.opf", opf),
            (
                "OPS/nav.xhtml",
                "<html xmlns='http://www.w3.org/1999/xhtml'><head/><body/></html>",
            ),
            ("OPS/ch1.xhtml", &xhtml),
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
        MemorySource::new(bytes)
    }

    fn open_doc(src: &dyn ByteSource) -> (BudgetedSession, Document<'_>) {
        let mut budget = BudgetedSession::new(64 << 20, 16 << 20);
        let probe = budget
            .step(Event::Open { source: 1 }, |_| COST)
            .unwrap()
            .effect
            .unwrap();
        let doc = Document::probe(&budget, src).unwrap();
        let _ = budget
            .step(Event::Complete(probe.id, Outcome::Public), |_| COST)
            .unwrap();
        (budget, doc)
    }

    fn load_doc<'a, P, G>(
        budget: BudgetedSession,
        doc: &'a Document<'_>,
    ) -> (Reader<P, G>, Content<'a>) {
        doc.load(budget, "book".into(), Some("v1".into()), None, 0)
            .unwrap()
    }

    fn pdf_position(page: (u32, u16)) -> Anchor {
        Anchor::Pdf {
            start: PdfPoint {
                page,
                destination: None,
                quads: vec![],
                structure: None,
                mcid: None,
                glyph: None,
            },
            end: None,
        }
    }

    #[test]
    fn frame_geometry_epub_start_only_vs_both_endpoints() {
        let position = Anchor::Epub {
            cfi: "epubcfi(/6/2!/4/2/1:0)".into(),
            start: epub_point(0, "OPS/ch1.xhtml", 0, Bias::After),
            end: None,
        };
        let start_only = FrameGeometry::<StartOnlyOverlay>::new(position.clone(), None);
        let both = FrameGeometry::<BothEndpointsOverlay>::new(position.clone(), None);
        assert_eq!(start_only.anchor(), &position);

        let same_chapter = Anchor::Epub {
            cfi: "epubcfi(/6/2!/4/2,/1:1,/1:5)".into(),
            start: epub_point(0, "OPS/ch1.xhtml", 1, Bias::After),
            end: Some(epub_point(0, "OPS/ch1.xhtml", 5, Bias::Before)),
        };
        assert_eq!(
            start_only.project(&same_chapter),
            Some(TestOverlay::Epub(1, 5))
        );
        assert_eq!(both.project(&same_chapter), Some(TestOverlay::Epub(1, 5)));

        let cross_chapter = Anchor::Epub {
            cfi: "epubcfi(/6/2!/4/2,/1:1,/1:9)".into(),
            start: epub_point(0, "OPS/ch1.xhtml", 1, Bias::After),
            end: Some(epub_point(1, "OPS/ch2.xhtml", 9, Bias::Before)),
        };
        assert_eq!(
            start_only.project(&cross_chapter),
            Some(TestOverlay::Epub(1, 9))
        );
        assert_eq!(both.project(&cross_chapter), None);

        let other_chapter = Anchor::Epub {
            cfi: "epubcfi(/6/4!/4/2,/1:1,/1:5)".into(),
            start: epub_point(1, "OPS/ch2.xhtml", 1, Bias::After),
            end: Some(epub_point(1, "OPS/ch2.xhtml", 5, Bias::Before)),
        };
        assert_eq!(start_only.project(&other_chapter), None);
        assert_eq!(both.project(&other_chapter), None);
        assert_eq!(start_only.project(&position), None);
        assert_eq!(both.project(&position), None);

        let identity = Identity {
            document_id: "book".into(),
            revision: Revision::Stable("storage:v1".into()),
        };
        let hit = Locator {
            identity,
            anchor: cross_chapter.clone(),
            context: Some(Context {
                prefix: String::new(),
                quote: "test".into(),
                suffix: String::new(),
            }),
        };
        assert_eq!(
            start_only.select(hit.clone()),
            Some((cross_chapter, hit.context.clone()))
        );
        assert_eq!(both.select(hit), None);

        let chapter_only = Anchor::Epub {
            cfi: "epubcfi(/6/2)".into(),
            start: EpubPoint {
                unit: Unit::ChildIndex,
                ..epub_point(0, "OPS/ch1.xhtml", 0, Bias::After)
            },
            end: None,
        };
        let non_text_start = FrameGeometry::<StartOnlyOverlay>::new(chapter_only.clone(), None);
        let non_text_both = FrameGeometry::<BothEndpointsOverlay>::new(chapter_only, None);
        assert_eq!(non_text_start.project(&same_chapter), None);
        assert_eq!(non_text_both.project(&same_chapter), None);
    }

    #[test]
    fn frame_geometry_pdf_range_projection() {
        let stream = "BT /F1 12 Tf 72 720 Td (Hello) Tj ET";
        let content_obj = format!("<</Length {}>>\nstream\n{stream}\nendstream", stream.len());
        let src = pdf_source(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 200 200]/Resources<</Font<</F1 4 0 R>>>>>>",
            "<</Type/Page/Parent 2 0 R/Contents 5 0 R>>",
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
            &content_obj,
        ]);
        let (budget, doc) = open_doc(&src);
        let (mut reader, content) =
            load_doc::<u32, FrameGeometry<BothEndpointsOverlay>>(budget, &doc);
        let view = reader.attach(0).unwrap();
        let job = reader.dispatch(view, COST, 0).unwrap().unwrap();
        let Input::Pdf { pdf, page } = content.read(&job).unwrap() else {
            panic!("expected PDF input");
        };
        let (_, text) = pdf
            .glyphs(&page, Extraction::Allowed, job.cancellation())
            .unwrap();
        let locator = text.locator(reader.identity().clone(), 1..4).unwrap();
        let pos = pdf_position(page.reference);

        let with_text = FrameGeometry::<BothEndpointsOverlay>::new(pos.clone(), Some(text));
        assert!(with_text.pdf().is_some());
        assert_eq!(
            with_text.project(&locator.anchor),
            Some(TestOverlay::Pdf(1..4))
        );

        let without_text = FrameGeometry::<BothEndpointsOverlay>::new(pos, None);
        assert!(without_text.pdf().is_none());
        assert_eq!(without_text.project(&locator.anchor), None);
        reader.complete(&job, None, 0);
    }

    #[test]
    fn root_resume_epub_exact_and_unresolved() {
        let src = epub_source("<p>Hello world</p>");
        let (budget, doc) = open_doc(&src);
        let (mut reader, content) =
            load_doc::<u32, FrameGeometry<BothEndpointsOverlay>>(budget, &doc);
        let view = reader.attach(0).unwrap();
        let job = reader.dispatch(view, COST, 0).unwrap().unwrap();
        let Input::Epub(chapter_input) = content.read(&job).unwrap() else {
            panic!("expected EPUB input");
        };
        let cancel = Cancellation::default();
        let identity = reader.identity().clone();
        let locator = {
            let Root::Epub(book) = reader.root(&content, 0).unwrap() else {
                panic!("expected EPUB root");
            };
            let chapter = reader.chapter(view, &chapter_input, 0).unwrap();
            let index = Index::new(book, chapter, &cancel).unwrap();
            let start = index.point(0, Bias::After).unwrap();
            let anchor = index.anchor(&start, None).unwrap();
            index.locator(identity.clone(), anchor, false).unwrap()
        };

        let root = reader.root(&content, 0).unwrap();
        assert_eq!(
            root.resume(&locator, &identity, ResumePolicy::Strict, &cancel),
            Ok(Resume::Index(0))
        );
        assert_eq!(
            root.resume(&locator, &identity, ResumePolicy::SkipPageErrors, &cancel),
            Ok(Resume::Index(0))
        );

        let wrong_identity = Identity {
            document_id: "other".into(),
            revision: Revision::Stable("storage:v1".into()),
        };
        assert_eq!(
            root.resume(&locator, &wrong_identity, ResumePolicy::Strict, &cancel),
            Ok(Resume::Unresolved)
        );
        let pdf_locator = Locator {
            identity: identity.clone(),
            anchor: pdf_position((3, 0)),
            context: None,
        };
        assert_eq!(
            root.resume(&pdf_locator, &identity, ResumePolicy::Strict, &cancel),
            Ok(Resume::Unresolved)
        );
        reader.complete(&job, None, 0);
    }

    #[test]
    fn root_resume_pdf_policies_empty_and_page_errors() {
        let cancel = Cancellation::default();
        let src = pdf_source(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 100 100]/Resources<<>>>>",
            "<</Type/Page/Parent 2 0 R>>",
            "<</Type/Page/Parent 2 0 R>>",
        ]);
        let (budget, doc) = open_doc(&src);
        let (mut reader, content) = load_doc::<u32, u8>(budget, &doc);
        let identity = reader.identity().clone();
        let root = reader.root(&content, 0).unwrap();
        let second = Locator {
            identity: identity.clone(),
            anchor: pdf_position((4, 0)),
            context: None,
        };
        for policy in [
            ResumePolicy::Strict,
            ResumePolicy::SkipPageErrors,
            ResumePolicy::StrictUncheckedEmpty,
        ] {
            assert_eq!(
                root.resume(&second, &identity, policy, &cancel),
                Ok(Resume::Index(1))
            );
        }
        let missing = Locator {
            identity: identity.clone(),
            anchor: pdf_position((99, 0)),
            context: None,
        };
        assert_eq!(
            root.resume(&missing, &identity, ResumePolicy::Strict, &cancel),
            Ok(Resume::Unresolved)
        );
        let wrong_identity = Identity {
            document_id: "other".into(),
            revision: Revision::Stable("storage:v1".into()),
        };
        assert_eq!(
            root.resume(&second, &wrong_identity, ResumePolicy::Strict, &cancel),
            Ok(Resume::Unresolved)
        );

        let empty_src = pdf_source(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Count 0/Kids[]/MediaBox[0 0 100 100]/Resources<<>>>>",
        ]);
        let (budget, empty_doc) = open_doc(&empty_src);
        let (mut empty_reader, empty_content) = load_doc::<u32, u8>(budget, &empty_doc);
        let empty_id = empty_reader.identity().clone();
        let empty_root = empty_reader.root(&empty_content, 0).unwrap();
        let empty_saved = Locator {
            identity: empty_id.clone(),
            anchor: pdf_position((3, 0)),
            context: None,
        };
        assert_eq!(
            empty_root.resume(&empty_saved, &empty_id, ResumePolicy::Strict, &cancel),
            Ok(Resume::Unresolved)
        );
        assert_eq!(
            empty_root.resume(
                &empty_saved,
                &empty_id,
                ResumePolicy::SkipPageErrors,
                &cancel,
            ),
            Ok(Resume::Unresolved)
        );
        assert_eq!(
            empty_root.resume(
                &empty_saved,
                &empty_id,
                ResumePolicy::StrictUncheckedEmpty,
                &cancel,
            ),
            Err(ReadingError::Pdf(pdf::Error::Bounds))
        );

        // Corrupt the first page's /Rotate so page(0) errors while page(1) remains valid.
        let corrupt_src = pdf_source(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 100 100]/Resources<<>>>>",
            "<</Type/Page/Parent 2 0 R/Rotate 45>>",
            "<</Type/Page/Parent 2 0 R>>",
        ]);
        let (budget, corrupt_doc) = open_doc(&corrupt_src);
        let (mut corrupt_reader, corrupt_content) = load_doc::<u32, u8>(budget, &corrupt_doc);
        let corrupt_id = corrupt_reader.identity().clone();
        let corrupt_root = corrupt_reader.root(&corrupt_content, 0).unwrap();
        let target_second = Locator {
            identity: corrupt_id.clone(),
            anchor: pdf_position((4, 0)),
            context: None,
        };
        assert!(matches!(
            corrupt_root.resume(&target_second, &corrupt_id, ResumePolicy::Strict, &cancel),
            Err(ReadingError::Pdf(_))
        ));
        assert!(matches!(
            corrupt_root.resume(
                &target_second,
                &corrupt_id,
                ResumePolicy::StrictUncheckedEmpty,
                &cancel,
            ),
            Err(ReadingError::Pdf(_))
        ));
        assert_eq!(
            corrupt_root.resume(
                &target_second,
                &corrupt_id,
                ResumePolicy::SkipPageErrors,
                &cancel,
            ),
            Ok(Resume::Index(1))
        );
    }

    #[test]
    fn reader_overlays_collects_confirmed_marks_with_clock() {
        let s1 = "BT /F1 12 Tf 72 720 Td (Alpha) Tj ET";
        let s2 = "BT /F1 12 Tf 72 720 Td (Beta) Tj ET";
        let o1 = format!("<</Length {}>>\nstream\n{s1}\nendstream", s1.len());
        let o2 = format!("<</Length {}>>\nstream\n{s2}\nendstream", s2.len());
        let src = pdf_source(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 200 200]/Resources<</Font<</F1 5 0 R>>>>>>",
            "<</Type/Page/Parent 2 0 R/Contents 6 0 R>>",
            "<</Type/Page/Parent 2 0 R/Contents 7 0 R>>",
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
            &o1,
            &o2,
        ]);
        let (budget, doc) = open_doc(&src);
        let (mut reader, content) =
            load_doc::<u32, FrameGeometry<BothEndpointsOverlay>>(budget, &doc);
        let view = reader.attach(0).unwrap();
        let mut queue = SaveQueue::new(Scope {
            user_id: "local".into(),
            identity: reader.identity().clone(),
        })
        .unwrap();

        let render_and_confirm = |reader: &mut Reader<u32, FrameGeometry<BothEndpointsOverlay>>,
                                  pixel: u32| {
            let job = reader.dispatch(view, COST, 0).unwrap().unwrap();
            let Input::Pdf { pdf, page } = content.read(&job).unwrap() else {
                panic!("expected PDF input");
            };
            let (_, text) = pdf
                .glyphs(&page, Extraction::Allowed, job.cancellation())
                .unwrap();
            let hits = FrameGeometry::<BothEndpointsOverlay>::new(
                pdf_position(page.reference),
                Some(text),
            );
            assert!(reader.complete(&job, Some((pixel, hits)), 0));
            let frame_id = reader.view(view, 0).unwrap().pending().unwrap().id;
            assert!(reader.confirm(view, frame_id, 0));
            frame_id
        };

        let identity = reader.identity().clone();
        let frame0 = render_and_confirm(&mut reader, 1);
        let loc0 = reader
            .view(view, 0)
            .unwrap()
            .displayed()
            .unwrap()
            .geometry
            .pdf()
            .unwrap()
            .locator(identity.clone(), 0..3)
            .unwrap();
        assert!(
            reader
                .highlight(
                    view,
                    frame0,
                    loc0,
                    Edit {
                        operation_id: "op-0".into(),
                        note_id: "note-0".into(),
                        expected_version: 0,
                        user_input: String::new(),
                    },
                    &mut queue,
                    0,
                )
                .unwrap()
        );

        assert!(reader.navigate(view, Navigate::Next));
        let frame1 = render_and_confirm(&mut reader, 2);
        let loc1 = reader
            .view(view, 0)
            .unwrap()
            .displayed()
            .unwrap()
            .geometry
            .pdf()
            .unwrap()
            .locator(identity, 1..4)
            .unwrap();
        assert!(
            reader
                .highlight(
                    view,
                    frame1,
                    loc1,
                    Edit {
                        operation_id: "op-1".into(),
                        note_id: "note-1".into(),
                        expected_version: 0,
                        user_input: String::new(),
                    },
                    &mut queue,
                    0,
                )
                .unwrap()
        );

        let mut ticks = 0u64;
        let marks = reader.overlays(view, &queue, || {
            ticks += 1;
            ticks
        });
        assert_eq!(marks, vec![TestOverlay::Pdf(1..4)]);
        assert!(ticks >= 2);

        reader.invalidate(Event::Close);
        assert!(reader.overlays(view, &queue, || 0).is_empty());
    }
}
