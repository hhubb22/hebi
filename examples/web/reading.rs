use crate::{receive, reply};
use hebi::{
    compat::{self, Cause, Diagnostics, Location, Mode, Options, Stage},
    epub::{
        self,
        cfi::Index,
        chapter::{Error as ChapterError, Missing},
        publication::{Progression, TocSource},
    },
    locator::{Anchor, Bias, Context, EpubPoint, Identity, Locator, Resolution},
    pdf::{
        Bootstrap, Page,
        graphics::{
            Viewport,
            glyphs::{Extraction, TextLayer},
        },
    },
    session::{
        Event, Outcome,
        budget::{BudgetedSession, Reservation},
        reading::{ChapterInput, Content, Document, Input, Navigate, Reader, Root, ViewId},
    },
    sidecar::{Access::Public, Edit, Geometry, Journal, Receipt, SaveQueue, SaveState, Scope},
    source::{Cancellation, MemorySource},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ops::Range;

#[path = "pdf.rs"]
mod pdf;
#[path = "standard.rs"]
mod standard;
pub use standard::protected;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Command {
    Open {
        name: String,
        #[serde(default)]
        mode: Mode,
    },
    OpenProtected,
    Unlock {
        owner: bool,
    },
    Present,
    Revoke,
    Start,
    Render {
        frame: u32,
        index: usize,
        layout: LayoutOptions,
        focus: Option<Focus>,
    },
    Confirm {
        frame: u32,
    },
    Query {
        frame: u32,
        text: String,
    },
    Hit {
        frame: u32,
        point: [f64; 2],
    },
    Highlight {
        frame: u32,
        selection: Selection,
        nonce: String,
    },
    Acknowledge,
    Close,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Focus {
    Fragment(String),
    Point(EpubPoint),
}

#[derive(Deserialize)]
pub struct LayoutOptions {
    width: f64,
    height: f64,
    zoom: f64,
    rotation: u16,
    dpr: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Selection {
    Epub { start: EpubPoint, end: EpubPoint },
    Pdf(Range<usize>),
}

fn error(e: impl std::fmt::Debug) -> String {
    format!("{e:?}")
}

type Result<T> = std::result::Result<T, String>;

fn journal(scope: &Scope, image: &[u8]) -> Result<Journal> {
    if image.is_empty() {
        Journal::new(scope.clone())
    } else {
        Journal::from_image(scope, image)
    }
    .map_err(error)
}

fn resume(root: &Root<'_>, saved: &Locator, identity: &Identity) -> Result<usize> {
    let cancel = Cancellation::default();
    match (root, &saved.anchor) {
        (Root::Epub(book), Anchor::Epub { start, .. }) => {
            let candidates = book
                .cfi_candidates(saved, identity, &cancel)
                .map_err(error)?;
            if matches!(saved.resolve(identity, &candidates), Resolution::Exact(_)) {
                return book
                    .reading_order()
                    .position(|item| item.id.0 == start.occurrence as usize)
                    .ok_or_else(|| "missing chapter".into());
            }
        }
        (Root::Pdf(pages), Anchor::Pdf { start, .. }) if saved.identity == *identity => {
            for index in 0..pages.page_count() {
                if pages.page(index, &cancel).map_err(error)?.reference == start.page {
                    return Ok(index);
                }
            }
        }
        _ => (),
    }
    Err("unresolved progress".into())
}

struct Hits {
    position: Anchor,
    pdf: Option<(TextLayer, Viewport)>,
}

impl Geometry for Hits {
    type Hit = Locator;
    type Overlay = Value;

    fn position(&self) -> Anchor {
        self.position.clone()
    }

    fn select(&self, hit: Locator) -> Option<(Anchor, Option<Context>)> {
        self.project(&hit.anchor)?;
        Some((hit.anchor, hit.context))
    }

    fn project(&self, anchor: &Anchor) -> Option<Value> {
        match (&self.position, anchor) {
            (
                Anchor::Epub { start: here, .. },
                Anchor::Epub {
                    start,
                    end: Some(end),
                    ..
                },
            ) if here.unit == hebi::locator::Unit::Utf16CodeUnit
                && here.occurrence == start.occurrence
                && here.resource == start.resource =>
            {
                Some(json!({"start":start,"end":end}))
            }
            (Anchor::Pdf { .. }, Anchor::Pdf { .. }) => {
                Some(json!(self.pdf.as_ref()?.0.range(anchor)?))
            }
            _ => None,
        }
    }
}

enum FrameError {
    Local(Cause),
    Fatal(String),
}

impl From<String> for FrameError {
    fn from(message: String) -> Self {
        Self::Fatal(message)
    }
}

impl From<&str> for FrameError {
    fn from(message: &str) -> Self {
        Self::Fatal(message.into())
    }
}

impl From<hebi::session::reading::Error> for FrameError {
    fn from(e: hebi::session::reading::Error) -> Self {
        use hebi::session::reading::Error::Chapter;
        match &e {
            Chapter(ChapterError::Unavailable(reason)) if *reason != Missing::FallbackDepth => {
                Self::Local(reason.into())
            }
            Chapter(ChapterError::Epub(epub::Error::InvalidPublication)) => {
                Self::Local(Cause::InvalidStructure)
            }
            _ => Self::Fatal(error(e)),
        }
    }
}

struct Book<'a> {
    mode: Mode,
    reader: Reader<u32, Hits>,
    content: Content<'a>,
    view: ViewId,
    chapter: Option<Box<ChapterInput>>,
}

impl Book<'_> {
    fn index(&mut self) -> Result<Index<'_>> {
        let Some(Root::Epub(book)) = self.reader.root(&self.content, 0) else {
            return Err("not EPUB".into());
        };
        let chapter = self
            .reader
            .chapter(self.view, self.chapter.as_ref().ok_or("unmounted")?, 0)
            .ok_or("stale chapter")?;
        Index::new(book, chapter, &Cancellation::default()).map_err(error)
    }

    fn render(
        &mut self,
        frame: u32,
        index: usize,
        layout: LayoutOptions,
        focus: Option<Focus>,
        diagnostics: &Diagnostics,
    ) -> Result<(Value, Vec<u8>)> {
        let view = self.view;
        if !self.reader.navigate(view, Navigate::GoTo(index)) {
            if self.reader.view(view, 0).and_then(|v| v.target_index()) != Some(index) {
                return Err("page out of bounds".into());
            }
            self.reader.navigate(view, Navigate::Redraw);
        }
        let cost = Reservation {
            input: 16 << 20,
            workspace: 64 << 20,
            output: 32 << 20,
            in_flight: 48 << 20,
        };
        let job = self
            .reader
            .dispatch(view, cost, 0)
            .map_err(error)?
            .ok_or("stale view")?;
        self.chapter = None;
        let result = (|| match self.content.read(&job)? {
            Input::Epub(input) => {
                self.chapter = Some(input);
                let Some(Root::Epub(publication)) = self.reader.root(&self.content, 0) else {
                    return Err("not EPUB".into());
                };
                let chapter = self
                    .reader
                    .chapter(view, self.chapter.as_ref().unwrap(), 0)
                    .ok_or("stale chapter")?;
                let fallback = publication
                    .resource(chapter.occurrence)
                    .is_none_or(|r| r.path != chapter.path);
                let image_only = chapter.texts.iter().all(|t| t.text.trim().is_empty());
                if image_only
                    && !chapter
                        .assets
                        .values()
                        .any(|a| a.media_type.starts_with("image/"))
                {
                    diagnostics.record(
                        Stage::Chapter,
                        Location::ReadingOrder(index),
                        Cause::NoTextAnchor,
                        compat::Outcome::Rejected,
                    );
                    return Err(FrameError::Local(Cause::NoTextAnchor));
                }
                let unknown_fragment = || {
                    diagnostics.record(
                        Stage::Navigation,
                        Location::Navigation,
                        Cause::InvalidStructure,
                        compat::Outcome::Rejected,
                    );
                    FrameError::Local(Cause::InvalidStructure)
                };
                let (position, focus) = if image_only || fallback {
                    let anchor = publication
                        .chapter_anchor(chapter, job.cancellation())
                        .map_err(error)?;
                    match focus {
                        Some(Focus::Fragment(id))
                            if !id.is_empty()
                                && (fallback || !chapter.fragments.contains_key(&id)) =>
                        {
                            return Err(unknown_fragment());
                        }
                        Some(Focus::Point(point)) if !matches!(&anchor, Anchor::Epub { start, .. } if start == &point) =>
                        {
                            return Err("stale chapter focus".into());
                        }
                        _ => (),
                    }
                    (anchor, None)
                } else {
                    let cfi =
                        Index::new(publication, chapter, job.cancellation()).map_err(error)?;
                    let byte = cfi
                        .text()
                        .find(|ch: char| !ch.is_whitespace())
                        .ok_or("no text")?;
                    let first = cfi.point(byte, Bias::After).ok_or("no text")?;
                    let start = match focus {
                        Some(Focus::Fragment(id)) if !id.is_empty() => {
                            cfi.fragment_point(&id).ok_or_else(unknown_fragment)?
                        }
                        Some(Focus::Point(point)) => point,
                        _ => first.clone(),
                    };
                    let anchor = cfi.anchor(&start, None).ok_or("invalid CFI")?;
                    (anchor, (start != first).then_some(start))
                };
                let texts: Vec<_> = chapter
                    .texts
                    .iter()
                    .map(|t| json!({"path":t.path,"text":t.text}))
                    .collect();
                let mut assets = serde_json::Map::new();
                let mut bytes = Vec::new();
                for (url, asset) in &chapter.assets {
                    let start = bytes.len();
                    bytes.extend_from_slice(&asset.bytes);
                    assets.insert(
                        url.clone(),
                        json!({"type":asset.media_type,"start":start,"end":bytes.len()}),
                    );
                }
                let links: Vec<_> = chapter
                    .links
                    .iter()
                    .map(|link| {
                        publication
                            .reading_order()
                            .position(|item| item.id == link.occurrence)
                            .map(|index| json!({"index":index,"fragment":link.fragment}))
                    })
                    .collect();
                let body = json!({"occurrence":chapter.occurrence.0,"resource":chapter.path,
                        "xhtml":chapter.xhtml,"texts":texts,"links":links,"assets":assets,"focus":focus,
                        "imageOnly":image_only,"fallback":fallback,
                        "viewport":chapter.viewport,"slot":chapter.slot.map(|s|format!("{s:?}")),
                        "spread":format!("{:?}",chapter.spread),
                        "fixed":chapter.layout == hebi::epub::publication::Layout::PrePaginated});
                Ok((
                    body,
                    bytes,
                    Hits {
                        position,
                        pdf: None,
                    },
                ))
            }
            Input::Pdf { pdf, page } => {
                render_pdf(pdf, page, layout, job.cancellation()).map_err(FrameError::Fatal)
            }
        })();
        match result {
            Ok((body, pixels, hits)) => self
                .reader
                .complete(&job, Some((frame, hits)), 0)
                .then_some((body, pixels))
                .ok_or_else(|| "stale frame".into()),
            Err(e) => {
                self.reader.complete(&job, None, 0);
                self.chapter = None;
                match e {
                    FrameError::Local(cause) if self.mode == Mode::Compatible => {
                        Ok((json!({"unavailable":cause}), vec![]))
                    }
                    FrameError::Local(cause) => Err(cause.code().into()),
                    FrameError::Fatal(message) => Err(message),
                }
            }
        }
    }

    fn pdf(&mut self, frame: u32) -> Option<&(TextLayer, Viewport)> {
        let shown = self.reader.view(self.view, 0)?.displayed()?;
        (shown.pixels == frame).then_some(shown.geometry.pdf.as_ref()?)
    }

    fn selection(&mut self, frame: u32, selection: Selection) -> Result<Locator> {
        let identity = self.reader.identity().clone();
        match selection {
            Selection::Epub { start, end } => {
                let index = self.index()?;
                let anchor = index
                    .anchor(&start, Some(&end))
                    .ok_or("unmapped selection")?;
                index.locator(identity, anchor, true)
            }
            Selection::Pdf(range) => self
                .pdf(frame)
                .and_then(|(text, _)| text.locator(identity, range)),
        }
        .ok_or_else(|| "invalid selection".into())
    }

    fn overlays(&mut self, queue: &SaveQueue) -> Value {
        let mut marks = vec![];
        for id in queue.note_ids() {
            if let Some(p) = self.reader.project(self.view, queue, id, 0)
                && let Some(item) = self.reader.overlay(self.view, queue, &p, 0)
            {
                marks.push(item.clone());
            }
        }
        json!({"marks":marks,"count":queue.note_ids().count()})
    }
}

fn render_pdf(
    pdf: &Bootstrap<'_>,
    mut page: Page,
    layout: LayoutOptions,
    cancel: &Cancellation,
) -> Result<(Value, Vec<u8>, Hits)> {
    page.rotation = (page.rotation + layout.rotation % 360) % 360;
    let natural = Viewport::new(&page, 1., 1.).map_err(error)?.size();
    let fit = (layout.width / natural[0]).min(layout.height / natural[1]);
    // Reduce sampling density before changing the logical zoom on a HiDPI screen.
    let scale = fit * layout.zoom;
    let [w, h] = natural.map(|n| n * scale);
    let dpr = layout
        .dpr
        .min((8_000_000. / (w * h)).sqrt())
        .min(8192. / w.max(h));
    let viewport = Viewport::new(&page, scale, dpr).map_err(error)?;
    let [width, height] = viewport.size().map(|n| n.ceil() as u32);
    if u64::from(width) * u64::from(height) > 8 << 20 {
        return Err("pixel limit".into());
    }
    let (list, text) = pdf
        .glyphs(&page, Extraction::Allowed, cancel)
        .map_err(error)?;
    let prepared = pdf.prepare_page(&page, list, cancel).map_err(error)?;
    let rows = 256;
    let pixels = pdf::paint(&prepared, &viewport, width, height, rows, cancel)?;
    let glyphs: Vec<_> = text
        .glyphs()
        .iter()
        .map(|glyph| {
            json!({
                "quad":glyph.quad.map(|p|viewport.to_tile(p,[0,0])),"char":glyph.unicode,
                "origin":glyph.origin,"stream":glyph.stream.0,"index":glyph.index,
                "mcid":glyph.marked.map(|m|m.mcid)
            })
        })
        .collect();
    let xref = pdf.revisions()[0];
    let body = json!({"width":width,"height":height,"dpr":dpr,"rows":rows,"glyphs":glyphs,"page":page.reference.0,
        "matrix":viewport.transform().0,"scale":scale,"details":pdf::details(pdf,&page,&prepared,cancel)?,
        "header":pdf.header().0,"startxref":xref.0,"physicalXref":pdf.physical(xref).map_err(error)?.0,
        "declaredStartxref":pdf.declared_startxref(),"revisionSources":pdf.revision_sources(),
        "recovery":pdf.recovery(),"writebackDenied":pdf.check_writeback(None, cancel).err()});
    let position = Anchor::Pdf {
        start: hebi::locator::PdfPoint {
            page: page.reference,
            destination: None,
            quads: vec![],
            structure: None,
            mcid: None,
            glyph: None,
        },
        end: None,
    };
    Ok((
        body,
        pixels,
        Hits {
            position,
            pdf: Some((text, viewport)),
        },
    ))
}

pub async fn run(name: String, bytes: Vec<u8>, mode: Mode) -> Result<()> {
    let diagnostics = Diagnostics::default();
    if let Err(error) = read_book(name, bytes, mode, &diagnostics).await {
        // Parser errors can contain publication-controlled strings.
        let entries = diagnostics.entries();
        let message = entries
            .last()
            .filter(|entry| entry.outcome == compat::Outcome::Rejected)
            .map_or(error.as_str(), |entry| entry.code);
        reply(json!({"error":message,"diagnostics":diagnostics}), &[]);
    }
    Ok(())
}

async fn read_book(
    name: String,
    bytes: Vec<u8>,
    mode: Mode,
    diagnostics: &Diagnostics,
) -> Result<()> {
    let source = MemorySource::new(bytes);
    let mut budget = BudgetedSession::new(256 << 20, 96 << 20);
    let cost = |_| Reservation {
        input: 32 << 20,
        workspace: 32 << 20,
        ..Default::default()
    };
    let probe = budget
        .step(Event::Open { source: 1 }, cost)
        .map_err(error)?
        .effect
        .unwrap();
    let options = Options {
        mode,
        diagnostics: Some(diagnostics),
    };
    let doc = Document::probe_with_options(&budget, &source, options).map_err(error)?;
    let _ = budget
        .step(Event::Complete(probe.id, Outcome::Public), cost)
        .map_err(error)?;
    let (mut reader, content) = doc.load(budget, name, None, None, 0).map_err(error)?;
    let hash = reader
        .verify_revision(0)
        .map_err(error)?
        .unwrap()
        .run(&content);
    reader.bind_revision(hash, 0).map_err(error)?;
    let scope = Scope {
        user_id: "local".into(),
        identity: reader.identity().clone(),
    };
    let root = reader.root(&content, 0).ok_or("stale document")?;
    let meta = match root {
        Root::Epub(book) => {
            let navigation = book.navigation(&Cancellation::default()).map_err(error)?;
            let source = match navigation.source {
                TocSource::Ncx => "ncx",
                TocSource::Nav => "nav",
                TocSource::Spine => "spine",
            };
            let indices: std::collections::HashMap<_, _> = book
                .reading_order()
                .enumerate()
                .map(|(index, item)| (item.id.0, index))
                .collect();
            let toc: Vec<_> = navigation.links.iter().filter_map(|link| {
                let index = indices.get(&link.occurrence.0)?;
                Some(json!({"index":index, "label":link.label, "depth":link.depth, "fragment":link.fragment}))
            }).collect();
            json!({"format":"epub","rtl":book.progression()==Progression::Rtl,"pages":indices.len(),"toc":toc,"tocSource":source})
        }
        Root::Pdf(pages) => json!({"format":"pdf","pages":pages.page_count()}),
    };
    let (Command::Start, image) = receive(
        json!({"scope":scope,"meta":meta,"diagnostics":diagnostics}),
        vec![],
    )
    .await
    else {
        return Err("no storage".into());
    };
    let mut initial = journal(&scope, &image)?;
    let saved = initial.progress(Public).map_err(error)?;
    let index = saved
        .as_ref()
        .map(|p| resume(root, p, &scope.identity))
        .transpose()?
        .unwrap_or(0);
    let mut writer = initial.start_progress(Public).map_err(error)?;
    let mut queue = initial.queue(Public).map_err(error)?;
    let mut receipt: Option<Receipt> = None;
    let view = reader.attach(0).ok_or("empty document")?;
    let mut book = Book {
        mode,
        reader,
        content,
        view,
        chapter: None,
    };
    let focus = match saved.as_ref().map(|p| &p.anchor) {
        Some(Anchor::Epub { start, .. }) => Some(json!({"point":start})),
        _ => None,
    };
    let mut response = (
        json!({"index":index,"restored":saved.is_some(),"focus":focus}),
        initial.image().map_err(error)?,
    );
    drop(initial);
    drop(image);
    loop {
        let (command, image) = receive(response.0, response.1).await;
        response = match command {
            Command::Render {
                frame,
                index,
                layout,
                focus,
            } => {
                let (mut body, pixels) = book.render(frame, index, layout, focus, diagnostics)?;
                body["diagnostics"] = json!(diagnostics);
                (body, pixels)
            }
            Command::Confirm { frame } => {
                let reader = &mut book.reader;
                let Some(pending) = reader
                    .view(view, 0)
                    .and_then(|v| v.pending())
                    .filter(|p| p.pixels == frame)
                else {
                    response = (json!({"stale":true}), vec![]);
                    continue;
                };
                let id = pending.id;
                let progress = reader
                    .confirm_progress(view, id, &mut writer, 0)
                    .map_err(error)?
                    .ok_or("unconfirmed")?;
                let mut store = journal(&scope, &image)?;
                let saved = store.save_progress(Public, &progress).map_err(error)?;
                let mut body = book.overlays(&queue);
                body["saved"] = json!(saved);
                (body, store.image().map_err(error)?)
            }
            Command::Query { frame, text } => {
                let (layer, _) = book.pdf(frame).ok_or("no text layer")?;
                let ranges = layer.search(&text);
                (
                    json!({"range":ranges.first(),"matches":ranges.len()}),
                    vec![],
                )
            }
            Command::Hit { frame, point } => {
                let (layer, viewport) = book.pdf(frame).ok_or("no text layer")?;
                let p = viewport.to_user(point, [0, 0]);
                let hit = layer.hit_test(p);
                (json!({"range":hit.map(|i|i..i+1),"point":p}), vec![])
            }
            Command::Highlight {
                frame,
                selection,
                nonce,
            } => {
                let id = book
                    .reader
                    .view(view, 0)
                    .and_then(|v| v.displayed())
                    .filter(|p| p.pixels == frame)
                    .ok_or("stale selection")?
                    .id;
                let locator = book.selection(frame, selection)?;
                let note_id = format!("{:x}", Sha256::digest(locator.encode().map_err(error)?));
                if queue.state(&note_id).is_some() {
                    let mut body = book.overlays(&queue);
                    body["existing"] = json!(true);
                    response = (body, vec![]);
                    continue;
                }
                let edit = Edit {
                    operation_id: nonce,
                    note_id,
                    expected_version: 0,
                    user_input: String::new(),
                };
                if !book
                    .reader
                    .highlight(view, id, locator, edit, &mut queue, 0)
                    .map_err(error)?
                {
                    return Err("unmapped selection".into());
                }
                let mut store = journal(&scope, &image)?;
                receipt = Some(
                    store
                        .apply(Public, queue.pending()[0].clone())
                        .map_err(error)?,
                );
                (json!({}), store.image().map_err(error)?)
            }
            Command::Acknowledge => {
                let r = receipt.take().ok_or("no receipt")?;
                if !queue.acknowledge(&r) {
                    return Err("mismatched receipt".into());
                }
                let mut body = book.overlays(&queue);
                body["conflict"] = json!(matches!(
                    queue.state(&r.note_id),
                    Some(SaveState::Conflict { .. })
                ));
                (body, vec![])
            }
            Command::Close => {
                book.reader.invalidate(Event::Close);
                reply(json!({"reserved":book.reader.reserved().total()}), &[]);
                return Ok(());
            }
            _ => return Err("invalid command".into()),
        };
    }
}
