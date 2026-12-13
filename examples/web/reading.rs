use crate::{receive, reply};
use hebi::{
    epub::{cfi::Index, publication::Progression},
    locator::{Anchor, Bias, Context, EpubPoint, Identity, Locator, Resolution},
    pdf::{
        Bootstrap, Page,
        graphics::{
            Viewport,
            glyphs::{Extraction, TextLayer},
        },
    },
    raster::{Format, Layout, Surface},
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

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Command {
    Open {
        name: String,
    },
    Start,
    Render {
        frame: u32,
        index: usize,
        layout: LayoutOptions,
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
    pdf: Option<TextLayer>,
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
            ) if here.occurrence == start.occurrence && here.resource == start.resource => {
                Some(json!({"start":start,"end":end}))
            }
            (Anchor::Pdf { .. }, Anchor::Pdf { .. }) => {
                Some(json!(self.pdf.as_ref()?.range(anchor)?))
            }
            _ => None,
        }
    }
}

struct Book<'a> {
    reader: Reader<u32, Hits>,
    content: Content<'a>,
    view: ViewId,
    chapter: Option<Box<ChapterInput>>,
    viewport: Option<Viewport>,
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
        let result = (|| match self.content.read(&job).map_err(error)? {
            Input::Epub(input) => {
                self.chapter = Some(input);
                let cfi = self.index()?;
                let byte = cfi
                    .text()
                    .find(|ch: char| !ch.is_whitespace())
                    .ok_or("empty chapter")?;
                let start = cfi.point(byte, Bias::After).ok_or("no text")?;
                let position = cfi.anchor(&start, None).ok_or("invalid CFI")?;
                let chapter = self
                    .reader
                    .chapter(view, self.chapter.as_ref().unwrap(), 0)
                    .ok_or("stale chapter")?;
                let texts: Vec<_> = chapter
                    .texts
                    .iter()
                    .map(|t| json!({"path":t.path,"text":t.text}))
                    .collect();
                let body = json!({"occurrence":chapter.occurrence.0,"resource":chapter.path,
                        "xhtml":chapter.xhtml,"texts":texts});
                Ok((
                    body,
                    Vec::new(),
                    Hits {
                        position,
                        pdf: None,
                    },
                ))
            }
            Input::Pdf { pdf, page } => {
                let (body, pixels, hits, viewport) =
                    render_pdf(pdf, page, layout, job.cancellation())?;
                self.viewport = Some(viewport);
                Ok((body, pixels, hits))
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
                Err(e)
            }
        }
    }

    fn text(&mut self, frame: u32) -> Option<&TextLayer> {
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
                .text(frame)
                .and_then(|text| text.locator(identity, range)),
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
) -> Result<(Value, Vec<u8>, Hits, Viewport)> {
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
    let stride = width as usize * 4;
    let mut pixels = Vec::with_capacity(stride * height as usize);
    let rows = 256;
    for y in (0..height).step_by(rows as usize) {
        let tile = Layout {
            width,
            height: (height - y).min(rows),
            stride,
            format: Format::Rgba8,
        };
        let bytes = vec![255; tile.byte_len().map_err(error)?];
        let mut surface = Surface::new(tile, bytes.into())
            .map_err(error)?
            .with_origin([0, y]);
        prepared
            .render(&mut surface, &viewport, cancel)
            .map_err(error)?;
        pixels.extend_from_slice(surface.bytes());
    }
    let glyphs: Vec<_> = text
        .glyphs()
        .iter()
        .map(|glyph| {
            json!({
                "quad":glyph.quad.map(|p|viewport.to_tile(p,[0,0])),"char":glyph.unicode,
                "origin":glyph.origin,"stream":glyph.stream.0,"index":glyph.index
            })
        })
        .collect();
    let xref = pdf.revisions()[0];
    let body = json!({"width":width,"height":height,"dpr":dpr,"rows":rows,"glyphs":glyphs,"page":page.reference.0,
        "header":pdf.header().0,"startxref":xref.0,"physicalXref":pdf.physical(xref).map_err(error)?.0});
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
            pdf: Some(text),
        },
        viewport,
    ))
}

pub async fn run(name: String, bytes: Vec<u8>) -> Result<()> {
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
    let doc = Document::probe(&budget, &source).map_err(error)?;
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
            let links = book.toc(&Cancellation::default()).map_err(error)?;
            let labels: std::collections::HashMap<_, _> = links
                .iter()
                .map(|link| (link.occurrence.0, &link.label))
                .collect();
            let toc: Vec<_> = book
                .reading_order()
                .map(|item| labels.get(&item.id.0))
                .collect();
            json!({"format":"epub","rtl":book.progression()==Progression::Rtl,"pages":toc.len(),"toc":toc})
        }
        Root::Pdf(pages) => json!({"format":"pdf","pages":pages.page_count()}),
    };
    let (Command::Start, image) = receive(json!({"scope":scope,"meta":meta}), vec![]).await else {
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
        reader,
        content,
        view,
        chapter: None,
        viewport: None,
    };
    let mut response = (
        json!({"index":index,"restored":saved.is_some()}),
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
            } => book.render(frame, index, layout)?,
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
                let ranges = book.text(frame).ok_or("no text layer")?.search(&text);
                (
                    json!({"range":ranges.first(),"matches":ranges.len()}),
                    vec![],
                )
            }
            Command::Hit { frame, point } => {
                let p = book.viewport.ok_or("no viewport")?.to_user(point, [0, 0]);
                let hit = book.text(frame).ok_or("no text layer")?.hit_test(p);
                (json!({"range":hit.map(|i|i..i+1)}), vec![])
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
                    response = (json!({"existing":true}), vec![]);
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
