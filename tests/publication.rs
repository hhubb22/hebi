use hebi::{
    epub::{
        Container, Limits,
        publication::{OccurrenceId, Progression, Publication},
    },
    source::{Cancellation, MemorySource},
};

/// Independently transcribed from the unpacked W3C epub-tests fixtures.
#[test]
#[ignore = "Set HEBI_EPUB_EXAMPLES to the seven packaged W3C EPUB samples"]
fn w3c_publication_structures() {
    let dir = std::path::PathBuf::from(std::env::var_os("HEBI_EPUB_EXAMPLES").unwrap());
    let cancel = Cancellation::default();
    for (name, resources, pages, links) in [
        ("cnt-css-fonts_ot", 3, 1, 1),
        ("cnt-mathml-support", 2, 1, 1),
        ("cnt-svg-css", 2, 1, 1),
        ("css-epub-text-orientation", 3, 2, 1),
        ("css-epub-writing-mode", 4, 3, 1),
        ("lay-fxl-page-spread-right", 8, 4, 4),
        ("pkg-spine-progression_rtl", 5, 4, 4),
    ] {
        let file = dir.join(format!("{name}.epub"));
        let source = MemorySource::from_file(file, 64 << 20, &cancel).unwrap();
        let book = Container::open(&source, Limits::default(), &cancel).unwrap();
        let p = Publication::open(&book, &cancel).unwrap();
        assert_eq!(p.rootfile(), "EPUB/package.opf");
        assert_eq!(p.manifest().len(), resources, "{name}");
        assert_eq!(p.nav_path(), "EPUB/nav.xhtml");
        assert_eq!(p.manifest()["nav"].path, p.nav_path());
        assert_eq!(p.spine().len(), pages);
        assert_eq!(p.reading_order().count(), pages);
        assert_eq!(
            p.progression(),
            if name == "pkg-spine-progression_rtl" {
                Progression::Rtl
            } else {
                Progression::Default
            }
        );
        let prefix = if name == "lay-fxl-page-spread-right" {
            "page"
        } else {
            "content"
        };
        let extension = if name == "cnt-svg-css" {
            "svg"
        } else {
            "xhtml"
        };
        for (idx, item) in p.reading_order().enumerate() {
            let id = format!("{prefix}_{:03}", idx + 1);
            assert_eq!(item.id, OccurrenceId(idx));
            assert_eq!(item.idref, id);
            assert_eq!(
                p.resource(item.id).unwrap().path,
                format!("EPUB/{id}.{extension}")
            );
        }
        let toc = p.toc(&cancel).unwrap();
        assert_eq!(toc.len(), links);
        for (idx, link) in toc.iter().enumerate() {
            assert_eq!(link.occurrence, OccurrenceId(idx));
            assert_eq!(link.depth, 0);
            assert!(!link.label.is_empty());
        }
        eprintln!("{name}: {resources} resources, {pages} spine items, {links} TOC links");
    }
}
