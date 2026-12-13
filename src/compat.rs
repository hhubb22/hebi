//! Per-open parsing policy and bounded, content-free diagnostics.
//! Use a fresh collector for each source. It remains readable after failure.

use crate::source::ReadError;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Strict,
    #[default]
    Compatible,
}

#[derive(Clone, Copy, Default)]
pub struct Options<'a> {
    pub mode: Mode,
    pub diagnostics: Option<&'a Diagnostics>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Probe,
    Member,
    LoadRoot,
    Navigation,
    Chapter,
    Page,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Stylesheet,
    Image,
    Font,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    Source,
    Container,
    ZipMember {
        offset: u64,
        method: u16,
        flags: u16,
    },
    Package,
    Navigation,
    Spine(usize),
    ReadingOrder(usize),
    /// Zero-based entry in the chapter's ordered missing-resource map.
    Asset {
        spine: usize,
        index: usize,
        kind: AssetKind,
    },
    PdfHeader,
    PdfTrailer,
    PdfXref,
    Catalog,
    Page(usize),
    PdfObject(u32, u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Recovered,
    Degraded,
    Rejected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Version,
    VersionPadding,
    DeflateFlags,
    StoredFlags,
    TrailingNul,
    EarlyStartxref,
    RevisionConflict,
    UnsupportedFeature,
    MediaType,
    NoTextAnchor,
    MissingMember,
    MissingManifestItem,
    BadEncoding,
    InvalidStructure,
    InvalidPath,
    Integrity,
    Cycle,
    Bounds,
    Limit,
    Access,
    Cancelled,
    Stale,
    Read,
}

impl Cause {
    /// Stable host categories are independent of parser error names.
    pub fn code(self) -> &'static str {
        match self {
            Self::Version => "unsupported_version",
            Self::VersionPadding => "epub_version_padding",
            Self::DeflateFlags => "epub_deflate_flags",
            Self::StoredFlags => "epub_stored_flags",
            Self::TrailingNul => "pdf_trailing_nul",
            Self::EarlyStartxref => "pdf_early_startxref",
            Self::UnsupportedFeature | Self::MediaType | Self::NoTextAnchor => {
                "unsupported_feature"
            }
            Self::MissingMember | Self::MissingManifestItem => "missing_resource",
            Self::BadEncoding
            | Self::RevisionConflict
            | Self::InvalidStructure
            | Self::InvalidPath
            | Self::Cycle
            | Self::Bounds => "invalid_document",
            Self::Integrity => "integrity_failure",
            Self::Limit => "limit_exceeded",
            Self::Access => "access_denied",
            Self::Cancelled => "cancelled",
            Self::Stale => "stale_source",
            Self::Read => "read_failure",
        }
    }
}

impl From<&ReadError> for Cause {
    fn from(error: &ReadError) -> Self {
        match error {
            ReadError::Cancelled => Self::Cancelled,
            ReadError::SourceChanged | ReadError::Unpinned => Self::Stale,
            ReadError::TooLarge => Self::Limit,
            ReadError::OutOfBounds => Self::Bounds,
            ReadError::Io(_) | ReadError::InvalidResponse | ReadError::ShortRead => Self::Read,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub stage: Stage,
    pub location: Location,
    pub cause: Cause,
    pub outcome: Outcome,
}

/// Only fixed-size fields and static codes can enter the log. On overflow
/// retain the first observations and make room for the latest rejection.
#[derive(Default, Debug, Serialize)]
pub struct Diagnostics {
    entries: RefCell<Vec<Diagnostic>>,
    truncated: Cell<bool>,
}

impl Diagnostics {
    pub const LIMIT: usize = 32;

    pub fn entries(&self) -> Vec<Diagnostic> {
        self.entries.borrow().clone()
    }

    pub fn truncated(&self) -> bool {
        self.truncated.get()
    }

    pub fn record(&self, stage: Stage, location: Location, cause: Cause, outcome: Outcome) {
        let mut entries = self.entries.borrow_mut();
        if entries.len() == Self::LIMIT {
            self.truncated.set(true);
            if outcome != Outcome::Rejected {
                return;
            }
            entries.pop();
        }
        entries.push(Diagnostic {
            code: cause.code(),
            severity: match outcome {
                Outcome::Recovered | Outcome::Degraded => Severity::Warning,
                Outcome::Rejected => Severity::Error,
            },
            stage,
            location,
            cause,
            outcome,
        });
    }
}

impl Options<'_> {
    pub(crate) fn reject(self, stage: Stage, location: Location, cause: impl Into<Cause>) {
        if let Some(log) = self.diagnostics {
            log.record(stage, location, cause.into(), Outcome::Rejected);
        }
    }
}
