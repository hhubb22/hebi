#![cfg(not(target_arch = "wasm32"))]

#[path = "support/pdf.rs"]
mod fixture;

use hebi::access::{
    AccessError, AccessLease, Grant, Operation as Permission, Policy, Provider, Reply,
};
use hebi::locator::{
    Anchor, Bias, Context, EpubPoint, Identity, Locator, PdfPoint, Revision, Unit,
};
use hebi::navigation::FrameId;
use hebi::session::{
    Event, InstanceId, Outcome as SessionOutcome, Session,
    budget::BudgetedSession,
    reading::{Document, Navigate, Reader, ViewId},
};
use hebi::sidecar::{
    Access, Access::Public, Change, Edit, Error, FileStore, Geometry, Operation, Outcome::*,
    Receipt, SaveQueue, SaveState, Scope,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::sync::{
    Barrier,
    atomic::{AtomicUsize, Ordering},
};

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "hebi-sidecar-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn open(&self, scope: &Scope) -> FileStore {
        FileStore::open(&self.0, scope.clone()).unwrap()
    }

    fn image(&self) -> PathBuf {
        fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().unwrap() == "hebi")
            .unwrap()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn scope() -> Scope {
    Scope {
        user_id: "reader/1".into(),
        identity: Identity {
            document_id: "../文档".into(),
            revision: Revision::Stable("r1".into()),
        },
    }
}

fn epub() -> Anchor {
    Anchor::Epub {
        cfi: "epubcfi(/6/2!/4/4/1:0[protected^]assertion,tail])".into(),
        start: EpubPoint {
            occurrence: 0,
            resource: "EPUB/content_001.xhtml".into(),
            node_path: vec![3, 3, 0],
            offset: 0,
            unit: Unit::Utf16CodeUnit,
            bias: Bias::After,
        },
        end: None,
    }
}

fn pdf() -> Anchor {
    let start = PdfPoint {
        page: (4, 0),
        destination: Some(b"protected-target".to_vec()),
        quads: vec![[[10., 42.], [50., 42.], [50., 49.], [10., 49.]]],
        structure: None,
        mcid: None,
        glyph: None,
    };
    Anchor::Pdf {
        end: Some(start.clone()),
        start,
    }
}

fn put(scope: &Scope, anchor: Anchor, id: &str, expected_version: u64, input: &str) -> Operation {
    Operation {
        operation_id: id.into(),
        note_id: "highlight".into(),
        expected_version,
        change: Change::Put {
            user_input: input.into(),
            locator: Box::new(Locator {
                identity: scope.identity.clone(),
                anchor,
                context: Some(Context {
                    prefix: "protected-prefix".into(),
                    quote: "protected-quote".into(),
                    suffix: "protected-suffix".into(),
                }),
            }),
        },
    }
}

fn lifecycle(scope: &Scope, anchor: Anchor, verify_source: impl Fn()) {
    let directory = Directory::new();
    // Every call opens a new handle. No in-memory journal survives a commit.
    let commit = |op: &Operation| {
        let result = directory.open(scope).commit(Access::Public, op.clone());
        verify_source();
        result
    };
    let create = put(scope, anchor.clone(), "create", 0, "");
    let edit = put(scope, anchor.clone(), "edit", 1, "我的笔记 📚");
    let delete = Operation {
        operation_id: "delete".into(),
        expected_version: 2,
        change: Change::Delete,
        ..create.clone()
    };
    let first = commit(&create).unwrap();
    assert_eq!(first.outcome, Saved { version: 1 });
    drop(commit(&edit).unwrap()); // The editor did not receive this receipt.
    let receipt = commit(&edit).unwrap();
    assert_eq!(
        receipt,
        Receipt {
            scope: scope.clone(),
            operation_id: "edit".into(),
            note_id: "highlight".into(),
            expected_version: 1,
            outcome: Saved { version: 2 }
        }
    );
    let history = directory.open(scope).history(Access::Public).unwrap();
    assert_eq!(history.len(), 2);
    assert!(history[0].operation == create && history[1].operation == edit);
    let mut changed_anchor = edit.clone();
    let Change::Put { locator, .. } = &mut changed_anchor.change else {
        panic!()
    };
    match &mut locator.anchor {
        Anchor::Epub { start, .. } => start.offset += 1,
        Anchor::Pdf { start, .. } => start.page.1 += 1,
    }
    for mismatch in [
        changed_anchor,
        put(scope, anchor.clone(), "edit", 1, "different"),
        Operation {
            expected_version: 2,
            ..edit.clone()
        },
        Operation {
            note_id: "other".into(),
            ..edit.clone()
        },
        Operation {
            change: Change::Delete,
            ..edit.clone()
        },
    ] {
        assert_eq!(commit(&mismatch), Err(Error::ReusedOperationId));
    }
    let removed = commit(&delete).unwrap();
    assert_eq!(removed.outcome, Saved { version: 3 });
    assert_eq!(commit(&create), Ok(first));
    assert_eq!(commit(&edit), Ok(receipt));
    assert_eq!(commit(&delete), Ok(removed));
    for version in [0, 2, 3] {
        let retry = put(
            scope,
            anchor.clone(),
            &format!("late-{version}"),
            version,
            "old",
        );
        assert_eq!(
            commit(&retry).unwrap().outcome,
            Conflict { actual_version: 3 }
        );
    }
    let history = directory.open(scope).history(Access::Public).unwrap();
    assert_eq!(history.len(), 6);
    assert!(history[2].operation == delete);
    assert!(
        history[3..]
            .iter()
            .all(|e| e.outcome == Conflict { actual_version: 3 })
    );
}

#[test]
fn reopening_retries_tombstones_and_id_collisions() {
    for anchor in [epub(), pdf()] {
        lifecycle(&scope(), anchor, || ());
    }
}

#[test]
#[ignore = "Requires HEBI_EPUB_EXAMPLES and HEBI_PDF_EXAMPLES"]
fn real_epub_and_pdf_source_digests_never_change() {
    for (variable, name, anchor) in [
        (
            "HEBI_EPUB_EXAMPLES",
            "pkg-spine-progression_rtl.epub",
            epub(),
        ),
        ("HEBI_PDF_EXAMPLES", "PDF 2.0 with offset start.pdf", pdf()),
    ] {
        let file = PathBuf::from(std::env::var_os(variable).unwrap()).join(name);
        let digest = || Sha256::digest(fs::read(&file).unwrap());
        let before = digest();
        let mut scope = scope();
        scope.identity.document_id = name.into();
        scope.identity.revision = Revision::Stable(format!("sha256:{before:x}"));
        lifecycle(&scope, anchor, || assert_eq!(digest(), before));
    }
}

#[test]
fn racing_writers_recover_both_edits_and_the_original_conflict_after_another_save() {
    let dir = Directory::new();
    let scope = scope();
    dir.open(&scope)
        .commit(Access::Public, put(&scope, epub(), "base", 0, ""))
        .unwrap();
    let start = Barrier::new(2);
    let drafts = [
        put(&scope, epub(), "a", 1, "left"),
        put(&scope, epub(), "b", 1, "right"),
    ];
    std::thread::scope(|threads| {
        for draft in &drafts {
            threads.spawn(|| {
                let store = dir.open(&scope);
                start.wait();
                store.commit(Access::Public, draft.clone()).unwrap()
            });
        }
    });
    dir.open(&scope)
        .commit(Access::Public, put(&scope, epub(), "next", 2, "merged"))
        .unwrap();
    let history = dir.open(&scope).history(Access::Public).unwrap();
    assert_eq!(history.len(), 4);
    assert_eq!(history[1].outcome, Saved { version: 2 });
    assert_eq!(history[2].outcome, Conflict { actual_version: 2 });
    assert_eq!(history[3].outcome, Saved { version: 3 });
    for draft in drafts {
        let stored = history.iter().find(|e| e.operation == draft).unwrap();
        let receipt = dir.open(&scope).commit(Access::Public, draft).unwrap();
        assert_eq!(receipt.outcome, stored.outcome);
    }
}

#[test]
fn scopes_have_independent_ids_and_reject_foreign_anchors() {
    let dir = Directory::new();
    let base = scope();
    let mut scopes = vec![base.clone(); 5];
    scopes[1].user_id = "reader/2".into();
    scopes[2].identity.document_id = "other".into();
    scopes[3].identity.revision = Revision::Stable("r2".into());
    scopes[4].identity.revision = Revision::Temporary("r1".into());
    for (n, scope) in scopes.iter().enumerate() {
        let store = dir.open(scope);
        assert!(store.history(Access::Public).unwrap().is_empty());
        if scope.identity != base.identity {
            assert_eq!(
                store.commit(Access::Public, put(&base, epub(), "1", 0, "x")),
                Err(Error::Invalid)
            );
        }
        let receipt = store
            .commit(Access::Public, put(scope, epub(), "1", 0, &n.to_string()))
            .unwrap();
        assert_eq!(receipt.scope, *scope);
        assert_eq!(receipt.outcome, Saved { version: 1 });
    }
    for (n, scope) in scopes.iter().enumerate() {
        let history = dir.open(scope).history(Access::Public).unwrap();
        assert_eq!(history.len(), 1);
        assert!(history[0].operation == put(scope, epub(), "1", 0, &n.to_string()));
    }
}

#[test]
fn interrupted_stage_is_discarded_but_a_damaged_image_is_never_reset() {
    let dir = Directory::new();
    let scope = scope();
    let create = put(&scope, pdf(), "1", 0, "hello");
    let receipt = dir
        .open(&scope)
        .commit(Access::Public, create.clone())
        .unwrap();
    let file = dir.image();
    let tmp = file.with_extension("tmp");
    fs::write(&tmp, b"partial").unwrap();
    assert_eq!(
        dir.open(&scope).commit(Access::Public, create.clone()),
        Ok(receipt)
    );
    assert!(!tmp.exists());
    let mut bytes = fs::read(&file).unwrap();
    let pos = bytes.windows(5).position(|s| s == b"hello").unwrap();
    bytes[pos] = b'j';
    fs::write(&file, &bytes).unwrap();
    assert_eq!(
        dir.open(&scope).commit(Access::Public, create),
        Err(Error::Corrupt)
    );
    assert_eq!(fs::read(&file).unwrap(), bytes);
}

struct ProviderGrant(Vec<Permission>);

impl Provider for ProviderGrant {
    fn authorize(&mut self, _: InstanceId, _: u64) -> Result<Grant, AccessError> {
        Ok(Grant {
            domain: 1,
            expires_at: 10,
            permissions: self.0.clone(),
            ocr_regions: vec![],
        })
    }
}

fn authorized(permissions: &[Permission]) -> (Session, AccessLease) {
    let mut session = Session::default();
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    let _ = session.step(Event::Complete(probe.id, SessionOutcome::Protected));
    let request = session.step(Event::Unlock).effect.unwrap();
    let policy = Policy {
        build: permissions.to_vec(),
        host: permissions.to_vec(),
        publication: permissions.to_vec(),
        user: permissions.to_vec(),
    };
    let reply = Reply::request(request, &mut ProviderGrant(permissions.to_vec())).unwrap();
    let (out, lease) = reply
        .complete(1, policy, |event| Ok::<_, ()>(session.step(event)))
        .unwrap();
    let _ = session.step(Event::Complete(
        out.effect.unwrap().id,
        SessionOutcome::RootReady,
    ));
    (session, lease.unwrap())
}

#[test]
fn annotation_extraction_and_encrypted_storage_are_separate_checks() {
    use Permission::{Annotate, Copy, Read};
    let scope = scope();
    let dir = Directory::new();
    let (session, lease) = authorized(&[Read, Copy]);
    let denied = Access::Protected {
        session: &session,
        lease: &lease,
        now: &|| 1,
        encrypted_storage: true,
    };
    let op = put(&scope, epub(), "1", 0, "user text");
    assert_eq!(
        dir.open(&scope).commit(denied, op.clone()),
        Err(Error::Access(AccessError::Denied))
    );
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);

    let (restricted, restricted_lease) = authorized(&[Read, Annotate]);
    let no_copy = Access::Protected {
        session: &restricted,
        lease: &restricted_lease,
        now: &|| 1,
        encrypted_storage: true,
    };
    let (full, lease) = authorized(&[Read, Annotate, Copy]);
    let access = |encrypted_storage| Access::Protected {
        session: &full,
        lease: &lease,
        now: &|| 1,
        encrypted_storage,
    };
    let receipt = dir.open(&scope).commit(no_copy, op.clone()).unwrap();
    assert_eq!(dir.open(&scope).commit(access(true), op), Ok(receipt));
    let losing = put(&scope, pdf(), "2", 0, "user text");
    assert_eq!(
        dir.open(&scope)
            .commit(access(false), losing)
            .unwrap()
            .outcome,
        Conflict { actual_version: 1 }
    );
    let raw = fs::read(dir.image()).unwrap();
    assert!(!raw.windows(9).any(|s| s == b"protected"));
    let saved = dir.open(&scope).history(access(true)).unwrap();
    let Change::Put { locator, .. } = &saved[1].operation.change else {
        panic!()
    };
    let Anchor::Pdf { start, end } = &locator.anchor else {
        panic!()
    };
    assert!(start.destination.is_none() && end.as_ref().unwrap().destination.is_none());

    let allowed = put(&scope, epub(), "3", 1, "user text");
    dir.open(&scope)
        .commit(access(true), allowed.clone())
        .unwrap();
    assert!(dir.open(&scope).history(access(true)).unwrap()[2].operation == allowed);
    for entry in dir.open(&scope).history(no_copy).unwrap() {
        let Change::Put {
            user_input,
            locator,
        } = entry.operation.change
        else {
            panic!()
        };
        assert_eq!(user_input, "user text");
        assert_eq!(locator.context, None);
        match locator.anchor {
            Anchor::Epub { cfi, .. } => assert_eq!(cfi, "epubcfi(/6/2!/4/4/1:0)"),
            Anchor::Pdf { start, end } => {
                assert!(start.destination.is_none() && end.unwrap().destination.is_none());
            }
        }
    }
}

#[test]
fn expiry_after_staging_preserves_the_previous_version() {
    use Permission::{Annotate, Read};
    let dir = Directory::new();
    let scope = scope();
    let (session, mut lease) = authorized(&[Read, Annotate]);
    let store = dir.open(&scope);
    let first = put(&scope, epub(), "one", 0, "first");
    store
        .commit(
            Access::Protected {
                session: &session,
                lease: &lease,
                now: &|| 1,
                encrypted_storage: true,
            },
            first,
        )
        .unwrap();
    let file = dir.image();
    let before = fs::read(&file).unwrap();
    let tmp = file.with_extension("tmp");
    let now = || {
        if tmp.exists() {
            assert!(
                !fs::read(&tmp)
                    .unwrap()
                    .windows(9)
                    .any(|s| s == b"protected")
            );
            10
        } else {
            2
        }
    };
    let access = Access::Protected {
        session: &session,
        lease: &lease,
        now: &now,
        encrypted_storage: true,
    };
    let edit = put(&scope, epub(), "two", 1, "last");
    assert_eq!(
        store.commit(access, edit),
        Err(Error::Access(AccessError::Expired))
    );
    assert!(!tmp.exists());
    assert_eq!(fs::read(&file).unwrap(), before);
    let _ = lease.revoke();
    let revoked = Access::Protected {
        session: &session,
        lease: &lease,
        now: &|| 2,
        encrypted_storage: true,
    };
    assert_eq!(
        store.history(revoked).err(),
        Some(Error::Access(AccessError::Revoked))
    );
}

// The controlled backend maps one hit to a glyph and reprojects it at a new
// scale. Source page objects, unlike screen coordinates, survive redraws.
struct Map {
    page: u32,
    scale: u32,
}

impl Geometry for Map {
    type Hit = u32;
    type Overlay = u32;

    fn position(&self) -> Anchor {
        let Anchor::Pdf { mut start, .. } = pdf() else {
            unreachable!()
        };
        start.page = (self.page, 0);
        Anchor::Pdf { start, end: None }
    }

    fn select(&self, hit: u32) -> Option<(Anchor, Option<Context>)> {
        if hit > 100 {
            return None;
        }
        let Anchor::Pdf { mut start, .. } = self.position() else {
            unreachable!()
        };
        start.glyph = Some(((6, 0), hit / self.scale));
        let mut end = start.clone();
        end.glyph = Some(((6, 0), hit / self.scale + 1));
        Some((
            Anchor::Pdf {
                start,
                end: Some(end),
            },
            Some(Context {
                prefix: String::new(),
                quote: "protected".into(),
                suffix: String::new(),
            }),
        ))
    }

    fn project(&self, anchor: &Anchor) -> Option<u32> {
        let Anchor::Pdf { start, .. } = anchor else {
            return None;
        };
        (start.page == (self.page, 0)).then_some(start.glyph?.1 * self.scale)
    }
}

type Presenter = Reader<(), Map>;

fn with_reader(
    version: Option<&str>,
    permissions: Option<&[Permission]>,
    run: impl FnOnce(Presenter, Scope),
) {
    let src = fixture::document(&[
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Count 2/Kids[4 0 R 3 0 R]/MediaBox[0 0 100 200]/Resources<<>>>>",
        "<</Type/Page/Parent 2 0 R>>",
        "<</Type/Page/Parent 2 0 R>>",
    ]);
    let mut budget = BudgetedSession::new(1 << 20, 1 << 20);
    let estimate = |_| Default::default();
    let probe = budget
        .step(Event::Open { source: 1 }, estimate)
        .unwrap()
        .effect
        .unwrap();
    let doc = Document::probe(&budget, &src).unwrap();
    let outcome = if permissions.is_some() {
        SessionOutcome::Protected
    } else {
        SessionOutcome::Public
    };
    let _ = budget
        .step(Event::Complete(probe.id, outcome), estimate)
        .unwrap();
    let lease = permissions.map(|allowed| {
        let request = budget
            .step(Event::Unlock, estimate)
            .unwrap()
            .effect
            .unwrap();
        let policy = Policy {
            build: allowed.to_vec(),
            host: allowed.to_vec(),
            publication: allowed.to_vec(),
            user: allowed.to_vec(),
        };
        Reply::request(request, &mut ProviderGrant(allowed.to_vec()))
            .unwrap()
            .complete(1, policy, |event| budget.step(event, estimate))
            .unwrap()
            .1
            .unwrap()
    });
    let (reader, _content) = doc
        .load(budget, "book".into(), version.map(String::from), lease, 1)
        .unwrap();
    let scope = Scope {
        user_id: "reader".into(),
        identity: reader.identity().clone(),
    };
    run(reader, scope);
}

fn submit(reader: &mut Presenter, id: ViewId, page: u32, scale: u32) -> FrameId {
    let job = reader.dispatch(id, Default::default(), 2).unwrap().unwrap();
    assert!(reader.complete(&job, Some(((), Map { page, scale })), 2));
    reader.view(id, 2).unwrap().pending().unwrap().id
}

fn edit(id: &str, expected_version: u64) -> Edit {
    Edit {
        operation_id: id.into(),
        note_id: "n".into(),
        expected_version,
        user_input: id.into(),
    }
}

#[test]
fn only_new_confirmations_advance_progress_even_across_reopen_and_intentional_backtracking() {
    let dir = Directory::new();
    with_reader(Some("v1"), None, |mut reader, scope| {
        let store = dir.open(&scope);
        let mut writer = store.start_progress(Public).unwrap();
        let id = reader.attach(1).unwrap();
        let other = reader.attach(1).unwrap();
        let a = submit(&mut reader, id, 4, 1);
        assert!(
            reader
                .confirm_progress(other, a, &mut writer, 2)
                .unwrap()
                .is_none()
        );
        assert_eq!(store.progress(Public), Ok(None));
        let old = reader
            .confirm_progress(id, a, &mut writer, 2)
            .unwrap()
            .unwrap();
        assert!(
            reader
                .confirm_progress(id, a, &mut writer, 2)
                .unwrap()
                .is_none()
        );
        assert!(reader.navigate(id, Navigate::Next));
        let obsolete = submit(&mut reader, id, 3, 1);
        assert!(reader.navigate(id, Navigate::Redraw));
        let b = submit(&mut reader, id, 3, 2);
        assert!(
            reader
                .confirm_progress(id, obsolete, &mut writer, 2)
                .unwrap()
                .is_none()
        );
        let next = reader
            .confirm_progress(id, b, &mut writer, 2)
            .unwrap()
            .unwrap();
        assert!(store.save_progress(Public, &next).unwrap());
        assert!(!dir.open(&scope).save_progress(Public, &old).unwrap());
        assert!(!store.save_progress(Public, &next).unwrap());
        let position = dir.open(&scope).progress(Public).unwrap().unwrap();
        assert_eq!(position.identity, *reader.identity());
        assert_eq!(position.anchor, Map { page: 3, scale: 2 }.position());
        let back = submit(&mut reader, other, 4, 1);
        let previous = reader
            .confirm_progress(other, back, &mut writer, 2)
            .unwrap()
            .unwrap();
        assert!(store.save_progress(Public, &previous).unwrap());
        let saved = store.progress(Public).unwrap().unwrap();
        assert_ne!(position, saved);
        assert!(reader.navigate(id, Navigate::Redraw));
        let frame = submit(&mut reader, id, 3, 4);
        let late = reader
            .confirm_progress(id, frame, &mut writer, 2)
            .unwrap()
            .unwrap();
        drop(reader);
        let _new_writer = dir.open(&scope).start_progress(Public).unwrap();
        assert!(!store.save_progress(Public, &late).unwrap());
        assert_eq!(store.progress(Public), Ok(Some(saved)));
        let mut other = scope.clone();
        other.user_id = "another".into();
        assert_eq!(
            dir.open(&other).save_progress(Public, &late),
            Err(Error::Invalid)
        );
    });
    with_reader(Some("v2"), None, |_, scope| {
        assert_eq!(dir.open(&scope).progress(Public), Ok(None))
    });
}

#[test]
fn temporary_revision_never_authorizes_exact_recovery() {
    let dir = Directory::new();
    with_reader(None, None, |mut reader, scope| {
        let id = reader.attach(1).unwrap();
        let frame = submit(&mut reader, id, 4, 1);
        assert!(reader.confirm(id, frame, 2));
        let mut queue = SaveQueue::new(scope.clone()).unwrap();
        assert!(
            reader
                .highlight(id, frame, 7, edit("draft", 0), &mut queue, 2)
                .unwrap()
        );
        dir.open(&scope)
            .commit(Public, queue.pending()[0].clone())
            .unwrap();
        let reopened = dir.open(&scope);
        assert_eq!(reopened.start_progress(Public).err(), Some(Error::Relocate));
        assert_eq!(reopened.progress(Public), Err(Error::Relocate));
        assert_eq!(reopened.queue(Public).err(), Some(Error::Relocate));
        assert_eq!(reopened.history(Public).unwrap().len(), 1);
    });
}

#[test]
fn projections_follow_the_confirmed_frame_and_latest_edit_not_receipt_order() {
    let dir = Directory::new();
    with_reader(Some("v1"), None, |mut reader, scope| {
        let store = dir.open(&scope);
        let mut queue = store.queue(Public).unwrap();
        let id = reader.attach(1).unwrap();
        let a = submit(&mut reader, id, 4, 1);
        assert_eq!(
            reader.highlight(id, a, 7, edit("create", 0), &mut queue, 2),
            Err(Error::Stale)
        );
        assert!(reader.confirm(id, a, 2));
        assert!(reader.navigate(id, Navigate::Redraw));
        let reflow = submit(&mut reader, id, 4, 3);
        assert_eq!(
            reader.highlight(id, reflow, 7, edit("create", 0), &mut queue, 2),
            Err(Error::Stale)
        );
        assert!(
            !reader
                .highlight(id, a, 101, edit("create", 0), &mut queue, 2)
                .unwrap()
        );
        assert!(
            reader
                .highlight(id, a, 7, edit("create", 0), &mut queue, 2)
                .unwrap()
        );
        assert_eq!(queue.state("n"), Some(SaveState::Pending));
        let original = reader.project(id, &queue, "n", 2).unwrap();
        assert_eq!(reader.overlay(id, &queue, &original, 2), Some(&7));
        let first = store.commit(Public, queue.pending()[0].clone()).unwrap();
        assert!(reader.confirm(id, reflow, 2));
        assert_eq!(reader.overlay(id, &queue, &original, 2), None);
        let resized = reader.project(id, &queue, "n", 2).unwrap();
        assert_eq!(reader.overlay(id, &queue, &resized, 2), Some(&21));
        assert!(
            reader
                .highlight(id, reflow, 30, edit("edit", 1), &mut queue, 2)
                .unwrap()
        );
        assert_eq!(reader.overlay(id, &queue, &resized, 2), None);
        let draft = reader.project(id, &queue, "n", 2).unwrap();
        let second = store.commit(Public, queue.pending()[1].clone()).unwrap();
        let mut foreign = second.clone();
        foreign.scope.user_id = "other".into();
        assert!(!queue.acknowledge(&foreign));
        let mut wrong = second.clone();
        wrong.expected_version = 0;
        assert!(!queue.acknowledge(&wrong));
        assert!(queue.acknowledge(&second));
        assert!(!queue.acknowledge(&second));
        assert_eq!(reader.overlay(id, &queue, &draft, 2), None);
        assert!(queue.acknowledge(&first));
        assert_eq!(queue.state("n"), Some(SaveState::Saved { version: 2 }));
        let latest = reader.project(id, &queue, "n", 2).unwrap();
        assert_eq!(reader.overlay(id, &queue, &latest, 2), Some(&30));
        assert!(
            reader
                .highlight(id, reflow, 45, edit("lost", 1), &mut queue, 2)
                .unwrap()
        );
        let pending = queue.pending()[0].clone();
        drop(store.commit(Public, pending.clone()).unwrap());
        assert!(reader.navigate(id, Navigate::Next));
        let b = submit(&mut reader, id, 3, 1);
        assert!(reader.confirm(id, b, 2));
        assert!(reader.project(id, &queue, "n", 2).is_none());
        assert_eq!(
            reader.highlight(id, reflow, 7, edit("late", 2), &mut queue, 2),
            Err(Error::Stale)
        );
        reader.detach(id);
        drop(reader);
        let reopened = dir.open(&scope);
        let receipt = reopened
            .receipt(Public, &pending.operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(reopened.commit(Public, pending), Ok(receipt.clone()));
        assert!(queue.acknowledge(&receipt));
        assert!(queue.pending().is_empty());
        assert_eq!(
            queue.state("n"),
            Some(SaveState::Conflict { actual_version: 2 })
        );
        assert_eq!(reopened.history(Public).unwrap().len(), 3);
        let restored = reopened.queue(Public).unwrap();
        assert_eq!(restored.state("n"), Some(SaveState::Saved { version: 2 }));
        with_reader(Some("v1"), None, |mut reader, _| {
            let id = reader.attach(1).unwrap();
            let frame = submit(&mut reader, id, 4, 5);
            assert!(reader.confirm(id, frame, 2));
            let saved = reader.project(id, &restored, "n", 2).unwrap();
            assert_eq!(reader.overlay(id, &restored, &saved, 2), Some(&50));
        });
    });
}

#[test]
fn protected_hits_are_filtered_before_dispatch_and_lease_is_rechecked_at_storage() {
    use Permission::{Annotate, Read};
    for allowed in [vec![Read], vec![Read, Annotate]] {
        let dir = Directory::new();
        with_reader(Some("v1"), Some(&allowed), |mut reader, scope| {
            let id = reader.attach(1).unwrap();
            let frame = submit(&mut reader, id, 4, 1);
            let store = dir.open(&scope);
            let mut writer = store
                .start_progress(reader.storage_access(&|| 2, false))
                .unwrap();
            let progress = reader
                .confirm_progress(id, frame, &mut writer, 2)
                .unwrap()
                .unwrap();
            assert!(
                store
                    .save_progress(reader.storage_access(&|| 2, false), &progress)
                    .unwrap()
            );
            let image = fs::read(dir.image()).unwrap();
            let position = store
                .progress(reader.storage_access(&|| 2, false))
                .unwrap()
                .unwrap();
            assert!(matches!(
                position.anchor,
                Anchor::Pdf {
                    start: PdfPoint {
                        destination: None,
                        ..
                    },
                    ..
                }
            ));
            let mut queue = SaveQueue::new(scope).unwrap();
            let result = reader.highlight(id, frame, 12, edit("new", 0), &mut queue, 2);
            if allowed.contains(&Annotate) {
                assert_eq!(result, Ok(true));
                let op = &queue.pending()[0];
                let Change::Put { locator, .. } = &op.change else {
                    panic!()
                };
                assert_eq!(locator.context, None);
                let Anchor::Pdf { start, end } = &locator.anchor else {
                    panic!()
                };
                assert!(start.destination.is_none() && end.as_ref().unwrap().destination.is_none());
                let projection = reader.project(id, &queue, "n", 2).unwrap();
                assert_eq!(
                    store.commit(reader.storage_access(&|| 10, false), op.clone()),
                    Err(Error::Access(AccessError::Expired))
                );
                assert_eq!(reader.overlay(id, &queue, &projection, 10), None);
            } else {
                assert_eq!(result, Err(Error::Access(AccessError::Denied)));
                assert!(queue.pending().is_empty());
            }
            assert_eq!(fs::read(dir.image()).unwrap(), image);
        });
    }
}
