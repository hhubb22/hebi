#[path = "support/pdf.rs"]
mod pdf;

use hebi::pdf::text::{Encoding, StructureKid, TextString, Xyz};
use hebi::pdf::{Bootstrap, Error, Limits};
use hebi::source::{ByteSource, Cancellation, MemorySource, ReadError};
use pdf::document;

const PAGES: &str = "<</Type/Pages/Count 1/Kids[3 0 R]>>";
const PAGE: &str = "<</Type/Page/Parent 2 0 R/StructParents 6>>";
const OUTLINES: &str = "<</Type/Catalog/Pages 2 0 R/Version/2.0/Outlines 4 0 R>>";
const STRUCTURE: &str = "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 4 0 R>>";

#[test]
fn pdf_syntax_precedes_text_encoding() {
    let token =
        b"(\\357\\273\\277(a)\\(\\)\\\\\\n\\r\\t\\b\\f\\z\\0\\77\\400\\\r\nX\\\nY\\\rZ\r\nM\rN)";
    let value = TextString::parse(token, (2, 0)).unwrap();
    assert_eq!(value.token, token);
    assert_eq!(value.encoding, Encoding::Utf8);
    assert_eq!(value.text, "(a)()\\\n\r\t\x08\x0cz\0?\0XYZ\nM\nN");
    assert_eq!(value.bytes, format!("\u{feff}{}", value.text).as_bytes());

    let value = TextString::parse(b"< 18 1B 80 93 94 96 9e e9\nA >", (2, 0)).unwrap();
    assert_eq!(value.encoding, Encoding::PdfDoc);
    assert_eq!(value.text, "˘˙•ﬁﬂŒžé€");
    assert_eq!(value.bytes.last(), Some(&0xa0));
    assert_eq!(TextString::parse(br"(\777)", (1, 7)).unwrap().text, "ÿ");
    assert_eq!(
        TextString::parse(b"<efbbbf41>", (1, 7)).unwrap().text,
        "ï»¿A"
    );
    assert_eq!(TextString::parse(b"<c3a9>", (2, 0)).unwrap().text, "Ã©");
}

#[test]
fn unicode_preserves_scalars_and_language_markers_only_in_bytes() {
    let token = b"<FE FF 001B 006A 0061 001B D83C DF08 FE0F 202A 0065 0301>";
    let value = TextString::parse(token, (1, 7)).unwrap();
    assert_eq!(value.encoding, Encoding::Utf16Be);
    assert!(value.bytes.starts_with(&[0xfe, 0xff, 0, 27]));
    assert_eq!(value.text, "🌈\u{fe0f}\u{202a}e\u{301}");
    let packed = TextString::parse(b"<FEFF 001B 656E 5553 001B 0041>", (2, 0)).unwrap();
    assert_eq!(packed.text, "A");
    let value = TextString::parse(br"(\357\273\277A\033enUS\033B\033fr\033C)", (2, 0)).unwrap();
    assert_eq!(value.text, "ABC");
    assert_eq!(value.bytes, b"\xef\xbb\xbfA\x1benUS\x1bB\x1bfr\x1bC");
}

#[test]
fn rejects_malformed_tokens_and_encoding_without_lossy_fallback() {
    for token in [
        "(",
        "(dangling\\",
        "(nested()",
        "(x)(y)",
        "(x\\)",
        "<aa",
        "<ag>",
        "<a%>",
        "<<>>",
        "/name",
        "<7f>",
        "<9f>",
        "<ad>",
        "<feff00>",
        "<feffd800>",
        "<feffdc00>",
        "<efbbbfef>",
        "<efbbbfc0af>",
        "<efbbbf1b656e>",
    ] {
        assert_eq!(
            TextString::parse(token.as_bytes(), (2, 0)),
            Err(Error::Invalid),
            "{token}"
        );
    }
}

#[test]
fn indirect_fields_keep_outline_hierarchy_native_destinations_and_version_override() {
    let source = document(&[
        OUTLINES,
        PAGES,
        PAGE,
        "<</First 5 0 R/Last 5 0 R>>",
        "<</Parent 4 0 R/Title 7 0 R/First 6 0 R/Last 6 0 R/Dest <ff00>>>",
        "<</Parent 5 0 R/Title <feff0042>/A <</S/GoTo/D 8 0 R>>>>",
        r"(\357\273\277A)",
        "[3 0 R/XYZ null -3.5 9 0 R]",
        "0",
        "<</Title 7 0 R/Subject <a0>/Keywords null>>",
    ]);
    let c = Cancellation::default();
    // Only the trailer changes, so all xref offsets remain valid.
    let bytes = source.read(0..source.size(), &c).unwrap();
    let pdf = String::from_utf8(bytes)
        .unwrap()
        .replace("/Root 1 0 R", "/Root 1 0 R/Info 10 0 R");
    let source = MemorySource::new(pdf.into_bytes());
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    assert_eq!(pdf.header_version(), (1, 7));
    let info = pdf.document_info(&c).unwrap().unwrap();
    assert_eq!(info.reference, (10, 0));
    assert_eq!(info.title.unwrap().text, "A");
    assert_eq!(info.subject.unwrap().text, "€");
    assert_eq!(info.keywords, None);
    let items = pdf.outlines(&c).unwrap();
    assert_eq!(items[0].title.encoding, Encoding::Utf8);
    let named = items[0].destination.as_ref().unwrap();
    assert_eq!(named.syntax, b"<ff00>");
    assert_eq!(named.xyz, None);
    let child = &items[0].children[0];
    assert_eq!(child.title.text, "B");
    assert_eq!(
        child.destination.as_ref().unwrap().xyz,
        Some(Xyz {
            page: (3, 0),
            left: None,
            top: Some(-3.5),
            zoom: Some(0.)
        })
    );
    assert_eq!(pdf.structure_tree(&c).unwrap(), None);
}

#[test]
fn parent_tree_must_confirm_the_marked_content_owner() {
    let c = Cancellation::default();
    for owner in ["5 0 R", "4 0 R", "null"] {
        let source = document(&[
            STRUCTURE,
            PAGES,
            PAGE,
            "<</Type/StructTreeRoot/ParentTree <</Kids[6 0 R]>>/K 5 0 R>>",
            "<</P 4 0 R/S/Figure/Alt (description)/K <</Type/MCR/Pg 3 0 R/MCID 1>>>>",
            "<</Nums[6 7 0 R]>>",
            &format!("[null {owner}]"),
        ]);
        let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
        let tree = pdf.structure_tree(&c);
        if owner != "5 0 R" {
            assert_eq!(tree, Err(Error::Invalid));
            continue;
        }
        let tree = tree.unwrap().unwrap();
        let StructureKid::Element(figure) = &tree.children[0] else {
            panic!()
        };
        assert_eq!(figure.actual_text, None);
        assert_eq!(figure.alt.as_ref().unwrap().text, "description");
        assert_eq!(
            figure.children,
            [StructureKid::MarkedContent {
                page: (3, 0),
                mcid: 1
            }]
        );
    }
}

#[test]
fn malformed_links_and_cycles_fail_in_their_own_traversal() {
    let c = Cancellation::default();
    for (item, error) in [
        ("/Title(x)/Next 5 0 R", Error::Cycle),
        ("/Title(x)/First 5 0 R", Error::Cycle),
        ("/Title 6 0 R", Error::Cycle),
        ("/Title <efbbbf80>", Error::Invalid),
        ("/Title (x)/Dest[3 1 R/XYZ 1 2 3]", Error::Invalid),
        ("/Title (x)/Dest[3 0 R/XYZ 1 2]", Error::Invalid),
        ("/Title (x)/Dest[3 0 R/XYZ 1 2 NaN]", Error::Invalid),
        ("", Error::Invalid),
    ] {
        let source = document(&[
            OUTLINES,
            PAGES,
            PAGE,
            "<</First 5 0 R>>",
            &format!("<</Parent 4 0 R{item}>>"),
            "7 0 R",
            "6 0 R",
        ]);
        let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
        assert_eq!(pdf.outlines(&c), Err(error), "{item}");
        assert_eq!(pdf.structure_tree(&c).unwrap(), None);
    }
    for (root, kid) in [
        ("/K[5 0 R]", "<</P 4 0 R/S/Document/K 5 0 R>>"),
        ("/ParentTree 5 0 R", "<</Kids[5 0 R]>>"),
    ] {
        let source = document(&[
            STRUCTURE,
            PAGES,
            PAGE,
            &format!("<</Type/StructTreeRoot{root}>>"),
            kid,
        ]);
        let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
        assert_eq!(pdf.structure_tree(&c), Err(Error::Cycle));
    }
}

#[test]
fn bound_depth_repeated_values_and_cancellation() {
    let c = Cancellation::default();
    let mut nodes = [OUTLINES, PAGES, PAGE, "<</First 5 0 R>>"]
        .map(str::to_owned)
        .to_vec();
    for id in 5..=70 {
        nodes.push(format!(
            "<</Parent {} 0 R/Title(x)/First {} 0 R>>",
            id - 1,
            id + 1
        ));
    }
    let source = document(&nodes.iter().map(String::as_str).collect::<Vec<_>>());
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    assert_eq!(pdf.outlines(&c), Err(Error::Limit));

    let source = document(&[
        "<</Type/Catalog/Pages 2 0 R>>",
        PAGES,
        "<</Type/Page/Parent 2 0 R/Annots 4 0 R>>",
        "[5 0 R 5 0 R 5 0 R 5 0 R 5 0 R 5 0 R 5 0 R 5 0 R]",
        "<</Subtype/Text/Rect[0 1 4 9]/T (note)/Contents 6 0 R>>",
        &format!("({})", "x".repeat(100)),
    ]);
    for limits in [
        Limits {
            entries: 7,
            ..Limits::default()
        },
        Limits {
            decoded_bytes: 512,
            ..Limits::default()
        },
    ] {
        let pdf = Bootstrap::open(&source, &c, limits).unwrap();
        assert_eq!(pdf.page_annotations((3, 0), &c), Err(Error::Limit));
    }
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    let notes = pdf.page_annotations((3, 0), &c).unwrap();
    assert_eq!(notes.len(), 8);
    assert_eq!(notes[0].title.as_ref().unwrap().text, "note");
    c.cancel();
    assert_eq!(
        pdf.page_annotations((3, 0), &c),
        Err(Error::Read(ReadError::Cancelled))
    );
}

fn example(name: &str, cancel: &Cancellation) -> MemorySource {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_PDF_EXAMPLES").unwrap());
    MemorySource::from_file(dir.join(name), 1 << 20, cancel).unwrap()
}

fn assert_utf8(value: &TextString, expected: &str) {
    assert_eq!(value.encoding, Encoding::Utf8);
    assert_eq!(value.text, expected);
    assert_eq!(value.bytes, format!("\u{feff}{expected}").as_bytes());
}

// PDF Association, pdf20examples c20f2c1, CC BY-SA 4.0; see docs/m1-fixtures.md.
#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn utf8_annotation_without_a_structure_tree() {
    let c = Cancellation::default();
    let source = example("PDF 2.0 UTF-8 string and annotation.pdf", &c);
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    let page = pdf.page_tree(&c).unwrap().page(0, &c).unwrap();
    assert_eq!(page.reference, (5, 0));
    let notes = pdf.page_annotations(page.reference, &c).unwrap();
    assert_eq!(notes.len(), 1);
    let note = &notes[0];
    assert_eq!(note.reference, Some((2, 0)));
    assert_eq!(note.page, page.reference);
    assert_eq!(note.subtype, b"/Highlight");
    assert_eq!(note.rect, [100., 200., 400., 236.]);
    assert_eq!(
        note.quads,
        [[[100., 200.], [400., 200.], [400., 236.], [100., 236.]]]
    );
    assert_eq!(note.normal_appearance, Some((3, 0)));
    assert_utf8(note.contents.as_ref().unwrap(), "ไฮไลต์ข้อความ");
    assert!(pdf.outlines(&c).unwrap().is_empty());
    assert_eq!(pdf.document_info(&c).unwrap(), None);
    assert_eq!(pdf.structure_tree(&c).unwrap(), None);
}

#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn utf8_document_outline_and_figure() {
    let c = Cancellation::default();
    let source = example("pdf20-utf8-test.pdf", &c);
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    let page = pdf.page_tree(&c).unwrap().page(0, &c).unwrap();
    assert_eq!(page.reference, (12, 0));
    let info = pdf.document_info(&c).unwrap().unwrap();
    assert_eq!(info.reference, (2, 0));
    assert_utf8(&info.title.unwrap(), "表ポあA鷗ŒéＢ逍Üßªąñ丂㐀𠀀");
    assert_utf8(&info.author.unwrap(), "Peter Wyatt");
    let items = pdf.outlines(&c).unwrap();
    assert_eq!(items.len(), 3);
    assert!(items[0].title.token.starts_with(br"(\357\273\277"));
    for (item, (id, top, label)) in items.iter().zip([
        (9, 769., "PDF 2.0 with UTF-8 test file"),
        (10, 717., "\u{202a}\u{202a}test\u{202a}"),
        (11, 736., "🌈\u{fe0f}\n"),
    ]) {
        assert_eq!(item.reference, (id, 0));
        assert_utf8(&item.title, label);
        let dest = item.destination.as_ref().unwrap();
        assert_eq!(
            dest.syntax,
            format!("[ 12 0 R /XYZ 69 {top} 0 ]").as_bytes()
        );
        assert_eq!(
            dest.xyz,
            Some(Xyz {
                page: page.reference,
                left: Some(69.),
                top: Some(top),
                zoom: Some(0.)
            })
        );
    }
    let tree = pdf.structure_tree(&c).unwrap().unwrap();
    assert_eq!(tree.reference, (7, 0));
    assert_eq!(tree.parent_tree, Some((14, 0)));
    let [StructureKid::Element(doc)] = tree.children.as_slice() else {
        panic!()
    };
    assert_eq!(doc.reference, (13, 0));
    assert_eq!(doc.role, b"/Document");
    assert_eq!(doc.children.len(), 5);
    let StructureKid::Element(figure) = &doc.children[4] else {
        panic!()
    };
    assert_eq!(figure.reference, (24, 0));
    assert_eq!(figure.role, b"/Figure");
    assert_eq!(figure.page, Some(page.reference));
    assert_eq!(
        figure.children,
        [StructureKid::MarkedContent {
            page: page.reference,
            mcid: 4
        }]
    );
    assert_utf8(
        figure.actual_text.as_ref().unwrap(),
        "PDF Association logo with UTF-8 via ActualText",
    );
    assert_utf8(
        figure.alt.as_ref().unwrap(),
        "PDF Association logo with UTF-8 AltText",
    );
    let contents = pdf.page_contents(page.reference, &c).unwrap();
    assert_eq!(contents[0].reference, (15, 0));
    let stream = std::str::from_utf8(&contents[0].data).unwrap();
    let (_, marked) = stream.split_once("/MCID 4 >> BDC").unwrap();
    assert!(marked.split_once("EMC").unwrap().0.contains("/Im0 Do"));
}

#[test]
fn structure_tree_caches_page_and_form_struct_parents_reads() {
    let page_count: u32 = 20;
    let mcids_per_page: u32 = 60;
    let form_mcids: u32 = 60;
    let padding = "x".repeat(1024);

    // 1: Catalog, 2: Pages, 3: StructTreeRoot, 4: ParentTree, 5: Form XObject, 6: Form StructElem
    // For each page p in 0..page_count:
    //   page_obj = 7 + p * 2
    //   elem_obj = 7 + p * 2 + 1
    let page_id = |p: u32| 7 + p * 2;
    let elem_id = |p: u32| 7 + p * 2 + 1;

    let mut page_kids = String::new();
    let mut root_kids = String::from("6 0 R ");
    let mut nums = String::new();
    for p in 0..page_count {
        page_kids.push_str(&format!("{} 0 R ", page_id(p)));
        root_kids.push_str(&format!("{} 0 R ", elem_id(p)));
        nums.push_str(&format!("{p} ["));
        for _ in 0..mcids_per_page {
            nums.push_str(&format!("{} 0 R ", elem_id(p)));
        }
        nums.push_str("] ");
    }
    nums.push_str(&format!("{page_count} ["));
    let mut form_k = String::new();
    for m in 0..form_mcids {
        nums.push_str("6 0 R ");
        form_k.push_str(&format!("<</Type/MCR/Stm 5 0 R/MCID {m}>>"));
    }
    nums.push(']');

    let mut objects: Vec<String> = vec![
        "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 3 0 R>>".into(),
        format!("<</Type/Pages/Count {page_count}/Kids[{page_kids}]>>"),
        format!("<</Type/StructTreeRoot/ParentTree 4 0 R/K[{root_kids}]>>"),
        format!("<</Nums[{nums}]>>"),
        format!(
            "<</Length 0/Subtype/Form/StructParents {page_count}/Pad({padding})>>\nstream\n\nendstream"
        ),
        format!(
            "<</Type/StructElem/P 3 0 R/S/Sect/Pg {} 0 R/K[{form_k}]>>",
            page_id(0)
        ),
    ];

    let mcids: String = (0..mcids_per_page)
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    for p in 0..page_count {
        objects.push(format!(
            "<</Type/Page/Parent 2 0 R/StructParents {p}/Pad({padding})>>"
        ));
        objects.push(format!(
            "<</Type/StructElem/P 3 0 R/S/P/Pg {} 0 R/K[{mcids}]>>",
            page_id(p)
        ));
    }

    let refs: Vec<&str> = objects.iter().map(String::as_str).collect();
    let source = document(&refs);
    let c = Cancellation::default();
    // Without per-ObjectRef caching, 1,260 MCIDs * ~1 KiB > 1.2 MiB would exceed
    // a 256 KiB decoded_bytes budget. With caching, each page and Form is charged once.
    let limits = Limits {
        decoded_bytes: 256 * 1024,
        ..Limits::default()
    };
    let pdf = Bootstrap::open(&source, &c, limits).unwrap();
    let tree = pdf.structure_tree(&c).unwrap().unwrap();
    assert_eq!(tree.children.len(), page_count as usize + 1);
    let StructureKid::Element(form_elem) = &tree.children[0] else {
        panic!("expected form structure element");
    };
    assert_eq!(form_elem.children.len(), form_mcids as usize);
    assert_eq!(
        form_elem.children[0],
        StructureKid::FormContent {
            page: (page_id(0), 0),
            stream: (5, 0),
            mcid: 0,
        }
    );

    // Invalid /Type != /Page and /Subtype != /Form are still rejected on first read.
    let bad_page = document(&[
        STRUCTURE,
        PAGES,
        "<</Type/NotPage/Parent 2 0 R/StructParents 6>>",
        "<</Type/StructTreeRoot/ParentTree<</Nums[6 [5 0 R]]>>/K 5 0 R>>",
        "<</P 4 0 R/S/P/Pg 3 0 R/K 0>>",
    ]);
    let pdf = Bootstrap::open(&bad_page, &c, Limits::default()).unwrap();
    assert_eq!(pdf.structure_tree(&c), Err(Error::Invalid));

    let bad_form = document(&[
        STRUCTURE,
        PAGES,
        PAGE,
        "<</Type/StructTreeRoot/ParentTree<</Nums[7 [5 0 R]]>>/K 5 0 R>>",
        "<</P 4 0 R/S/P/Pg 3 0 R/K<</Type/MCR/Stm 6 0 R/MCID 0>>>>",
        "<</Length 0/Subtype/Image/StructParents 7>>\nstream\n\nendstream",
    ]);
    let pdf = Bootstrap::open(&bad_form, &c, Limits::default()).unwrap();
    assert_eq!(pdf.structure_tree(&c), Err(Error::Unsupported));
}
