use hebi::session::{Event, Notice, Outcome, Session};

pub fn public_session() -> Session {
    let mut session = Session::default();
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    let root = session
        .step(Event::Complete(probe.id, Outcome::Public))
        .effect
        .unwrap();
    assert_eq!(
        session
            .step(Event::Complete(root.id, Outcome::RootReady))
            .notice,
        Some(Notice::Ready)
    );
    session
}
