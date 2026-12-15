//! Token boundaries for bootstrap dictionaries. Skip unknown values as complete
//! objects so nested keys, strings and comments cannot shadow trailer fields.
use super::{Error, ObjectRef, Result};
use std::collections::BTreeMap;

pub(super) fn space(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}
fn delimiter(c: u8) -> bool {
    space(c) || b"()<>[]{}/%".contains(&c)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ParseError {
    Incomplete,
    Error(Error),
}

impl ParseError {
    pub(super) fn into_error(self) -> Error {
        match self {
            Self::Incomplete => Error::Invalid,
            Self::Error(error) => error,
        }
    }
}

impl From<Error> for ParseError {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

type ParseResult<T> = std::result::Result<T, ParseError>;

#[derive(Clone, Copy)]
pub(super) struct Cursor<'a>(pub &'a [u8]);

impl<'a> Cursor<'a> {
    pub fn skip(&mut self) {
        loop {
            self.0 = self.0.trim_ascii_start();
            if self.0.starts_with(&[0]) {
                self.0 = &self.0[1..];
                continue;
            }
            if !self.0.starts_with(b"%") {
                return;
            }
            self.0 = &self.0[self
                .0
                .iter()
                .position(|c| matches!(c, b'\n' | b'\r'))
                .unwrap_or(self.0.len())..];
        }
    }
    pub fn consume(&mut self, prefix: &[u8]) -> bool {
        if let Some(rest) = self.0.strip_prefix(prefix) {
            self.0 = rest;
            true
        } else {
            false
        }
    }
    pub(super) fn token_partial(&mut self, eof: bool) -> ParseResult<&'a [u8]> {
        self.skip();
        let start = self.0;
        let first = *start.first().ok_or(ParseError::Incomplete)?;
        let n = match first {
            b'(' => {
                let mut depth = 1;
                let mut i = 1;
                while depth != 0 {
                    match start.get(i).ok_or(ParseError::Incomplete)? {
                        b'\\' => i += 1,
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => (),
                    }
                    i += 1;
                }
                i
            }
            b'<' if start.starts_with(b"<<") => 2,
            b'<' => {
                start
                    .iter()
                    .position(|c| *c == b'>')
                    .ok_or(ParseError::Incomplete)?
                    + 1
            }
            b'>' if start.starts_with(b">>") => 2,
            b'>' if !eof && start.len() == 1 => return Err(ParseError::Incomplete),
            _ if delimiter(first) && first != b'/' => 1,
            _ => {
                let n = 1 + start[1..].iter().take_while(|&&c| !delimiter(c)).count();
                if !eof && n == start.len() {
                    return Err(ParseError::Incomplete);
                }
                n
            }
        };
        self.0 = &start[n..];
        Ok(&start[..n])
    }
    pub fn token(&mut self) -> Result<&'a [u8]> {
        self.token_partial(true).map_err(ParseError::into_error)
    }
    pub(super) fn number_partial(&mut self, eof: bool) -> ParseResult<u64> {
        std::str::from_utf8(self.token_partial(eof)?)
            .map_err(|_| ParseError::Error(Error::Invalid))?
            .parse()
            .map_err(|_| ParseError::Error(Error::Invalid))
    }
    pub fn number(&mut self) -> Result<u64> {
        self.number_partial(true).map_err(ParseError::into_error)
    }
    pub(super) fn expect_partial(&mut self, token: &[u8], eof: bool) -> ParseResult<()> {
        if self.token_partial(eof)? == token {
            Ok(())
        } else {
            Err(ParseError::Error(Error::Invalid))
        }
    }
    pub fn expect(&mut self, token: &[u8]) -> Result<()> {
        self.expect_partial(token, true)
            .map_err(ParseError::into_error)
    }
    pub(super) fn stream_eol_partial(&mut self, eof: bool) -> ParseResult<()> {
        if self.consume(b"\r\n") || self.consume(b"\n") {
            Ok(())
        } else if !eof && (self.0.is_empty() || self.0 == b"\r") {
            Err(ParseError::Incomplete)
        } else {
            Err(ParseError::Error(Error::Invalid))
        }
    }
    pub fn reference(&mut self) -> Result<ObjectRef> {
        let id = (self.number()?.try_into()?, self.number()?.try_into()?);
        self.expect(b"R")?;
        Ok(id)
    }
    /// Only one LF or CRLF follows the stream keyword. Whitespace after
    /// this delimiter belongs to the stream, including any leading NULs.
    pub fn stream_eol(&mut self) -> Result<()> {
        self.stream_eol_partial(true)
            .map_err(ParseError::into_error)
    }
    pub(super) fn value_partial(&mut self, depth: u8, eof: bool) -> ParseResult<&'a [u8]> {
        if depth >= 32 {
            return Err(ParseError::Error(Error::Limit));
        }
        self.skip();
        let start = self.0;
        match self.token_partial(eof)? {
            open @ (b"<<" | b"[") => {
                let end: &[u8] = if open == b"<<" { b">>" } else { b"]" };
                loop {
                    self.skip();
                    if self.consume(end) {
                        break;
                    }
                    if !eof && (self.0.is_empty() || (end == b">>" && self.0 == b">")) {
                        return Err(ParseError::Incomplete);
                    }
                    self.value_partial(depth + 1, eof)?;
                }
            }
            b">>" | b"]" => return Err(ParseError::Error(Error::Invalid)),
            n if n[0].is_ascii_digit() => {
                let mut look = *self;
                match look.number_partial(eof) {
                    Ok(_) => match look.expect_partial(b"R", eof) {
                        Ok(()) => *self = look,
                        Err(ParseError::Incomplete) if !eof => return Err(ParseError::Incomplete),
                        Err(_) => (),
                    },
                    Err(ParseError::Incomplete) if !eof => return Err(ParseError::Incomplete),
                    Err(_) => (),
                }
            }
            _ => (),
        }
        Ok(&start[..start.len() - self.0.len()])
    }
    pub(super) fn value(&mut self, depth: u8) -> Result<&'a [u8]> {
        self.value_partial(depth, true)
            .map_err(ParseError::into_error)
    }
    pub fn dict(&mut self) -> Result<Dict<'a>> {
        self.expect(b"<<")?;
        let mut dict = BTreeMap::new();
        loop {
            let key = self.token()?;
            if key == b">>" {
                return Ok(Dict(dict));
            }
            if !key.starts_with(b"/") || key.contains(&b'#') {
                return Err(Error::Invalid);
            }
            if dict.len() >= 1024 {
                return Err(Error::Limit);
            }
            if dict.insert(key, self.value(0)?).is_some() {
                return Err(Error::Invalid);
            }
        }
    }
}

pub(super) struct Dict<'a>(BTreeMap<&'a [u8], &'a [u8]>);
impl<'a> Dict<'a> {
    pub fn get(&self, k: &[u8]) -> Option<&'a [u8]> {
        self.0.get(k).copied()
    }
    pub fn values(&self) -> impl Iterator<Item = &'a [u8]> + '_ {
        self.0.values().copied()
    }
    pub fn optional(&self, k: &[u8]) -> Result<Option<u64>> {
        self.get(k)
            .map(|v| {
                let mut input = Cursor(v);
                let n = input.number()?;
                if !input.0.is_empty() {
                    return Err(Error::Invalid);
                }
                Ok(n)
            })
            .transpose()
    }
    pub fn number(&self, k: &[u8]) -> Result<u64> {
        self.optional(k)?.ok_or(Error::Invalid)
    }
    pub fn array(&self, k: &[u8], limit: usize) -> Result<Vec<u64>> {
        let mut input = Cursor(self.get(k).ok_or(Error::Invalid)?);
        input.expect(b"[")?;
        let mut out = Vec::new();
        loop {
            input.skip();
            if input.consume(b"]") {
                return Ok(out);
            }
            if out.len() >= limit {
                return Err(Error::Limit);
            }
            out.push(input.number()?);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_parses_valid_and_consecutive_refs() {
        assert_eq!(Cursor(b"12 0 R").reference(), Ok((12, 0)));
        assert_eq!(
            Cursor(b"  % comment\n4294967295 65535 R").reference(),
            Ok((u32::MAX, u16::MAX))
        );

        let mut cursor = Cursor(b"3 0 R 4 1 R]");
        assert_eq!(cursor.reference(), Ok((3, 0)));
        assert_eq!(cursor.reference(), Ok((4, 1)));
        assert_eq!(cursor.0, b"]");
    }

    #[test]
    fn reference_rejects_missing_or_invalid_tokens() {
        assert_eq!(Cursor(b"12 0").reference(), Err(Error::Invalid));
        assert_eq!(Cursor(b"12 0 obj").reference(), Err(Error::Invalid));
        assert_eq!(Cursor(b"12 R").reference(), Err(Error::Invalid));
        assert_eq!(Cursor(b"abc 0 R").reference(), Err(Error::Invalid));
        assert_eq!(Cursor(b"").reference(), Err(Error::Invalid));
    }

    #[test]
    fn reference_maps_integer_overflow_to_bounds() {
        assert_eq!(Cursor(b"4294967296 0 R").reference(), Err(Error::Bounds));
        assert_eq!(Cursor(b"1 65536 R").reference(), Err(Error::Bounds));
    }
}
