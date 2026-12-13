use super::{
    Access, Change, Error, Journal, Operation, Outcome, Permission, Receipt, Scope, redact_locator,
    validate_locator,
};
use crate::{
    locator::{Anchor, Context, Identity, Locator, Revision},
    navigation::FrameId,
    session::InstanceId,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Implement on the format backend's frame geometry. Positions are native
/// source coordinates, not layout page numbers or screen rectangles.
pub trait Geometry {
    type Hit;
    type Overlay;

    fn position(&self) -> Anchor;
    fn select(&self, hit: Self::Hit) -> Option<(Anchor, Option<Context>)>;
    /// Return None for anchors that are not on this frame.
    fn project(&self, anchor: &Anchor) -> Option<Self::Overlay>;
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProgressState {
    generation: u64,
    sequence: u64,
    position: Option<Locator>,
}

/// One non-clonable writer shared by the active views of a scope. Issue it in
/// a durable transaction before accepting display acknowledgements.
pub struct ProgressWriter {
    scope: Scope,
    generation: u64,
    sequence: u64,
}

/// Only a new display acknowledgement can mint a write. Retrying this exact
/// value is harmless, even after an intentional move to an earlier page.
pub struct Progress {
    scope: Scope,
    generation: u64,
    sequence: u64,
    position: Locator,
}

impl ProgressWriter {
    pub(crate) fn capture(
        &mut self,
        identity: &Identity,
        anchor: Anchor,
        access: Access<'_>,
    ) -> Result<Progress, Error> {
        if *identity != self.scope.identity {
            return Err(Error::Relocate);
        }
        let mut position = Locator {
            identity: identity.clone(),
            anchor,
            context: None,
        };
        if !access.check(Permission::Read)? {
            redact_locator(&mut position)?;
        }
        validate_locator(&position)?;
        self.sequence = self.sequence.checked_add(1).ok_or(Error::TooLarge)?;
        Ok(Progress {
            scope: self.scope.clone(),
            generation: self.generation,
            sequence: self.sequence,
            position,
        })
    }
}

impl Journal {
    fn stable(&self, access: Access<'_>) -> Result<bool, Error> {
        let copy = access.check(Permission::Read)?;
        if matches!(self.scope.identity.revision, Revision::Temporary(_)) {
            return Err(Error::Relocate);
        }
        Ok(copy)
    }

    /// Fence earlier writers, including writes delayed across a process restart.
    /// Acquiring a writer never clears the last confirmed position.
    pub fn start_progress(&mut self, access: Access<'_>) -> Result<ProgressWriter, Error> {
        self.stable(access)?;
        let generation = self
            .progress
            .generation
            .checked_add(1)
            .ok_or(Error::TooLarge)?;
        self.progress.generation = generation;
        self.progress.sequence = 0;
        Ok(ProgressWriter {
            scope: self.scope.clone(),
            generation,
            sequence: 0,
        })
    }

    pub fn save_progress(&mut self, access: Access<'_>, update: &Progress) -> Result<bool, Error> {
        let copy = self.stable(access)?;
        if update.scope != self.scope {
            return Err(Error::Invalid);
        }
        if update.generation != self.progress.generation
            || update.sequence <= self.progress.sequence
        {
            return Ok(false);
        }
        let mut position = update.position.clone();
        if !copy {
            redact_locator(&mut position)?;
        }
        self.progress.position = Some(position);
        self.progress.sequence = update.sequence;
        Ok(true)
    }

    /// The format backend must still resolve the native anchor on reopen.
    pub fn progress(&self, access: Access<'_>) -> Result<Option<Locator>, Error> {
        let copy = self.stable(access)?;
        let mut position = self.progress.position.clone();
        if !copy && let Some(locator) = &mut position {
            redact_locator(locator)?;
        }
        Ok(position)
    }

    /// Rebuild only committed heads. Losing drafts are available via history;
    /// they must never automatically replace a saved highlight on restart.
    pub fn queue(&self, access: Access<'_>) -> Result<SaveQueue, Error> {
        self.stable(access)?;
        let mut queue = SaveQueue::new(self.scope.clone())?;
        for entry in self.history(access)? {
            let op = entry.operation;
            queue.used.insert(op.operation_id.clone());
            if let Outcome::Saved { version } = entry.outcome {
                queue.show(&op, SaveState::Saved { version });
            }
        }
        Ok(queue)
    }
}

/// A host edit supplies metadata, never an unverified source anchor.
pub struct Edit {
    pub operation_id: String,
    pub note_id: String,
    pub expected_version: u64,
    pub user_input: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveState {
    Pending,
    Saved { version: u64 },
    Conflict { actual_version: u64 },
}

struct Current {
    operation_id: String,
    state: SaveState,
    anchor: Anchor,
}

/// Owned by the trusted host, not by a view or render cancellation tree.
/// Pending operations remain in dispatch order until individually settled.
pub struct SaveQueue {
    scope: Scope,
    temporary_owner: Option<InstanceId>,
    used: HashSet<String>,
    pending: Vec<Operation>,
    current: HashMap<String, Current>,
}

/// Only Reader::overlay can expose the result after rechecking the displayed
/// frame, latest edit and its version at the point of presentation.
pub struct Projection<T> {
    frame: FrameId,
    scope: Scope,
    note_id: String,
    operation_id: String,
    state: SaveState,
    overlay: T,
}

impl SaveQueue {
    pub fn new(scope: Scope) -> Result<Self, Error> {
        scope.validate()?;
        Ok(Self {
            scope,
            temporary_owner: None,
            used: HashSet::new(),
            pending: Vec::new(),
            current: HashMap::new(),
        })
    }

    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn pending(&self) -> &[Operation] {
        &self.pending
    }

    pub fn state(&self, note_id: &str) -> Option<SaveState> {
        self.current.get(note_id).map(|note| note.state)
    }

    /// Active highlights only, not deleted notes or superseded versions.
    pub fn note_ids(&self) -> impl Iterator<Item = &str> {
        self.current.keys().map(String::as_str)
    }

    fn show(&mut self, op: &Operation, state: SaveState) {
        match &op.change {
            Change::Put { locator, .. } => {
                self.current.insert(
                    op.note_id.clone(),
                    Current {
                        operation_id: op.operation_id.clone(),
                        state,
                        anchor: locator.anchor.clone(),
                    },
                );
            }
            Change::Delete => {
                self.current.remove(&op.note_id);
            }
        }
    }

    pub(crate) fn check(&self, identity: &Identity, instance: InstanceId) -> Result<(), Error> {
        if self.scope.identity != *identity
            || self.temporary_owner.is_some_and(|owner| owner != instance)
        {
            return Err(Error::Relocate);
        }
        Ok(())
    }

    pub(crate) fn enqueue(
        &mut self,
        instance: InstanceId,
        access: Access<'_>,
        mut op: Operation,
    ) -> Result<(), Error> {
        op.prepare(&self.scope, access)?;
        if !self.used.insert(op.operation_id.clone()) {
            return Err(Error::ReusedOperationId);
        }
        if matches!(self.scope.identity.revision, Revision::Temporary(_)) {
            self.temporary_owner = Some(instance);
        }
        self.show(&op, SaveState::Pending);
        self.pending.push(op);
        Ok(())
    }

    /// Settle older operations without making them the current edit again.
    /// No reader, view, or access to the original source is needed here.
    pub fn acknowledge(&mut self, receipt: &Receipt) -> bool {
        if self.scope != receipt.scope {
            return false;
        }
        let Some(index) = self.pending.iter().position(|op| {
            op.operation_id == receipt.operation_id
                && op.note_id == receipt.note_id
                && op.expected_version == receipt.expected_version
        }) else {
            return false;
        };
        let state = match receipt.outcome {
            Outcome::Saved { version }
                if receipt.expected_version.checked_add(1) == Some(version) =>
            {
                SaveState::Saved { version }
            }
            Outcome::Saved { .. } => return false,
            Outcome::Conflict { actual_version } => SaveState::Conflict { actual_version },
        };
        self.pending.remove(index);
        if let Some(note) = self.current.get_mut(&receipt.note_id)
            && note.operation_id == receipt.operation_id
        {
            note.state = state;
        }
        true
    }

    pub(crate) fn project<G: Geometry>(
        &self,
        frame: FrameId,
        geometry: &G,
        note_id: &str,
    ) -> Option<Projection<G::Overlay>> {
        let note = self.current.get(note_id)?;
        Some(Projection {
            frame,
            scope: self.scope.clone(),
            note_id: note_id.into(),
            operation_id: note.operation_id.clone(),
            state: note.state,
            overlay: geometry.project(&note.anchor)?,
        })
    }

    pub(crate) fn overlay<'a, T>(
        &self,
        frame: FrameId,
        projection: &'a Projection<T>,
    ) -> Option<&'a T> {
        let note = self.current.get(&projection.note_id)?;
        (frame == projection.frame
            && self.scope == projection.scope
            && note.operation_id == projection.operation_id
            && note.state == projection.state)
            .then_some(&projection.overlay)
    }
}
