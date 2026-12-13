//! Range-based access to an EPUB OCF container. Paths are case-sensitive
//! UTF-8 member names, never URLs or native filesystem paths.

use crate::source::{ByteSource, Cancellation, ReadError, checked_range};
use flate2::{Decompress, FlushDecompress, Status};
use std::collections::BTreeMap;

pub mod cfi;
pub mod chapter;
mod directory;
pub mod lines;
pub mod pages;
pub mod publication;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Source(ReadError),
    InvalidZip,
    Unsupported,
    UnsupportedEncryption,
    InvalidPath,
    DuplicatePath,
    InvalidContainer,
    InvalidPublication,
    MissingMember,
    LimitExceeded,
    CorruptMember,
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
}

pub struct Container<'a> {
    source: &'a dyn ByteSource,
    limits: Limits,
    members: BTreeMap<String, Member>,
}

impl<'a> Container<'a> {
    /// Inspect the directory and check OCF identity. Other local headers,
    /// payloads and descriptors are verified lazily to avoid fetching the book.
    pub fn open(source: &'a dyn ByteSource, limits: Limits, cancel: &Cancellation) -> Result<Self> {
        let members = directory::read(source, limits, cancel)?;
        let book = Self {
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
            || book.read("mimetype", cancel)? != b"application/epub+zip"
        {
            return Err(Error::InvalidContainer);
        }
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
        let range = directory::payload(self.source, path, entry, cancel)?;
        let packed = self.source.read(range, cancel)?;
        let data = if entry.method == 0 {
            packed
        } else {
            inflate(&packed, entry.size, cancel)?
        };
        if data.len() as u64 != entry.size || crc32fast::hash(&data) != entry.crc {
            return Err(Error::CorruptMember);
        }
        cancel.check()?;
        Ok(data)
    }
}

fn inflate(data: &[u8], size: u64, cancel: &Cancellation) -> Result<Vec<u8>> {
    let mut decoder = Decompress::new(false);
    let mut output = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        cancel.check()?;
        let (start, before) = (decoder.total_in() as usize, decoder.total_out());
        let status = decoder
            .decompress(&data[start..], &mut chunk, FlushDecompress::None)
            .map_err(|_| Error::CorruptMember)?;
        if decoder.total_out() > size {
            return Err(Error::LimitExceeded);
        }
        let count = (decoder.total_out() - before) as usize;
        output
            .try_reserve(count)
            .map_err(|_| Error::LimitExceeded)?;
        output.extend_from_slice(&chunk[..count]);
        if status == Status::StreamEnd {
            if decoder.total_in() != data.len() as u64 {
                return Err(Error::CorruptMember);
            }
            return Ok(output);
        }
        if count == 0 && decoder.total_in() as usize == start {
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
