//! Lazy, generation-checked navigation over the latest cross-reference map.
use super::*;

pub type ObjectRef = (u32, u16);
const MAX_DEPTH: usize = 64;

/// Page metadata in default user space. Resources retain their PDF dictionary
/// syntax so nested assets can be fetched independently of navigation.
#[derive(Debug, PartialEq)]
pub struct Page {
    pub reference: ObjectRef,
    pub media_box: [f64; 4],
    pub crop_box: [f64; 4],
    pub rotation: u16,
    /// Size of a default user space unit in multiples of 1/72 inch.
    pub user_unit: f64,
    pub resources: Vec<u8>,
}

pub struct PageTree<'pdf, 'src> {
    pdf: &'pdf Bootstrap<'src>,
    root: ObjectRef,
    version: (u8, u8),
    count: usize,
}

fn required<'a>(dict: &Dict<'a>, key: &[u8]) -> Result<&'a [u8]> {
    dict.get(key)
        .filter(|&v| v != b"null")
        .ok_or(Error::Invalid)
}

pub(super) fn real(token: &[u8]) -> Result<f64> {
    if !token
        .iter()
        .all(|c| matches!(c, b'0'..=b'9' | b'+' | b'-' | b'.'))
    {
        return Err(Error::Invalid);
    }
    std::str::from_utf8(token)
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .ok_or(Error::Invalid)
}

pub(super) fn real_array<const N: usize>(
    bytes: &[u8],
    mut resolve: impl FnMut(&[u8]) -> Result<Vec<u8>>,
) -> Result<[f64; N]> {
    let mut input = Cursor(bytes);
    input.expect(b"[")?;
    let mut values = [0.0; N];
    for value in &mut values {
        *value = real(&resolve(input.value(0)?)?)?;
    }
    input.expect(b"]")?;
    Ok(values)
}

pub(super) enum Object {
    Value(Vec<u8>),
    Stream {
        dictionary: Vec<u8>,
        start: Physical,
    },
}

fn direct_partial(
    bytes: &[u8],
    id: ObjectRef,
    offset: Physical,
    eof: bool,
) -> std::result::Result<Object, syntax::ParseError> {
    let mut input = Cursor(bytes);
    if input.number_partial(eof)? != u64::from(id.0)
        || input.number_partial(eof)? != u64::from(id.1)
    {
        return Err(syntax::ParseError::Error(Error::Invalid));
    }
    input.expect_partial(b"obj", eof)?;
    let value = input.value_partial(0, eof)?;
    match input.token_partial(eof)? {
        b"stream" if value.starts_with(b"<<") => {
            input.stream_eol_partial(eof)?;
            let prefix = (bytes.len() - input.0.len()) as u64;
            Ok(Object::Stream {
                dictionary: value.to_vec(),
                start: Physical(
                    offset
                        .0
                        .checked_add(prefix)
                        .ok_or(syntax::ParseError::Error(Error::Bounds))?,
                ),
            })
        }
        b"endobj" => Ok(Object::Value(value.to_vec())),
        _ => Err(syntax::ParseError::Error(Error::Invalid)),
    }
}

pub(super) fn direct(bytes: &[u8], id: ObjectRef, offset: Physical, eof: bool) -> Result<Object> {
    direct_partial(bytes, id, offset, eof).map_err(syntax::ParseError::into_error)
}

impl<'src> Bootstrap<'src> {
    /// Fetch one non-stream object. Decrypted strings use hex syntax.
    /// Do not follow nested references or fall back to older generations.
    pub fn object(&self, id: ObjectRef, cancel: &Cancellation) -> Result<Vec<u8>> {
        match self.read_object(id, &mut Budget::new(self.limits), cancel)? {
            Object::Value(value) => Ok(value),
            Object::Stream { .. } => Err(Error::Unsupported),
        }
    }

    pub(super) fn read_object(
        &self,
        id: ObjectRef,
        budget: &mut Budget,
        cancel: &Cancellation,
    ) -> Result<Object> {
        cancel.check()?;
        let key = self.security.key()?;
        if matches!(self.security, Security::Licensed(encrypt, _) if encrypt == id) {
            return Err(Error::Encrypted);
        }
        match self.entry(id.0) {
            Some(Entry::Compressed { .. }) if id.1 == 0 => {
                let bytes = self.compressed_with_budget(id.0, budget, cancel)?;
                let mut input = Cursor(&bytes);
                let value = input.value(0)?;
                input.skip();
                if !input.0.is_empty() {
                    return Err(Error::Invalid);
                }
                Ok(Object::Value(value.to_vec()))
            }
            Some(Entry::Direct { offset, generation }) if generation == id.1 => {
                let available = self.source.size() - offset.0;
                let limit = available.min(self.limits.section_bytes as u64);
                let mut target = limit.min(4096);
                let mut buf = Vec::new();
                loop {
                    let read_start = offset.0 + buf.len() as u64;
                    let expected = (target - buf.len() as u64) as usize;
                    if expected > 0 {
                        let chunk = self.source.read(read_start..offset.0 + target, cancel)?;
                        cancel.check()?;
                        if chunk.len() != expected {
                            return Err(Error::Read(ReadError::ShortRead));
                        }
                        if buf.is_empty() {
                            buf = chunk;
                        } else {
                            buf.extend_from_slice(&chunk);
                        }
                    }
                    match direct_partial(&buf, id, offset, target == available) {
                        Err(syntax::ParseError::Incomplete) if target < limit => {
                            target = limit.min(target.saturating_mul(2));
                        }
                        Err(syntax::ParseError::Incomplete) if target < available => {
                            return Err(Error::Limit);
                        }
                        Err(syntax::ParseError::Incomplete) => return Err(Error::Invalid),
                        Err(syntax::ParseError::Error(error)) => return Err(error),
                        Ok(mut object) => {
                            if let Some(key) = key {
                                key.strings(&mut object, self.limits.section_bytes, cancel)?;
                            }
                            return Ok(object);
                        }
                    }
                }
            }
            _ => Err(Error::Invalid),
        }
    }

    /// Resolve indirect scalar, array and dictionary attributes with bounded
    /// reference chasing. A raw page reference is never replaced in the index.
    pub(super) fn resolve(&self, value: &[u8], cancel: &Cancellation) -> Result<Vec<u8>> {
        self.resolve_from(value, None, &mut Budget::new(self.limits), cancel)
    }

    pub(super) fn resolve_from(
        &self,
        value: &[u8],
        owner: Option<ObjectRef>,
        budget: &mut Budget,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>> {
        let mut bytes = value.to_vec();
        let mut seen: BTreeSet<_> = owner.into_iter().collect();
        while bytes.first().is_some_and(u8::is_ascii_digit) && bytes.ends_with(b"R") {
            let id = Cursor(&bytes).reference()?;
            if !seen.insert(id) {
                return Err(Error::Cycle);
            }
            if seen.len() > MAX_DEPTH {
                return Err(Error::Limit);
            }
            let Object::Value(value) = self.read_object(id, budget, cancel)? else {
                return Err(Error::Invalid);
            };
            bytes = value;
        }
        Ok(bytes)
    }

    fn count(&self, node: &Dict<'_>, cancel: &Cancellation) -> Result<usize> {
        let value = self.resolve(required(node, b"/Count")?, cancel)?;
        let count = usize::try_from(Cursor(&value).number()?)?;
        if count > self.limits.entries {
            return Err(Error::Limit);
        }
        Ok(count)
    }

    /// Open only the catalog and page-tree root. The root's declared count
    /// bounds lookup. Descendants are checked as their paths are visited.
    pub fn page_tree(&self, cancel: &Cancellation) -> Result<PageTree<'_, 'src>> {
        let bytes = self.object(self.root.ok_or(Error::Invalid)?, cancel)?;
        let catalog = Cursor(&bytes).dict()?;
        if required(&catalog, b"/Type")? != b"/Catalog" {
            return Err(Error::Invalid);
        }
        let mut version = self.header_version();
        if let Some(value) = catalog.get(b"/Version").filter(|v| *v != b"null") {
            let name = self.resolve(value, cancel)?;
            match name.as_slice() {
                [b'/', major @ b'0'..=b'9', b'.', minor @ b'0'..=b'9'] => {
                    version = version.max((major - b'0', minor - b'0'));
                }
                _ => return Err(Error::Invalid),
            }
        }
        let root = Cursor(required(&catalog, b"/Pages")?).reference()?;
        let bytes = self.object(root, cancel)?;
        let node = Cursor(&bytes).dict()?;
        if required(&node, b"/Type")? != b"/Pages" || node.get(b"/Parent").is_some() {
            return Err(Error::Invalid);
        }
        Ok(PageTree {
            pdf: self,
            root,
            version,
            count: self.count(&node, cancel)?,
        })
    }
}

#[derive(Default)]
struct Attributes {
    media: Option<Vec<u8>>,
    crop: Option<Vec<u8>>,
    rotation: Option<Vec<u8>>,
    resources: Option<Vec<u8>>,
}

impl Attributes {
    fn overlay(&mut self, node: &Dict<'_>) {
        for (key, field) in [
            (b"/MediaBox".as_slice(), &mut self.media),
            (b"/CropBox", &mut self.crop),
            (b"/Rotate", &mut self.rotation),
            (b"/Resources", &mut self.resources),
        ] {
            if let Some(value) = node.get(key).filter(|v| *v != b"null") {
                *field = Some(value.to_vec());
            }
        }
    }
}

impl PageTree<'_, '_> {
    pub fn effective_version(&self) -> (u8, u8) {
        self.version
    }
    pub fn page_count(&self) -> usize {
        self.count
    }

    /// Select a zero-based page by skipping preceding subtrees using /Count.
    /// Only selected ancestors contribute inheritable attributes.
    pub fn page(&self, mut index: usize, cancel: &Cancellation) -> Result<Page> {
        cancel.check()?;
        if index >= self.count {
            return Err(Error::Bounds);
        }
        let mut current = self.root;
        let mut bytes = self.pdf.object(current, cancel)?;
        let mut visited = BTreeSet::from([current]);
        let mut attributes = Attributes::default();
        let mut remaining = self.count;
        'path: for _ in 0..MAX_DEPTH {
            let node = Cursor(&bytes).dict()?;
            attributes.overlay(&node);
            let kids = self.pdf.resolve(required(&node, b"/Kids")?, cancel)?;
            let mut children = Cursor(&kids);
            children.expect(b"[")?;
            loop {
                children.skip();
                if children.consume(b"]") {
                    return Err(Error::Invalid);
                }
                let id = children.reference()?;
                if !visited.insert(id) {
                    return Err(Error::Cycle);
                }
                if visited.len() > self.pdf.limits.entries {
                    return Err(Error::Limit);
                }
                let child = self.pdf.object(id, cancel)?;
                let dict = Cursor(&child).dict()?;
                if Cursor(required(&dict, b"/Parent")?).reference()? != current {
                    return Err(Error::Invalid);
                }
                let branch = match required(&dict, b"/Type")? {
                    b"/Pages" => true,
                    b"/Page" => false,
                    _ => return Err(Error::Invalid),
                };
                let count = if branch {
                    self.pdf.count(&dict, cancel)?
                } else {
                    1
                };
                if count > remaining {
                    return Err(Error::Invalid);
                }
                if index >= count {
                    index -= count;
                    remaining -= count;
                    continue;
                }
                if branch {
                    remaining = count;
                    current = id;
                    bytes = child;
                    continue 'path;
                }
                attributes.overlay(&dict);
                // Unlike the page boxes and resources, /UserUnit is not inherited.
                let unit = dict.get(b"/UserUnit").unwrap_or(b"null");
                return self.leaf(id, attributes, unit, cancel);
            }
        }
        Err(Error::Limit)
    }

    fn leaf(
        &self,
        reference: ObjectRef,
        attrs: Attributes,
        unit: &[u8],
        cancel: &Cancellation,
    ) -> Result<Page> {
        let resolve = |raw: &[u8]| self.pdf.resolve(raw, cancel);
        let rectangle =
            |value: &[u8]| -> Result<[f64; 4]> { real_array(&resolve(value)?, resolve) };
        let media_box = rectangle(&attrs.media.ok_or(Error::Invalid)?)?;
        let crop_box = attrs
            .crop
            .as_deref()
            .map(rectangle)
            .transpose()?
            .unwrap_or(media_box);
        let angle = resolve(attrs.rotation.as_deref().unwrap_or(b"0"))?;
        let degrees = std::str::from_utf8(&angle)
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or(Error::Invalid)?;
        let user_unit = match resolve(unit)?.as_slice() {
            b"null" => 1.0,
            token => real(token)?,
        };
        if degrees % 90 != 0 || user_unit <= 0.0 {
            return Err(Error::Invalid);
        }
        let resources = resolve(&attrs.resources.ok_or(Error::Invalid)?)?;
        Cursor(&resources).dict()?;
        cancel.check()?;
        Ok(Page {
            reference,
            media_box,
            crop_box,
            rotation: degrees.rem_euclid(360) as u16,
            user_unit,
            resources,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemorySource;

    #[test]
    fn zero_section_bytes_returns_limit_without_looping() {
        let cancel = Cancellation::default();
        let pdf_bytes = b"%PDF-1.7\n1 0 obj\n42\nendobj\nxref\n0 2\n0000000000 65535 f\r\n0000000009 00000 n\r\ntrailer\n<</Size 2/Root 1 0 R>>\nstartxref\n27\n%%EOF\n";
        let source = MemorySource::new(pdf_bytes.to_vec());
        let mut pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
        pdf.limits.section_bytes = 0;
        assert_eq!(pdf.object((1, 0), &cancel), Err(Error::Limit));
    }

    #[test]
    fn real_array_parses_direct_values() {
        let parsed = real_array::<4>(b"[ 0 -1.5 +2.25 612 ]", |raw| Ok(raw.to_vec()));
        assert_eq!(parsed, Ok([0.0, -1.5, 2.25, 612.0]));
    }

    #[test]
    fn real_array_resolves_indirect_elements() {
        let parsed = real_array::<4>(b"[0 10 0 R 20 0 R 792]", |raw| match raw {
            b"10 0 R" => Ok(b"12.5".to_vec()),
            b"20 0 R" => Ok(b"-3.25".to_vec()),
            other => Ok(other.to_vec()),
        });
        assert_eq!(parsed, Ok([0.0, 12.5, -3.25, 792.0]));
    }

    #[test]
    fn real_array_rejects_wrong_length() {
        let direct = |raw: &[u8]| Ok(raw.to_vec());
        assert_eq!(real_array::<4>(b"[1 2 3]", direct), Err(Error::Invalid));
        assert_eq!(real_array::<4>(b"[1 2 3 4 5]", direct), Err(Error::Invalid));
    }

    #[test]
    fn real_array_rejects_missing_brackets() {
        let direct = |raw: &[u8]| Ok(raw.to_vec());
        assert_eq!(real_array::<2>(b"1 2]", direct), Err(Error::Invalid));
        assert_eq!(real_array::<2>(b"[1 2", direct), Err(Error::Invalid));
    }

    #[test]
    fn real_array_rejects_non_finite_numbers() {
        let direct = |raw: &[u8]| Ok(raw.to_vec());
        assert_eq!(real_array::<2>(b"[1 NaN]", direct), Err(Error::Invalid));
        assert_eq!(real_array::<2>(b"[1 inf]", direct), Err(Error::Invalid));
        let mut overflow = b"[1 ".to_vec();
        overflow.extend(std::iter::repeat_n(b'9', 400));
        overflow.push(b']');
        assert_eq!(real_array::<2>(&overflow, direct), Err(Error::Invalid));
    }

    #[test]
    fn real_array_propagates_resolver_errors() {
        let cases: [fn() -> Error; 4] = [
            || Error::Invalid,
            || Error::Cycle,
            || Error::Limit,
            || Error::Read(ReadError::Cancelled),
        ];
        for make_error in cases {
            let result = real_array::<2>(b"[1 5 0 R]", |raw| {
                if raw == b"5 0 R" {
                    Err(make_error())
                } else {
                    Ok(raw.to_vec())
                }
            });
            assert_eq!(result, Err(make_error()));
        }
    }
}
