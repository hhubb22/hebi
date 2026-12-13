//! Lazy, generation-checked navigation over the latest cross-reference map.
use super::*;
use std::{cell::Cell, collections::btree_map::Entry as MapEntry, rc::Rc};

pub type ObjectRef = (u32, u16);
const MAX_DEPTH: usize = 64;

/// Page metadata in default user space. Resources retain their PDF dictionary
/// syntax so nested assets can be fetched independently of navigation.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub reference: ObjectRef,
    pub media_box: [f64; 4],
    pub crop_box: [f64; 4],
    pub rotation: u16,
    /// Size of a default user space unit in multiples of 1/72 inch.
    pub user_unit: f64,
    pub resources: Vec<u8>,
}

/// The index and resolved pages share a per-tree storage allowance of
/// `Limits::decoded_bytes`, independent of each stream's decode budget.
pub struct PageTree<'pdf, 'src> {
    pdf: &'pdf Bootstrap<'src>,
    root: ObjectRef,
    version: (u8, u8),
    count: usize,
    cache: Cell<PageTreeCache>,
}

#[derive(Default)]
struct PageTreeCache {
    remaining: usize,
    root: Option<Rc<Node>>,
    branches: BTreeMap<ObjectRef, ChildIndex>,
    pages: BTreeMap<usize, Page>,
}

// Charge the retained records and their variable-length payloads. Exhausting
// this allowance disables further insertions, never a valid page lookup.
fn reserve(remaining: &mut usize, cost: usize) -> bool {
    if let Some(left) = remaining.checked_sub(cost) {
        *remaining = left;
        true
    } else {
        false
    }
}

struct Node {
    id: ObjectRef,
    attrs: Attributes,
    kind: NodeKind,
}

enum NodeKind {
    Branch {
        count: usize,
        kids: Option<Rc<[u8]>>,
    },
    Leaf {
        unit: Option<Vec<u8>>,
    },
}

impl Node {
    fn branch(id: ObjectRef, count: usize, dict: &Dict<'_>) -> Self {
        Self {
            id,
            attrs: Attributes::from_dict(dict),
            kind: NodeKind::Branch {
                count,
                kids: dict.get(b"/Kids").filter(|&v| v != b"null").map(Rc::from),
            },
        }
    }

    fn read_child(
        pdf: &Bootstrap<'_>,
        id: ObjectRef,
        parent: ObjectRef,
        cancel: &Cancellation,
    ) -> Result<(Self, usize)> {
        let bytes = pdf.object(id, cancel)?;
        let dict = Cursor(&bytes).dict()?;
        if Cursor(required(&dict, b"/Parent")?).reference()? != parent {
            return Err(Error::Invalid);
        }
        match required(&dict, b"/Type")? {
            b"/Pages" => {
                let pages = pdf.count(&dict, cancel)?;
                Ok((Self::branch(id, pages, &dict), pages))
            }
            b"/Page" => Ok((
                Self {
                    id,
                    attrs: Attributes::from_dict(&dict),
                    // /UserUnit is local to the leaf.
                    kind: NodeKind::Leaf {
                        unit: dict.get(b"/UserUnit").map(<[u8]>::to_vec),
                    },
                },
                1,
            )),
            _ => Err(Error::Invalid),
        }
    }

    fn cost(&self) -> usize {
        let extra = match &self.kind {
            NodeKind::Branch { kids, .. } => kids.as_deref(),
            NodeKind::Leaf { unit } => unit.as_deref(),
        };
        let mut bytes = size_of::<Self>() + 2 * size_of::<usize>();
        for value in [
            self.attrs.media.as_deref(),
            self.attrs.crop.as_deref(),
            self.attrs.rotation.as_deref(),
            self.attrs.resources.as_deref(),
            extra,
        ]
        .into_iter()
        .flatten()
        {
            bytes = bytes.saturating_add(value.len());
        }
        bytes
    }
}

struct Walk {
    index: usize,
    visited: usize,
    ancestors: Vec<ObjectRef>,
    retain: bool,
}

struct ChildIndex {
    kids: Rc<[u8]>,
    // Byte offset just past the last fully validated reference.
    offset: usize,
    // Each pair holds the cumulative page count and its validated child.
    scanned: Vec<(usize, Rc<Node>)>,
    seen: BTreeSet<ObjectRef>,
}

impl ChildIndex {
    fn new(pdf: &Bootstrap<'_>, raw: &Rc<[u8]>, cancel: &Cancellation) -> Result<Self> {
        let kids = if raw.starts_with(b"[") {
            Rc::clone(raw)
        } else {
            Rc::from(pdf.resolve(raw, cancel)?)
        };
        let mut cursor = Cursor(&kids);
        cursor.expect(b"[")?;
        let offset = kids.len() - cursor.0.len();
        Ok(Self {
            kids,
            offset,
            scanned: Vec::new(),
            seen: BTreeSet::new(),
        })
    }
}

impl PageTreeCache {
    fn child(
        &mut self,
        pdf: &Bootstrap<'_>,
        parent: &Node,
        walk: &mut Walk,
        cancel: &Cancellation,
    ) -> Result<Rc<Node>> {
        let NodeKind::Branch { count, kids } = &parent.kind else {
            return Err(Error::Invalid);
        };
        let raw = kids.as_ref().ok_or(Error::Invalid)?;
        let mut transient;
        let branch = match self.branches.entry(parent.id) {
            MapEntry::Occupied(entry) => entry.into_mut(),
            MapEntry::Vacant(entry) => {
                let branch = ChildIndex::new(pdf, raw, cancel)?;
                let mut cost = size_of::<(ObjectRef, ChildIndex)>();
                if !Rc::ptr_eq(raw, &branch.kids) {
                    cost = cost.saturating_add(branch.kids.len());
                }
                if walk.retain && reserve(&mut self.remaining, cost) {
                    entry.insert(branch)
                } else {
                    transient = branch;
                    walk.retain = false;
                    &mut transient
                }
            }
        };

        let pos = branch
            .scanned
            .partition_point(|(end, _)| *end <= walk.index);
        let mut start = pos.checked_sub(1).map_or(0, |i| branch.scanned[i].0);
        walk.visited = walk.visited.checked_add(pos).ok_or(Error::Limit)?;
        if let Some((_, child)) = branch.scanned.get(pos) {
            walk.visited = walk.visited.checked_add(1).ok_or(Error::Limit)?;
            if walk.visited > pdf.limits.entries {
                return Err(Error::Limit);
            }
            walk.index -= start;
            return Ok(Rc::clone(child));
        }

        let mut cursor = Cursor(&branch.kids[branch.offset..]);
        let mut uncached = BTreeSet::new();
        loop {
            cancel.check()?;
            cursor.skip();
            if cursor.consume(b"]") {
                return Err(Error::Invalid);
            }
            let id = cursor.reference()?;
            if walk.ancestors.contains(&id) || branch.seen.contains(&id) || uncached.contains(&id) {
                return Err(Error::Cycle);
            }
            walk.visited = walk.visited.checked_add(1).ok_or(Error::Limit)?;
            if walk.visited > pdf.limits.entries {
                return Err(Error::Limit);
            }
            let (child, pages) = Node::read_child(pdf, id, parent.id, cancel)?;
            let end = start
                .checked_add(pages)
                .filter(|end| end <= count)
                .ok_or(Error::Invalid)?;
            let child = Rc::new(child);
            // Commit the byte offset and prefix sum only after validation.
            // Once the budget runs out, scan the rest without creating gaps.
            let cost = child
                .cost()
                .saturating_add(size_of::<ObjectRef>() + 2 * size_of::<(usize, Rc<Node>)>());
            walk.retain = walk.retain && reserve(&mut self.remaining, cost);
            if walk.retain {
                branch.seen.insert(id);
                branch.scanned.push((end, Rc::clone(&child)));
                branch.offset = branch.kids.len() - cursor.0.len();
            } else {
                uncached.insert(id);
            }
            if walk.index < end {
                walk.index -= start;
                return Ok(child);
            }
            start = end;
        }
    }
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

pub(super) enum Object {
    Value(Vec<u8>),
    Stream {
        dictionary: Vec<u8>,
        start: Physical,
    },
}

pub(super) fn direct_partial(
    bytes: &[u8],
    id: ObjectRef,
    offset: Physical,
    eof: bool,
) -> std::result::Result<(Object, &[u8]), syntax::ParseError> {
    let mut input = Cursor(bytes);
    if bytes.first().is_some_and(|c| !c.is_ascii_digit())
        || input.number_partial(eof)? != u64::from(id.0)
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
            let object = Object::Stream {
                dictionary: value.to_vec(),
                start: Physical(
                    offset
                        .0
                        .checked_add(prefix)
                        .ok_or(syntax::ParseError::Error(Error::Bounds))?,
                ),
            };
            Ok((object, input.0))
        }
        b"endobj" => Ok((Object::Value(value.to_vec()), input.0)),
        _ => Err(syntax::ParseError::Error(Error::Invalid)),
    }
}

pub(super) fn direct(bytes: &[u8], id: ObjectRef, offset: Physical, eof: bool) -> Result<Object> {
    direct_partial(bytes, id, offset, eof)
        .map(|(object, _)| object)
        .map_err(syntax::ParseError::into_error)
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
                        Ok((mut object, _)) => {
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
        self.load_tree(cancel)
            .inspect_err(|e| self.options.reject(Stage::LoadRoot, Location::Catalog, e))
    }

    fn load_tree(&self, cancel: &Cancellation) -> Result<PageTree<'_, 'src>> {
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
                    let declared = (major - b'0', minor - b'0');
                    check_version(declared)?;
                    version = version.max(declared);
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
        let count = self.count(&node, cancel)?;
        let mut cache = PageTreeCache {
            remaining: self.limits.decoded_bytes,
            ..PageTreeCache::default()
        };
        let root_node = Node::branch(root, count, &node);
        if reserve(&mut cache.remaining, root_node.cost()) {
            cache.root = Some(Rc::new(root_node));
        }
        Ok(PageTree {
            pdf: self,
            root,
            version,
            count,
            cache: Cell::new(cache),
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
    fn from_dict(node: &Dict<'_>) -> Self {
        let mut attrs = Self::default();
        for (key, field) in [
            (b"/MediaBox".as_slice(), &mut attrs.media),
            (b"/CropBox", &mut attrs.crop),
            (b"/Rotate", &mut attrs.rotation),
            (b"/Resources", &mut attrs.resources),
        ] {
            if let Some(value) = node.get(key).filter(|v| *v != b"null") {
                *field = Some(value.to_vec());
            }
        }
        attrs
    }

    fn overlay_attrs(&mut self, local: &Self) {
        if let Some(value) = &local.media {
            self.media = Some(value.clone());
        }
        if let Some(value) = &local.crop {
            self.crop = Some(value.clone());
        }
        if let Some(value) = &local.rotation {
            self.rotation = Some(value.clone());
        }
        if let Some(value) = &local.resources {
            self.resources = Some(value.clone());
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
    pub fn page(&self, page_index: usize, cancel: &Cancellation) -> Result<Page> {
        self.read_page(page_index, cancel).inspect_err(|e| {
            self.pdf
                .options
                .reject(Stage::Page, Location::Page(page_index), e)
        })
    }

    fn read_page(&self, page_index: usize, cancel: &Cancellation) -> Result<Page> {
        cancel.check()?;
        if page_index >= self.count {
            return Err(Error::Bounds);
        }
        // Keep the cache private to this lookup across callbacks to ByteSource.
        let mut cache = self.cache.take();
        let result = self.lookup(page_index, cancel, &mut cache);
        self.cache.set(cache);
        result
    }

    fn lookup(
        &self,
        page_index: usize,
        cancel: &Cancellation,
        cache: &mut PageTreeCache,
    ) -> Result<Page> {
        if let Some(page) = cache.pages.get(&page_index) {
            return Ok(page.clone());
        }
        let mut node = match &cache.root {
            Some(root) => Rc::clone(root),
            None => {
                let bytes = self.pdf.object(self.root, cancel)?;
                Rc::new(Node::branch(self.root, self.count, &Cursor(&bytes).dict()?))
            }
        };
        let mut walk = Walk {
            index: page_index,
            visited: 1,
            ancestors: Vec::new(),
            retain: cache.root.is_some(),
        };
        let mut attrs = Attributes::default();
        for _ in 0..MAX_DEPTH {
            cancel.check()?;
            walk.ancestors.push(node.id);
            attrs.overlay_attrs(&node.attrs);
            let child = cache.child(self.pdf, &node, &mut walk, cancel)?;
            if let NodeKind::Leaf { unit } = &child.kind {
                attrs.overlay_attrs(&child.attrs);
                let page =
                    self.leaf(child.id, attrs, unit.as_deref().unwrap_or(b"null"), cancel)?;
                let cost = size_of::<(usize, Page)>().saturating_add(page.resources.len());
                if reserve(&mut cache.remaining, cost) {
                    cache.pages.insert(page_index, page.clone());
                }
                return Ok(page);
            }
            node = child;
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
        let rectangle = |value: &[u8]| -> Result<[f64; 4]> {
            let bytes = resolve(value)?;
            let mut input = Cursor(&bytes);
            input.expect(b"[")?;
            let mut coords = [0.0; 4];
            for coord in &mut coords {
                *coord = real(&resolve(input.value(0)?)?)?;
            }
            input.expect(b"]")?;
            Ok(coords)
        };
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
}
