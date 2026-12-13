//! Measure a complete native adapter in an isolated test process.
//! Requested heap includes the input snapshot, parser, ABI and test overhead.

use super::*;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, time::Instant};

#[allow(dead_code)]
#[path = "../../tests/eink_replay/meter.rs"]
mod meter;

pub(super) fn request(view: u64, frame: u64, command: Value) -> (u64, Value) {
    let data = serde_json::to_vec(&command).unwrap();
    // SAFETY: The serialized command stays alive until the synchronous return.
    let buffer = unsafe { hebi_call(VERSION, view, frame, data.as_ptr(), data.len()) };
    assert_ne!(buffer.lease, 0, "{}", command["type"]);
    // SAFETY: Copy or deserialize the bounded reply before releasing its lease.
    let bytes = unsafe { std::slice::from_raw_parts(buffer.data, buffer.length) };
    let body = match command["type"].as_str().unwrap() {
        "tile" | "resource" => {
            assert!(!bytes.is_empty());
            Value::Null
        }
        _ => serde_json::from_slice(bytes).unwrap(),
    };
    assert!(hebi_release(buffer.owner, buffer.lease));
    (buffer.owner, body)
}

#[test]
#[ignore = "needs the prepared nine-book matrix and three-page control"]
fn three_jumps() {
    let inputs = PathBuf::from(std::env::var_os("HEBI_MATRIX_INPUTS").unwrap());
    let store = std::env::temp_dir().join(format!("hebi-peak-{}", std::process::id()));
    fs::create_dir(&store).unwrap();
    for (name, last) in [("pkg-spine-progression_rtl.epub", 3), ("race.pdf", 0)] {
        let path = inputs.join(name);
        let size = fs::metadata(&path).unwrap().len();
        meter::reset();
        let start = Instant::now();
        let (view, meta) = request(0, 0, json!({"type":"open", "path":path, "store":store}));
        let mut frame = 0;
        let mut first = None;
        for index in [0, 1, 2, last] {
            let page = meter::decode(|| {
                request(
                    view,
                    frame,
                    json!({"type":"render","index":index,"scale":1.,"rotation":0}),
                )
                .1
            });
            frame = page["frame"].as_u64().unwrap();
            if meta["epub"] == true {
                assert_eq!(page["chapter"]["occurrence"], index);
                request(view, frame, json!({"type":"resource","key":"chapter"}));
                for key in page["assets"].as_object().unwrap().keys() {
                    request(view, frame, json!({"type":"resource","key":key}));
                }
            } else {
                assert_eq!(page["page"], index + 3);
                let height = page["height"].as_u64().unwrap();
                let rows = page["rows"].as_u64().unwrap() as usize;
                for y in (0..height).step_by(rows) {
                    request(view, frame, json!({"type":"tile","y":y}));
                }
            }
            let (_, receipt) = request(view, frame, json!({"type":"confirm"}));
            assert_eq!(receipt["saved"], true);
            first.get_or_insert_with(|| start.elapsed());
        }
        let (peak, growth, _) = meter::peaks();
        assert!(hebi_close(view));
        assert_eq!(hebi_outstanding(), 0);
        println!(
            "{name} read_B={size} first_delivery={:?} heap_peak_B={peak} render_growth_B={growth}",
            first.unwrap()
        );
    }
    fs::remove_dir_all(store).unwrap();
}
