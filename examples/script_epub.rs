//! One pinned snapshot and lease per private pipe to the Chromium test host.
//! This helper only delivers members; it cannot launch a script or a browser.

use hebi::{
    access::{
        AccessError, Grant, Isolation, Operation::*, Policy, Provider, Reply, Scope, ScriptHost,
        ScriptMode,
    },
    epub::{
        Container,
        chapter::{Access, Error, Missing},
        publication::{Layout, OccurrenceId, Publication, Resource},
    },
    session::{Event, InstanceId, Notice, Outcome, Session},
    source::{ByteSource, Cancellation, MemorySource},
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, io, process::ExitCode, time::Instant};

const ATLAS: &str = "42f31cff997bfd844684973b920a535e664c85eabaf273beff7fbc7a1da3d9d5";

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Control {
    opt_in: bool,
    granted: bool,
    unique_origin: bool,
    network_blocked: bool,
    ephemeral_storage: bool,
}

// The author's CC0 grant covers this digest only. Exercise read-only access too.
impl Provider for Control {
    fn authorize(&mut self, _: InstanceId, _: u64) -> Result<Grant, AccessError> {
        Ok(Grant {
            domain: 1,
            expires_at: u64::MAX,
            permissions: if self.granted {
                vec![Read, Script]
            } else {
                vec![Read]
            },
            ocr_regions: vec![],
        })
    }
}

struct Atlas<'a> {
    control: &'a Control,
    session: &'a Session,
    container: &'a Container<'a>,
    book: &'a Publication<'a, 'a>,
    cancel: &'a Cancellation,
}

impl ScriptHost for Atlas<'_> {
    fn isolation(&self) -> Isolation {
        Isolation {
            unique_origin: self.control.unique_origin,
            network_blocked: self.control.network_blocked,
            ephemeral_storage: self.control.ephemeral_storage,
        }
    }

    fn start(&mut self, scope: Scope, resource: u64) -> Result<(), AccessError> {
        assert_eq!(Some(scope.instance), self.session.instance());
        assert_eq!(scope.generation, self.session.generation());
        let occurrence = &self.book.spine()[resource as usize];
        let spine = self.book.resource(occurrence.id).unwrap();
        let manifest = self.book.manifest();
        let scripted = |item: &Resource| item.properties.iter().any(|p| p == "scripted");
        let (mode, target) = match (occurrence.layout, spine.id.as_str()) {
            (Layout::PrePaginated, "plate") => ("fxl", spine),
            (Layout::Reflowable, "field") if !scripted(spine) => ("container", &manifest["dial"]),
            _ => return Err(AccessError::PublicationRestriction),
        };
        let script = &manifest["phase"];
        if !scripted(target) || script.media_type != "text/javascript" {
            return Err(AccessError::PublicationRestriction);
        }
        let mut items = vec![target, script];
        if mode == "container" {
            items.insert(0, spine);
        }
        let mut members = vec![];
        for item in items {
            let bytes = self.container.read(&item.path, self.cancel).unwrap();
            let body = std::str::from_utf8(&bytes).unwrap();
            if item.id != script.id {
                assert_eq!(item.media_type, "application/xhtml+xml");
                let doc = roxmltree::Document::parse(body).unwrap();
                if mode == "fxl" {
                    assert!(doc.descendants().any(|n| n.has_tag_name("meta")
                        && n.attribute("name") == Some("viewport")
                        && n.attribute("content") == Some("width=640,height=360")));
                }
                if item.id == target.id {
                    assert!(doc.descendants().any(
                        |n| n.has_tag_name("script") && n.attribute("src") == Some("phase.js")
                    ));
                } else {
                    assert!(!doc.descendants().any(|n| n.has_tag_name("script")));
                    assert!(doc.descendants().any(|n| n.has_tag_name("iframe")
                        && n.attribute("sandbox") == Some("allow-scripts")
                        && n.attribute("src") == Some("dial.xhtml")));
                }
            }
            members.push(json!({"path": item.path, "mime": item.media_type, "body": body}));
        }
        println!(
            "{}",
            json!({"mode": mode, "members": members, "active": target.path, "script": script.path})
        );
        Ok(())
    }
}

fn main() -> ExitCode {
    let cancel = Cancellation::default();
    let file = env::args_os().nth(1).expect("expected the CC0 atlas file");
    let source = MemorySource::from_file(file, 64 << 10, &cancel).unwrap();
    let hash = Sha256::digest(source.read(0..source.size(), &cancel).unwrap());
    if format!("{hash:x}") != ATLAS {
        eprintln!("Not the pinned atlas; refusing to open.");
        return ExitCode::FAILURE;
    }
    let mut lines = io::stdin().lines();
    let mut control: Control = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u64;
    let mut session = Session::default();
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    let locked = session.step(Event::Complete(probe.id, Outcome::Protected));
    assert_eq!(locked.notice, Some(Notice::Locked));
    let policy = Policy {
        user: if control.opt_in {
            vec![Read, Script]
        } else {
            vec![Read]
        },
        build: vec![Read, Script],
        host: vec![Read, Script],
        publication: vec![Read, Script],
    };
    let request = session.step(Event::Unlock).effect.unwrap();
    let reply = Reply::request(request, &mut control).unwrap();
    let (load, lease) = reply
        .complete(now(), policy, |ev| Ok::<_, ()>(session.step(ev)))
        .unwrap();
    let mut lease = lease.unwrap();
    let container = Container::open(&source, Default::default(), &cancel).unwrap();
    let book = Publication::open(&container, &cancel).unwrap();
    let ready = session.step(Event::Complete(load.effect.unwrap().id, Outcome::RootReady));
    assert_eq!(ready.notice, Some(Notice::Ready));
    let toc: Vec<_> = book
        .toc(&cancel)
        .unwrap()
        .into_iter()
        .map(|link| link.label)
        .collect();
    println!(
        "{}",
        json!({"sha256": ATLAS, "toc": toc, "version": env!("CARGO_PKG_VERSION")})
    );

    let mut host = Atlas {
        control: &control,
        session: &session,
        container: &container,
        book: &book,
        cancel: &cancel,
    };
    let access = || Access::Licensed {
        session: &session,
        lease: &lease,
        now: now(),
    };
    let mut view = book.static_view(access()).unwrap();
    for line in lines {
        view.unmount();
        let command = line.unwrap();
        match command.as_str() {
            "revoke" => {
                assert_eq!(session.step(lease.revoke()).notice, Some(Notice::Locked));
                assert_eq!(
                    lease.check(&session, now(), Script),
                    Err(AccessError::Revoked)
                );
                break;
            }
            "close" => break,
            _ => (),
        }
        let id = OccurrenceId(command.parse().unwrap());
        let reason = match lease.start_script(&session, now(), &mut host, id.0 as u64) {
            Ok(ScriptMode::Isolated) => continue,
            Ok(ScriptMode::Static(reason)) | Err(reason @ AccessError::PublicationRestriction) => {
                reason
            }
            Err(error) => panic!("lost access: {error:?}"),
        };
        let reason = format!("{reason:?}");
        match view.mount(access(), id, &cancel) {
            Ok(mount) => {
                let chapter = view.chapter(access(), mount).unwrap();
                println!(
                    "{}",
                    json!({"mode": "static", "reason": reason, "members": [{
                        "path": chapter.path, "mime": "application/xhtml+xml", "body": chapter.xhtml
                    }]})
                );
            }
            Err(Error::Unavailable(Missing::Scripting)) => {
                println!(
                    "{}",
                    json!({"mode": "missing", "reason": reason, "members": []})
                );
            }
            Err(error) => panic!("cannot mount: {error:?}"),
        }
    }
    assert_eq!(session.step(Event::Close).notice, Some(Notice::Closed));
    ExitCode::SUCCESS
}
