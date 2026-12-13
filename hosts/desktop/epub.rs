//! Drive the desktop ABI without claiming a WebView2 presentation.
use super::{hebi_close, hebi_outstanding, peak::request};
use serde_json::{Value, json};
use std::{env, fs};

#[test]
#[ignore = "set HEBI_EPUB_32 to a 32-item EPUB 2 test book"]
fn epub_order_and_resume() {
    let path = env::var("HEBI_EPUB_32").unwrap();
    let store = env::temp_dir().join(format!("desktop-epub-{}", std::process::id()));
    fs::create_dir(&store).unwrap();
    for (start, order) in [
        (0, (0..32).collect::<Vec<_>>()),
        (31, vec![31, 1]),
        (1, vec![1]),
    ] {
        let (view, meta) = request(0, 0, json!({"type":"open","path":path,"store":store}));
        assert_eq!(meta["toc"].as_array().unwrap().len(), 32);
        assert_eq!(meta["index"], start);
        assert_eq!(meta["restored"], start != 0);
        let mut frame = 0;
        for i in order {
            let scale = if start == 31 { 1.25 } else { 1. };
            let (_, page) = request(
                view,
                frame,
                json!({"type":"render","index":i,"scale":scale,"rotation":0}),
            );
            frame = page["frame"].as_u64().unwrap();
            let chapter = &page["chapter"];
            assert_eq!(chapter["occurrence"], i);
            request(view, frame, json!({"type":"resource","key":"chapter"}));
            let assets = page["assets"].as_object().unwrap();
            for key in assets.keys() {
                request(view, frame, json!({"type":"resource","key":key}));
            }
            let run = chapter["texts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["text"].as_str().is_some_and(|s| !s.trim().is_empty()));
            if i == 0 || i == 31 {
                assert!(run.is_none());
                assert!(
                    assets
                        .values()
                        .any(|v| v.as_str().unwrap().starts_with("image/"))
                );
            } else {
                assert!(run.is_some());
            }
            let (_, receipt) = request(view, frame, json!({"type":"confirm"}));
            assert_eq!(receipt["saved"], true);
            assert_eq!(
                receipt["marks"].as_array().unwrap().len(),
                usize::from(start != 0 && i == 1)
            );
            if start == 0 && i == 1 {
                let run = run.unwrap();
                let text = run["text"].as_str().unwrap();
                let at = text.find(|c: char| !c.is_whitespace()).unwrap();
                let offset = text[..at].encode_utf16().count();
                let end = offset + text[at..].chars().next().unwrap().len_utf16();
                let point = |offset, bias: &str| -> Value {
                    json!({"occurrence":i,"resource":chapter["resource"],"node_path":run["path"],
                           "offset":offset,"unit":"Utf16CodeUnit","bias":bias})
                };
                let range = json!({"start":point(offset, "After"),"end":point(end, "Before")});
                let (_, receipt) = request(
                    view,
                    frame,
                    json!({"type":"highlight","selection":{"epub":range},"nonce":"mark"}),
                );
                assert_eq!(receipt["marks"].as_array().unwrap().len(), 1);
            }
        }
        assert!(hebi_close(view));
        assert_eq!(hebi_outstanding(), 0);
    }
    fs::remove_dir_all(store).unwrap();
}
