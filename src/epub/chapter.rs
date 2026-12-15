//! One static chapter per view. Decode on the executor; recheck access on
//! the host's serial commit queue, including for every resource request.

use super::{
    Cancellation, Error as EpubError,
    publication::{
        Layout, OccurrenceId, Progression, Publication, Resource, Slot, Spread, Version, resolve,
    },
};
use crate::{
    access::{AccessError, AccessLease, Operation},
    compat::{AssetKind as Kind, Cause, Location, Outcome, Stage},
    session::{InstanceId, Session, State},
};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

mod bitmap;
mod css;
mod svg;
mod xhtml;

#[derive(Debug, PartialEq, Eq)]
pub enum Missing {
    Member,
    ManifestItem,
    MediaType(String),
    Encoding,
    ObfuscatedFont,
    Scripting,
    Viewport,
    FallbackCycle,
    FallbackDepth,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Epub(EpubError),
    Access(AccessError),
    StaleMount,
    Unavailable(Missing),
}

impl From<&Missing> for Cause {
    fn from(reason: &Missing) -> Self {
        match reason {
            Missing::Member => Self::MissingMember,
            Missing::ManifestItem => Self::MissingManifestItem,
            Missing::MediaType(_) => Self::MediaType,
            Missing::Encoding => Self::BadEncoding,
            Missing::FallbackCycle => Self::Cycle,
            Missing::FallbackDepth => Self::Limit,
            Missing::Scripting | Missing::Viewport | Missing::ObfuscatedFont => {
                Self::UnsupportedFeature
            }
        }
    }
}

impl From<EpubError> for Error {
    fn from(value: EpubError) -> Self {
        Self::Epub(value)
    }
}

type Result<T> = std::result::Result<T, Error>;

/// Supply the current tick at the point of delivery, not at dispatch.
#[derive(Clone, Copy)]
pub enum Access<'a> {
    Public(&'a Session),
    Licensed {
        session: &'a Session,
        lease: &'a AccessLease,
        now: u64,
    },
}

impl Access<'_> {
    pub(super) fn scope(self) -> Result<(InstanceId, u64)> {
        let session = match self {
            // A public open has never been unlocked by a provider.
            Self::Public(s) if s.generation() == 0 => s,
            Self::Public(_) => return Err(Error::Access(AccessError::Denied)),
            Self::Licensed {
                session,
                lease,
                now,
            } => {
                lease
                    .check(session, now, Operation::Read)
                    .map_err(Error::Access)?;
                session
            }
        };
        if session.state() != State::Ready {
            return Err(Error::Access(AccessError::Locked));
        }
        Ok((session.instance().unwrap(), session.generation()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MountId(u64);

#[derive(Debug, PartialEq, Eq)]
pub struct Link {
    pub occurrence: OccurrenceId,
    pub fragment: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SourceText {
    /// Child indices from the original html element, including whitespace,
    /// comments and nodes omitted from the static representation.
    pub path: Vec<u32>,
    pub text: String,
}

pub struct Asset {
    pub path: String,
    pub media_type: String,
    /// Sanitized UTF-8 for CSS, otherwise image or restored font bytes.
    pub bytes: Vec<u8>,
}

pub struct Chapter {
    pub occurrence: OccurrenceId,
    /// Resolved content member, which can differ from the spine's primary item.
    pub path: String,
    pub progression: Progression,
    pub layout: Layout,
    pub spread: Spread,
    pub slot: Option<Slot>,
    pub viewport: Option<(u32, u32)>,
    /// Parse as application/xhtml+xml, not as an HTML fragment.
    pub xhtml: String,
    pub texts: Vec<SourceText>,
    pub fragments: BTreeMap<String, Vec<u32>>,
    /// Indexed by data-hebi-link. No content-controlled navigation URLs.
    pub links: Vec<Link>,
    /// Keys are opaque, mount-local URLs, never package names.
    pub assets: BTreeMap<String, Asset>,
    /// Non-fatal failures keyed by the original requested member name.
    pub missing: BTreeMap<String, Missing>,
}

pub struct StaticView<'a> {
    publication: &'a Publication<'a, 'a>,
    scope: (InstanceId, u64),
    mounted: Option<(MountId, Chapter)>,
}

// Report losses before sanitization without changing the mounted XHTML or
// putting synthetic resource names into Chapter::missing.
#[derive(Default)]
pub(super) struct Omitted {
    pub css: bool,
    pub script: bool,
    pub image: bool,
    pub primary: Option<Missing>,
    media_alias: bool,
}

impl Publication<'_, '_> {
    /// The host must bind the same pinned source to this session and book.
    pub fn static_view(&self, access: Access<'_>) -> Result<StaticView<'_>> {
        Ok(StaticView {
            publication: self,
            scope: access.scope()?,
            mounted: None,
        })
    }

    pub(crate) fn prepare_chapter(
        &self,
        occurrence: OccurrenceId,
        cancel: &Cancellation,
    ) -> Result<(MountId, Chapter)> {
        self.prepare_static(occurrence, cancel, &mut Omitted::default())
    }

    pub(super) fn prepare_static(
        &self,
        occurrence: OccurrenceId,
        cancel: &Cancellation,
        omitted: &mut Omitted,
    ) -> Result<(MountId, Chapter)> {
        let result = self.build_chapter(occurrence, cancel, omitted);
        if let Some(log) = self.book.options.diagnostics {
            let spine = occurrence.0;
            match &result {
                Ok(_) => {
                    if omitted.media_alias {
                        log.record(
                            Stage::Chapter,
                            Location::Spine(spine),
                            Cause::MediaType,
                            Outcome::Recovered,
                        );
                    }
                    if let Some(reason) = &omitted.primary {
                        log.record(
                            Stage::Chapter,
                            Location::Spine(spine),
                            reason.into(),
                            Outcome::Degraded,
                        );
                    }
                }
                Err(error) => {
                    let cause = match error {
                        Error::Epub(e) => e.into(),
                        Error::Access(_) => Cause::Access,
                        Error::StaleMount => Cause::Stale,
                        Error::Unavailable(reason) => reason.into(),
                    };
                    log.record(
                        Stage::Chapter,
                        Location::Spine(spine),
                        cause,
                        Outcome::Rejected,
                    );
                }
            }
        }
        result
    }

    fn build_chapter(
        &self,
        occurrence: OccurrenceId,
        cancel: &Cancellation,
        omitted: &mut Omitted,
    ) -> Result<(MountId, Chapter)> {
        cancel.check().map_err(EpubError::from)?;
        let resource = self
            .resource(occurrence)
            .ok_or(EpubError::InvalidPublication)?;
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = MountId(
            NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |i| i.checked_add(1))
                .map_err(|_| EpubError::LimitExceeded)?,
        );
        let mut build = Build {
            publication: self,
            cancel,
            omitted,
            id,
            by_path: self
                .manifest()
                .values()
                .map(|r| (r.path.as_str(), r))
                .collect(),
            first: self.package.first_occurrences(),
            urls: BTreeMap::new(),
            assets: BTreeMap::new(),
            missing: BTreeMap::new(),
            remaining: 16 << 20,
        };
        let mut chapter = build.fallback(resource, true, |b, r| b.xhtml(occurrence, r))?;
        cancel.check().map_err(EpubError::from)?;
        for (index, (path, (kind, reason))) in build.missing.into_iter().enumerate() {
            if let Some(log) = self.book.options.diagnostics {
                log.record(
                    Stage::Chapter,
                    Location::Asset {
                        spine: occurrence.0,
                        index,
                        kind,
                    },
                    (&reason).into(),
                    Outcome::Degraded,
                );
            }
            chapter.missing.insert(path, reason);
        }
        Ok((id, chapter))
    }
}

impl StaticView<'_> {
    fn check(&self, access: Access<'_>) -> Result<()> {
        if access.scope()? != self.scope {
            return Err(Error::Access(AccessError::Stale));
        }
        Ok(())
    }

    /// Leaving the previous occurrence invalidates even URLs for shared assets.
    pub fn mount(
        &mut self,
        access: Access<'_>,
        occurrence: OccurrenceId,
        cancel: &Cancellation,
    ) -> Result<MountId> {
        self.check(access)?;
        self.unmount();
        let (id, chapter) = self.publication.prepare_chapter(occurrence, cancel)?;
        self.mounted = Some((id, chapter));
        Ok(id)
    }

    pub fn unmount(&mut self) {
        self.mounted = None;
    }

    pub fn chapter<'a>(&'a self, access: Access<'a>, id: MountId) -> Result<&'a Chapter> {
        self.check(access)?;
        self.mounted
            .as_ref()
            .filter(|(current, _)| id == *current)
            .map(|(_, chapter)| chapter)
            .ok_or(Error::StaleMount)
    }

    pub fn resource<'a>(&'a self, access: Access<'a>, id: MountId, url: &str) -> Result<&'a Asset> {
        self.chapter(access, id)?
            .assets
            .get(url)
            .ok_or(Error::StaleMount)
    }
}

struct Build<'a> {
    publication: &'a Publication<'a, 'a>,
    cancel: &'a Cancellation,
    omitted: &'a mut Omitted,
    id: MountId,
    by_path: BTreeMap<&'a str, &'a Resource>,
    first: BTreeMap<&'a str, OccurrenceId>,
    urls: BTreeMap<&'a str, String>,
    assets: BTreeMap<String, Asset>,
    missing: BTreeMap<String, (Kind, Missing)>,
    remaining: u64,
}

impl Kind {
    fn supports(self, mime: &str) -> bool {
        match self {
            Self::Stylesheet => mime == "text/css",
            Self::Image => matches!(
                mime,
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            ),
            Self::Font => matches!(
                mime,
                "font/ttf"
                    | "font/otf"
                    | "font/woff"
                    | "font/woff2"
                    | "application/vnd.ms-opentype"
                    | "application/font-sfnt"
                    | "application/font-woff"
            ),
        }
    }
}

// The manifest retains the original spelling. A mounted asset may advertise
// a canonical type only after the declared use and payload have been checked.
fn media_type<'a>(publication: &Publication<'_, '_>, declared: &'a str) -> &'a str {
    if publication.version() == Version::Epub2
        && publication.book.options.mode == crate::compat::Mode::Compatible
    {
        match declared {
            "application/x-font-ttf" | "application/x-font-truetype" => "font/ttf",
            "application/x-font-otf" => "font/otf",
            "image/jpg" => "image/jpeg",
            _ => declared,
        }
    } else {
        declared
    }
}

fn valid_alias(mime: &str, bytes: &[u8]) -> bool {
    if mime == "image/jpeg" {
        return bytes.ends_with(b"\xff\xd9")
            && bitmap::jpeg(bytes).is_some_and(|(w, h)| w != 0 && h != 0);
    }
    ttf_parser::Face::parse(bytes, 0).is_ok_and(|face| {
        let tables = face.tables();
        tables.cmap.is_some()
            && match mime {
                "font/ttf" => bytes.starts_with(b"\0\x01\0\0") && tables.glyf.is_some(),
                "font/otf" => bytes.starts_with(b"OTTO") && tables.cff.is_some(),
                _ => false,
            }
    })
}

// Reject mislabeled documents before exposing any binary payload. A host
// still needs a bounded decoder and must not sniff or navigate these bytes.
fn binary_signature(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        "font/woff" | "application/font-woff" => bytes.starts_with(b"wOFF"),
        "font/woff2" => bytes.starts_with(b"wOF2"),
        _ => bytes.starts_with(b"OTTO") || bytes.starts_with(b"\0\x01\0\0"),
    }
}

impl<'a> Build<'a> {
    fn charge(&mut self, size: u64) -> Result<()> {
        self.cancel.check().map_err(EpubError::from)?;
        self.remaining = self
            .remaining
            .checked_sub(size)
            .ok_or(EpubError::LimitExceeded)?;
        Ok(())
    }

    // Never turn source errors, cancellation, corruption or limits into a
    // successful fallback. Only a missing capability or member can advance.
    fn fallback<T>(
        &mut self,
        mut item: &'a Resource,
        chapter: bool,
        mut load: impl FnMut(&mut Self, &'a Resource) -> Result<T>,
    ) -> Result<T> {
        let mut seen = Vec::new();
        for _ in 0..8 {
            self.charge((item.id.len() + item.media_type.len()) as u64)?;
            if seen.contains(&item.id.as_str()) {
                return Err(Error::Unavailable(Missing::FallbackCycle));
            }
            seen.push(item.id.as_str());
            let result = if self.publication.book.members.contains_key(&item.path) {
                match load(self, item) {
                    Err(Error::Epub(EpubError::BadEncoding)) => {
                        Err(Error::Unavailable(Missing::Encoding))
                    }
                    other => other,
                }
            } else {
                Err(Error::Unavailable(Missing::Member))
            };
            let Some(next) = &item.fallback else {
                return result;
            };
            let Err(Error::Unavailable(reason)) = result else {
                return result;
            };
            if chapter && seen.len() == 1 {
                self.omitted.primary = Some(reason);
            }
            item = self
                .publication
                .manifest()
                .get(next)
                .ok_or(Error::Unavailable(Missing::ManifestItem))?;
        }
        Err(Error::Unavailable(Missing::FallbackDepth))
    }

    fn asset(&mut self, base: &str, href: &str, kind: Kind) -> Result<Option<String>> {
        self.charge(base.len() as u64)?;
        let Ok(path) = resolve(base, href) else {
            return Ok(None);
        };
        let result = match self.by_path.get(path.as_str()).copied() {
            Some(item) => self.fallback(item, false, |b, r| b.load_asset(r, kind)),
            None => Err(Error::Unavailable(Missing::ManifestItem)),
        };
        match result {
            Err(Error::Unavailable(why)) => {
                self.missing.insert(path, (kind, why));
                if self.missing.len() > 256 {
                    return Err(EpubError::LimitExceeded.into());
                }
                Ok(None)
            }
            other => other.map(Some),
        }
    }

    fn load_asset(&mut self, item: &'a Resource, kind: Kind) -> Result<String> {
        let mime = media_type(self.publication, &item.media_type);
        if !kind.supports(mime) {
            return Err(Error::Unavailable(Missing::MediaType(
                item.media_type.clone(),
            )));
        }
        if let Some(url) = self.urls.get(item.path.as_str()) {
            return Ok(url.clone());
        }
        let book = self.publication.book;
        self.charge(book.members[&item.path].size)?;
        let mut bytes = book.read(&item.path, self.cancel)?;
        let alias = mime != item.media_type;
        if let Some(fonts) = &self.publication.package.fonts
            && fonts.restore(&item.path, &mut bytes)
            && !ttf_parser::Face::parse(&bytes, 0).is_ok_and(|face| {
                let tables = face.tables();
                tables.cmap.is_some() && (tables.glyf.is_some() || tables.cff.is_some())
            })
        {
            return Err(Error::Unavailable(Missing::ObfuscatedFont));
        }
        if matches!(kind, Kind::Stylesheet) {
            let size = bytes.len();
            let css = super::text::stylesheet(bytes, size + self.remaining as usize, self.cancel)?;
            self.charge(css.len().saturating_sub(size) as u64)?;
            bytes = self.sheet(&item.path, &css)?.into_bytes();
        } else if !binary_signature(mime, &bytes)
            || (alias && !valid_alias(mime, &bytes))
            || (mime.starts_with("image/")
                && !bitmap::dimensions(mime, &bytes).is_some_and(|(w, h)| w > 0 && h > 0))
        {
            return Err(Error::Unavailable(Missing::Encoding));
        }
        if self.assets.len() >= 256 {
            return Err(EpubError::LimitExceeded.into());
        }
        self.omitted.media_alias |= alias;
        let url = format!("hebi-resource:{}-{}", self.id.0, self.assets.len());
        self.assets.insert(
            url.clone(),
            Asset {
                path: item.path.clone(),
                media_type: mime.to_owned(),
                bytes,
            },
        );
        self.urls.insert(&item.path, url.clone());
        Ok(url)
    }
}
