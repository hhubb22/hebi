//! Per-document reservations for a serial session. Keep the wrapper alive
//! across Close until cancelled work has stopped and all leases are returned.

use super::{Effect, Event, Failure, Outcome, Output, Session, Stage, State, WorkId};
use crate::source::Cancellation;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Disjoint allocations in bytes. Count shared buffers only in in_flight.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Reservation {
    pub input: u64,
    pub workspace: u64,
    pub output: u64,
    pub in_flight: u64,
}

impl Reservation {
    pub fn total(self) -> u128 {
        u128::from(self.input)
            + u128::from(self.workspace)
            + u128::from(self.output)
            + u128::from(self.in_flight)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    Total,
    InFlight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetExceeded {
    pub effect: Effect,
    pub resource: Resource,
    pub required: u128,
    pub limit: u64,
}

/// An independent release receipt for one holder of a work item's buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaseId {
    work: WorkId,
    serial: u64,
}

struct Job {
    bytes: Reservation,
    // None once the executor has stopped. Only host leases may remain.
    token: Option<Arc<Cancellation>>,
    next_lease: u64,
    holders: BTreeSet<u64>,
}

pub struct BudgetedSession {
    session: Session,
    total_limit: u64,
    buffer_limit: u64,
    reserved: Reservation,
    jobs: BTreeMap<WorkId, Job>,
}

impl BudgetedSession {
    pub fn new(total_limit: u64, buffer_limit: u64) -> Self {
        Self {
            session: Session::default(),
            total_limit,
            buffer_limit,
            reserved: Reservation::default(),
            jobs: BTreeMap::new(),
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }
    pub fn reserved(&self) -> Reservation {
        self.reserved
    }

    /// Pass the signal to the executor with the effect, including source reads.
    pub fn cancellation(&self, id: WorkId) -> Option<Arc<Cancellation>> {
        self.jobs.get(&id)?.token.clone()
    }

    // Unlike opening, ready work is concurrent and scoped to individual views.
    pub(super) fn start(
        &mut self,
        stage: Stage,
        bytes: Reservation,
    ) -> Result<(WorkId, Arc<Cancellation>), BudgetExceeded> {
        debug_assert_eq!(self.session.state(), State::Ready);
        let effect = self.session.effect(stage);
        self.reserve(effect, bytes)?;
        Ok((effect.id, self.cancellation(effect.id).unwrap()))
    }

    /// Reserve before handing an effect to the host. On rejection the session
    /// consumes an OverBudget failure internally. No work was sent.
    /// A completion confirms the executor has stopped using scratch space.
    pub fn step(
        &mut self,
        event: Event,
        estimate: impl FnOnce(Effect) -> Reservation,
    ) -> Result<Output, BudgetExceeded> {
        let output = self.session.step(event);
        if let Some(id) = output.cancel
            && let Some(token) = self.cancellation(id)
        {
            token.cancel();
        }
        // A mismatched outcome leaves the same operation pending.
        if let Event::Complete(id, _) = event
            && self.session.pending.is_none_or(|work| work.id != id)
        {
            self.finish(id);
        }
        if let Some(effect) = output.effect
            && let Err(err) = self.reserve(effect, estimate(effect))
        {
            let _ = self.session.step(Event::Complete(
                effect.id,
                Outcome::Failed(Failure::OverBudget),
            ));
            return Err(err);
        }
        Ok(output)
    }

    fn reserve(&mut self, effect: Effect, bytes: Reservation) -> Result<(), BudgetExceeded> {
        let used = &mut self.reserved;
        for (resource, required, limit) in [
            (
                Resource::InFlight,
                u128::from(used.in_flight) + u128::from(bytes.in_flight),
                self.buffer_limit,
            ),
            (
                Resource::Total,
                used.total() + bytes.total(),
                self.total_limit,
            ),
        ] {
            if required > u128::from(limit) {
                return Err(BudgetExceeded {
                    effect,
                    resource,
                    required,
                    limit,
                });
            }
        }
        // Each component is bounded by the checked total.
        used.input += bytes.input;
        used.workspace += bytes.workspace;
        used.output += bytes.output;
        used.in_flight += bytes.in_flight;
        self.jobs.insert(
            effect.id,
            Job {
                bytes,
                token: Some(Arc::default()),
                next_lease: 0,
                holders: BTreeSet::new(),
            },
        );
        Ok(())
    }

    /// Register each holder before reporting completion or exposing the buffer.
    pub fn lease(&mut self, work: WorkId) -> Option<LeaseId> {
        let job = self.jobs.get_mut(&work)?;
        if job.bytes.in_flight == 0 || job.token.as_ref()?.check().is_err() {
            return None;
        }
        job.next_lease = job.next_lease.checked_add(1)?;
        let serial = job.next_lease;
        job.holders.insert(serial);
        Some(LeaseId { work, serial })
    }

    /// Duplicate and foreign receipts have no effect.
    pub fn release(&mut self, id: LeaseId) -> bool {
        let Some(job) = self.jobs.get_mut(&id.work) else {
            return false;
        };
        if !job.holders.remove(&id.serial) {
            return false;
        }
        self.reclaim(id.work);
        true
    }

    /// Acknowledge cancellation only after the executor has stopped. A late
    /// completion can serve as the same acknowledgement.
    pub fn stopped(&mut self, id: WorkId) {
        if self.session.pending.is_none_or(|work| work.id != id) {
            self.finish(id);
        }
    }

    fn finish(&mut self, id: WorkId) {
        let Some(job) = self.jobs.get_mut(&id) else {
            return;
        };
        if job.token.take().is_none() {
            return;
        }
        self.reserved.input -= job.bytes.input;
        self.reserved.workspace -= job.bytes.workspace;
        self.reserved.output -= job.bytes.output;
        self.reclaim(id);
    }

    fn reclaim(&mut self, id: WorkId) {
        let job = &self.jobs[&id];
        if job.token.is_none() && job.holders.is_empty() {
            self.reserved.in_flight -= job.bytes.in_flight;
            self.jobs.remove(&id);
        }
    }
}
