mod support;
use serde_json::json;
use std::{fs, process::Command};

#[test]
#[ignore = "hourly: the emitted web fixture runs in Chromium"]
fn padding_boxes_match_chromium() {
    let temp = tempfile::tempdir().unwrap();
    let mut cases = Vec::new();
    for style in ["solid"] {
        let dir = temp.path().join(style);
        fs::create_dir(&dir).unwrap();
        let input = support::BORDERED;
        let source = dir.join("app.contract");
        fs::write(&source, input).unwrap();
        let runner = support::source(input);
        let s = support::snapshot(runner.kernel(), &[]);
        let tables = s.tables();
        let mut clips = Vec::new();
        for (r, _) in tables.sides.clips.values() {
            let (x, y, _, _) = s.window_frame(r.node).unwrap();
            let n = runner.kernel().node(r.node).unwrap();
            let id = n.props.str(exact_scene_schema::PropId::TestId).unwrap();
            clips.push(json!([id, [x + r.x, y + r.y, r.width, r.height]]));
        }
        let status = Command::new("cargo")
            .args(["run", "--quiet", "-p", "exact-web-js", "--", "js"])
            .arg(source)
            .arg("-o")
            .arg(&dir)
            .status()
            .unwrap();
        assert!(status.success(), "web fixture build failed");
        cases.push(json!([style, clips]));
    }
    fs::write(
        temp.path().join("cases.json"),
        serde_json::to_vec(&cases).unwrap(),
    )
    .unwrap();
    let result = Command::new("bun")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/clips.test.mjs"))
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    println!("{}", String::from_utf8_lossy(&result.stdout));
}
