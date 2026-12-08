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
            .replace("(navigationBack=\"back\")", ""),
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
    let mut manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../apps/web-fixture/back-hint/app.json")).unwrap();
    manifest.as_object_mut().unwrap().remove("contractEdition");
    std::fs::write(app.join("app.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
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
            let native = exact_runner::Runner::boot(
                plan,
                (),
                exact_kernel::Kernel::with_monospace(),
                Default::default(),
                "/",
            )
            .unwrap();
            let kernel = native.kernel();
            let node = kernel
                .node_by_key(kernel.find_by_test_id("container")[0])
                .unwrap();
            assert_eq!(
                node.props.str(exact_kernel::PropId::FocusGuide),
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
