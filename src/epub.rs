//! Range-based access to an EPUB OCF container. Paths are case-sensitive
//! UTF-8 member names, never URLs or native filesystem paths.

use crate::compat::{Cause, Location, Mode, Options, Outcome, Stage};
use crate::source::{ByteSource, Cancellation, ReadError, checked_range};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus, inflate::stream::InflateState};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::OnceLock;

pub mod cfi;
pub mod chapter;
mod directory;
pub mod lines;
pub mod pages;
pub mod publication;
mod text;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Source(ReadError),
    InvalidZip,
    Unsupported,
    UnsupportedVersion,
    UnsupportedFlags {
        offset: u64,
        method: u16,
        flags: u16,
    },
    VersionPadding,
    UnsupportedEncryption,
    InvalidPath,
    DuplicatePath,
    InvalidContainer,
    InvalidPublication,
    BadEncoding,
    MissingMember,
    LimitExceeded,
    CorruptMember,
}

impl From<&Error> for Cause {
    fn from(error: &Error) -> Self {
        match error {
            Error::Source(e) => e.into(),
            Error::InvalidZip | Error::InvalidContainer | Error::InvalidPublication => {
                Self::InvalidStructure
            }
            Error::BadEncoding => Self::BadEncoding,
            Error::UnsupportedVersion => Self::Version,
            Error::UnsupportedFlags { method: 0, .. } => Self::StoredFlags,
            Error::UnsupportedFlags { .. } => Self::DeflateFlags,
            Error::VersionPadding => Self::VersionPadding,
            Error::Unsupported | Error::UnsupportedEncryption => Self::UnsupportedFeature,
            Error::DuplicatePath | Error::InvalidPath => Self::InvalidPath,
            Error::MissingMember => Self::MissingMember,
            Error::LimitExceeded => Self::Limit,
            Error::CorruptMember => Self::Integrity,
        }
    }
}

impl From<ReadError> for Error {
    fn from(value: ReadError) -> Self {
        Self::Source(value)
    }
}

type Result<T> = std::result::Result<T, Error>;

/// Opening bounds the central directory. Member limits apply independently
/// to each read, including reads performed during opening.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub directory_bytes: u64,
    pub entries: u64,
    pub compressed_bytes: u64,
    pub output_bytes: u64,
    pub expansion_ratio: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            directory_bytes: 16 << 20,
            entries: 100_000,
            compressed_bytes: 64 << 20,
            output_bytes: 64 << 20,
            expansion_ratio: 256,
        }
    }
}

struct Member {
    offset: u64,
    end: u64,
    flags: u16,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    wide: bool,
    recovery: Option<Cause>,
    verified_payload: OnceLock<Range<u64>>,
}

pub struct Container<'a> {
    pub(crate) options: Options<'a>,
    source: &'a dyn ByteSource,
    limits: Limits,
    members: BTreeMap<String, Member>,
}

impl<'a> Container<'a> {
    /// Inspect the directory and check OCF identity. Other local headers,
    /// payloads and descriptors are verified lazily to avoid fetching the book.
    pub fn open(source: &'a dyn ByteSource, limits: Limits, cancel: &Cancellation) -> Result<Self> {
        Self::open_with_options(source, limits, cancel, Options::default())
    }

    pub fn open_with_options(
        source: &'a dyn ByteSource,
        limits: Limits,
        cancel: &Cancellation,
        options: Options<'a>,
    ) -> Result<Self> {
        Self::read_directory(source, limits, cancel, options).inspect_err(|e| {
            let location = match *e {
                Error::UnsupportedFlags {
                    offset,
                    method,
                    flags,
                } => Location::ZipMember {
                    offset,
                    method,
                    flags,
                },
                _ => Location::Container,
            };
            options.reject(Stage::Probe, location, e);
        })
    }

    fn read_directory(
        source: &'a dyn ByteSource,
        limits: Limits,
        cancel: &Cancellation,
        options: Options<'a>,
    ) -> Result<Self> {
        let members = directory::read(source, limits, cancel, options.mode)?;
        let book = Self {
            options,
            source,
            limits,
            members,
        };
        if !book.members.contains_key("META-INF/container.xml")
            || !matches!(
                book.members.get("mimetype"),
                Some(Member {
                    offset: 0,
                    method: 0,
                    size: 20,
                    ..
                })
            )
        {
            return Err(Error::InvalidContainer);
        }
        book.read("mimetype", cancel)?;
        Ok(book)
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.members.keys().map(String::as_str)
    }

    pub fn read(&self, path: &str, cancel: &Cancellation) -> Result<Vec<u8>> {
        cancel.check()?;
        let entry = self.members.get(path).ok_or(Error::MissingMember)?;
        let limits = self.limits;
        if entry.size > limits.output_bytes
            || entry.compressed > limits.compressed_bytes
            || entry.size > entry.compressed.saturating_mul(limits.expansion_ratio)
        {
            return Err(Error::LimitExceeded);
        }
        let (range, packed) = if let Some(range) = entry.verified_payload.get() {
            (range.clone(), self.source.read(range.clone(), cancel)?)
        } else {
            directory::read_member(self.source, path, entry, cancel)?
        };
        let data = if entry.method == 0 {
            packed
        } else {
            inflate(&packed, entry.size, cancel)?
        };
        if data.len() as u64 != entry.size || crc32fast::hash(&data) != entry.crc {
            return Err(Error::CorruptMember);
        }
        if path == "mimetype" && data != b"application/epub+zip" {
            return Err(Error::InvalidContainer);
        }
        cancel.check()?;
        // A directory entry is only a candidate until its complete payload passes.
        if entry.verified_payload.set(range).is_ok()
            && let Some(cause) = entry.recovery
            && let Some(log) = self.options.diagnostics
        {
            log.record(
                Stage::Member,
                Location::ZipMember {
                    offset: entry.offset,
                    method: entry.method,
                    flags: entry.flags,
                },
                cause,
                Outcome::Recovered,
            );
        }
        Ok(data)
    }
}

fn inflate(data: &[u8], size: u64, cancel: &Cancellation) -> Result<Vec<u8>> {
    let mut state = InflateState::new_boxed(DataFormat::Raw);
    let mut output = Vec::new();
    let mut chunk = [0; 8192];
    let mut total_in = 0;
    let mut total_out = 0u64;
    loop {
        cancel.check()?;
        let result = miniz_oxide::inflate::stream::inflate(
            &mut state,
            &data[total_in..],
            &mut chunk,
            MZFlush::None,
        );
        let done = match result.status {
            Ok(MZStatus::Ok) | Err(MZError::Buf) => false,
            Ok(MZStatus::StreamEnd) => true,
            Ok(MZStatus::NeedDict) | Err(_) => return Err(Error::CorruptMember),
        };
        total_in += result.bytes_consumed;
        total_out += result.bytes_written as u64;
        if total_out > size {
            return Err(Error::LimitExceeded);
        }
        let count = result.bytes_written;
        output
            .try_reserve(count)
            .map_err(|_| Error::LimitExceeded)?;
        output.extend_from_slice(&chunk[..count]);
        if done {
            if total_in != data.len() {
                return Err(Error::CorruptMember);
            }
            return Ok(output);
        }
        if count == 0 && result.bytes_consumed == 0 {
            return Err(Error::CorruptMember);
        }
    }
}

pub(crate) fn is_valid_relative_path(path: &str) -> bool {
    !path.contains('\\') && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
}

#[cfg(test)]
mod tests {
    use super::is_valid_relative_path;

    #[test]
    fn validates_relative_epub_paths() {
        for valid in [
            "content.opf",
            "EPUB/content_001.xhtml",
            "first%20.opf",
            "a/.hidden/file..xhtml",
        ] {
            assert!(is_valid_relative_path(valid), "{valid}");
        }

        for invalid in [
            "",
            "\\",
            "a\\b.opf",
            "/",
            "/a.opf",
            "a/",
            "a//b.opf",
            ".",
            "./a.opf",
            "a/.",
            "a/./b.opf",
            "..",
            "../a.opf",
            "a/..",
            "a/../b.opf",
        ] {
            assert!(!is_valid_relative_path(invalid), "{invalid}");
        }
    }
}
