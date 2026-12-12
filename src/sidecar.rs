//! Progress and annotation transactions, independent of the view lifetime.
//! The host must bind a scope to a trusted user, source snapshot and storage
//! domain. Only publish a receipt after committing the whole journal atomically.

use crate::access::{AccessError, AccessLease, Operation as Permission};
use crate::locator::{Anchor, Identity, Locator, Revision};
use crate::session::{Session, State};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(not(target_arch = "wasm32"))]
mod file;
#[cfg(not(target_arch = "wasm32"))]
pub use file::FileStore;
mod reading;
pub use reading::{Edit, Geometry, Progress, ProgressWriter, Projection, SaveQueue, SaveState};

const MAGIC: &[u8] = b"HSC1";
pub const MAX_IMAGE: usize = 16 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub user_id: String,
    pub identity: Identity,
}

impl Scope {
    fn validate(&self) -> Result<(), Error> {
        let (Revision::Stable(token) | Revision::Temporary(token)) = &self.identity.revision;
        validate_ids(&[&self.user_id, &self.identity.document_id, token])
    }
}

fn validate_ids(ids: &[&str]) -> Result<(), Error> {
    for id in ids {
        if id.is_empty() {
            return Err(Error::Invalid);
        }
        if id.len() > 4096 {
            return Err(Error::TooLarge);
        }
    }
    Ok(())
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Change {
    Put {
        /// Only text entered by the user. Source quotations belong in Locator.context.
        user_input: String,
        locator: Box<Locator>,
    },
    Delete,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub operation_id: String,
    pub note_id: String,
    /// Zero means create. Edits and deletes require the latest live version.
    pub expected_version: u64,
    pub change: Change,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Outcome {
    Saved { version: u64 },
    Conflict { actual_version: u64 },
}

/// Receipts never include either user's text or source content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub scope: Scope,
    pub operation_id: String,
    pub note_id: String,
    pub expected_version: u64,
    pub outcome: Outcome,
}

/// A losing draft remains recoverable alongside the exact version it lost to.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub operation: Operation,
    pub outcome: Outcome,
    redacted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Access(AccessError),
    Invalid,
    /// A temporary or different revision requires explicit relocation.
    Relocate,
    Stale,
    ReusedOperationId,
    Corrupt,
    TooLarge,
    Io(std::io::ErrorKind),
}

/// The host serializes revocation with publication. `now` is sampled after
/// waiting for storage and again at publication, not when scheduling the save.
#[derive(Clone, Copy)]
pub enum Access<'a> {
    /// Unrestricted public sources only.
    Public,
    Protected {
        lease: &'a AccessLease,
        session: &'a Session,
        now: &'a dyn Fn() -> u64,
        /// The host has verified encrypted, authorization-domain-private storage.
        encrypted_storage: bool,
    },
}

impl Access<'_> {
    /// Return whether source text may be persisted or delivered.
    fn check(self, permission: Permission) -> Result<bool, Error> {
        let Self::Protected {
            lease,
            session,
            now,
            encrypted_storage,
        } = self
        else {
            return Ok(true);
        };
        let tick = now();
        lease
            .check(session, tick, permission)
            .map_err(Error::Access)?;
        if session.state() != State::Ready {
            return Err(Error::Access(AccessError::Locked));
        }
        Ok(lease.check(session, tick, Permission::Copy).is_ok() && encrypted_storage)
    }
}

impl Operation {
    fn validate(&self, scope: &Scope) -> Result<(), Error> {
        validate_ids(&[&self.operation_id, &self.note_id])?;
        if let Change::Put {
            user_input,
            locator,
        } = &self.change
        {
            if user_input.len() > crate::locator::MAX_BYTES {
                return Err(Error::TooLarge);
            }
            if locator.identity != scope.identity {
                return Err(Error::Invalid);
            }
            validate_locator(locator)?;
        }
        Ok(())
    }

    fn redact(&mut self) -> Result<(), Error> {
        if let Change::Put { locator, .. } = &mut self.change {
            redact_locator(locator)?;
        }
        Ok(())
    }

    fn prepare(&mut self, scope: &Scope, access: Access<'_>) -> Result<bool, Error> {
        let redacted = !access.check(Permission::Annotate)?;
        if redacted {
            self.redact()?;
        }
        self.validate(scope)?;
        Ok(redacted)
    }

    fn outcome(&self, head: Option<(u64, bool)>) -> Result<Outcome, Error> {
        let (actual_version, deleted) = head.unwrap_or((0, false));
        if deleted
            || self.expected_version != actual_version
            || (head.is_none() && self.change == Change::Delete)
        {
            Ok(Outcome::Conflict { actual_version })
        } else {
            Ok(Outcome::Saved {
                version: actual_version.checked_add(1).ok_or(Error::Corrupt)?,
            })
        }
    }
}

fn validate_locator(locator: &Locator) -> Result<(), Error> {
    locator.encode().map(|_| ()).map_err(|error| match error {
        crate::locator::Error::Invalid => Error::Invalid,
        crate::locator::Error::TooLarge => Error::TooLarge,
    })
}

fn redact_locator(locator: &mut Locator) -> Result<(), Error> {
    locator.context = None;
    match &mut locator.anchor {
        Anchor::Pdf { start, end } => {
            // Opaque destination strings can contain source text.
            start.destination = None;
            if let Some(end) = end {
                end.destination = None;
            }
        }
        Anchor::Epub { cfi, .. } => {
            // CFI text assertions can carry quotations even without Context.
            // Keep only structural coordinates and honor escaped brackets.
            let inner = cfi
                .strip_prefix("epubcfi(")
                .and_then(|s| s.strip_suffix(')'))
                .ok_or(Error::Invalid)?;
            let mut safe = String::from("epubcfi(");
            let mut assertion = false;
            let mut chars = inner.chars();
            while let Some(ch) = chars.next() {
                match (assertion, ch) {
                    (true, '^') => {
                        chars.next().ok_or(Error::Invalid)?;
                    }
                    (true, ']') => assertion = false,
                    (true, _) => (),
                    (false, '[') => assertion = true,
                    (false, '0'..='9' | '/' | '!' | ':' | ',' | '~' | '@' | '.') => safe.push(ch),
                    _ => return Err(Error::Invalid),
                }
            }
            if assertion {
                return Err(Error::Invalid);
            }
            safe.push(')');
            *cfi = safe;
        }
    }
    Ok(())
}

/// Trusted storage image for one scope. Serialization is for the host storage
/// transaction only, not for delivery to a view. Use `history` for the latter.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    scope: Scope,
    entries: Vec<Entry>,
    #[serde(default)]
    progress: reading::ProgressState,
}

impl Journal {
    pub fn new(scope: Scope) -> Result<Self, Error> {
        scope.validate()?;
        Ok(Self {
            scope,
            entries: Vec::new(),
            progress: Default::default(),
        })
    }

    /// Both storage adapters keep the same opaque, bounded image. Do not
    /// round-trip locator offsets or version numbers through JS numbers.
    pub fn from_image(scope: &Scope, bytes: &[u8]) -> Result<Self, Error> {
        scope.validate()?;
        if bytes.len() > MAX_IMAGE {
            return Err(Error::TooLarge);
        }
        let (digest, json) = bytes
            .strip_prefix(MAGIC)
            .and_then(|payload| payload.split_at_checked(32))
            .ok_or(Error::Corrupt)?;
        if Sha256::digest(json)[..] != *digest {
            return Err(Error::Corrupt);
        }
        let journal: Self = serde_json::from_slice(json).map_err(|_| Error::Corrupt)?;
        if journal.scope != *scope {
            return Err(Error::Corrupt);
        }
        Ok(journal)
    }

    pub fn image(&self) -> Result<Vec<u8>, Error> {
        let mut bytes = vec![0; MAGIC.len() + 32];
        serde_json::to_writer(&mut bytes, self).map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_IMAGE {
            return Err(Error::TooLarge);
        }
        let (header, json) = bytes.split_at_mut(MAGIC.len() + 32);
        header[..MAGIC.len()].copy_from_slice(MAGIC);
        header[MAGIC.len()..].copy_from_slice(&Sha256::digest(json));
        Ok(bytes)
    }

    /// Apply inside a host transaction. Both success and conflict are durable
    /// outcomes; a retry returns the original outcome even if the head moved.
    pub fn apply(&mut self, access: Access<'_>, mut op: Operation) -> Result<Receipt, Error> {
        let redacted = op.prepare(&self.scope, access)?;
        let entry = if let Some(previous) = self
            .entries
            .iter()
            .find(|e| e.operation.operation_id == op.operation_id)
        {
            // Compare only the payload both authorizations allow us to observe.
            let mut original = previous.operation.clone();
            if previous.redacted {
                op.redact()?;
            }
            if redacted {
                original.redact()?;
            }
            // Preserve bit-level distinctions such as -0.0 in PDF coordinates.
            if serde_json::to_vec(&original).map_err(|_| Error::Corrupt)?
                != serde_json::to_vec(&op).map_err(|_| Error::Invalid)?
            {
                return Err(Error::ReusedOperationId);
            }
            previous
        } else {
            let head = self.entries.iter().rev().find_map(|e| match e.outcome {
                Outcome::Saved { version } if e.operation.note_id == op.note_id => {
                    Some((version, e.operation.change == Change::Delete))
                }
                _ => None,
            });
            let outcome = op.outcome(head)?;
            self.entries.push(Entry {
                operation: op,
                outcome,
                redacted,
            });
            self.entries.last().unwrap()
        };
        Ok(self.receipt_for(entry))
    }

    fn receipt_for(&self, entry: &Entry) -> Receipt {
        Receipt {
            scope: self.scope.clone(),
            operation_id: entry.operation.operation_id.clone(),
            note_id: entry.operation.note_id.clone(),
            expected_version: entry.operation.expected_version,
            outcome: entry.outcome,
        }
    }

    /// Reconcile a committed operation without reissuing a write or returning
    /// user input. A missing receipt is not permission to retry.
    pub fn receipt(
        &self,
        access: Access<'_>,
        operation_id: &str,
    ) -> Result<Option<Receipt>, Error> {
        access.check(Permission::Read)?;
        Ok(self
            .entries
            .iter()
            .find(|entry| entry.operation.operation_id == operation_id)
            .map(|entry| self.receipt_for(entry)))
    }

    /// Ordered history includes deleted versions and unsuccessful drafts.
    /// Only Saved entries advance a note's current version.
    pub fn history(&self, access: Access<'_>) -> Result<Vec<Entry>, Error> {
        let copy = access.check(Permission::Read)?;
        let mut history = self.entries.clone();
        if !copy {
            for entry in &mut history {
                entry.operation.redact()?;
                entry.redacted = true;
            }
        }
        Ok(history)
    }
}
