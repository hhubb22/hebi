#[path = "support/pdf.rs"]
mod pdf;

use hebi::{
    access::{AccessError, AccessLease, Grant, Operation, Policy, Provider, Reply},
    compat::{Cause, Diagnostics, Location, Mode, Options, Outcome, Stage},
    locator::{Identity, Revision},
    pdf::{
        Bootstrap, Error, Limits, Logical, Recovery, SignatureStatus, WritebackDenied as Denied,
        WritebackRequest, XrefSource,
    },
    session::{Event, InstanceId, Outcome as SessionOutcome, Session},
    source::{ByteSource, Cancellation, ReadError},
};
use sha2::{Digest, Sha256};
use std::{cell::Cell, ops::Range};

fn doc(objects: &[&str]) -> String {
    let source = pdf::document(objects);
    String::from_utf8(
        source
            .read(0..source.size(), &Cancellation::default())
            .unwrap(),
    )
    .unwrap()
}

fn sample(extra: &str) -> String {
    doc(&[
        &format!("<</Type/Catalog/Pages 2 0 R{extra}>>"),
        "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 80 100]/Resources<<>>>>",
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
        "<</Length 17>>\nstream\n10 20 30 40 re f\nendstream",
    ])
}

fn early(data: &str) -> String {
    let offset = data.find("xref\n").unwrap();
    data.replace(
        &format!("\n{offset}\n%%EOF"),
        &format!("\n{}\n%%EOF", offset - 1),
    )
}

fn identity(bytes: &[u8]) -> Identity {
    Identity {
        document_id: "fixture".into(),
        revision: Revision::Stable(format!("sha256:{:x}", Sha256::digest(bytes))),
    }
}

struct Source {
    bytes: Vec<u8>,
    reads: Cell<usize>,
    fail: Cell<Option<usize>>,
}

impl Source {
    fn new(input: &str) -> Self {
        Self {
            bytes: input.as_bytes().to_vec(),
            reads: Cell::default(),
            fail: Cell::default(),
        }
    }
}

impl ByteSource for Source {
    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read(&self, range: Range<u64>, cancel: &Cancellation) -> Result<Vec<u8>, ReadError> {
        self.reads.set(self.reads.get() + 1);
        if self.fail.get() == Some(self.reads.get()) {
            return Err(ReadError::Io(std::io::ErrorKind::PermissionDenied));
        }
        cancel.check()?;
        Ok(self.bytes[range.start as usize..range.end as usize].to_vec())
    }
}

#[test]
fn correction_uses_one_section_window_and_preserves_declared_and_actual_offsets() {
    let cancel = Cancellation::default();
    for version in ["1.7", "2.0"] {
        let control = sample("").replace("1.7", version);
        let actual = control.find("xref\n").unwrap() as u64;
        let input = early(&control);
        let source = Source::new(&input);
        for mode in [Mode::Strict, Mode::Compatible] {
            source.reads.set(0);
            let log = Diagnostics::default();
            let options = Options {
                mode,
                diagnostics: Some(&log),
            };
            let result = Bootstrap::open_with_options(&source, &cancel, Limits::default(), options);
            assert_eq!(source.reads.get(), 3);
            let diagnostic = log.entries();
            assert_eq!(diagnostic.len(), 1);
            let event = diagnostic[0];
            assert_eq!(
                (event.stage, event.location),
                (Stage::Probe, Location::PdfXref)
            );
            assert_eq!(event.cause, Cause::EarlyStartxref);
            assert_eq!(event.code, "pdf_early_startxref");
            if mode == Mode::Strict {
                assert_eq!(result.err(), Some(Error::EarlyStartxref));
                assert_eq!(event.outcome, Outcome::Rejected);
            } else {
                let pdf = result.unwrap();
                assert_eq!(event.outcome, Outcome::Recovered);
                assert_eq!(pdf.revisions(), [Logical(actual)]);
                assert_eq!(pdf.revision_sources(), [XrefSource::Table]);
                assert_eq!(pdf.declared_startxref(), Logical(actual - 1));
                assert_eq!(pdf.recovery(), Some(Recovery::EarlyStartxref));
                assert_eq!(pdf.check_writeback(None, &cancel), Err(Denied::Recovered));
                assert_eq!(source.reads.get(), 3);
                assert_eq!(
                    pdf.page_tree(&cancel)
                        .unwrap()
                        .page(0, &cancel)
                        .unwrap()
                        .reference,
                    (3, 0)
                );
            }
            assert_eq!(identity(&source.bytes), identity(input.as_bytes()));
        }
    }
}

#[test]
fn no_stacking_other_offsets_or_retry_after_failure() {
    let input = early(&sample(""));
    let cancel = Cancellation::default();
    for invalid in [
        format!("{input}\0"),
        input.replace("\nxref\n", "\rxref\n"),
        input.replace("\nxref\n", "\n xref\n"),
        input.replace("\nxref\n", "\nxref?\n"),
        input.replace("/Size 5", "/Size 6"),
        input.replace("/Root 1 0 R", "/Root 1 1 R"),
        input.replace("/Root 1 0 R", "/Root 9 0 R"),
        input.replace("/Root 1 0 R", "/Prev 9"),
        input.replace("/Size 5", "/Size 5/XRefStm 10"),
        input.replace("/Size 5", "/Size 5/Encrypt 1 0 R"),
        input.replace("0000000009", "0000000000"),
    ] {
        let source = Source::new(&invalid);
        let log = Diagnostics::default();
        let options = Options {
            mode: Mode::Compatible,
            diagnostics: Some(&log),
        };
        assert!(
            Bootstrap::open_with_options(&source, &cancel, Limits::default(), options).is_err()
        );
        assert_eq!(log.entries().len(), 1);
        assert_eq!(log.entries()[0].outcome, Outcome::Rejected);
        assert_eq!(source.reads.get(), 3);
    }
    let source = Source::new(&input);
    let limits = Limits {
        entries: 4,
        ..Limits::default()
    };
    assert_eq!(
        Bootstrap::open(&source, &cancel, limits).err(),
        Some(Error::Limit)
    );
    assert_eq!(source.reads.get(), 3);
    for failure in 1..=3 {
        source.reads.set(0);
        source.fail.set(Some(failure));
        assert!(matches!(
            Bootstrap::open(&source, &cancel, Limits::default()),
            Err(Error::Read(ReadError::Io(_)))
        ));
        assert_eq!(source.reads.get(), failure);
    }
    cancel.cancel();
    source.reads.set(0);
    assert_eq!(
        Bootstrap::open(&source, &cancel, limits).err(),
        Some(Error::Read(ReadError::Cancelled))
    );
    assert_eq!(source.reads.get(), 0);
}

#[test]
fn old_tables_and_streams_cannot_stand_in_for_the_final_revision() {
    let cancel = Cancellation::default();
    let base = sample("");
    let stream = "%PDF-1.7\n1 0 obj\n<</Type/XRef/Size 2/W[0 1 0]/Index[1 1]/Length 1>>\nstream\n\t\nendstream\nendobj\nstartxref\n9\n%%EOF\n";
    for mode in [Mode::Strict, Mode::Compatible] {
        for (input, source_type) in [(&base[..], XrefSource::Table), (stream, XrefSource::Stream)] {
            let log = Diagnostics::default();
            let options = Options {
                mode,
                diagnostics: Some(&log),
            };
            let normal = Source::new(&input.replace("\nstartxref", "\n% comment\r\n\tstartxref"));
            let pdf =
                Bootstrap::open_with_options(&normal, &cancel, Limits::default(), options).unwrap();
            assert_eq!(pdf.revision_sources(), [source_type]);
            assert_eq!(pdf.recovery(), None);
            assert!(log.entries().is_empty());
            let old = pdf.revisions()[0].0;
            let stale = Source::new(&format!(
                "{input}xref\ntrailer\n<</Size 5/Prev {old}>>\nstartxref\n{old}\n%%EOF\n"
            ));
            assert_eq!(
                Bootstrap::open_with_options(&stale, &cancel, Limits::default(), options).err(),
                Some(Error::RevisionConflict)
            );
            assert_eq!(log.entries()[0].cause, Cause::RevisionConflict);
            assert_eq!(log.entries()[0].outcome, Outcome::Rejected);
            assert_eq!(stale.reads.get(), 3);
        }
    }
}

#[test]
fn linearized_forward_pointer_must_still_reach_the_final_marker() {
    let cancel = Cancellation::default();
    let prefix = "%PDF-1.7\n1 0 obj\n<</Linearized 1/L 000000>>\nendobj\n";
    let first = prefix.len();
    let front =
        "xref\n1 1\n0000000009 00000 n\r\ntrailer\n<</Size 2/Prev 999999>>\nstartxref\n0\n%%EOF\n";
    let main = first + front.len();
    let data = format!(
        "{prefix}{front}xref\n0 1\n0000000000 65535 f\r\ntrailer\n<</Size 2>>\nstartxref\n{first}\n%%EOF\n"
    );
    let data = data
        .replace("/L 000000", &format!("/L {:06}", data.len()))
        .replace("999999", &format!("{main:06}"));
    let source = Source::new(&data);
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    assert_eq!(
        pdf.revisions(),
        [Logical(first as u64), Logical(main as u64)]
    );
    assert!(pdf.recovery().is_none());
    let limits = Limits {
        entries: 1,
        ..Limits::default()
    };
    source.reads.set(0);
    assert_eq!(
        Bootstrap::open(&source, &cancel, limits).err(),
        Some(Error::Limit)
    );
    assert_eq!(source.reads.get(), 3);

    let stale = Source::new(&format!("{data}startxref\n{first}\n%%EOF\n"));
    assert_eq!(
        Bootstrap::open(&stale, &cancel, Limits::default()).err(),
        Some(Error::RevisionConflict)
    );
}

#[test]
fn encrypted_snapshots_never_grant_modification() {
    let source = Source::new(&sample("").replace("/Size 5", "/Size 5/Encrypt 4 0 R"));
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    assert_eq!(pdf.page_tree(&cancel).err(), Some(Error::Encrypted));
    assert_eq!(pdf.check_writeback(None, &cancel), Err(Denied::Encrypted));
    assert_eq!(source.reads.get(), 3);
}

struct Host(Vec<Operation>);

impl Provider for Host {
    fn authorize(&mut self, _: InstanceId, _: u64) -> Result<Grant, AccessError> {
        Ok(Grant {
            domain: 1,
            expires_at: 10,
            permissions: self.0.clone(),
            ocr_regions: vec![],
        })
    }
}

fn access(operations: &[Operation]) -> (Session, AccessLease) {
    let mut session = Session::default();
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    let _ = session.step(Event::Complete(probe.id, SessionOutcome::Protected));
    let grant = session.step(Event::Unlock).effect.unwrap();
    let reply = Reply::request(grant, &mut Host(operations.to_vec())).unwrap();
    let policy = Policy {
        build: operations.to_vec(),
        host: operations.to_vec(),
        publication: operations.to_vec(),
        user: operations.to_vec(),
    };
    let (output, lease) = reply
        .complete(1, policy, |event| Ok::<_, ()>(session.step(event)))
        .unwrap();
    let _ = session.step(Event::Complete(
        output.effect.unwrap().id,
        SessionOutcome::RootReady,
    ));
    (session, lease.unwrap())
}

const FULL: &[Operation] = &[
    Operation::Read,
    Operation::Annotate,
    Operation::ModifyOriginal,
];

fn request<'a>(
    session: &'a Session,
    lease: &'a AccessLease,
    baseline: &'a Identity,
    pdf: &Bootstrap<'_>,
) -> WritebackRequest<'a> {
    WritebackRequest {
        session,
        lease,
        now: &|| 1,
        opening_instance: session.instance().unwrap(),
        baseline,
        current: baseline,
        startxref: pdf.declared_startxref(),
        signatures: SignatureStatus::VerifiedUnsigned,
        page: (0, (3, 0)),
    }
}

#[test]
fn writeback_needs_a_live_grant_and_a_matching_full_digest_and_page() {
    let cancel = Cancellation::default();
    let source = Source::new(&sample(""));
    let baseline = identity(&source.bytes);
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    let (session, mut lease) = access(FULL);
    let proof = request(&session, &lease, &baseline, &pdf);
    source.reads.set(0);
    assert_eq!(pdf.check_writeback(None, &cancel), Err(Denied::Permission));
    for operations in [
        &FULL[..1],
        &FULL[..2],
        &[Operation::Read, Operation::ModifyOriginal],
    ] {
        let (other, grant) = access(operations);
        let denied = request(&other, &grant, &baseline, &pdf);
        assert_eq!(
            pdf.check_writeback(Some(denied), &cancel),
            Err(Denied::Permission)
        );
    }
    let mut different = baseline.clone();
    different.document_id = "other".into();
    let changed = identity(b"same document, changed bytes");
    let temporary = Identity {
        document_id: baseline.document_id.clone(),
        revision: Revision::Temporary("unverified".into()),
    };
    let check = |input| pdf.check_writeback(Some(input), &cancel);
    assert_eq!(
        check(WritebackRequest {
            now: &|| 10,
            ..proof
        }),
        Err(Denied::Permission)
    );
    assert_eq!(
        check(WritebackRequest {
            current: &different,
            ..proof
        }),
        Err(Denied::Identity)
    );
    assert_eq!(
        check(WritebackRequest {
            current: &changed,
            ..proof
        }),
        Err(Denied::Revision)
    );
    assert_eq!(
        check(WritebackRequest {
            startxref: Logical(9),
            ..proof
        }),
        Err(Denied::Revision)
    );
    assert_eq!(
        check(WritebackRequest {
            baseline: &temporary,
            current: &temporary,
            ..proof
        }),
        Err(Denied::Revision)
    );
    for signatures in [SignatureStatus::Unknown, SignatureStatus::Signed] {
        assert_eq!(
            check(WritebackRequest {
                signatures,
                ..proof
            }),
            Err(Denied::Signature)
        );
    }
    assert_eq!(source.reads.get(), 0);
    source.fail.set(Some(1));
    assert_eq!(check(proof), Err(Denied::Read));
    assert_eq!(source.reads.get(), 1);
    assert_eq!(
        check(WritebackRequest {
            baseline: &changed,
            current: &changed,
            ..proof
        }),
        Err(Denied::Revision)
    );
    assert_eq!(
        check(WritebackRequest {
            page: (0, (3, 1)),
            ..proof
        }),
        Err(Denied::Object)
    );
    assert_eq!(check(proof), Ok(()));
    let tick = Cell::new(0);
    let clock = || {
        tick.set(tick.get() + 3);
        tick.get()
    };
    assert_eq!(
        check(WritebackRequest {
            now: &clock,
            ..proof
        }),
        Err(Denied::Permission)
    );
    let _ = lease.revoke();
    assert_eq!(
        pdf.check_writeback(Some(request(&session, &lease, &baseline, &pdf)), &cancel),
        Err(Denied::Permission)
    );
    assert_eq!(identity(&source.bytes), baseline);
}

#[test]
fn readable_inputs_can_still_be_ineligible_even_with_host_permission() {
    let cancel = Cancellation::default();
    let (session, lease) = access(FULL);
    let base = sample("");
    let old = base.find("xref\n").unwrap();
    let update = format!(
        "{base}xref\n0 1\n0000000000 65535 f\r\ntrailer\n<</Size 5/Prev {old}>>\nstartxref\n{}\n%%EOF\n",
        base.len()
    );
    let cases = [
        ("standard", base.clone(), Ok(())),
        (
            "comment",
            base.replace("\nstartxref", "\n% ok\nstartxref"),
            Ok(()),
        ),
        ("incremental", update, Err(Denied::UnverifiedRevision)),
        ("early", early(&base), Err(Denied::Recovered)),
        ("nul", format!("{base}\0"), Err(Denied::Recovered)),
        (
            "signed",
            sample("/Perms<</DocMDP 5 0 R>>"),
            Err(Denied::Signature),
        ),
        (
            "form",
            sample("/AcroForm<</SigFlags 3>>"),
            Err(Denied::Signature),
        ),
        (
            "signature_object",
            sample("/ByteRange[0 2 4 5]"),
            Err(Denied::Signature),
        ),
        (
            "inline_annots_signature",
            doc(&[
                "<</Type/Catalog/Pages 2 0 R>>",
                "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 80 100]/Resources<<>>>>",
                "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Annots[<< /Type /Annot /Subtype /Widget /FT /Sig /V << /Type /Sig /ByteRange [0 1 2 3] >> >>]>>",
                "<</Length 17>>\nstream\n10 20 30 40 re f\nendstream",
            ]),
            Err(Denied::Signature),
        ),
        (
            "indirect_array_signature",
            doc(&[
                "<</Type/Catalog/Pages 2 0 R>>",
                "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 80 100]/Resources<<>>>>",
                "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Annots 5 0 R>>",
                "<</Length 17>>\nstream\n10 20 30 40 re f\nendstream",
                "[<< /Type /Annot /Subtype /Widget /FT /Sig /V << /Type /Sig /ByteRange [0 1 2 3] >> >>]",
            ]),
            Err(Denied::Signature),
        ),
        (
            "stream_dict_signature",
            doc(&[
                "<</Type/Catalog/Pages 2 0 R>>",
                "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 80 100]/Resources<<>>>>",
                "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
                "<</Length 17/Type/Sig/ByteRange[0 1 2 3]>>\nstream\n10 20 30 40 re f\nendstream",
            ]),
            Err(Denied::Signature),
        ),
        ("catalog_dss", sample("/DSS<<>>"), Err(Denied::Signature)),
        (
            "hex_escaped_ft_sig",
            doc(&[
                "<</Type/Catalog/Pages 2 0 R>>",
                "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 80 100]/Resources<<>>>>",
                "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Annots[<< /Type /Annot /Subtype /Widget /FT /#53ig >>]>>",
                "<</Length 17>>\nstream\n10 20 30 40 re f\nendstream",
            ]),
            Err(Denied::Signature),
        ),
        (
            "hex_escaped_type_doc_timestamp",
            doc(&[
                "<</Type/Catalog/Pages 2 0 R>>",
                "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 80 100]/Resources<<>>>>",
                "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
                "<</Length 17/Nested<</Type/#44ocTimeStamp>>>>\nstream\n10 20 30 40 re f\nendstream",
            ]),
            Err(Denied::Signature),
        ),
        (
            "unvisited_object",
            base.replace("4 0 obj", "8 0 obj"),
            Err(Denied::Object),
        ),
    ];
    for (name, input, expected) in cases {
        let source = Source::new(&input);
        let before = identity(input.as_bytes());
        let log = Diagnostics::default();
        let options = Options {
            mode: Mode::Compatible,
            diagnostics: Some(&log),
        };
        let pdf =
            Bootstrap::open_with_options(&source, &cancel, Limits::default(), options).unwrap();
        let page = pdf
            .page_tree(&cancel)
            .unwrap()
            .page(0, &cancel)
            .unwrap()
            .reference;
        assert_eq!(page, (3, 0));
        let proof = request(&session, &lease, &before, &pdf);
        let result = pdf.check_writeback(Some(proof), &cancel);
        assert_eq!(result, expected, "{name}");
        assert_eq!(identity(&source.bytes), before);
        assert_eq!(
            log.entries().len(),
            usize::from(expected == Err(Denied::Recovered))
        );
        println!(
            "{name} {:?} {page:?} {:?} {result:?}",
            before.revision,
            pdf.recovery()
        );
    }
}

#[test]
fn insufficient_authorization_or_budget_never_starts_an_audit() {
    let source = Source::new(&sample(""));
    let baseline = identity(&source.bytes);
    let (session, lease) = access(FULL);
    let cancel = Cancellation::default();
    let limits = Limits {
        section_bytes: source.bytes.len() - 1,
        ..Limits::default()
    };
    let pdf = Bootstrap::open(&source, &cancel, limits).unwrap();
    let proof = request(&session, &lease, &baseline, &pdf);
    source.reads.set(0);
    assert_eq!(
        pdf.check_writeback(Some(proof), &cancel),
        Err(Denied::Limit)
    );
    cancel.cancel();
    assert_eq!(
        pdf.check_writeback(Some(proof), &cancel),
        Err(Denied::Cancelled)
    );
    assert_eq!(source.reads.get(), 0);
}
