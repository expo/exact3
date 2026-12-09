use std::path::{Path, PathBuf};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
#[test]
fn constant_markdown_lowers_to_existing_rows() {
    let mut pages = serde_json::Map::new();
    for live in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            std::fs::read_to_string(root().join("apps/hello/app.json"))
                .unwrap()
                .replace("  \"contractEdition\": \"slate-1\",\n", ""),
        )
        .unwrap();
        let source = include_str!("root-markup.contract");
        let source = if live {
            source.replace("  view", "  state n = 0\n  action advance\n    n = n + 1\n  task idle when false\n    after(1000, advance)\n  view")
        } else {
            source.into()
        };
        std::fs::write(dir.path().join("app.contract"), source).unwrap();
        let out = dir.path().join("site");
        let result = exact_static_web::build(&exact_static_web::Build {
            app: dir.path().into(),
            out: out.clone(),
            development: false,
            fragment: None,
        });
        if include_str!("root-awaited.json").contains("constant markup") {
            assert_ne!(result.exit_code, 0, "remove passing markup from awaited");
            assert!(result.findings[0].message.contains("markup"));
            return;
        }
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains("&lt;safe&gt;"));
        assert_eq!(html.contains("<script"), live);
        assert!(!html.contains("markdown.wasm"));
        pages.insert(if live { "live" } else { "static" }.into(), html.into());
    }
    let (plan, _) = contract::compile_path_source_mapped(
        &root().join("web/tests/root-markup.contract"),
        include_str!("root-markup.contract"),
    )
    .unwrap();
    let runner = exact_runner::Runner::boot(
        plan,
        (),
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let key = runner.kernel().find_by_test_id("markup")[0];
    let text = runner
        .kernel()
        .node_by_key(key)
        .unwrap()
        .props
        .str(exact_kernel::PropId::Text)
        .unwrap();
    let pieces = exact_markdown::pieces(text)
        .into_iter()
        .map(|p| {
            let flags = u8::from(p.italic)
                | (u8::from(p.mono) << 1)
                | (u8::from(p.strike) << 2)
                | (u8::from(p.role == exact_markdown::Role::Link) << 3)
                | (u8::from(matches!(
                    p.role,
                    exact_markdown::Role::Marker | exact_markdown::Role::Quote
                )) << 4)
                | (u8::from(p.hang) << 5);
            serde_json::json!([p.text, p.scale, p.weight, flags, p.href, p.indent])
        })
        .collect::<Vec<_>>();
    assert!(pieces.len() >= 12, "the parser must feed the comparison");
    pages.insert("pieces".into(), serde_json::to_value(pieces).unwrap());
    if let Ok(path) = std::env::var("EXACT_ROOT_MARKUP") {
        std::fs::write(path, serde_json::to_vec(&pages).unwrap()).unwrap();
    }
}

#[test]
fn seeded_mutable_markdown_refuses_before_publication() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        std::fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    std::fs::write(dir.path().join("app.contract"),"component Reader\n  state source = \"initial\"\n  action change\n    source = \"changed\"\n  view\n    column\n      text source markup=\"markdown\"\n      button press=change\n        text \"Change\"\n").unwrap();
    for development in [false, true] {
        let out = dir.path().join("site");
        let result = exact_static_web::build(&exact_static_web::Build {
            app: dir.path().into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 1);
        assert_eq!(result.findings.len(), 1);
        let finding = &result.findings[0];
        assert_eq!(finding.id, "web.static-required");
        assert_eq!(
            finding.message,
            "Row Markdown text is not a row field path; read an ungated baked resource's list field directly or use constant Markdown"
        );
        assert_eq!(finding.range.as_ref().unwrap().line, 7);
        assert!(!out.exists());
    }
}
