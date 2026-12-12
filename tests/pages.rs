#[path = "support/pdf.rs"]
mod pdf;

use hebi::pdf::{Bootstrap, Error, Limits, Logical, Physical};
use hebi::source::{Cancellation, MemorySource, ReadError};
use pdf::document;

const CATALOG: &str = "<</Type/Catalog/Pages 2 0 R/Version/1.4>>";
const CHILD: &str = "<</Type/Page/Parent 2 0 R>>";

#[test]
fn lazy_selection_inheritance_and_sibling_isolation() {
    let source = document(&[
        CATALOG,
        "<</Type/Pages/Count 2/Kids 6 0 R/MediaBox 7 0 R/Rotate -90/Resources 8 0 R/UserUnit 42>>",
        "<</Type/Pages/Parent 2 0 R/Count 1/Kids[4 0 R]/CropBox[0 1 100 200]/Rotate 180>>",
        "<</Type/Page/Parent 3 0 R/Resources<<>>/Rotate null/UserUnit 11 0 R>>",
        CHILD,
        "[3 0 R 5 0 R]",
        "[0 -1 9 0 R 841.92]",
        "<</Font 10 0 R>>",
        "595.32",
        "malformed unused font object",
        "1.5",
    ]);
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    assert_eq!(pdf.object((9, 0), &cancel).unwrap(), b"595.32");
    assert_eq!(pdf.object((9, 1), &cancel), Err(Error::Invalid));
    let tree = pdf.page_tree(&cancel).unwrap();
    assert_eq!(tree.page_count(), 2);
    assert_eq!(tree.effective_version(), (1, 7));
    let second = tree.page(1, &cancel).unwrap();
    assert_eq!(second.reference, (5, 0));
    assert_eq!(second.media_box, [0.0, -1.0, 595.32, 841.92]);
    assert_eq!(second.crop_box, second.media_box);
    assert_eq!(second.rotation, 270);
    assert_eq!(second.resources, b"<</Font 10 0 R>>");
    assert_eq!(second.user_unit, 1.0);
    let first = tree.page(0, &cancel).unwrap();
    assert_eq!(first.reference, (4, 0));
    assert_eq!(first.rotation, 180);
    assert_eq!(first.user_unit, 1.5);
    assert_eq!(first.crop_box, [0., 1., 100., 200.]);
    assert_eq!(first.resources, b"<<>>");
    assert_eq!(tree.page(2, &cancel), Err(Error::Bounds));
    cancel.cancel();
    assert_eq!(
        tree.page(0, &cancel),
        Err(Error::Read(ReadError::Cancelled))
    );
}

#[test]
fn user_unit_is_a_positive_pdf_number() {
    for unit in ["0", "-2.5", "1e2", "NaN", "(1)"] {
        let source = document(&[
            CATALOG,
            "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 20 10]/Resources<<>>>>",
            &format!("<</Type/Page/Parent 2 0 R/UserUnit {unit}>>"),
        ]);
        let c = Cancellation::default();
        let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
        assert_eq!(pdf.page_tree(&c).unwrap().page(0, &c), Err(Error::Invalid));
    }
}

#[test]
fn unrelated_subtrees_are_not_expanded() {
    let source = document(&[
        CATALOG,
        "<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 20 10]/Resources<<>>>>",
        "<</Type/Pages/Parent 2 0 R/Count 1/Kids[2 0 R]>>",
        CHILD,
    ]);
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    let tree = pdf.page_tree(&cancel).unwrap();
    assert_eq!(tree.page(1, &cancel).unwrap().reference, (4, 0));
    assert_eq!(tree.page(0, &cancel), Err(Error::Cycle));
}

#[test]
fn reject_invalid_page_paths_and_circular_attributes() {
    for (kids, attr, error) in [
        ("2 0 R", "", Error::Cycle),
        ("3 1 R", "", Error::Invalid),
        ("3 0 R", "/Rotate 1", Error::Invalid),
        ("3 0 R", "/Rotate 4 0 R", Error::Cycle),
        ("", "", Error::Invalid),
    ] {
        let source = document(&[
            CATALOG,
            &format!(
                "<</Type/Pages/Count 1/Kids[{kids}]/MediaBox[0 0 20 10]/Resources<<>>{attr}>>"
            ),
            CHILD,
            "5 0 R",
            "4 0 R",
        ]);
        let c = Cancellation::default();
        let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
        assert_eq!(pdf.page_tree(&c).unwrap().page(0, &c), Err(error));
    }
}

#[test]
fn bounds_deep_paths_and_large_objects() {
    let mut nodes = vec![
        CATALOG.to_owned(),
        "<</Type/Pages/Count 1/Kids[3 0 R]>>".to_owned(),
    ];
    for id in 3..70 {
        nodes.push(format!(
            "<</Type/Pages/Parent {} 0 R/Count 1/Kids[{} 0 R]>>",
            id - 1,
            id + 1
        ));
    }
    nodes.push(format!("({})", "x".repeat(5000)));
    let source = document(&nodes.iter().map(String::as_str).collect::<Vec<_>>());
    let c = Cancellation::default();
    let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
    assert_eq!(pdf.page_tree(&c).unwrap().page(0, &c), Err(Error::Limit));
    assert_eq!(pdf.object((70, 0), &c).unwrap().len(), 5002);
    let pdf = Bootstrap::open(
        &source,
        &c,
        Limits {
            section_bytes: 4096,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(pdf.object((70, 0), &c), Err(Error::Limit));
}

// Expected metadata from knowledge/runs/expansion-01/pdf-examples.json.
// Revisions here are newest first, reversing the physical file order.
#[test]
#[ignore = "Set HEBI_PDF_EXAMPLES to the PDF Association pdf20examples directory"]
fn page_tree_examples() {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_PDF_EXAMPLES").unwrap());
    let c = Cancellation::default();
    for (file, base, header, offsets, pages) in [
        (
            "PDF 2.0 image with BPC.pdf",
            0,
            (2, 0),
            &[8589][..],
            &[3][..],
        ),
        (
            "PDF 2.0 UTF-8 string and annotation.pdf",
            0,
            (2, 0),
            &[4206],
            &[5],
        ),
        (
            "PDF 2.0 via incremental save.pdf",
            0,
            (1, 7),
            &[5342, 4287],
            &[4],
        ),
        ("PDF 2.0 with offset start.pdf", 656, (2, 0), &[4248], &[4]),
        (
            "PDF 2.0 with page level output intent.pdf",
            0,
            (2, 0),
            &[10137],
            &[3, 4],
        ),
        ("pdf20-utf8-test.pdf", 0, (2, 0), &[13258], &[12]),
        ("Simple PDF 2.0 file.pdf", 0, (2, 0), &[4851], &[4]),
    ] {
        let source = MemorySource::from_file(dir.join(file), 1 << 20, &c).unwrap();
        let pdf = Bootstrap::open(&source, &c, Limits::default()).unwrap();
        assert_eq!(pdf.header(), Physical(base), "{file}");
        assert_eq!(pdf.header_version(), header, "{file}");
        assert_eq!(
            pdf.revisions(),
            offsets.iter().copied().map(Logical).collect::<Vec<_>>(),
            "{file}"
        );
        let tree = pdf.page_tree(&c).unwrap();
        assert_eq!(tree.effective_version(), (2, 0), "{file}");
        assert_eq!(tree.page_count(), pages.len(), "{file}");
        for (index, &number) in pages.iter().enumerate() {
            assert_eq!(
                tree.page(index, &c).unwrap().reference,
                (number, 0),
                "{file}"
            );
        }
    }
}

#[test]
fn incremental_catalog_overrides_earlier_version() {
    use hebi::source::ByteSource;
    let c = Cancellation::default();
    let original = document(&[
        CATALOG,
        "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 10 10]/Resources<<>>>>",
        CHILD,
    ]);
    let base = Bootstrap::open(&original, &c, Limits::default()).unwrap();
    let Logical(prev) = base.revisions()[0];
    assert_eq!(base.page_tree(&c).unwrap().effective_version(), (1, 7));
    let mut bytes = original.read(0..original.size(), &c).unwrap();
    let replacement = bytes.len();
    bytes.extend(b"1 0 obj <</Type/Catalog/Pages 2 0 R/Version/2.0>> endobj\n");
    let section = bytes.len();
    bytes.extend(format!("xref\n1 1\n{replacement:010} 00000 n\r\ntrailer\n<</Size 4/Root 1 0 R/Prev {prev}>>\nstartxref\n{section}\n%%EOF\n").bytes());
    let updated = MemorySource::new(bytes);
    let pdf = Bootstrap::open(&updated, &c, Limits::default()).unwrap();
    assert_eq!(pdf.header_version(), (1, 7));
    let tree = pdf.page_tree(&c).unwrap();
    assert_eq!(tree.effective_version(), (2, 0));
    assert_eq!(tree.page(0, &c).unwrap().reference, (3, 0));
}
