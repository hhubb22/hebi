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
        let locator = if end >= 20 {
            tail[end - 20..end].to_vec()
        } else {
            source.read(boundary - 20..boundary, cancel)?
        };
        if locator.starts_with(b"PK\x06\x07") {
            if dword(&locator, 4) != 0 || dword(&locator, 16) != 1 {
                return Err(Error::Unsupported);
            }
            let position = qword(&locator, 8);
            let z = source.read(bounds(boundary - 20, position, 56)?, cancel)?;
            if !z.starts_with(b"PK\x06\x06")
                || qword(&z, 4) != boundary - 20 - position - 12
                || qword(&z, 16) != 0
                || qword(&z, 24) != qword(&z, 32)
            {
                return Err(Error::InvalidZip);
            }
            for (value, sentinel, wide) in [
                (&mut count, u16::MAX as u64, qword(&z, 32)),
                (&mut size, u32::MAX as u64, qword(&z, 40)),
                (&mut offset, u32::MAX as u64, qword(&z, 48)),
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
    Ok(Directory { range, count })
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

pub(super) fn read(
    source: &dyn ByteSource,
    limits: Limits,
    cancel: &Cancellation,
) -> Result<BTreeMap<String, Member>> {
    let Directory { range, count } = locate(source, cancel)?;
    if count > limits.entries || range.end - range.start > limits.directory_bytes {
        return Err(Error::LimitExceeded);
    }
    let directory = source.read(range.clone(), cancel)?;
    let mut data = directory.as_slice();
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
        // Only Deflate tuning, the data descriptor and UTF-8 are supported.
        if flags & !0x080e != 0 || !matches!(method, 0 | 8) {
            return Err(Error::Unsupported);
        }
        let name = std::str::from_utf8(take(&mut data, word(h, 28) as usize)?)
            .map_err(|_| Error::InvalidPath)?;
        let path = name.strip_suffix('/').unwrap_or(name);
        if names.insert(key(path)?, name).is_some() {
            return Err(Error::DuplicatePath);
        }
        let mut extra = zip64(take(&mut data, word(h, 30) as usize)?)?;
        take(&mut data, word(h, 32) as usize)?;
        let wide = dword(h, 24) == u32::MAX || dword(h, 20) == u32::MAX;
        let size = extend(dword(h, 24), &mut extra)?;
        let compressed = extend(dword(h, 20), &mut extra)?;
        let offset = extend(dword(h, 42), &mut extra)?;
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
        }
    }
    Ok(members)
}

pub(super) fn payload(
    source: &dyn ByteSource,
    path: &str,
    entry: &Member,
    cancel: &Cancellation,
) -> Result<Range<u64>> {
    let header = bounds(entry.end, entry.offset, 30)?;
    let h = source.read(header.clone(), cancel)?;
    if !h.starts_with(b"PK\x03\x04")
        || word(&h, 6) != entry.flags
        || word(&h, 8) != entry.method
        || word(&h, 26) as usize != path.len()
    {
        return Err(Error::InvalidZip);
    }
    let extra_len = word(&h, 28) as u64;
    if path == "mimetype" && extra_len != 0 {
        return Err(Error::InvalidContainer);
    }
    let fields = bounds(entry.end, header.end, path.len() as u64 + extra_len)?;
    let bytes = source.read(fields.clone(), cancel)?;
    if !bytes.starts_with(path.as_bytes()) {
        return Err(Error::InvalidZip);
    }
    let mut extra = zip64(&bytes[path.len()..])?;
    let range = bounds(entry.end, fields.end, entry.compressed)?;
    let size = extend(dword(&h, 22), &mut extra)?;
    let compressed = extend(dword(&h, 18), &mut extra)?;
    let descriptor = entry.flags & 8 != 0;
    if (size != entry.size && !(descriptor && size == 0))
        || (compressed != entry.compressed && !(descriptor && compressed == 0))
        || (dword(&h, 14) != entry.crc && !(descriptor && dword(&h, 14) == 0))
    {
        return Err(Error::InvalidZip);
    }
    if descriptor {
        let wide = entry.wide || dword(&h, 22) == u32::MAX || dword(&h, 18) == u32::MAX;
        let len = if wide { 20 } else { 12 };
        let descriptor = source.read(
            range.end..entry.end.min(range.end.saturating_add(len + 4)),
            cancel,
        )?;
        let matches = |d: &[u8]| {
            d.len() >= len as usize
                && dword(d, 0) == entry.crc
                && if wide {
                    qword(d, 4) == entry.compressed && qword(d, 12) == entry.size
                } else {
                    dword(d, 4) as u64 == entry.compressed && dword(d, 8) as u64 == entry.size
                }
        };
        if !(matches(&descriptor) || descriptor.strip_prefix(b"PK\x07\x08").is_some_and(matches)) {
            return Err(Error::InvalidZip);
        }
    }
    Ok(range)
}
