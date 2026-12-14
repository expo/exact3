use std::path::{Path, PathBuf};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
#[test]
fn constant_markdown_lowers_to_existing_rows() {
    let mut pages = serde_json::Map::new();
    for live in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::copy(
            root().join("apps/hello/app.json"),
            dir.path().join("app.json"),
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
        &root().join("apps/hello/app.contract"),
        include_str!("root-markup.contract"),
    )
    .unwrap();
    let runner = exact_core_engine::project_static_snapshot(&plan, &[]).unwrap();
    let key = runner.tree().find_by_test_id("markup")[0];
    let text = runner
        .tree()
        .node_by_key(key)
        .unwrap()
        .props
        .str(exact_kernel_style::PropId::Text)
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
fn fixed_markdown_keeps_its_formatting_on_an_interactive_page() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        root().join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    let source = r#"component Reader:
  state dish = "Lunch"
  derive title = `**${dish}**`
  state count = 0
  action add:
    count = count + 1
  view:
    column:
      text title markup="markdown"
      button press=add:
        text `${count}`
"#;
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    for development in [false, true] {
        let out = dir.path().join(if development { "dev" } else { "release" });
        let result = exact_static_web::build(&exact_static_web::Build {
            app: dir.path().into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains("font-weight:700;\">Lunch</span>"), "{html}");
    }
}

#[test]
fn seeded_mutable_markdown_refuses_before_publication() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        root().join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    for (name, state, write) in [
        (
            "button",
            "state source = \"initial\"",
            "source = \"changed\"",
        ),
        (
            "persisted",
            "state source = \"initial\" persist",
            "n = n + 1",
        ),
    ] {
        let source = format!(
            "component Reader:\n  {state}\n  state n = 0\n  action change:\n    {write}\n  view:\n    column:\n      text source markup=\"markdown\"\n      button press=change:\n        text `Change ${{n}}`\n"
        );
        std::fs::write(dir.path().join("app.contract"), source).unwrap();
        for development in [false, true] {
            let out = dir.path().join(format!("{name}-{development}"));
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
                "`markup=\"markdown\"` on static web renders at build time from constant text or a static `data`/baked resource field; it cannot read mutable state"
            );
            assert_eq!(finding.range.as_ref().unwrap().line, 8);
            assert!(finding.fixes[0].title.contains("typed text runs"));
            assert_eq!(
                finding.doc,
                "web/AUTHORING.md#formatted-replies-and-ordered-history"
            );
            assert!(!out.exists());
        }
    }
}

#[test]
fn control_needs_includes_source_location_tag_and_test_id() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        root().join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("app.contract"),
        "component Form\n  state tip = \"15\"\n  action setTip(v: string)\n    tip = v\n  action reset\n    tip = \"15\"\n  view\n    column\n      input type=\"text\" value=tip input=setTip aria-label=\"Tip\" testId=\"tip-box\"\n      button press=reset\n        text \"Reset\"\n",
    )
    .unwrap();
    let out = dir.path().join("site");
    let result = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().into(),
        out,
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let sources = result.result["control_needs"]["index.html"]["control_sources"]
        .as_array()
        .expect("control_sources array");
    assert_eq!(sources.len(), 1, "{sources:?}");
    assert_eq!(sources[0]["test_id"], "tip-box");
    assert_eq!(sources[0]["tag"], "input");
    assert!(
        sources[0]["source"]
            .as_str()
            .is_some_and(|s| s.ends_with("app.contract:9")),
        "expected app.contract:9 source location, got {:?}",
        sources[0]
    );
}
