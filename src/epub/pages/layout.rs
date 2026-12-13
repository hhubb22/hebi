//! Keep navigation history independent of the evictable, shaped display list.

use super::*;
use lines::{Glyph, Line, Position};
use raster::Affine;
use std::{collections::VecDeque, mem::size_of_val};

pub(super) struct Cluster {
    pub source: Range<Mark>,
    pub mode: WritingMode,
    pub bounds: Rect,
    pub color: [u8; 4],
    pub glyphs: Vec<Glyph>,
}

pub(super) struct Sheet {
    pub clusters: Vec<Cluster>,
    pub local: Affine,
}

pub(super) struct Typeset {
    occurrence: OccurrenceId,
    pub path: Arc<str>,
    pub size: Point,
    pub sheets: Vec<Sheet>,
    pub background: Option<[u8; 4]>,
    pub missing: Arc<Missing>,
    bytes: usize,
}

// A page starts a fresh stacking axis. A writing-mode transition is a
// page break, not an invitation to mix columns and rows in one slice.
fn breaks(lines: &[Line<'_>], size: Point, focus: Option<Position<'_>>) -> Vec<usize> {
    let split = focus.and_then(|p| {
        lines
            .iter()
            .position(|line| line.clusters.last().is_some_and(|c| c.source.end > p))
    });
    let mut starts = vec![0];
    let mut extent = 0.;
    for (i, line) in lines.iter().enumerate() {
        let cross = usize::from(line.mode == WritingMode::HorizontalTb);
        let thickness = line.bounds.max[cross] - line.bounds.min[cross];
        if i > 0
            && (Some(i) == split
                || line.mode != lines[i - 1].mode
                || extent + thickness > size[cross] + 1e-7)
        {
            starts.push(i);
            extent = 0.;
        }
        extent += thickness;
    }
    starts
}

fn local(lines: &[Line<'_>], size: Point) -> Affine {
    let mut min = lines[0].bounds.min;
    let mut max = lines[0].bounds.max;
    for line in lines {
        for i in 0..2 {
            min[i] = min[i].min(line.bounds.min[i]);
            max[i] = max[i].max(line.bounds.max[i]);
        }
    }
    // Even a single oversized cluster must make progress without losing ink
    // merely because the device is narrower than one line or column.
    let scale = (size[0] / (max[0] - min[0]))
        .min(size[1] / (max[1] - min[1]))
        .min(1.);
    let x = if lines[0].mode == WritingMode::VerticalRl {
        size[0] - max[0] * scale
    } else {
        -min[0] * scale
    };
    Affine([scale, 0., 0., scale, x, -min[1] * scale])
}

impl Typeset {
    fn build(cache: &Cache<'_>, id: OccurrenceId, cancel: &Cancellation) -> Result<Self> {
        let options = cache.options;
        let mut omitted = chapter::Omitted::default();
        let (_, mut chapter) = cache.book.prepare_static(id, cancel, &mut omitted)?;
        let fixed = chapter.layout == Layout::PrePaginated;
        let size = if fixed {
            let (w, h) = chapter
                .viewport
                .ok_or(chapter::Error::Unavailable(chapter::Missing::Viewport))?;
            [w, h]
        } else {
            options.size
        }
        .map(f64::from);
        let mut settings = lines::PageSettings {
            fixed,
            ..Default::default()
        };
        if !fixed {
            settings.mode = options.mode;
            if let Some((_, mark)) = cache.focus.as_ref().filter(|(occ, _)| *occ == id) {
                settings.start = Some(Position {
                    path: &mark.path,
                    utf16: mark.utf16,
                });
            }
        }
        let mut missing = Missing {
            css: omitted.css,
            images: omitted.image,
            scripting: omitted.script,
            fallback: omitted.primary,
            resources: std::mem::take(&mut chapter.missing),
            ..Default::default()
        };
        let input = lines::Options {
            width: size[0],
            height: size[1],
            font_size: if fixed { 16. } else { options.font_size },
            fallback: options.fallback,
            limits: options.limits,
        };
        let mut lines = lines::layout_for_pages(&chapter, input, &mut settings, cancel)
            .map_err(Error::Lines)?
            .lines;
        missing.css |= settings.unsupported_css;
        let mut starts = if fixed {
            vec![0]
        } else {
            breaks(&lines, size, settings.start)
        };
        starts.push(lines.len());
        let mut sheets = Vec::with_capacity(starts.len() - 1);
        // Text nodes are visited in order; share each path across its marks.
        let mut path: Arc<[u32]> = Arc::default();
        let mut bytes = size_of::<Self>()
            + size_of::<Missing>()
            + sheets.capacity() * size_of::<Sheet>()
            + chapter.path.len();
        if let Some(chapter::Missing::MediaType(mime)) = &missing.fallback {
            bytes += mime.capacity();
        }
        for (key, reason) in &missing.resources {
            bytes += size_of::<(String, chapter::Missing)>() + key.capacity();
            if let chapter::Missing::MediaType(mime) = reason {
                bytes += mime.capacity();
            }
        }
        for pair in starts.windows(2) {
            check(cancel)?;
            let group = &mut lines[pair[0]..pair[1]];
            let local = if fixed || group.is_empty() {
                Affine::IDENTITY
            } else {
                local(group, size)
            };
            let count = group.iter().map(|l| l.clusters.len()).sum();
            let mut clusters = Vec::with_capacity(count);
            bytes += clusters.capacity() * size_of::<Cluster>();
            for line in group {
                for c in line.clusters.drain(..) {
                    let mut mark = |p: Position<'_>| {
                        if path.as_ref() != p.path {
                            path = Arc::from(p.path);
                            bytes += size_of_val(p.path) + 2 * size_of::<usize>();
                        }
                        Mark {
                            path: path.clone(),
                            utf16: p.utf16,
                        }
                    };
                    let source = mark(c.source.start)..mark(c.source.end);
                    missing.glyphs |= c.missing;
                    missing.substituted_font |= c.substitution.is_some();
                    bytes += c.glyphs.capacity() * size_of::<Glyph>();
                    for g in &c.glyphs {
                        // Count shared outlines on each use, never undercharge them.
                        bytes += size_of_val(g.commands.as_ref()) + 2 * size_of::<usize>();
                    }
                    clusters.push(Cluster {
                        source,
                        mode: line.mode,
                        bounds: c.bounds,
                        color: c.color,
                        glyphs: c.glyphs,
                    });
                }
            }
            sheets.push(Sheet { clusters, local });
        }
        check(cancel)?;
        Ok(Self {
            occurrence: id,
            path: Arc::from(chapter.path.as_str()),
            size,
            sheets,
            background: settings.background,
            missing: Arc::new(missing),
            bytes,
        })
    }

    fn boundary(&self, ordinal: usize, slot: Slot) -> Boundary {
        let clusters = &self.sheets[ordinal].clusters;
        let source = clusters
            .first()
            .zip(clusters.last())
            .map(|(a, b)| a.source.start.clone()..b.source.end.clone());
        Boundary {
            occurrence: self.occurrence,
            slot,
            source,
            ordinal,
            last: ordinal + 1 == self.sheets.len(),
        }
    }
}

pub(super) struct Cache<'a> {
    pub book: &'a Publication<'a, 'a>,
    pub options: Options<'a>,
    pub bytes: usize,
    focus: Option<(OccurrenceId, Mark)>,
    layouts: VecDeque<Arc<Typeset>>,
    // Only compact navigation entries for the chapter at the discovery front.
    upcoming: VecDeque<Boundary>,
}

impl<'a> Cache<'a> {
    pub fn new(
        book: &'a Publication<'a, 'a>,
        options: Options<'a>,
        focus: Option<(OccurrenceId, Mark)>,
    ) -> Self {
        Self {
            book,
            options,
            focus,
            bytes: 0,
            layouts: VecDeque::new(),
            upcoming: VecDeque::new(),
        }
    }

    pub fn trim(&mut self, limit: usize) {
        while self.bytes > limit {
            self.bytes -= self.layouts.pop_front().unwrap().bytes;
        }
    }

    pub fn load(&mut self, id: OccurrenceId, cancel: &Cancellation) -> Result<Arc<Typeset>> {
        check(cancel)?;
        if let Some(i) = self.layouts.iter().position(|l| l.occurrence == id) {
            let layout = self.layouts.remove(i).unwrap();
            self.layouts.push_back(layout.clone());
            return Ok(layout);
        }
        let layout = Arc::new(Typeset::build(self, id, cancel)?);
        if let Some(left) = self.options.cache_bytes.checked_sub(layout.bytes) {
            self.trim(left);
            self.bytes += layout.bytes;
            self.layouts.push_back(layout.clone());
        }
        Ok(layout)
    }

    fn paired(&self, item: &Occurrence) -> bool {
        let [w, h] = self.options.size;
        self.options.spreads
            && w >= 2
            && item.layout == Layout::PrePaginated
            && item.slot != Some(Slot::Center)
            && match item.spread {
                Spread::None => false,
                Spread::Landscape => w > h,
                Spread::Portrait => w <= h,
                Spread::Auto | Spread::Both => true,
            }
    }

    pub fn successor(
        &mut self,
        from: &[Boundary],
        cancel: &Cancellation,
    ) -> Result<Option<Screen>> {
        if let Some(next) = self.upcoming.pop_front() {
            return Ok(Some(vec![next]));
        }
        let start = from.last().map_or(0, |b| b.occurrence.0 + 1);
        let mut order = self.book.spine()[start..].iter().filter(|item| item.linear);
        let Some(first) = order.next() else {
            return Ok(None);
        };
        let layout = self.load(first.id, cancel)?;
        if !self.paired(first) {
            self.upcoming
                .extend((1..layout.sheets.len()).map(|i| layout.boundary(i, Slot::Center)));
            return Ok(Some(vec![layout.boundary(0, Slot::Center)]));
        }
        let (leading, trailing) = match self.book.progression() {
            Progression::Rtl => (Slot::Right, Slot::Left),
            _ => (Slot::Left, Slot::Right),
        };
        let slot = first.slot.unwrap_or(leading);
        let mut screen = vec![layout.boundary(0, slot)];
        if slot == leading
            && let Some(second) = order.next()
            && self.paired(second)
            && second.slot.unwrap_or(trailing) == trailing
        {
            screen.push(self.load(second.id, cancel)?.boundary(0, trailing));
        }
        Ok(Some(screen))
    }
}
