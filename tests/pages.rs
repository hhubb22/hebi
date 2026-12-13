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

struct CountingSource {
    inner: MemorySource,
    reads: std::sync::atomic::AtomicUsize,
}

impl CountingSource {
    fn new(inner: MemorySource) -> Self {
        Self {
            inner,
            reads: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn reset(&self) {
        self.reads.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    fn reads(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl hebi::source::ByteSource for CountingSource {
    fn size(&self) -> u64 {
        self.inner.size()
    }

    fn read(
        &self,
        range: std::ops::Range<u64>,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>, ReadError> {
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.read(range, cancel)
    }
}

fn flat_tree_source(pages: usize) -> CountingSource {
    let kids = (0..pages)
        .map(|i| format!("{} 0 R", i + 3))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = Vec::with_capacity(pages + 2);
    objects.push("<</Type/Catalog/Pages 2 0 R>>".to_owned());
    objects.push(format!(
        "<</Type/Pages/Count {pages}/Kids[{kids}]/MediaBox[0 0 612 792]/Resources<<>>>>"
    ));
    for _ in 0..pages {
        objects.push(CHILD.to_owned());
    }
    let refs = objects.iter().map(String::as_str).collect::<Vec<_>>();
    CountingSource::new(document(&refs))
}

#[test]
fn flat_page_walk_reads_each_page_at_most_once_and_caches_repeats() {
    let cancel = Cancellation::default();
    let pages = 50;
    let source = flat_tree_source(pages);
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    let tree = pdf.page_tree(&cancel).unwrap();
    source.reset();

    for i in 0..pages {
        let page = tree.page(i, &cancel).unwrap();
        assert_eq!(page.reference, ((i + 3) as u32, 0));
    }
    // Root /Pages is retained from page_tree(), so walking all P pages reads
    // each /Page object exactly once instead of O(P^2) times.
    assert_eq!(source.reads(), pages);

    source.reset();
    for i in 0..pages {
        let page = tree.page(i, &cancel).unwrap();
        assert_eq!(page.reference, ((i + 3) as u32, 0));
    }
    assert_eq!(source.reads(), 0);

    cancel.cancel();
    assert_eq!(
        tree.page(0, &cancel),
        Err(Error::Read(ReadError::Cancelled))
    );
    assert_eq!(source.reads(), 0);
}

#[test]
fn reverse_walk_and_zero_count_branches_use_cached_prefix_sums() {
    let cancel = Cancellation::default();
    let source = CountingSource::new(document(&[
        CATALOG,
        "<</Type/Pages/Count 2/Kids[3 0 R 4 0 R 5 0 R 6 0 R]/MediaBox[0 0 20 10]/Resources<<>>>>",
        "<</Type/Pages/Parent 2 0 R/Count 0/Kids[2 0 R]>>",
        "<</Type/Page/Parent 2 0 R/Rotate 90>>",
        "<</Type/Pages/Parent 2 0 R/Count 0/Kids[2 0 R]>>",
        "<</Type/Page/Parent 2 0 R/Rotate 180>>",
    ]));
    let pdf = Bootstrap::open(&source, &cancel, Limits::default()).unwrap();
    let tree = pdf.page_tree(&cancel).unwrap();
    source.reset();

    // Jumping to page 1 scans all 4 root kids once without expanding the cyclic /Count 0 branches.
    let second = tree.page(1, &cancel).unwrap();
    assert_eq!(second.reference, (6, 0));
    assert_eq!(second.rotation, 180);
    assert_eq!(source.reads(), 4);

    // Visiting page 0 uses cached prefix sums and cached leaf attributes with zero source reads.
    source.reset();
    let first = tree.page(0, &cancel).unwrap();
    assert_eq!(first.reference, (4, 0));
    assert_eq!(first.rotation, 90);
    assert_eq!(source.reads(), 0);
}

#[test]
fn duplicate_kid_cycle_and_entries_limit_are_preserved_with_cache() {
    let cancel = Cancellation::default();
    let dup_source = document(&[
        CATALOG,
        "<</Type/Pages/Count 2/Kids[3 0 R 3 0 R]/MediaBox[0 0 20 10]/Resources<<>>>>",
        CHILD,
    ]);
    let dup_pdf = Bootstrap::open(&dup_source, &cancel, Limits::default()).unwrap();
    let dup_tree = dup_pdf.page_tree(&cancel).unwrap();
    assert_eq!(dup_tree.page(0, &cancel).unwrap().reference, (3, 0));
    assert_eq!(dup_tree.page(1, &cancel), Err(Error::Cycle));

    let over_limit_source = document(&[
        CATALOG,
        "<</Type/Pages/Count 2/Kids[3 0 R]/MediaBox[0 0 20 10]/Resources<<>>>>",
        "<</Type/Pages/Parent 2 0 R/Count 6/Kids[4 0 R]>>",
        "<</Type/Page/Parent 3 0 R>>",
    ]);
    let limited_pdf = Bootstrap::open(
        &over_limit_source,
        &cancel,
        Limits {
            entries: 5,
            ..Limits::default()
        },
    )
    .unwrap();
    let limited_tree = limited_pdf.page_tree(&cancel).unwrap();
    assert_eq!(limited_tree.page(0, &cancel), Err(Error::Limit));
}
