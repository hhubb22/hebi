use super::{
    Bootstrap, Cancellation, DisplayList, Extraction, Glyph, ObjectRef, Result, TextLayer,
};
use crate::pdf::font::Font;
use crate::pdf::graphics::{MAX_OPERATIONS, Operation, Task, charge, concat};
use crate::pdf::{Cursor, Error, pages::real, text::string_bytes};
use crate::raster::{Affine, FillRule, PathCommand};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy, Default)]
struct Parameters {
    font: Option<usize>,
    size: f64,
    character: f64,
    word: f64,
    scale: f64,
    leading: f64,
    rise: f64,
    mode: u8,
}

struct Shape {
    path: Arc<[PathCommand]>,
    width: f64,
    missing: bool,
}

struct SelectedFont {
    resources: Arc<[u8]>,
    name: Vec<u8>,
    font: Font,
    shapes: BTreeMap<u8, Shape>,
}

struct Layout<'a, 'src> {
    pdf: &'a Bootstrap<'src>,
    cancel: &'a Cancellation,
    params: Parameters,
    matrix: Affine,
    line: Affine,
    fonts: Vec<SelectedFont>,
    extraction: Extraction,
    indices: BTreeMap<(ObjectRef, Option<u32>), u32>,
    glyphs_left: usize,
    commands_left: usize,
    glyphs: Vec<Glyph>,
    tasks: Vec<Task>,
}

pub(super) fn expand(
    list: DisplayList,
    pdf: &Bootstrap<'_>,
    page: ObjectRef,
    extraction: Extraction,
    cancel: &Cancellation,
) -> Result<(DisplayList, TextLayer)> {
    let mut layout = Layout {
        pdf,
        cancel,
        params: Parameters {
            scale: 1.,
            ..Default::default()
        },
        matrix: Affine::IDENTITY,
        line: Affine::IDENTITY,
        fonts: Vec::new(),
        extraction,
        indices: BTreeMap::new(),
        glyphs_left: pdf.limits.entries.min(MAX_OPERATIONS),
        commands_left: 262_144,
        glyphs: Vec::new(),
        tasks: Vec::new(),
    };
    let mut stack = Vec::new();
    for task in list.tasks {
        cancel.check()?;
        match &task.operation {
            // Within a text object q/Q also save both matrices (ISO 32000-2,
            // 9.4.1). A BT marker prevents restoring across the object boundary.
            Operation::Save | Operation::BeginForm { .. } => {
                stack.push(Some((layout.params, layout.matrix, layout.line)));
            }
            Operation::Restore | Operation::EndForm => {
                (layout.params, layout.matrix, layout.line) =
                    stack.pop().flatten().ok_or(Error::Invalid)?;
            }
            Operation::Text { operator, operands } => {
                match operator.as_slice() {
                    b"BT" => {
                        stack.push(None);
                        layout.line = Affine::IDENTITY;
                        layout.matrix = layout.line;
                    }
                    b"ET" => {
                        if !matches!(stack.pop(), Some(None)) {
                            return Err(Error::Invalid);
                        }
                    }
                    op => layout.execute(&task, op, operands)?,
                }
                continue;
            }
            _ => (),
        }
        layout.push(task)?;
    }
    cancel.check()?;
    Ok((
        DisplayList::new(layout.tasks),
        TextLayer {
            page,
            glyphs: layout.glyphs,
        },
    ))
}

fn translate(matrix: Affine, x: f64, y: f64) -> Result<Affine> {
    concat(matrix, [1., 0., 0., 1., x, y])
}

impl Layout<'_, '_> {
    fn push(&mut self, task: Task) -> Result<()> {
        if self.tasks.len() >= MAX_OPERATIONS {
            return Err(Error::Limit);
        }
        self.tasks.push(task);
        Ok(())
    }

    fn select(&mut self, resources: &Arc<[u8]>, name: &[u8]) -> Result<usize> {
        if let Some(index) = self
            .fonts
            .iter()
            .position(|f| Arc::ptr_eq(resources, &f.resources) && name == f.name)
        {
            return Ok(index);
        }
        if self.fonts.len() >= 16 {
            return Err(Error::Limit);
        }
        let font = self
            .pdf
            .simple_font(resources, name, Default::default(), self.cancel)?;
        self.fonts.push(SelectedFont {
            resources: resources.clone(),
            name: name.to_vec(),
            font,
            shapes: BTreeMap::new(),
        });
        Ok(self.fonts.len() - 1)
    }

    fn move_line(&mut self, x: f64, y: f64) -> Result<()> {
        self.line = translate(self.line, x, y)?;
        self.matrix = self.line;
        Ok(())
    }

    fn execute(&mut self, task: &Task, op: &[u8], args: &[Vec<u8>]) -> Result<()> {
        match (op, args) {
            (b"Tf", [name, size]) => {
                self.params.font = Some(self.select(&task.state.resources, name)?);
                self.params.size = real(size)?;
            }
            (b"Tc", [n]) => self.params.character = real(n)?,
            (b"Tw", [n]) => self.params.word = real(n)?,
            (b"Tz", [n]) => self.params.scale = real(n)? / 100.,
            (b"TL", [n]) => self.params.leading = real(n)?,
            (b"Ts", [n]) => self.params.rise = real(n)?,
            (b"Tr", [n]) => {
                self.params.mode = match Cursor(n).number()? {
                    mode @ 0..=3 => mode as u8,
                    4..=7 => return Err(Error::Unsupported),
                    _ => return Err(Error::Invalid),
                };
            }
            (b"Tm", [a, b, c, d, e, f]) => {
                self.line = Affine([real(a)?, real(b)?, real(c)?, real(d)?, real(e)?, real(f)?]);
                self.matrix = self.line;
            }
            (b"Td" | b"TD", [x, y]) => {
                let y = real(y)?;
                if op == b"TD" {
                    self.params.leading = -y;
                }
                self.move_line(real(x)?, y)?;
            }
            (b"T*", []) => self.move_line(0., -self.params.leading)?,
            (b"Tj", [s]) => self.show(task, s)?,
            (b"'", [s]) | (b"\"", [_, _, s]) => {
                if op == b"\"" {
                    self.params.word = real(&args[0])?;
                    self.params.character = real(&args[1])?;
                }
                self.move_line(0., -self.params.leading)?;
                self.show(task, s)?;
            }
            (b"TJ", [array]) => {
                let mut input = Cursor(array);
                input.expect(b"[")?;
                loop {
                    self.cancel.check()?;
                    match input.token()? {
                        b"]" => break,
                        token @ [b'(' | b'<', ..] => self.show(task, token)?,
                        number => {
                            let shift =
                                -real(number)? / 1000. * self.params.size * self.params.scale;
                            self.matrix = translate(self.matrix, shift, 0.)?;
                        }
                    }
                }
            }
            _ => return Err(Error::Invalid),
        }
        Ok(())
    }

    fn show(&mut self, task: &Task, token: &[u8]) -> Result<()> {
        let p = self.params;
        let index = p.font.ok_or(Error::Invalid)?;
        let bytes = string_bytes(token)?;
        charge(&mut self.glyphs_left, bytes.len())?;
        let marked = task.state.marked;
        let next = self
            .indices
            .entry((task.stream, marked.map(|m| m.mcid)))
            .or_default();
        let start = *next;
        *next += bytes.len() as u32;
        for (index_in_stream, code) in (start..).zip(bytes) {
            self.cancel.check()?;
            let selected = &mut self.fonts[index];
            let font = &selected.font;
            let shape = match selected.shapes.entry(code) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    let glyph = font.glyph(code)?;
                    charge(&mut self.commands_left, glyph.path.len())?;
                    e.insert(Shape {
                        width: glyph.width,
                        missing: glyph.missing,
                        path: glyph.path.into(),
                    })
                }
            };
            let text = concat(self.matrix, [p.size * p.scale, 0., 0., p.size, 0., p.rise])?;
            let page = concat(task.state.ctm, text.0)?;
            let width = shape.width / 1000.;
            if self.extraction == Extraction::Allowed && task.state.visible {
                let [bottom, top] = font.vertical;
                let quad = [[0., bottom], [width, bottom], [width, top], [0., top]]
                    .map(|point| page.apply(point));
                if !quad.iter().flatten().all(|v| v.is_finite()) {
                    return Err(Error::Bounds);
                }
                self.glyphs.push(Glyph {
                    unicode: if shape.missing {
                        None
                    } else {
                        font.unicode(code)
                    },
                    origin: page.apply([0., 0.]),
                    quad,
                    stream: task.stream,
                    marked,
                    index: index_in_stream,
                    width: shape.width,
                    missing: shape.missing,
                });
            }
            if p.mode != 3 && !shape.path.is_empty() {
                let mut state = task.state.clone();
                let path = if p.mode == 0 {
                    state.ctm = concat(page, font.font_matrix().0)?;
                    shape.path.clone()
                } else {
                    // Stroke width and dash lengths are in user space, not design units.
                    charge(&mut self.commands_left, shape.path.len())?;
                    let matrix = concat(text, font.font_matrix().0)?;
                    shape
                        .path
                        .iter()
                        .map(|&command| transform(command, matrix))
                        .collect()
                };
                let mut emit = |operation| {
                    self.push(Task {
                        stream: task.stream,
                        offset: task.offset,
                        state: state.clone(),
                        operation,
                    })
                };
                if p.mode != 1 {
                    emit(Operation::Fill(path.clone(), FillRule::NonZero))?;
                }
                if p.mode != 0 {
                    emit(Operation::Stroke(path))?;
                }
            }
            let word = if code == b' ' { p.word } else { 0. };
            let advance = (width * p.size + p.character + word) * p.scale;
            self.matrix = translate(self.matrix, advance, 0.)?;
        }
        Ok(())
    }
}

fn transform(command: PathCommand, m: Affine) -> PathCommand {
    use PathCommand::*;
    match command {
        MoveTo(p) => MoveTo(m.apply(p)),
        LineTo(p) => LineTo(m.apply(p)),
        QuadTo(a, p) => QuadTo(m.apply(a), m.apply(p)),
        CubicTo(a, b, p) => CubicTo(m.apply(a), m.apply(b), m.apply(p)),
        Close => Close,
    }
}
