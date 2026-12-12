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
