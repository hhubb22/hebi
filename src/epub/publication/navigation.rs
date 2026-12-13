//! NCX and NAV share target resolution and recovery, never source markup.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TocSource {
    Ncx,
    Nav,
    Spine,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Navigation {
    pub source: TocSource,
    pub links: Vec<TocLink>,
}

impl Publication<'_, '_> {
    pub(super) fn read_toc(&self, cancel: &Cancellation) -> Result<Navigation> {
        let options = self.book.options;
        let mut bytes = match read_xml(self.book, self.nav_path(), cancel) {
            Ok(bytes) => bytes,
            Err(e @ (Error::MissingMember | Error::BadEncoding))
                if options.mode == Mode::Compatible =>
            {
                return self.spine_list((&e).into(), cancel);
            }
            Err(e) => return Err(e),
        };
        if self.version() == Version::Epub2 {
            epub2::strip_doctype(&mut bytes, epub2::NCX);
        }
        let doc = match xml(&bytes) {
            Ok(doc) => doc,
            // A prohibited DTD must never trigger recovery.
            Err(Invalid)
                if options.mode == Mode::Compatible
                    && !bytes.windows(9).any(|w| w == b"<!DOCTYPE") =>
            {
                return self.spine_list(Cause::InvalidStructure, cancel);
            }
            Err(e) => return Err(e),
        };
        let mut links = Links::new(&self.package, options.mode);
        let source = match self.version() {
            Version::Epub2 => {
                Package::ncx(&doc, &mut links)?;
                TocSource::Ncx
            }
            Version::Epub3 => {
                self.package.toc(&doc, &mut links)?;
                TocSource::Nav
            }
        };
        cancel.check()?;
        if links.items.is_empty() {
            if options.mode == Mode::Strict {
                return Err(Invalid);
            }
            return self.spine_list(Cause::InvalidStructure, cancel);
        }
        if links.skipped {
            self.navigation_warning(Cause::InvalidStructure);
        }
        Ok(Navigation {
            source,
            links: links.items,
        })
    }

    fn navigation_warning(&self, cause: Cause) {
        if let Some(log) = self.book.options.diagnostics {
            log.record(
                Stage::Navigation,
                Location::Navigation,
                cause,
                Outcome::Degraded,
            );
        }
    }

    fn spine_list(&self, cause: Cause, cancel: &Cancellation) -> Result<Navigation> {
        let links = self
            .reading_order()
            .map(|item| TocLink {
                label: item.idref.clone(),
                depth: 0,
                occurrence: item.id,
                fragment: None,
            })
            .collect();
        cancel.check()?;
        self.navigation_warning(cause);
        Ok(Navigation {
            source: TocSource::Spine,
            links,
        })
    }
}

pub(super) struct Links<'a> {
    base: &'a str,
    first: BTreeMap<&'a str, OccurrenceId>,
    mode: Mode,
    remaining: usize,
    skipped: bool,
    omitted_parents: Vec<usize>,
    pub(super) items: Vec<TocLink>,
}

impl<'a> Links<'a> {
    pub(super) fn new(package: &'a Package, mode: Mode) -> Self {
        Self {
            base: &package.nav,
            first: package.first_occurrences(),
            mode,
            remaining: XML_LIMIT as usize,
            skipped: false,
            omitted_parents: vec![],
            items: vec![],
        }
    }

    pub(super) fn push(&mut self, label: String, depth: usize, href: Option<&str>) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(self.base.len())
            .ok_or(Error::LimitExceeded)?;
        self.omitted_parents.retain(|&parent| parent < depth);
        if let Some(href) = href.filter(|s| !s.trim().is_empty()) {
            // Invalid or external paths are fatal even on a node with no label.
            let (path, fragment) = target(self.base, href)?;
            if let Some(&occurrence) = self.first.get(path.as_str())
                && !label.is_empty()
            {
                self.items.push(TocLink {
                    label,
                    depth: depth - self.omitted_parents.len(),
                    occurrence,
                    fragment,
                });
                return Ok(());
            }
        }
        if self.mode == Mode::Strict {
            return Err(Invalid);
        }
        self.skipped = true;
        self.omitted_parents.push(depth);
        Ok(())
    }
}
