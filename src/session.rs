//! Serial opening protocol. The host runs effects after step returns and
//! binds each open instance to one pinned source handle.

pub mod budget;
pub mod reading;

use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Closed,
    Probing,
    Locked,
    Loading,
    Ready,
    Failed,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct InstanceId {
    session: u64,
    open: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorkId {
    pub instance: InstanceId,
    sequence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Probe,
    RequestGrant,
    LoadRoot,
    Render,
    VerifyRevision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Effect {
    pub id: WorkId,
    pub stage: Stage,
    pub source: u64,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    SourceChanged,
    Corrupt,
    Unsupported,
    OverBudget,
    Cancelled,
    Denied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Public,
    Protected,
    Granted,
    RootReady,
    Failed(Failure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Opaque host handle for a fixed source snapshot.
    Open {
        source: u64,
    },
    Unlock,
    Close,
    Cancel(WorkId),
    Complete(WorkId, Outcome),
    SourceChanged(InstanceId),
    Revoked {
        instance: InstanceId,
        generation: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    Ready,
    Locked,
    Error { stage: Stage, reason: Failure },
    Stale,
    Closed,
}

/// Opening has at most one outstanding operation. Discard invalidated
/// work before scheduling a replacement or delivering a notice.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct Output {
    pub cancel: Option<WorkId>,
    pub effect: Option<Effect>,
    pub notice: Option<Notice>,
}

pub struct Session {
    instance: InstanceId,
    source: u64,
    generation: u64,
    sequence: u64,
    state: State,
    pending: Option<Effect>,
}

impl Default for Session {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let session = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .expect("session IDs exhausted");
        Self {
            instance: InstanceId { session, open: 0 },
            source: 0,
            generation: 0,
            sequence: 0,
            state: State::Closed,
            pending: None,
        }
    }
}

impl Session {
    pub fn state(&self) -> State {
        self.state
    }
    pub fn instance(&self) -> Option<InstanceId> {
        (self.state != State::Closed).then_some(self.instance)
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn effect(&mut self, stage: Stage) -> Effect {
        self.sequence = self.sequence.checked_add(1).expect("work IDs exhausted");
        Effect {
            id: WorkId {
                instance: self.instance,
                sequence: self.sequence,
            },
            stage,
            source: self.source,
            generation: self.generation,
        }
    }

    fn dispatch(&mut self, stage: Stage) -> Output {
        debug_assert!(self.pending.is_none());
        let effect = self.effect(stage);
        self.pending = Some(effect);
        Output {
            effect: Some(effect),
            ..Output::default()
        }
    }

    fn transition(&mut self, state: State, notice: Notice) -> Output {
        self.state = state;
        Output {
            cancel: self.pending.take().map(|work| work.id),
            notice: Some(notice),
            effect: None,
        }
    }

    /// Ignores out-of-order commands and completions with an unknown ID or
    /// incompatible result. Close a failed or stale instance before reopening.
    pub fn step(&mut self, event: Event) -> Output {
        let active = matches!(
            self.state,
            State::Probing | State::Locked | State::Loading | State::Ready
        );
        match event {
            Event::Open { source } if self.state == State::Closed => {
                self.instance.open = self
                    .instance
                    .open
                    .checked_add(1)
                    .expect("instance IDs exhausted");
                self.source = source;
                self.generation = 0;
                self.sequence = 0;
                self.state = State::Probing;
                self.dispatch(Stage::Probe)
            }
            Event::Unlock if self.state == State::Locked && self.pending.is_none() => {
                self.dispatch(Stage::RequestGrant)
            }
            Event::Close if self.state != State::Closed => {
                self.transition(State::Closed, Notice::Closed)
            }
            Event::SourceChanged(id) if active && id == self.instance => {
                self.transition(State::Stale, Notice::Stale)
            }
            Event::Revoked {
                instance,
                generation,
            } if instance == self.instance
                && generation == self.generation
                && matches!(self.state, State::Loading | State::Ready) =>
            {
                self.generation = self
                    .generation
                    .checked_add(1)
                    .expect("grant generations exhausted");
                self.transition(State::Locked, Notice::Locked)
            }
            Event::Cancel(id) => {
                let Some(Effect { stage, .. }) = self.pending.filter(|work| work.id == id) else {
                    return Output::default();
                };
                let next = if stage == Stage::RequestGrant {
                    State::Locked
                } else {
                    State::Failed
                };
                self.transition(
                    next,
                    Notice::Error {
                        stage,
                        reason: Failure::Cancelled,
                    },
                )
            }
            Event::Complete(id, outcome) => {
                let Some(work) = self.pending.filter(|work| work.id == id) else {
                    return Output::default();
                };
                self.complete(work.stage, outcome)
            }
            _ => Output::default(),
        }
    }

    fn complete(&mut self, stage: Stage, outcome: Outcome) -> Output {
        use Outcome::*;
        let (state, notice) = match (stage, outcome) {
            (Stage::Probe, Public) | (Stage::RequestGrant, Granted) => {
                self.pending = None;
                if stage == Stage::RequestGrant {
                    self.generation = self
                        .generation
                        .checked_add(1)
                        .expect("grant generations exhausted");
                }
                self.state = State::Loading;
                return self.dispatch(Stage::LoadRoot);
            }
            (Stage::Probe, Protected) => (State::Locked, Notice::Locked),
            (Stage::LoadRoot, RootReady) => (State::Ready, Notice::Ready),
            (_, Failed(Failure::SourceChanged)) => (State::Stale, Notice::Stale),
            (_, Failed(reason)) => {
                let state = if stage == Stage::RequestGrant || reason == Failure::Denied {
                    State::Locked
                } else {
                    State::Failed
                };
                (state, Notice::Error { stage, reason })
            }
            _ => return Output::default(),
        };
        self.pending = None;
        self.transition(state, notice)
    }
}

#[cfg(test)]
mod tests;
