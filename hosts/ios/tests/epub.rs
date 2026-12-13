//! Exercise the UniFFI-facing session. WKWebView presentation needs a simulator.
use hebi_ios::{BookSelection, Endpoint, PageLayout, ReadingSession, SessionClock};
use std::{env, fs};

struct Clock;
impl SessionClock for Clock {
    fn now(&self) -> u64 {
        1
    }
}

#[test]
#[ignore = "set HEBI_EPUB_32 to a 32-item EPUB 2 test book"]
fn epub_order_and_resume() {
    let path = env::var("HEBI_EPUB_32").unwrap();
    let store = env::temp_dir().join(format!("ios-epub-{}", std::process::id()));
    fs::create_dir(&store).unwrap();
    for (start, order) in [
        (0, (0..32).collect::<Vec<_>>()),
        (31, vec![31, 1]),
        (1, vec![1]),
    ] {
        let session = ReadingSession::new(
            1,
            path.clone(),
            store.to_str().unwrap().to_string(),
            Box::new(Clock),
            1000,
        )
        .unwrap();
        let info = session.info().unwrap();
        assert_eq!(info.toc.len(), 32);
        assert_eq!(info.initial, start);
        assert_eq!(info.restored, start != 0);
        for i in order {
            let layout = PageLayout {
                width: if start == 31 { 360. } else { 414. },
                height: 800.,
                dpr: 2.,
                zoom: 1.,
                rotation: 0,
            };
            let frame = session.render(i, layout).unwrap();
            let id = frame.lease;
            let chapter = frame.chapter.unwrap();
            assert_eq!(chapter.occurrence, i);
            let doc = session.resource(id, chapter.url).unwrap();
            assert_eq!(doc.mime, "application/xhtml+xml");
            let run = chapter.texts.iter().find(|t| !t.text.trim().is_empty());
            if i == 0 || i == 31 {
                assert!(run.is_none());
                let markup = std::str::from_utf8(&doc.bytes).unwrap();
                let url = markup
                    .split_once("src=\"")
                    .unwrap()
                    .1
                    .split('"')
                    .next()
                    .unwrap();
                let image = session.resource(id, url.to_string()).unwrap();
                assert!(image.mime.starts_with("image/") && !image.bytes.is_empty());
            } else {
                assert!(run.is_some());
            }
            let marks = session.confirm(id).unwrap();
            assert_eq!(marks.len(), usize::from(start != 0 && i == 1));
            if start == 0 && i == 1 {
                let run = run.unwrap();
                let at = run.text.find(|c: char| !c.is_whitespace()).unwrap();
                let offset = run.text[..at].encode_utf16().count();
                let endpoint = |n: usize| Endpoint {
                    path: run.path.clone(),
                    offset: n as u64,
                };
                let selection = BookSelection::Epub {
                    start: endpoint(offset),
                    end: endpoint(offset + run.text[at..].chars().next().unwrap().len_utf16()),
                };
                assert_eq!(
                    session
                        .highlight(id, selection, "mark".into())
                        .unwrap()
                        .len(),
                    1
                );
            }
            assert!(session.release_frame(id));
        }
        session.close();
        assert_eq!(session.usage().unwrap().reserved, 0);
    }
    fs::remove_dir_all(store).unwrap();
}
