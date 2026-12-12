use super::checked_range;
use std::{
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    OutOfBounds,
    Cancelled,
    ShortRead,
    SourceChanged,
    InvalidResponse,
    Unpinned,
    TooLarge,
    Io(std::io::ErrorKind),
}

impl From<std::io::Error> for ReadError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// A one-way signal. A host can share it across threads via Arc.
#[derive(Default)]
pub struct Cancellation(AtomicBool);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn check(&self) -> Result<(), ReadError> {
        if self.0.load(Ordering::Relaxed) {
            Err(ReadError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// A fixed snapshot. Run blocking reads on the host executor.
pub trait ByteSource {
    fn size(&self) -> u64;
    fn read(&self, range: Range<u64>, cancel: &Cancellation) -> Result<Vec<u8>, ReadError>;
}

fn validate(size: u64, range: &Range<u64>, cancel: &Cancellation) -> Result<usize, ReadError> {
    cancel.check()?;
    let len = range
        .end
        .checked_sub(range.start)
        .ok_or(ReadError::OutOfBounds)?;
    checked_range(size, range.start, len).ok_or(ReadError::OutOfBounds)?;
    isize::try_from(len)
        .map(|n| n as usize)
        .map_err(|_| ReadError::TooLarge)
}

pub struct MemorySource(Vec<u8>);

impl MemorySource {
    pub fn new(data: Vec<u8>) -> Self {
        Self(data)
    }

    /// Take a bounded private copy. The host must keep the input stable during
    /// capture (e.g. a read lease on Unix). Windows also denies concurrent writes.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_file(
        path: impl AsRef<std::path::Path>,
        limit: u64,
        cancel: &Cancellation,
    ) -> Result<Self, ReadError> {
        use std::io::Read;
        cancel.check()?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1); // FILE_SHARE_READ
        }
        let mut file = options.open(path)?;
        let size = file.metadata()?.len();
        if size > limit {
            return Err(ReadError::TooLarge);
        }
        let mut data = Vec::new();
        data.try_reserve_exact(usize::try_from(size).map_err(|_| ReadError::TooLarge)?)
            .map_err(|_| ReadError::TooLarge)?;
        let mut chunk = [0; 16384];
        loop {
            cancel.check()?;
            let count = match file.read(&mut chunk) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if count == 0 {
                break;
            }
            if data.len() as u64 + count as u64 > size {
                return Err(ReadError::SourceChanged);
            }

            data.extend_from_slice(&chunk[..count]);
        }
        cancel.check()?;
        if data.len() as u64 != size {
            return Err(ReadError::ShortRead);
        }
        Ok(Self(data))
    }
}

impl ByteSource for MemorySource {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }
    fn read(&self, range: Range<u64>, cancel: &Cancellation) -> Result<Vec<u8>, ReadError> {
        let len = validate(self.size(), &range, cancel)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len)
            .map_err(|_| ReadError::TooLarge)?;
        data.extend_from_slice(&self.0[range.start as usize..range.end as usize]);
        cancel.check()?;
        Ok(data)
    }
}

/// The resource identity and strong storage version are supplied by the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub resource: String,
    pub version: String,
    pub size: u64,
}

pub struct Response {
    pub snapshot: Snapshot,
    pub range: Range<u64>,
    pub bytes: Vec<u8>,
}

/// Fetch one conditional range. Return SourceChanged for a failed condition
/// and InvalidResponse for a full-body fallback or missing range metadata.
pub trait RangeFetcher {
    fn fetch(
        &self,
        expected: &Snapshot,
        range: Range<u64>,
        cancel: &Cancellation,
    ) -> Result<Response, ReadError>;
}

pub struct RemoteSource<F> {
    snapshot: Snapshot,
    fetcher: F,
}

impl<F: RangeFetcher> RemoteSource<F> {
    pub fn new(snapshot: Snapshot, fetcher: F) -> Result<Self, ReadError> {
        let version = snapshot.version.trim();
        if snapshot.resource.trim().is_empty()
            || version.is_empty()
            || version.starts_with("W/")
            || version == "*"
        {
            return Err(ReadError::Unpinned);
        }
        Ok(Self { snapshot, fetcher })
    }
}

impl<F: RangeFetcher> ByteSource for RemoteSource<F> {
    fn size(&self) -> u64 {
        self.snapshot.size
    }
    fn read(&self, range: Range<u64>, cancel: &Cancellation) -> Result<Vec<u8>, ReadError> {
        let len = validate(self.size(), &range, cancel)?;
        if len == 0 {
            return Ok(Vec::new());
        }
        let response = self.fetcher.fetch(&self.snapshot, range.clone(), cancel)?;
        cancel.check()?;
        if response.snapshot != self.snapshot {
            return Err(ReadError::SourceChanged);
        }
        if response.range != range || response.bytes.len() > len {
            return Err(ReadError::InvalidResponse);
        }
        if response.bytes.len() < len {
            return Err(ReadError::ShortRead);
        }
        Ok(response.bytes)
    }
}
