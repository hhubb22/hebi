//! One pinned snapshot, navigation queue and native sidecar per open window.
use super::{Receiver, Reply, Sender, fresh};
use hebi::{
    epub::{cfi::Index, chapter::Chapter, publication::Progression},
    locator::{Anchor, Context, EpubPoint, Identity, Locator, PdfPoint, Resolution},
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
    sidecar::{Access::Public, Edit, FileStore, Geometry, ProgressWriter, SaveState, Scope},
    source::{Cancellation, MemorySource},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, ops::Range, path::PathBuf};

#[path = "../pdf_details.rs"]
mod metadata;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum Command {
    Open {
        path: String,
        store: PathBuf,
    },
    Render {
        index: usize,
        scale: f64,
        rotation: u16,
        #[serde(default)]
        fragment: Option<String>,
    },
    Resource {
        key: String,
    },
    Tile {
        y: u32,
    },
    Confirm,
    Revoke,
    Hit {
        point: [f64; 2],
    },
    Highlight {
        selection: Selection,
        nonce: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Selection {
    Epub { start: EpubPoint, end: EpubPoint },
    Pdf(Range<usize>),
}

fn reply(body: Value) -> Option<Reply> {
    let bytes = serde_json::to_vec(&body).ok()?.into_boxed_slice();
    (bytes.len() <= super::LIMIT).then_some(Reply { bytes, tile: None })
}

fn resume(root: &Root<'_>, saved: &Locator, identity: &Identity) -> Option<usize> {
    let cancel = Cancellation::default();
    match (root, &saved.anchor) {
        (Root::Epub(book), Anchor::Epub { start, .. }) => {
            let candidates = book.cfi_candidates(saved, identity, &cancel).ok()?;
            if !matches!(saved.resolve(identity, &candidates), Resolution::Exact(_)) {
                return None;
            }
            book.reading_order()
                .position(|item| item.id.0 == start.occurrence as usize)
        }
        (Root::Pdf(tree), Anchor::Pdf { start, .. }) if saved.identity == *identity => {
            (0..tree.page_count()).find(|&i| {
                tree.page(i, &cancel)
                    .is_ok_and(|p| p.reference == start.page)
            })
        }
        _ => None,
    }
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
            ) if here.occurrence == start.occurrence && here.resource == start.resource => {
                Some(json!({"start":start,"end":end}))
            }
            (Anchor::Pdf { .. }, Anchor::Pdf { .. }) => {
                Some(json!(self.pdf.as_ref()?.0.range(anchor)?))
            }
            _ => None,
        }
    }
}

const ROWS: u32 = 128;

enum Mount {
    Epub(Box<ChapterInput>),
    Pdf(Vec<Surface>),
}

struct Book<'a> {
    reader: Reader<u64, Hits>,
    content: Content<'a>,
    view: ViewId,
    store: FileStore,
    writer: ProgressWriter,
    frame: u64,
    mount: Option<Mount>,
}

impl Book<'_> {
    fn chapter(&mut self) -> Option<&Chapter> {
        let Mount::Epub(input) = self.mount.as_ref()? else {
            return None;
        };
        self.reader.chapter(self.view, input, 0)
    }

    fn index(&mut self) -> Option<Index<'_>> {
        let Root::Epub(book) = self.reader.root(&self.content, 0)? else {
            return None;
        };
        let Mount::Epub(input) = self.mount.as_ref()? else {
            return None;
        };
        let chapter = self.reader.chapter(self.view, input, 0)?;
        Index::new(book, chapter, &Cancellation::default()).ok()
    }

    fn render(
        &mut self,
        index: usize,
        scale: f64,
        rotation: u16,
        fragment: Option<String>,
    ) -> Option<Reply> {
        let view = self.view;
        if !self.reader.navigate(view, Navigate::GoTo(index)) {
            if self.reader.view(view, 0)?.target_index()? != index {
                return None;
            }
            self.reader.navigate(view, Navigate::Redraw);
        }
        self.mount = None;
        self.frame = 0;
        let cost = Reservation {
            input: 16 << 20,
            workspace: 64 << 20,
            output: 32 << 20,
            in_flight: 48 << 20,
        };
        let job = self.reader.dispatch(view, cost, 0).ok()??;
        let frame = fresh();
        let result = (|| {
            let (mut body, hits) = match self.content.read(&job).ok()? {
                Input::Epub(input) => {
                    self.mount = Some(Mount::Epub(input));
                    let Root::Epub(book) = self.reader.root(&self.content, 0)? else {
                        return None;
                    };
                    let Some(Mount::Epub(input)) = self.mount.as_ref() else {
                        return None;
                    };
                    let chapter = self.reader.chapter(view, input, 0)?;
                    let (position, focus) = match fragment.as_deref().filter(|s| !s.is_empty()) {
                        Some(id) => {
                            if chapter.texts.iter().any(|t| !t.text.trim().is_empty()) {
                                let cfi = Index::new(book, chapter, job.cancellation()).ok()?;
                                let start = cfi.fragment_point(id)?;
                                let anchor = cfi.anchor(&start, None)?;
                                (anchor, Some(start))
                            } else if chapter.fragments.contains_key(id) {
                                (book.reading_start(chapter, job.cancellation()).ok()?, None)
                            } else {
                                return None;
                            }
                        }
                        None => (book.reading_start(chapter, job.cancellation()).ok()?, None),
                    };
                    let texts: Vec<_> = chapter
                        .texts
                        .iter()
                        .map(|t| json!({"path":t.path,"text":t.text}))
                        .collect();
                    let links: Vec<_> = chapter
                        .links
                        .iter()
                        .map(|link| {
                            book.reading_order()
                                .position(|item| item.id == link.occurrence)
                                .map(|index| json!({"index":index,"fragment":link.fragment}))
                        })
                        .collect();
                    let assets: BTreeMap<_, _> = chapter
                        .assets
                        .iter()
                        .map(|(key, a)| (key, &a.media_type))
                        .collect();
                    let body = json!({"assets":assets, "chapter":{"occurrence":chapter.occurrence.0,
                        "resource":chapter.path, "texts":texts, "links":links, "focus":focus}});
                    (
                        body,
                        Hits {
                            position,
                            pdf: None,
                        },
                    )
                }
                Input::Pdf { pdf, page } => {
                    let (body, hits, tiles) =
                        render_pdf(pdf, page, scale, rotation, job.cancellation())?;
                    self.mount = Some(Mount::Pdf(tiles));
                    (body, hits)
                }
            };
            body["frame"] = json!(frame);
            Some((reply(body)?, hits))
        })();
        let Some((body, hits)) = result else {
            self.reader.complete(&job, None, 0);
            return None;
        };
        if !self.reader.complete(&job, Some((frame, hits)), 0) {
            return None;
        }
        self.frame = frame;
        Some(body)
    }

    fn highlight(&mut self, selection: Selection, nonce: String) -> Option<()> {
        let identity = self.reader.identity().clone();
        let shown = self.reader.view(self.view, 0)?.displayed()?;
        if shown.pixels != self.frame {
            return None;
        }
        let id = shown.id;
        let locator = match selection {
            Selection::Epub { start, end } => {
                let cfi = self.index()?;
                cfi.locator(identity, cfi.anchor(&start, Some(&end))?, true)?
            }
            Selection::Pdf(range) => shown.geometry.pdf.as_ref()?.0.locator(identity, range)?,
        };
        let edit = Edit {
            operation_id: nonce.clone(),
            note_id: nonce,
            expected_version: 0,
            user_input: String::new(),
        };
        let mut queue = self.store.queue(Public).ok()?;
        if !self
            .reader
            .highlight(self.view, id, locator, edit, &mut queue, 0)
            .ok()?
        {
            return None;
        }
        let receipt = self
            .store
            .commit(Public, queue.pending().first()?.clone())
            .ok()?;
        (queue.acknowledge(&receipt)
            && matches!(queue.state(&receipt.note_id), Some(SaveState::Saved { .. })))
        .then_some(())
    }

    fn overlays(&mut self, saved: bool) -> Option<Reply> {
        // Reload the committed head, including notes saved by the other window.
        let queue = self.store.queue(Public).ok()?;
        let mut marks = vec![];
        for id in queue.note_ids() {
            if let Some(p) = self.reader.project(self.view, &queue, id, 0)
                && let Some(mark) = self.reader.overlay(self.view, &queue, &p, 0)
            {
                marks.push(mark.clone());
            }
        }
        reply(json!({"saved":saved,"marks":marks,"count":queue.note_ids().count()}))
    }

    fn call(&mut self, frame: u64, command: Command) -> Option<Reply> {
        if frame != self.frame {
            return None;
        }
        if let Command::Render {
            index,
            scale,
            rotation,
            fragment,
        } = command
        {
            return self.render(index, scale, rotation, fragment);
        }
        if frame == 0 {
            return None;
        }
        let view = self.reader.view(self.view, 0)?;
        let active = view.pending().or_else(|| view.displayed())?;
        if active.pixels != frame {
            return None;
        }
        match command {
            Command::Resource { key } => {
                let chapter = self.chapter()?;
                let bytes = if key == "chapter" {
                    chapter.xhtml.as_bytes()
                } else {
                    &chapter.assets.get(&key)?.bytes
                };
                Some(Reply {
                    bytes: bytes.into(),
                    tile: None,
                })
            }
            Command::Tile { y } if y.is_multiple_of(ROWS) => {
                let Mount::Pdf(tiles) = self.mount.as_ref()? else {
                    return None;
                };
                let tile = tiles.get((y / ROWS) as usize)?;
                Some(Reply {
                    bytes: tile.bytes().into(),
                    tile: Some(tile.layout()),
                })
            }
            Command::Revoke => {
                let session = self.reader.session();
                let event = Event::Revoked {
                    instance: session.instance()?,
                    generation: session.generation(),
                };
                self.reader.invalidate(event)?;
                self.mount = None;
                reply(json!({"revoked":true}))
            }
            Command::Confirm => {
                let id = view.pending()?.id;
                let progress = self
                    .reader
                    .confirm_progress(self.view, id, &mut self.writer, 0)
                    .ok()??;
                self.overlays(self.store.save_progress(Public, &progress).ok()?)
            }
            Command::Hit { point } if view.pending().is_none() => {
                let (text, viewport) = view.hit_geometry()?.pdf.as_ref()?;
                let hit = text.hit_test(viewport.to_user(point, [0, 0]));
                reply(json!({"hit":hit}))
            }
            Command::Highlight { selection, nonce } => {
                self.highlight(selection, nonce)?;
                self.overlays(true)
            }
            _ => None,
        }
    }
}

fn render_pdf(
    pdf: &Bootstrap<'_>,
    mut page: Page,
    scale: f64,
    rotation: u16,
    cancel: &Cancellation,
) -> Option<(Value, Hits, Vec<Surface>)> {
    page.rotation = (page.rotation + rotation % 360) % 360;
    let viewport = Viewport::new(&page, scale, 1.).ok()?;
    let [width, height] = viewport.size().map(|n| n.ceil() as u32);
    if width.max(height) > 8192 || width * height > 8 << 20 {
        return None;
    }
    let (list, text) = pdf.glyphs(&page, Extraction::Allowed, cancel).ok()?;
    let prepared = pdf.prepare_page(&page, list, cancel).ok()?;
    let mut tiles = vec![];
    for y in (0..height).step_by(ROWS as usize) {
        let layout = Layout {
            width,
            height: ROWS.min(height - y),
            stride: width as usize * 4,
            format: Format::Rgba8,
        };
        let bytes = vec![255; layout.byte_len().ok()?];
        let mut tile = Surface::new(layout, bytes.into()).ok()?.with_origin([0, y]);
        prepared.render(&mut tile, &viewport, cancel).ok()?;
        tiles.push(tile);
    }
    let glyphs: Vec<_> = text
        .glyphs()
        .iter()
        .map(|g| {
            json!({
                "quad":g.quad.map(|p|viewport.to_tile(p,[0,0])),"letter":g.unicode,
                "origin":g.origin,"stream":g.stream.0,"index":g.index,"mcid":g.marked.map(|m|m.mcid)
            })
        })
        .collect();
    let xref = *pdf.revisions().first()?;
    let body = json!({"width":width,"height":height,"rows":ROWS,"glyphs":glyphs,"page":page.reference.0,
        "matrix":viewport.transform().0,"details":metadata::details(pdf,&page,&prepared,cancel).ok()?,
        "header":pdf.header().0,"startxref":xref.0,"physicalXref":pdf.physical(xref).ok()?.0});
    let position = Anchor::Pdf {
        start: PdfPoint {
            page: page.reference,
            destination: None,
            quads: vec![],
            structure: None,
            mcid: None,
            glyph: None,
        },
        end: None,
    };
    Some((
        body,
        Hits {
            position,
            pdf: Some((text, viewport)),
        },
        tiles,
    ))
}

pub(super) fn run(
    path: String,
    store: PathBuf,
    requests: Receiver<(u64, Command)>,
    replies: Sender<Option<Reply>>,
) -> Option<bool> {
    let cancel = Cancellation::default();
    let source = MemorySource::from_file(&path, 32 << 20, &cancel).ok()?;
    let mut budget = BudgetedSession::new(256 << 20, 96 << 20);
    let cost = |_| Reservation {
        input: 32 << 20,
        workspace: 32 << 20,
        ..Default::default()
    };
    let probe = budget.step(Event::Open { source: 1 }, cost).ok()?.effect?;
    let document = Document::probe(&budget, &source).ok()?;
    let _ = budget
        .step(Event::Complete(probe.id, Outcome::Public), cost)
        .ok()?;
    let (mut reader, content) = document.load(budget, path, None, None, 0).ok()?;
    let hash = reader.verify_revision(0).ok()??.run(&content);
    reader.bind_revision(hash, 0).ok()?;
    let scope = Scope {
        user_id: "local".into(),
        identity: reader.identity().clone(),
    };
    let store = FileStore::open(store, scope).ok()?;
    let root = reader.root(&content, 0)?;
    let saved = store.progress(Public).ok()?;
    let index = match &saved {
        Some(locator) => resume(root, locator, reader.identity())?,
        None => 0,
    };
    let (epub, rtl, toc): (_, _, Vec<_>) = match root {
        Root::Epub(book) => {
            let mut links = BTreeMap::new();
            for link in book.toc(&cancel).ok()? {
                links.entry(link.occurrence.0).or_insert(link.label);
            }
            (
                true,
                book.progression() == Progression::Rtl,
                book.reading_order()
                    .map(|item| links.get(&item.id.0).cloned())
                    .collect(),
            )
        }
        Root::Pdf(tree) => (false, false, vec![None; tree.page_count()]),
    };
    if !(1..=4096).contains(&toc.len()) {
        return None;
    }
    let meta = reply(json!({"epub":epub,"rtl":rtl,"toc":toc,"index":index,
        "restored":saved.is_some(),"revision":reader.identity().revision}))?;
    let view = reader.attach(0)?;
    let writer = store.start_progress(Public).ok()?;
    let mut book = Book {
        reader,
        content,
        view,
        store,
        writer,
        frame: 0,
        mount: None,
    };
    replies.send(Some(meta)).ok()?;
    for (frame, request) in requests {
        replies.send(book.call(frame, request)).ok()?;
    }
    book.reader.invalidate(Event::Close);
    Some(book.reader.reserved().total() == 0)
}
