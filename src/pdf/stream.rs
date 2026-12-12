use super::*;
use miniz_oxide::inflate::{TINFLStatus, decompress_to_vec_zlib_with_limit};

fn stream<'a>(
    bytes: &'a [u8],
    kind: &[u8],
    expected: Option<u32>,
    limit: usize,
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
    input.consume(b"\r");
    if !input.consume(b"\n") {
        return Err(Error::Invalid);
    }
    let len = dict.number(b"/Length")?.try_into()?;
    let (raw, rest) = input.0.split_at_checked(len).ok_or(Error::Bounds)?;
    let mut end = Cursor(rest);
    end.expect(b"endstream")?;
    end.expect(b"endobj")?;
    let mut decoded = match dict.get(b"/Filter") {
        None => raw.to_vec(),
        Some(b"/FlateDecode" | b"[/FlateDecode]") => decompress_to_vec_zlib_with_limit(raw, limit)
            .map_err(|e| {
                if e.status == TINFLStatus::HasMoreOutput {
                    Error::Limit
                } else {
                    Error::Invalid
                }
            })?,
        _ => return Err(Error::Unsupported),
    };
    if let Some(params) = dict.get(b"/DecodeParms") {
        let p = Cursor(params).dict()?;
        match p.optional(b"/Predictor")?.unwrap_or(1) {
            1 => (),
            10..=15
                if p.optional(b"/Colors")?.unwrap_or(1) == 1
                    && p.optional(b"/BitsPerComponent")?.unwrap_or(8) == 8 =>
            {
                png_rows(
                    &mut decoded,
                    p.optional(b"/Columns")?.unwrap_or(1).try_into()?,
                )?;
            }
            _ => return Err(Error::Unsupported),
        }
    }
    Ok((dict, decoded))
}

// PNG predictors for single-channel 8-bit rows, common in xref streams.
fn png_rows(data: &mut Vec<u8>, width: usize) -> Result<()> {
    if width == 0 || width >= data.len() || !data.len().is_multiple_of(width + 1) {
        return Err(Error::Invalid);
    }
    let mut out = 0;
    for row in (0..data.len()).step_by(width + 1) {
        let filter = data[row];
        for x in 0..width {
            let left = if x == 0 { 0 } else { data[out - 1] };
            let up = if row == 0 { 0 } else { data[out - width] };
            let pred = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((left as u16 + up as u16) / 2) as u8,
                4 => {
                    let corner = if row == 0 || x == 0 {
                        0
                    } else {
                        data[out - width - 1]
                    };
                    let p = i32::from(left) + i32::from(up) - i32::from(corner);
                    [left, up, corner]
                        .into_iter()
                        .min_by_key(|&c| (p - i32::from(c)).abs())
                        .unwrap()
                }
                _ => return Err(Error::Invalid),
            };
            data[out] = data[row + x + 1].wrapping_add(pred);
            out += 1;
        }
    }
    data.truncate(out);
    Ok(())
}

impl Bootstrap<'_> {
    pub(super) fn xref_stream<'b>(
        &self,
        bytes: &'b [u8],
        section: &mut BTreeMap<u32, Entry>,
        budget: &mut usize,
    ) -> Result<Dict<'b>> {
        let (dict, decoded) = stream(bytes, b"/XRef", None, self.limits.section_bytes)?;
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
        if self.encrypted {
            return Err(Error::Encrypted);
        }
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
        let (dict, decoded) = stream(&bytes, b"/ObjStm", Some(id), self.limits.section_bytes)?;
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
