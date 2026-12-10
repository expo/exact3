#[test]
fn publication_declarations_keep_the_widget_from_the_compiled_entry() {
    use std::{fs, os::unix::fs::symlink};

    let fixture = std::env::temp_dir().join(format!("exact-widget-input-{}", std::process::id()));
    fs::create_dir(&fixture).unwrap();
    let result = std::panic::catch_unwind(|| {
        let entry = fixture.join("app.contract");
        let watch = fixture.join("watch.contract");
        let manifest = serde_json::json!({
            "app": {"id": "example.widget", "name": "Widget"},
            "watch": {"source": "watch.contract", "component": "Wrist"},
            "widgets": [{"kind": "status", "title": "Status", "description": "Status",
                "component": "Card", "props": "Props", "families": ["systemSmall"],
                "refresh": "refreshStatus", "preview": {"label": "Ready"}}],
        });
        fs::write(fixture.join("app.json"), manifest.to_string()).unwrap();
        fs::write(
            fixture.join("with-widget.contract"),
            r#"type Props = {
  label: string,
}
component App:
  view:
    text "App"
component Card:
  props:
    label: string
  view:
    text label
"#,
        )
        .unwrap();
        let alternate = "component Other\n  view\n    text \"Different app\"\n";
        fs::write(fixture.join("without-widget.contract"), alternate).unwrap();
        let mut reference = None;
        for web in [false, true] {
            symlink("with-widget.contract", &entry).unwrap();
            fs::write(&watch, "component Wrist\n  view\n    text \"Watch\"\n").unwrap();
            let (compiled, _) = if web {
                crate::compile_web_source(&entry, Some(&fixture), true)
            } else {
                crate::compile_path_for_build(&entry, Default::default(), None)
                    .unwrap()
                    .compiled
            };
            let (plan, map) = compiled.unwrap();
            let map = map.unwrap();
            fs::remove_file(&entry).unwrap();
            symlink("without-widget.contract", &entry).unwrap();
            fs::write(&watch, alternate).unwrap();
            let declarations = map
                .publication_declarations(&plan, true, web)
                .unwrap()
                .unwrap();
            assert!(declarations.text.contains("refreshStatus"));
            assert!(declarations.replay);
            let combined = declarations.widget_sources.unwrap();
            assert!(combined
                .sources
                .iter()
                .any(|source| combined.str(source.name) == "refreshStatus"));
            if let Some(expected) = &reference {
                assert_eq!(&declarations.text, expected);
            }
            reference = Some(declarations.text);
            fs::remove_file(&entry).unwrap();
        }
    });
    fs::remove_dir_all(fixture).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}
