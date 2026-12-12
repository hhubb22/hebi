//! Interpret a page once, in PDF order. The resulting tasks use default user
//! space, independent of the viewport, tile boundaries and raster resolution.

mod render;
pub use render::Viewport;

use super::pages::{Object, real, reference};
use super::{Bootstrap, Budget, Cancellation, Cursor, Error, ObjectRef, Page, Result, Stream};
use crate::raster::{Affine, FillRule, MAX_COMMANDS, MAX_DASH, PathCommand, Point};
use std::sync::Arc;

const MAX_DEPTH: usize = 64;
const MAX_FORMS: usize = 16;
const MAX_OPERATIONS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    DeviceGray,
    DeviceRgb,
}

#[derive(Clone, Debug)]
pub struct State {
    /// Maps local coordinates into the page's default user space.
    pub ctm: Affine,
    pub width: f64,
    pub dash: Arc<[f64]>,
    pub phase: f64,
    pub stroke_space: ColorSpace,
    pub fill_space: ColorSpace,
    pub stroke: [u8; 4],
    pub fill: [u8; 4],
    /// Effective resource dictionary, including indirect references.
    pub resources: Arc<[u8]>,
}

impl State {
    fn color(&mut self, op: &[u8], args: &[&[u8]]) -> Result<()> {
        use ColorSpace::*;
        let (space, color) = if op[0].is_ascii_uppercase() {
            (&mut self.stroke_space, &mut self.stroke)
        } else {
            (&mut self.fill_space, &mut self.fill)
        };
        match op {
            b"CS" | b"cs" => {
                *space = match args {
                    [b"/DeviceGray"] => DeviceGray,
                    [b"/DeviceRGB"] => DeviceRgb,
                    [name] if name.starts_with(b"/") => return Err(Error::Unsupported),
                    _ => return Err(Error::Invalid),
                };
                *color = [0, 0, 0, 255];
                return Ok(());
            }
            b"G" | b"g" => *space = DeviceGray,
            b"RG" | b"rg" => *space = DeviceRgb,
            _ => (),
        }
        let rgb = match space {
            DeviceGray => [numbers::<1>(args)?[0]; 3],
            DeviceRgb => numbers(args)?,
        };
        let [r, g, b] = rgb.map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
        *color = [r, g, b, 255];
        Ok(())
    }
}

#[derive(Debug)]
pub enum Operation {
    Save,
    Restore,
    Fill(Arc<[PathCommand]>, FillRule),
    Stroke(Arc<[PathCommand]>),
    /// Intersect the current clip, after any painting of the same path.
    Clip(Arc<[PathCommand]>, FillRule),
    /// Raw PDF tokens, including text state and positioning operators. Glyph
    /// advances must be applied by the font consumer in this same order.
    Text {
        operator: Vec<u8>,
        operands: Vec<Vec<u8>>,
    },
    Marked {
        operator: Vec<u8>,
        operands: Vec<Vec<u8>>,
    },
    Image {
        name: Vec<u8>,
        reference: ObjectRef,
    },
    /// Begin and end carry the caller state. The intervening tasks (starting
    /// with the BBox clip) have the Form matrix and resource scope applied.
    BeginForm {
        name: Vec<u8>,
        reference: ObjectRef,
    },
    EndForm,
}

#[derive(Debug)]
pub struct Task {
    pub stream: ObjectRef,
    /// Operator offset within the decoded stream.
    pub offset: usize,
    pub state: State,
    pub operation: Operation,
}

#[derive(Debug)]
pub struct DisplayList(Vec<Task>);

impl DisplayList {
    pub fn tasks(&self) -> &[Task] {
        &self.0
    }
}

impl Bootstrap<'_> {
    /// Interpret the page returned by this document's page tree. No partial
    /// list escapes on invalid input, resource failure or cancellation.
    pub fn display_list(&self, page: &Page, cancel: &Cancellation) -> Result<DisplayList> {
        let streams = self.page_contents(page.reference, cancel)?;
        let mut interpreter = Interpreter {
            pdf: self,
            cancel,
            tasks: Vec::new(),
            active: Vec::new(),
            operations: self.limits.entries.min(MAX_OPERATIONS),
            content_bytes: self.limits.decoded_bytes,
            resource_bytes: self.limits.section_bytes,
            references: Budget::new(self.limits),
        };
        charge(&mut interpreter.resource_bytes, page.resources.len())?;
        let state = State {
            ctm: Affine::IDENTITY,
            width: 1.,
            dash: Arc::from([]),
            phase: 0.,
            stroke_space: ColorSpace::DeviceGray,
            fill_space: ColorSpace::DeviceGray,
            stroke: [0, 0, 0, 255],
            fill: [0, 0, 0, 255],
            resources: Arc::from(page.resources.as_slice()),
        };
        interpreter.run(&streams, state)?;
        cancel.check()?;
        Ok(DisplayList(interpreter.tasks))
    }
}

struct Interpreter<'a, 'src> {
    pdf: &'a Bootstrap<'src>,
    cancel: &'a Cancellation,
    tasks: Vec<Task>,
    active: Vec<ObjectRef>,
    operations: usize,
    content_bytes: usize,
    resource_bytes: usize,
    references: Budget,
}

fn charge(left: &mut usize, amount: usize) -> Result<()> {
    *left = left.checked_sub(amount).ok_or(Error::Limit)?;
    Ok(())
}

fn numbers<const N: usize>(args: &[&[u8]]) -> Result<[f64; N]> {
    if args.len() != N {
        return Err(Error::Invalid);
    }
    let mut values = [0.; N];
    for (value, arg) in values.iter_mut().zip(args) {
        *value = real(arg)?;
    }
    Ok(values)
}

fn concat(ctm: Affine, matrix: [f64; 6]) -> Result<Affine> {
    let result = ctm.concat(Affine(matrix));
    if !result.0.iter().all(|v| v.is_finite()) {
        return Err(Error::Bounds);
    }
    Ok(result)
}

fn dash(args: &[&[u8]]) -> Result<(Arc<[f64]>, f64)> {
    let [array, phase] = args else {
        return Err(Error::Invalid);
    };
    let mut input = Cursor(array);
    input.expect(b"[")?;
    let mut lengths = Vec::new();
    loop {
        input.skip();
        if input.consume(b"]") {
            break;
        }
        if lengths.len() == MAX_DASH {
            return Err(Error::Limit);
        }
        let length = real(input.token()?)?;
        if length < 0. {
            return Err(Error::Invalid);
        }
        lengths.push(length);
    }
    if !lengths.is_empty() && lengths.iter().all(|&d| d == 0.) {
        return Err(Error::Invalid);
    }
    Ok((lengths.into(), real(phase)?))
}

fn rectangle([x, y, right, top]: [f64; 4]) -> [PathCommand; 5] {
    use PathCommand::*;
    [
        MoveTo([x, y]),
        LineTo([right, y]),
        LineTo([right, top]),
        LineTo([x, top]),
        Close,
    ]
}

#[derive(Default)]
struct Path {
    commands: Vec<PathCommand>,
    start: Point,
    at: Point,
    clip: Option<FillRule>,
}

impl Path {
    fn construct(&mut self, op: &[u8], args: &[&[u8]]) -> Result<()> {
        use PathCommand::*;
        if self.commands.is_empty() && !matches!(op, b"m" | b"re") || self.clip.is_some() {
            return Err(Error::Invalid);
        }
        self.at = match op {
            b"m" => {
                self.start = numbers(args)?;
                self.commands.push(MoveTo(self.start));
                self.start
            }
            b"l" => {
                let p = numbers(args)?;
                self.commands.push(LineTo(p));
                p
            }
            b"c" => {
                let [a, b, c, d, x, y] = numbers(args)?;
                self.commands.push(CubicTo([a, b], [c, d], [x, y]));
                [x, y]
            }
            b"v" | b"y" => {
                let [a, b, x, y] = numbers(args)?;
                let p = [x, y];
                self.commands.push(if op == b"v" {
                    CubicTo(self.at, [a, b], p)
                } else {
                    CubicTo([a, b], p, p)
                });
                p
            }
            b"re" => {
                let [x, y, w, h] = numbers(args)?;
                if !(x + w).is_finite() || !(y + h).is_finite() {
                    return Err(Error::Bounds);
                }
                self.commands.extend(rectangle([x, y, x + w, y + h]));
                self.start = [x, y];
                self.start
            }
            b"h" => {
                numbers::<0>(args)?;
                self.commands.push(Close);
                self.start
            }
            _ => return Err(Error::Invalid),
        };
        if self.commands.len() > MAX_COMMANDS {
            return Err(Error::Limit);
        }
        Ok(())
    }
}

type Location = (ObjectRef, usize);

// A Form starts a fresh program, not just another q on its caller's stack.
struct Scope {
    state: State,
    stack: Vec<State>,
    path: Path,
    text: bool,
    marked: usize,
}

impl Interpreter<'_, '_> {
    fn emit(
        &mut self,
        (stream, offset): Location,
        state: &State,
        operation: Operation,
    ) -> Result<()> {
        if self.tasks.len() == MAX_OPERATIONS {
            return Err(Error::Limit);
        }
        self.tasks.push(Task {
            stream,
            offset,
            state: state.clone(),
            operation,
        });
        Ok(())
    }

    fn paint(&mut self, loc: Location, state: &State, mut path: Path, op: &[u8]) -> Result<()> {
        if path.commands.is_empty() {
            return if op == b"n" {
                Ok(())
            } else {
                Err(Error::Invalid)
            };
        }
        let clip = path.clip.take();
        if matches!(op, b"s" | b"b" | b"b*") {
            path.construct(b"h", &[])?;
        }
        let commands: Arc<[PathCommand]> = path.commands.into();
        if matches!(op, b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*") {
            self.emit(loc, state, Operation::Fill(commands.clone(), rule(op)))?;
        }
        if matches!(op, b"s" | b"S" | b"B" | b"B*" | b"b" | b"b*") {
            self.emit(loc, state, Operation::Stroke(commands.clone()))?;
        }
        if let Some(rule) = clip {
            self.emit(loc, state, Operation::Clip(commands, rule))?;
        }
        Ok(())
    }

    fn run(&mut self, streams: &[Stream], state: State) -> Result<()> {
        let mut args = Vec::new();
        let mut scope = Scope {
            state,
            stack: Vec::new(),
            path: Path::default(),
            text: false,
            marked: 0,
        };
        // An array is one program. Only the source position and lexical
        // cursor restart; even pending operands belong to the same scope.
        for stream in streams {
            charge(&mut self.content_bytes, stream.data.len())?;
            let mut input = Cursor(&stream.data);
            loop {
                self.cancel.check()?;
                input.skip();
                let Some(first) = input.0.first() else { break };
                if matches!(
                    first,
                    b'0'..=b'9' | b'.' | b'+' | b'-' | b'[' | b'<' | b'(' | b'/'
                ) {
                    if args.len() == 6 {
                        return Err(Error::Limit);
                    }
                    args.push(input.value(0)?);
                    continue;
                }
                charge(&mut self.operations, 1)?;
                let loc = (stream.reference, stream.data.len() - input.0.len());
                self.execute(&mut scope, loc, input.token()?, &args)?;
                args.clear();
            }
        }
        if scope.text
            || scope.marked != 0
            || !scope.stack.is_empty()
            || !args.is_empty()
            || !scope.path.commands.is_empty()
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn execute(
        &mut self,
        scope: &mut Scope,
        loc: Location,
        op: &[u8],
        args: &[&[u8]],
    ) -> Result<()> {
        let state = &mut scope.state;
        let path = &mut scope.path;
        match op {
            b"n" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                numbers::<0>(args)?;
                self.paint(loc, state, std::mem::take(path), op)?;
            }
            b"W" | b"W*" => {
                numbers::<0>(args)?;
                if path.commands.is_empty() || path.clip.replace(rule(op)).is_some() {
                    return Err(Error::Invalid);
                }
            }
            b"m" | b"re" | b"l" | b"c" | b"v" | b"y" | b"h" if !scope.text => {
                path.construct(op, args)?
            }
            // A path object cannot contain a matrix change or a nested object.
            _ if !path.commands.is_empty() => return Err(Error::Invalid),
            b"q" => {
                numbers::<0>(args)?;
                if scope.stack.len() == MAX_DEPTH {
                    return Err(Error::Limit);
                }
                scope.stack.push(state.clone());
                self.emit(loc, state, Operation::Save)?;
            }
            b"Q" => {
                numbers::<0>(args)?;
                *state = scope.stack.pop().ok_or(Error::Invalid)?;
                self.emit(loc, state, Operation::Restore)?;
            }
            b"cm" => state.ctm = concat(state.ctm, numbers(args)?)?,
            b"w" => {
                [state.width] = numbers(args)?;
                if state.width < 0. {
                    return Err(Error::Invalid);
                }
            }
            b"d" => (state.dash, state.phase) = dash(args)?,
            b"G" | b"g" | b"RG" | b"rg" | b"CS" | b"cs" | b"SC" | b"sc" | b"SCN" | b"scn" => {
                state.color(op, args)?
            }
            b"Do" => {
                let [name] = args else {
                    return Err(Error::Invalid);
                };
                if scope.text || !name.starts_with(b"/") {
                    return Err(Error::Invalid);
                }
                self.xobject(loc, state, name)?;
            }
            b"BMC" | b"BDC" | b"EMC" | b"MP" | b"DP" => {
                let arity = match op {
                    b"EMC" => 0,
                    b"BDC" | b"DP" => 2,
                    _ => 1,
                };
                if args.len() != arity || arity > 0 && !args[0].starts_with(b"/") {
                    return Err(Error::Invalid);
                }
                match op {
                    b"BMC" | b"BDC" => scope.marked += 1,
                    b"EMC" => scope.marked = scope.marked.checked_sub(1).ok_or(Error::Invalid)?,
                    _ => (),
                }
                if scope.marked > MAX_DEPTH {
                    return Err(Error::Limit);
                }
                self.emit(
                    loc,
                    state,
                    Operation::Marked {
                        operator: op.to_vec(),
                        operands: args.iter().map(|a| a.to_vec()).collect(),
                    },
                )?;
            }
            _ => {
                text_operator(op, args, &mut scope.text)?;
                self.emit(
                    loc,
                    state,
                    Operation::Text {
                        operator: op.to_vec(),
                        operands: args.iter().map(|a| a.to_vec()).collect(),
                    },
                )?;
            }
        }
        Ok(())
    }

    fn xobject(&mut self, loc: Location, parent: &State, name: &[u8]) -> Result<()> {
        charge(&mut self.resource_bytes, parent.resources.len())?;
        let resources = Cursor(&parent.resources).dict()?;
        let objects = self.pdf.resolve_from(
            resources.get(b"/XObject").ok_or(Error::Invalid)?,
            None,
            &mut self.references,
            self.cancel,
        )?;
        charge(&mut self.resource_bytes, objects.len())?;
        let dict = Cursor(&objects).dict()?;
        let id = reference(&mut Cursor(dict.get(name).ok_or(Error::Invalid)?))?;
        if self.active.contains(&id) {
            return Err(Error::Cycle);
        }
        // Inspect the dictionary first. Reserving an image task must not
        // require decoding its pixels or supporting its compression filter.
        let Object::Stream { dictionary, .. } =
            self.pdf
                .read_object(id, &mut self.references, self.cancel)?
        else {
            return Err(Error::Invalid);
        };
        charge(&mut self.resource_bytes, dictionary.len())?;
        let dict = Cursor(&dictionary).dict()?;
        match dict.get(b"/Subtype") {
            Some(b"/Image") => {
                return self.emit(
                    loc,
                    parent,
                    Operation::Image {
                        name: name.to_vec(),
                        reference: id,
                    },
                );
            }
            Some(b"/Form") => (),
            _ => return Err(Error::Unsupported),
        }
        if self.active.len() == MAX_FORMS {
            return Err(Error::Limit);
        }
        let mut child = parent.clone();
        if let Some(raw) = dict.get(b"/Resources").filter(|v| *v != b"null") {
            let bytes = self
                .pdf
                .resolve_from(raw, Some(id), &mut self.references, self.cancel)?;
            charge(&mut self.resource_bytes, bytes.len())?;
            Cursor(&bytes).dict()?;
            child.resources = bytes.into();
        }
        if let Some(raw) = dict.get(b"/Matrix") {
            child.ctm = concat(parent.ctm, self.array(raw)?)?;
        }
        let bbox = self.array(dict.get(b"/BBox").ok_or(Error::Invalid)?)?;
        let form = self.pdf.stream(id, self.cancel)?;
        self.emit(
            loc,
            parent,
            Operation::BeginForm {
                name: name.to_vec(),
                reference: id,
            },
        )?;
        self.emit(
            loc,
            &child,
            Operation::Clip(rectangle(bbox).into(), FillRule::NonZero),
        )?;
        self.active.push(id);
        self.run(&[form], child)?;
        self.active.pop();
        self.emit(loc, parent, Operation::EndForm)
    }

    fn array<const N: usize>(&mut self, raw: &[u8]) -> Result<[f64; N]> {
        let bytes = self
            .pdf
            .resolve_from(raw, None, &mut self.references, self.cancel)?;
        let mut input = Cursor(&bytes);
        input.expect(b"[")?;
        let mut values = [0.; N];
        for value in &mut values {
            *value = real(&self.pdf.resolve_from(
                input.value(0)?,
                None,
                &mut self.references,
                self.cancel,
            )?)?;
        }
        input.expect(b"]")?;
        Ok(values)
    }
}

fn rule(op: &[u8]) -> FillRule {
    if op.ends_with(b"*") {
        FillRule::EvenOdd
    } else {
        FillRule::NonZero
    }
}

fn text_operator(op: &[u8], args: &[&[u8]], text: &mut bool) -> Result<()> {
    let string = |s: &[u8]| s.starts_with(b"(") || s.starts_with(b"<") && !s.starts_with(b"<<");
    match op {
        b"BT" | b"ET" => {
            numbers::<0>(args)?;
            if *text == (op == b"BT") {
                return Err(Error::Invalid);
            }
            *text = !*text;
        }
        b"Tf" => {
            let [font, size] = args else {
                return Err(Error::Invalid);
            };
            if !font.starts_with(b"/") {
                return Err(Error::Invalid);
            }
            real(size)?;
        }
        b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Tr" | b"Ts" => {
            numbers::<1>(args)?;
        }
        b"Td" | b"TD" if *text => {
            numbers::<2>(args)?;
        }
        b"Tm" if *text => {
            numbers::<6>(args)?;
        }
        b"T*" if *text => {
            numbers::<0>(args)?;
        }
        b"Tj" | b"'" | b"\"" if *text => {
            let Some((s, rest)) = args.split_last() else {
                return Err(Error::Invalid);
            };
            if !string(s) {
                return Err(Error::Invalid);
            }
            if op == b"\"" {
                numbers::<2>(rest)?;
            } else {
                numbers::<0>(rest)?;
            }
        }
        b"TJ" if *text => {
            let [array] = args else {
                return Err(Error::Invalid);
            };
            let mut input = Cursor(array);
            input.expect(b"[")?;
            loop {
                let item = input.token()?;
                if item == b"]" {
                    break;
                }
                if !string(item) {
                    real(item)?;
                }
            }
        }
        b"Td" | b"TD" | b"Tm" | b"T*" | b"Tj" | b"TJ" | b"'" | b"\"" => return Err(Error::Invalid),
        _ => return Err(Error::Unsupported),
    }
    Ok(())
}
