//! Keep the pinned source, borrowed format root and reader on one executor.
//! Only owned values cross UniFFI. A close cannot consume a host's lease.

use hebi::{
    access::{AccessError, Grant, Operation, Policy, Provider, Reply},
    epub::{cfi::Index, chapter::Chapter, publication::Progression},
    locator::{Anchor, Bias, Context, EpubPoint, Identity, Locator, Resolution, Unit},
    session::{
        Event, InstanceId, Outcome, State,
        budget::{BudgetedSession, LeaseId, Reservation},
        reading::{ChapterInput, Content, Document, Input, Navigate, Reader, Root, ViewId},
    },
    sidecar::{Edit, FileStore, Geometry, ProgressWriter, SaveQueue, SaveState, Scope},
    source::{Cancellation, MemorySource},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

mod pdf;
pub use pdf::*;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum ReadingError {
    #[error("unsupported required protocol")]
    UnsupportedVersion,
    #[error("expired, closed or stale frame")]
    Stale,
    #[error("invalid target or selection")]
    Invalid,
    #[error("{reason}")]
    Failed { reason: String },
}

use ReadingError::{Invalid, Stale};
type Result<T> = std::result::Result<T, ReadingError>;

fn failed(e: impl std::fmt::Debug) -> ReadingError {
    ReadingError::Failed {
        reason: format!("{e:?}"),
    }
}

/// Milliseconds on the same continuous clock used by UIKit at presentation.
#[uniffi::export(callback_interface)]
pub trait SessionClock: Send + Sync {
    fn now(&self) -> u64;
}

struct LocalGrant(u64);

const PERMISSIONS: [Operation; 4] = [
    Operation::Read,
    Operation::Copy,
    Operation::Index,
    Operation::Annotate,
];

impl Provider for LocalGrant {
    fn authorize(&mut self, _: InstanceId, _: u64) -> std::result::Result<Grant, AccessError> {
        Ok(Grant {
            domain: 1,
            expires_at: self.0,
            permissions: PERMISSIONS.to_vec(),
            ocr_regions: vec![],
        })
    }
}

#[derive(Clone, uniffi::Record)]
pub struct BookInfo {
    pub rtl: bool,
    pub toc: Vec<String>,
    pub initial: u32,
    pub restored: bool,
}

#[derive(uniffi::Record)]
pub struct TextRun {
    pub path: Vec<u32>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChapterLink {
    pub index: Option<u32>,
    pub fragment: Option<String>,
}

#[derive(uniffi::Record)]
pub struct ChapterMount {
    pub url: String,
    pub resource: String,
    pub occurrence: u32,
    pub texts: Vec<TextRun>,
    pub links: Vec<ChapterLink>,
    pub focus: Option<Endpoint>,
    pub mapper: String,
}

#[derive(uniffi::Record)]
pub struct WebAsset {
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(uniffi::Record)]
pub struct BookFrame {
    pub lease: u64,
    pub chapter: Option<ChapterMount>,
    pub page: Option<PageSurface>,
}

#[derive(Clone, uniffi::Record)]
pub struct Endpoint {
    pub path: Vec<u32>,
    pub offset: u64,
}

impl Endpoint {
    fn bind(self, here: &EpubPoint, bias: Bias) -> EpubPoint {
        EpubPoint {
            occurrence: here.occurrence,
            resource: here.resource.clone(),
            node_path: self.path,
            offset: self.offset,
            unit: Unit::Utf16CodeUnit,
            bias,
        }
    }
}

#[derive(Clone, uniffi::Enum)]
pub enum BookSelection {
    Epub { start: Endpoint, end: Endpoint },
    Pdf { start: u32, end: u32 },
}

struct Hits {
    position: Anchor,
    pdf: Option<pdf::Layer>,
}

impl Geometry for Hits {
    type Hit = Locator;
    type Overlay = BookSelection;

    fn position(&self) -> Anchor {
        self.position.clone()
    }

    fn select(&self, hit: Locator) -> Option<(Anchor, Option<Context>)> {
        self.project(&hit.anchor)?;
        Some((hit.anchor, hit.context))
    }

    fn project(&self, anchor: &Anchor) -> Option<BookSelection> {
        match (&self.position, anchor) {
            (
                Anchor::Epub { start: here, .. },
                Anchor::Epub {
                    start,
                    end: Some(end),
                    ..
                },
            ) if [start, end]
                .iter()
                .all(|p| p.occurrence == here.occurrence && p.resource == here.resource) =>
            {
                let endpoint = |p: &EpubPoint| Endpoint {
                    path: p.node_path.clone(),
                    offset: p.offset,
                };
                Some(BookSelection::Epub {
                    start: endpoint(start),
                    end: endpoint(end),
                })
            }
            (Anchor::Pdf { .. }, Anchor::Pdf { .. }) => {
                let range = self.pdf.as_ref()?.text.range(anchor)?;
                Some(BookSelection::Pdf {
                    start: range.start as u32,
                    end: range.end as u32,
                })
            }
            _ => None,
        }
    }
}

fn metadata(root: &Root<'_>, saved: Option<Locator>, identity: &Identity) -> Result<BookInfo> {
    let cancel = Cancellation::default();
    let (rtl, toc, initial) = match root {
        Root::Epub(book) => {
            let links = book.toc(&cancel).map_err(failed)?;
            let toc = book
                .reading_order()
                .enumerate()
                .map(|(i, item)| {
                    links
                        .iter()
                        .find(|link| link.occurrence == item.id)
                        .map(|link| link.label.clone())
                        .unwrap_or_else(|| (i + 1).to_string())
                })
                .collect();
            let mut initial = 0;
            if let Some(p) = &saved {
                let candidates = book.cfi_candidates(p, identity, &cancel).map_err(failed)?;
                let Anchor::Epub { start, .. } = &p.anchor else {
                    return Err(Invalid);
                };
                if !matches!(p.resolve(identity, &candidates), Resolution::Exact(_)) {
                    return Err(Invalid);
                }
                initial = book
                    .reading_order()
                    .position(|item| item.id.0 == start.occurrence as usize)
                    .ok_or(Invalid)?;
            }
            (book.progression() == Progression::Rtl, toc, initial)
        }
        Root::Pdf(pages) => {
            let mut initial = 0;
            if let Some(p) = &saved {
                let Anchor::Pdf { start, .. } = &p.anchor else {
                    return Err(Invalid);
                };
                if &p.identity != identity {
                    return Err(Invalid);
                }
                while pages.page(initial, &cancel).map_err(failed)?.reference != start.page {
                    initial += 1;
                    if initial >= pages.page_count() {
                        return Err(Invalid);
                    }
                }
            }
            (
                false,
                (1..=pages.page_count()).map(|i| i.to_string()).collect(),
                initial,
            )
        }
    };
    Ok(BookInfo {
        rtl,
        toc,
        initial: initial as u32,
        restored: saved.is_some(),
    })
}

struct Book<'a> {
    reader: Reader<u64, Hits>,
    content: Content<'a>,
    clock: Box<dyn SessionClock>,
    view: ViewId,
    info: BookInfo,
    chapter: Option<(u64, Box<ChapterInput>)>,
    held: Option<(u64, LeaseId)>,
    store: FileStore,
    queue: SaveQueue,
    writer: ProgressWriter,
}

impl Book<'_> {
    fn chapter(&mut self, token: u64) -> Result<&Chapter> {
        let (current, input) = self.chapter.as_ref().ok_or(Stale)?;
        if *current != token {
            return Err(Stale);
        }
        self.reader
            .chapter(self.view, input, self.clock.now())
            .ok_or(Stale)
    }

    fn index(&mut self, token: u64) -> Result<Index<'_>> {
        let Some(Root::Epub(book)) = self.reader.root(&self.content, self.clock.now()) else {
            return Err(Stale);
        };
        let (current, input) = self.chapter.as_ref().ok_or(Stale)?;
        if *current != token {
            return Err(Stale);
        }
        let chapter = self
            .reader
            .chapter(self.view, input, self.clock.now())
            .ok_or(Stale)?;
        Index::new(book, chapter, &Cancellation::default()).map_err(failed)
    }

    fn render(
        &mut self,
        index: usize,
        layout: PageLayout,
        fragment: Option<String>,
    ) -> Result<BookFrame> {
        if self.held.is_some() || index >= self.info.toc.len() {
            return Err(Invalid);
        }
        if !self.reader.navigate(self.view, Navigate::GoTo(index)) {
            self.reader.navigate(self.view, Navigate::Redraw);
        }
        self.chapter = None;
        let cost = Reservation {
            input: 16 << 20,
            workspace: 64 << 20,
            output: 32 << 20,
            in_flight: 48 << 20,
        };
        let job = self
            .reader
            .dispatch(self.view, cost, self.clock.now())
            .map_err(failed)?
            .ok_or(Stale)?;
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        let prepared = (|| match self.content.read(&job).map_err(failed)? {
            Input::Epub(input) => {
                self.chapter = Some((token, input));
                let now = self.clock.now();
                let Some(Root::Epub(book)) = self.reader.root(&self.content, now) else {
                    return Err(Stale);
                };
                let (_, input) = self.chapter.as_ref().ok_or(Stale)?;
                let chapter = self.reader.chapter(self.view, input, now).ok_or(Stale)?;
                let (position, focus) = match fragment.as_deref().filter(|s| !s.is_empty()) {
                    Some(id) => {
                        if chapter.texts.iter().any(|t| !t.text.trim().is_empty()) {
                            let cfi =
                                Index::new(book, chapter, job.cancellation()).map_err(failed)?;
                            let start = cfi.fragment_point(id).ok_or(Invalid)?;
                            let anchor = cfi.anchor(&start, None).ok_or(Invalid)?;
                            (
                                anchor,
                                Some(Endpoint {
                                    path: start.node_path,
                                    offset: start.offset,
                                }),
                            )
                        } else if chapter.fragments.contains_key(id) {
                            (
                                book.reading_start(chapter, job.cancellation())
                                    .map_err(failed)?,
                                None,
                            )
                        } else {
                            return Err(Invalid);
                        }
                    }
                    None => (
                        book.reading_start(chapter, job.cancellation())
                            .map_err(failed)?,
                        None,
                    ),
                };
                let links = chapter
                    .links
                    .iter()
                    .map(|link| ChapterLink {
                        index: book
                            .reading_order()
                            .position(|item| item.id == link.occurrence)
                            .map(|i| i as u32),
                        fragment: link.fragment.clone(),
                    })
                    .collect();
                let mount = ChapterMount {
                    url: format!("hebi-reader://book/{token}/chapter.xhtml"),
                    resource: chapter.path.clone(),
                    occurrence: chapter.occurrence.0 as u32,
                    texts: chapter
                        .texts
                        .iter()
                        .map(|t| TextRun {
                            path: t.path.clone(),
                            text: t.text.clone(),
                        })
                        .collect(),
                    links,
                    focus,
                    mapper: include_str!("../../../examples/web/cfi-map.js").into(),
                };
                Ok((
                    Some(mount),
                    None,
                    Hits {
                        position,
                        pdf: None,
                    },
                ))
            }
            Input::Pdf { pdf, page } => {
                let (surface, hits) = pdf::render(pdf, page, layout, job.cancellation())?;
                Ok((None, Some(surface), hits))
            }
        })();
        let (chapter, page, hits) = match prepared {
            Ok(value) => value,
            Err(e) => {
                self.reader.complete(&job, None, self.clock.now());
                self.chapter = None;
                return Err(e);
            }
        };
        let lease = self.reader.lease(&job).expect("active render");
        if !self
            .reader
            .complete(&job, Some((token, hits)), self.clock.now())
        {
            self.reader.release(lease);
            self.chapter = None;
            return Err(Stale);
        }
        self.held = Some((token, lease));
        Ok(BookFrame {
            lease: token,
            chapter,
            page,
        })
    }

    fn resource(&mut self, token: u64, url: &str) -> Result<WebAsset> {
        let base = format!("hebi-reader://book/{token}/");
        let key = url.strip_prefix(&base).ok_or(Invalid)?;
        let chapter = self.chapter(token)?;
        // Give WebKit one origin. Do not rewrite text nodes or expose package paths.
        let css =
            |text: &str| text.replace("url('hebi-resource:", &format!("url('{base}hebi-resource:"));
        if key == "chapter.xhtml" {
            let (head, body) = chapter.xhtml.split_once("</head>").ok_or(Invalid)?;
            let mut head = css(head).replace(
                "href=\"hebi-resource:",
                &format!("href=\"{base}hebi-resource:"),
            );
            if chapter.viewport.is_none() {
                head.push_str(
                    r#"<meta name="viewport" content="width=device-width, initial-scale=1"/>"#,
                );
            }
            let body = body.replace(
                "src=\"hebi-resource:",
                &format!("src=\"{base}hebi-resource:"),
            );
            return Ok(WebAsset {
                mime: "application/xhtml+xml".into(),
                bytes: format!("{head}</head>{body}").into_bytes(),
            });
        }
        let asset = chapter.assets.get(key).ok_or(Invalid)?;
        let bytes = if asset.media_type == "text/css" {
            css(std::str::from_utf8(&asset.bytes).map_err(failed)?).into_bytes()
        } else {
            asset.bytes.clone()
        };
        Ok(WebAsset {
            mime: asset.media_type.clone(),
            bytes,
        })
    }

    fn shown(&mut self, token: u64) -> Result<&Hits> {
        let view = self.reader.view(self.view, self.clock.now()).ok_or(Stale)?;
        if view.pending().is_some()
            || view.request().is_some()
            || view.displayed().is_none_or(|frame| frame.pixels != token)
        {
            return Err(Stale);
        }
        view.hit_geometry().ok_or(Stale)
    }

    fn overlays(&mut self, token: u64) -> Result<Vec<BookSelection>> {
        let mut marks = vec![];
        for id in self.queue.note_ids() {
            if let Some(p) = self
                .reader
                .project(self.view, &self.queue, id, self.clock.now())
                && let Some(mark) =
                    self.reader
                        .overlay(self.view, &self.queue, &p, self.clock.now())
            {
                marks.push(mark.clone());
            }
        }
        self.shown(token)?;
        Ok(marks)
    }

    fn confirm(&mut self, token: u64) -> Result<Vec<BookSelection>> {
        let id = self
            .reader
            .view(self.view, self.clock.now())
            .and_then(|view| view.pending())
            .filter(|p| p.pixels == token)
            .ok_or(Stale)?
            .id;
        let progress = self
            .reader
            .confirm_progress(self.view, id, &mut self.writer, self.clock.now())
            .map_err(failed)?
            .ok_or(Stale)?;
        if !self
            .store
            .save_progress(
                self.reader.storage_access(&|| self.clock.now(), false),
                &progress,
            )
            .map_err(failed)?
        {
            return Err(Stale);
        }
        self.overlays(token)
    }

    fn highlight(
        &mut self,
        token: u64,
        selection: BookSelection,
        nonce: String,
    ) -> Result<Vec<BookSelection>> {
        let identity = self.reader.identity().clone();
        let hits = self.shown(token)?;
        let locator = match selection {
            BookSelection::Epub { start, end } => {
                let Anchor::Epub { start: here, .. } = &hits.position else {
                    return Err(Invalid);
                };
                let start = start.bind(here, Bias::After);
                let end = end.bind(here, Bias::Before);
                let index = self.index(token)?;
                let anchor = index.anchor(&start, Some(&end)).ok_or(Invalid)?;
                index.locator(identity, anchor, false)
            }
            BookSelection::Pdf { start, end } => hits
                .pdf
                .as_ref()
                .ok_or(Invalid)?
                .text
                .locator(identity, start as usize..end as usize),
        }
        .ok_or(Invalid)?;
        let id = self
            .reader
            .view(self.view, self.clock.now())
            .and_then(|v| v.displayed())
            .ok_or(Stale)?
            .id;
        let edit = Edit {
            operation_id: nonce.clone(),
            note_id: nonce.clone(),
            expected_version: 0,
            user_input: String::new(),
        };
        if !self
            .reader
            .highlight(
                self.view,
                id,
                locator,
                edit,
                &mut self.queue,
                self.clock.now(),
            )
            .map_err(failed)?
        {
            return Err(Invalid);
        }
        let operation = self.queue.pending().last().ok_or(Invalid)?.clone();
        let receipt = self
            .store
            .commit(
                self.reader.storage_access(&|| self.clock.now(), false),
                operation,
            )
            .map_err(failed)?;
        if !self.queue.acknowledge(&receipt)
            || !matches!(self.queue.state(&nonce), Some(SaveState::Saved { .. }))
        {
            return Err(Invalid);
        }
        self.overlays(token)
    }
}

type Work = Box<dyn FnOnce(&mut Book<'_>) + Send>;

struct Worker {
    send: mpsc::Sender<Work>,
    thread: thread::JoinHandle<()>,
}

fn execute(
    path: String,
    directory: String,
    clock: Box<dyn SessionClock>,
    expires: u64,
    ready: &mpsc::Sender<Result<()>>,
    work: mpsc::Receiver<Work>,
) -> Result<()> {
    let source =
        MemorySource::from_file(&path, 32 << 20, &Cancellation::default()).map_err(failed)?;
    let mut budget = BudgetedSession::new(256 << 20, 96 << 20);
    let cost = |_| Reservation {
        input: 32 << 20,
        workspace: 32 << 20,
        ..Default::default()
    };
    let probe = budget
        .step(Event::Open { source: 1 }, cost)
        .map_err(failed)?
        .effect
        .ok_or(Stale)?;
    let doc = Document::probe(&budget, &source).map_err(failed)?;
    let _ = budget
        .step(Event::Complete(probe.id, Outcome::Protected), cost)
        .map_err(failed)?;
    let request = budget
        .step(Event::Unlock, cost)
        .map_err(failed)?
        .effect
        .ok_or(Stale)?;
    let policy = Policy {
        build: PERMISSIONS.to_vec(),
        host: PERMISSIONS.to_vec(),
        publication: PERMISSIONS.to_vec(),
        user: PERMISSIONS.to_vec(),
    };
    let (_, lease) = Reply::request(request, &mut LocalGrant(expires))
        .map_err(failed)?
        .complete(clock.now(), policy, |event| budget.step(event, cost))
        .map_err(failed)?;
    let name = std::path::Path::new(&path)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Invalid)?
        .to_owned();
    let (mut reader, content) = doc
        .load(
            budget,
            name,
            None,
            Some(lease.map_err(failed)?),
            clock.now(),
        )
        .map_err(failed)?;
    let hash = reader
        .verify_revision(clock.now())
        .map_err(failed)?
        .ok_or(Stale)?
        .run(&content);
    reader.bind_revision(hash, clock.now()).map_err(failed)?;
    let identity = reader.identity().clone();
    let store = FileStore::open(
        directory,
        Scope {
            user_id: "local".into(),
            identity: identity.clone(),
        },
    )
    .map_err(failed)?;
    let now = || clock.now();
    let access = reader.storage_access(&now, false);
    let saved = store.progress(access).map_err(failed)?;
    let queue = store.queue(access).map_err(failed)?;
    let info = metadata(reader.root(&content, now()).ok_or(Stale)?, saved, &identity)?;
    let writer = store
        .start_progress(reader.storage_access(&now, false))
        .map_err(failed)?;
    let view = reader.attach(now()).ok_or(Invalid)?;
    let mut book = Book {
        reader,
        content,
        clock,
        view,
        info,
        chapter: None,
        held: None,
        store,
        queue,
        writer,
    };
    ready.send(Ok(())).map_err(failed)?;
    for command in work {
        command(&mut book);
    }
    Ok(())
}

#[derive(Default, uniffi::Record)]
pub struct SessionUsage {
    pub handles: u32,
    pub leases: u32,
    pub reserved: u64,
}

#[derive(uniffi::Object)]
pub struct ReadingSession(Mutex<Option<Worker>>);

impl ReadingSession {
    fn call<T: Send + 'static>(
        &self,
        task: impl FnOnce(&mut Book<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let mut slot = self.0.lock().map_err(failed)?;
        let worker = slot.as_ref().ok_or(Stale)?;
        let (tx, rx) = mpsc::channel();
        worker
            .send
            .send(Box::new(move |book| {
                let result = task(book);
                let finished = book.reader.session().state() == State::Closed
                    && book.held.is_none()
                    && book.reader.reserved().total() == 0;
                let _ = tx.send((result, finished));
            }))
            .map_err(failed)?;
        let (result, finished) = rx.recv().map_err(failed)?;
        if finished {
            let worker = slot.take().unwrap();
            drop(worker.send);
            worker.thread.join().map_err(|_| Stale)?;
        }
        result
    }
}

#[uniffi::export]
impl ReadingSession {
    #[uniffi::constructor]
    pub fn new(
        required_version: u32,
        path: String,
        directory: String,
        clock: Box<dyn SessionClock>,
        expires: u64,
    ) -> Result<Arc<Self>> {
        if required_version != 1 {
            return Err(ReadingError::UnsupportedVersion);
        }
        let (send, receive) = mpsc::channel();
        let (ready, opened) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("hebi.reading".into())
            .spawn(move || {
                if let Err(e) = execute(path, directory, clock, expires, &ready, receive) {
                    let _ = ready.send(Err(e));
                }
            })
            .map_err(failed)?;
        opened.recv().map_err(failed)??;
        Ok(Arc::new(Self(Mutex::new(Some(Worker { send, thread })))))
    }

    pub fn info(&self) -> Result<BookInfo> {
        self.call(|book| {
            book.reader.view(book.view, book.clock.now()).ok_or(Stale)?;
            Ok(book.info.clone())
        })
    }

    #[uniffi::method(default(fragment = None))]
    pub fn render(
        &self,
        index: u32,
        layout: PageLayout,
        fragment: Option<String>,
    ) -> Result<BookFrame> {
        self.call(move |book| book.render(index as usize, layout, fragment))
    }

    pub fn resource(&self, token: u64, url: String) -> Option<WebAsset> {
        self.call(move |book| book.resource(token, &url)).ok()
    }

    pub fn confirm(&self, token: u64) -> Result<Vec<BookSelection>> {
        self.call(move |book| book.confirm(token))
    }

    pub fn find_pdf(&self, token: u64, text: String) -> Option<BookSelection> {
        self.call(move |book| {
            let pdf = book.shown(token)?.pdf.as_ref().ok_or(Invalid)?;
            let range = pdf.text.search(&text).into_iter().next().ok_or(Invalid)?;
            Ok(BookSelection::Pdf {
                start: range.start as u32,
                end: range.end as u32,
            })
        })
        .ok()
    }

    pub fn hit_pdf(&self, token: u64, x: f64, y: f64) -> Option<u32> {
        self.call(move |book| {
            let pdf = book.shown(token)?.pdf.as_ref().ok_or(Invalid)?;
            let point = pdf.viewport.to_user([x, y], [0, 0]);
            Ok(pdf.text.hit_test(point).ok_or(Invalid)? as u32)
        })
        .ok()
    }

    pub fn highlight(
        &self,
        token: u64,
        selection: BookSelection,
        nonce: String,
    ) -> Result<Vec<BookSelection>> {
        self.call(move |book| book.highlight(token, selection, nonce))
    }

    pub fn release_frame(&self, lease: u64) -> bool {
        self.call(move |book| {
            let (token, id) = book.held.ok_or(Stale)?;
            if token != lease || !book.reader.release(id) {
                return Err(Stale);
            }
            book.held = None;
            Ok(true)
        })
        .unwrap_or(false)
    }

    /// Invalidate the current grant before allowing delivery of any more frame data.
    pub fn revoke(&self) -> Result<()> {
        self.call(|book| {
            let session = book.reader.session();
            let event = Event::Revoked {
                instance: session.instance().ok_or(Stale)?,
                generation: session.generation(),
            };
            book.reader.invalidate(event).ok_or(Stale)?;
            book.chapter = None;
            Ok(())
        })
    }

    pub fn close(&self) {
        let _ = self.call(|book| {
            book.reader.invalidate(Event::Close);
            book.chapter = None;
            Ok(())
        });
    }

    pub fn usage(&self) -> Result<SessionUsage> {
        match self.call(|book| {
            Ok(SessionUsage {
                handles: 1,
                leases: u32::from(book.held.is_some()),
                reserved: book.reader.reserved().total() as u64,
            })
        }) {
            Err(Stale) if self.0.lock().map_err(failed)?.is_none() => Ok(SessionUsage::default()),
            result => result,
        }
    }
}
