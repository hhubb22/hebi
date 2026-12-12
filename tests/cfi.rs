#[path = "../examples/web/cfi_fixture.rs"]
mod fixture;

use fixture::{epub, mount};
use hebi::{
    epub::{Container, Error, cfi::Index, chapter, publication::Publication},
    locator::{Anchor, Bias, EpubPoint, Identity, Locator, Record, Resolution, Revision, Unit},
    source::{Cancellation, MemorySource, ReadError},
};

const BODY: &str =
    r#"<script>not text</script><p id="a,[]^">左&#x1F319;<!-- split -->Blue <em>moon</em>右</p>"#;

fn id(token: &str) -> Identity {
    Identity {
        document_id: "sky".into(),
        revision: Revision::Stable(token.into()),
    }
}

fn open<T>(bytes: Vec<u8>, test: impl FnOnce(&Publication<'_, '_>, &Cancellation) -> T) -> T {
    let source = MemorySource::new(bytes);
    let cancel = Cancellation::default();
    let container = Container::open(&source, Default::default(), &cancel).unwrap();
    let publication = Publication::open(&container, &cancel).unwrap();
    test(&publication, &cancel)
}

fn select(index: &Index<'_>, quote: &str) -> Locator {
    let at = index.text().find(quote).unwrap();
    let start = index.point(at, Bias::After).unwrap();
    let end = index.point(at + quote.len(), Bias::Before).unwrap();
    let anchor = index.anchor(&start, Some(&end)).unwrap();
    index.locator(id("v1"), anchor, true).unwrap()
}

#[test]
fn opf_and_source_steps_differ_from_dom_paths() {
    open(epub(BODY, true), |book, cancel| {
        let saved = mount(book, 1, |ch| {
            let index = Index::new(book, ch, cancel).unwrap();
            assert_eq!(index.text(), "左🌙Blue moon右");
            assert!(index.point(4, Bias::After).is_none());
            let loc = select(&index, "Blue moon");
            let Anchor::Epub {
                cfi,
                start,
                end: Some(end),
            } = &loc.anchor
            else {
                panic!()
            };
            assert_eq!(
                cfi,
                "epubcfi(/6[order]/4[main]!/4/4[a^,^[^]^^],/1:3,/2/1:4)"
            );
            assert_eq!(index.parse(cfi).unwrap(), loc.anchor);
            assert_eq!(start.occurrence, 1);
            assert_eq!(start.resource, "OPS/ch 1.xhtml");
            assert_eq!(start.node_path, [3, 1, 2]);
            assert_eq!(
                (start.offset, start.unit, start.bias),
                (0, Unit::Utf16CodeUnit, Bias::After)
            );
            assert_eq!(end.node_path, [3, 1, 3, 0]);
            assert_eq!((end.offset, end.bias), (4, Bias::Before));
            let before = index.point("左🌙".len(), Bias::Before).unwrap();
            assert_eq!(before.node_path, [3, 1, 0]);
            assert_eq!(before.offset, 3);
            let point = index.anchor(&before, None).unwrap();
            assert_eq!(
                index.parse("epubcfi(/6[order]/4[main]!/4/4[a^,^[^]^^]/1:3[;s=b])"),
                Some(point)
            );
            let short = "epubcfi(/6/4!/4/4,/1:1,/1:3)";
            let imported = index
                .locator(id("v1"), index.parse(short).unwrap(), true)
                .unwrap();
            assert_eq!(imported.context.as_ref().unwrap().quote, "🌙");
            let Record::V1(reopened) = Locator::decode(&imported.encode().unwrap()).unwrap() else {
                panic!()
            };
            assert!(matches!(reopened.anchor, Anchor::Epub{ cfi, .. } if cfi == short));
            assert!(
                matches!(select(&index, "moon").anchor, Anchor::Epub { cfi, .. } if cfi.ends_with("/2/1,:0,:4)"))
            );
            loc
        });
        mount(book, 0, |ch| {
            let index = Index::new(book, ch, cancel).unwrap();
            assert!(index.locator(id("v1"), saved.anchor, false).is_none());
            assert!(
                matches!(select(&index, "Blue moon").anchor, Anchor::Epub{ cfi, .. } if cfi.starts_with("epubcfi(/6[order]/2!"))
            );
        });
    });
}

#[test]
fn sidecar_can_omit_but_not_contradict_point_affinity() {
    open(epub(BODY, false), |book, cancel| {
        mount(book, 0, |ch| {
            let index = Index::new(book, ch, cancel).unwrap();
            let at = index.point("左🌙".len(), Bias::Before).unwrap();
            let mut record = index
                .locator(id("v1"), index.anchor(&at, None).unwrap(), false)
                .unwrap();
            assert!(record.context.is_none());
            let Anchor::Epub { cfi, .. } = &mut record.anchor else {
                panic!()
            };
            *cfi = "epubcfi(/6/2!/4/4/1:3)".into();
            let hits = book
                .cfi_candidates(&record, &record.identity, cancel)
                .unwrap();
            assert_eq!(
                record.resolve(&record.identity, &hits),
                Resolution::Exact(&record.anchor)
            );
            let Anchor::Epub { cfi, .. } = &mut record.anchor else {
                panic!()
            };
            *cfi = "epubcfi(/6/2!/4/4/1:3[;s=a])".into();
            assert!(
                book.cfi_candidates(&record, &record.identity, cancel)
                    .unwrap()
                    .is_empty()
            );
        });
    });
}

#[test]
fn reject_unknown_or_unverifiable_forms_and_mismatched_fields() {
    open(epub(BODY, true), |book, cancel| {
        mount(book, 1, |ch| {
            let index = Index::new(book, ch, cancel).unwrap();
            assert!(index.parse("epubcfi(/6/4!/4/4/1:1)").is_some());
            for bad in [
                "/4/4!/4/4/1:1",
                "/6/2!/4/4/1:1",
                "/6/4[c]!/4/4/1:1",
                "/6/4!/4/4[wrong]/1:1",
                "/6/4!/4/4[a^x]/1:1",
                "/6/4!/4/4/1:2",
                "/6/4!/4/4/1:9",
                "/6/4!/4/4/1:01",
                "/6/4!/4/4/1:1~3",
                "/6/4!/4/4/1:1@1:2",
                "/6/4!/4/4/1:1[;s=c]",
                "/6/4!/4/4/1:1[guess]",
                "/6/4!/4/4/1:1[;s=b]x",
                "/6/4!/4/4:0",
                "/6/4!/4/4/1:0!/2/1:0",
                "/6/4!/4/2/1:0",
                "/6/4!/4/4,/1:1[;s=a],/1:3",
                "/6/4!/4/4/1,:3,:1",
                "/6/4!/4/4/1,:1,:1",
                "/6/4!/4/4/1:4294967296",
            ] {
                assert!(index.parse(&format!("epubcfi({bad})")).is_none(), "{bad}");
            }
            let saved = select(&index, "Blue moon");
            let corruptions: [fn(&mut EpubPoint); 6] = [
                |p| p.occurrence = 0,
                |p| p.resource.push('x'),
                |p| p.node_path.push(0),
                |p| p.unit = Unit::UnicodeScalar,
                |p| p.offset += 1,
                |p| {
                    p.bias = if p.bias == Bias::After {
                        Bias::Before
                    } else {
                        Bias::After
                    }
                },
            ];
            for corrupt in corruptions {
                for last in [false, true] {
                    let mut bad = saved.clone();
                    let Anchor::Epub { start, end, .. } = &mut bad.anchor else {
                        panic!()
                    };
                    corrupt(if last { end.as_mut().unwrap() } else { start });
                    assert!(index.locator(id("v1"), bad.anchor.clone(), true).is_none());
                    assert!(
                        book.cfi_candidates(&bad, &id("v1"), cancel)
                            .unwrap()
                            .is_empty()
                    );
                }
            }
        })
    });
}

#[test]
fn reopen_from_bytes_then_relocate_only_verified_unique_context() {
    let original = epub(BODY, true);
    let wire = open(original.clone(), |book, cancel| {
        mount(book, 1, |ch| {
            select(&Index::new(book, ch, cancel).unwrap(), "Blue moon")
                .encode()
                .unwrap()
        })
    });
    let Record::V1(saved) = Locator::decode(&wire).unwrap() else {
        panic!()
    };
    open(original, |book, cancel| {
        let candidates = book.cfi_candidates(&saved, &id("v1"), cancel).unwrap();
        assert_eq!(
            saved.resolve(&id("v1"), &candidates),
            Resolution::Exact(&saved.anchor)
        );
        cancel.cancel();
        assert_eq!(
            book.cfi_candidates(&saved, &id("v1"), cancel),
            Err(chapter::Error::Epub(Error::Source(ReadError::Cancelled)))
        );
    });
    let moved = "<p>new</p><div>左🌙Bl<span>ue mo</span>on右</div>";
    let target = id("v2");
    let lookup = |body: &str, repeat| {
        open(epub(body, repeat), |book, cancel| {
            book.cfi_candidates(&saved, &target, cancel).unwrap()
        })
    };
    let one = lookup(moved, false);
    assert!(
        matches!(saved.resolve(&target, &one), Resolution::Relocated(Anchor::Epub { start, end: Some(end), .. })
        if start.occurrence == 0 && start.node_path == [3,1,0] && start.offset == 3 && end.offset == 2)
    );
    assert_eq!(
        saved.resolve(&target, &lookup(moved, true)),
        Resolution::Ambiguous
    );
    assert_eq!(
        saved.resolve(&target, &lookup(&moved.repeat(2), false)),
        Resolution::Ambiguous
    );
    assert_eq!(
        saved.resolve(&target, &lookup(&moved.replace('右', "北"), false)),
        Resolution::Missing
    );
    assert_eq!(
        saved.resolve(&target, &lookup("<p>absent</p>", false)),
        Resolution::Missing
    );
}

#[test]
fn relocation_keeps_point_affinity_and_counts_overlapping_matches() {
    let (point, range) = open(epub("<p>aaa</p>", false), |book, cancel| {
        mount(book, 0, |ch| {
            let index = Index::new(book, ch, cancel).unwrap();
            let at = index.point(1, Bias::Before).unwrap();
            let point = index
                .locator(id("v1"), index.anchor(&at, None).unwrap(), true)
                .unwrap();
            (point, select(&index, "aaa"))
        })
    });
    let target = id("v2");
    open(epub("<p>xaaa</p>", false), |book, cancel| {
        let hits = book.cfi_candidates(&point, &target, cancel).unwrap();
        assert!(
            matches!(point.resolve(&target, &hits), Resolution::Relocated(Anchor::Epub { start, end: None, .. })
            if start.offset == 2 && start.bias == Bias::Before)
        );
        let mut no_context = point.clone();
        no_context.context = None;
        assert!(
            book.cfi_candidates(&no_context, &target, cancel)
                .unwrap()
                .is_empty()
        );
    });
    open(epub("<p>aaaa</p>", false), |book, cancel| {
        let hits = book.cfi_candidates(&range, &target, cancel).unwrap();
        assert_eq!(range.resolve(&target, &hits), Resolution::Ambiguous);
    });
}

#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to the packaged W3C examples"]
fn m1_source_ranges_reopen_from_four_w3c_books() {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_EPUB_EXAMPLES").unwrap());
    let inputs: serde_json::Value =
        serde_json::from_str(include_str!("../scripts/m1.json")).unwrap();
    let mut count = 0;
    for case in ["rtl", "writing", "orientation", "font"] {
        let sample = &inputs["cases"][case];
        let file = dir.join(sample["file"].as_str().unwrap());
        for range in sample["anchors"].as_array().unwrap() {
            let occurrence = range["occurrence"].as_u64().unwrap() as u32;
            let wire = open(std::fs::read(&file).unwrap(), |book, cancel| {
                mount(book, occurrence as usize, |ch| {
                    let index = Index::new(book, ch, cancel).unwrap();
                    let point = |field: &str, bias| {
                        let mut path: Vec<u32> =
                            serde_json::from_value(range[field].clone()).unwrap();
                        EpubPoint {
                            occurrence,
                            resource: ch.path.clone(),
                            offset: path.pop().unwrap().into(),
                            node_path: path,
                            unit: Unit::Utf16CodeUnit,
                            bias,
                        }
                    };
                    let a = point("start", Bias::After);
                    let b = point("end", Bias::Before);
                    let anchor = index.anchor(&a, Some(&b)).unwrap();
                    let saved = index.locator(id(case), anchor, true).unwrap();
                    // The manifest displays a paragraph break without XHTML indentation.
                    let raw = &saved.context.as_ref().unwrap().quote;
                    let display = raw
                        .lines()
                        .map(str::trim_start)
                        .collect::<Vec<_>>()
                        .join("\n");
                    assert_eq!(display, range["text"]);
                    saved.encode().unwrap()
                })
            });
            open(std::fs::read(&file).unwrap(), |book, cancel| {
                let Record::V1(saved) = Locator::decode(&wire).unwrap() else {
                    panic!()
                };
                let hits = book.cfi_candidates(&saved, &id(case), cancel).unwrap();
                assert_eq!(
                    saved.resolve(&id(case), &hits),
                    Resolution::Exact(&saved.anchor)
                );
            });
            count += 1;
        }
    }
    assert_eq!(count, 20);
}
