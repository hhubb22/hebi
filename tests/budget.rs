use hebi::{
    session::{budget::*, *},
    source::ReadError,
};

const OPEN: Event = Event::Open { source: 1 };
const COST: Reservation = Reservation {
    input: 1,
    workspace: 2,
    output: 3,
    in_flight: 4,
};

fn send(s: &mut BudgetedSession, event: Event) -> Output {
    s.step(event, |_| COST).unwrap()
}

#[test]
fn admission_is_atomic_even_on_overflow() {
    for (total, buffers, resource, required) in
        [(9, 4, Resource::Total, 10), (10, 3, Resource::InFlight, 4)]
    {
        let mut s = BudgetedSession::new(total, buffers);
        let err = s.step(OPEN, |_| COST).unwrap_err();
        assert_eq!((err.resource, err.required), (resource, required));
        assert_eq!(s.session().state(), State::Failed);
        assert!(s.cancellation(err.effect.id).is_none());
        assert_eq!(s.reserved().total(), 0);
    }
    let mut s = BudgetedSession::new(u64::MAX, u64::MAX);
    let err = s
        .step(OPEN, |_| Reservation {
            input: u64::MAX,
            ..COST
        })
        .unwrap_err();
    assert_eq!(err.required, u128::from(u64::MAX) + 9);
    assert_eq!(s.reserved().total(), 0);
}

#[test]
fn delayed_shared_buffer_blocks_next_dispatch_until_last_return() {
    let mut s = BudgetedSession::new(14, 7);
    let probe = send(&mut s, OPEN).effect.unwrap().id;
    let a = s.lease(probe).unwrap();
    let b = s.lease(probe).unwrap();
    assert_eq!(s.reserved(), COST);
    let err = s
        .step(Event::Complete(probe, Outcome::Public), |_| COST)
        .unwrap_err();
    assert_eq!(err.effect.stage, Stage::LoadRoot);
    assert_eq!((err.resource, err.required), (Resource::InFlight, 8));
    assert_eq!(
        s.reserved(),
        Reservation {
            in_flight: 4,
            ..Default::default()
        }
    );
    assert!(s.lease(probe).is_none());
    assert!(s.release(a));
    assert!(!s.release(a));
    assert_eq!(s.reserved().total(), 4);
    assert_eq!(send(&mut s, Event::Close).notice, Some(Notice::Closed));
    assert!(s.release(b));
    assert!(!s.release(b));
    assert_eq!(s.reserved().total(), 0);
}

#[test]
fn cancelled_work_retains_bytes_until_acknowledged_across_reopen() {
    let mut s = BudgetedSession::new(20, 8);
    let old = send(&mut s, OPEN).effect.unwrap().id;
    let token = s.cancellation(old).unwrap();
    let lease = s.lease(old).unwrap();
    assert_eq!(send(&mut s, Event::Close).cancel, Some(old));
    assert_eq!(token.check(), Err(ReadError::Cancelled));
    assert!(s.lease(old).is_none());
    assert_eq!(s.reserved(), COST);
    let new = send(&mut s, OPEN).effect.unwrap().id;
    assert_eq!(s.reserved().total(), 20);
    let late = Event::Complete(old, Outcome::Public);
    assert_eq!(send(&mut s, late), Output::default());
    assert_eq!(send(&mut s, late), Output::default());
    s.stopped(old);
    assert_eq!(s.reserved().total(), 14);
    assert!(s.release(lease));
    assert_eq!(s.reserved(), COST);
    assert_eq!(s.session().state(), State::Probing);
    assert_eq!(send(&mut s, Event::Cancel(new)).cancel, Some(new));
    assert_eq!(send(&mut s, Event::Cancel(new)), Output::default());
    assert_eq!(s.reserved(), COST);
    s.stopped(new);
    s.stopped(new);
    assert_eq!(send(&mut s, Event::Close).notice, Some(Notice::Closed));
    assert_eq!(s.reserved().total(), 0);
}

#[test]
fn early_return_wrong_stage_and_duplicate_do_not_free_running_work() {
    let mut s = BudgetedSession::new(10, 4);
    let probe = send(&mut s, OPEN).effect.unwrap().id;
    let first = s.lease(probe).unwrap();
    assert!(s.release(first));
    s.stopped(probe);
    assert_eq!(
        send(&mut s, Event::Complete(probe, Outcome::RootReady)),
        Output::default()
    );
    assert_eq!(s.reserved(), COST);
    let done = Event::Complete(probe, Outcome::Public);
    let load = send(&mut s, done).effect.unwrap().id;
    assert_eq!(send(&mut s, done), Output::default());
    assert_eq!(s.reserved(), COST);
    assert_eq!(
        send(&mut s, Event::Complete(load, Outcome::RootReady)).notice,
        Some(Notice::Ready)
    );
    assert_eq!(s.reserved().total(), 0);
}

#[test]
fn cancelled_unlock_can_retry_without_accepting_a_late_grant() {
    let mut s = BudgetedSession::new(20, 8);
    let probe = send(&mut s, OPEN).effect.unwrap().id;
    assert_eq!(
        send(&mut s, Event::Complete(probe, Outcome::Protected)).notice,
        Some(Notice::Locked)
    );
    let old = send(&mut s, Event::Unlock).effect.unwrap().id;
    let cancelled = send(&mut s, Event::Cancel(old));
    assert_eq!(
        cancelled.notice,
        Some(Notice::Error {
            stage: Stage::RequestGrant,
            reason: Failure::Cancelled
        })
    );
    assert_eq!(s.session().state(), State::Locked);
    let retry = send(&mut s, Event::Unlock).effect.unwrap().id;
    assert_eq!(
        send(&mut s, Event::Complete(old, Outcome::Granted)),
        Output::default()
    );
    assert_eq!(s.reserved(), COST);
    let load = send(&mut s, Event::Complete(retry, Outcome::Granted))
        .effect
        .unwrap();
    assert_eq!(load.generation, 1);
    let lease = s.lease(load.id).unwrap();
    let revoked = Event::Revoked {
        instance: load.id.instance,
        generation: load.generation,
    };
    assert_eq!(send(&mut s, revoked).cancel, Some(load.id));
    s.stopped(load.id);
    assert_eq!(s.reserved().total(), 4);
    assert_eq!(send(&mut s, Event::Close).notice, Some(Notice::Closed));
    assert!(s.release(lease));
    assert_eq!(s.reserved().total(), 0);
}
