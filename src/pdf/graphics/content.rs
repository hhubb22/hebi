//! Marked content and the document's default optional-content configuration.

use super::*;
use crate::pdf::text::StructureKid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkedContent {
    pub page: ObjectRef,
    /// None for the entire page /Contents array, not one key per stream.
    pub form: Option<ObjectRef>,
    pub mcid: u32,
    /// Verified /ParentTree target, never inferred from another namespace.
    pub structure: Option<ObjectRef>,
}

pub(super) type Targets = BTreeMap<(Option<ObjectRef>, u32), ObjectRef>;

fn targets(pdf: &Bootstrap, page: ObjectRef, cancel: &Cancellation) -> Result<Targets> {
    let mut targets = Targets::new();
    let Some(tree) = pdf.structure_tree(cancel)? else {
        return Ok(targets);
    };
    let mut pending = vec![(tree.reference, tree.children)];
    while let Some((owner, children)) = pending.pop() {
        for kid in children {
            cancel.check()?;
            match kid {
                StructureKid::Element(e) => pending.push((e.reference, e.children)),
                StructureKid::MarkedContent { page: p, mcid } if p == page => {
                    targets.insert((None, mcid), owner);
                }
                StructureKid::FormContent {
                    page: p,
                    stream,
                    mcid,
                } if p == page => {
                    targets.insert((Some(stream), mcid), owner);
                }
                _ => (),
            }
        }
    }
    Ok(targets)
}

pub(super) type Layers = BTreeMap<ObjectRef, bool>;

impl Interpreter<'_, '_> {
    pub(super) fn mark(
        &mut self,
        scope: &mut Scope,
        loc: Location,
        op: &[u8],
        args: &[&[u8]],
    ) -> Result<()> {
        let arity = match op {
            b"EMC" => 0,
            b"BDC" | b"DP" => 2,
            _ => 1,
        };
        if args.len() != arity || arity > 0 && !args[0].starts_with(b"/") {
            return Err(Error::Invalid);
        }
        let state = &mut scope.state;
        let previous = (state.marked, state.visible);
        if matches!(op, b"BMC" | b"BDC") {
            if scope.marked.len() == MAX_DEPTH {
                return Err(Error::Limit);
            }
            scope.marked.push(previous);
        }
        if let [tag, value] = args {
            let named;
            let raw = if value.starts_with(b"/") {
                named = self.resource(state, b"/Properties", value)?;
                named.as_slice()
            } else {
                *value
            };
            if *tag == b"/OC" {
                state.visible &= self.visible(raw)?;
            } else {
                let bytes = self.resolve(raw, None)?;
                if let Some(mcid) = Cursor(&bytes).dict()?.optional(b"/MCID")? {
                    let mcid = mcid.try_into()?;
                    let form = self.active.last().copied();
                    if self.targets.is_none() {
                        self.targets = Some(targets(self.pdf, self.page, self.cancel)?);
                    }
                    state.marked = Some(MarkedContent {
                        page: self.page,
                        form,
                        mcid,
                        structure: self
                            .targets
                            .as_ref()
                            .and_then(|t| t.get(&(form, mcid)).copied()),
                    });
                }
            }
        }
        self.emit(
            loc,
            state,
            Operation::Marked {
                operator: op.to_vec(),
                operands: args.iter().map(|a| a.to_vec()).collect(),
            },
        )?;
        if op == b"EMC" {
            (state.marked, state.visible) = scope.marked.pop().ok_or(Error::Invalid)?;
        } else if op == b"DP" {
            (state.marked, state.visible) = previous;
        }
        Ok(())
    }

    fn defaults(&mut self) -> Result<Layers> {
        let root = self.pdf.root().ok_or(Error::Invalid)?;
        let Object::Value(bytes) = self
            .pdf
            .read_object(root, &mut self.references, self.cancel)?
        else {
            return Err(Error::Invalid);
        };
        charge(&mut self.resource_bytes, bytes.len())?;
        let catalog = Cursor(&bytes).dict()?;
        let props = self.resolve(
            catalog.get(b"/OCProperties").ok_or(Error::Invalid)?,
            Some(root),
        )?;
        let props = Cursor(&props).dict()?;
        let config = self.resolve(props.get(b"/D").ok_or(Error::Invalid)?, None)?;
        let config = Cursor(&config).dict()?;
        if config.get(b"/AS").is_some() {
            return Err(Error::Unsupported);
        }
        let base = match config.get(b"/BaseState") {
            None | Some(b"/ON") => true,
            Some(b"/OFF") => false,
            _ => return Err(Error::Unsupported),
        };
        let mut layers = Layers::new();
        for (raw, override_state) in [
            (props.get(b"/OCGs"), None),
            (config.get(b"/ON"), Some(true)),
            (config.get(b"/OFF"), Some(false)),
        ] {
            let Some(raw) = raw else { continue };
            let bytes = self.resolve(raw, None)?;
            let mut groups = Cursor(&bytes);
            groups.expect(b"[")?;
            loop {
                groups.skip();
                if groups.consume(b"]") {
                    break;
                }
                self.cancel.check()?;
                let raw = groups.value(0)?;
                let id = reference(&mut Cursor(raw))?;
                if let Some(on) = override_state {
                    *layers.get_mut(&id).ok_or(Error::Invalid)? = on;
                    continue;
                }
                if layers.len() >= self.pdf.limits.entries {
                    return Err(Error::Limit);
                }
                let bytes = self.resolve(raw, None)?;
                if Cursor(&bytes).dict()?.get(b"/Type") != Some(b"/OCG")
                    || layers.insert(id, base).is_some()
                {
                    return Err(Error::Invalid);
                }
            }
        }
        Ok(layers)
    }

    pub(super) fn visible(&mut self, raw: &[u8]) -> Result<bool> {
        if self.layers.is_none() {
            self.layers = Some(self.defaults()?);
        }
        let bytes = self.resolve(raw, None)?;
        let dict = Cursor(&bytes).dict()?;
        let groups = match dict.get(b"/Type") {
            Some(b"/OCG") => raw,
            Some(b"/OCMD") if dict.get(b"/VE").is_none() => {
                dict.get(b"/OCGs").ok_or(Error::Invalid)?
            }
            _ => return Err(Error::Unsupported),
        };
        let (all, desired) = match dict.get(b"/P") {
            None | Some(b"/AnyOn") => (false, true),
            Some(b"/AnyOff") => (false, false),
            Some(b"/AllOn") => (true, true),
            Some(b"/AllOff") => (true, false),
            _ => return Err(Error::Unsupported),
        };
        let layers = self.layers.as_ref().ok_or(Error::Invalid)?;
        let mut input = Cursor(groups);
        let array = input.consume(b"[");
        let mut visible = all;
        loop {
            self.cancel.check()?;
            let id = reference(&mut input)?;
            let on = *layers.get(&id).ok_or(Error::Invalid)?;
            visible = if all {
                visible && on == desired
            } else {
                visible || on == desired
            };
            input.skip();
            if !array || input.consume(b"]") {
                return Ok(visible);
            }
        }
    }
}
