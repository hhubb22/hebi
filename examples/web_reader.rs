//! One local file per dedicated worker. The pinned task keeps the
//! borrowed format roots alive between synchronous IndexedDB callbacks.
#[path = "web/reading.rs"]
mod reading;

use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    future::poll_fn,
    pin::Pin,
    task::{Context, Poll, Waker},
};
use zeroize::Zeroize;

type Task = Pin<Box<dyn Future<Output = Result<(), String>>>>;
type Request = (reading::Command, Vec<u8>);
thread_local! {
    static TASK: RefCell<Option<Task>> = const { RefCell::new(None) };
    static NEXT: Cell<Option<Request>> = const { Cell::new(None) };
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn reply(body: Value, payload: &[u8]) {
    BUFFER.with_borrow_mut(|out| {
        out.clear();
        out.extend_from_slice(&[0; 4]);
        serde_json::to_writer(&mut *out, &body).unwrap();
        let len = (out.len() - 4) as u32;
        out[..4].copy_from_slice(&len.to_le_bytes());
        out.extend_from_slice(payload);
    });
}

async fn receive(body: Value, payload: Vec<u8>) -> Request {
    reply(body, &payload);
    drop(payload);
    poll_fn(|_| NEXT.take().map_or(Poll::Pending, Poll::Ready)).await
}

// SAFETY: The dedicated worker copies into this module's own buffer before
// each call. It never retains a view across allocations or calls.
#[unsafe(no_mangle)]
pub extern "C" fn hebi_buffer(size: usize) -> *mut u8 {
    BUFFER.with_borrow_mut(|buf| {
        if size > 64 << 20 {
            return std::ptr::null_mut();
        }
        buf.resize(size, 0);
        buf.as_mut_ptr()
    })
}

// SAFETY: Unique module export. Only lengths, never host pointers, enter Rust.
#[unsafe(no_mangle)]
pub extern "C" fn hebi_apply(header: usize) -> usize {
    let request = BUFFER.with_borrow_mut(|buf| {
        let (head, tail) = buf.split_at_mut_checked(header)?;
        let command = serde_json::from_slice(head).ok()?;
        let bytes = tail.to_vec();
        if matches!(command, reading::Command::Unlock { .. }) {
            tail.zeroize();
        }
        Some((command, bytes))
    });
    let Some((command, bytes)) = request else {
        return 0;
    };
    TASK.with_borrow_mut(|task| {
        match command {
            reading::Command::Open { name, mode } => {
                *task = Some(Box::pin(reading::run(name, bytes, mode)))
            }
            reading::Command::OpenProtected => *task = Some(Box::pin(reading::protected(bytes))),
            _ => NEXT.set(Some((command, bytes))),
        }
        // Each call consumes one message and yields at the next receive.
        let Some(running) = task else { return 0 };
        if let Poll::Ready(result) = running
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            *task = None;
            if let Err(error) = result {
                reply(json!({"error":error}), &[]);
            }
        }
        BUFFER.with_borrow(Vec::len)
    })
}

fn main() {}
