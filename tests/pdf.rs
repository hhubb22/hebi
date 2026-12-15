use hebi::pdf::{Bootstrap, Entry, Error, Limits, Logical, Physical};
use hebi::source::{ByteSource, Cancellation, MemorySource, ReadError};
use miniz_oxide::deflate::compress_to_vec_zlib;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

fn open(source: &MemorySource) -> Result<Bootstrap<'_>, Error> {
    Bootstrap::open(source, &Cancellation::default(), Limits::default())
}
fn finish(mut data: Vec<u8>, offset: usize) -> MemorySource {
    data.extend(format!("\nstartxref\n{offset}\n%%EOF\n").bytes());
    MemorySource::new(data)
}

#[test]
fn logical_offsets_include_header_base() {
    let mut data = vec![b' '; 656];
    data.extend(b"%PDF-2.0\n1 0 obj\ntrue\nendobj\n");
    data.resize(4904, b' ');
    data.extend(b"xref\n0 2\n0000000000 65535 f\r\n0000000009 00000 n\r\ntrailer\n<< /Size 2 /Root 1 0 R /Extra << /Prev 4248 >> /Note ( /Prev 0 ) >>");
    let source = finish(data, 4248);
    let pdf = open(&source).unwrap();
    assert_eq!(pdf.header_version(), (2, 0));
    assert_eq!(pdf.header(), Physical(656));
    assert_eq!(pdf.revisions(), [Logical(4248)]);
    assert_eq!(pdf.physical(pdf.revisions()[0]), Ok(Physical(4904)));
    assert_eq!(
        pdf.entry(1),
        Some(Entry::Direct {
            offset: Physical(665),
            generation: 0
        })
    );
    assert_eq!(pdf.physical(Logical(u64::MAX)), Err(Error::Bounds));
}

fn incremental(prev: &str) -> MemorySource {
    let mut data = b"%PDF-1.7\n1 0 obj true endobj\n2 0 obj false endobj\n".to_vec();
    let first = data.len();
    data.extend(b"xref\n0 3\n0000000000 65535 f\r\n0000000009 00000 n\r\n0000000029 00000 n\r\ntrailer\n<</Size 3/Root 1 0 R>>");
    data.extend(format!("\nstartxref\n{first}\n%%EOF\n").bytes());
    let updated = data.len();
    data.extend(b"1 0 obj false endobj\n");
    let last = data.len();
    let offset = match prev {
        "cycle" => last,
        "outside" => usize::MAX,
        _ => first,
    };
    data.extend(format!("xref\n1 2\n{updated:010} 00000 n\r\n0000000000 00001 f\r\ntrailer\n<</Size 3/Prev {offset}>>").bytes());
    finish(data, last)
}

#[test]
fn latest_wins_including_free_tombstones() {
    let source = incremental("valid");
    let pdf = open(&source).unwrap();
    assert_eq!(pdf.revisions().len(), 2);
    assert_eq!(pdf.root(), Some((1, 0)));
    assert!(
        matches!(pdf.entry(1),Some(Entry::Direct{offset:Physical(p),..}) if p>pdf.revisions()[1].0)
    );
    assert_eq!(pdf.entry(2), Some(Entry::Free { generation: 1 }));
}

#[test]
fn invalid_chain_and_budget_fail_closed() {
    assert_eq!(open(&incremental("cycle")).err(), Some(Error::Cycle));
    assert_eq!(open(&incremental("outside")).err(), Some(Error::Bounds));
    let source = incremental("valid");
    let cancel = Cancellation::default();
    for limits in [
        Limits {
            revisions: 1,
            ..Limits::default()
        },
        Limits {
            entries: 4,
            ..Limits::default()
        },
    ] {
        assert_eq!(
            Bootstrap::open(&source, &cancel, limits).err(),
            Some(Error::Limit)
        );
    }
    cancel.cancel();
    assert_eq!(
        Bootstrap::open(&source, &cancel, Limits::default()).err(),
        Some(Error::Read(ReadError::Cancelled))
    );
}

fn stream_file(hybrid: bool, index: u8) -> MemorySource {
    let mut data = b"%PDF-1.7\n".to_vec();
    let obj = compress_to_vec_zlib(b"1 0 2 5 true false", 6);
    data.extend(
        format!(
            "3 0 obj\n<</Type/ObjStm/N 2/First 8/Length {}/Filter/FlateDecode>>\nstream\n",
            obj.len()
        )
        .bytes(),
    );
    data.extend(obj);
    data.extend(b"\nendstream\nendobj\n");
    let xref = data.len();
    let mut rows = vec![
        0, 0, 0, 255, 255, 2, 0, 3, 0, 0, 2, 0, 3, 0, index, 1, 0, 9, 0, 0, 1, 0, 0, 0, 0,
    ];
    rows[21..23].copy_from_slice(&(xref as u16).to_be_bytes());
    let mut filtered = Vec::new();
    for (i, byte) in rows.iter().enumerate() {
        if i % 5 == 0 {
            filtered.push(2)
        }
        filtered.push(byte.wrapping_sub(if i < 5 { 0 } else { rows[i - 5] }));
    }
    let encoded = compress_to_vec_zlib(&filtered, 6);
    data.extend(format!("4 0 obj\n<</Type/XRef/Size 5/Index[0 1 1 4]/W[1 2 2]/Length {}/Filter/FlateDecode/DecodeParms<</Columns 5/Predictor 12>>>>\nstream\n",encoded.len()).bytes());
    data.extend(encoded);
    data.extend(b"\nendstream\nendobj\n");
    if hybrid {
        let table = data.len();
        data.extend(
            format!("xref\n2 1\n0000000000 00001 f\r\ntrailer\n<</Size 5/XRefStm {xref}>>").bytes(),
        );
        finish(data, table)
    } else {
        finish(data, xref)
    }
}

#[test]
fn xref_stream_hybrid_and_object_stream() {
    let cancel = Cancellation::default();
    for hybrid in [false, true] {
        let source = stream_file(hybrid, 1);
        let pdf = open(&source).unwrap();
        assert_eq!(pdf.compressed_object(1, &cancel).unwrap(), b"true ");
        assert_eq!(pdf.compressed_object(2, &cancel).unwrap(), b"false");
    }
    let source = stream_file(false, 2);
    assert_eq!(
        open(&source).unwrap().compressed_object(2, &cancel),
        Err(Error::Bounds)
    );
}

#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn pdf_association_examples() {
    let dir = std::env::var_os("HEBI_PDF_EXAMPLES").unwrap();
    let mut count = 0;
    for path in std::fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "pdf"))
    {
        let source = MemorySource::from_file(&path, 1 << 20, &Cancellation::default()).unwrap();
        let pdf = open(&source).unwrap();
        assert!(pdf.root().is_some());
        match path.file_name().unwrap().to_str().unwrap() {
            "PDF 2.0 with offset start.pdf" => {
                assert_eq!(pdf.header(), Physical(656));
                assert_eq!(pdf.revisions(), [Logical(4248)]);
                assert_eq!(pdf.physical(Logical(4248)), Ok(Physical(4904)));
            }
            "PDF 2.0 via incremental save.pdf" => {
                assert_eq!(pdf.revisions(), [Logical(5342), Logical(4287)]);
                assert_eq!(
                    pdf.entry(1),
                    Some(Entry::Direct {
                        offset: Physical(4779),
                        generation: 0
                    })
                );
                assert_eq!(pdf.entry(5), Some(Entry::Free { generation: 10 }));
            }
            _ => (),
        }
        count += 1;
    }
    assert_eq!(count, 7);
}

#[test]
fn bounded_stream_decode_and_uncompressed_default_type() {
    let mut data = b"%PDF-1.7\n".to_vec();
    let offset = data.len();
    data.extend(b"1 0 obj\n<</Type/XRef/Size 2/W[0 1 0]/Index[1 1]/Length 1>>\nstream\n\x09\nendstream\nendobj");
    let source = finish(data, offset);
    assert_eq!(
        open(&source).unwrap().entry(1),
        Some(Entry::Direct {
            offset: Physical(9),
            generation: 0
        })
    );

    let mut data = b"%PDF-1.7\n".to_vec();
    let payload = compress_to_vec_zlib(&[0; 4096], 6);
    data.extend(
        format!(
            "1 0 obj\n<</Type/XRef/Size 4096/W[1 0 0]/Length {}/Filter/FlateDecode>>\nstream\n",
            payload.len()
        )
        .bytes(),
    );
    data.extend(payload);
    data.extend(b"\nendstream\nendobj");
    let source = finish(data, offset);
    let limits = Limits {
        section_bytes: 512,
        ..Limits::default()
    };
    assert_eq!(
        Bootstrap::open(&source, &Cancellation::default(), limits).err(),
        Some(Error::Limit)
    );
}

struct CountingSource {
    inner: MemorySource,
    reads: AtomicUsize,
    bytes: AtomicUsize,
}

impl CountingSource {
    fn new(inner: MemorySource) -> Self {
        Self {
            inner,
            reads: AtomicUsize::new(0),
            bytes: AtomicUsize::new(0),
        }
    }

    fn reset(&self) {
        self.reads.store(0, Ordering::SeqCst);
        self.bytes.store(0, Ordering::SeqCst);
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn bytes(&self) -> usize {
        self.bytes.load(Ordering::SeqCst)
    }
}

impl ByteSource for CountingSource {
    fn size(&self) -> u64 {
        self.inner.size()
    }

    fn read(&self, range: Range<u64>, cancel: &Cancellation) -> Result<Vec<u8>, ReadError> {
        let out = self.inner.read(range, cancel)?;
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.bytes.fetch_add(out.len(), Ordering::SeqCst);
        Ok(out)
    }
}

fn build_objstm_payload(objects: &[(u32, &[u8])]) -> (Vec<u8>, usize) {
    let mut header = Vec::new();
    let mut body = Vec::new();
    for &(id, content) in objects {
        header.extend(format!("{id} {} ", body.len()).bytes());
        body.extend_from_slice(content);
    }
    let first = header.len();
    header.extend_from_slice(&body);
    (header, first)
}

enum XrefEntry {
    Free,
    Direct(u64),
    Compressed(u32, u32),
}

fn build_xref_stream_pdf(
    direct_objects: &[(u32, Vec<u8>)],
    compressed_entries: &[(u32, u32, u32)],
    root: Option<u32>,
    padding_before_xref: usize,
) -> MemorySource {
    let mut data = b"%PDF-1.5\n".to_vec();
    let mut max_id = 0u32;
    for &(id, _) in direct_objects {
        max_id = max_id.max(id);
    }
    for &(id, stream, _) in compressed_entries {
        max_id = max_id.max(id).max(stream);
    }
    let xref_id = max_id + 1;
    let size = (xref_id + 1) as usize;
    let mut entries: Vec<XrefEntry> = (0..size).map(|_| XrefEntry::Free).collect();

    for (id, body) in direct_objects {
        entries[*id as usize] = XrefEntry::Direct(data.len() as u64);
        data.extend(format!("{id} 0 obj\n").bytes());
        data.extend_from_slice(body);
        data.extend(b"\nendobj\n");
    }
    for &(id, stream, index) in compressed_entries {
        entries[id as usize] = XrefEntry::Compressed(stream, index);
    }

    if padding_before_xref > 0 {
        data.resize(data.len() + padding_before_xref, b' ');
        data.push(b'\n');
    }

    let xref_offset = data.len() as u64;
    entries[xref_id as usize] = XrefEntry::Direct(xref_offset);

    let mut raw_xref = Vec::with_capacity(size * 7);
    for (n, entry) in entries.iter().enumerate() {
        match *entry {
            XrefEntry::Free => {
                raw_xref.push(0);
                raw_xref.extend_from_slice(&0u32.to_be_bytes());
                let generation: u16 = if n == 0 { 65535 } else { 0 };
                raw_xref.extend_from_slice(&generation.to_be_bytes());
            }
            XrefEntry::Direct(off) => {
                raw_xref.push(1);
                raw_xref.extend_from_slice(&(off as u32).to_be_bytes());
                raw_xref.extend_from_slice(&0u16.to_be_bytes());
            }
            XrefEntry::Compressed(stream, index) => {
                raw_xref.push(2);
                raw_xref.extend_from_slice(&stream.to_be_bytes());
                raw_xref.extend_from_slice(&(index as u16).to_be_bytes());
            }
        }
    }
    let encoded_xref = compress_to_vec_zlib(&raw_xref, 6);
    let root_clause = root.map_or(String::new(), |r| format!("/Root {r} 0 R"));
    data.extend(
        format!(
            "{xref_id} 0 obj\n<</Type/XRef/Size {size}/W[1 4 2]{root_clause}/Length {}/Filter/FlateDecode>>\nstream\n",
            encoded_xref.len()
        )
        .bytes(),
    );
    data.extend_from_slice(&encoded_xref);
    data.extend(b"\nendstream\nendobj\n");
    finish(data, xref_offset as usize)
}

fn make_objstm_dict(
    n: usize,
    first: usize,
    encoded: &[u8],
    compressed: bool,
    extra: &str,
) -> Vec<u8> {
    let filter = if compressed {
        "/Filter/FlateDecode"
    } else {
        ""
    };
    let mut out = format!(
        "<</Type/ObjStm/N {n}/First {first}/Length {}{filter}{extra}>>\nstream\n",
        encoded.len()
    )
    .into_bytes();
    out.extend_from_slice(encoded);
    out.extend_from_slice(b"\nendstream");
    out
}

#[test]
fn single_compressed_page_lookup_in_4mib_padded_pdf_avoids_4mib_read() {
    let page_dict = b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Resources<<>>>>";
    let (raw_stm, first) = build_objstm_payload(&[(3, page_dict)]);
    let encoded_stm = compress_to_vec_zlib(&raw_stm, 6);
    let objstm = make_objstm_dict(1, first, &encoded_stm, true, "");

    let source = CountingSource::new(build_xref_stream_pdf(
        &[
            (1, b"<</Type/Catalog/Pages 2 0 R>>".to_vec()),
            (2, b"<</Type/Pages/Count 1/Kids[3 0 R]>>".to_vec()),
            (4, objstm),
        ],
        &[(3, 4, 0)],
        Some(1),
        4 * 1024 * 1024,
    ));
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    let tree = pdf.page_tree(&cancel).unwrap();

    // Measure one compressed /Page lookup directly.
    source.reset();
    let obj = pdf.compressed_object(3, &cancel).unwrap();
    assert_eq!(obj, page_dict);
    assert_eq!(source.reads(), 1);
    assert_eq!(source.bytes(), 4096);

    // Repeated lookup hits the cache with zero ByteSource reads.
    source.reset();
    let obj2 = pdf.compressed_object(3, &cancel).unwrap();
    assert_eq!(obj2, page_dict);
    assert_eq!(source.reads(), 0);
    assert_eq!(source.bytes(), 0);

    // PageTree::page also resolves the cached compressed /Page cleanly.
    let page = tree.page(0, &cancel).unwrap();
    assert_eq!(page.reference, (3, 0));
    assert_eq!(page.media_box, [0.0, 0.0, 612.0, 792.0]);
}

#[test]
fn fifty_compressed_objects_read_container_once_or_twice_and_hit_cache() {
    let cancel = Cancellation::default();

    // Case 1: 50 compressed objects whose /ObjStm fits within the initial 4 KiB probe.
    let small_payloads: Vec<(u32, Vec<u8>)> = (1..=50)
        .map(|i| (i, format!("<</Idx {i}>>").into_bytes()))
        .collect();
    let small_refs: Vec<(u32, &[u8])> = small_payloads
        .iter()
        .map(|(id, b)| (*id, b.as_slice()))
        .collect();
    let (raw_small, first_small) = build_objstm_payload(&small_refs);
    let encoded_small = compress_to_vec_zlib(&raw_small, 6);
    assert!(encoded_small.len() < 3000);
    let compressed_small: Vec<(u32, u32, u32)> = (1..=50).map(|i| (i, 100, i - 1)).collect();
    let source = CountingSource::new(build_xref_stream_pdf(
        &[(
            100,
            make_objstm_dict(50, first_small, &encoded_small, true, ""),
        )],
        &compressed_small,
        None,
        4 * 1024 * 1024,
    ));
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    source.reset();
    for (id, expected) in &small_payloads {
        assert_eq!(pdf.compressed_object(*id, &cancel).unwrap(), *expected);
    }
    assert_eq!(source.reads(), 1);
    assert_eq!(source.bytes(), 4096);

    // Case 2: 50 compressed objects whose uncompressed /ObjStm exceeds 4 KiB (> 4 KiB encoded).
    let large_payloads: Vec<(u32, Vec<u8>)> = (1..=50)
        .map(|i| {
            (
                i,
                format!("<</Idx {i}/Pad ({})>>", "x".repeat(120)).into_bytes(),
            )
        })
        .collect();
    let large_refs: Vec<(u32, &[u8])> = large_payloads
        .iter()
        .map(|(id, b)| (*id, b.as_slice()))
        .collect();
    let (raw_large, first_large) = build_objstm_payload(&large_refs);
    assert!(raw_large.len() > 6000);
    let source = CountingSource::new(build_xref_stream_pdf(
        &[(
            100,
            make_objstm_dict(50, first_large, &raw_large, false, ""),
        )],
        &compressed_small,
        None,
        4 * 1024 * 1024,
    ));
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    source.reset();
    for (id, expected) in &large_payloads {
        assert_eq!(pdf.compressed_object(*id, &cancel).unwrap(), *expected);
    }
    assert_eq!(source.reads(), 2);
    assert!(source.bytes() < 16 * 1024);
}

#[test]
fn objstm_header_probe_grows_for_large_dictionary_and_rejects_oversize_length() {
    let cancel = Cancellation::default();

    // Dictionary header > 4 KiB succeeds by growing the probe without reading 4 MiB.
    let (raw, first) = build_objstm_payload(&[(1, b"true")]);
    let big_extra = format!("/Pad({})", "a".repeat(5000));
    let source = CountingSource::new(build_xref_stream_pdf(
        &[(10, make_objstm_dict(1, first, &raw, false, &big_extra))],
        &[(1, 10, 0)],
        None,
        4 * 1024 * 1024,
    ));
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    source.reset();
    assert_eq!(pdf.compressed_object(1, &cancel).unwrap(), b"true");
    assert!(source.bytes() < 32 * 1024);

    // Declared /Length exceeding Limits::section_bytes fails closed before any second read.
    let bad_limit =
        b"<</Type/ObjStm/N 1/First 4/Length 5000000>>\nstream\n1 0 true\nendstream".to_vec();
    let source = CountingSource::new(build_xref_stream_pdf(
        &[(10, bad_limit)],
        &[(1, 10, 0)],
        None,
        4 * 1024 * 1024,
    ));
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    source.reset();
    assert_eq!(pdf.compressed_object(1, &cancel), Err(Error::Limit));
    assert_eq!(source.reads(), 1);

    // Declared /Length exceeding EOF fails closed with Error::Bounds before any second read.
    let bad_bounds =
        b"<</Type/ObjStm/N 1/First 4/Length 100000>>\nstream\n1 0 true\nendstream".to_vec();
    let source = CountingSource::new(build_xref_stream_pdf(
        &[(10, bad_bounds)],
        &[(1, 10, 0)],
        None,
        0,
    ));
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    source.reset();
    assert_eq!(pdf.compressed_object(1, &cancel), Err(Error::Bounds));
    assert_eq!(source.reads(), 1);
}

#[test]
fn objstm_lru_cache_evicts_least_recently_used_under_byte_budget() {
    let cancel = Cancellation::default();
    let body_a = vec![b'a'; 200];
    let body_b = vec![b'b'; 200];
    let body_c = vec![b'c'; 200];
    let (raw_a, first_a) = build_objstm_payload(&[(1, &body_a)]);
    let (raw_b, first_b) = build_objstm_payload(&[(2, &body_b)]);
    let (raw_c, first_c) = build_objstm_payload(&[(3, &body_c)]);

    let source = CountingSource::new(build_xref_stream_pdf(
        &[
            (10, make_objstm_dict(1, first_a, &raw_a, false, "")),
            (11, make_objstm_dict(1, first_b, &raw_b, false, "")),
            (12, make_objstm_dict(1, first_c, &raw_c, false, "")),
        ],
        &[(1, 10, 0), (2, 11, 0), (3, 12, 0)],
        None,
        0,
    ));
    // Each entry is ~224 bytes (200 body + 24 index tuple), so 500 bytes holds at most 2 entries.
    let limits = Limits {
        decoded_bytes: 500,
        ..Limits::default()
    };
    let pdf = Bootstrap::open(&source, &cancel, limits).unwrap();

    // Load A and B into cache.
    source.reset();
    assert_eq!(pdf.compressed_object(1, &cancel).unwrap(), body_a);
    assert_eq!(pdf.compressed_object(2, &cancel).unwrap(), body_b);
    assert_eq!(source.reads(), 2);

    // Touch A so B becomes the least-recently-used entry.
    source.reset();
    assert_eq!(pdf.compressed_object(1, &cancel).unwrap(), body_a);
    assert_eq!(source.reads(), 0);

    // Load C, which must evict B while keeping A and C cached.
    source.reset();
    assert_eq!(pdf.compressed_object(3, &cancel).unwrap(), body_c);
    assert_eq!(source.reads(), 1);

    // A and C are still cached (0 reads).
    source.reset();
    assert_eq!(pdf.compressed_object(1, &cancel).unwrap(), body_a);
    assert_eq!(pdf.compressed_object(3, &cancel).unwrap(), body_c);
    assert_eq!(source.reads(), 0);

    // B was evicted and must be re-read from the source.
    source.reset();
    assert_eq!(pdf.compressed_object(2, &cancel).unwrap(), body_b);
    assert_eq!(source.reads(), 1);
}

#[test]
fn cancellation_is_checked_on_cached_objstm_and_page_lookups() {
    let page_dict = b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Resources<<>>>>";
    let (raw_stm, first) = build_objstm_payload(&[(3, page_dict)]);
    let encoded_stm = compress_to_vec_zlib(&raw_stm, 6);
    let source = CountingSource::new(build_xref_stream_pdf(
        &[
            (1, b"<</Type/Catalog/Pages 2 0 R>>".to_vec()),
            (2, b"<</Type/Pages/Count 1/Kids[3 0 R]>>".to_vec()),
            (4, make_objstm_dict(1, first, &encoded_stm, true, "")),
        ],
        &[(3, 4, 0)],
        Some(1),
        0,
    ));
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    let tree = pdf.page_tree(&cancel).unwrap();

    // Populate the cache.
    assert_eq!(pdf.compressed_object(3, &cancel).unwrap(), page_dict);
    assert_eq!(tree.page(0, &cancel).unwrap().reference, (3, 0));

    // Cancel and verify both cached lookups fail immediately with Cancelled and 0 reads.
    source.reset();
    cancel.cancel();
    assert_eq!(
        pdf.compressed_object(3, &cancel),
        Err(Error::Read(ReadError::Cancelled))
    );
    assert_eq!(
        tree.page(0, &cancel),
        Err(Error::Read(ReadError::Cancelled))
    );
    assert_eq!(source.reads(), 0);
}

#[test]
fn malformed_objstm_is_rejected_and_never_cached() {
    let cancel = Cancellation::default();
    for (payload, n, first, expected_err) in [
        // Duplicate object number in header.
        (b"1 0 1 5 true false".as_slice(), 2, 8, Error::Invalid),
        // Non-increasing offset in header.
        (b"1 5 2 5 true false".as_slice(), 2, 8, Error::Bounds),
        // Trailing bytes in header after /N pairs.
        (b"1 0 extra true".as_slice(), 1, 10, Error::Invalid),
    ] {
        let source = CountingSource::new(build_xref_stream_pdf(
            &[(10, make_objstm_dict(n, first, payload, false, ""))],
            &[(1, 10, 0)],
            None,
            0,
        ));
        let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
        source.reset();
        assert_eq!(
            pdf.compressed_object(1, &cancel).as_ref(),
            Err(&expected_err)
        );
        let first_reads = source.reads();
        assert!(first_reads > 0);
        // Second call must re-read because the malformed /ObjStm was not cached.
        source.reset();
        assert_eq!(
            pdf.compressed_object(1, &cancel).as_ref(),
            Err(&expected_err)
        );
        assert_eq!(source.reads(), first_reads);
    }
}

#[test]
fn cached_indirect_lengths_charge_the_same_budget_as_cold_reads() {
    let cancel = Cancellation::default();
    let (mut raw, first) = build_objstm_payload(&[(2, b"480")]);
    raw.extend_from_slice(&[b' '; 60]);
    let once = compress_to_vec_zlib(&raw, 6);
    let twice = compress_to_vec_zlib(&once, 6);
    for (encoded, filters, decoded) in [
        (&raw, "", raw.len()),
        (
            &twice,
            "/Filter[/FlateDecode/FlateDecode]",
            once.len() + raw.len(),
        ),
    ] {
        let source = CountingSource::new(build_xref_stream_pdf(
            &[
                (
                    1,
                    format!("<</Length 2 0 R>>\nstream\n{}\nendstream", "a".repeat(480))
                        .into_bytes(),
                ),
                (3, make_objstm_dict(1, first, encoded, false, filters)),
            ],
            &[(2, 3, 0)],
            None,
            0,
        ));
        // Both payloads share one read budget, even when the length is cached.
        let input = encoded.len() + 480;
        let output = decoded + 480;
        for (section_bytes, decoded_bytes, expected) in [
            (input, output, Ok(480)),
            (input - 1, output, Err(Error::Limit)),
            (input, output - 1, Err(Error::Limit)),
        ] {
            let limits = Limits {
                section_bytes,
                decoded_bytes,
                ..Limits::default()
            };
            let pdf = Bootstrap::open(&source, &cancel, limits).unwrap();
            let read = || pdf.stream((1, 0), &cancel).map(|stream| stream.data.len());
            assert_eq!(read(), expected);
            source.reset();
            assert_eq!(read(), expected);
            // Only the direct object's header and, if allowed, its payload are read.
            assert_eq!(source.reads(), if section_bytes < input { 1 } else { 2 });
        }
    }
}

#[test]
fn malformed_objstm_dictionaries_fail_on_first_4kib_read() {
    let cancel = Cancellation::default();
    let cases: [&[u8]; 4] = [
        // Syntax error inside dictionary.
        b"<</Type/ObjStm/N 1/First 4/Length 8]>>\nstream\n1 0 true\nendstream",
        // Structurally invalid dictionary (odd key/value count).
        b"<</Type/ObjStm/N>>\nstream\n1 0 true\nendstream",
        // Direct non-stream object instead of stream.
        b"<</Type/ObjStm/N 1/First 4/Length 8>>",
        // Stream missing /Type /ObjStm.
        b"<</Type/XRef/N 1/First 4/Length 8>>\nstream\n1 0 true\nendstream",
    ];
    for body in cases {
        let source = CountingSource::new(build_xref_stream_pdf(
            &[(10, body.to_vec())],
            &[(1, 10, 0)],
            None,
            4 * 1024 * 1024,
        ));
        let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
        source.reset();
        assert_eq!(pdf.compressed_object(1, &cancel), Err(Error::Invalid));
        assert_eq!(source.reads(), 1);
        assert_eq!(source.bytes(), 4096);
    }
}

#[test]
fn oversized_objstm_header_returns_limit_error() {
    let cancel = Cancellation::default();
    let (raw, first) = build_objstm_payload(&[(1, b"true")]);
    let big_extra = format!("/Pad({})", "a".repeat(5000));
    let source = CountingSource::new(build_xref_stream_pdf(
        &[(10, make_objstm_dict(1, first, &raw, false, &big_extra))],
        &[(1, 10, 0)],
        None,
        4 * 1024 * 1024,
    ));
    let limits = Limits {
        section_bytes: 4096,
        ..Limits::default()
    };
    let pdf = Bootstrap::open(&source, &cancel, limits).unwrap();
    source.reset();
    assert_eq!(pdf.compressed_object(1, &cancel), Err(Error::Limit));
    assert_eq!(source.reads(), 1);
    assert_eq!(source.bytes(), 4096);
}

#[test]
fn large_objstm_header_appends_suffixes_without_rereading_prefixes() {
    use std::sync::Mutex;

    struct RecordingSource {
        inner: MemorySource,
        ranges: Mutex<Vec<Range<u64>>>,
    }

    impl ByteSource for RecordingSource {
        fn size(&self) -> u64 {
            self.inner.size()
        }

        fn read(&self, range: Range<u64>, cancel: &Cancellation) -> Result<Vec<u8>, ReadError> {
            let out = self.inner.read(range.clone(), cancel)?;
            self.ranges.lock().unwrap().push(range);
            Ok(out)
        }
    }

    let cancel = Cancellation::default();
    let (raw, first) = build_objstm_payload(&[(1, b"true")]);
    let big_extra = format!("/Pad({})", "a".repeat(5000));
    let source = RecordingSource {
        inner: build_xref_stream_pdf(
            &[(10, make_objstm_dict(1, first, &raw, false, &big_extra))],
            &[(1, 10, 0)],
            None,
            4 * 1024 * 1024,
        ),
        ranges: Mutex::new(Vec::new()),
    };
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    source.ranges.lock().unwrap().clear();

    assert_eq!(pdf.compressed_object(1, &cancel).unwrap(), b"true");
    let ranges = source.ranges.lock().unwrap();
    assert_eq!(ranges.len(), 2);
    assert_eq!(ranges[0].end - ranges[0].start, 4096);
    assert_eq!(ranges[1].start, ranges[0].end);
    assert_eq!(ranges[1].end - ranges[1].start, 4096);
}
