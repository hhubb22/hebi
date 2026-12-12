//! Fixed, public EPUB only. Node keeps the Locator wire opaque between opens.

#[path = "web/cfi_fixture.rs"]
mod fixture;

use hebi::{
    epub::{Container, cfi::Index, publication::Publication},
    locator::{Anchor, Bias, EpubPoint, Identity, Locator, Record, Resolution, Revision},
    source::{ByteSource, Cancellation, MemorySource},
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    env,
    io::{self, Write},
};

#[derive(Deserialize)]
struct Reopen {
    wire: Vec<u8>,
    start: EpubPoint,
    end: EpubPoint,
    hit: EpubPoint,
}

fn main() {
    let mut args = env::args_os().skip(1);
    let file = args.next().unwrap();
    let Some(number) = args.next() else {
        let body = r#"<p id="sky">A very distant star rose over the dark blue horizon. 🌍 Blue 🌙 <em>moon</em> tonight.</p>"#;
        std::fs::File::create_new(file)
            .unwrap()
            .write_all(&fixture::epub(body, true))
            .unwrap();
        return;
    };
    let occurrence: usize = number.to_str().unwrap().parse().unwrap();
    let reopen: Option<Reopen> = serde_json::from_reader(io::stdin()).unwrap();
    let cancel = Cancellation::default();
    let source = MemorySource::from_file(file, 64 << 10, &cancel).unwrap();
    let digest = Sha256::digest(source.read(0..source.size(), &cancel).unwrap());
    let identity = Identity {
        document_id: "sky".into(),
        revision: Revision::Stable(format!("{digest:x}")),
    };
    let container = Container::open(&source, Default::default(), &cancel).unwrap();
    let book = Publication::open(&container, &cancel).unwrap();
    fixture::mount(&book, occurrence, |chapter| {
        let index = Index::new(&book, chapter, &cancel).unwrap();
        let anchor = if let Some(input) = reopen {
            let Record::V1(saved) = Locator::decode(&input.wire).unwrap() else {
                panic!()
            };
            let candidates = book.cfi_candidates(&saved, &identity, &cancel).unwrap();
            let Resolution::Exact(verified) = saved.resolve(&identity, &candidates) else {
                panic!()
            };
            assert_eq!(
                index.anchor(&input.start, Some(&input.end)).as_ref(),
                Some(verified)
            );
            assert_eq!(input.hit, input.start);
            assert!(index.anchor(&input.hit, None).is_some());
            verified.clone()
        } else {
            let quote = "Blue 🌙 moon";
            let pos = index.text().find(quote).unwrap();
            let a = index.point(pos, Bias::After).unwrap();
            let b = index.point(pos + quote.len(), Bias::Before).unwrap();
            index.anchor(&a, Some(&b)).unwrap()
        };
        let locator = index.locator(identity, anchor, true).unwrap();
        let Anchor::Epub { start, end, .. } = &locator.anchor else {
            panic!()
        };
        let texts: Vec<_> = chapter
            .texts
            .iter()
            .map(|t| json!({"path":t.path,"text":t.text}))
            .collect();
        println!(
            "{}",
            json!({
                "wire": locator.encode().unwrap(),
                "projection": { "occurrence": occurrence, "resource": chapter.path, "xhtml": chapter.xhtml,
                    "texts": texts, "start": start, "end": end }
            })
        );
    });
}
