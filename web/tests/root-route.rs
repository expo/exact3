use std::path::{Path, PathBuf};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
#[test]
fn independent_route_roots_share_the_existing_transaction() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        std::fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("app.contract"),
        include_str!("root-route.contract"),
    )
    .unwrap();
    let mut pages = std::collections::BTreeMap::new();
    for (mode, development) in [("release", false), ("development", true)] {
        let out = dir.path().join(mode);
        let built = exact_static_web::build(&exact_static_web::Build {
            app: dir.path().into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        if include_str!("root-awaited.json").contains("resource-independent routes") {
            assert_ne!(built.exit_code, 0);
            assert!(built.findings[0].message.contains("record resource"));
        } else {
            assert_eq!(built.exit_code, 0, "{mode}: {:?}", built.findings);
            pages.insert(
                mode,
                std::fs::read_to_string(out.join("index.html")).unwrap(),
            );
        }
    }
    if pages.is_empty() {
        return;
    }
    let plan = contract::compile_path(&dir.path().join("app.contract")).unwrap();
    let mut runner = exact_runner::Runner::boot(
        plan,
        (),
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let mut frames = vec![];
    for (op, arg) in [
        ("entry", "/"),
        ("press", "add"),
        ("navigate", "/away"),
        ("press", "add"),
        ("navigate", "/"),
        ("navigate", "/missing"),
        ("navigate", "/away"),
    ] {
        if op != "entry" {
            let id = if op == "press" { arg } else { "navigator" };
            let key = runner.kernel().find_by_test_id(id)[0];
            let view = runner.kernel().node_by_key(key).unwrap().id;
            runner
                .dispatch(
                    view,
                    if op == "press" {
                        exact_runner::Event::Press
                    } else {
                        exact_runner::Event::Navigate(arg.into())
                    },
                )
                .unwrap();
        }
        let mut frame = serde_json::json!({"op":op,"arg":arg});
        for id in ["route", "count", "calls"] {
            let key = runner.kernel().find_by_test_id(id)[0];
            frame[id] = runner
                .kernel()
                .node_by_key(key)
                .unwrap()
                .props
                .str(exact_kernel::PropId::Text)
                .unwrap()
                .into();
        }
        frames.push(frame);
    }
    if let Ok(path) = std::env::var("EXACT_ROOT_ROUTES") {
        std::fs::write(
            path,
            serde_json::to_vec(&serde_json::json!({"pages":pages,"frames":frames})).unwrap(),
        )
        .unwrap();
    }
}
