const _: &str = include_str!("../ratchets/root_multi.toml");
#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
use std::path::{Path, PathBuf};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
#[test]
fn multiple_events_keep_separate_current_handlers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        root().join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("app.contract"),
        include_str!("root-multi.contract"),
    )
    .unwrap();
    let out = dir.path().join("site");
    let built = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().into(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    if include_str!("root-awaited.json").contains("multiple events") {
        assert_ne!(built.exit_code, 0);
        assert!(built.findings[0].message.contains("one handler"));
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
    for event in [
        None,
        Some(exact_engine_api::host_seams::web_runtime::WebEvent::Focus),
        Some(exact_engine_api::host_seams::web_runtime::WebEvent::Input(
            "a".into(),
        )),
        Some(exact_engine_api::host_seams::web_runtime::WebEvent::Input(
            "ab".into(),
        )),
        Some(exact_engine_api::host_seams::web_runtime::WebEvent::Blur),
        Some(exact_engine_api::host_seams::web_runtime::WebEvent::Focus),
        Some(exact_engine_api::host_seams::web_runtime::WebEvent::Input(
            "c".into(),
        )),
    ] {
        if let Some(event) = event {
            let k = runner.kernel().find_by_test_id("field")[0];
            let id = runner.kernel().node_by_key(k).unwrap().id;
            runner.dispatch(id, event).unwrap();
        }
        let mut row = serde_json::Map::new();
        for id in ["trace", "value"] {
            let k = runner.kernel().find_by_test_id(id)[0];
            row.insert(
                id.into(),
                runner
                    .kernel()
                    .node_by_key(k)
                    .unwrap()
                    .props
                    .str(exact_scene_schema::PropId::Text)
                    .unwrap()
                    .into(),
            );
        }
        frames.push(row);
    }
    let helper = html
        .split_once("function attachEvent")
        .unwrap()
        .1
        .split_once("function patch(")
        .unwrap()
        .0;
    let hook="if(row.events){for(const event of row.events)attachEvent(node,event);node.onclick=null;node._press=null;}else ";
    assert!(html.contains(hook));
    let helper = format!("function attachEvent{helper}{hook}&&!row.events");
    use std::io::Write;
    let mut compressed = vec![];
    {
        let mut c = brotli::CompressorWriter::new(&mut compressed, 4096, 11, 22);
        c.write_all(helper.as_bytes()).unwrap();
    }
    let limits: toml::Value = recorded::ratchets();
    for (key, n) in [("raw", helper.len()), ("brotli", compressed.len())] {
        let cap = limits["root_multi"][key].as_integer().unwrap() as usize;
        assert!(n <= cap, "multiple {key}={n}/{cap}");
        assert!(!(cap < cap));
    }
    println!(
        "MULTI_HELPER={}/{} raw/Brotli",
        helper.len(),
        compressed.len()
    );
    drop(runner);
    let source = include_str!("root-multi.contract");
    let anchor = "  view\n    column";
    assert_eq!(source.matches(anchor).count(), 1);
    let routed_source=source.replace(anchor,"  action follow(url: string)\n    nav = go(nav, url)\n  view\n    column navigate=follow navigationKey=`${top(nav).id}`");
    std::fs::write(dir.path().join("app.contract"),format!("routes nav\n  tab home \"/\" render=build\n  tab other \"/other\" render=build\n  notfound render=build\n{}",routed_source)).unwrap();
    let routed_out = dir.path().join("routed");
    let routed = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().into(),
        out: routed_out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(routed.exit_code, 0, "{:?}", routed.findings);
    let routed = std::fs::read_to_string(routed_out.join("index.html")).unwrap();
    if let Ok(path) = std::env::var("EXACT_ROOT_MULTI") {
        std::fs::write(
            path,
            serde_json::to_vec(&serde_json::json!({"html":html,"routed":routed,"frames":frames}))
                .unwrap(),
        )
        .unwrap();
    }
}
