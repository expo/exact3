#[test]
#[ignore = "hourly: modal and root numeric derive publish"]
fn modal_and_root_numeric_derive_publish() {
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/modal-derive");
    let temp = tempfile::tempdir().unwrap();
    for development in [false, true] {
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.clone(),
            out: temp
                .path()
                .join(if development { "dev" } else { "release" }),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        assert!(result.findings.is_empty());
    }
    if let Some(out) = std::env::var_os("EXACT_MODAL_OUTPUT") {
        std::fs::create_dir_all(&out).unwrap();
        for mode in ["dev", "release"] {
            std::fs::copy(
                temp.path().join(mode).join("index.html"),
                std::path::Path::new(&out).join(format!("{mode}.html")),
            )
            .unwrap();
        }
    }
}
#[test]
fn runner_refuses_the_derive_before_releasing_a_command() {
    let plan = contract::compile(include_str!("fixtures/modal-derive/app.contract")).unwrap();
    let mut runner = exact_engine_api::host_seams::web_runtime::WebRunner::boot(
        plan,
        (),
        exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let mut frames = vec![];
    for id in ["refuse", "reveal", "refuse"] {
        let key = runner.kernel().find_first_by_test_id(id).unwrap();
        let node = runner.kernel().node_by_key(key).unwrap().id;
        let accepted = runner
            .dispatch(
                node,
                exact_engine_api::host_seams::web_runtime::WebEvent::Press,
            )
            .is_ok();
        let commands = runner.take_commands().len();
        let key = runner.kernel().find_first_by_test_id("value").unwrap();
        let value = runner
            .kernel()
            .node_by_key(key)
            .unwrap()
            .props
            .str(exact_scene_schema::PropId::Text)
            .unwrap()
            .to_string();
        frames.push(serde_json::json!({"accepted":accepted,"commands":commands,"value":value}));
    }
    assert_eq!(
        frames,
        vec![
            serde_json::json!({"accepted":false,"commands":0,"value":"10"}),
            serde_json::json!({"accepted":true,"commands":1,"value":"5"}),
            serde_json::json!({"accepted":false,"commands":0,"value":"5"})
        ]
    );
    if let Some(out) = std::env::var_os("EXACT_MODAL_OUTPUT") {
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(
            std::path::Path::new(&out).join("runner.json"),
            serde_json::to_vec(&frames).unwrap(),
        )
        .unwrap();
    }
}
