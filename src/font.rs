//! Shared TrueType outlines in unscaled, y-up design coordinates.
use crate::raster::{Error, PathCommand};
use ttf_parser::{Face, GlyphId, OutlineBuilder, Tag, loca};

pub(crate) const LIBERATION_SANS: &[u8] =
    include_bytes!("../assets/fonts/LiberationSans-Regular.ttf");

struct Outline {
    commands: Vec<PathCommand>,
    limit: usize,
    overflow: bool,
}

impl Outline {
    fn push(&mut self, cmd: PathCommand) {
        if self.commands.len() == self.limit {
            self.overflow = true;
        } else {
            self.commands.push(cmd);
        }
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.push(PathCommand::MoveTo([x.into(), y.into()]));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.push(PathCommand::LineTo([x.into(), y.into()]));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.push(PathCommand::QuadTo(
            [x1.into(), y1.into()],
            [x.into(), y.into()],
        ));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.push(PathCommand::CubicTo(
            [x1.into(), y1.into()],
            [x2.into(), y2.into()],
            [x.into(), y.into()],
        ));
    }
    fn close(&mut self) {
        self.push(PathCommand::Close);
    }
}

// OutlineBuilder cannot stop a traversal. Bound the expanded component tree
// before visiting it, including repeated references to otherwise empty glyphs.
fn check_glyph(
    loca: loca::Table<'_>,
    glyf: &[u8],
    id: GlyphId,
    depth: u8,
    remaining: &mut usize,
) -> Result<bool, Error> {
    use Error::InvalidPath;
    if depth >= 32 || *remaining == 0 {
        return Err(Error::LimitExceeded);
    }
    *remaining -= 1;
    let offset = |i| {
        match loca {
            loca::Table::Short(a) => a.get(i).map(|x| x as usize * 2),
            loca::Table::Long(a) => a.get(i).map(|x| x as usize),
        }
        .ok_or(InvalidPath)
    };
    let data = glyf
        .get(offset(id.0)?..offset(id.0.checked_add(1).ok_or(InvalidPath)?)?)
        .ok_or(InvalidPath)?;
    if data.is_empty() {
        return Ok(false);
    }
    let (head, mut rest) = data.split_first_chunk::<10>().ok_or(InvalidPath)?;
    match i16::from_be_bytes([head[0], head[1]]) {
        0 => return Ok(false),
        1.. => return Ok(true),
        -1 => (),
        _ => return Err(InvalidPath),
    }
    loop {
        let ([a, b, c, d], tail) = rest.split_first_chunk::<4>().ok_or(InvalidPath)?;
        let flags = u16::from_be_bytes([*a, *b]);
        // Point-to-point attachment isn't supported by the outline backend.
        if flags & 2 == 0 {
            return Err(InvalidPath);
        }
        let args = if flags & 1 == 0 { 2 } else { 4 };
        let transform = match flags & 0xc8 {
            0 => 0,
            8 => 2,
            0x40 => 4,
            0x80 => 8,
            _ => return Err(InvalidPath),
        };
        rest = tail.get(args + transform..).ok_or(InvalidPath)?;
        check_glyph(
            loca,
            glyf,
            GlyphId(u16::from_be_bytes([*c, *d])),
            depth + 1,
            remaining,
        )?;
        if flags & 0x20 == 0 {
            return Ok(true);
        }
    }
}

pub(crate) fn outline(
    face: &Face<'_>,
    glyph: GlyphId,
    max_commands: usize,
) -> Result<Vec<PathCommand>, Error> {
    let tables = face.tables();
    let table = |tag| {
        face.raw_face()
            .table(Tag::from_bytes(tag))
            .ok_or(Error::InvalidPath)
    };
    let loca = loca::Table::parse(
        tables.maxp.number_of_glyphs,
        tables.head.index_to_location_format,
        table(b"loca")?,
    )
    .ok_or(Error::InvalidPath)?;
    let mut components = 256;
    if !check_glyph(loca, table(b"glyf")?, glyph, 0, &mut components)? {
        return Ok(Vec::new());
    }
    let mut out = Outline {
        commands: Vec::new(),
        limit: max_commands.min(16_384),
        overflow: false,
    };
    tables
        .glyf
        .ok_or(Error::InvalidPath)?
        .outline(glyph, &mut out)
        .ok_or(Error::InvalidPath)?;
    if out.overflow {
        return Err(Error::LimitExceeded);
    }
    Ok(out.commands)
}
