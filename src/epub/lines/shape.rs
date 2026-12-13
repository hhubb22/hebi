//! Pick one face and orientation per extended grapheme. Pass its original
//! scalar index to the shaper so even a many-to-one GSUB keeps both ends.

use super::{
    style::{Block, Orientation, Style, Variant, unquote},
    *,
};
use crate::epub::chapter::Asset;
use crate::font::LIBERATION_SANS;
use rustybuzz::{Direction, Face, GlyphInfo, GlyphPosition, UnicodeBuffer};
use std::collections::BTreeMap;
use ttf_parser::GlyphId;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

struct Outline {
    commands: Arc<[PathCommand]>,
    ink: Option<ttf_parser::Rect>,
}

struct FaceData<'a, 'f> {
    font: Font<'a>,
    face: Face<'f>,
    cache: BTreeMap<u16, Outline>,
}

impl<'a, 'f> FaceData<'a, 'f> {
    fn parse(font: Font<'a>, bytes: &'f [u8]) -> Option<Self> {
        let face = Face::from_slice(bytes, 0)?;
        // Select the outline backend by parsed tables, never by extension.
        face.tables().glyf?;
        face.tables().cmap?;
        face.tables().hmtx?;
        if face.ascender().checked_sub(face.descender())? <= 0 {
            return None;
        }
        Some(Self {
            font,
            face,
            cache: BTreeMap::new(),
        })
    }

    fn covers(&self, grapheme: &str) -> bool {
        let has = |c| {
            matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
                || self
                    .face
                    .glyph_index(c)
                    .is_some_and(|g| g.0 != 0 && g.0 < self.face.number_of_glyphs())
        };
        grapheme.chars().all(has) || grapheme.nfc().all(has)
    }

    fn glyph(&mut self, id: u16, transform: Affine, limits: &mut Limits) -> Result<Glyph> {
        let entry = self.cache.entry(id);
        let outline = match entry {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let gid = GlyphId(id);
                let commands = crate::font::outline(&self.face, gid, limits.commands).map_err(
                    |e| match e {
                        raster::Error::LimitExceeded => Error::LimitExceeded,
                        _ => Error::InvalidFont,
                    },
                )?;
                let ink = if commands.is_empty() {
                    None
                } else {
                    Some(
                        self.face
                            .glyph_bounding_box(gid)
                            .ok_or(Error::InvalidFont)?,
                    )
                };
                e.insert(Outline {
                    commands: commands.into(),
                    ink,
                })
            }
        };
        charge(&mut limits.commands, outline.commands.len())?;
        let ink = outline.ink.map(|b| {
            let [xx, yx, xy, yy, x, y] = transform.0;
            let map = |u: i16, v: i16| {
                [
                    x + xx * u as f64 + xy * v as f64,
                    y + yx * u as f64 + yy * v as f64,
                ]
            };
            let p = map(b.x_min, b.y_min);
            let q = map(b.x_max, b.y_max);
            Rect {
                min: [p[0].min(q[0]), p[1].min(q[1])],
                max: [p[0].max(q[0]), p[1].max(q[1])],
            }
        });
        Ok(Glyph {
            id,
            transform,
            ink,
            commands: outline.commands.clone(),
        })
    }
}

struct Family {
    name: String,
    variant: Variant,
    face: std::result::Result<usize, Substitution>,
}

pub(super) struct Fonts<'a, 'f> {
    families: Vec<Family>,
    faces: Vec<FaceData<'a, 'f>>,
    defaults: usize,
    bytes: usize,
}

#[derive(Clone, Copy, PartialEq)]
struct Form {
    face: usize,
    substitution: Option<Substitution>,
    missing: bool,
    rotated: bool,
    size: f64,
    color: [u8; 4],
}

struct Grapheme<'b> {
    units: Range<usize>,
    text: &'b str,
    form: Form,
}

impl<'a: 'f, 'f> Fonts<'a, 'f> {
    pub(super) fn new(host: Option<&'f [u8]>) -> Result<Self> {
        let mut bytes = 32 << 20;
        let mut faces =
            vec![FaceData::parse(Font::LiberationSans, LIBERATION_SANS).ok_or(Error::InvalidFont)?];
        if let Some(font) = host {
            charge(&mut bytes, font.len())?;
            faces.push(FaceData::parse(Font::Host, font).ok_or(Error::InvalidFont)?);
        }
        Ok(Self {
            families: Vec::new(),
            defaults: faces.len(),
            faces,
            bytes,
        })
    }

    pub(super) fn register(
        &mut self,
        name: &str,
        variant: Variant,
        asset: Option<&'a Asset>,
    ) -> Result<()> {
        if self.families.len() == 32 {
            return Err(Error::LimitExceeded);
        }
        let face = if let Some(asset) = asset {
            charge(&mut self.bytes, asset.bytes.len())?;
            FaceData::parse(Font::Embedded(&asset.path), &asset.bytes)
                .map(|data| {
                    self.faces.push(data);
                    self.faces.len() - 1
                })
                .ok_or(Substitution::UnsupportedFont)
        } else {
            Err(Substitution::UnavailableFamily)
        };
        self.families.push(Family {
            name: name.to_owned(),
            variant,
            face,
        });
        Ok(())
    }

    fn choose(&self, style: Style<'_>, text: &str) -> Form {
        let rotated = style.mode != WritingMode::HorizontalTb
            && match style.orientation {
                Orientation::Mixed => matches!(
                    unicode_vo::char_orientation(text.chars().next().unwrap()),
                    unicode_vo::Orientation::Rotated
                        | unicode_vo::Orientation::TransformedOrRotated
                ),
                Orientation::Upright => false,
                Orientation::Sideways => true,
            };
        let mut form = Form {
            face: 0,
            substitution: None,
            missing: false,
            rotated,
            size: style.size,
            color: style.color,
        };
        let named = style
            .family
            .split(',')
            .map(unquote)
            .filter(|s| !s.is_empty())
            .map(|name| {
                let best = self
                    .families
                    .iter()
                    .rev()
                    .filter(|f| f.name.eq_ignore_ascii_case(name))
                    .min_by_key(|f| {
                        (
                            f.variant.italic != style.variant.italic,
                            f.variant.bold != style.variant.bold,
                        )
                    });
                match best {
                    Some(f) => f.face,
                    None if name.eq_ignore_ascii_case("sans-serif")
                        || name.eq_ignore_ascii_case("Liberation Sans") =>
                    {
                        Ok(0)
                    }
                    None => Err(Substitution::UnavailableFamily),
                }
            });
        for candidate in named.chain((0..self.defaults).map(Ok)) {
            let reason = match candidate {
                Ok(i) if self.faces[i].covers(text) => {
                    form.face = i;
                    return form;
                }
                Ok(_) => Substitution::MissingGlyph,
                Err(reason) => reason,
            };
            form.substitution.get_or_insert(reason);
        }
        // A single bundled replacement, not one box per unsupported scalar.
        form.missing = true;
        form
    }

    pub(super) fn shape(
        &mut self,
        block: &Block<'a, '_>,
        page_start: Option<Position<'_>>,
        limits: &mut Limits,
        cancel: &Cancellation,
    ) -> Result<VecDeque<Draft<'a>>> {
        let mut graphemes = Vec::new();
        let mut start = 0;
        for text in block.text.graphemes(true) {
            check(cancel)?;
            let count = text.chars().count();
            if count > 64 {
                return Err(Error::LimitExceeded);
            }
            let form = self.choose(block.units[start].style, text);
            graphemes.push(Grapheme {
                units: start..start + count,
                text,
                form,
            });
            start += count;
        }
        let mut drafts = VecDeque::new();
        let mut breaks = unicode_linebreak::linebreaks(&block.text).peekable();
        // A newly available font must not ligate unread text with the
        // already-read prefix. Split only at a whole grapheme boundary.
        let split = page_start.and_then(|p| {
            graphemes
                .iter()
                .find(|g| block.units[g.units.end - 1].source.end > p)
                .map(|g| g.units.start)
        });
        for group in graphemes.chunk_by(|a, b| a.form == b.form && Some(b.units.start) != split) {
            for chunk in group.chunks(512) {
                check(cancel)?;
                let form = chunk[0].form;
                let data = &mut self.faces[form.face];
                let ttb = block.mode != WritingMode::HorizontalTb && !form.rotated;
                let mut buffer = UnicodeBuffer::new();
                buffer.set_direction(if ttb {
                    Direction::TopToBottom
                } else {
                    Direction::LeftToRight
                });
                for g in chunk {
                    for c in if form.missing { "\u{fffd}" } else { g.text }.chars() {
                        buffer.add(c, g.units.start as u32);
                    }
                }
                let shaped = rustybuzz::shape(&data.face, &[], buffer);
                let infos = shaped.glyph_infos();
                charge(&mut limits.glyphs, infos.len())?;
                if infos.first().map(|i| i.cluster as usize) != Some(chunk[0].units.start) {
                    return Err(Error::InvalidFont);
                }
                let mut i = 0;
                for glyphs in infos.chunk_by(|a, b| a.cluster == b.cluster) {
                    check(cancel)?;
                    let next = i + glyphs.len();
                    let begin = glyphs[0].cluster as usize;
                    let end = infos
                        .get(next)
                        .map_or(chunk.last().unwrap().units.end, |g| g.cluster as usize);
                    if end <= begin || end > block.units.len() {
                        return Err(Error::InvalidFont);
                    }
                    let byte = block.units[begin].byte;
                    let end_byte = block.units.get(end).map_or(block.text.len(), |u| u.byte);
                    while breaks.next_if(|&(b, _)| b < end_byte).is_some() {}
                    let break_after = if Some(end) == split {
                        Some(BreakOpportunity::Mandatory)
                    } else {
                        breaks.next_if(|&(b, _)| b == end_byte).map(|(_, op)| op)
                    };
                    let source = block.units[begin].source.start..block.units[end - 1].source.end;
                    let positions = &shaped.glyph_positions()[i..next];
                    let mut draft = data.position(form, source, ttb, glyphs, positions, limits)?;
                    draft.space = &block.text[byte..end_byte] == " ";
                    draft.break_after = break_after;
                    drafts.push_back(draft);
                    i = next;
                }
            }
        }
        Ok(drafts)
    }
}

impl<'a> FaceData<'a, '_> {
    fn position(
        &mut self,
        form: Form,
        source: Range<Position<'a>>,
        ttb: bool,
        infos: &[GlyphInfo],
        positions: &[GlyphPosition],
        limits: &mut Limits,
    ) -> Result<Draft<'a>> {
        let scale = form.size / self.face.units_per_em() as f64;
        let leading = self.face.line_gap().max(0) as f64 * 0.5;
        let ascent = (self.face.ascender() as f64 + leading) * scale;
        let descent = (-(self.face.descender() as f64) + leading) * scale;
        let (mut before, mut after) = if ttb {
            (form.size / 2., form.size / 2.)
        } else if form.rotated {
            let half = f64::midpoint(ascent, descent);
            (half, half)
        } else {
            (ascent, descent)
        };
        let mut glyphs = Vec::with_capacity(infos.len());
        let (mut x, mut y) = (0., 0.);
        for (info, pos) in infos.iter().zip(positions) {
            let dx = x + pos.x_offset as f64 * scale;
            let dy = y + pos.y_offset as f64 * scale;
            let transform = if form.rotated {
                // Align the middle of the rotated line box with the vertical origin.
                Affine([0., scale, scale, 0., dy + (descent - ascent) / 2., dx])
            } else {
                Affine([scale, 0., 0., -scale, dx, -dy])
            };
            let glyph = self.glyph(info.glyph_id as u16, transform, limits)?;
            if let Some(ink) = glyph.ink {
                let cross = usize::from(!ttb && !form.rotated);
                before = before.max(-ink.min[cross]);
                after = after.max(ink.max[cross]);
            }
            glyphs.push(glyph);
            x += pos.x_advance as f64 * scale;
            y += pos.y_advance as f64 * scale;
        }
        let advance = if ttb { -y } else { x };
        if advance < 0. {
            return Err(Error::InvalidFont);
        }
        Ok(Draft {
            cluster: Cluster {
                source,
                font: self.font,
                size: form.size,
                color: form.color,
                rotated: form.rotated,
                substitution: form.substitution,
                missing: form.missing || glyphs.iter().any(|g| g.id == 0),
                bounds: Rect::default(),
                glyphs,
            },
            before,
            after,
            space: false,
            advance,
            break_after: None,
        })
    }
}
