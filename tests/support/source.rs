#![allow(dead_code)]

use hebi::source::{ByteSource, Cancellation, MemorySource, ReadError};
use std::{io::ErrorKind, ops::Range, sync::Mutex};

#[derive(Default)]
struct State {
    reads: usize,
    bytes: usize,
    ranges: Vec<Range<u64>>,
    fail_on_read: Option<usize>,
}

/// Shared `ByteSource` wrapper for integration tests that counts reads,
/// records requested byte ranges, totals returned bytes, and optionally
/// injects a permission-denied I/O error on a 1-based read index.
pub struct CountingSource {
    inner: MemorySource,
    state: Mutex<State>,
}

impl CountingSource {
    pub fn new(inner: MemorySource) -> Self {
        Self {
            inner,
            state: Mutex::new(State::default()),
        }
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self::new(MemorySource::new(bytes))
    }

    pub fn inner(&self) -> &MemorySource {
        &self.inner
    }

    pub fn reads(&self) -> usize {
        self.state.lock().unwrap().reads
    }

    pub fn bytes(&self) -> usize {
        self.state.lock().unwrap().bytes
    }

    pub fn ranges(&self) -> Vec<Range<u64>> {
        self.state.lock().unwrap().ranges.clone()
    }

    pub fn take_ranges(&self) -> Vec<Range<u64>> {
        std::mem::take(&mut self.state.lock().unwrap().ranges)
    }

    pub fn reset(&self) {
        let mut state = self.state.lock().unwrap();
        state.reads = 0;
        state.bytes = 0;
        state.ranges.clear();
    }

    pub fn fail_on_read(&self, index: Option<usize>) {
        self.state.lock().unwrap().fail_on_read = index;
    }
}

impl ByteSource for CountingSource {
    fn size(&self) -> u64 {
        self.inner.size()
    }

    fn read(&self, range: Range<u64>, cancel: &Cancellation) -> Result<Vec<u8>, ReadError> {
        {
            let mut state = self.state.lock().unwrap();
            state.reads += 1;
            state.ranges.push(range.clone());
            if state.fail_on_read == Some(state.reads) {
                return Err(ReadError::Io(ErrorKind::PermissionDenied));
            }
        }
        let out = self.inner.read(range, cancel)?;
        self.state.lock().unwrap().bytes += out.len();
        Ok(out)
    }
}
