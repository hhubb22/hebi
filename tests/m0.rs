//! M0 integration over pinned, external fixtures. Only the executor and grants are simulated.
use hebi::{
    epub::{
        self, Container,
        publication::{OccurrenceId, Progression, Publication},
    },
    locator::{
        Anchor, Bias, EpubPoint, Identity, Locator, PdfPoint, Record, Resolution, Revision, Unit,
    },
    navigation::View,
    pdf::{self, Bootstrap, Logical, Physical},
    session::{Event, Notice, Outcome, Session, State},
    source::{
        ByteSource, Cancellation, MemorySource, RangeFetcher, ReadError, RemoteSource, Response,
        Snapshot,
    },
};
use std::{cell::Cell, ops::Range, path::PathBuf};

#[derive(Clone, Copy)]
enum Sample {
    Rtl,
    Offset,
}

impl Sample {
    fn file(self) -> (&'static str, &'static str) {
        match self {
            Self::Rtl => ("HEBI_EPUB_EXAMPLES", "pkg-spine-progression_rtl.epub"),
            Self::Offset => ("HEBI_PDF_EXAMPLES", "PDF 2.0 with offset start.pdf"),
        }
    }

    fn source(self) -> MemorySource {
        let (var, name) = self.file();
        let path = PathBuf::from(std::env::var_os(var).expect(var)).join(name);
        MemorySource::from_file(path, 64 << 20, &Cancellation::default()).unwrap()
    }

    fn positions(self, src: &dyn ByteSource, c: &Cancellation) -> Vec<Locator> {
        let identity = Identity {
            document_id: self.file().1.into(),
            revision: Revision::Stable("fixture-v1".into()),
        };
        let at = |anchor| Locator {
            identity: identity.clone(),
            anchor,
            context: None,
        };
        match self {
            Self::Rtl => {
                let container = Container::open(src, Default::default(), c).unwrap();
                let book = Publication::open(&container, c).unwrap();
                assert_eq!(book.progression(), Progression::Rtl);
                assert_eq!(book.spine().len(), 4);
                assert!(book.resource(OccurrenceId(4)).is_none());
                book.reading_order()
                    .map(|item| {
                        let resource = book.resource(item.id).unwrap().path.clone();
                        let bytes = container.read(&resource, c).unwrap();
                        let xml = roxmltree::Document::parse(std::str::from_utf8(&bytes).unwrap())
                            .unwrap();
                        let body = xml.root_element().children().nth(3).unwrap();
                        assert!(body.has_tag_name("body"));
                        let paragraph = body.children().nth(3).unwrap();
                        assert!(paragraph.has_tag_name("p"));
                        assert!(!paragraph.first_child().unwrap().text().unwrap().is_empty());
                        at(Anchor::Epub {
                            cfi: format!("epubcfi(/6/{}!/4/4/1:0)", 2 * (item.id.0 + 1)),
                            start: EpubPoint {
                                occurrence: item.id.0.try_into().unwrap(),
                                resource,
                                node_path: vec![3, 3, 0],
                                unit: Unit::Utf16CodeUnit,
                                offset: 0,
                                bias: Bias::After,
                            },
                            end: None,
                        })
                    })
                    .collect()
            }
            Self::Offset => {
                let pdf = Bootstrap::open(src, c, Default::default()).unwrap();
                assert_eq!(pdf.header(), Physical(656));
                assert_eq!(pdf.revisions(), &[Logical(4248)]);
                assert_eq!(pdf.physical(pdf.revisions()[0]).unwrap(), Physical(4904));
                assert_eq!(src.read(4904..4908, c).unwrap(), b"xref");
                let tree = pdf.page_tree(c).unwrap();
                assert_eq!(tree.page(1, c), Err(pdf::Error::Bounds));
                let page = tree.page(0, c).unwrap();
                assert_eq!(page.reference, (4, 0));
                // The fixture has one page. Navigate between three in-page regions.
                let [x0, y0, x1, y1] = page.crop_box;
                assert!(x1 - x0 > 1. && y1 - y0 > 4.);
                [0.75, 0.5, 0.25]
                    .into_iter()
                    .map(|fraction| {
                        let y = y0 + fraction * (y1 - y0);
                        at(Anchor::Pdf {
                            start: PdfPoint {
                                page: page.reference,
                                destination: None,
                                quads: vec![[
                                    [x0, y],
                                    [x0 + 1., y],
                                    [x0, y - 1.],
                                    [x0 + 1., y - 1.],
                                ]],
                                structure: None,
                                glyph: None,
                                mcid: None,
                            },
                            end: None,
                        })
                    })
                    .collect()
            }
        }
    }
}

// The second response carries a different validator even when its bytes match.
struct Changing<'a> {
    data: &'a MemorySource,
    reads: Cell<usize>,
}
impl RangeFetcher for Changing<'_> {
    fn fetch(
        &self,
        expected: &Snapshot,
        range: Range<u64>,
        c: &Cancellation,
    ) -> Result<Response, ReadError> {
        let mut snapshot = expected.clone();
        if self.reads.get() > 0 {
            snapshot.version = "fixture-v2".into();
        }
        self.reads.set(self.reads.get() + 1);
        Ok(Response {
            snapshot,
            bytes: self.data.read(range.clone(), c)?,
            range,
        })
    }
}

fn check_source(sample: Sample, src: &MemorySource) {
    let ok = Cancellation::default();
    let end = src.size();
    assert_eq!(src.read(end - 1..end, &ok).unwrap().len(), 1);
    assert_eq!(src.read(end - 1..end + 1, &ok), Err(ReadError::OutOfBounds));
    let cancelled = Cancellation::default();
    cancelled.cancel();
    let remote = RemoteSource::new(
        Snapshot {
            resource: sample.file().1.into(),
            version: "fixture-v1".into(),
            size: end,
        },
        Changing {
            data: src,
            reads: Cell::new(0),
        },
    )
    .unwrap();
    assert_eq!(
        remote.read(0..8, &ok).unwrap(),
        src.read(0..8, &ok).unwrap()
    );
    for (input, token, expected) in [
        (src as &dyn ByteSource, &cancelled, ReadError::Cancelled),
        (&remote as &dyn ByteSource, &ok, ReadError::SourceChanged),
    ] {
        match sample {
            Sample::Rtl => assert_eq!(
                Container::open(input, Default::default(), token).err(),
                Some(epub::Error::Source(expected))
            ),
            Sample::Offset => assert_eq!(
                Bootstrap::open(input, token, Default::default()).err(),
                Some(pdf::Error::Read(expected))
            ),
        }
    }
}

type Reader = View<Locator, u8, u8>;

fn open(session: &mut Session, sample: Sample) -> (Reader, Vec<Locator>) {
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    assert_eq!(
        session
            .step(Event::Complete(probe.id, Outcome::Protected))
            .notice,
        Some(Notice::Locked)
    );
    let unlock = session.step(Event::Unlock).effect.unwrap();
    let root = session
        .step(Event::Complete(unlock.id, Outcome::Granted))
        .effect
        .unwrap();
    let positions = sample.positions(&sample.source(), &Cancellation::default());
    assert_eq!(
        session
            .step(Event::Complete(root.id, Outcome::RootReady))
            .notice,
        Some(Notice::Ready)
    );
    (Reader::new(positions.clone()), positions)
}

fn exercise(sample: Sample) {
    check_source(sample, &sample.source());
    let mut session = Session::default();
    let (mut view, positions) = open(&mut session, sample);
    let first = session.instance().unwrap();
    let a = view.request().unwrap();
    assert!(view.submit(a, 1, 1) && view.confirm(a));
    let b = view.next_page().unwrap();
    assert!(view.submit(b, 2, 2));
    let c = view.next_page().unwrap();
    assert!(view.submit(c, 3, 3));
    assert!(!view.confirm(b));
    assert_eq!(view.displayed().unwrap().position, positions[0]);
    assert!(view.confirm(c));
    assert!(!view.confirm(b));
    let frame = view.displayed().unwrap();
    assert_eq!(frame.position, positions[2]);
    assert_eq!((frame.pixels, frame.geometry), (3, 3));
    match &frame.position.anchor {
        Anchor::Epub { start, .. } => assert_eq!(start.resource, "EPUB/content_003.xhtml"),
        Anchor::Pdf { start, .. } => assert_eq!(start.page, (4, 0)),
    }
    let saved = frame.position.encode().unwrap();
    let old = view.redraw().unwrap();
    view.close();
    assert_eq!(session.step(Event::Close).notice, Some(Notice::Closed));
    drop((view, positions));

    // Rebuild the candidates from a new file handle, not the previous view.
    let (mut reopened, candidates) = open(&mut session, sample);
    assert_ne!(session.instance(), Some(first));
    assert!(!reopened.submit(old, 9, 9));
    let Record::V1(restored) = Locator::decode(&saved).unwrap() else {
        panic!("unexpected version")
    };
    assert_eq!(restored.encode().unwrap(), saved);
    let target = &candidates[0].identity;
    let Resolution::Exact(anchor) = restored.resolve(target, &candidates) else {
        panic!("anchor missing")
    };
    let index = candidates
        .iter()
        .position(|item| &item.anchor == anchor)
        .unwrap();
    assert_eq!(index, 2);
    let id = reopened.go_to(index).unwrap();
    assert!(reopened.submit(id, 3, 3) && reopened.confirm(id));
    assert_eq!(&reopened.displayed().unwrap().position, restored.as_ref());
    let mut changed = candidates[index].clone();
    changed.identity.revision = Revision::Stable("fixture-v2".into());
    assert_eq!(
        restored.resolve(&changed.identity, [&changed]),
        Resolution::Missing
    );

    let pending = reopened.previous_page().unwrap();
    assert!(reopened.submit(pending, 2, 2));
    let generation = session.generation();
    let stale = Event::Revoked {
        instance: first,
        generation,
    };
    assert_eq!(session.step(stale).notice, None);
    assert_eq!(session.state(), State::Ready);
    let revoke = Event::Revoked {
        instance: session.instance().unwrap(),
        generation,
    };
    if session.step(revoke).notice == Some(Notice::Locked) {
        reopened.close();
    }
    assert_eq!(session.state(), State::Locked);
    assert!(!reopened.confirm(pending));
    assert!(reopened.displayed().is_none() && reopened.hit_geometry().is_none());
    assert_eq!(session.step(Event::Close).notice, Some(Notice::Closed));
}

#[test]
#[ignore = "Requires the packaged W3C RTL example in HEBI_EPUB_EXAMPLES"]
fn rtl_open_navigate_restore_and_revoke() {
    exercise(Sample::Rtl);
}

#[test]
#[ignore = "Requires the PDF Association offset example in HEBI_PDF_EXAMPLES"]
fn offset_open_navigate_restore_and_revoke() {
    exercise(Sample::Offset);
}
