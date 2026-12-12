use hebi::pdf::{Bootstrap, Entry, Error, Limits, Physical};
use hebi::source::{ByteSource, Cancellation, MemorySource, ReadError};
use miniz_oxide::deflate::compress_to_vec_zlib;

fn document(objects: &[(u16, &[u8])], trailer: &str) -> MemorySource {
    let mut data = b"%PDF-2.0\n".to_vec();
    let mut offsets = String::new();
    for (i, &(generation, value)) in objects.iter().enumerate() {
        offsets.push_str(&format!("{:010} {generation:05} n\r\n", data.len()));
        data.extend(format!("{} {generation} obj\n", i + 1).bytes());
        data.extend(value);
        data.extend(b"\nendobj\n");
    }
    let xref = data.len();
    let size = objects.len() + 1;
    data.extend(format!("xref\n0 {size}\n0000000000 65535 f\r\n{offsets}trailer\n<</Size {size}/Root 1 0 R{trailer}>>\nstartxref\n{xref}\n%%EOF\n").bytes());
    MemorySource::new(data)
}

fn stream(dict: &str, bytes: &[u8]) -> Vec<u8> {
    let mut body = format!("<</Length {}{dict}>>\nstream\r\n", bytes.len()).into_bytes();
    body.extend(bytes);
    body.extend(b"\r\nendstream");
    body
}

fn decode(dict: &str, bytes: &[u8], limits: Limits) -> Result<Vec<u8>, Error> {
    let source = document(&[(0, &stream(dict, bytes))], "");
    let c = Cancellation::default();
    let pdf = Bootstrap::open(&source, &c, limits).unwrap();
    Ok(pdf.stream((1, 0), &c)?.data)
}

#[test]
fn indirect_contents_and_lengths_preserve_generations_order_and_binary_data() {
    let data = b"\0 \nendstream\nendobj\xff";
    let source = document(&[
        (0, b"<</Type/Catalog/Pages 2 0 R>>"),
        (0, b"<</Type/Pages/Count 1/Kids[3 2 R]/MediaBox[0 0 50 40]/Resources<</Font 11 0 R>>>>"),
        (2, b"<</Type/Page/Parent 2 0 R/UserUnit .5/Contents 4 0 R>>"),
        (0, b"[6 7 R % repeated stream\n5 0 R 6 7 R]"),
        (0, &stream("", data)),
        (7, b"<</Length 7 4 R>>stream\nfoo\nendstream"),
        (4, b"8 0 R"),
        (0, b"3"),
        (0, b"<</Length 7 0 R>>stream\nfoo\nendstream"),
        (0, b"<</Type/Page/Contents 6 0 R>>"),
        (0, b"not a valid font"),
    ], "");
    let c = Cancellation::default();
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    let page = pdf.page_tree(&c).unwrap().page(0, &c).unwrap();
    assert_eq!(page.user_unit, 0.5);
    assert_eq!(page.resources, b"<</Font 11 0 R>>");
    let streams = pdf.page_contents(page.reference, &c).unwrap();
    assert_eq!(
        streams.iter().map(|s| s.reference).collect::<Vec<_>>(),
        [(6, 7), (5, 0), (6, 7)]
    );
    assert_eq!(streams[0].data, b"foo");
    assert_eq!(streams[1].data, data);
    assert_eq!(streams[2], pdf.stream((6, 7), &c).unwrap());
    assert_eq!(streams[2].dictionary, b"<</Length 7 4 R>>");
    assert_eq!(pdf.object((6, 7), &c), Err(Error::Unsupported));
    assert_eq!(pdf.stream((9, 0), &c), Err(Error::Invalid));
    assert_eq!(pdf.page_contents((10, 0), &c), Err(Error::Invalid));
    assert_eq!(pdf.page_contents((3, 0), &c), Err(Error::Invalid));
}

#[test]
fn hybrid_supplement_controls_length_and_encryption() {
    let c = Cancellation::default();
    for encrypt in ["", "/Encrypt<</Filter/Standard>>"] {
        // In a later revision, object 4 becomes the first entry in object stream 3.
        let xref = format!("/Type/XRef/Size 6/W[1 1 1]/Index[4 1]{encrypt}");
        let source = document(
            &[
                (0, b"<</Type/Page/Contents 2 0 R>>"),
                (0, b"<</Length 4 0 R>>stream\nabc\nendstream"),
                (0, &stream("/Type/ObjStm/First 4/N 1", b"4 0 3")),
                (0, b"1"),
                (0, &stream(&xref, &[2, 3, 0])),
            ],
            "",
        );
        let old = Bootstrap::open(&source, &c, Limits::default()).unwrap();
        let prev = old.revisions()[0].0;
        let Some(Entry::Direct {
            offset: Physical(supplement),
            ..
        }) = old.entry(5)
        else {
            unreachable!()
        };
        let mut bytes = source.read(0..source.size(), &c).unwrap();
        let table = bytes.len();
        bytes.extend(format!("xref\n4 1\n0000000000 00001 f\r\ntrailer\n<</Size 6/Prev {prev}/XRefStm {supplement}>>\nstartxref\n{table}\n%%EOF\n").bytes());
        let updated = MemorySource::new(bytes);
        let pdf = Bootstrap::open(&updated, &c, Limits::default()).unwrap();
        if encrypt.is_empty() {
            assert_eq!(pdf.page_contents((1, 0), &c).unwrap()[0].data, b"abc");
            let limited = Bootstrap::open(
                &updated,
                &c,
                Limits {
                    decoded_bytes: 7,
                    ..Limits::default()
                },
            )
            .unwrap();
            assert_eq!(limited.stream((2, 0), &c), Err(Error::Limit));
        } else {
            assert!(pdf.encrypted());
            assert_eq!(pdf.stream((2, 0), &c), Err(Error::Encrypted));
            assert_eq!(pdf.compressed_object(4, &c), Err(Error::Encrypted));
        }
    }
}

#[test]
fn contents_are_optional_but_non_streams_are_not_content() {
    let source = document(
        &[
            (0, b"<</Type/Page>>"),
            (0, b"<</Type/Page/Contents null>>"),
            (0, b"<</Type/Page/Contents []>>"),
            (0, b"<</Type/Page/Contents [1 0 R]>>"),
            (0, b"<</Type/Page/Contents (text)>>"),
            (0, b"<</Type/Annot/Contents (text)>>"),
        ],
        "",
    );
    let c = Cancellation::default();
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    for n in 1..=3 {
        assert!(pdf.page_contents((n, 0), &c).unwrap().is_empty());
    }
    for n in 4..=6 {
        assert_eq!(pdf.page_contents((n, 0), &c), Err(Error::Invalid));
    }
}

#[test]
fn lengths_and_framing_fail_closed() {
    let source = document(
        &[
            (0, b"<</Length 2 0 R>>stream\na\nendstream"),
            (0, b"3 0 R"),
            (0, b"2 0 R"),
            (0, b"<</Length 4 0 R>>stream\na\nendstream"),
            (0, b"<</Length 1>>stream\nab\nendstream"),
            (0, b"<</Length 1>>stream\na\nendstreamExtra"),
            (0, b"<</Length 1>>stream a\nendstream"),
            (0, b"<</Length -1>>stream\na\nendstream"),
            (0, b"<</Length 10000>>stream\na\nendstream"),
        ],
        "",
    );
    let c = Cancellation::default();
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    for n in [1, 4] {
        assert_eq!(pdf.stream((n, 0), &c), Err(Error::Cycle));
    }
    for n in 5..=8 {
        assert_eq!(pdf.stream((n, 0), &c), Err(Error::Invalid));
    }
    assert_eq!(pdf.stream((9, 0), &c), Err(Error::Bounds));
}

#[test]
fn ordered_filters_and_per_stage_parameters() {
    let limits = Limits::default();
    // Independent vectors: Python base64.a85encode(zlib.compress(payload)) + b"~>".
    let filters = "/Filter [ /ASCII85Decode % armor\n /FlateDecode ]";
    let encoded = b"Garg^;:'MC<%p.,#Y@s6%06GIK`cA~>";
    assert_eq!(
        decode(filters, encoded, limits).unwrap(),
        b"BT /F1 12 Tf ET"
    );
    let predicted = format!("{filters}/DecodeParms[null<</Predictor 15/Columns 3>>]");
    assert_eq!(
        decode(&predicted, b"Gar8;A7PfC!A4@`~>", limits).unwrap(),
        b"abc"
    );
    let reversed = "/Filter [/FlateDecode/ASCII85Decode]";
    assert_eq!(
        decode(
            reversed,
            &compress_to_vec_zlib(b"z87c\nURDZ~>\r", 6),
            limits
        )
        .unwrap(),
        b"\0\0\0\0Hello"
    );
    assert_eq!(decode(reversed, encoded, limits), Err(Error::Invalid));
    assert_eq!(
        decode("/Filter /ASCII85Decode", b"s8W*~>", limits).unwrap(),
        [255; 3]
    );
    assert_eq!(
        decode("/Filter /ASCII85Decode", b"~>", limits).unwrap(),
        b""
    );
}

#[test]
fn malformed_or_unsupported_filters_never_return_partial_bytes() {
    let limits = Limits::default();
    for bytes in [
        b"87cUR".as_slice(),
        b"!!~",
        b"!~>",
        b"!z~>",
        b"uuuuu~>",
        b"!!~>x",
        b"v~>",
    ] {
        assert_eq!(
            decode("/Filter/ASCII85Decode", bytes, limits),
            Err(Error::Invalid)
        );
    }
    let valid = compress_to_vec_zlib(b"decoded contents", 6);
    for len in 0..valid.len() {
        assert_eq!(
            decode("/Filter/FlateDecode", &valid[..len], limits),
            Err(Error::Invalid)
        );
    }
    let mut bad = valid.clone();
    *bad.last_mut().unwrap() ^= 1;
    assert_eq!(
        decode("/Filter/FlateDecode", &bad, limits),
        Err(Error::Invalid)
    );
    assert_eq!(
        decode(
            "/Filter/FlateDecode",
            &[valid.as_slice(), b"!"].concat(),
            limits
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        decode("/Filter/DCTDecode", b"image", limits),
        Err(Error::Unsupported)
    );
    assert_eq!(
        decode("/F (external)", b"", limits),
        Err(Error::Unsupported)
    );
    assert_eq!(
        decode(
            "/Filter/FlateDecode/DecodeParms<</Predictor 2>>",
            &valid,
            limits
        ),
        Err(Error::Unsupported)
    );
    assert_eq!(
        decode("/Filter/FlateDecode/DecodeParms[null null]", &valid, limits),
        Err(Error::Invalid)
    );
}

#[test]
fn input_intermediate_expansion_and_cumulative_page_budgets() {
    let small = Limits {
        section_bytes: 512,
        ..Limits::default()
    };
    assert_eq!(decode("", &[0; 512], small).unwrap().len(), 512);
    assert_eq!(decode("", &[0; 513], small), Err(Error::Limit));
    let zeros = compress_to_vec_zlib(&[0; 513], 6);
    assert_eq!(
        decode("/Filter/FlateDecode", &zeros, small),
        Err(Error::Limit)
    );
    let padding = compress_to_vec_zlib(&[&[b' '; 512][..], b"~>"].concat(), 6);
    let filters = "/Filter[/FlateDecode/ASCII85Decode]";
    assert_eq!(decode(filters, &padding, small), Err(Error::Limit));
    let chain = stream(filters, &compress_to_vec_zlib(b"87cURDZ~>", 6));
    let source = document(
        &[
            (0, b"<</Type/Page/Contents[2 0 R 2 0 R 3 0 R]>>"),
            (0, &chain),
            (0, &stream("", b"!")),
        ],
        "",
    );
    let c = Cancellation::default();
    // Each chain produces 9 intermediate and 5 final bytes; the raw stream adds one.
    for decoded_bytes in [13, 14, 28, 29] {
        let pdf = Bootstrap::open(
            &source,
            &c,
            Limits {
                decoded_bytes,
                ..small
            },
        )
        .unwrap();
        if decoded_bytes < 14 {
            assert_eq!(pdf.stream((2, 0), &c), Err(Error::Limit));
        } else {
            assert_eq!(pdf.stream((2, 0), &c).unwrap().data, b"Hello");
        }
        if decoded_bytes < 29 {
            assert_eq!(pdf.page_contents((1, 0), &c), Err(Error::Limit));
        } else {
            assert_eq!(pdf.page_contents((1, 0), &c).unwrap().len(), 3);
        }
    }
}

#[test]
fn cancellation_and_encryption_block_all_content_reads() {
    let c = Cancellation::default();
    let objects = [
        (0, b"<</Type/Page/Contents 2 0 R>>".as_slice()),
        (0, &stream("", b"q Q")),
    ];
    let source = document(&objects, "/Encrypt 3 0 R");
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    assert!(pdf.encrypted());
    assert_eq!(pdf.page_contents((1, 0), &c), Err(Error::Encrypted));
    assert_eq!(pdf.stream((2, 0), &c), Err(Error::Encrypted));
    assert_eq!(pdf.object((1, 0), &c), Err(Error::Encrypted));
    assert_eq!(pdf.compressed_object(2, &c), Err(Error::Encrypted));
    assert_eq!(
        decode("/Filter/Crypt", b"q Q", Limits::default()),
        Err(Error::Encrypted)
    );
    assert_eq!(
        decode(
            "/Filter[/FlateDecode/Crypt]",
            b"not zlib",
            Limits::default()
        ),
        Err(Error::Encrypted)
    );
    let source = document(&objects, "");
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    c.cancel();
    assert_eq!(
        pdf.page_contents((1, 0), &c),
        Err(Error::Read(ReadError::Cancelled))
    );
    assert_eq!(
        pdf.stream((2, 0), &c),
        Err(Error::Read(ReadError::Cancelled))
    );
}

#[test]
fn reject_oversize_before_payload_read_and_cancel_during_second_stream() {
    struct Interrupt(MemorySource);
    impl ByteSource for Interrupt {
        fn size(&self) -> u64 {
            self.0.size()
        }
        fn read(
            &self,
            range: std::ops::Range<u64>,
            c: &Cancellation,
        ) -> Result<Vec<u8>, ReadError> {
            let bytes = self.0.read(range.clone(), c)?;
            if range.contains(&8192) {
                c.cancel();
            }
            Ok(bytes)
        }
    }
    let source = Interrupt(document(
        &[
            (0, b"<</Type/Page/Contents[2 0 R 3 0 R]>>"),
            (0, &stream("", b"q")),
            (0, &stream("", &[0; 16384])),
        ],
        "",
    ));
    let c = Cancellation::default();
    let limited = Bootstrap::open(
        &source,
        &c,
        Limits {
            section_bytes: 4096,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(limited.page_contents((1, 0), &c), Err(Error::Limit));
    assert_eq!(c.check(), Ok(()));
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    assert_eq!(
        pdf.page_contents((1, 0), &c),
        Err(Error::Read(ReadError::Cancelled))
    );
}

#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn content_and_resource_streams_in_all_seven_examples() {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_PDF_EXAMPLES").unwrap());
    let c = Cancellation::default();
    for (file, expected) in [
        ("Simple PDF 2.0 file.pdf", &[(5, 746), (6, 165)][..]),
        ("PDF 2.0 with offset start.pdf", &[(6, 68)]),
        ("PDF 2.0 via incremental save.pdf", &[(6, 68)]),
        ("PDF 2.0 UTF-8 string and annotation.pdf", &[]),
        ("pdf20-utf8-test.pdf", &[(15, 705)]),
        ("PDF 2.0 image with BPC.pdf", &[(8, 520)]),
        ("PDF 2.0 with page level output intent.pdf", &[(6, 268)]),
    ] {
        let source = MemorySource::from_file(dir.join(file), 1 << 20, &c).unwrap();
        let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
        let tree = pdf.page_tree(&c).unwrap();
        for index in 0..tree.page_count() {
            let page = tree.page(index, &c).unwrap();
            let streams = pdf.page_contents(page.reference, &c).unwrap();
            assert_eq!(
                streams
                    .iter()
                    .map(|s| (s.reference.0, s.data.len()))
                    .collect::<Vec<_>>(),
                expected,
                "{file}"
            );
            let text = |i: usize| std::str::from_utf8(&streams[i].data).unwrap();
            match file {
                "Simple PDF 2.0 file.pdf" => {
                    assert!(text(0).contains("[4 6] 0 d"));
                    assert!(text(1).contains("(Hello World) Tj"));
                }
                "PDF 2.0 with offset start.pdf" => {
                    assert_eq!(pdf.physical(pdf.revisions()[0]), Ok(Physical(4904)));
                    assert_eq!(source.read(4904..4908, &c).unwrap(), b"xref");
                    assert!(text(0).contains("(This is a PDF 2.0 document) Tj"));
                }
                "PDF 2.0 via incremental save.pdf" => {
                    assert_eq!(
                        pdf.entry(6),
                        Some(Entry::Direct {
                            offset: Physical(4876),
                            generation: 0
                        })
                    );
                    assert!(text(0).contains("(PDF 2.0 Words Have Spacing) Tj"));
                }
                "PDF 2.0 UTF-8 string and annotation.pdf" => {
                    let form = pdf.stream((3, 0), &c).unwrap();
                    assert!(
                        std::str::from_utf8(&form.dictionary)
                            .unwrap()
                            .contains("/Subtype /Form")
                    );
                    assert!(
                        std::str::from_utf8(&form.data)
                            .unwrap()
                            .contains("100 200 300 36 re")
                    );
                }
                "pdf20-utf8-test.pdf" => {
                    assert!(text(0).contains("/Fm1 Do"));
                    assert_eq!(pdf.stream((19, 0), &c).unwrap().data.len(), 468 * 234 * 3);
                }
                "PDF 2.0 image with BPC.pdf" => {
                    assert!(text(0).contains("/Im2 Do"));
                    assert_eq!(pdf.stream((6, 0), &c), Err(Error::Unsupported));
                }
                "PDF 2.0 with page level output intent.pdf" => {
                    assert_eq!(pdf.stream((5, 0), &c).unwrap().data.len(), 432);
                    for id in [9, 10] {
                        assert_eq!(&pdf.stream((id, 0), &c).unwrap().data[36..40], b"acsp");
                    }
                }
                _ => unreachable!(),
            }
        }
    }
}
