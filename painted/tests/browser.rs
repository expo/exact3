mod support;
use serde_json::json;
use std::{fs, process::Command};

#[test]
#[ignore = "hourly: the emitted web fixture runs in Chromium"]
fn padding_boxes_match_chromium() {
    let temp = tempfile::tempdir().unwrap();
    let mut cases = Vec::new();
    for style in ["solid"] {
        let app = temp.path().join(format!("{style}-app"));
        let out = temp.path().join(style);
        fs::create_dir(&app).unwrap();
        let input = support::BORDERED;
        fs::write(
            app.join("app.json"),
            r#"{"app":{"id":"dev.exact.painted","name":"Painted"}}"#,
        )
        .unwrap();
        fs::write(app.join("app.contract"), input).unwrap();
        let runner = support::source(input);
        let s = runner.snapshot();
        let snap = runner.engine.style_snapshot().unwrap();
        let tables = s.tables();
        let mut clips = Vec::new();
        for (r, _) in tables.sides.clips.values() {
            let (x, y, _, _) = s.window_frame(r.node).unwrap();
            let n = snap.node(r.node).unwrap();
            let id = n.props.str(exact_kernel_style::PropId::TestId).unwrap();
            clips.push(json!([id, [x + r.x, y + r.y, r.width, r.height]]));
        }
        let result = exact_static_web::build(&exact_static_web::Build {
            app,
            out,
            development: false,
            fragment: None,
        });
        assert_eq!(
            result.verdict,
            exact_op::Verdict::Pass,
            "web fixture build failed: {:?}",
            result.findings
        );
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
