//! Single-byte PDF rendering fonts. Text extraction and shaping are separate.
mod encoding;

use super::{Bootstrap, Budget, Cancellation, Cursor, Dict, Error, Result, Stream, pages};
use crate::font::LIBERATION_SANS;
use crate::raster::{self, Affine, PathCommand};
use encoding::Encoding;
use pdfrum_common::kurbo::{PathEl, Point};
use pdfrum_common::{DiagKind, Diagnostics};
use pdfrum_type1::Type1Font;
use std::borrow::Cow;
use ttf_parser::{Face, GlyphId};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Per program, after PDF stream decoding and before parsing the font.
    pub program_bytes: usize,
    /// Per glyph, including moves and closes. Also capped by the CPU rasterizer.
    pub glyph_commands: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            program_bytes: 4 * 1024 * 1024,
            glyph_commands: 16_384,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    EmbeddedType1,
    EmbeddedTrueType,
    Substitute {
        requested: &'static str,
        actual: &'static str,
    },
}

#[derive(Debug, PartialEq)]
pub struct Glyph {
    /// CharStrings declaration index for Type 1, sfnt glyph index for TrueType.
    pub id: u16,
    /// A missing mapping selects .notdef; an ordinary space is not missing.
    pub missing: bool,
    /// Horizontal PDF advance in thousandths of a text-space unit, even if missing.
    pub width: f64,
    /// Font program advance in design units; never overrides a PDF width.
    pub design_advance: f64,
    /// All contours together, in y-up design units. Skip drawing an empty path.
    pub path: Vec<PathCommand>,
}

enum Program {
    Type1(Box<Type1Font>),
    TrueType(Cow<'static, [u8]>),
}

pub struct Font {
    program: Program,
    encoding: Encoding,
    widths: Option<Box<[f64; 256]>>,
    matrix: Affine,
    /// Descent and ascent in em units for the text selection cell.
    pub(super) vertical: [f64; 2],
    has_to_unicode: bool,
    commands: usize,
}

impl Font {
    pub fn source(&self) -> Source {
        match &self.program {
            Program::Type1(_) => Source::EmbeddedType1,
            Program::TrueType(Cow::Owned(_)) => Source::EmbeddedTrueType,
            Program::TrueType(Cow::Borrowed(_)) => Source::Substitute {
                requested: "Helvetica",
                actual: "LiberationSans",
            },
        }
    }

    /// Maps path coordinates into text space, before text size and page transforms.
    pub fn font_matrix(&self) -> Affine {
        self.matrix
    }

    /// Use the same encoding and Differences as glyph selection. An explicit
    /// ToUnicode has priority; do not invent a reading for an unsupported CMap.
    pub(super) fn unicode(&self, code: u8) -> Option<char> {
        if self.has_to_unicode {
            return None;
        }
        let name = self.encoding.name(code, &self.program)?;
        pdfrum_type1::unicode_from_glyph_name(name)
    }

    /// Resolve one original string byte, not a Unicode scalar or a glyph id.
    pub fn glyph(&self, code: u8) -> Result<Glyph> {
        let name = self.encoding.name(code, &self.program);
        let (id, missing, design_advance, path) = match &self.program {
            Program::Type1(font) => {
                let notdef = font.name_to_gid(".notdef").ok_or(Error::Invalid)?;
                let gid = name.and_then(|n| font.name_to_gid(n)).unwrap_or(notdef);
                let mut diagnostics = Diagnostics::with_limit(1);
                let (curve, advance) = font
                    .outline_with_diagnostics(gid, &mut diagnostics)
                    .ok_or(Error::Invalid)?;
                if curve.elements().len() > self.commands {
                    return Err(Error::Limit);
                }
                // The interpreter retains partial paths on abort. Do not draw them.
                if !diagnostics.is_empty() || !advance.is_finite() || !curve.is_finite() {
                    return Err(Error::Invalid);
                }
                let point = |p: Point| [p.x, p.y];
                let path = curve
                    .into_elements()
                    .into_iter()
                    .map(|element| match element {
                        PathEl::MoveTo(p) => PathCommand::MoveTo(point(p)),
                        PathEl::LineTo(p) => PathCommand::LineTo(point(p)),
                        PathEl::QuadTo(a, p) => PathCommand::QuadTo(point(a), point(p)),
                        PathEl::CurveTo(a, b, p) => {
                            PathCommand::CubicTo(point(a), point(b), point(p))
                        }
                        PathEl::ClosePath => PathCommand::Close,
                    })
                    .collect();
                (gid.0, gid == notdef, f64::from(advance), path)
            }
            Program::TrueType(bytes) => {
                let face = Face::parse(bytes, 0).map_err(|_| Error::Invalid)?;
                let gid = self
                    .encoding
                    .truetype_gid(&face, code, name)?
                    .unwrap_or(GlyphId(0));
                if gid.0 >= face.number_of_glyphs() {
                    return Err(Error::Invalid);
                }
                let advance = face.glyph_hor_advance(gid).ok_or(Error::Invalid)?;
                let path =
                    crate::font::outline(&face, gid, self.commands).map_err(
                        |error| match error {
                            raster::Error::LimitExceeded => Error::Limit,
                            _ => Error::Invalid,
                        },
                    )?;
                (gid.0, gid.0 == 0, f64::from(advance), path)
            }
        };
        let width = match &self.widths {
            Some(widths) => widths[usize::from(code)],
            // Legacy Helvetica without Widths. Its Latin widths agree with the
            // rounded substitute metrics except for these standard glyphs.
            None if missing => 0.,
            None => match name {
                Some("periodcentered") => 278.,
                Some("macron") => 333.,
                Some("divide" | "plusminus") => 584.,
                Some("mu") => 556.,
                _ => (design_advance * self.matrix.0[0] * 1000.).round(),
            },
        };
        Ok(Glyph {
            id,
            missing,
            design_advance,
            width,
            path,
        })
    }
}

// Share the object-stream budget across all indirect font attributes.
struct Reader<'a, 'src> {
    pdf: &'a Bootstrap<'src>,
    cancel: &'a Cancellation,
    budget: Budget,
    metadata_bytes: usize,
}

impl Bootstrap<'_> {
    /// Open a font in page or Form resources. `name` includes the slash, e.g. `/F1`.
    pub fn simple_font(
        &self,
        resources: &[u8],
        name: &[u8],
        limits: Limits,
        cancel: &Cancellation,
    ) -> Result<Font> {
        cancel.check()?;
        self.security.key()?;
        if resources.len() > self.limits.section_bytes {
            return Err(Error::Limit);
        }
        let mut reader = Reader {
            pdf: self,
            cancel,
            budget: Budget::new(self.limits),
            metadata_bytes: self.limits.decoded_bytes,
        };
        let resources = Cursor(resources).dict()?;
        let fonts = reader.get(&resources, b"/Font", b"null")?;
        let raw = reader.get(&Cursor(&fonts).dict()?, name, b"null")?;
        let font = reader.read(&Cursor(&raw).dict()?, limits)?;
        cancel.check()?;
        Ok(font)
    }
}

impl Reader<'_, '_> {
    fn resolve(&mut self, value: &[u8]) -> Result<Vec<u8>> {
        self.cancel.check()?;
        let bytes = self
            .pdf
            .resolve_from(value, None, &mut self.budget, self.cancel)?;
        self.metadata_bytes = self
            .metadata_bytes
            .checked_sub(bytes.len())
            .ok_or(Error::Limit)?;
        Ok(bytes)
    }

    fn get(&mut self, dict: &Dict<'_>, key: &[u8], default: &[u8]) -> Result<Vec<u8>> {
        let Some(raw) = dict.get(key) else {
            return Ok(default.to_vec());
        };
        let value = self.resolve(raw)?;
        Ok(if value == b"null" {
            default.to_vec()
        } else {
            value
        })
    }

    fn read(&mut self, font: &Dict<'_>, limits: Limits) -> Result<Font> {
        if self.get(font, b"/Type", b"null")? != b"/Font" {
            return Err(Error::Invalid);
        }
        let type1 = match self.get(font, b"/Subtype", b"null")?.as_slice() {
            b"/Type1" => true,
            b"/TrueType" => false,
            b"null" => return Err(Error::Invalid),
            _ => return Err(Error::Unsupported),
        };
        let base = self.get(font, b"/BaseFont", b"null")?;
        if !base.starts_with(b"/") || base.len() == 1 {
            return Err(Error::Invalid);
        }
        let descriptor = self.get(font, b"/FontDescriptor", b"<<>>")?;
        let descriptor = Cursor(&descriptor).dict()?;
        let file = |key: &[u8]| descriptor.get(key).filter(|&v| v != b"null");
        let stream = match (
            type1,
            file(b"/FontFile"),
            file(b"/FontFile2"),
            file(b"/FontFile3"),
        ) {
            (_, _, _, Some(_)) => return Err(Error::Unsupported),
            (true, Some(raw), None, None) | (false, None, Some(raw), None) => {
                let id = pages::reference(&mut Cursor(raw))?;
                Some(self.pdf.stream(id, self.cancel)?)
            }
            (true, None, None, None) if base == b"/Helvetica" => None,
            (_, None, None, None) => return Err(Error::Unsupported),
            _ => return Err(Error::Invalid),
        };
        if stream
            .as_ref()
            .map_or(LIBERATION_SANS.len(), |s| s.data.len())
            > limits.program_bytes
        {
            return Err(Error::Limit);
        }
        let widths = self.widths(font, &descriptor, stream.is_none())?;
        let flags = Cursor(&self.get(&descriptor, b"/Flags", b"0")?).number()?;
        let (program, matrix) = match stream {
            Some(stream) if type1 => self.type1(stream)?,
            other => {
                let bytes = match other {
                    Some(stream) => {
                        let dict = Cursor(&stream.dictionary).dict()?;
                        let length = self.get(&dict, b"/Length1", b"null")?;
                        if Cursor(&length).number()? != stream.data.len() as u64 {
                            return Err(Error::Invalid);
                        }
                        Cow::Owned(stream.data)
                    }
                    None => Cow::Borrowed(LIBERATION_SANS),
                };
                if bytes.starts_with(b"OTTO") || bytes.starts_with(b"ttcf") {
                    return Err(Error::Unsupported);
                }
                let face = Face::parse(&bytes, 0).map_err(|_| Error::Invalid)?;
                let tables = face.tables();
                if tables.cmap.is_none() || tables.glyf.is_none() || tables.hmtx.is_none() {
                    return Err(Error::Invalid);
                }
                let scale = 1. / f64::from(face.units_per_em());
                (
                    Program::TrueType(bytes),
                    Affine([scale, 0., 0., scale, 0., 0.]),
                )
            }
        };
        let encoding = self.encoding(font, &program, flags & 4 != 0)?;
        let vertical = match (descriptor.get(b"/Descent"), descriptor.get(b"/Ascent")) {
            (Some(d), Some(a)) => [
                pages::real(&self.resolve(d)?)? / 1000.,
                pages::real(&self.resolve(a)?)? / 1000.,
            ],
            _ if base == b"/Helvetica" => [-0.207, 0.718],
            _ => [-0.2, 0.8],
        };
        Ok(Font {
            program,
            matrix,
            encoding,
            widths,
            vertical,
            has_to_unicode: font.get(b"/ToUnicode").is_some_and(|v| v != b"null"),
            commands: limits.glyph_commands.min(16_384),
        })
    }

    fn type1(&mut self, stream: Stream) -> Result<(Program, Affine)> {
        let dict = Cursor(&stream.dictionary).dict()?;
        let mut length = |key| Cursor(&self.get(&dict, key, b"null")?).number();
        let (clear, private, trailer) = (
            length(b"/Length1")?,
            length(b"/Length2")?,
            length(b"/Length3")?,
        );
        if clear == 0
            || private == 0
            || clear
                .checked_add(private)
                .and_then(|v| v.checked_add(trailer))
                != Some(stream.data.len() as u64)
        {
            return Err(Error::Invalid);
        }
        // PDF stores binary eexec data. The font parser tolerates a truncated
        // CharStrings dictionary, so also verify the end of the private section.
        let data = &stream.data[..(clear + private) as usize];
        let (header, cipher) = data.split_at(clear as usize);
        let tail = pdfrum_type1::decrypt(
            cipher,
            pdfrum_type1::EEXEC_SEED,
            cipher.len().saturating_sub(64),
        );
        if !header.trim_ascii_end().ends_with(b"eexec")
            || !tail.trim_ascii_end().ends_with(b"closefile")
        {
            return Err(Error::Invalid);
        }
        let mut diagnostics = Diagnostics::default();
        let font = Type1Font::parse(data, &Default::default(), &mut diagnostics)
            .map_err(|_| Error::Invalid)?;
        // The parser truncates its index to u16::MAX. Never expose a partial index.
        if font.num_glyphs() >= u32::from(u16::MAX) {
            return Err(Error::Limit);
        }
        let matrix = font.font_matrix();
        if !matrix.is_finite()
            || matrix.determinant() == 0.
            || font.name_to_gid(".notdef").is_none()
            || diagnostics
                .entries()
                .iter()
                .any(|d| d.what != DiagKind::Type1EncodingGlyphMissing)
        {
            return Err(Error::Invalid);
        }
        Ok((Program::Type1(Box::new(font)), Affine(matrix.as_coeffs())))
    }

    fn widths(
        &mut self,
        font: &Dict<'_>,
        descriptor: &Dict<'_>,
        legacy: bool,
    ) -> Result<Option<Box<[f64; 256]>>> {
        let first = self.get(font, b"/FirstChar", b"null")?;
        let last = self.get(font, b"/LastChar", b"null")?;
        let widths = self.get(font, b"/Widths", b"null")?;
        if legacy && first == b"null" && last == b"null" && widths == b"null" {
            return Ok(None);
        }
        let first = u8::try_from(Cursor(&first).number()?)?;
        let last = u8::try_from(Cursor(&last).number()?)?;
        if first > last {
            return Err(Error::Invalid);
        }
        let missing = pages::real(&self.get(descriptor, b"/MissingWidth", b"0")?)?;
        let mut out = Box::new([missing; 256]);
        let mut input = Cursor(&widths);
        input.expect(b"[")?;
        for code in first..=last {
            out[usize::from(code)] = pages::real(&self.resolve(input.value(0)?)?)?;
        }
        input.expect(b"]")?;
        Ok(Some(out))
    }
}
