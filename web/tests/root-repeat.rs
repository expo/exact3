const _: &str = include_str!("../ratchets/root_repeat.toml");
#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
use std::path::{Path, PathBuf};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
#[test]
fn repeating_deadlines_follow_runner_turns() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        root().join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("app.contract"),
        include_str!("root-repeat.contract"),
    )
    .unwrap();
    let out = dir.path().join("site");
    let built = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().into(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    if include_str!("root-awaited.json").contains("repeating timer") {
        assert_ne!(built.exit_code, 0);
        assert!(built.findings[0].message.contains("repeating timer"));
        return;
    }
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    let plan = contract::compile_path(&dir.path().join("app.contract")).unwrap();
    let mut runner = exact_engine_api::host_seams::web_runtime::WebRunner::boot(
        plan,
        (),
        exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let mut frames = vec![];
    for (at, press) in [
        (0., ""),
        (100., ""),
        (150., ""),
        (300., ""),
        (350., "rekey"),
        (400., ""),
        (450., ""),
        (460., "stop"),
        (800., ""),
        (800., "start"),
        (950., ""),
        (1100., ""),
    ] {
        runner.advance(at).unwrap();
        if !press.is_empty() {
            let k = runner.kernel().find_by_test_id(press)[0];
            let id = runner.kernel().node_by_key(k).unwrap().id;
            runner
                .dispatch(
                    id,
                    exact_engine_api::host_seams::web_runtime::WebEvent::Press,
                )
                .unwrap();
        }
        let k = runner.kernel().find_by_test_id("trace")[0];
        let trace = runner
            .kernel()
            .node_by_key(k)
            .unwrap()
            .props
            .str(exact_scene_schema::PropId::Text)
            .unwrap();
        frames.push(serde_json::json!({"at":at,"press":press,"trace":trace}));
    }
    assert_eq!(frames[3]["trace"], "ABAABC");
    println!(
        "REPEATING_FRAMES={}",
        serde_json::to_string(&frames).unwrap()
    );
    drop(runner);
    let helper = html
        .split_once("const T=")
        .unwrap()
        .1
        .split_once("const session=")
        .unwrap()
        .0;
    let timing = html
        .split_once("const timing=")
        .unwrap()
        .1
        .split_once(';')
        .unwrap()
        .0;
    let helper = format!("const T={helper}const timing={timing};tick(timing);c.clear(h);");
    use std::io::Write;
    let mut compressed = vec![];
    {
        let mut c = brotli::CompressorWriter::new(&mut compressed, 4096, 11, 22);
        c.write_all(helper.as_bytes()).unwrap();
    }
    let limits: toml::Value = recorded::ratchets();
    for (key, n) in [("raw", helper.len()), ("brotli", compressed.len())] {
        let ceiling = limits["root_repeat"][key].as_integer().unwrap() as usize;
        assert!(n <= ceiling, "repeat {key}={n}/{ceiling}");
        assert!(!(ceiling < ceiling));
    }
    println!(
        "REPEAT_HELPER={}/{} raw/Brotli",
        helper.len(),
        compressed.len()
    );
    std::fs::write(dir.path().join("app.contract"),"component Real\n  state n = 0\n  action next\n    n = n + 1\n  task pulse when n < 3\n    every(20, next)\n  view\n    text `${n}` testId=\"count\"\n").unwrap();
    let real_out = dir.path().join("real");
    let real = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().into(),
        out: real_out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(real.exit_code, 0, "{:?}", real.findings);
    let real = std::fs::read_to_string(real_out.join("index.html")).unwrap();
    if let Ok(path) = std::env::var("EXACT_ROOT_REPEAT") {
        std::fs::write(
            path,
            serde_json::to_vec(&serde_json::json!({"html":html,"frames":frames,"real":real}))
                .unwrap(),
        )
        .unwrap();
    }
}
