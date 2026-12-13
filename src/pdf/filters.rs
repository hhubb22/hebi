//! PDF stream filters shared by bootstrap, page content and resource reads.
use super::*;
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus, inflate::stream::InflateState};

fn stages(value: Option<&[u8]>) -> Result<Vec<&[u8]>> {
    let Some(value) = value.filter(|v| *v != b"null") else {
        return Ok(vec![]);
    };
    let mut input = Cursor(value);
    if !input.consume(b"[") {
        return Ok(vec![value]);
    }
    let mut items = Vec::new();
    loop {
        input.skip();
        if input.consume(b"]") {
            return Ok(items);
        }
        if items.len() >= 32 {
            return Err(Error::Limit);
        }
        items.push(input.value(0)?);
    }
}

pub(super) fn decode(
    dict: &Dict<'_>,
    raw: &[u8],
    limit: usize,
    remaining: &mut usize,
    cancel: &Cancellation,
) -> Result<Vec<u8>> {
    cancel.check()?;
    if dict.get(b"/F").is_some_and(|f| f != b"null") {
        return Err(Error::Unsupported);
    }
    let filters = stages(dict.get(b"/Filter"))?;
    // Reject Crypt before running any earlier stage, even in a malformed chain.
    if filters.contains(&b"/Crypt".as_slice()) {
        return Err(Error::Encrypted);
    }
    let declared = dict.get(b"/DecodeParms").filter(|v| *v != b"null");
    let params = stages(declared)?;
    if declared.is_some() && params.len() != filters.len() {
        return Err(Error::Invalid);
    }
    if filters.is_empty() {
        *remaining = remaining.checked_sub(raw.len()).ok_or(Error::Limit)?;
        return Ok(raw.to_vec());
    }
    let mut data = raw;
    let mut output = Vec::new();
    for (i, name) in filters.into_iter().enumerate() {
        let cap = limit.min(*remaining);
        output = match name {
            b"/FlateDecode" => inflate(data, cap, cancel)?,
            b"/ASCII85Decode" => ascii85(data, cap, cancel)?,
            name if name.starts_with(b"/") => return Err(Error::Unsupported),
            _ => return Err(Error::Invalid),
        };
        // Count the full expansion, before a predictor removes its row tags.
        *remaining -= output.len();
        if let Some(&value) = params.get(i).filter(|&&v| v != b"null") {
            let p = Cursor(value).dict()?;
            match (name, p.optional(b"/Predictor")?.unwrap_or(1)) {
                (_, 1) => (),
                (b"/FlateDecode", 10..=15)
                    if p.optional(b"/Colors")?.unwrap_or(1) == 1
                        && p.optional(b"/BitsPerComponent")?.unwrap_or(8) == 8 =>
                {
                    png_rows(
                        &mut output,
                        p.optional(b"/Columns")?.unwrap_or(1).try_into()?,
                        cancel,
                    )?;
                }
                _ => return Err(Error::Unsupported),
            }
        }
        data = &output;
    }
    cancel.check()?;
    Ok(output)
}

fn append(out: &mut Vec<u8>, bytes: &[u8], cap: usize) -> Result<()> {
    if bytes.len() > cap - out.len() {
        return Err(Error::Limit);
    }
    out.try_reserve(bytes.len()).map_err(|_| Error::Limit)?;
    out.extend_from_slice(bytes);
    Ok(())
}

fn inflate(input: &[u8], cap: usize, cancel: &Cancellation) -> Result<Vec<u8>> {
    let mut state = InflateState::new_boxed(DataFormat::Zlib);
    let mut out = Vec::new();
    let mut buf = [0; 8192];
    let mut total_in = 0;
    loop {
        cancel.check()?;
        let end = input.len().min(total_in + buf.len());
        // Allow a one-byte probe at the exact limit so the decoder can still
        // verify the checksum and report StreamEnd without appending more data.
        let size = buf.len().min((cap - out.len()).saturating_add(1));
        let result = miniz_oxide::inflate::stream::inflate(
            &mut state,
            &input[total_in..end],
            &mut buf[..size],
            MZFlush::None,
        );
        let done = match result.status {
            Ok(MZStatus::Ok) | Err(MZError::Buf) => false,
            Ok(MZStatus::StreamEnd) => true,
            Ok(MZStatus::NeedDict) | Err(_) => return Err(Error::Invalid),
        };
        total_in += result.bytes_consumed;
        let count = result.bytes_written;
        append(&mut out, &buf[..count], cap)?;
        if done {
            if total_in != input.len() {
                return Err(Error::Invalid);
            }
            return Ok(out);
        }
        if count == 0 && result.bytes_consumed == 0 {
            return Err(Error::Invalid);
        }
    }
}

fn ascii85(input: &[u8], cap: usize, cancel: &Cancellation) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut digits = 0;
    let mut value = 0u64;
    for (i, &byte) in input.iter().enumerate() {
        if i.is_multiple_of(8192) {
            cancel.check()?;
        }
        match byte {
            c if space(c) => continue,
            b'z' if digits == 0 => append(&mut out, &[0; 4], cap)?,
            b'!'..=b'u' => {
                value = value * 85 + u64::from(byte - b'!');
                digits += 1;
                if digits == 5 {
                    let word = u32::try_from(value).map_err(|_| Error::Invalid)?;
                    append(&mut out, &word.to_be_bytes(), cap)?;
                    digits = 0;
                    value = 0;
                }
            }
            b'~' if digits != 1 && input.get(i + 1) == Some(&b'>') => {
                if !input[i + 2..].iter().copied().all(space) {
                    return Err(Error::Invalid);
                }
                if digits != 0 {
                    for _ in digits..5 {
                        value = value * 85 + 84;
                    }
                    let word = u32::try_from(value).map_err(|_| Error::Invalid)?;
                    append(&mut out, &word.to_be_bytes()[..digits - 1], cap)?;
                }
                return Ok(out);
            }
            _ => return Err(Error::Invalid),
        }
    }
    Err(Error::Invalid)
}

// PNG predictors for single-channel 8-bit rows, common in xref streams.
fn png_rows(data: &mut Vec<u8>, width: usize, cancel: &Cancellation) -> Result<()> {
    if width == 0 || width >= data.len() || !data.len().is_multiple_of(width + 1) {
        return Err(Error::Invalid);
    }
    let mut out = 0;
    for row in (0..data.len()).step_by(width + 1) {
        let filter = data[row];
        for x in 0..width {
            if out % 8192 == 0 {
                cancel.check()?;
            }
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
