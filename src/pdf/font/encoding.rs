use super::{Cursor, Dict, Error, Face, GlyphId, Program, Reader, Result};
use pdfrum_common::hex_digit;
use pdfrum_type1::{standard_encoding_name, unicode_from_glyph_name};
use std::borrow::Cow;
use std::collections::BTreeMap;
use ttf_parser::PlatformId;

enum Base {
    BuiltIn,
    Standard,
    WinAnsi,
    MacRoman { fill_standard: bool },
}

pub(super) struct Encoding {
    base: Base,
    differences: BTreeMap<u8, String>,
}

impl Reader<'_, '_> {
    pub(super) fn encoding(
        &mut self,
        font: &Dict<'_>,
        program: &Program,
        symbolic: bool,
    ) -> Result<Encoding> {
        let mut encoding = Encoding {
            // Use Helvetica's encoding, not the substitute's built-in cmap.
            base: match program {
                Program::TrueType(Cow::Borrowed(_)) => Base::Standard,
                _ => Base::BuiltIn,
            },
            differences: BTreeMap::new(),
        };
        if symbolic && matches!(program, Program::TrueType(Cow::Owned(_))) {
            return Ok(encoding);
        }
        let raw = self.get(font, b"/Encoding", b"null")?;
        let dictionary = raw.starts_with(b"<<");
        let base = if dictionary {
            let dict = Cursor(&raw).dict()?;
            if self.get(&dict, b"/Type", b"/Encoding")? != b"/Encoding" {
                return Err(Error::Invalid);
            }
            let differences = self.get(&dict, b"/Differences", b"[]")?;
            let mut input = Cursor(&differences);
            input.expect(b"[")?;
            let mut next = None;
            let mut needs_name = false;
            loop {
                input.skip();
                if input.consume(b"]") {
                    if needs_name {
                        return Err(Error::Invalid);
                    }
                    break;
                }
                let token = self.resolve(input.value(0)?)?;
                if let Some(raw) = token.strip_prefix(b"/") {
                    let index: u8 = next.ok_or(Error::Invalid)?;
                    if encoding
                        .differences
                        .insert(index, glyph_name(raw)?)
                        .is_some()
                    {
                        return Err(Error::Invalid);
                    }
                    next = index.checked_add(1);
                    needs_name = false;
                } else {
                    if needs_name {
                        return Err(Error::Invalid);
                    }
                    next = Some(Cursor(&token).number()?.try_into()?);
                    needs_name = true;
                }
            }
            self.get(&dict, b"/BaseEncoding", b"null")?
        } else if raw == b"null" {
            return Ok(encoding);
        } else {
            raw
        };
        encoding.base = match base.as_slice() {
            b"null" if matches!(program, Program::Type1(_)) => Base::BuiltIn,
            b"null" => Base::Standard,
            b"/WinAnsiEncoding" => Base::WinAnsi,
            b"/MacRomanEncoding" => Base::MacRoman {
                fill_standard: dictionary && matches!(program, Program::TrueType(Cow::Owned(_))),
            },
            _ => return Err(Error::Unsupported),
        };
        Ok(encoding)
    }
}

fn glyph_name(raw: &[u8]) -> Result<String> {
    let mut bytes = raw.iter().copied();
    let mut name = String::new();
    while let Some(mut byte) = bytes.next() {
        if byte == b'#' {
            let mut digit = || bytes.next().and_then(hex_digit).ok_or(Error::Invalid);
            byte = (digit()? << 4) | digit()?;
        }
        if !byte.is_ascii_graphic() {
            return Err(Error::Invalid);
        }
        if name.len() == 127 {
            return Err(Error::Limit);
        }
        name.push(char::from(byte));
    }
    if name.is_empty() {
        Err(Error::Invalid)
    } else {
        Ok(name)
    }
}

impl Encoding {
    pub(super) fn name<'a>(&'a self, code: u8, program: &'a Program) -> Option<&'a str> {
        if let Some(name) = self.differences.get(&code) {
            return Some(name);
        }
        match self.base {
            Base::BuiltIn => match program {
                Program::Type1(font) => font.encoding().glyph_name(code),
                Program::TrueType(_) => None,
            },
            Base::Standard => standard_encoding_name(code),
            Base::WinAnsi => latin_name(code, true),
            Base::MacRoman { fill_standard } => latin_name(code, false).or_else(|| {
                if fill_standard {
                    standard_encoding_name(code)
                } else {
                    None
                }
            }),
        }
    }

    pub(super) fn truetype_gid(
        &self,
        face: &Face<'_>,
        code: u8,
        name: Option<&str>,
    ) -> Result<Option<GlyphId>> {
        let subtables = face.tables().cmap.ok_or(Error::Invalid)?.subtables;
        let find = |platform, id| {
            subtables
                .into_iter()
                .find(|s| s.platform_id == platform && s.encoding_id == id)
        };
        if matches!(self.base, Base::BuiltIn) {
            if let Some(symbol) = find(PlatformId::Windows, 0) {
                return Ok([0x0000, 0xf000, 0xf100, 0xf200]
                    .into_iter()
                    .find_map(|high| symbol.glyph_index(high | u32::from(code))));
            }
            return Ok(find(PlatformId::Macintosh, 0)
                .ok_or(Error::Unsupported)?
                .glyph_index(u32::from(code)));
        }
        let Some(name) = name else { return Ok(None) };
        let glyph = if let Some(unicode) = find(PlatformId::Windows, 1) {
            unicode_from_glyph_name(name).and_then(|c| unicode.glyph_index(u32::from(c)))
        } else if let Some(mac) = find(PlatformId::Macintosh, 0) {
            // The OS Roman cmap adds 15 symbols and replaces currency by Euro.
            let extra = [
                (173, "notequal"),
                (176, "infinity"),
                (178, "lessequal"),
                (179, "greaterequal"),
                (182, "partialdiff"),
                (183, "summation"),
                (184, "product"),
                (185, "pi"),
                (186, "integral"),
                (189, "Omega"),
                (195, "radical"),
                (197, "approxequal"),
                (198, "Delta"),
                (215, "lozenge"),
                (219, "Euro"),
                (240, "apple"),
            ];
            let code = extra
                .into_iter()
                .find_map(|(c, n)| (n == name).then_some(c))
                .or_else(|| (32..=255u8).find(|&c| c != 219 && latin_name(c, false) == Some(name)));
            code.and_then(|c| mac.glyph_index(u32::from(c)))
        } else {
            unicode_from_glyph_name(name).and_then(|c| face.glyph_index(c))
        };
        Ok(glyph.or_else(|| face.glyph_index_by_name(name)))
    }
}

// PDF Annex D uses glyph names, not the similarly named OS character sets.
// In particular, WinAnsi repeats bullet, space and hyphen; MacRoman has holes.
fn latin_name(code: u8, win: bool) -> Option<&'static str> {
    match code {
        39 => Some("quotesingle"),
        96 => Some("grave"),
        127 if win => Some("bullet"),
        0..=127 => standard_encoding_name(code),
        _ => {
            let table = if win { WIN_ANSI } else { MAC_ROMAN };
            let name = table[usize::from(code - 128)];
            (!name.is_empty()).then_some(name)
        }
    }
}

#[rustfmt::skip]
static WIN_ANSI: &[&str; 128] = &[
    "Euro", "bullet", "quotesinglbase", "florin", "quotedblbase", "ellipsis", "dagger", "daggerdbl",
    "circumflex", "perthousand", "Scaron", "guilsinglleft", "OE", "bullet", "Zcaron", "bullet",
    "bullet", "quoteleft", "quoteright", "quotedblleft", "quotedblright", "bullet", "endash", "emdash",
    "tilde", "trademark", "scaron", "guilsinglright", "oe", "bullet", "zcaron", "Ydieresis",
    "space", "exclamdown", "cent", "sterling", "currency", "yen", "brokenbar", "section",
    "dieresis", "copyright", "ordfeminine", "guillemotleft", "logicalnot", "hyphen", "registered", "macron",
    "degree", "plusminus", "twosuperior", "threesuperior", "acute", "mu", "paragraph", "periodcentered",
    "cedilla", "onesuperior", "ordmasculine", "guillemotright", "onequarter", "onehalf", "threequarters", "questiondown",
    "Agrave", "Aacute", "Acircumflex", "Atilde", "Adieresis", "Aring", "AE", "Ccedilla",
    "Egrave", "Eacute", "Ecircumflex", "Edieresis", "Igrave", "Iacute", "Icircumflex", "Idieresis",
    "Eth", "Ntilde", "Ograve", "Oacute", "Ocircumflex", "Otilde", "Odieresis", "multiply",
    "Oslash", "Ugrave", "Uacute", "Ucircumflex", "Udieresis", "Yacute", "Thorn", "germandbls",
    "agrave", "aacute", "acircumflex", "atilde", "adieresis", "aring", "ae", "ccedilla",
    "egrave", "eacute", "ecircumflex", "edieresis", "igrave", "iacute", "icircumflex", "idieresis",
    "eth", "ntilde", "ograve", "oacute", "ocircumflex", "otilde", "odieresis", "divide",
    "oslash", "ugrave", "uacute", "ucircumflex", "udieresis", "yacute", "thorn", "ydieresis",
];

#[rustfmt::skip]
static MAC_ROMAN: &[&str; 128] = &[
    "Adieresis", "Aring", "Ccedilla", "Eacute", "Ntilde", "Odieresis", "Udieresis", "aacute",
    "agrave", "acircumflex", "adieresis", "atilde", "aring", "ccedilla", "eacute", "egrave",
    "ecircumflex", "edieresis", "iacute", "igrave", "icircumflex", "idieresis", "ntilde", "oacute",
    "ograve", "ocircumflex", "odieresis", "otilde", "uacute", "ugrave", "ucircumflex", "udieresis",
    "dagger", "degree", "cent", "sterling", "section", "bullet", "paragraph", "germandbls",
    "registered", "copyright", "trademark", "acute", "dieresis", "", "AE", "Oslash",
    "", "plusminus", "", "", "yen", "mu", "", "",
    "", "", "", "ordfeminine", "ordmasculine", "", "ae", "oslash",
    "questiondown", "exclamdown", "logicalnot", "", "florin", "", "", "guillemotleft",
    "guillemotright", "ellipsis", "space", "Agrave", "Atilde", "Otilde", "OE", "oe",
    "endash", "emdash", "quotedblleft", "quotedblright", "quoteleft", "quoteright", "divide", "",
    "ydieresis", "Ydieresis", "fraction", "currency", "guilsinglleft", "guilsinglright", "fi", "fl",
    "daggerdbl", "periodcentered", "quotesinglbase", "quotedblbase", "perthousand", "Acircumflex", "Ecircumflex", "Aacute",
    "Edieresis", "Egrave", "Iacute", "Icircumflex", "Idieresis", "Igrave", "Oacute", "Ocircumflex",
    "", "Ograve", "Uacute", "Ucircumflex", "Ugrave", "dotlessi", "circumflex", "tilde",
    "macron", "breve", "dotaccent", "ring", "cedilla", "hungarumlaut", "ogonek", "caron",
];
