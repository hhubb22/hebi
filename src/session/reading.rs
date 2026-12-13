//! Bind an opening session to one immutable source. Keep the format roots on
//! the executor and serialize view changes, submissions and receipts on Reader.

use super::{
    Event, InstanceId, Notice, Outcome, Session, Stage, State, WorkId,
    budget::{BudgetExceeded, BudgetedSession, LeaseId, Reservation},
};
use crate::{
    access::{AccessError, AccessLease, Operation},
    compat::{self, Cause, Location, Options},
    epub::{
        self, Container,
        chapter::Chapter,
        publication::{OccurrenceId, Publication},
    },
    locator::{Anchor, Context, EpubPoint, Identity, Locator, Resolution, Revision, Unit},
    navigation::{FrameId, View},
    pdf::{self, Bootstrap, Page, PageTree, graphics::glyphs::TextLayer},
    sidecar::{
        self, Access, Change, Edit, Geometry, Progress, ProgressWriter, Projection, SaveQueue,
    },
    source::{ByteSource, Cancellation, ReadError},
};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, marker::PhantomData, ops::Range, sync::Arc};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Stale,
    InvalidIdentity,
    Access(AccessError),
    Read(ReadError),
    Epub(epub::Error),
    Chapter(epub::chapter::Error),
    Pdf(pdf::Error),
}

enum Format<'s> {
    Epub(Container<'s>),
    Pdf(Bootstrap<'s>),
}

/// The host keeps the same pinned source alive from Probe through teardown.
pub struct Document<'s> {
    instance: InstanceId,
    source: &'s dyn ByteSource,
    format: Format<'s>,
}

/// Format root for the trusted executor. Borrow it from the current Reader
/// when resolving a table of contents, a page reference or a chapter CFI.
pub enum Root<'a> {
    Epub(Publication<'a, 'a>),
    Pdf(PageTree<'a, 'a>),
}

/// Controls how [`Root::resume`] handles PDF page-read errors and empty PDFs.
/// Toggle [`Self::StrictUncheckedEmpty`] to [`Self::Strict`] for bounds-checked empty PDFs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumePolicy {
    Strict,
    SkipPageErrors,
    StrictUncheckedEmpty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    Index(usize),
    MissingChapter,
    Unresolved,
}

impl Resume {
    pub fn index(self) -> Option<usize> {
        match self {
            Self::Index(index) => Some(index),
            Self::MissingChapter | Self::Unresolved => None,
        }
    }
}

impl Root<'_> {
    /// Resolve a saved progress locator to a zero-based chapter or page index.
    pub fn resume(
        &self,
        saved: &Locator,
        identity: &Identity,
        policy: ResumePolicy,
        cancel: &Cancellation,
    ) -> Result<Resume, Error> {
        match (self, &saved.anchor) {
            (Root::Epub(book), Anchor::Epub { start, .. }) => {
                let candidates = book
                    .cfi_candidates(saved, identity, cancel)
                    .map_err(Error::Chapter)?;
                if matches!(saved.resolve(identity, &candidates), Resolution::Exact(_)) {
                    return Ok(book
                        .reading_order()
                        .position(|item| item.id.0 == start.occurrence as usize)
                        .map_or(Resume::MissingChapter, Resume::Index));
                }
            }
            (Root::Pdf(pages), Anchor::Pdf { start, .. }) if saved.identity == *identity => {
                let count = pages.page_count();
                if count == 0 && policy == ResumePolicy::StrictUncheckedEmpty {
                    pages.page(0, cancel).map_err(Error::Pdf)?;
                }
                for index in 0..count {
                    match pages.page(index, cancel) {
                        Ok(page) if page.reference == start.page => {
                            return Ok(Resume::Index(index));
                        }
                        Ok(_) => {}
                        Err(_) if policy == ResumePolicy::SkipPageErrors => {}
                        Err(e) => return Err(Error::Pdf(e)),
                    }
                }
            }
            _ => (),
        }
        Ok(Resume::Unresolved)
    }
}

/// Controls whether [`FrameGeometry`] checks only `start` or both `start` and `end`.
/// Toggle [`Self::StartOnly`] to [`Self::BothEndpoints`] for endpoint parity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpubRangeMatch {
    StartOnly,
    BothEndpoints,
}

/// Host-specific overlay projection for [`FrameGeometry`].
pub trait FrameOverlay {
    type Overlay;
    type Pdf;
    const EPUB_RANGE: EpubRangeMatch;
    fn text_layer(pdf: &Self::Pdf) -> &TextLayer;
    fn epub(start: &EpubPoint, end: &EpubPoint) -> Self::Overlay;
    fn pdf(range: Range<usize>) -> Self::Overlay;
}

/// Generic [`Geometry`] adapter binding a frame [`Anchor`] and optional PDF text layer.
pub struct FrameGeometry<M: FrameOverlay> {
    position: Anchor,
    pdf: Option<M::Pdf>,
    _overlay: PhantomData<fn() -> M>,
}

impl<M: FrameOverlay> FrameGeometry<M> {
    pub fn new(position: Anchor, pdf: Option<M::Pdf>) -> Self {
        Self {
            position,
            pdf,
            _overlay: PhantomData,
        }
    }
    pub fn anchor(&self) -> &Anchor {
        &self.position
    }
    pub fn pdf(&self) -> Option<&M::Pdf> {
        self.pdf.as_ref()
    }
}

impl<M: FrameOverlay> Geometry for FrameGeometry<M> {
    type Hit = Locator;
    type Overlay = M::Overlay;

    fn position(&self) -> Anchor {
        self.position.clone()
    }

    fn select(&self, hit: Locator) -> Option<(Anchor, Option<Context>)> {
        self.project(&hit.anchor)?;
        Some((hit.anchor, hit.context))
    }

    fn project(&self, anchor: &Anchor) -> Option<M::Overlay> {
        match (&self.position, anchor) {
            (
                Anchor::Epub { start: here, .. },
                Anchor::Epub {
                    start,
                    end: Some(end),
                    ..
                },
            ) if here.unit == Unit::Utf16CodeUnit => {
                let on_frame =
                    |p: &EpubPoint| p.occurrence == here.occurrence && p.resource == here.resource;
                let matched = match M::EPUB_RANGE {
                    EpubRangeMatch::StartOnly => on_frame(start),
                    EpubRangeMatch::BothEndpoints => on_frame(start) && on_frame(end),
                };
                matched.then(|| M::epub(start, end))
            }
            (Anchor::Pdf { .. }, Anchor::Pdf { .. }) => {
                Some(M::pdf(M::text_layer(self.pdf.as_ref()?).range(anchor)?))
            }
            _ => None,
        }
    }
}

pub struct Content<'a> {
    document: &'a Document<'a>,
    root: Root<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Chapter(OccurrenceId),
    Page(usize),
}

impl<'s> Document<'s> {
    /// Execute the current Probe off the event loop. The host reports Public
    /// or Protected to the opening protocol according to its access policy.
    pub fn probe(budget: &BudgetedSession, source: &'s dyn ByteSource) -> Result<Self, Error> {
        Self::probe_with_options(budget, source, Options::default())
    }

    /// Bind a policy and an optional host log to this opening snapshot.
    pub fn probe_with_options(
        budget: &BudgetedSession,
        source: &'s dyn ByteSource,
        options: Options<'s>,
    ) -> Result<Self, Error> {
        let (id, cancel) = budget
            .session()
            .pending
            .filter(|p| p.stage == Stage::Probe)
            .and_then(|p| budget.cancellation(p.id).map(|cancel| (p.id, cancel)))
            .ok_or_else(|| {
                options.reject(compat::Stage::Probe, Location::Source, Cause::Stale);
                Error::Stale
            })?;
        let header = source
            .read(0..source.size().min(4), &cancel)
            .inspect_err(|e| options.reject(compat::Stage::Probe, Location::Source, e))
            .map_err(Error::Read)?;
        let format = if header == b"PK\x03\x04" {
            Format::Epub(
                Container::open_with_options(source, Default::default(), &cancel, options)
                    .map_err(Error::Epub)?,
            )
        } else {
            Format::Pdf(
                Bootstrap::open_with_options(source, &cancel, Default::default(), options)
                    .map_err(Error::Pdf)?,
            )
        };
        Ok(Self {
            instance: id.instance,
            source,
            format,
        })
    }

    fn options(&self) -> Options<'s> {
        match &self.format {
            Format::Epub(book) => book.options,
            Format::Pdf(pdf) => pdf.options,
        }
    }

    /// Execute LoadRoot. A trusted version comes from storage, never from the
    /// file name, size or timestamp. Otherwise verify the bytes in the background.
    pub fn load<P, G>(
        &self,
        mut budget: BudgetedSession,
        document_id: String,
        version: Option<String>,
        access: Option<AccessLease>,
        now: u64,
    ) -> Result<(Reader<P, G>, Content<'_>), Error> {
        let reject = |cause| {
            self.options()
                .reject(compat::Stage::LoadRoot, Location::Source, cause)
        };
        let load = budget
            .session()
            .pending
            .filter(|p| p.stage == Stage::LoadRoot && p.id.instance == self.instance)
            .ok_or_else(|| {
                reject(Cause::Stale);
                Error::Stale
            })?;
        if let Some(grant) = &access {
            grant
                .check(budget.session(), now, Operation::Read)
                .inspect_err(|_| reject(Cause::Access))
                .map_err(Error::Access)?;
        } else if load.generation != 0 {
            reject(Cause::Access);
            return Err(Error::Access(AccessError::Locked));
        }
        if document_id.is_empty() || version.as_deref() == Some("") {
            return Err(Error::InvalidIdentity);
        }
        let revision = match version {
            Some(version) => Revision::Stable(format!("storage:{version}")),
            None => {
                Revision::Temporary(format!("{}:{}", self.instance.session, self.instance.open))
            }
        };
        let cancel = budget.cancellation(load.id).ok_or_else(|| {
            reject(Cause::Stale);
            Error::Stale
        })?;
        let (root, order): (_, Vec<_>) = match &self.format {
            Format::Epub(container) => {
                let book = Publication::open(container, &cancel).map_err(Error::Epub)?;
                let order = book
                    .reading_order()
                    .map(|item| Target::Chapter(item.id))
                    .collect();
                (Root::Epub(book), order)
            }
            Format::Pdf(pdf) => {
                let pages = pdf.page_tree(&cancel).map_err(Error::Pdf)?;
                let order = (0..pages.page_count()).map(Target::Page).collect();
                (Root::Pdf(pages), order)
            }
        };
        let ready = budget
            .step(
                Event::Complete(load.id, Outcome::RootReady),
                |_| unreachable!(),
            )
            .unwrap();
        debug_assert_eq!(ready.notice, Some(Notice::Ready));
        let reader = Reader {
            budget,
            access,
            identity: Identity {
                document_id,
                revision,
            },
            order: order.into(),
            views: HashMap::new(),
            verifying: None,
        };
        Ok((
            reader,
            Content {
                document: self,
                root,
            },
        ))
    }
}

/// Owned executor result, gated by the frame that requested it. The executor
/// does not need to borrow the live session while it decompresses the book.
pub struct ChapterInput {
    frame: FrameId,
    chapter: Chapter,
}

pub enum Input<'a> {
    Epub(Box<ChapterInput>),
    Pdf { pdf: &'a Bootstrap<'a>, page: Page },
}

impl Content<'_> {
    /// Resolve only the requested unit. EPUB layout backends use the
    /// publication's resource bridge, never an unchecked host path.
    pub fn read(&self, job: &Render) -> Result<Input<'_>, Error> {
        let (stage, location) = match job.target {
            Target::Chapter(id) => (compat::Stage::Chapter, Location::Spine(id.0)),
            Target::Page(index) => (compat::Stage::Page, Location::Page(index)),
        };
        if job.id.instance != self.document.instance {
            self.document
                .options()
                .reject(stage, location, Cause::Stale);
            return Err(Error::Stale);
        }
        job.cancel
            .check()
            .inspect_err(|e| self.document.options().reject(stage, location, e))
            .map_err(Error::Read)?;
        match (&self.root, job.target) {
            (Root::Epub(book), Target::Chapter(occurrence)) => {
                let (_, chapter) = book
                    .prepare_chapter(occurrence, &job.cancel)
                    .map_err(Error::Chapter)?;
                Ok(Input::Epub(Box::new(ChapterInput {
                    frame: job.frame,
                    chapter,
                })))
            }
            (Root::Pdf(tree), Target::Page(index)) => {
                let Format::Pdf(pdf) = &self.document.format else {
                    unreachable!()
                };
                let page = tree.page(index, &job.cancel).map_err(Error::Pdf)?;
                Ok(Input::Pdf { pdf, page })
            }
            _ => Err(Error::Stale),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId(FrameId);

#[derive(Debug, Clone, Copy)]
pub enum Navigate {
    Next,
    Previous,
    GoTo(usize),
    Redraw,
}

pub struct Render {
    id: WorkId,
    view: ViewId,
    frame: FrameId,
    target: Target,
    cancel: Arc<Cancellation>,
}

const CHUNK: u64 = 64 * 1024;

pub struct Verification {
    id: WorkId,
    cancel: Arc<Cancellation>,
}

pub struct Verified {
    id: WorkId,
    digest: Result<String, ReadError>,
}

impl Verification {
    /// Run on the source executor; only the opening snapshot can supply bytes.
    pub fn run(self, content: &Content<'_>) -> Verified {
        let digest = self.hash(content.document);
        Verified {
            id: self.id,
            digest,
        }
    }

    fn hash(&self, document: &Document<'_>) -> Result<String, ReadError> {
        if self.id.instance != document.instance {
            return Err(ReadError::Unpinned);
        }
        let mut hash = Sha256::new();
        let size = document.source.size();
        let mut start = 0;
        while start < size {
            self.cancel.check()?;
            let end = start.saturating_add(CHUNK).min(size);
            hash.update(document.source.read(start..end, &self.cancel)?);
            start = end;
        }
        Ok(format!("sha256:{:x}", hash.finalize()))
    }
}

impl Render {
    pub fn cancellation(&self) -> &Cancellation {
        &self.cancel
    }
}

struct Slot<P, G> {
    view: View<Target, P, G>,
    running: Option<WorkId>,
    pending: Option<LeaseId>,
    displayed: Option<LeaseId>,
}

impl<P, G> Slot<P, G> {
    fn invalidate(&mut self, budget: &mut BudgetedSession) {
        if let Some(work) = self.running.take() {
            budget.cancellation(work).unwrap().cancel();
        }
        if let Some(lease) = self.pending.take() {
            budget.release(lease);
        }
    }

    fn close(mut self, budget: &mut BudgetedSession) {
        self.invalidate(budget);
        if let Some(old) = self.displayed {
            budget.release(old);
        }
    }
}

pub struct Reader<P, G> {
    budget: BudgetedSession,
    access: Option<AccessLease>,
    identity: Identity,
    order: Arc<[Target]>,
    views: HashMap<ViewId, Slot<P, G>>,
    verifying: Option<WorkId>,
}

impl<P, G> Reader<P, G> {
    pub fn session(&self) -> &Session {
        self.budget.session()
    }

    /// Use with the current session and tick at resource and storage boundaries.
    pub fn access(&self) -> Option<&AccessLease> {
        self.access.as_ref()
    }

    /// Use a live clock: the storage executor may wait for another writer.
    pub fn storage_access<'a>(
        &'a self,
        now: &'a dyn Fn() -> u64,
        encrypted_storage: bool,
    ) -> Access<'a> {
        match self.access() {
            None => Access::Public,
            Some(lease) => Access::Protected {
                lease,
                session: self.session(),
                now,
                encrypted_storage,
            },
        }
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn root<'a>(&mut self, content: &'a Content<'_>, now: u64) -> Option<&'a Root<'a>> {
        (self.ready(now) && self.session().instance() == Some(content.document.instance))
            .then_some(&content.root)
    }

    pub fn reserved(&self) -> Reservation {
        self.budget.reserved()
    }

    pub fn verify_revision(&mut self, now: u64) -> Result<Option<Verification>, BudgetExceeded> {
        if !self.ready(now)
            || self.verifying.is_some()
            || matches!(self.identity.revision, Revision::Stable(_))
        {
            return Ok(None);
        }
        let bytes = Reservation {
            input: CHUNK,
            workspace: size_of::<Sha256>() as u64,
            ..Default::default()
        };
        let (id, cancel) = self.budget.start(Stage::VerifyRevision, bytes)?;
        self.verifying = Some(id);
        Ok(Some(Verification { id, cancel }))
    }

    pub fn bind_revision(&mut self, result: Verified, now: u64) -> Result<(), Error> {
        if !self.ready(now) || self.verifying != Some(result.id) {
            self.budget.stopped(result.id);
            return Err(Error::Stale);
        }
        self.verifying = None;
        self.budget.stopped(result.id);
        if result.digest == Err(ReadError::SourceChanged) {
            self.invalidate(Event::SourceChanged(result.id.instance));
        }
        self.identity.revision = Revision::Stable(result.digest.map_err(Error::Read)?);
        Ok(())
    }

    fn ready(&mut self, now: u64) -> bool {
        if self.session().state() != State::Ready {
            return false;
        }
        if let Some(access) = &mut self.access
            && now >= access.expires_at()
        {
            let event = access.revoke();
            self.invalidate(event);
            return false;
        }
        true
    }

    pub fn attach(&mut self, now: u64) -> Option<ViewId> {
        if !self.ready(now) {
            return None;
        }
        let view = View::new(self.order.clone());
        let id = ViewId(view.request()?);
        self.views.insert(
            id,
            Slot {
                view,
                running: None,
                pending: None,
                displayed: None,
            },
        );
        Some(id)
    }

    /// Check on the presentation queue immediately before showing pending()
    /// or using the last confirmed position and hit geometry.
    pub fn view(&mut self, id: ViewId, now: u64) -> Option<&View<Target, P, G>> {
        if !self.ready(now) {
            return None;
        }
        Some(&self.views.get(&id)?.view)
    }

    /// Recheck at each delivery, including asset requests. Navigation retires
    /// the previous mount even if its pixels are still visible on the panel.
    pub fn chapter<'a>(
        &'a mut self,
        id: ViewId,
        input: &'a ChapterInput,
        now: u64,
    ) -> Option<&'a Chapter> {
        let view = self.view(id, now)?;
        let current = view
            .request()
            .or_else(|| view.pending().or_else(|| view.displayed()).map(|f| f.id));
        (current == Some(input.frame)).then_some(&input.chapter)
    }

    pub fn navigate(&mut self, id: ViewId, action: Navigate) -> bool {
        let Some(slot) = self.views.get_mut(&id) else {
            return false;
        };
        let request = match action {
            Navigate::Next => slot.view.next_page(),
            Navigate::Previous => slot.view.previous_page(),
            Navigate::GoTo(index) => slot.view.go_to(index),
            Navigate::Redraw => slot.view.redraw(),
        };
        if request.is_none() {
            return false;
        }
        slot.invalidate(&mut self.budget);
        true
    }

    /// Reserve before dispatch. The in_flight estimate covers pixels and
    /// geometry retained until the frame and all host leases are dropped.
    pub fn dispatch(
        &mut self,
        view: ViewId,
        bytes: Reservation,
        now: u64,
    ) -> Result<Option<Render>, BudgetExceeded> {
        if !self.ready(now) {
            return Ok(None);
        }
        let Some(slot) = self.views.get_mut(&view) else {
            return Ok(None);
        };
        let Some(frame) = slot.view.request().filter(|_| slot.running.is_none()) else {
            return Ok(None);
        };
        let (id, cancel) = self.budget.start(Stage::Render, bytes)?;
        slot.running = Some(id);
        Ok(Some(Render {
            id,
            view,
            frame,
            target: *slot.view.target().unwrap(),
            cancel,
        }))
    }

    /// Register any independent host holder before completing the work.
    pub fn lease(&mut self, job: &Render) -> Option<LeaseId> {
        self.budget.lease(job.id)
    }

    pub fn release(&mut self, lease: LeaseId) -> bool {
        self.budget.release(lease)
    }

    /// Return even cancelled work to its owning reader. None acknowledges
    /// a stopped executor without publishing a frame.
    pub fn complete(&mut self, job: &Render, result: Option<(P, G)>, now: u64) -> bool {
        let mut submitted = false;
        if self.ready(now)
            && let Some(slot) = self.views.get_mut(&job.view)
            && slot.running == Some(job.id)
        {
            slot.running = None;
            if let Some((pixels, geometry)) = result
                && job.cancel.check().is_ok()
                && slot.view.submit(job.frame, pixels, geometry)
            {
                slot.pending = self.budget.lease(job.id);
                submitted = true;
            } else {
                slot.view.redraw();
            }
            job.cancel.cancel();
        }
        self.budget.stopped(job.id);
        submitted
    }

    pub fn confirm(&mut self, id: ViewId, frame: FrameId, now: u64) -> bool {
        if !self.ready(now) {
            return false;
        }
        let Some(slot) = self.views.get_mut(&id) else {
            return false;
        };
        if !slot.view.confirm(frame) {
            return false;
        }
        if let Some(old) = slot.displayed.take() {
            self.budget.release(old);
        }
        slot.displayed = slot.pending.take();
        true
    }

    pub fn detach(&mut self, id: ViewId) {
        if let Some(slot) = self.views.remove(&id) {
            slot.close(&mut self.budget);
        }
    }

    /// On a notice the host must also immediately cover any device surface.
    /// A stale notification cannot cancel work belonging to a current view.
    pub fn invalidate(&mut self, event: Event) -> Option<Notice> {
        if !matches!(
            event,
            Event::Close | Event::SourceChanged(_) | Event::Revoked { .. }
        ) {
            return None;
        }
        let notice = self
            .budget
            .step(event, |_| unreachable!())
            .unwrap()
            .notice?;
        for (_, slot) in self.views.drain() {
            slot.close(&mut self.budget);
        }
        if let Some(id) = self.verifying.take() {
            self.budget.cancellation(id).unwrap().cancel();
        }
        Some(notice)
    }
}

impl<P, G: Geometry> Reader<P, G> {
    /// Use instead of confirm when tracking progress. A storage or locator
    /// error does not roll back a successful physical display.
    pub fn confirm_progress(
        &mut self,
        id: ViewId,
        frame: FrameId,
        writer: &mut ProgressWriter,
        now: u64,
    ) -> Result<Option<Progress>, sidecar::Error> {
        if !self.confirm(id, frame, now) {
            return Ok(None);
        }
        let shown = self.views[&id].view.displayed().unwrap();
        writer
            .capture(
                self.identity(),
                shown.geometry.position(),
                self.storage_access(&|| now, false),
            )
            .map(Some)
    }

    fn confirmed(
        &mut self,
        id: ViewId,
        queue: &SaveQueue,
        permission: Operation,
        now: u64,
    ) -> Result<(FrameId, &G), sidecar::Error> {
        if !self.ready(now) {
            return Err(sidecar::Error::Stale);
        }
        if let Some(lease) = self.access() {
            lease
                .check(self.session(), now, permission)
                .map_err(sidecar::Error::Access)?;
        }
        queue.check(self.identity(), self.session().instance().unwrap())?;
        let view = &self.views.get(&id).ok_or(sidecar::Error::Stale)?.view;
        let geometry = view.hit_geometry().ok_or(sidecar::Error::Stale)?;
        Ok((view.displayed().unwrap().id, geometry))
    }

    /// The event names its physical frame. Never hit the pending layout or
    /// interpret a delayed event against another displayed frame.
    pub fn highlight(
        &mut self,
        id: ViewId,
        frame: FrameId,
        hit: G::Hit,
        edit: Edit,
        queue: &mut SaveQueue,
        now: u64,
    ) -> Result<bool, sidecar::Error> {
        let (shown, geometry) = self.confirmed(id, queue, Operation::Annotate, now)?;
        if frame != shown {
            return Err(sidecar::Error::Stale);
        }
        let Some((anchor, context)) = geometry.select(hit) else {
            return Ok(false);
        };
        let op = sidecar::Operation {
            operation_id: edit.operation_id,
            note_id: edit.note_id,
            expected_version: edit.expected_version,
            change: Change::Put {
                user_input: edit.user_input,
                locator: Box::new(Locator {
                    identity: self.identity.clone(),
                    anchor,
                    context,
                }),
            },
        };
        // This in-memory queue makes no claim to encrypted storage. Redact
        // protected references before dispatch as well as at publication.
        queue.enqueue(
            self.session().instance().unwrap(),
            self.storage_access(&|| now, false),
            op,
        )?;
        Ok(true)
    }

    pub fn project(
        &mut self,
        id: ViewId,
        queue: &SaveQueue,
        note_id: &str,
        now: u64,
    ) -> Option<Projection<G::Overlay>> {
        let (frame, geometry) = self.confirmed(id, queue, Operation::Read, now).ok()?;
        queue.project(frame, geometry, note_id)
    }

    /// Recheck both the frame and the annotation version just before drawing.
    pub fn overlay<'a>(
        &'a mut self,
        id: ViewId,
        queue: &'a SaveQueue,
        projection: &'a Projection<G::Overlay>,
        now: u64,
    ) -> Option<&'a G::Overlay> {
        let (frame, _) = self.confirmed(id, queue, Operation::Read, now).ok()?;
        queue.overlay(frame, projection)
    }

    /// Project and validate every active note in `queue` onto the confirmed frame.
    pub fn overlays(
        &mut self,
        id: ViewId,
        queue: &SaveQueue,
        mut now: impl FnMut() -> u64,
    ) -> Vec<G::Overlay>
    where
        G::Overlay: Clone,
    {
        let mut marks = Vec::new();
        for note_id in queue.note_ids() {
            if let Some(projection) = self.project(id, queue, note_id, now())
                && let Some(overlay) = self.overlay(id, queue, &projection, now())
            {
                marks.push(overlay.clone());
            }
        }
        marks
    }
}

impl<P, G> Drop for Reader<P, G> {
    fn drop(&mut self) {
        self.invalidate(Event::Close);
    }
}
