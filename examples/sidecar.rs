//! Storage contract probe for FileStore and browser WASM. The fixed provider
//! stands in for the trusted host; never accept grants from book content.
use hebi::{
    access::{AccessError, Grant, Operation as Permission, Policy, Provider, Reply},
    session::{Event, InstanceId, Outcome, Session},
    sidecar::{Access, Error, Operation, Scope},
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Request {
    scope: Scope,
    operation: Option<Operation>,
    receipt: Option<String>,
    read_only: bool,
}

struct Fixture(Vec<Permission>);

impl Provider for Fixture {
    fn authorize(&mut self, _: InstanceId, _: u64) -> Result<Grant, AccessError> {
        Ok(Grant {
            domain: 1,
            expires_at: 10,
            permissions: self.0.clone(),
            ocr_regions: vec![],
        })
    }
}

fn execute(
    input: &[u8],
    transaction: impl FnOnce(Request, Access<'_>) -> Result<Value, Error>,
) -> Result<Value, Error> {
    let request: Request = serde_json::from_slice(input).map_err(|_| Error::Invalid)?;
    if request.operation.is_some() && request.receipt.is_some() {
        return Err(Error::Invalid);
    }
    let mut session = Session::default();
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    let _ = session.step(Event::Complete(probe.id, Outcome::Protected));
    let unlock = session.step(Event::Unlock).effect.unwrap();
    let mut permissions = vec![Permission::Read];
    if !request.read_only {
        permissions.push(Permission::Annotate);
    }
    let policy = Policy {
        build: permissions.clone(),
        host: permissions.clone(),
        publication: permissions.clone(),
        user: permissions.clone(),
    };
    let (load, lease) = Reply::request(unlock, &mut Fixture(permissions))
        .unwrap()
        .complete(1, policy, |event| Ok::<_, ()>(session.step(event)))
        .unwrap();
    let _ = session.step(Event::Complete(load.effect.unwrap().id, Outcome::RootReady));
    let lease = lease.unwrap();
    let access = Access::Protected {
        lease: &lease,
        session: &session,
        now: &|| 2,
        encrypted_storage: false,
    };
    transaction(request, access)
}

fn response(result: Result<Value, Error>) -> Vec<u8> {
    serde_json::to_vec(&result.map_err(|error| format!("{error:?}"))).unwrap()
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    use hebi::sidecar::FileStore;
    use std::io::{Read, Write};
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    let result = execute(&input, |request, access| {
        let store = FileStore::open(std::env::args_os().nth(1).unwrap(), request.scope)?;
        if let Some(id) = request.receipt {
            return Ok(serde_json::json!(store.receipt(access, &id)?));
        }
        Ok(match request.operation {
            Some(op) => serde_json::json!(store.commit(access, op)?),
            None => serde_json::json!(store.history(access)?),
        })
    });
    std::io::stdout().write_all(&response(result)).unwrap();
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::*;
    use hebi::sidecar::{Journal, MAX_IMAGE};
    use std::cell::RefCell;

    thread_local! {
        static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    // SAFETY: Unique module exports; only module-owned allocations are used.
    // The JS adapter writes request + image, then reads reply + optional image.
    #[unsafe(no_mangle)]
    pub extern "C" fn hebi_buffer(size: usize) -> *mut u8 {
        BUFFER.with_borrow_mut(|bytes| {
            if size > MAX_IMAGE * 2 {
                return std::ptr::null_mut();
            }
            bytes.resize(size, 0);
            bytes.as_mut_ptr()
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn hebi_apply(request_len: usize) -> usize {
        BUFFER.with_borrow_mut(|bytes| {
            let Some((input, image)) = bytes.split_at_checked(request_len) else {
                return 0;
            };
            let mut next = Vec::new();
            let result = execute(input, |request, access| {
                let mut journal = if image.is_empty() {
                    Journal::new(request.scope)?
                } else {
                    Journal::from_image(&request.scope, image)?
                };
                if let Some(id) = request.receipt {
                    return Ok(serde_json::json!(journal.receipt(access, &id)?));
                }
                let Some(op) = request.operation else {
                    return Ok(serde_json::json!(journal.history(access)?));
                };
                let receipt = journal.apply(access, op)?;
                next = journal.image()?;
                Ok(serde_json::json!(receipt))
            });
            let reply = response(result);
            bytes.clear();
            bytes.extend_from_slice(&reply.len().to_le_bytes());
            bytes.extend_from_slice(&reply);
            bytes.extend_from_slice(&next);
            bytes.len()
        })
    }
}
