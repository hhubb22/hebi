use super::*;
use pages::{Object, reference};

/// A decoded stream and its original dictionary, including any indirect references.
#[derive(Debug, PartialEq, Eq)]
pub struct Stream {
    pub reference: ObjectRef,
    pub dictionary: Vec<u8>,
    pub data: Vec<u8>,
}

pub(super) struct Budget {
    encoded: usize,
    decoded: usize,
    dictionaries: usize,
}

impl Budget {
    pub(super) fn new(limits: Limits) -> Self {
        Self {
            encoded: limits.section_bytes,
            decoded: limits.decoded_bytes,
            dictionaries: limits.section_bytes,
        }
    }

    fn charge_input(&mut self, len: u64) -> Result<usize> {
        if len > self.encoded as u64 {
            return Err(Error::Limit);
        }
        self.encoded -= len as usize;
        Ok(len as usize)
    }
}

// /Length, not a search for endstream, determines the end of binary data.
fn payload(bytes: &[u8], len: usize) -> Result<&[u8]> {
    let (raw, rest) = bytes.split_at_checked(len).ok_or(Error::Bounds)?;
    let mut end = Cursor(rest);
    end.consume(b"\r");
    end.consume(b"\n");
    if !end.0.starts_with(b"endstream") {
        return Err(Error::Invalid);
    }
    end.expect(b"endstream")?;
    end.expect(b"endobj")?;
    if end.0.is_empty() {
        return Err(Error::Limit);
    }
    Ok(raw)
}

fn bootstrap_stream<'a>(
    bytes: &'a [u8],
    kind: &[u8],
    expected: Option<u32>,
    key: Option<&standard::FileKey>,
    limit: usize,
    budget: &mut Budget,
    cancel: &Cancellation,
) -> Result<(Dict<'a>, Vec<u8>)> {
    let mut input = Cursor(bytes);
    let n = input.number()?;
    if expected.is_some_and(|id| n != u64::from(id)) || input.number()? != 0 {
        return Err(Error::Invalid);
    }
    input.expect(b"obj")?;
    let dict = input.dict()?;
    if dict.get(b"/Type") != Some(kind) {
        return Err(Error::Invalid);
    }
    input.expect(b"stream")?;
    input.stream_eol()?;
    let len = budget.charge_input(dict.number(b"/Length")?)?;
    let raw = payload(input.0, len)?;
    let clear = key.map(|k| k.decrypt(raw)).transpose()?;
    let decoded = filters::decode(
        &dict,
        clear.as_deref().map_or(raw, Vec::as_slice),
        limit,
        &mut budget.decoded,
        cancel,
    )?;
    Ok((dict, decoded))
}

impl Bootstrap<'_> {
    /// Fetch one stream, including a font program, image or Form XObject.
    pub fn stream(&self, id: ObjectRef, cancel: &Cancellation) -> Result<Stream> {
        let mut budget = Budget::new(self.limits);
        let object = self.read_object(id, &mut budget, cancel)?;
        self.decode_stream(id, object, &mut budget, cancel)
    }

    fn decode_stream(
        &self,
        id: ObjectRef,
        object: Object,
        budget: &mut Budget,
        cancel: &Cancellation,
    ) -> Result<Stream> {
        let Object::Stream { dictionary, start } = object else {
            return Err(Error::Invalid);
        };
        budget.dictionaries = budget
            .dictionaries
            .checked_sub(dictionary.len())
            .ok_or(Error::Limit)?;
        let dict = Cursor(&dictionary).dict()?;
        let length = self.resolve_from(
            dict.get(b"/Length").ok_or(Error::Invalid)?,
            Some(id),
            budget,
            cancel,
        )?;
        let mut input = Cursor(&length);
        let len = budget.charge_input(input.number()?)?;
        if !input.0.is_empty() {
            return Err(Error::Invalid);
        }
        let size = self.source.size();
        let mut range =
            crate::source::checked_range(size, start.0, len as u64).ok_or(Error::Bounds)?;
        // Leave bounded lookahead for the closing keywords and their separators.
        let lookahead = self.limits.section_bytes.min(4096) as u64;
        range.end = size.min(range.end.saturating_add(lookahead));
        let bytes = self.source.read(range, cancel)?;
        cancel.check()?;
        let raw = payload(&bytes, len)?;
        let clear = self
            .security
            .key()?
            .map(|key| key.decrypt(raw))
            .transpose()?;
        let data = filters::decode(
            &dict,
            clear.as_deref().map_or(raw, Vec::as_slice),
            self.limits.section_bytes,
            &mut budget.decoded,
            cancel,
        )?;
        cancel.check()?;
        Ok(Stream {
            reference: id,
            dictionary,
            data,
        })
    }

    /// Read /Contents for a page reference without interpreting operators or
    /// flattening stream boundaries. Repeated references retain their order.
    pub fn page_contents(&self, page: ObjectRef, cancel: &Cancellation) -> Result<Vec<Stream>> {
        let mut budget = Budget::new(self.limits);
        let Object::Value(bytes) = self.read_object(page, &mut budget, cancel)? else {
            return Err(Error::Invalid);
        };
        let dict = Cursor(&bytes).dict()?;
        if dict.get(b"/Type") != Some(b"/Page") {
            return Err(Error::Invalid);
        }
        let contents = dict.get(b"/Contents").unwrap_or(b"null");
        let indirect;
        let array = if contents == b"null" || contents.starts_with(b"[") {
            contents
        } else {
            let id = reference(&mut Cursor(contents))?;
            match self.read_object(id, &mut budget, cancel)? {
                stream @ Object::Stream { .. } => {
                    return Ok(vec![self.decode_stream(id, stream, &mut budget, cancel)?]);
                }
                Object::Value(value) => {
                    indirect = value;
                    &indirect
                }
            }
        };
        cancel.check()?;
        if array == b"null" {
            return Ok(vec![]);
        }
        let mut streams = Vec::new();
        let mut input = Cursor(array);
        input.expect(b"[")?;
        loop {
            cancel.check()?;
            input.skip();
            if input.consume(b"]") {
                return Ok(streams);
            }
            if streams.len() >= self.limits.entries {
                return Err(Error::Limit);
            }
            let id = reference(&mut input)?;
            let stream = self.read_object(id, &mut budget, cancel)?;
            streams.push(self.decode_stream(id, stream, &mut budget, cancel)?);
        }
    }

    pub(super) fn xref_stream<'b>(
        &self,
        bytes: &'b [u8],
        section: &mut BTreeMap<u32, Entry>,
        budget: &mut usize,
        cancel: &Cancellation,
    ) -> Result<Dict<'b>> {
        let (dict, decoded) = bootstrap_stream(
            bytes,
            b"/XRef",
            None,
            None,
            self.limits.section_bytes,
            &mut Budget::new(self.limits),
            cancel,
        )?;
        let widths = dict.array(b"/W", 3)?;
        if widths.len() != 3 || widths.iter().any(|&w| w > 8) || widths.iter().all(|&w| w == 0) {
            return Err(Error::Invalid);
        }
        let size = dict.number(b"/Size")?;
        let index = if dict.get(b"/Index").is_some() {
            dict.array(b"/Index", budget.saturating_mul(2))?
        } else {
            vec![0, size]
        };
        if !index.len().is_multiple_of(2) {
            return Err(Error::Invalid);
        }
        let mut remaining = &decoded[..];
        for pair in index.as_chunks::<2>().0 {
            for n in subsection(pair[0], pair[1], budget)? {
                if u64::from(n) >= size {
                    return Err(Error::Bounds);
                }
                let mut fields = [1u64, 0, 0];
                for (field, &w) in fields.iter_mut().zip(&widths) {
                    if w == 0 {
                        continue;
                    }
                    let (value, rest) = remaining
                        .split_at_checked(w as usize)
                        .ok_or(Error::Bounds)?;
                    remaining = rest;
                    *field = value.iter().fold(0, |v, &byte| (v << 8) | u64::from(byte));
                }
                let [kind, a, b] = fields;
                let entry = match kind {
                    0 => Entry::Free {
                        generation: b.try_into()?,
                    },
                    1 => Entry::Direct {
                        offset: self.physical(Logical(a))?,
                        generation: b.try_into()?,
                    },
                    2 => Entry::Compressed {
                        stream: a.try_into()?,
                        index: b.try_into()?,
                    },
                    _ => return Err(Error::Unsupported),
                };
                if section.insert(n, entry).is_some() {
                    return Err(Error::Invalid);
                }
            }
        }
        if !remaining.is_empty() {
            return Err(Error::Invalid);
        }
        Ok(dict)
    }

    /// Fetch a compressed object on demand. Its container must be a direct,
    /// generation-zero object, never another compressed object.
    pub fn compressed_object(&self, n: u32, cancel: &Cancellation) -> Result<Vec<u8>> {
        self.compressed_with_budget(n, &mut Budget::new(self.limits), cancel)
    }

    pub(super) fn compressed_with_budget(
        &self,
        n: u32,
        budget: &mut Budget,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>> {
        cancel.check()?;
        let key = self.security.key()?;
        let Some(Entry::Compressed { stream: id, index }) = self.entry(n) else {
            return Err(Error::Invalid);
        };
        let Some(Entry::Direct {
            offset,
            generation: 0,
        }) = self.entry(id)
        else {
            return Err(Error::Invalid);
        };
        let bytes = self.window(offset, cancel)?;
        let (dict, decoded) = bootstrap_stream(
            &bytes,
            b"/ObjStm",
            Some(id),
            key,
            self.limits.section_bytes,
            budget,
            cancel,
        )?;
        let count = usize::try_from(dict.number(b"/N")?)?;
        if count > self.limits.entries {
            return Err(Error::Limit);
        }
        if index as usize >= count {
            return Err(Error::Bounds);
        }
        let (header, body) = decoded
            .split_at_checked(dict.number(b"/First")?.try_into()?)
            .ok_or(Error::Bounds)?;
        let mut input = Cursor(header);
        let mut previous = None;
        let mut ids = BTreeSet::new();
        let mut start = 0;
        let mut end = body.len();
        for i in 0..count {
            let object = u32::try_from(input.number()?)?;
            let offset = usize::try_from(input.number()?)?;
            if offset >= body.len() || previous.is_some_and(|p| p >= offset) {
                return Err(Error::Bounds);
            }
            if !ids.insert(object) {
                return Err(Error::Invalid);
            }
            previous = Some(offset);
            if i == index as usize {
                if object != n {
                    return Err(Error::Invalid);
                }
                start = offset;
            } else if i == index as usize + 1 {
                end = offset
            }
        }
        input.skip();
        if !input.0.is_empty() {
            return Err(Error::Invalid);
        }
        cancel.check()?;
        Ok(body[start..end].to_vec())
    }
}
