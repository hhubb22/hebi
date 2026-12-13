use super::*;
use pages::Object;
use std::collections::HashMap;

const OBJSTM_PROBE_BYTES: u64 = 4096;

struct CachedObjStm {
    body: Vec<u8>,
    entries: Vec<(u32, usize, usize)>,
    // Retained storage and per-use charges differ for filtered streams.
    bytes: usize,
    encoded_cost: usize,
    decoded_cost: usize,
}

struct LruNode {
    key: u32,
    value: CachedObjStm,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Bounded LRU cache of validated `/ObjStm` bodies and parsed header indices.
pub(super) struct ObjStmCache {
    budget: usize,
    used: usize,
    map: HashMap<u32, usize>,
    nodes: Vec<Option<LruNode>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl ObjStmCache {
    pub(super) fn new(budget: usize) -> Self {
        Self {
            budget,
            used: 0,
            map: HashMap::new(),
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    fn detach(&mut self, slot: usize) {
        let (prev, next) = {
            let node = self.nodes[slot].as_mut().expect("occupied LRU slot");
            let links = (node.prev, node.next);
            node.prev = None;
            node.next = None;
            links
        };
        if let Some(p) = prev {
            self.nodes[p].as_mut().expect("occupied prev slot").next = next;
        } else {
            self.head = next;
        }
        if let Some(n) = next {
            self.nodes[n].as_mut().expect("occupied next slot").prev = prev;
        } else {
            self.tail = prev;
        }
    }

    fn attach_head(&mut self, slot: usize) {
        let old_head = self.head;
        {
            let node = self.nodes[slot].as_mut().expect("occupied LRU slot");
            node.prev = None;
            node.next = old_head;
        }
        if let Some(h) = old_head {
            self.nodes[h].as_mut().expect("occupied head slot").prev = Some(slot);
        } else {
            self.tail = Some(slot);
        }
        self.head = Some(slot);
    }

    fn remove_slot(&mut self, slot: usize) {
        self.detach(slot);
        let node = self.nodes[slot].take().expect("occupied LRU slot");
        self.map.remove(&node.key);
        self.used -= node.value.bytes;
        self.free.push(slot);
    }

    fn evict_lru(&mut self) -> bool {
        let Some(slot) = self.tail else {
            return false;
        };
        self.remove_slot(slot);
        true
    }

    fn get(&mut self, stream_id: u32) -> Option<&CachedObjStm> {
        let &slot = self.map.get(&stream_id)?;
        if self.head != Some(slot) {
            self.detach(slot);
            self.attach_head(slot);
        }
        Some(&self.nodes[slot].as_ref().expect("occupied LRU slot").value)
    }

    fn insert(&mut self, stream_id: u32, value: CachedObjStm) {
        if value.bytes > self.budget {
            return;
        }
        if let Some(&old_slot) = self.map.get(&stream_id) {
            self.remove_slot(old_slot);
        }
        while self.used.saturating_add(value.bytes) > self.budget {
            if !self.evict_lru() {
                return;
            }
        }
        let slot = self.free.pop().unwrap_or_else(|| {
            self.nodes.push(None);
            self.nodes.len() - 1
        });
        self.used += value.bytes;
        self.nodes[slot] = Some(LruNode {
            key: stream_id,
            value,
            prev: None,
            next: None,
        });
        self.attach_head(slot);
        self.map.insert(stream_id, slot);
    }
}

fn extract_objstm_entry(entry: &CachedObjStm, object_id: u32, index: usize) -> Result<Vec<u8>> {
    let &(obj, start, end) = entry.entries.get(index).ok_or(Error::Bounds)?;
    if obj != object_id {
        return Err(Error::Invalid);
    }
    Ok(entry.body[start..end].to_vec())
}

/// Parse an `/ObjStm` header prefix. Returns `Ok(None)` only when the buffer
/// appears truncated before the end of the `stream` EOL delimiter.
fn parse_objstm_header<'a>(bytes: &'a [u8], expected: u32) -> Result<Option<(Dict<'a>, usize)>> {
    let mut input = Cursor(bytes);
    let n = match input.number() {
        Ok(n) => n,
        Err(Error::Invalid) if input.0.is_empty() => return Ok(None),
        Err(e) => return Err(e),
    };
    if n != u64::from(expected) {
        return if input.0.is_empty() {
            Ok(None)
        } else {
            Err(Error::Invalid)
        };
    }
    let generation = match input.number() {
        Ok(generation) => generation,
        Err(Error::Invalid) if input.0.is_empty() => return Ok(None),
        Err(e) => return Err(e),
    };
    if generation != 0 {
        return if input.0.is_empty() {
            Ok(None)
        } else {
            Err(Error::Invalid)
        };
    }
    match input.expect(b"obj") {
        Ok(()) => (),
        Err(Error::Invalid) if input.0.is_empty() => return Ok(None),
        Err(e) => return Err(e),
    }
    let dict = match input.dict() {
        Ok(dict) => dict,
        Err(Error::Invalid) => return Ok(None),
        Err(e) => return Err(e),
    };
    if dict.get(b"/Type") != Some(b"/ObjStm") {
        return Err(Error::Invalid);
    }
    match input.expect(b"stream") {
        Ok(()) => (),
        Err(Error::Invalid) if input.0.is_empty() => return Ok(None),
        Err(e) => return Err(e),
    }
    match input.stream_eol() {
        Ok(()) => (),
        Err(Error::Invalid) if input.0.is_empty() || input.0 == b"\r" => return Ok(None),
        Err(e) => return Err(e),
    }
    Ok(Some((dict, bytes.len() - input.0.len())))
}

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
pub(super) fn payload(bytes: &[u8], len: usize) -> Result<(&[u8], &[u8])> {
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
    Ok((raw, end.0))
}

fn bootstrap_stream<'a>(
    input: &mut Cursor<'a>,
    kind: &[u8],
    expected: Option<u32>,
    key: Option<&standard::FileKey>,
    limit: usize,
    budget: &mut Budget,
    cancel: &Cancellation,
) -> Result<(Dict<'a>, Vec<u8>)> {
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
    let (raw, rest) = payload(input.0, len)?;
    input.0 = rest;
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
        let (raw, _) = payload(&bytes, len)?;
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
            let id = Cursor(contents).reference()?;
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
            let id = input.reference()?;
            let stream = self.read_object(id, &mut budget, cancel)?;
            streams.push(self.decode_stream(id, stream, &mut budget, cancel)?);
        }
    }

    pub(super) fn xref_stream<'b>(
        &self,
        input: &mut Cursor<'b>,
        section: &mut BTreeMap<u32, Entry>,
        budget: &mut usize,
        cancel: &Cancellation,
    ) -> Result<Dict<'b>> {
        if !input.0.first().is_some_and(u8::is_ascii_digit) {
            return Err(Error::Invalid);
        }
        let (dict, decoded) = bootstrap_stream(
            input,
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
        if let Some(entry) = self
            .objstm_cache
            .borrow_mut()
            .as_mut()
            .and_then(|cache| cache.get(id))
        {
            // A cache hit saves I/O, but repeated references still consume the
            // caller's budget, including intermediate filter outputs.
            budget.charge_input(entry.encoded_cost as u64)?;
            budget.decoded = budget
                .decoded
                .checked_sub(entry.decoded_cost)
                .ok_or(Error::Limit)?;
            return extract_objstm_entry(entry, n, index as usize);
        }
        let entry = self.load_objstm(id, offset, key, budget, cancel)?;
        let result = extract_objstm_entry(&entry, n, index as usize)?;
        self.objstm_cache
            .borrow_mut()
            .get_or_insert_with(|| Box::new(ObjStmCache::new(self.limits.decoded_bytes)))
            .insert(id, entry);
        Ok(result)
    }

    fn load_objstm(
        &self,
        id: u32,
        offset: Physical,
        key: Option<&standard::FileKey>,
        budget: &mut Budget,
        cancel: &Cancellation,
    ) -> Result<CachedObjStm> {
        let source_size = self.source.size();
        let available = source_size.saturating_sub(offset.0);
        let limit = available.min(self.limits.section_bytes as u64);
        let mut probe_len = limit.min(OBJSTM_PROBE_BYTES);
        let mut probe = loop {
            let bytes = self.source.read(offset.0..offset.0 + probe_len, cancel)?;
            cancel.check()?;
            match parse_objstm_header(&bytes, id)? {
                Some(_) => break bytes,
                None if probe_len < limit => {
                    probe_len = limit.min(probe_len.saturating_mul(2));
                }
                None => return Err(Error::Invalid),
            }
        };
        let (header_len, len) = {
            let (dict, header_len) = parse_objstm_header(&probe, id)?.ok_or(Error::Invalid)?;
            let len = budget.charge_input(dict.number(b"/Length")?)?;
            (header_len, len)
        };
        let payload_start = offset
            .0
            .checked_add(header_len as u64)
            .ok_or(Error::Bounds)?;
        let payload_range = crate::source::checked_range(source_size, payload_start, len as u64)
            .ok_or(Error::Bounds)?;
        if payload(&probe[header_len..], len).is_err() {
            // Leave bounded lookahead for the closing keywords and their separators.
            let lookahead = self.limits.section_bytes.min(4096) as u64;
            let target_end = source_size.min(payload_range.end.saturating_add(lookahead));
            let probe_end = offset.0 + probe.len() as u64;
            if probe_end < target_end {
                let tail = self.source.read(probe_end..target_end, cancel)?;
                cancel.check()?;
                probe.extend_from_slice(&tail);
            }
        }
        let (dict, _) = parse_objstm_header(&probe, id)?.ok_or(Error::Invalid)?;
        let (raw, _) = payload(&probe[header_len..], len)?;
        let clear = key.map(|k| k.decrypt(raw)).transpose()?;
        let before_decode = budget.decoded;
        let decoded = filters::decode(
            &dict,
            clear.as_deref().map_or(raw, Vec::as_slice),
            self.limits.section_bytes,
            &mut budget.decoded,
            cancel,
        )?;
        let count = usize::try_from(dict.number(b"/N")?)?;
        if count > self.limits.entries {
            return Err(Error::Limit);
        }
        let first: usize = dict.number(b"/First")?.try_into()?;
        let (header, body) = decoded.split_at_checked(first).ok_or(Error::Bounds)?;
        let mut input = Cursor(header);
        let mut previous: Option<usize> = None;
        let mut ids = BTreeSet::new();
        let mut pairs = Vec::new();
        for i in 0..count {
            if i.is_multiple_of(8192) {
                cancel.check()?;
            }
            let object = u32::try_from(input.number()?)?;
            let obj_offset = usize::try_from(input.number()?)?;
            if obj_offset >= body.len() || previous.is_some_and(|p| p >= obj_offset) {
                return Err(Error::Bounds);
            }
            if !ids.insert(object) {
                return Err(Error::Invalid);
            }
            previous = Some(obj_offset);
            pairs.push((object, obj_offset));
        }
        input.skip();
        if !input.0.is_empty() {
            return Err(Error::Invalid);
        }
        cancel.check()?;
        let mut entries = Vec::with_capacity(pairs.len());
        for i in 0..pairs.len() {
            let (object, start) = pairs[i];
            let end = pairs.get(i + 1).map_or(body.len(), |&(_, next)| next);
            entries.push((object, start, end));
        }
        let body = body.to_vec();
        let bytes = body
            .len()
            .saturating_add(
                entries
                    .len()
                    .saturating_mul(std::mem::size_of::<(u32, usize, usize)>()),
            );
        Ok(CachedObjStm {
            body,
            entries,
            bytes,
            encoded_cost: len,
            decoded_cost: before_decode - budget.decoded,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_entry(object: u32, payload: &[u8]) -> CachedObjStm {
        let body = payload.to_vec();
        let entries = vec![(object, 0, body.len())];
        let bytes = body.len() + std::mem::size_of::<(u32, usize, usize)>();
        CachedObjStm {
            body,
            entries,
            bytes,
            encoded_cost: payload.len(),
            decoded_cost: payload.len(),
        }
    }

    #[test]
    fn objstm_cache_evicts_lru_and_skips_oversized_entries() {
        let entry_size = 10 + std::mem::size_of::<(u32, usize, usize)>();
        let mut cache = ObjStmCache::new(entry_size * 2);

        cache.insert(1, make_entry(10, &[b'a'; 10]));
        cache.insert(2, make_entry(20, &[b'b'; 10]));
        assert_eq!(cache.used, entry_size * 2);

        // Touch stream 1 so stream 2 becomes the least recently used entry.
        assert_eq!(cache.get(1).unwrap().body, [b'a'; 10]);

        // Inserting stream 3 must evict stream 2, keeping streams 1 and 3.
        cache.insert(3, make_entry(30, &[b'c'; 10]));
        assert!(cache.used <= cache.budget);
        assert!(cache.get(2).is_none());
        assert_eq!(cache.get(1).unwrap().body, [b'a'; 10]);
        assert_eq!(cache.get(3).unwrap().body, [b'c'; 10]);

        // An entry larger than the total budget is skipped without evicting existing entries.
        cache.insert(4, make_entry(40, &[b'd'; 100]));
        assert!(cache.get(4).is_none());
        assert_eq!(cache.get(1).unwrap().body, [b'a'; 10]);
        assert_eq!(cache.get(3).unwrap().body, [b'c'; 10]);
        assert!(cache.used <= cache.budget);
    }
}
