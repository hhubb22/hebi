//! PDF text strings and logical document fields.
//! Content stream character codes belong to the selected font, not this decoder.

mod fields;
mod structure;

pub use fields::{Annotation, Destination, DocumentInfo, Outline, Xyz};
pub(crate) use structure::ParentTreeCache;
pub use structure::{StructureElement, StructureKid, StructureTree};

use super::pages::Object;
use super::{Bootstrap, Budget, Cancellation, Cursor, Dict, Error, ObjectRef, Result, space};
use std::collections::{BTreeMap, BTreeSet};

const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    PdfDoc,
    Utf16Be,
    Utf8,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TextString {
    /// Original literal or hexadecimal token, including the delimiters.
    pub token: Vec<u8>,
    /// Byte string after PDF syntax processing, including any BOM.
    pub bytes: Vec<u8>,
    pub encoding: Encoding,
    /// No leading encoding marker or language escapes. No normalisation.
    pub text: String,
}

/// Decode only PDF string syntax. Binary strings must not pass through Unicode.
pub(super) fn string_bytes(token: &[u8]) -> super::Result<Vec<u8>> {
    if Cursor(token).token()? != token {
        return Err(Error::Invalid);
    }
    let mut bytes = Vec::new();
    match token {
        [b'<', body @ .., b'>'] => {
            let mut high = None;
            for &byte in body {
                if space(byte) {
                    continue;
                }
                let nibble = char::from(byte).to_digit(16).ok_or(Error::Invalid)? as u8;
                if let Some(prefix) = high.take() {
                    bytes.push(prefix | nibble);
                } else {
                    high = Some(nibble << 4);
                }
            }
            if let Some(prefix) = high {
                bytes.push(prefix);
            }
        }
        [b'(', body @ .., b')'] => {
            let mut input = body.iter().copied().peekable();
            while let Some(byte) = input.next() {
                bytes.push(match byte {
                    b'\r' => {
                        input.next_if_eq(&b'\n');
                        b'\n'
                    }
                    b'\\' => match input.next().ok_or(Error::Invalid)? {
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        b'b' => 8,
                        b'f' => 12,
                        b'\n' => continue,
                        b'\r' => {
                            input.next_if_eq(&b'\n');
                            continue;
                        }
                        digit @ b'0'..=b'7' => {
                            let mut value = digit - b'0';
                            for _ in 0..2 {
                                let Some(next) = input.next_if(|n| matches!(n, b'0'..=b'7')) else {
                                    break;
                                };
                                // The high bits of a three-digit escape are discarded.
                                value = (value << 3) | (next - b'0');
                            }
                            value
                        }
                        other => other,
                    },
                    other => other,
                });
            }
        }
        _ => return Err(Error::Invalid),
    }
    Ok(bytes)
}

// ISO 32000-2, table D.3. Unassigned codes have no text interpretation.
fn pdf_doc(byte: u8) -> Result<char> {
    const ACCENTS: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    const SPECIAL: [char; 31] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚',
        '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž',
    ];
    Ok(match byte {
        0..=8 | 11 | 12 | 14..=23 | 0x7f | 0x9f | 0xad => return Err(Error::Invalid),
        0x18..=0x1f => ACCENTS[usize::from(byte - 0x18)],
        0x80..=0x9e => SPECIAL[usize::from(byte - 0x80)],
        0xa0 => '€',
        _ => char::from(byte),
    })
}

fn display_text(mut text: &str, encoding: Encoding) -> Result<String> {
    let mut result = String::with_capacity(text.len());
    while let Some((part, rest)) = text.split_once('\u{1b}') {
        result.push_str(part);
        let (code, tail) = rest.split_once('\u{1b}').ok_or(Error::Invalid)?;
        // A language/country pair can be packed as ASCII bytes between
        // UTF-16BE escapes, or written as individual Unicode letters.
        let letters = matches!(code.len(), 2 | 4) && code.bytes().all(|b| b.is_ascii_alphabetic());
        let packed = encoding == Encoding::Utf16Be
            && matches!(code.encode_utf16().count(), 1 | 2)
            && code
                .encode_utf16()
                .flat_map(u16::to_be_bytes)
                .all(|b| b.is_ascii_alphabetic());
        if !letters && !packed {
            return Err(Error::Invalid);
        }
        text = tail;
    }
    result.push_str(text);
    Ok(result)
}

impl TextString {
    /// Parse exactly one string token using the document's effective version.
    pub fn parse(token: &[u8], version: (u8, u8)) -> Result<Self> {
        let bytes = string_bytes(token)?;
        let (encoding, text) = match bytes.as_slice() {
            [0xfe, 0xff, data @ ..] => {
                let (pairs, tail) = data.as_chunks::<2>();
                if !tail.is_empty() {
                    return Err(Error::Invalid);
                }
                let units = pairs.iter().copied().map(u16::from_be_bytes);
                let text = char::decode_utf16(units)
                    .collect::<std::result::Result<String, _>>()
                    .map_err(|_| Error::Invalid)?;
                (Encoding::Utf16Be, display_text(&text, Encoding::Utf16Be)?)
            }
            [0xef, 0xbb, 0xbf, data @ ..] if version >= (2, 0) => {
                let text = std::str::from_utf8(data).map_err(|_| Error::Invalid)?;
                (Encoding::Utf8, display_text(text, Encoding::Utf8)?)
            }
            _ => (
                Encoding::PdfDoc,
                bytes.iter().copied().map(pdf_doc).collect::<Result<_>>()?,
            ),
        };
        Ok(Self {
            token: token.to_vec(),
            bytes,
            encoding,
            text,
        })
    }
}

fn optional_ref(dict: &Dict<'_>, key: &[u8]) -> Result<Option<ObjectRef>> {
    dict.get(key)
        .filter(|v| *v != b"null")
        .map(|v| Cursor(v).reference())
        .transpose()
}

// Each public traversal shares the object-stream budget, plus a cumulative
// bound on values read (including repeated references) and emitted entries.
struct Reader<'a, 'src> {
    pdf: &'a Bootstrap<'src>,
    cancel: &'a Cancellation,
    version: (u8, u8),
    budget: Budget,
    bytes: usize,
    entries: usize,
    visited: BTreeSet<ObjectRef>,
    pages: BTreeMap<ObjectRef, Option<u32>>,
    forms: BTreeMap<ObjectRef, u32>,
}

impl<'a, 'src> Reader<'a, 'src> {
    fn new(pdf: &'a Bootstrap<'src>, cancel: &'a Cancellation) -> Result<Self> {
        Ok(Self {
            version: pdf.page_tree(cancel)?.effective_version(),
            ..Self::new_raw(pdf, cancel)
        })
    }

    fn new_raw(pdf: &'a Bootstrap<'src>, cancel: &'a Cancellation) -> Self {
        Self {
            pdf,
            cancel,
            version: pdf.version,
            budget: Budget::new(pdf.limits),
            bytes: pdf.limits.decoded_bytes,
            entries: pdf.limits.entries,
            visited: BTreeSet::new(),
            pages: BTreeMap::new(),
            forms: BTreeMap::new(),
        }
    }

    fn entry(&mut self) -> Result<()> {
        self.cancel.check()?;
        self.entries = self.entries.checked_sub(1).ok_or(Error::Limit)?;
        Ok(())
    }

    fn charge(&mut self, len: usize) -> Result<()> {
        self.bytes = self.bytes.checked_sub(len).ok_or(Error::Limit)?;
        Ok(())
    }

    fn object(&mut self, id: ObjectRef) -> Result<Vec<u8>> {
        let Object::Value(value) = self.pdf.read_object(id, &mut self.budget, self.cancel)? else {
            return Err(Error::Invalid);
        };
        self.charge(value.len())?;
        Ok(value)
    }

    fn visit(&mut self, id: ObjectRef) -> Result<Vec<u8>> {
        if !self.visited.insert(id) {
            return Err(Error::Cycle);
        }
        self.entry()?;
        self.object(id)
    }

    fn resolve(&mut self, value: &[u8]) -> Result<Vec<u8>> {
        self.cancel.check()?;
        let bytes = self
            .pdf
            .resolve_from(value, None, &mut self.budget, self.cancel)?;
        self.charge(bytes.len())?;
        Ok(bytes)
    }

    fn field(&mut self, dict: &Dict<'_>, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let Some(raw) = dict.get(key) else {
            return Ok(None);
        };
        let value = self.resolve(raw)?;
        Ok((value != b"null").then_some(value))
    }

    fn text(&mut self, dict: &Dict<'_>, key: &[u8]) -> Result<Option<TextString>> {
        let Some(value) = self.field(dict, key)? else {
            return Ok(None);
        };
        let text = TextString::parse(&value, self.version)?;
        self.charge(text.bytes.len() + text.text.len())?;
        self.cancel.check()?;
        Ok(Some(text))
    }

    fn catalog_ref(&mut self, key: &[u8]) -> Result<Option<ObjectRef>> {
        let bytes = self.object(self.pdf.root().ok_or(Error::Invalid)?)?;
        optional_ref(&Cursor(&bytes).dict()?, key)
    }

    fn page(&mut self, page: ObjectRef) -> Result<Vec<u8>> {
        let bytes = self.object(page)?;
        if Cursor(&bytes).dict()?.get(b"/Type") != Some(b"/Page") {
            return Err(Error::Invalid);
        }
        Ok(bytes)
    }

    fn page_struct_parents(&mut self, page: ObjectRef) -> Result<Option<u32>> {
        if let Some(&key) = self.pages.get(&page) {
            return Ok(key);
        }
        let bytes = self.page(page)?;
        let key = Cursor(&bytes)
            .dict()?
            .optional(b"/StructParents")?
            .map(u32::try_from)
            .transpose()?;
        self.pages.insert(page, key);
        Ok(key)
    }

    fn form_struct_parents(&mut self, stream: ObjectRef) -> Result<u32> {
        if let Some(&key) = self.forms.get(&stream) {
            return Ok(key);
        }
        let Object::Stream { dictionary, .. } =
            self.pdf
                .read_object(stream, &mut self.budget, self.cancel)?
        else {
            return Err(Error::Invalid);
        };
        self.charge(dictionary.len())?;
        let dict = Cursor(&dictionary).dict()?;
        if dict.get(b"/Subtype") != Some(b"/Form") {
            return Err(Error::Unsupported);
        }
        let key = dict.number(b"/StructParents")?.try_into()?;
        self.forms.insert(stream, key);
        Ok(key)
    }
}
