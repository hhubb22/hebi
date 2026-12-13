//! Access contracts for protected sessions. Hosts serialize revocations and
//! sink calls on the same queue and provide monotonic ticks for all deadlines.
//! Use the actual session effect, never a publication-supplied resource ID.

use std::collections::HashSet;

use crate::session::{Effect, Event, Failure, InstanceId, Outcome, Output, Session, Stage, State};

mod ocr;
pub use ocr::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Read,
    Copy,
    Index,
    Ocr,
    Script,
    Annotate,
    Export,
    ModifyOriginal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessError {
    Locked,
    Denied,
    Expired,
    Revoked,
    UnsupportedScheme,
    Corrupt,
    Stale,
    MissingBuildSupport,
    MissingHostSupport,
    PublicationRestriction,
    DisabledByUser,
    UnverifiedIsolation,
    InvalidRegion,
    OverBudget,
}

/// Each layer can only narrow the provider's permission set.
/// Explicit user opt-in is required for scripts, including on capable hosts.
#[derive(Default)]
pub struct Policy {
    pub build: Vec<Operation>,
    pub host: Vec<Operation>,
    pub publication: Vec<Operation>,
    pub user: Vec<Operation>,
}

impl Policy {
    fn check(&self, operation: Operation) -> Result<(), AccessError> {
        use AccessError::*;
        for (enabled, reason) in [
            (&self.user, DisabledByUser),
            (&self.build, MissingBuildSupport),
            (&self.host, MissingHostSupport),
            (&self.publication, PublicationRestriction),
        ] {
            if !enabled.contains(&operation) {
                return Err(reason);
            }
        }
        Ok(())
    }
}

/// An opaque authorization domain with no key material.
pub struct Grant {
    pub domain: u64,
    pub expires_at: u64,
    pub permissions: Vec<Operation>,
    pub ocr_regions: Vec<Region>,
}

pub trait Provider {
    /// Called outside the session's event loop. Credentials stay with the host.
    fn authorize(&mut self, instance: InstanceId, source: u64) -> Result<Grant, AccessError>;
}

/// A provider reply carried back to the session's serial queue.
pub struct Reply {
    request: Effect,
    result: Result<Grant, AccessError>,
}

impl Reply {
    pub fn request(request: Effect, provider: &mut dyn Provider) -> Result<Self, AccessError> {
        if request.stage != Stage::RequestGrant {
            return Err(AccessError::Locked);
        }
        Ok(Self {
            request,
            result: provider.authorize(request.id.instance, request.source),
        })
    }

    /// Dispatch exactly once. Late or duplicate replies cannot mint a lease.
    /// Forward the returned output even on denial. An outer error means the
    /// host dispatcher itself failed (e.g. insufficient budget for LoadRoot).
    pub fn complete<E>(
        self,
        now: u64,
        policy: Policy,
        dispatch: impl FnOnce(Event) -> Result<Output, E>,
    ) -> Result<(Output, Result<AccessLease, AccessError>), E> {
        let result = self.result.and_then(|grant| {
            if now >= grant.expires_at {
                return Err(AccessError::Expired);
            }
            if !grant.permissions.contains(&Operation::Read) {
                return Err(AccessError::Denied);
            }
            policy.check(Operation::Read)?;
            Ok(grant)
        });
        let outcome = match &result {
            Ok(_) => Outcome::Granted,
            Err(AccessError::UnsupportedScheme) => Outcome::Failed(Failure::Unsupported),
            Err(AccessError::Corrupt) => Outcome::Failed(Failure::Corrupt),
            Err(AccessError::OverBudget) => Outcome::Failed(Failure::OverBudget),
            Err(_) => Outcome::Failed(Failure::Denied),
        };
        let output = dispatch(Event::Complete(self.request.id, outcome))?;
        let lease = result.and_then(|grant| {
            let load = output.effect.ok_or(AccessError::Stale)?;
            if load.stage != Stage::LoadRoot
                || load.id.instance != self.request.id.instance
                || load.source != self.request.source
                || Some(load.generation) != self.request.generation.checked_add(1)
            {
                return Err(AccessError::Stale);
            }
            Ok(AccessLease {
                scope: Scope {
                    instance: load.id.instance,
                    generation: load.generation,
                    domain: grant.domain,
                },
                expires_at: grant.expires_at,
                permissions: grant.permissions,
                ocr_regions: grant.ocr_regions.into_iter().collect(),
                policy,
                revoked: false,
            })
        });
        Ok((output, lease))
    }
}

/// One instance binds a single immutable source snapshot.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub instance: InstanceId,
    pub generation: u64,
    pub domain: u64,
}

/// Bind a worker result to the scope captured at dispatch, before decoding.
/// The payload is only accessible through checked delivery.
pub struct Protected<T> {
    scope: Scope,
    value: T,
}

pub struct AccessLease {
    scope: Scope,
    expires_at: u64,
    permissions: Vec<Operation>,
    ocr_regions: HashSet<Region>,
    policy: Policy,
    revoked: bool,
}

impl AccessLease {
    /// The host schedules a timer at this tick, then calls revoke. A late
    /// timer cannot enable new operations because each use checks expiry.
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }

    /// Immediately block local use and enqueue the returned event to lock
    /// the session. The host must tear down surfaces and discard cached data.
    #[must_use]
    pub fn revoke(&mut self) -> Event {
        self.revoked = true;
        Event::Revoked {
            instance: self.scope.instance,
            generation: self.scope.generation,
        }
    }

    pub fn check(
        &self,
        session: &Session,
        now: u64,
        operation: Operation,
    ) -> Result<(), AccessError> {
        if self.revoked {
            return Err(AccessError::Revoked);
        }
        if now >= self.expires_at {
            return Err(AccessError::Expired);
        }
        if session.instance() != Some(self.scope.instance)
            || session.generation() != self.scope.generation
        {
            return Err(AccessError::Stale);
        }
        if !matches!(session.state(), State::Loading | State::Ready) {
            return Err(AccessError::Locked);
        }
        if !self.permissions.contains(&operation) {
            return Err(AccessError::Denied);
        }
        self.policy.check(operation)
    }

    pub fn decode<T>(
        &self,
        session: &Session,
        now: u64,
        worker: impl FnOnce() -> T,
    ) -> Result<Protected<T>, AccessError> {
        self.check(session, now, Operation::Read)?;
        Ok(Protected {
            scope: self.scope,
            value: worker(),
        })
    }

    fn validate<T>(
        &self,
        session: &Session,
        now: u64,
        item: &Protected<T>,
        operation: Operation,
    ) -> Result<(), AccessError> {
        if item.scope != self.scope {
            return Err(AccessError::Stale);
        }
        self.check(session, now, operation)?;
        if session.state() != State::Ready {
            return Err(AccessError::Locked);
        }
        Ok(())
    }

    /// Call at the actual commit point. Do not queue an unchecked commit.
    pub fn deliver<T>(
        &self,
        session: &Session,
        now: u64,
        item: &Protected<T>,
        destination: Destination,
        commit: impl FnOnce(&T),
    ) -> Result<(), AccessError> {
        let operation = match destination {
            Destination::Display => Operation::Read,
            Destination::Index => Operation::Index,
        };
        self.validate(session, now, item, operation)?;
        commit(&item.value);
        Ok(())
    }

    pub fn start_script(
        &self,
        session: &Session,
        now: u64,
        host: &mut dyn ScriptHost,
        resource: u64,
    ) -> Result<ScriptMode, AccessError> {
        self.check(session, now, Operation::Read)?;
        if session.state() != State::Ready {
            return Err(AccessError::Locked);
        }
        if let Err(reason) = self.check(session, now, Operation::Script) {
            return Ok(ScriptMode::Static(reason));
        }
        let isolation = host.isolation();
        if !(isolation.unique_origin && isolation.network_blocked && isolation.ephemeral_storage) {
            return Ok(ScriptMode::Static(AccessError::UnverifiedIsolation));
        }
        host.start(self.scope, resource)?;
        Ok(ScriptMode::Isolated)
    }
}

#[derive(Clone, Copy)]
pub enum Destination {
    Display,
    Index,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScriptMode {
    /// No executable content. The host may offer an authorized fallback.
    Static(AccessError),
    Isolated,
}

#[derive(Default)]
pub struct Isolation {
    pub unique_origin: bool,
    pub network_blocked: bool,
    pub ephemeral_storage: bool,
}

pub trait ScriptHost {
    /// Report verified isolation properties, not requested settings.
    fn isolation(&self) -> Isolation;
    /// Resolve only package resources bound to this scope.
    fn start(&mut self, scope: Scope, resource: u64) -> Result<(), AccessError>;
}
