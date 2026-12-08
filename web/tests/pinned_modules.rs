#[test]
fn a_pinned_declaration_is_read_without_becoming_a_publication_file() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    write_fixture(&app, "clipboard.contract", "clipboard.read");

    for development in [false, true] {
        let out = temp.path().join(if development {
            "development"
        } else {
            "release"
        });
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.clone(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        assert!(out.join("index.html").is_file());
        let mut pending = vec![out];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                assert_ne!(entry.file_name(), "clipboard.json");
                if entry.file_type().unwrap().is_dir() {
                    pending.push(entry.path());
                }
            }
        }
    }
}

#[test]
fn static_publication_refuses_unsupported_packages_at_the_manifest_entry() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    write_fixture(app, "local-auth.contract", "local-auth");
    for development in [false, true] {
        let out = app.join("out");
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        let error = result.findings.first().unwrap();
        assert_eq!(error.id, "contract-module-target-unsupported");
        let range = error.range.as_ref().unwrap();
        assert_eq!(range.file, "app.json");
        assert!(error.message.starts_with("/packages/0:"));
        assert_eq!(result.exit_code, 1);
        assert!(!out.exists());
    }
}

fn write_fixture(app: &std::path::Path, name: &str, grant: &str) {
    let path = contract::root::sdk_root()
        .join("contract/cli/tests/fixtures/standard_modules")
        .join(name);
    let entry = app.join("app.contract");
    std::fs::copy(path, &entry).unwrap();
    let plan = contract::compile_path(&entry).unwrap();
    let packages: Vec<_> = plan.package_extensions().into_values().collect();
    let mut manifest: serde_json::Value = serde_json::from_str(
        &include_str!("../../apps/hello/app.json")
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    manifest["packages"] = serde_json::json!(packages);
    manifest["grants"] = serde_json::json!([grant]);
    std::fs::write(app.join("app.json"), manifest.to_string()).unwrap();
}
