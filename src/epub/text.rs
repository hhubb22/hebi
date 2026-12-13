//! Decode text after ZIP verification. No guessing, replacement characters,
//! external encoding labels or changes to the member returned by Container.
use super::{Cancellation, Error, Result};
use Error::{BadEncoding, InvalidPublication};

const SPACE: [char; 4] = [' ', '\t', '\r', '\n'];

fn decode(bytes: Vec<u8>, limit: usize, cancel: &Cancellation) -> Result<(String, &'static str)> {
    cancel.check()?;
    if bytes.len() > limit {
        return Err(Error::LimitExceeded);
    }
    let (text, encoding) = match bytes.as_slice() {
        [0xff, 0xfe, rest @ ..] | [0xfe, 0xff, rest @ ..] => {
            let (pairs, tail) = rest.as_chunks::<2>();
            if !tail.is_empty() {
                return Err(BadEncoding);
            }
            let endian = if bytes[0] == 0xff {
                u16::from_le_bytes
            } else {
                u16::from_be_bytes
            };
            let mut out = String::with_capacity(pairs.len());
            for (i, ch) in char::decode_utf16(pairs.iter().copied().map(endian)).enumerate() {
                if i % 8192 == 0 {
                    cancel.check()?;
                }
                let ch = ch.map_err(|_| BadEncoding)?;
                if out.len() + ch.len_utf8() > limit {
                    return Err(Error::LimitExceeded);
                }
                out.push(ch);
            }
            (out, "UTF-16")
        }
        _ => {
            let mut text = String::from_utf8(bytes).map_err(|_| BadEncoding)?;
            if text.starts_with('\u{feff}') {
                text.remove(0);
            }
            (text, "UTF-8")
        }
    };
    // NUL also catches BOM-less UTF-16 and UTF-32 with a UTF-16 prefix.
    if text.contains('\0') || text.starts_with('\u{feff}') {
        return Err(BadEncoding);
    }
    Ok((text, encoding))
}

// XML declaration pseudo-attributes do not admit entity references.
fn attribute<'a>(input: &mut &'a str, name: &str) -> Result<&'a str> {
    let value = input
        .strip_prefix(SPACE)
        .map(|s| s.trim_start_matches(SPACE))
        .and_then(|s| s.strip_prefix(name))
        .and_then(|s| s.trim_start_matches(SPACE).strip_prefix('='))
        .ok_or(InvalidPublication)?
        .trim_start_matches(SPACE);
    let Some(quote @ ('\'' | '"')) = value.chars().next() else {
        return Err(InvalidPublication);
    };
    let (value, rest) = value[1..].split_once(quote).ok_or(InvalidPublication)?;
    *input = rest;
    Ok(value)
}

pub(super) fn xml(bytes: Vec<u8>, limit: usize, cancel: &Cancellation) -> Result<Vec<u8>> {
    let (text, encoding) = decode(bytes, limit, cancel)?;
    if let Some(prolog) = text.strip_prefix("<?xml").filter(|s| s.starts_with(SPACE)) {
        let (mut attrs, _) = prolog.split_once("?>").ok_or(InvalidPublication)?;
        if attribute(&mut attrs, "version")? != "1.0" {
            return Err(InvalidPublication);
        }
        if attrs.trim_start_matches(SPACE).starts_with("encoding")
            && !attribute(&mut attrs, "encoding")?.eq_ignore_ascii_case(encoding)
        {
            return Err(BadEncoding);
        }
        if !attrs.trim_matches(SPACE).is_empty()
            && (!matches!(attribute(&mut attrs, "standalone")?, "yes" | "no")
                || !attrs.trim_matches(SPACE).is_empty())
        {
            return Err(InvalidPublication);
        }
        // roxmltree recognizes only the literal "<?xml " prefix.
        let mut bytes = text.into_bytes();
        bytes[5] = b' ';
        return Ok(bytes);
    }
    Ok(text.into_bytes())
}

pub(super) fn stylesheet(bytes: Vec<u8>, limit: usize, cancel: &Cancellation) -> Result<String> {
    let (mut text, encoding) = decode(bytes, limit, cancel)?;
    if let Some(line) = text.strip_prefix("@charset ") {
        let (label, rest) = line
            .strip_prefix('"')
            .and_then(|s| s.split_once("\";"))
            .ok_or(BadEncoding)?;
        if !label.eq_ignore_ascii_case(encoding) {
            return Err(BadEncoding);
        }
        text.drain(..text.len() - rest.len());
    }
    Ok(text)
}
