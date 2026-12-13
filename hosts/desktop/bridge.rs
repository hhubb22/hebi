#![cfg(not(target_arch = "wasm32"))]

//! Synchronous UI-thread ABI. Each executor owns its source and all the
//! format roots borrowing it. No Rust references cross a thread or ABI.
mod reading;

use hebi::raster::Layout;
use reading::Command;
use std::{
    cell::RefCell,
    collections::HashMap,
    panic::catch_unwind,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
};

const VERSION: u32 = 2;
const LIMIT: usize = 32 << 20;

fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .expect("desktop IDs exhausted")
}

#[repr(C)]
#[derive(Default)]
pub struct Buffer {
    owner: u64,
    lease: u64,
    data: *const u8,
    length: usize,
    width: u32,
    height: u32,
    stride: u32,
}

struct Reply {
    bytes: Box<[u8]>,
    tile: Option<Layout>,
}

struct Executor {
    requests: Sender<(u64, Command)>,
    replies: Receiver<Option<Reply>>,
    thread: JoinHandle<bool>,
}

#[derive(Default)]
struct Registry {
    views: HashMap<u64, Executor>,
    leases: HashMap<u64, (u64, Box<[u8]>)>,
    bytes: usize,
}

impl Registry {
    fn call(&mut self, view: u64, frame: u64, command: Command) -> Option<Buffer> {
        // Reserve room for a complete reply before any mutating command.
        if self.bytes > LIMIT || self.leases.len() >= 256 {
            return None;
        }
        let (owner, reply) = match command {
            Command::Open { path, store } => {
                if view != 0 || frame != 0 {
                    return None;
                }
                let owner = fresh();
                let (requests, rx) = mpsc::channel();
                let (tx, replies) = mpsc::channel();
                let thread = thread::Builder::new()
                    .stack_size(8 << 20)
                    .spawn(move || reading::run(path, store, rx, tx).unwrap_or(false))
                    .ok()?;
                let reply = replies.recv().ok()??;
                self.views.insert(
                    owner,
                    Executor {
                        requests,
                        replies,
                        thread,
                    },
                );
                (owner, reply)
            }
            _ => {
                let executor = self.views.get(&view)?;
                executor.requests.send((frame, command)).ok()?;
                (view, executor.replies.recv().ok()??)
            }
        };
        let length = reply.bytes.len();
        if length == 0 || length > LIMIT {
            return None;
        }
        let mut buffer = Buffer {
            owner,
            lease: fresh(),
            data: reply.bytes.as_ptr(),
            length,
            ..Default::default()
        };
        if let Some(tile) = reply.tile {
            if tile.byte_len().ok()? != length {
                return None;
            }
            buffer.width = tile.width;
            buffer.height = tile.height;
            buffer.stride = tile.stride.try_into().ok()?;
        }
        self.bytes += length;
        self.leases.insert(buffer.lease, (owner, reply.bytes));
        Some(buffer)
    }
}

thread_local! {
    static HOST: RefCell<Registry> = RefCell::default();
}

fn guarded<T: Default>(f: impl FnOnce(&mut Registry) -> Option<T> + std::panic::UnwindSafe) -> T {
    catch_unwind(|| HOST.with(|host| f(&mut host.borrow_mut())))
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// # Safety
/// `data` must point to `length` readable bytes for the duration of the call.
/// Read the returned span only until its owner releases it on this thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hebi_call(
    version: u32,
    view: u64,
    frame: u64,
    data: *const u8,
    length: usize,
) -> Buffer {
    guarded(|host| {
        if version != VERSION || data.is_null() || !(1..=1 << 20).contains(&length) {
            return None;
        }
        // SAFETY: the caller pins the bounded command for this synchronous call.
        let bytes = unsafe { std::slice::from_raw_parts(data, length) };
        host.call(view, frame, serde_json::from_slice(bytes).ok()?)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hebi_close(view: u64) -> bool {
    guarded(|host| {
        let executor = host.views.remove(&view)?;
        drop(executor.requests);
        executor.thread.join().ok()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hebi_release(view: u64, lease: u64) -> bool {
    guarded(|host| {
        if host.leases.get(&lease)?.0 != view {
            return None;
        }
        host.bytes -= host.leases.remove(&lease)?.1.len();
        Some(true)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hebi_outstanding() -> usize {
    guarded(|host| Some(host.views.len() + host.leases.len()))
}

#[cfg(test)]
mod epub;
#[cfg(test)]
mod peak;
