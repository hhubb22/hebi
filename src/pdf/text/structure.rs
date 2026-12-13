use super::*;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub struct StructureTree {
    pub reference: ObjectRef,
    /// Present only when /ParentTree is indirect.
    pub parent_tree: Option<ObjectRef>,
    pub children: Vec<StructureKid>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StructureElement {
    pub reference: ObjectRef,
    pub role: Vec<u8>,
    /// The element's own /Pg, before any marked-content override.
    pub page: Option<ObjectRef>,
    /// Replacement text for extraction.
    pub actual_text: Option<TextString>,
    /// Alternate description, not a fallback spelling of ActualText.
    pub alt: Option<TextString>,
    pub children: Vec<StructureKid>,
}

/// Ordered /K entries. A Form /Stm owns a distinct MCID namespace.
#[derive(Debug, PartialEq, Eq)]
pub enum StructureKid {
    Element(Box<StructureElement>),
    MarkedContent {
        page: ObjectRef,
        mcid: u32,
    },
    FormContent {
        page: ObjectRef,
        stream: ObjectRef,
        mcid: u32,
    },
}

type Parents = BTreeMap<u32, Vec<Option<ObjectRef>>>;

impl Bootstrap<'_> {
    /// Never infer a tag tree from a page's /StructParents or visible content.
    pub fn structure_tree(&self, cancel: &Cancellation) -> Result<Option<StructureTree>> {
        let mut reader = Reader::new(self, cancel)?;
        let Some(root) = reader.catalog_ref(b"/StructTreeRoot")? else {
            return Ok(None);
        };
        let bytes = reader.visit(root)?;
        let dict = Cursor(&bytes).dict()?;
        if dict.get(b"/Type") != Some(b"/StructTreeRoot") {
            return Err(Error::Invalid);
        }
        let mut parents = Parents::new();
        let parent_tree = match dict.get(b"/ParentTree") {
            None | Some(b"null") => None,
            Some(raw) => reader.parents(raw, &mut parents, 0)?,
        };
        Ok(Some(StructureTree {
            reference: root,
            parent_tree,
            children: reader.children(root, &dict, None, &parents, 0)?,
        }))
    }
}

impl Reader<'_, '_> {
    fn parents(
        &mut self,
        raw: &[u8],
        parents: &mut Parents,
        depth: usize,
    ) -> Result<Option<ObjectRef>> {
        if depth >= MAX_DEPTH {
            return Err(Error::Limit);
        }
        let bytes;
        let (id, dict) = if depth == 0 && raw.starts_with(b"<<") {
            (None, Cursor(raw).dict()?)
        } else {
            let id = reference(&mut Cursor(raw))?;
            bytes = self.visit(id)?;
            (Some(id), Cursor(&bytes).dict()?)
        };
        let branch = dict.get(b"/Kids").is_some();
        if branch == dict.get(b"/Nums").is_some() {
            return Err(Error::Invalid);
        }
        let array = self
            .field(&dict, if branch { b"/Kids" } else { b"/Nums" })?
            .ok_or(Error::Invalid)?;
        let mut input = Cursor(&array);
        input.expect(b"[")?;
        loop {
            input.skip();
            if input.consume(b"]") {
                return Ok(id);
            }
            if branch {
                self.parents(input.value(0)?, parents, depth + 1)?;
                continue;
            }
            self.entry()?;
            let key = input.number()?.try_into()?;
            let values = self.resolve(input.value(0)?)?;
            let mut list = Cursor(&values);
            let mut refs = Vec::new();
            if list.consume(b"[") {
                loop {
                    list.skip();
                    if list.consume(b"]") {
                        break;
                    }
                    self.entry()?;
                    let item = list.value(0)?;
                    refs.push(if item == b"null" {
                        None
                    } else {
                        Some(reference(&mut Cursor(item))?)
                    });
                }
            } else if !values.starts_with(b"<<") {
                // Single structure elements index objects, not page MCIDs.
                return Err(Error::Invalid);
            }
            if parents.insert(key, refs).is_some() {
                return Err(Error::Invalid);
            }
        }
    }

    fn children(
        &mut self,
        owner: ObjectRef,
        dict: &Dict<'_>,
        page: Option<ObjectRef>,
        parents: &Parents,
        depth: usize,
    ) -> Result<Vec<StructureKid>> {
        let Some(raw) = dict.get(b"/K").filter(|v| *v != b"null") else {
            return Ok(vec![]);
        };
        if depth >= MAX_DEPTH {
            return Err(Error::Limit);
        }
        let bytes = self.resolve(raw)?;
        let mut input = Cursor(&bytes);
        let array = input.consume(b"[");
        let mut out = Vec::new();
        loop {
            let resolved;
            let (source, value) = if array {
                input.skip();
                if input.consume(b"]") {
                    return Ok(out);
                }
                let item = input.value(0)?;
                resolved = self.resolve(item)?;
                (item, resolved.as_slice())
            } else {
                (raw, bytes.as_slice())
            };
            self.entry()?;
            let kid = if value.starts_with(b"<<") {
                let child = Cursor(value).dict()?;
                match child.get(b"/Type") {
                    Some(b"/StructElem") | None => {
                        let id = reference(&mut Cursor(source))?;
                        if !self.visited.insert(id) {
                            return Err(Error::Cycle);
                        }
                        if optional_ref(&child, b"/P")? != Some(owner) {
                            return Err(Error::Invalid);
                        }
                        let role = self
                            .field(&child, b"/S")?
                            .filter(|v| v.starts_with(b"/"))
                            .ok_or(Error::Invalid)?;
                        let page = optional_ref(&child, b"/Pg")?;
                        StructureKid::Element(Box::new(StructureElement {
                            reference: id,
                            role,
                            page,
                            actual_text: self.text(&child, b"/ActualText")?,
                            alt: self.text(&child, b"/Alt")?,
                            children: self.children(id, &child, page, parents, depth + 1)?,
                        }))
                    }
                    Some(b"/MCR") if depth != 0 => {
                        if child.get(b"/StmOwn").is_some() {
                            return Err(Error::Unsupported);
                        }
                        let page = optional_ref(&child, b"/Pg")?.or(page);
                        let stream = optional_ref(&child, b"/Stm")?;
                        self.marked(owner, page, stream, child.number(b"/MCID")?, parents)?
                    }
                    Some(b"/MCR" | b"/OBJR") => return Err(Error::Unsupported),
                    _ => return Err(Error::Invalid),
                }
            } else if depth != 0 {
                self.marked(owner, page, None, Cursor(value).number()?, parents)?
            } else {
                return Err(Error::Invalid);
            };
            out.push(kid);
            if !array {
                return Ok(out);
            }
        }
    }

    fn marked(
        &mut self,
        owner: ObjectRef,
        page: Option<ObjectRef>,
        stream: Option<ObjectRef>,
        id: u64,
        parents: &Parents,
    ) -> Result<StructureKid> {
        let page = page.ok_or(Error::Invalid)?;
        let mut bytes = self.page(page)?;
        if let Some(stream) = stream {
            let Object::Stream { dictionary, .. } =
                self.pdf
                    .read_object(stream, &mut self.budget, self.cancel)?
            else {
                return Err(Error::Invalid);
            };
            self.charge(dictionary.len())?;
            if Cursor(&dictionary).dict()?.get(b"/Subtype") != Some(b"/Form") {
                return Err(Error::Unsupported);
            }
            bytes = dictionary;
        }
        let key = Cursor(&bytes)
            .dict()?
            .number(b"/StructParents")?
            .try_into()?;
        let mcid = u32::try_from(id)?;
        if parents.get(&key).and_then(|refs| refs.get(mcid as usize)) != Some(&Some(owner)) {
            return Err(Error::Invalid);
        }
        Ok(match stream {
            Some(stream) => StructureKid::FormContent { page, stream, mcid },
            None => StructureKid::MarkedContent { page, mcid },
        })
    }
}
