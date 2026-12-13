use super::*;
use caseless::Caseless;
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;

fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (prefix, tail) = data.split_at_checked(n).ok_or(Error::InvalidZip)?;
    *data = tail;
    Ok(prefix)
}

// Callers take the entire fixed-size record before reading its fields.
fn word(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn dword(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn qword(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

fn bounds(end: u64, offset: u64, len: u64) -> Result<Range<u64>> {
    checked_range(end, offset, len).ok_or(Error::InvalidZip)
}

struct Directory {
    range: Range<u64>,
    count: u64,
    tail_start: u64,
    tail: Vec<u8>,
}

fn locate(source: &dyn ByteSource, cancel: &Cancellation) -> Result<Directory> {
    let eof = source.size();
    let start = eof.saturating_sub(22 + u16::MAX as u64);
    let tail = source.read(start..eof, cancel)?;
    // An EOCD signature inside the archive comment is not sufficient.
    let (end, record) = tail
        .windows(22)
        .enumerate()
        .rfind(|(i, b)| b.starts_with(b"PK\x05\x06") && i + 22 + word(b, 20) as usize == tail.len())
        .ok_or(Error::InvalidZip)?;
    if dword(record, 4) != 0 || word(record, 8) != word(record, 10) {
        return Err(Error::Unsupported);
    }
    let mut count = u64::from(word(record, 10));
    let mut size = u64::from(dword(record, 12));
    let mut offset = u64::from(dword(record, 16));
    let mut boundary = start + end as u64;
    if boundary >= 20 {
        let locator_owned;
        let locator: &[u8] = if end >= 20 {
            &tail[end - 20..end]
        } else {
            locator_owned = source.read(boundary - 20..boundary, cancel)?;
            &locator_owned
        };
        if locator.starts_with(b"PK\x06\x07") {
            if dword(locator, 4) != 0 || dword(locator, 16) != 1 {
                return Err(Error::Unsupported);
            }
            let position = qword(locator, 8);
            let z_range = bounds(boundary - 20, position, 56)?;
            let z_owned;
            let z: &[u8] = if z_range.start >= start {
                let lo = (z_range.start - start) as usize;
                let hi = (z_range.end - start) as usize;
                &tail[lo..hi]
            } else {
                z_owned = source.read(z_range, cancel)?;
                &z_owned
            };
            if !z.starts_with(b"PK\x06\x06")
                || qword(z, 4) != boundary - 20 - position - 12
                || qword(z, 16) != 0
                || qword(z, 24) != qword(z, 32)
            {
                return Err(Error::InvalidZip);
            }
            for (value, sentinel, wide) in [
                (&mut count, u16::MAX as u64, qword(z, 32)),
                (&mut size, u32::MAX as u64, qword(z, 40)),
                (&mut offset, u32::MAX as u64, qword(z, 48)),
            ] {
                if *value != sentinel && *value != wide {
                    return Err(Error::InvalidZip);
                }
                *value = wide;
            }
            boundary = position;
        }
    }
    let range = bounds(boundary, offset, size)?;
    if range.end != boundary {
        return Err(Error::InvalidZip);
    }
    Ok(Directory {
        range,
        count,
        tail_start: start,
        tail,
    })
}

fn zip64(mut extra: &[u8]) -> Result<&[u8]> {
    let mut found = None;
    while !extra.is_empty() {
        let header = take(&mut extra, 4)?;
        let value = take(&mut extra, word(header, 2) as usize)?;
        if word(header, 0) == 1 && found.replace(value).is_some() {
            return Err(Error::InvalidZip);
        }
    }
    Ok(found.unwrap_or_default())
}

fn extend(field: u32, extra: &mut &[u8]) -> Result<u64> {
    if field == u32::MAX {
        Ok(qword(take(extra, 8)?, 0))
    } else {
        Ok(u64::from(field))
    }
}

fn forbidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '"' | '*' | ':' | '<' | '>' | '?' | '\\' | '|')
        || matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{fdd0}'..='\u{fdef}' | '\u{fff0}'..='\u{ffff}' | '\u{f0000}'..)
        || (c as u32 & 0xffff) >= 0xfffe
}

fn key(path: &str) -> Result<String> {
    for component in path.split('/') {
        if component.is_empty()
            || component.len() > 255
            || component.ends_with('.')
            || component.chars().any(forbidden)
        {
            return Err(Error::InvalidPath);
        }
    }
    // Canonical normalization and full case folding are for OCF collision
    // checks only. NUL sorts descendants immediately after their parent.
    Ok(path
        .nfd()
        .default_case_fold()
        .nfd()
        .map(|c| if c == '/' { '\0' } else { c })
        .collect())
}

fn check_parents(names: &BTreeMap<String, &str>) -> Result<()> {
    // Adjacent keys suffice, including for directories without ZIP entries.
    // Avoid constructing a separate string for every possible prefix.
    for ((left, a), (right, b)) in names.iter().zip(names.iter().skip(1)) {
        let shared = left
            .split('\0')
            .zip(right.split('\0'))
            .take_while(|(x, y)| x == y)
            .count();
        if !a.split('/').take(shared).eq(b.split('/').take(shared))
            || (!a.ends_with('/') && a.split('/').count() == shared)
        {
            return Err(Error::DuplicatePath);
        }
    }
    Ok(())
}

// Bits 1 and 2 tune Deflate only. Never mask off bit 4 before comparing
// with the local header. The two observed exceptions are exact matches.
fn flag_policy(
    name: &str,
    offset: u64,
    method: u16,
    flags: u16,
    mode: Mode,
) -> Result<Option<Cause>> {
    let cause = match (method, flags) {
        (0, f) if f & !0x0808 == 0 => return Ok(None),
        (8, f) if f & !0x080e == 0 => return Ok(None),
        (0, 0x0816) if name == "mimetype" => Cause::StoredFlags,
        (8, 0x0816) if name != "mimetype" => Cause::DeflateFlags,
        _ => return Err(Error::Unsupported),
    };
    match mode {
        Mode::Strict => Err(Error::UnsupportedFlags {
            offset,
            method,
            flags,
        }),
        Mode::Compatible => Ok(Some(cause)),
    }
}

pub(super) fn read(
    source: &dyn ByteSource,
    limits: Limits,
    cancel: &Cancellation,
    options: Options<'_>,
) -> Result<BTreeMap<String, Member>> {
    let Directory {
        range,
        count,
        tail_start,
        tail,
    } = locate(source, cancel)?;
    if count > limits.entries || range.end - range.start > limits.directory_bytes {
        return Err(Error::LimitExceeded);
    }
    let directory_owned;
    let mut data: &[u8] = if range.start >= tail_start {
        let lo = (range.start - tail_start) as usize;
        let hi = (range.end - tail_start) as usize;
        &tail[lo..hi]
    } else if range.end > tail_start {
        let mut buf = source.read(range.start..tail_start, cancel)?;
        buf.extend_from_slice(&tail[..(range.end - tail_start) as usize]);
        directory_owned = buf;
        &directory_owned
    } else {
        directory_owned = source.read(range.clone(), cancel)?;
        &directory_owned
    };
    let mut by_offset = BTreeMap::new();
    let mut names = BTreeMap::new();
    for _ in 0..count {
        cancel.check()?;
        let h = take(&mut data, 46)?;
        if !h.starts_with(b"PK\x01\x02") {
            return Err(Error::InvalidZip);
        }
        let flags = word(h, 8);
        let method = word(h, 10);
        let name = std::str::from_utf8(take(&mut data, word(h, 28) as usize)?)
            .map_err(|_| Error::InvalidPath)?;
        let path = name.strip_suffix('/').unwrap_or(name);
        if names.insert(key(path)?, name).is_some() {
            return Err(Error::DuplicatePath);
        }
        if name == "mimetype" && word(h, 30) != 0 {
            return Err(Error::InvalidContainer);
        }
        let mut extra = zip64(take(&mut data, word(h, 30) as usize)?)?;
        take(&mut data, word(h, 32) as usize)?;
        let wide = dword(h, 24) == u32::MAX || dword(h, 20) == u32::MAX;
        let size = extend(dword(h, 24), &mut extra)?;
        let compressed = extend(dword(h, 20), &mut extra)?;
        let offset = extend(dword(h, 42), &mut extra)?;
        let recovery = flag_policy(name, offset, method, flags, options.mode)?;
        match word(h, 34) {
            0 => (),
            u16::MAX if dword(take(&mut extra, 4)?, 0) == 0 => (),
            _ => return Err(Error::Unsupported),
        }
        if (method == 0 && size != compressed) || (path != name && size != 0) {
            return Err(Error::InvalidZip);
        }
        let member = Member {
            flags,
            method,
            offset,
            end: 0,
            size,
            compressed,
            crc: dword(h, 16),
            wide,
            recovery,
            verified_payload: OnceLock::new(),
        };
        if by_offset.insert(offset, (name, member)).is_some() {
            return Err(Error::InvalidZip);
        }
    }
    if !data.is_empty() {
        return Err(Error::InvalidZip);
    }
    check_parents(&names)?;
    let mut members = BTreeMap::new();
    let mut end = range.start;
    for (offset, (name, mut member)) in by_offset.into_iter().rev() {
        let min = bounds(end, offset, 30 + name.len() as u64)?;
        bounds(end, min.end, member.compressed)?;
        member.end = end;
        end = offset;
        if !name.ends_with('/') {
            members.insert(name.to_owned(), member);
        } else if let Some(cause) = member.recovery {
            // Directories are never delivered, so verify this exception here.
            // 03 00 is the entire empty, final fixed-Huffman Deflate block.
            if member.compressed != 2 || member.crc != 0 || member.end != min.end + 2 {
                return Err(Error::InvalidZip);
            }
            if member.compressed > limits.compressed_bytes {
                return Err(Error::LimitExceeded);
            }
            if read_member(source, name, &member, cancel)?.1 != [3, 0] {
                return Err(Error::CorruptMember);
            }
            cancel.check()?;
            if let Some(log) = options.diagnostics {
                log.record(
                    Stage::Member,
                    Location::ZipMember {
                        offset,
                        method: member.method,
                        flags: member.flags,
                    },
                    cause,
                    Outcome::Recovered,
                );
            }
        }
    }
    Ok(members)
}

pub(super) fn read_member(
    source: &dyn ByteSource,
    path: &str,
    entry: &Member,
    cancel: &Cancellation,
) -> Result<(Range<u64>, Vec<u8>)> {
    const EXTRA_SLACK: u64 = 256;
    let header = bounds(entry.end, entry.offset, 30)?;
    let slack = if path == "mimetype" { 0 } else { EXTRA_SLACK };
    let descriptor = entry.flags & 8 != 0;
    let max_descriptor: u64 = if descriptor { 24 } else { 0 };
    let read_end = entry.end.min(
        entry
            .offset
            .saturating_add(30)
            .saturating_add(path.len() as u64)
            .saturating_add(slack)
            .saturating_add(entry.compressed)
            .saturating_add(max_descriptor),
    );
    let mut buf = source.read(entry.offset..read_end, cancel)?;
    let h = buf.get(..30).ok_or(Error::InvalidZip)?;
    if !h.starts_with(b"PK\x03\x04")
        || word(h, 6) != entry.flags
        || word(h, 8) != entry.method
        || word(h, 26) as usize != path.len()
    {
        return Err(Error::InvalidZip);
    }
    let extra_len = word(h, 28) as u64;
    if path == "mimetype" && extra_len != 0 {
        return Err(Error::InvalidContainer);
    }
    let crc_field = dword(h, 14);
    let compressed_field = dword(h, 18);
    let size_field = dword(h, 22);
    let wide = entry.wide || size_field == u32::MAX || compressed_field == u32::MAX;
    let fields = bounds(entry.end, header.end, path.len() as u64 + extra_len)?;
    let range = bounds(entry.end, fields.end, entry.compressed)?;
    let desc_len: u64 = if wide { 20 } else { 12 };
    let desc_end = if descriptor {
        entry.end.min(range.end.saturating_add(desc_len + 4))
    } else {
        range.end
    };
    if desc_end > read_end {
        let tail = source.read(read_end..desc_end, cancel)?;
        buf.extend_from_slice(&tail);
    }
    let fields_start = (fields.start - entry.offset) as usize;
    let fields_end = (fields.end - entry.offset) as usize;
    let fields_bytes = buf.get(fields_start..fields_end).ok_or(Error::InvalidZip)?;
    if !fields_bytes.starts_with(path.as_bytes()) {
        return Err(Error::InvalidZip);
    }
    let mut extra = zip64(&fields_bytes[path.len()..])?;
    let size = extend(size_field, &mut extra)?;
    let compressed = extend(compressed_field, &mut extra)?;
    if (size != entry.size && !(descriptor && size == 0))
        || (compressed != entry.compressed && !(descriptor && compressed == 0))
        || (crc_field != entry.crc && !(descriptor && crc_field == 0))
    {
        return Err(Error::InvalidZip);
    }
    let payload_start =
        usize::try_from(range.start - entry.offset).map_err(|_| Error::InvalidZip)?;
    let payload_end = usize::try_from(range.end - entry.offset).map_err(|_| Error::InvalidZip)?;
    if descriptor {
        let desc_end_idx =
            usize::try_from(desc_end - entry.offset).map_err(|_| Error::InvalidZip)?;
        let desc_bytes = buf
            .get(payload_end..desc_end_idx)
            .ok_or(Error::InvalidZip)?;
        let matches = |d: &[u8]| {
            d.len() >= desc_len as usize
                && dword(d, 0) == entry.crc
                && if wide {
                    qword(d, 4) == entry.compressed && qword(d, 12) == entry.size
                } else {
                    dword(d, 4) as u64 == entry.compressed && dword(d, 8) as u64 == entry.size
                }
        };
        if !(matches(desc_bytes) || desc_bytes.strip_prefix(b"PK\x07\x08").is_some_and(matches)) {
            return Err(Error::InvalidZip);
        }
    }
    if payload_end > buf.len() {
        return Err(Error::InvalidZip);
    }
    buf.copy_within(payload_start..payload_end, 0);
    buf.truncate(payload_end - payload_start);
    Ok((range, buf))
}
