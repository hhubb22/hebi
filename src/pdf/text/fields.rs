use super::*;
use crate::pdf::pages::real;

#[derive(Debug, PartialEq, Eq)]
pub struct DocumentInfo {
    pub reference: ObjectRef,
    pub title: Option<TextString>,
    pub author: Option<TextString>,
    pub subject: Option<TextString>,
    pub keywords: Option<TextString>,
    pub creator: Option<TextString>,
    pub producer: Option<TextString>,
    pub creation_date: Option<TextString>,
    pub mod_date: Option<TextString>,
}

#[derive(Debug, PartialEq)]
pub struct Outline {
    pub reference: ObjectRef,
    pub title: TextString,
    pub destination: Option<Destination>,
    pub children: Vec<Outline>,
}

#[derive(Debug, PartialEq)]
pub struct Destination {
    /// Native destination syntax, including names and non-XYZ destinations.
    pub syntax: Vec<u8>,
    pub xyz: Option<Xyz>,
}

#[derive(Debug, PartialEq)]
pub struct Xyz {
    pub page: ObjectRef,
    pub left: Option<f64>,
    pub top: Option<f64>,
    pub zoom: Option<f64>,
}

#[derive(Debug, PartialEq)]
pub struct Annotation {
    pub page: ObjectRef,
    pub reference: Option<ObjectRef>,
    pub subtype: Vec<u8>,
    pub flags: u32,
    /// The native /OC reference or membership dictionary.
    pub optional_content: Option<Vec<u8>>,
    pub contents: Option<TextString>,
    pub title: Option<TextString>,
    pub subject: Option<TextString>,
    pub rect: [f64; 4],
    /// Unmodified vertex order in default user space.
    pub quads: Vec<[[f64; 2]; 4]>,
    /// A single indirect /AP /N, not a selected appearance state.
    pub normal_appearance: Option<ObjectRef>,
}

impl Bootstrap<'_> {
    pub fn document_info(&self, cancel: &Cancellation) -> Result<Option<DocumentInfo>> {
        cancel.check()?;
        let Some(id) = self.info() else {
            return Ok(None);
        };
        let mut reader = Reader::new(self, cancel)?;
        let bytes = reader.object(id)?;
        let dict = Cursor(&bytes).dict()?;
        Ok(Some(DocumentInfo {
            reference: id,
            title: reader.text(&dict, b"/Title")?,
            author: reader.text(&dict, b"/Author")?,
            subject: reader.text(&dict, b"/Subject")?,
            keywords: reader.text(&dict, b"/Keywords")?,
            creator: reader.text(&dict, b"/Creator")?,
            producer: reader.text(&dict, b"/Producer")?,
            creation_date: reader.text(&dict, b"/CreationDate")?,
            mod_date: reader.text(&dict, b"/ModDate")?,
        }))
    }

    /// Follow /First and /Next in document order, independent of open state.
    pub fn outlines(&self, cancel: &Cancellation) -> Result<Vec<Outline>> {
        let mut reader = Reader::new(self, cancel)?;
        let Some(root) = reader.catalog_ref(b"/Outlines")? else {
            return Ok(vec![]);
        };
        let bytes = reader.visit(root)?;
        reader.outline_children(root, &Cursor(&bytes).dict()?, 0)
    }

    pub fn page_annotations(
        &self,
        page: ObjectRef,
        cancel: &Cancellation,
    ) -> Result<Vec<Annotation>> {
        let mut reader = Reader::new(self, cancel)?;
        let bytes = reader.page(page)?;
        let Some(array) = reader.field(&Cursor(&bytes).dict()?, b"/Annots")? else {
            return Ok(vec![]);
        };
        let mut input = Cursor(&array);
        input.expect(b"[")?;
        let mut out = Vec::new();
        loop {
            input.skip();
            if input.consume(b"]") {
                return Ok(out);
            }
            reader.entry()?;
            let raw = input.value(0)?;
            let id = if raw.starts_with(b"<<") {
                None
            } else {
                Some(reference(&mut Cursor(raw))?)
            };
            let bytes = reader.resolve(raw)?;
            out.push(reader.annotation(page, id, &Cursor(&bytes).dict()?)?);
        }
    }
}

impl Reader<'_, '_> {
    fn outline_children(
        &mut self,
        parent: ObjectRef,
        dict: &Dict<'_>,
        depth: usize,
    ) -> Result<Vec<Outline>> {
        let mut next = optional_ref(dict, b"/First")?;
        let mut out = Vec::new();
        while let Some(id) = next {
            if depth >= MAX_DEPTH {
                return Err(Error::Limit);
            }
            let bytes = self.visit(id)?;
            let item = Cursor(&bytes).dict()?;
            if optional_ref(&item, b"/Parent")? != Some(parent) {
                return Err(Error::Invalid);
            }
            out.push(Outline {
                reference: id,
                title: self.text(&item, b"/Title")?.ok_or(Error::Invalid)?,
                destination: self.destination(&item)?,
                children: self.outline_children(id, &item, depth + 1)?,
            });
            next = optional_ref(&item, b"/Next")?;
        }
        if let Some(last) = optional_ref(dict, b"/Last")?
            && out.last().map(|item| item.reference) != Some(last)
        {
            return Err(Error::Invalid);
        }
        Ok(out)
    }

    fn destination(&mut self, dict: &Dict<'_>) -> Result<Option<Destination>> {
        let syntax = if let Some(dest) = self.field(dict, b"/Dest")? {
            dest
        } else if let Some(action) = self.field(dict, b"/A")? {
            let action = Cursor(&action).dict()?;
            if action.get(b"/S") != Some(b"/GoTo") {
                return Ok(None);
            }
            self.field(&action, b"/D")?.ok_or(Error::Invalid)?
        } else {
            return Ok(None);
        };
        let mut xyz = None;
        let mut input = Cursor(&syntax);
        if input.consume(b"[") {
            let page = reference(&mut input)?;
            self.page(page)?;
            if self.resolve(input.value(0)?)? == b"/XYZ" {
                let mut coords = [None; 3];
                for coord in &mut coords {
                    let value = self.resolve(input.value(0)?)?;
                    if value != b"null" {
                        *coord = Some(real(&value)?);
                    }
                }
                input.expect(b"]")?;
                let [left, top, zoom] = coords;
                if zoom.is_some_and(|n| n < 0.) {
                    return Err(Error::Invalid);
                }
                xyz = Some(Xyz {
                    page,
                    left,
                    top,
                    zoom,
                });
            }
        } else if !syntax.starts_with(b"/") {
            // Named destinations are byte strings, not text strings.
            string_bytes(&syntax)?;
        }
        Ok(Some(Destination { syntax, xyz }))
    }

    fn annotation(
        &mut self,
        page: ObjectRef,
        id: Option<ObjectRef>,
        dict: &Dict<'_>,
    ) -> Result<Annotation> {
        if optional_ref(dict, b"/P")?.is_some_and(|p| p != page) {
            return Err(Error::Invalid);
        }
        let subtype = self
            .field(dict, b"/Subtype")?
            .filter(|v| v.starts_with(b"/"))
            .ok_or(Error::Invalid)?;
        let coords = self.field(dict, b"/Rect")?.ok_or(Error::Invalid)?;
        let mut input = Cursor(&coords);
        input.expect(b"[")?;
        let mut rect = [0.; 4];
        for coord in &mut rect {
            *coord = real(&self.resolve(input.value(0)?)?)?;
        }
        input.expect(b"]")?;
        let mut quads = Vec::new();
        if let Some(points) = self.field(dict, b"/QuadPoints")? {
            let mut input = Cursor(&points);
            input.expect(b"[")?;
            loop {
                input.skip();
                if input.consume(b"]") {
                    break;
                }
                self.entry()?;
                let mut quad = [[0.; 2]; 4];
                for coord in quad.as_flattened_mut() {
                    *coord = real(&self.resolve(input.value(0)?)?)?;
                }
                quads.push(quad);
            }
        }
        let mut normal_appearance = None;
        if let Some(ap) = self.field(dict, b"/AP")?
            && let Some(normal) = Cursor(&ap).dict()?.get(b"/N")
            && !normal.starts_with(b"<<")
            && normal != b"null"
        {
            normal_appearance = Some(reference(&mut Cursor(normal))?);
        }
        Ok(Annotation {
            page,
            reference: id,
            subtype,
            flags: match self.field(dict, b"/F")? {
                Some(raw) => Cursor(&raw).number()?.try_into()?,
                None => 0,
            },
            optional_content: dict
                .get(b"/OC")
                .filter(|v| *v != b"null")
                .map(<[u8]>::to_vec),
            contents: self.text(dict, b"/Contents")?,
            title: self.text(dict, b"/T")?,
            subject: self.text(dict, b"/Subj")?,
            rect,
            quads,
            normal_appearance,
        })
    }
}
