//! Marked content and the document's default optional-content configuration.

use super::*;
use crate::pdf::syntax::Dict;
use crate::pdf::text::ParentTreeCache;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkedContent {
    pub page: ObjectRef,
    /// None for the entire page /Contents array, not one key per stream.
    pub form: Option<ObjectRef>,
    pub mcid: u32,
    /// Verified /ParentTree target, never inferred from another namespace.
    pub structure: Option<ObjectRef>,
}

#[derive(Default)]
pub(super) struct TargetCache {
    parent_tree: Option<Option<Arc<ParentTreeCache>>>,
    struct_parents: BTreeMap<ObjectRef, Option<u32>>,
    verified_ancestors: BTreeMap<ObjectRef, usize>,
    owner_kids: BTreeMap<ObjectRef, BTreeSet<(Option<ObjectRef>, u32)>>,
    targets: BTreeMap<(Option<ObjectRef>, u32), Option<ObjectRef>>,
}

fn optional_ref(dict: &Dict<'_>, key: &[u8]) -> Result<Option<ObjectRef>> {
    dict.get(key)
        .filter(|v| *v != b"null")
        .map(|v| Cursor(v).reference())
        .transpose()
}

pub(super) type Layers = BTreeMap<ObjectRef, bool>;

impl Interpreter<'_, '_> {
    fn struct_parents(&mut self, form: Option<ObjectRef>) -> Result<Option<u32>> {
        let container = form.unwrap_or(self.page);
        if let Some(&key) = self.targets.struct_parents.get(&container) {
            return Ok(key);
        }
        let bytes = match (
            form,
            self.pdf
                .read_object(container, &mut self.references, self.cancel)?,
        ) {
            (Some(_), Object::Stream { dictionary, .. }) => dictionary,
            (None, Object::Value(bytes)) => bytes,
            _ => return Err(Error::Invalid),
        };
        charge(&mut self.resource_bytes, bytes.len())?;
        let dict = Cursor(&bytes).dict()?;
        if form.is_some() && dict.get(b"/Subtype") != Some(b"/Form") {
            return Err(Error::Unsupported);
        }
        if form.is_none() && dict.get(b"/Type") != Some(b"/Page") {
            return Err(Error::Invalid);
        }
        let key = dict
            .optional(b"/StructParents")?
            .map(u32::try_from)
            .transpose()?;
        self.targets.struct_parents.insert(container, key);
        Ok(key)
    }

    fn validate_owner(&mut self, owner: ObjectRef, root: ObjectRef) -> Result<()> {
        if owner == root {
            return Err(Error::Invalid);
        }
        let mut seen = BTreeSet::new();
        let mut chain = Vec::new();
        let mut owner_bytes = None;
        let mut current = owner;
        let base_depth = loop {
            if let Some(&depth) = self.targets.verified_ancestors.get(&current) {
                break depth;
            }
            if !seen.insert(current) {
                return Err(Error::Cycle);
            }
            if chain.len() >= MAX_DEPTH {
                return Err(Error::Limit);
            }
            let Object::Value(bytes) =
                self.pdf
                    .read_object(current, &mut self.references, self.cancel)?
            else {
                return Err(Error::Invalid);
            };
            charge(&mut self.resource_bytes, bytes.len())?;
            let dict = Cursor(&bytes).dict()?;
            if !matches!(dict.get(b"/Type"), Some(b"/StructElem") | None) {
                return Err(Error::Invalid);
            }
            let role = dict
                .get(b"/S")
                .filter(|v| *v != b"null")
                .ok_or(Error::Invalid)?;
            let role = self.resolve(role, Some(current))?;
            if !role.starts_with(b"/") {
                return Err(Error::Invalid);
            }
            let parent = optional_ref(&dict, b"/P")?.ok_or(Error::Invalid)?;
            chain.push(current);
            if current == owner {
                owner_bytes = Some(bytes);
            }
            current = parent;
        };
        if base_depth + chain.len() >= MAX_DEPTH {
            return Err(Error::Limit);
        }
        for (i, id) in chain.into_iter().rev().enumerate() {
            self.targets
                .verified_ancestors
                .insert(id, base_depth + i + 1);
        }
        let owner_bytes = match owner_bytes {
            Some(bytes) => bytes,
            None => {
                let Object::Value(bytes) =
                    self.pdf
                        .read_object(owner, &mut self.references, self.cancel)?
                else {
                    return Err(Error::Invalid);
                };
                charge(&mut self.resource_bytes, bytes.len())?;
                bytes
            }
        };
        let owner_dict = Cursor(&owner_bytes).dict()?;
        let owner_page = optional_ref(&owner_dict, b"/Pg")?;
        let mut kids = BTreeSet::new();
        if let Some(raw) = owner_dict.get(b"/K").filter(|v| *v != b"null") {
            let bytes = self.resolve(raw, Some(owner))?;
            let mut input = Cursor(&bytes);
            let array = input.consume(b"[");
            let mut remaining = self.pdf.limits.entries;
            loop {
                let resolved;
                let (source, value) = if array {
                    input.skip();
                    if input.consume(b"]") {
                        break;
                    }
                    let item = input.value(0)?;
                    resolved = self.resolve(item, None)?;
                    (item, resolved.as_slice())
                } else {
                    (raw, bytes.as_slice())
                };
                self.cancel.check()?;
                remaining = remaining.checked_sub(1).ok_or(Error::Limit)?;
                if value.starts_with(b"<<") {
                    let child = Cursor(value).dict()?;
                    match child.get(b"/Type") {
                        Some(b"/StructElem") | None => {
                            let id = Cursor(source).reference()?;
                            if id == owner {
                                return Err(Error::Cycle);
                            }
                        }
                        Some(b"/MCR") => {
                            if child.get(b"/StmOwn").is_some() {
                                return Err(Error::Unsupported);
                            }
                            let kid_page = optional_ref(&child, b"/Pg")?.or(owner_page);
                            let kid_stream = optional_ref(&child, b"/Stm")?;
                            let kid_mcid = u32::try_from(child.number(b"/MCID")?)?;
                            if kid_page == Some(self.page) {
                                kids.insert((kid_stream, kid_mcid));
                            }
                        }
                        Some(b"/OBJR") => return Err(Error::Unsupported),
                        _ => return Err(Error::Invalid),
                    }
                } else {
                    let kid_mcid = u32::try_from(Cursor(value).number()?)?;
                    if owner_page == Some(self.page) {
                        kids.insert((None, kid_mcid));
                    }
                }
                if !array {
                    break;
                }
            }
        }
        self.targets.owner_kids.insert(owner, kids);
        Ok(())
    }

    fn target(&mut self, form: Option<ObjectRef>, mcid: u32) -> Result<Option<ObjectRef>> {
        if let Some(&structure) = self.targets.targets.get(&(form, mcid)) {
            return Ok(structure);
        }
        let cache = if let Some(cached) = &self.targets.parent_tree {
            cached.clone()
        } else {
            let loaded = self.pdf.parent_tree(self.cancel)?;
            if let Some(tree) = &loaded {
                self.targets.verified_ancestors.insert(tree.root, 0);
            }
            self.targets.parent_tree = Some(loaded.clone());
            loaded
        };
        let Some(cache) = cache else {
            self.targets.targets.insert((form, mcid), None);
            return Ok(None);
        };
        let Some(key) = self.struct_parents(form)? else {
            self.targets.targets.insert((form, mcid), None);
            return Ok(None);
        };
        let Some(owner) = cache
            .parents
            .get(&key)
            .and_then(|refs| refs.get(mcid as usize))
            .copied()
            .flatten()
        else {
            self.targets.targets.insert((form, mcid), None);
            return Ok(None);
        };
        if !self.targets.owner_kids.contains_key(&owner) {
            self.validate_owner(owner, cache.root)?;
        }
        if !self
            .targets
            .owner_kids
            .get(&owner)
            .is_some_and(|kids| kids.contains(&(form, mcid)))
        {
            return Err(Error::Invalid);
        }
        self.targets.targets.insert((form, mcid), Some(owner));
        Ok(Some(owner))
    }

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
                    let structure = self.target(form, mcid)?;
                    state.marked = Some(MarkedContent {
                        page: self.page,
                        form,
                        mcid,
                        structure,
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
                let id = Cursor(raw).reference()?;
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
            let id = input.reference()?;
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
