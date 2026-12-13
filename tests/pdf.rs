use hebi::pdf::{Bootstrap, Entry, Error, Limits, Logical, Physical};
use hebi::source::{Cancellation, MemorySource, ReadError};
use miniz_oxide::deflate::compress_to_vec_zlib;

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

#[test]
fn latest_revision_matches_first_revision() {
    let mut data = b"%PDF-1.7\n".to_vec();
    let first_xref = data.len();
    data.extend(b"xref\n0 1\n0000000000 65535 f \ntrailer\n<</Size 1>>\n");
    let second_xref = data.len();
    data.extend(
        format!("xref\n0 1\n0000000000 65535 f \ntrailer\n<</Size 1/Prev {first_xref}>>\n").bytes(),
    );
    let source = finish(data, second_xref);
    let pdf = Bootstrap::open(&source, &Cancellation::default(), Limits::default()).unwrap();
    assert_eq!(
        pdf.revisions(),
        [Logical(second_xref as u64), Logical(first_xref as u64)]
    );
    assert_eq!(pdf.latest_revision(), Some(Logical(second_xref as u64)));
}
