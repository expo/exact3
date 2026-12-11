use exact_static_web::{build, Build};
#[test]
fn navigation_back_is_an_inert_browser_history_hint() {
    let app =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/back-hint");
    let temp = tempfile::tempdir().unwrap();
    let result = build(&Build {
        app,
        out: temp.path().join("site"),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    assert!(html.contains("Browser history"));
    let plain = temp.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    std::fs::write(
        plain.join("app.json"),
        include_str!("../../apps/web-fixture/back-hint/app.json"),
    )
    .unwrap();
    std::fs::write(
        plain.join("app.contract"),
        include_str!("../../apps/web-fixture/back-hint/app.contract")
            .replace(" navigationBack=\"back\"", ""),
    )
    .unwrap();
    let baseline = build(&Build {
        app: plain,
        out: temp.path().join("baseline"),
        development: false,
        fragment: None,
    });
    assert_eq!(baseline.exit_code, 0, "{:?}", baseline.findings);
    assert_eq!(
        html,
        std::fs::read_to_string(temp.path().join("baseline/index.html")).unwrap()
    );
    println!("navigationBack helper bytes: raw=0 Brotli=0; entire document identical");
    let inert = |page: &str| {
        !page.contains("<script") && !page.contains("navigationBack") && !page.contains("<button")
    };
    assert!(inert(&html));
    let seeded = html.replace("</main>", "<button>Back</button></main>");
    assert_ne!(seeded, html);
    assert!(
        !inert(&seeded),
        "a projected back control must fail the same admission check"
    );
}

#[test]
fn focus_guide_keeps_the_native_hint_and_emits_no_web_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        include_str!("../../apps/web-fixture/back-hint/app.json"),
    )
    .unwrap();
    let mut documents = Vec::new();
    for (index, hint) in ["", " focusGuide=\"auto\"", " focusGuide=guide"]
        .into_iter()
        .enumerate()
    {
        let source = format!(
            "component App\n  state guide = \"auto\"\n  view\n    column testId=\"container\"{hint}\n      button \"Focusable\"\n"
        );
        if !hint.is_empty() {
            let plan = contract::compile(&source).unwrap();
            let native = exact_core_engine::project_static_snapshot(&plan, &[]).unwrap();
            let kernel = native.tree();
            let node = kernel
                .node_by_key(kernel.find_by_test_id("container")[0])
                .unwrap();
            assert_eq!(
                node.props.str(exact_kernel_style::PropId::FocusGuide),
                Some("auto")
            );
        }
        std::fs::write(app.join("app.contract"), source).unwrap();
        let out = temp.path().join(index.to_string());
        let result = build(&Build {
            app: app.clone(),
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        documents.push(std::fs::read(out.join("index.html")).unwrap());
    }
    assert_eq!(
        documents[0], documents[1],
        "literal focus guide must be inert"
    );
    assert_eq!(
        documents[0], documents[2],
        "bound focus guide must be inert"
    );
}

#[test]
fn builtin_exact_content_builds_on_static_web_and_out_of_tree_input_names_path() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Repro","app":{"id":"org.example.repro","name":"Repro"}}"#,
    )
    .unwrap();
    // Built-in `exact:content` (`StatBar`) and `exact:motion` must not fail with
    // `web.input-invalid` ("outside the app directory") on either release or `--dev`.
    std::fs::write(
        app.join("app.contract"),
        "use StatBar from \"exact:content\"\ncomponent App:\n  view:\n    StatBar(label=\"Protein\", value=\"82 g\", fraction=0.7, tint=none)\n",
    )
    .unwrap();
    let release = build(&Build {
        app: app.clone(),
        out: temp.path().join("release"),
        development: false,
        fragment: None,
    });
    assert_eq!(
        release.exit_code, 0,
        "release build with exact:content must succeed: {:?}",
        release.findings
    );
    let html = std::fs::read_to_string(temp.path().join("release/index.html")).unwrap();
    assert!(html.contains("Protein"), "release: {html}");

    // Dev builds with `exact:motion` must also resolve `exact:*` provenance cleanly.
    std::fs::write(
        app.join("app.contract"),
        "use Activity from \"exact:motion\"\ncomponent App:\n  view:\n    text \"Quiet\"\n",
    )
    .unwrap();
    let dev = build(&Build {
        app: app.clone(),
        out: temp.path().join("dev"),
        development: true,
        fragment: None,
    });
    assert_eq!(
        dev.exit_code, 0,
        "dev build with exact:motion must succeed: {:?}",
        dev.findings
    );
    let dev_html = std::fs::read_to_string(temp.path().join("dev/index.html")).unwrap();
    assert!(dev_html.contains("Quiet"), "dev: {dev_html}");

    // `EmptyState` reads `viewport.accessibilityTextSize` (not yet provided on static web):
    // it must pass input provenance (no `web.input-invalid`) and reach the honest viewport diagnostic
    // citing `exact:content`.
    std::fs::write(
        app.join("app.contract"),
        "use EmptyState from \"exact:content\"\ncomponent App:\n  view:\n    EmptyState(symbol=\"symbol:info\", title=\"Nothing yet\", message=\"Add something.\")\n",
    )
    .unwrap();
    let empty_state = build(&Build {
        app: app.clone(),
        out: temp.path().join("empty-state"),
        development: false,
        fragment: None,
    });
    assert!(
        empty_state
            .findings
            .iter()
            .all(|f| f.id != "web.input-invalid"),
        "exact:content must never be refused as web.input-invalid: {:?}",
        empty_state.findings
    );

    // Out-of-tree input must refuse with web.input-invalid naming the offending path.
    let outside = temp.path().join("outside.contract");
    std::fs::write(
        &outside,
        "component Extra:\n  view:\n    text \"Outside\"\n",
    )
    .unwrap();
    std::fs::write(
        app.join("app.contract"),
        "use Extra from \"../outside.contract\"\ncomponent App:\n  view:\n    Extra()\n",
    )
    .unwrap();
    let bad = build(&Build {
        app,
        out: temp.path().join("bad"),
        development: false,
        fragment: None,
    });
    assert_ne!(bad.exit_code, 0, "out-of-tree input must be refused");
    assert!(
        bad.findings
            .iter()
            .any(|f| f.id == "web.input-invalid" && f.message.contains("outside.contract")),
        "web.input-invalid must name the refused input path: {:?}",
        bad.findings
    );
}
