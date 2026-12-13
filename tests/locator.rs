use hebi::locator::*;
use hebi::source::{Cancellation, MemorySource};

fn identity(version: &str) -> Identity {
    Identity {
        document_id: "书📚".into(),
        revision: Revision::Stable(version.into()),
    }
}
fn locator(anchor: Anchor) -> Locator {
    Locator {
        identity: identity("v1"),
        anchor,
        context: Some(Context {
            prefix: "左".into(),
            quote: "e\u{301} 📚".into(),
            suffix: "右".into(),
        }),
    }
}
fn epub(occurrence: u32) -> Locator {
    locator(Anchor::Epub {
        cfi: format!("epubcfi(/6/{}!/4/2/1:0)", (occurrence + 1) * 2),
        start: EpubPoint {
            occurrence,
            resource: "EPUB/content_001.xhtml".into(),
            node_path: vec![3, 1, 0],
            unit: Unit::Utf16CodeUnit,
            offset: 0,
            bias: Bias::After,
        },
        end: None,
    })
}
fn pdf(page: u32) -> Locator {
    locator(Anchor::Pdf {
        start: PdfPoint {
            page: (page, 0),
            destination: Some(vec![0, 255, b'(', b')']),
            quads: vec![[
                [-0.0, 0.1],
                [f64::from_bits(1), -2.3],
                [f64::MAX, 1e-7],
                [4., 5.],
            ]],
            structure: Some((24, 0)),
            mcid: Some((Scope::Form((33, 2)), 7)),
            glyph: Some(((9, 1), 11)),
        },
        end: None,
    })
}
fn roundtrip(value: &Locator) {
    let bytes = value.encode().unwrap();
    let Record::V1(recovered) = Locator::decode(&bytes).unwrap() else {
        panic!("unexpected version")
    };
    assert_eq!(&*recovered, value);
    assert_eq!(recovered.encode().unwrap(), bytes);
}

#[test]
fn epub_point_and_range_preserve_opaque_cfi_and_source_units() {
    for unit in [
        Unit::Utf16CodeUnit,
        Unit::Utf8Byte,
        Unit::UnicodeScalar,
        Unit::ChildIndex,
    ] {
        let mut record = epub(1);
        roundtrip(&record);
        let Anchor::Epub { cfi, start, end } = &mut record.anchor else {
            unreachable!()
        };
        *cfi = "epubcfi(/6/4!/4/2,/1:0[甲^,乙,;s=a],/1:2)".into();
        *end = Some(EpubPoint {
            unit,
            bias: Bias::Before,
            offset: u64::MAX,
            ..start.clone()
        });
        roundtrip(&record);
    }
}

#[test]
fn pdf_coordinates_preserve_bits_generations_and_binary_destinations() {
    let mut record = pdf(1);
    roundtrip(&record);
    let Anchor::Pdf { start, end } = &mut record.anchor else {
        unreachable!()
    };
    *end = Some(PdfPoint {
        page: (27, 65534),
        mcid: Some((Scope::Page, 7)),
        destination: None,
        ..start.clone()
    });
    roundtrip(&record);
    let bytes = record.encode().unwrap();
    let Record::V1(recovered) = Locator::decode(&bytes).unwrap() else {
        unreachable!()
    };
    let Anchor::Pdf { start, .. } = recovered.anchor else {
        unreachable!()
    };
    assert_eq!(start.quads[0][0][0].to_bits(), (-0.0f64).to_bits());
}

#[test]
fn stable_identity_and_verified_anchor_win_before_context() {
    use Resolution::*;
    for make in [epub, pdf] {
        let saved = make(1);
        let mut moved = make(2);
        let mut other = make(3);
        assert_eq!(saved.resolve(&saved.identity, []), Missing);
        assert_eq!(
            saved.resolve(&saved.identity, [&moved, &other, &saved]),
            Exact(&saved.anchor)
        );
        let target = identity("v2");
        assert_eq!(saved.resolve(&target, [&saved]), Missing);
        moved.identity = target.clone();
        other.identity = target.clone();
        assert_eq!(
            saved.resolve(&target, [&moved, &moved]),
            Relocated(&moved.anchor)
        );
        assert_eq!(saved.resolve(&target, [&moved, &other]), Ambiguous);
        assert_eq!(saved.resolve(&target, [&other, &moved]), Ambiguous);
        moved.context.as_mut().unwrap().suffix = "changed".into();
        assert_eq!(saved.resolve(&target, [&moved]), Missing);
        other.identity.document_id = "unrelated".into();
        assert_eq!(saved.resolve(&other.identity, [&other]), Missing);
    }
}

#[test]
fn context_is_optional_but_native_ids_alone_cannot_bridge_revisions() {
    use Resolution::*;
    let mut saved = epub(1);
    assert_eq!(saved.resolve(&saved.identity, [&pdf(1)]), Missing);
    saved.context = None;
    roundtrip(&saved);
    assert_eq!(
        saved.resolve(&saved.identity, [&saved]),
        Exact(&saved.anchor)
    );
    let mut identical = saved.clone();
    identical.identity = identity("v2");
    assert_eq!(saved.resolve(&identical.identity, [&identical]), Missing);
    saved.identity.revision = Revision::Temporary("snapshot".into());
    assert_eq!(saved.resolve(&saved.identity, [&saved]), Missing);
}

#[test]
fn reject_malformed_v1_and_retain_unknown_versions_without_parsing() {
    let bytes = b"HLOC\x02\x01\x00\xff";
    assert_eq!(
        Locator::decode(bytes),
        Ok(Record::Unknown {
            version: 258,
            bytes
        })
    );
    let mut encoded = epub(0).encode().unwrap();
    for len in 0..encoded.len() {
        assert_eq!(Locator::decode(&encoded[..len]), Err(Error::Invalid));
    }
    encoded.push(b'!');
    assert_eq!(Locator::decode(&encoded), Err(Error::Invalid));
    assert_eq!(Locator::decode(b"XLOC\x01\x00{}"), Err(Error::Invalid));
    assert_eq!(
        Locator::decode(&vec![0; MAX_BYTES + 1]),
        Err(Error::TooLarge)
    );
    let mut record = pdf(1);
    record.identity.document_id = "x".repeat(MAX_BYTES);
    assert_eq!(record.encode(), Err(Error::TooLarge));
    let mut bad = pdf(1);
    if let Anchor::Pdf { start, .. } = &mut bad.anchor {
        start.quads[0][0][0] = f64::NAN;
    }
    assert_eq!(bad.encode(), Err(Error::Invalid));
    assert_eq!(pdf(0).encode(), Err(Error::Invalid));
    let bytes = serde_json::to_vec(&pdf(0)).unwrap();
    assert_eq!(
        Locator::decode(&[b"HLOC\x01\x00".as_slice(), &bytes].concat()),
        Err(Error::Invalid)
    );
    for invalid in [
        "",
        "a\\b.xhtml",
        "/a.xhtml",
        "a/",
        "a//b.xhtml",
        ".",
        "..",
        "a/./b.xhtml",
        "a/../b.xhtml",
    ] {
        let mut bad_start = epub(0);
        if let Anchor::Epub { start, .. } = &mut bad_start.anchor {
            start.resource = invalid.into();
        }
        assert_eq!(bad_start.encode(), Err(Error::Invalid), "{invalid}");

        let mut bad_end = epub(0);
        if let Anchor::Epub { start, end, .. } = &mut bad_end.anchor {
            let mut end_point = start.clone();
            end_point.resource = invalid.into();
            *end = Some(end_point);
        }
        assert_eq!(bad_end.encode(), Err(Error::Invalid), "{invalid}");
    }
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to the packaged W3C examples"]
fn rtl_spine_roundtrips_in_logical_order() {
    use hebi::epub::{Container, publication::Publication};
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_EPUB_EXAMPLES").unwrap());
    let c = Cancellation::default();
    let src =
        MemorySource::from_file(dir.join("pkg-spine-progression_rtl.epub"), 64 << 20, &c).unwrap();
    let book = Container::open(&src, Default::default(), &c).unwrap();
    let publication = Publication::open(&book, &c).unwrap();
    assert_eq!(publication.reading_order().count(), 4);
    for item in publication.reading_order() {
        let mut saved = epub(item.id.0.try_into().unwrap());
        saved.context = None;
        if let Anchor::Epub { start, .. } = &mut saved.anchor {
            start.resource = publication.resource(item.id).unwrap().path.clone();
        }
        roundtrip(&saved);
    }
}

#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association examples"]
fn native_xyz_destinations_on_one_page_stay_distinct() {
    use hebi::pdf::Bootstrap;
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_PDF_EXAMPLES").unwrap());
    let c = Cancellation::default();
    let src = MemorySource::from_file(dir.join("pdf20-utf8-test.pdf"), 1 << 20, &c).unwrap();
    let book = Bootstrap::open(&src, &c, Default::default()).unwrap();
    let page = book.page_tree(&c).unwrap().page(0, &c).unwrap();
    let mut records = Vec::new();
    for (object, y) in [(9, 769), (10, 717), (11, 736)] {
        let dst = format!("[ 12 0 R /XYZ 69 {y} 0 ]").into_bytes();
        assert!(
            book.object((object, 0), &c)
                .unwrap()
                .windows(dst.len())
                .any(|s| s == dst)
        );
        let saved = Locator {
            identity: identity("v1"),
            context: None,
            anchor: Anchor::Pdf {
                start: PdfPoint {
                    page: page.reference,
                    destination: Some(dst),
                    quads: vec![],
                    structure: None,
                    glyph: None,
                    mcid: None,
                },
                end: None,
            },
        };
        roundtrip(&saved);
        assert!(!records.contains(&saved));
        records.push(saved);
    }
}

#[test]
fn v1_wire_remains_readable() {
    let body=br#"{"identity":{"document_id":"d","revision":{"Stable":"v"}},"anchor":{"Epub":{"cfi":"epubcfi(/6/2!/4/2/1:0)","start":{"occurrence":0,"resource":"EPUB/content_001.xhtml","node_path":[3,1,0],"offset":0,"unit":"Utf16CodeUnit","bias":"After"},"end":null}},"context":null}"#;
    let wire = [b"HLOC\x01\x00".as_slice(), body].concat();
    let mut sample = epub(0);
    sample.identity = Identity {
        document_id: "d".into(),
        revision: Revision::Stable("v".into()),
    };
    sample.context = None;
    assert_eq!(sample.encode().unwrap(), wire);
    assert_eq!(
        Locator::decode(&wire).unwrap(),
        Record::V1(Box::new(sample))
    );
}

#[test]
fn a_quote_cannot_collapse_a_range_to_a_point() {
    let mut saved = epub(0);
    let point = saved.clone();
    if let Anchor::Epub { start, end, .. } = &mut saved.anchor {
        *end = Some(EpubPoint {
            offset: 3,
            ..start.clone()
        });
    }
    assert_eq!(
        saved.resolve(&point.identity, [&point]),
        Resolution::Missing
    );
}

#[test]
fn pdf_page_constructors_populate_default_page_anchor() {
    let point = PdfPoint::page((7, 2));
    assert_eq!(
        point,
        PdfPoint {
            page: (7, 2),
            destination: None,
            quads: Vec::new(),
            structure: None,
            mcid: None,
            glyph: None,
        }
    );
    let anchor = Anchor::pdf_page((7, 2));
    assert_eq!(
        anchor,
        Anchor::Pdf {
            start: point,
            end: None,
        }
    );
    roundtrip(&Locator {
        identity: identity("v1"),
        anchor,
        context: None,
    });
}
