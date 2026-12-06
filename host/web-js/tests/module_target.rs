use std::path::Path;
use std::process::Command;

fn compile_saved(source: &Path, plan: &Path) {
    let (built, _) = contract::compile_path_for_build(source, Default::default(), Some("ios"))
        .unwrap()
        .compiled;
    let (compiled, map) = built.unwrap();
    let map = map.unwrap();
    let bytes = compiled.encode();
    std::fs::write(plan, &bytes).unwrap();
    let sidecar = contract::saved_package_admission(&bytes, &map, None);
    std::fs::write(contract::package_admission_path(plan), sidecar).unwrap();
    if let Some(locations) = contract::module_plan_map(&compiled, &bytes, &map, false) {
        std::fs::write(plan.with_extension("plan.map.json"), locations).unwrap();
    }
}

#[test]
fn web_js_inlines_source_and_names_the_use_in_a_compiled_component_refusal() {
    let dir =
        std::env::temp_dir().join(format!("exact-web-component-target-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("app.json"),
        r#"{"app":{"id":"example.inline","name":"Inline"}}"#,
    )
    .unwrap();
    let source = dir.join("app.contract");
    std::fs::write(&source, "component App\n  view\n    column\n      Badge(label=\"a\")\n      Badge(label=\"b\")\ncomponent Badge\n  props\n    label: string\n  view\n    text label\n").unwrap();
    let compiled = contract::compile_path(&source).unwrap();
    assert_eq!(compiled.component_uses.len(), 2);
    let encoded = dir.join("app.plan");
    compile_saved(&source, &encoded);

    let mut failures = Vec::new();
    for (mode, flags) in [
        ("release", &[][..]),
        ("development", &["--sites", "--dev-reload"][..]),
    ] {
        let out = dir.join(mode);
        let build = |input: &Path| {
            Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(input)
                .arg("-o")
                .arg(&out)
                .args(flags)
                .output()
                .unwrap()
        };
        let output = build(&source);
        if !output.status.success() {
            failures.push(format!("{mode} source: {output:?}"));
            continue;
        }
        let plan_bytes = std::fs::read(out.join("app.plan")).unwrap();
        let js = std::fs::read(out.join("app.js")).unwrap();
        let plan = exact_plan::Plan::decode(&plan_bytes).unwrap();
        if !plan.component_defs.is_empty() || plan.nodes.len() != 3 {
            failures.push(format!(
                "{mode}: expected an inline root with two text nodes"
            ));
        }
        let denied = build(&encoded);
        let stderr = String::from_utf8_lossy(&denied.stderr);
        if denied.status.code() != Some(1)
            || !stderr.contains("component `Badge` at component use 0")
            || !stderr.contains("Rebuild for web from Contract source")
            || std::fs::read(out.join("app.js")).unwrap() != js
            || std::fs::read(out.join("app.plan")).unwrap() != plan_bytes
        {
            failures.push(format!("{mode} compiled plan: {denied:?}"));
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn web_js_refuses_the_same_package_use_from_source_and_encoded_plan() {
    let dir = std::env::temp_dir().join(format!("exact-web-module-target-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let result = run(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    result.unwrap();
}

fn run(dir: &Path) -> Result<(), String> {
    let source = dir.join("app.contract");
    let fixture = contract::root::sdk_root()
        .join("contract/cli/tests/fixtures/standard_modules/local-auth.contract");
    std::fs::copy(fixture, &source).unwrap();
    let (plan, _) = contract::compile_path_all(&source, true).unwrap();
    let package = plan.str(plan.modules[0].package);
    let capability = package.rsplit('/').next().unwrap();
    std::fs::write(
        dir.join("app.json"),
        serde_json::json!({
            "app": {"id": "example.target", "name": "Target fixture"},
            "packages": [package],
            "grants": [capability],
            "apple": {"permissions": {"NSFaceIDUsageDescription": "Authenticate the app user."}},
        })
        .to_string(),
    )
    .unwrap();
    let encoded = dir.join("app.plan");
    compile_saved(&source, &encoded);

    let mut failures = Vec::new();
    for input in [&source, &encoded] {
        let out = dir.join(if input == &source {
            "source-out"
        } else {
            "encoded-out"
        });
        let output = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(input)
            .arg("-o")
            .arg(&out)
            .arg("--dev-reload")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let location = if input == &source {
            stderr.contains("app.json:0:0") && stderr.contains("/packages/0")
        } else {
            stderr.contains("app.contract:2:") && !stderr.contains("use authenticate")
        };
        let published = match std::fs::read_dir(&out) {
            Ok(entries) => entries.into_iter().any(|entry| {
                let name = entry.unwrap().file_name();
                name != "dev-sources.json"
                    && name != ".app.plan.exact-publication.lock"
                    && name != ".dev-sources.json.exact-publication.lock"
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.to_string()),
        };
        if output.status.code() != Some(1)
            || published
            || !location
            || !stderr.contains("contract-module-target-unsupported")
            || !stderr.contains(&format!("`{package}`"))
        {
            failures.push(format!("{}: {output:?}\n{stderr}", input.display()));
        }
    }
    let unrelated = dir.join("unrelated.txt");
    std::fs::write(&unrelated, "private-marker\nprivate-marker\n").unwrap();
    let mut edited: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("app.plan.map.json")).unwrap()).unwrap();
    edited["moduleUses"]["authenticate"][0] = serde_json::json!(unrelated);
    std::fs::write(dir.join("app.plan.map.json"), edited.to_string()).unwrap();
    let result = web(&encoded, &dir.join("out"));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("unrelated.txt:2:") && !stderr.contains("private-marker"),
        "{stderr}"
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[test]
fn a_source_error_keeps_the_development_watch_inputs() {
    let dir = std::env::temp_dir().join(format!("exact-web-module-watch-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = dir.join("app.contract");
    std::fs::write(
        &source,
        r#"use absent from "./absent.contract"
component App
  view
    text "Watch"
"#,
    )
    .unwrap();
    let out = dir.join("out");
    let result = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
        .arg("js")
        .arg(source)
        .arg("-o")
        .arg(&out)
        .arg("--dev-reload")
        .output()
        .unwrap();
    let inputs = std::fs::read_to_string(out.join("dev-sources.json"));
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(inputs.unwrap().contains("absent.contract"));
}

fn web(input: &Path, out: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
        .arg("js")
        .arg(input)
        .arg("-o")
        .arg(out)
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn encoded_web_admits_only_the_declaration_selected_at_compile() {
    let dir = std::env::temp_dir().join(format!("exact-web-override-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let run = || {
        let source = dir.join("app.contract");
        std::fs::write(
            &source,
            include_str!(
                "../../../contract/cli/tests/fixtures/standard_modules/clipboard.contract"
            ),
        )
        .unwrap();
        let mut declaration: serde_json::Value = serde_json::from_str(include_str!(
            "../../../modules/registry/declarations/clipboard.json"
        ))
        .unwrap();
        let package = declaration["name"].as_str().unwrap().to_owned();
        declaration["targetRefusals"]["web"] = serde_json::json!("Clipboard override refuses web");
        let workspace = dir.join("packages/clipboard");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("exact.json"), declaration.to_string()).unwrap();
        std::fs::write(
            workspace.join("package.json"),
            serde_json::json!({"name": package, "exports": "./exact.json"}).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("package.json"),
            serde_json::json!({"workspaces": ["packages/*"], "dependencies": { (package.clone()): "workspace:*" }}).to_string(),
        )
        .unwrap();
        let link = dir.join("node_modules").join(&package);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&workspace, &link).unwrap();
        let encoded = dir.join("app.plan");
        std::fs::write(
            dir.join("app.json"),
            serde_json::json!({"app": {"id": "example.override", "name": "Override"},
                "packages": [package], "grants": ["clipboard.read"]})
            .to_string(),
        )
        .unwrap();
        compile_saved(&source, &encoded);
        let out = dir.join("out");
        for input in [&source, &encoded] {
            let result = web(input, &out);
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert_eq!(result.status.code(), Some(1), "{stderr}");
            assert!(
                stderr.contains("contract-module-target-unsupported")
                    && stderr.contains("Clipboard override refuses web"),
                "{stderr}"
            );
        }
        std::fs::remove_file(link).unwrap();
        let result = web(&encoded, &out);
        assert_eq!(result.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("contract-use-standard-unavailable")
        );
        assert!(!out.exists());
    };
    let result = std::panic::catch_unwind(run);
    std::fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn a_saved_plan_refuses_a_revoked_grant_before_creating_output() {
    let dir = std::env::temp_dir().join(format!("exact-web-revoked-grant-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let result = std::panic::catch_unwind(|| {
        let source = dir.join("app.contract");
        std::fs::write(
            &source,
            concat!(
                include_str!("../../../contract/cli/tests/fixtures/standard_modules/clipboard.contract"),
                "\nshape Props\n  label: string\ncomponent Status\n  props\n    label: string\n  view\n    text label\n",
            ),
        )
        .unwrap();
        let declaration: serde_json::Value = serde_json::from_str(include_str!(
            "../../../modules/registry/declarations/clipboard.json"
        ))
        .unwrap();
        let mut manifest = serde_json::json!({"app": {"id": "example.clipboard", "name": "Clipboard"},
            "packages": [declaration["name"]], "grants": ["clipboard.read"],
            "widgets": [{"kind": "status", "title": "Status", "description": "A card",
                "component": "Status", "props": "Props", "families": ["systemSmall"],
                "refresh": "refreshStatus", "preview": {"label": "Card"}}]});
        let write_manifest = |value: &serde_json::Value| {
            std::fs::write(dir.join("app.json"), value.to_string()).unwrap()
        };
        write_manifest(&manifest);
        let built = dir.join("built");
        let output = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(&source)
            .arg("--app")
            .arg(&dir)
            .arg("-o")
            .arg(&built)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let declarations = std::fs::read_to_string(built.join("app.contract.d.ts")).unwrap();
        assert!(declarations.contains("refreshStatus"), "{declarations}");
        let plan = built.join("app.plan");
        let publish = |out: &Path, flags: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(&plan)
                .args(["--app", "."])
                .arg("-o")
                .arg(out)
                .args(flags)
                .current_dir(&dir)
                .output()
                .unwrap()
        };
        std::fs::remove_file(&source).unwrap();
        let allowed = dir.join("allowed");
        let accepted = publish(&allowed, &[]);
        assert!(accepted.status.success(), "{accepted:?}");
        assert_eq!(
            std::fs::read(allowed.join("app.contract.d.ts")).unwrap(),
            declarations.as_bytes()
        );
        assert!(!contract::package_admission_path(&allowed.join("app.plan")).exists());
        assert!(!allowed.join("app.plan").exists());
        std::fs::write(
            &source,
            "component App\n  view\n    text \"Clipboard removed\"\n",
        )
        .unwrap();
        manifest["grants"] = serde_json::json!([]);
        write_manifest(&manifest);
        for (mode, flags) in [
            ("release", &[][..]),
            ("development", &["--sites", "--dev-reload"][..]),
        ] {
            let out = dir.join(mode);
            let output = publish(&out, flags);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(1), "{mode}: {stderr}");
            assert!(
                stderr.contains("manifest-grant-missing") && stderr.contains("clipboard.read"),
                "{stderr}"
            );
            assert!(!out.exists());
        }

        manifest["watch"] =
            serde_json::json!({"source": "watch.contract", "component": "Clipboard"});
        let watch = include_str!(
            "../../../contract/cli/tests/fixtures/standard_modules/clipboard.contract"
        );
        let component = watch
            .lines()
            .find_map(|line| line.strip_prefix("component "))
            .unwrap();
        manifest["watch"]["component"] = component.into();
        std::fs::write(dir.join("watch.contract"), watch).unwrap();
        write_manifest(&manifest);
        let source_out = dir.join("watch-source");
        let output = web(&source, &source_out);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(
            stderr.contains("manifest-grant-missing") && stderr.contains("clipboard.read"),
            "{stderr}"
        );
        assert!(!source_out.exists());
        let contacts: serde_json::Value = serde_json::from_str(include_str!(
            "../../../modules/registry/declarations/contacts.json"
        ))
        .unwrap();
        let contacts = contacts["name"].as_str().unwrap();
        manifest["grants"] = serde_json::json!(["clipboard.read"]);
        manifest["watch"]["component"] = "Wrist".into();
        manifest["packages"] = serde_json::json!([declaration["name"], contacts]);
        write_manifest(&manifest);
        let watch = format!(
            "use listContacts from {contacts:?}\nroutes nav\n  home \"/\"\n  contact \"/contacts/:id\" render=build pages=listContacts()\ncomponent Wrist\n  view\n    text \"Contacts\"\n"
        );
        std::fs::write(dir.join("watch.contract"), watch).unwrap();
        std::fs::remove_file(&source).unwrap();
        let saved_out = dir.join("watch-saved");
        let output = publish(&saved_out, &[]);
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{error}");
        assert!(
            error.contains("manifest-grant-missing") && error.contains("contacts"),
            "{error}"
        );
        assert!(!saved_out.exists());
    });
    std::fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn selected_app_owns_source_admission() {
    let dir = std::env::temp_dir().join(format!("exact-web-selected-app-{}", std::process::id()));
    let app = dir.join("app");
    let source_root = dir.join("source");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::create_dir(&source_root).unwrap();
    let result = std::panic::catch_unwind(|| {
        let source = source_root.join("app.contract");
        std::fs::write(
            &source,
            include_str!(
                "../../../contract/cli/tests/fixtures/standard_modules/clipboard.contract"
            ),
        )
        .unwrap();
        let declaration: serde_json::Value = serde_json::from_str(include_str!(
            "../../../modules/registry/declarations/clipboard.json"
        ))
        .unwrap();
        let manifest = |grants: &[&str]| {
            serde_json::json!({
                "app": {"id": "example.selected", "name": "Selected"},
                "packages": [declaration["name"]], "grants": grants,
            })
            .to_string()
        };
        std::fs::write(source_root.join("app.json"), manifest(&["clipboard.read"])).unwrap();
        std::fs::write(app.join("app.json"), manifest(&[])).unwrap();
        let out = dir.join("published");
        let build = || {
            Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(&source)
                .arg("--app")
                .arg(&app)
                .arg("-o")
                .arg(&out)
                .output()
                .unwrap()
        };
        let refused = build();
        let error = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(1), "{error}");
        assert!(
            error.contains("manifest-grant-missing") && error.contains("clipboard.read"),
            "{error}"
        );
        assert!(
            error.contains(&app.join("app.json").display().to_string()),
            "{error}"
        );
        assert!(!out.exists());
        std::fs::write(app.join("app.json"), manifest(&["clipboard.read"])).unwrap();
        let accepted = build();
        assert!(accepted.status.success(), "{accepted:?}");
    });
    std::fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[cfg(unix)]
#[test]
fn saved_plan_requires_the_shape_roster_and_replays_the_canonical_importer() {
    use std::{fs, os::unix::fs::symlink};

    let dir = std::env::temp_dir().join(format!("exact-web-shape-importer-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let result = std::panic::catch_unwind(|| {
        let app = dir.join("app");
        let ui = app.join("ui");
        fs::create_dir_all(&ui).unwrap();
        let implementation = app.join("node_modules/fixture-shapes");
        fs::create_dir_all(&implementation).unwrap();
        fs::write(
            implementation.join("package.json"),
            r#"{"name":"fixture-shapes","exports":"./exact.json"}"#,
        )
        .unwrap();
        fs::write(implementation.join("exact.json"), r#"{"kind":"implementation","name":"fixture-shapes","shapes":{"Opaque":{"label":"string"}}}"#).unwrap();
        fs::write(
            app.join("app.json"),
            r#"{"app":{"id":"example.shapes","name":"Shapes"},"packages":["fixture-shapes"]}"#,
        )
        .unwrap();
        fs::write(ui.join("main.contract"), "use Opaque from \"./providers.contract\"\ncomponent App\n  view\n    text \"Shapes\"\n").unwrap();
        fs::write(
            ui.join("providers.contract"),
            "use Opaque from \"fixture-shapes\"\n",
        )
        .unwrap();
        let source = app.join("app.contract");
        symlink("ui/main.contract", &source).unwrap();
        let built = dir.join("compiled");
        let compiled = web(&source, &built);
        assert!(compiled.status.success(), "{compiled:?}");
        let plan = built.join("app.plan");
        let bytes = fs::read(&plan).unwrap();
        assert!(exact_plan::Plan::decode(&bytes)
            .unwrap()
            .package_extensions()
            .is_empty());
        let record: serde_json::Value =
            serde_json::from_slice(&fs::read(contract::package_admission_path(&plan)).unwrap())
                .unwrap();
        assert_eq!(record["packages"][0]["name"], "fixture-shapes");
        assert_eq!(record["importer"], "ui");
        let publish = |plan: &Path, out: &Path| {
            Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(plan)
                .arg("--app")
                .arg(&app)
                .arg("-o")
                .arg(out)
                .output()
                .unwrap()
        };
        fs::remove_file(source).unwrap();
        let missing = dir.join("missing.plan");
        fs::write(&missing, bytes).unwrap();
        let manifest = fs::read(app.join("app.json")).unwrap();
        fs::write(
            app.join("app.json"),
            r#"{"app":{"id":"example.shapes","name":"Shapes"}}"#,
        )
        .unwrap();
        let refused = publish(&missing, &dir.join("refused"));
        let error = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(1), "{error}");
        assert!(
            error.contains("sidecar is missing") && error.contains("rebuild from source"),
            "{error}"
        );
        assert!(!dir.join("refused").exists());
        fs::write(app.join("app.json"), manifest).unwrap();
        let saved = publish(&plan, &dir.join("accepted"));
        assert!(saved.status.success(), "{saved:?}");
    });
    fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[cfg(unix)]
#[test]
fn saved_plan_replays_nested_installations_and_preserves_a_shape_only_implementation() {
    use serde_json::json;
    use std::{fs, os::unix::fs::symlink};

    let dir = std::env::temp_dir().join(format!("exact-web-saved-roster-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let result = std::panic::catch_unwind(|| {
        let app = dir.join("app");
        let library = dir.join("library");
        let camera = library.join("node_modules/fixture-camera");
        let implementation = app.join("node_modules/fixture-shapes");
        for path in [&camera, &implementation, &library.join("ui")] {
            fs::create_dir_all(path).unwrap();
        }
        let write =
            |path: &Path, value: serde_json::Value| fs::write(path, value.to_string()).unwrap();
        write(
            &app.join("package.json"),
            json!({"dependencies": {"fixture-library": "file:../library"}}),
        );
        write(
            &library.join("package.json"),
            json!({"name": "fixture-library", "exports": "./ui/card.contract"}),
        );
        symlink(&library, app.join("node_modules/fixture-library")).unwrap();
        write(
            &camera.join("package.json"),
            json!({"name": "fixture-camera", "exports": "./exact.json"}),
        );
        let declaration = camera.join("exact.json");
        write(
            &declaration,
            json!({"kind": "interface", "name": "fixture-camera",
            "names": [{"send": "capture", "answers": null, "grants": ["device.camera"]}]}),
        );
        write(
            &implementation.join("package.json"),
            json!({"name": "fixture-shapes", "exports": "./exact.json"}),
        );
        write(
            &implementation.join("exact.json"),
            json!({"kind": "implementation", "name": "fixture-shapes",
            "shapes": {"Opaque": {"label": "string"}}}),
        );
        write(
            &app.join("app.json"),
            json!({"app": {"id": "example.roster", "name": "Roster"},
            "packages": ["fixture-camera", "fixture-shapes"], "grants": ["device.camera"]}),
        );
        fs::write(library.join("ui/card.contract"), "use capture from \"fixture-camera\"\ncomponent Card\n  action take\n    capture()\n  view\n    button \"Take\" press=take\n").unwrap();
        let source = app.join("app.contract");
        fs::write(&source, "use Card from \"fixture-library\"\nuse Opaque from \"fixture-shapes\"\ncomponent App\n  view\n    Card()\n").unwrap();
        let built = dir.join("compiled");
        let output = web(&source, &built);
        assert!(output.status.success(), "{output:?}");
        let plan = built.join("app.plan");
        let data = fs::read(&plan).unwrap();
        let decoded = exact_plan::Plan::decode(&data).unwrap();
        assert!(!decoded
            .package_extensions()
            .into_values()
            .any(|name| name == "fixture-shapes"));
        let sidecar = fs::read(contract::package_admission_path(&plan)).unwrap();
        assert!(!sidecar
            .windows(dir.as_os_str().as_encoded_bytes().len())
            .any(|window| window == dir.as_os_str().as_encoded_bytes()));
        fs::remove_file(&source).unwrap();
        let publish = |out: &Path| {
            Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(&plan)
                .arg("--app")
                .arg(&app)
                .arg("-o")
                .arg(out)
                .output()
                .unwrap()
        };
        let output = publish(&dir.join("accepted"));
        assert!(output.status.success(), "{output:?}");
        fs::rename(&declaration, declaration.with_extension("removed")).unwrap();
        let refused = dir.join("refused");
        let output = publish(&refused);
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{error}");
        assert!(error.contains("cannot verify `fixture-camera`"), "{error}");
        assert!(!refused.exists());
    });
    fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[cfg(unix)]
#[test]
fn saved_workspace_admission_checks_only_reached_operations_and_the_selected_digest() {
    use serde_json::json;

    let dir = std::env::temp_dir().join(format!(
        "exact-web-workspace-admission-{}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let result = std::panic::catch_unwind(|| {
        let source = dir.join("app.contract");
        let manifest = dir.join("app.json");
        let library = dir.join("library");
        let installs = dir.join("node_modules/@fixture");
        std::fs::create_dir(&library).unwrap();
        std::fs::create_dir_all(&installs).unwrap();
        std::os::unix::fs::symlink(&library, installs.join("camera")).unwrap();
        let package = "@fixture/camera";
        let clipboard: serde_json::Value = serde_json::from_str(include_str!(
            "../../../modules/registry/declarations/clipboard.json"
        ))
        .unwrap();
        let clipboard = clipboard["name"].as_str().unwrap();
        let write = |path: &Path, value: &serde_json::Value| {
            std::fs::write(path, value.to_string()).unwrap()
        };
        write(
            &dir.join("package.json"),
            &json!({"workspaces": ["library"], "dependencies": {(package): "workspace:*"}}),
        );
        write(
            &library.join("package.json"),
            &json!({"name": package, "exports": "./exact.json"}),
        );
        let interface = library.join("exact.json");
        let mut declaration = json!({
            "kind": "interface", "name": package,
            "names": [
                {"send": "readCamera", "answers": null, "grants": {"*": {"line": "device.camera"}}},
                {"send": "writeCamera", "answers": null, "grants": ["camera.write"]},
                {"event": "shutter", "on": "root", "raised": "emit", "hold": 1, "grants": ["camera.shutter"]}
            ]
        });
        write(&interface, &declaration);
        let mut app = json!({"app": {"id": "test.camera", "name": "Camera"},
            "packages": [package, clipboard], "grants": ["camera.shutter"]});
        write(&manifest, &app);
        let base = format!(
            "use readText from {clipboard:?}\nuse readCamera, shutter as heard from {package:?}\n{}",
            concat!(
            "component App\n  state open = false\n",
            "  action opened\n    open = true\n",
            "  action read\n    readCamera()\n",
            "  view\n    column heard=opened\n      button \"Read\" press=read\n",
            "      text \"exact.package-admission.v1\"\n",
            ),
        );
        let built = dir.join("built");
        std::fs::write(
            &source,
            base.replace("    readCamera()\n", "    open = false\n"),
        )
        .unwrap();
        let event_only = web(&source, &built);
        assert!(event_only.status.success(), "{event_only:?}");
        let plan = built.join("app.plan");
        let bytes = std::fs::read(&plan).unwrap();
        let decoded = exact_plan::Plan::decode(&bytes).unwrap();
        assert_eq!(decoded.module_events.len(), 1);
        assert_eq!(decoded.str(decoded.module_events[0].declared), "shutter");
        // A saved event row independently carries the operation even
        // when the recorded source reach omits it.
        let sidecar = contract::package_admission_path(&plan);
        let mut record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&sidecar).unwrap()).unwrap();
        assert_eq!(record["digest"], contract::plan_digest(&bytes));
        assert_eq!(
            decoded
                .strings
                .iter()
                .filter(|s| *s == "exact.package-admission.v1")
                .count(),
            1
        );
        assert!(!decoded
            .strings
            .iter()
            .any(|s| s.contains(&record["packages"].to_string())));
        let camera = record["packages"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["name"] == package)
            .unwrap();
        assert_eq!(camera["operations"], json!(["shutter"]));
        camera["operations"] = json!([]);
        let event_row_plan = dir.join("event.plan");
        std::fs::write(&event_row_plan, &bytes).unwrap();
        write(&contract::package_admission_path(&event_row_plan), &record);
        let publish = |input: &Path, out: &Path| {
            Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(input)
                .arg("--app")
                .arg(&dir)
                .arg("-o")
                .arg(out)
                .output()
                .unwrap()
        };
        app["grants"] = json!([]);
        write(&manifest, &app);
        for input in [&source, &plan, &event_row_plan] {
            let refused = publish(input, &dir.join("refused"));
            let error = String::from_utf8_lossy(&refused.stderr);
            assert_eq!(refused.status.code(), Some(1), "{error}");
            assert!(
                error.contains("manifest-grant-missing") && error.contains("camera.shutter"),
                "{error}"
            );
        }

        std::fs::write(&source, base).unwrap();
        app["grants"] = json!(["camera.shutter"]);
        write(&manifest, &app);
        let refused = web(&source, &dir.join("no-camera"));
        let error = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(1), "{error}");
        assert!(
            error.contains("manifest-grant-missing") && error.contains("device.camera"),
            "{error}"
        );

        app["grants"] = json!(["device.camera", "camera.shutter"]);
        write(&manifest, &app);
        let compiled = web(&source, &built);
        assert!(compiled.status.success(), "{compiled:?}");
        let decoded = exact_plan::Plan::decode(&std::fs::read(&plan).unwrap()).unwrap();
        assert!(decoded
            .modules
            .iter()
            .any(|row| decoded.str(row.declared) == "writeCamera"));
        std::fs::remove_file(&source).unwrap();
        let accepted = publish(&plan, &dir.join("saved"));
        assert!(accepted.status.success(), "{accepted:?}");
        let current = std::fs::read(&sidecar).unwrap();
        write(&sidecar, &record);
        let mismatch = publish(&plan, &dir.join("mismatched"));
        let error = String::from_utf8_lossy(&mismatch.stderr);
        assert_eq!(mismatch.status.code(), Some(1), "{error}");
        assert!(
            error.contains("sidecar belongs to different plan bytes"),
            "{error}"
        );
        assert!(!dir.join("mismatched").exists());
        std::fs::write(&sidecar, current).unwrap();

        app["packages"] = json!([package, clipboard, "@fixture/unused"]);
        write(&manifest, &app);
        let refused = publish(&plan, &dir.join("unused"));
        let error = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(1), "{error}");
        assert!(
            error.contains("manifest-package-unused") && error.contains("@fixture/unused"),
            "{error}"
        );

        declaration["names"][0]["grants"] = json!([]);
        write(&interface, &declaration);
        app["packages"] = json!([package, clipboard]);
        write(&manifest, &app);
        let refused = publish(&plan, &dir.join("changed"));
        let error = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(1), "{error}");
        assert!(
            error.contains("cannot verify") && error.contains(package),
            "{error}"
        );
    });
    std::fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn rendering_a_saved_plan_preserves_the_installed_plan_pair() {
    let dir = std::env::temp_dir().join(format!("exact-web-plan-pair-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let result = std::panic::catch_unwind(|| {
        std::fs::write(
            dir.join("app.json"),
            r#"{"app":{"id":"example.plan-pair","name":"Plan pair"}}"#,
        )
        .unwrap();
        let source = dir.join("app.contract");
        let installed = dir.join("installed");
        let plan = installed.join("app.plan");
        let sidecar = contract::package_admission_path(&plan);
        let capture = || {
            (
                std::fs::read(&plan).unwrap(),
                std::fs::read(&sidecar).unwrap(),
            )
        };
        std::fs::write(&source, "component App\n  view\n    text \"First\"\n").unwrap();
        let first = web(&source, &installed);
        assert!(first.status.success(), "{first:?}");
        let a = capture();
        let next = dir.join("saved.plan");
        std::fs::write(&source, "component App\n  view\n    text \"Second\"\n").unwrap();
        compile_saved(&source, &next);
        assert_ne!(std::fs::read(&next).unwrap(), a.0);
        let second = web(&next, &installed);
        assert!(second.status.success(), "{second:?}");
        assert_eq!(capture(), a);
        assert!(std::fs::read_to_string(installed.join("app.js"))
            .unwrap()
            .contains("Second"));
        let all_output = || -> std::collections::BTreeMap<_, _> {
            std::fs::read_dir(&installed)
                .unwrap()
                .map(|entry| entry.unwrap())
                .filter(|entry| entry.file_type().unwrap().is_file())
                .map(|entry| (entry.file_name(), std::fs::read(entry.path()).unwrap()))
                .collect()
        };
        let before = all_output();
        std::fs::write(
            &source,
            "component Changed\n  view\n    text \"Third\" font-size=32\n",
        )
        .unwrap();
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .open(installed.join(".app.plan.exact-publication.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let busy = web(&source, &installed);
        assert_eq!(busy.status.code(), Some(1), "{busy:?}");
        assert!(String::from_utf8_lossy(&busy.stderr).contains("contract-output-write"));
        assert_eq!(all_output(), before);
        assert!(!installed.join(".app.plan.exact-publication").exists());
        drop(lock);
        let changed = web(&source, &installed);
        assert!(changed.status.success(), "{changed:?}");
        let (plan_bytes, record) = capture();
        assert_ne!(plan_bytes, a.0);
        let record: serde_json::Value = serde_json::from_slice(&record).unwrap();
        assert_eq!(record["digest"], contract::plan_digest(&plan_bytes));
    });
    std::fs::remove_dir_all(dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

fn with_instrument(label: &str, check: impl FnOnce(&Path, &Path)) {
    use serde_json::json;
    use std::fs;
    let app = std::env::temp_dir().join(format!(
        "exact-web-instrument-{label}-{}",
        std::process::id()
    ));
    fs::create_dir(&app).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let package = app.join("node_modules/fixture-instrument");
        fs::create_dir_all(package.join("web")).unwrap();
        fs::write(
            package.join("package.json"),
            json!({
                "name": "fixture-instrument", "version": "1.0.0",
                "exports": {".": "./exact.json", "./web": "./web/exact.json"}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            package.join("exact.json"),
            json!({
                "kind": "interface", "name": "fixture-instrument",
                "names": [{"send": "measure", "answers": null}]
            })
            .to_string(),
        )
        .unwrap();
        check(&app, &package.join("web/exact.json"));
    }));
    fs::remove_dir_all(&app).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn implementation_only_operation_requires_its_grant_in_source_and_saved_plans() {
    use serde_json::json;
    use std::fs;
    with_instrument("grant", |app, implementation| {
        let manifest = app.join("app.json");
        let mut policy = json!({"app": {"id": "test.instrument", "name": "Instrument"},
            "packages": ["fixture-instrument"], "grants": []});
        let source = app.join("app.contract");
        fs::write(&source, "use calibrate from \"fixture-instrument/web\"\ncomponent App\n  action adjust\n    calibrate()\n  view\n    button \"Calibrate\" press=adjust\n").unwrap();
        fs::write(
            implementation,
            json!({
                "kind": "implementation", "name": "fixture-instrument",
                "implements": "fixture-instrument@^1.0.0", "targets": ["web"],
                "names": [{"send": "calibrate", "answers": null, "grants": ["device.camera"]}]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(&manifest, policy.to_string()).unwrap();
        let errors = contract::preflight(app, Some("web")).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error.code == "manifest-grant-missing"
                    && error.name.as_deref() == Some("device.camera")),
            "{errors:?}"
        );
        policy["grants"] = json!(["device.camera"]);
        fs::write(&manifest, policy.to_string()).unwrap();
        let built = app.join("built");
        let first = web(&source, &built);
        assert!(first.status.success(), "{first:?}");
        let saved = built.join("app.plan");
        policy["grants"] = json!([]);
        fs::write(&manifest, policy.to_string()).unwrap();
        let attempt = Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
            .arg("js")
            .arg(saved)
            .arg("--app")
            .arg(app)
            .arg("-o")
            .arg(app.join("refused"))
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&attempt.stderr);
        assert_eq!(attempt.status.code(), Some(1), "{error}");
        assert!(
            error.contains("manifest-grant-missing") && error.contains("device.camera"),
            "{error}"
        );
        assert!(!app.join("refused").exists());
    });
}

#[test]
fn implementation_subpath_accepts_interface_settings_and_still_refuses_unknown_keys() {
    use serde_json::json;
    use std::fs;
    with_instrument("settings", |app, implementation| {
        let interface = implementation
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("exact.json");
        let mut declaration: serde_json::Value =
            serde_json::from_slice(&fs::read(&interface).unwrap()).unwrap();
        declaration["config"] = json!({"web":{"endpoint":{"type":"string","required":true}}});
        fs::write(interface, declaration.to_string()).unwrap();
        fs::write(
            implementation,
            json!({
                "kind":"implementation","implements":"fixture-instrument@1.x","targets":["web"],
                "names":[{"send":"calibrate","answers":null}]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(app.join("app.contract"), "use calibrate from \"fixture-instrument/web\"\ncomponent App\n  action adjust\n    calibrate()\n  view\n    button \"Calibrate\" press=adjust\n").unwrap();
        let mut manifest = json!({"app":{"id":"test.settings","name":"Settings"},
            "packages":{"fixture-instrument":{"web":{"endpoint":"example.test"}}}});
        let write = |manifest: &serde_json::Value| {
            fs::write(app.join("app.json"), manifest.to_string()).unwrap()
        };
        write(&manifest);
        contract::preflight(app, Some("web")).unwrap();
        let out = app.join("built");
        let first = web(&app.join("app.contract"), &out);
        assert!(first.status.success(), "{first:?}");
        let replay = || {
            Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(out.join("app.plan"))
                .arg("--app")
                .arg(app)
                .arg("-o")
                .arg(app.join("replay"))
                .output()
                .unwrap()
        };
        assert!(replay().status.success());
        manifest["packages"]["fixture-instrument"]["web"]["unknown"] = json!(true);
        write(&manifest);
        let errors = contract::preflight(app, Some("web")).unwrap_err();
        assert_eq!(
            errors
                .iter()
                .filter(|e| e.pointer.ends_with("/unknown"))
                .count(),
            1
        );
        let refused = replay();
        assert!(!refused.status.success());
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains("/web/unknown"),
            "{refused:?}"
        );
    });
}

#[test]
fn replay_refuses_an_edited_shapeless_implementation_declaration() {
    use serde_json::json;
    use std::fs;
    with_instrument("options", |app, implementation| {
        let source = app.join("app.contract");
        fs::write(
            app.join("app.json"),
            json!({"app": {"id": "test.instrument", "name": "Instrument"},
            "packages": ["fixture-instrument"]})
            .to_string(),
        )
        .unwrap();
        fs::write(&source, "use measure from \"fixture-instrument\"\ncomponent App\n  action read\n    measure(web.scale=12)\n  view\n    button \"Measure\" press=read\n").unwrap();
        let mut declaration = json!({
            "kind": "implementation", "name": "fixture-instrument", "platform": "web",
            "implements": "fixture-instrument@^1.0.0", "options": {"measure": {"scale": "number"}}
        });
        fs::write(implementation, declaration.to_string()).unwrap();
        let built = app.join("built");
        let first = web(&source, &built);
        assert!(first.status.success(), "{first:?}");
        let saved = built.join("app.plan");
        let replay = || {
            Command::new(env!("CARGO_BIN_EXE_exact-web-js"))
                .arg("js")
                .arg(&saved)
                .arg("--app")
                .arg(app)
                .arg("-o")
                .arg(app.join("replay"))
                .output()
                .unwrap()
        };
        let accepted = replay();
        assert!(accepted.status.success(), "{accepted:?}");
        let previous = fs::read(app.join("replay/app.js")).unwrap();
        declaration["options"]["measure"]["scale"] = json!("string");
        fs::write(implementation, declaration.to_string()).unwrap();
        let attempt = replay();
        let error = String::from_utf8_lossy(&attempt.stderr);
        assert_eq!(attempt.status.code(), Some(1), "{error}");
        assert!(
            error.contains("compiled implementation declaration digest")
                && error.contains("fixture-instrument"),
            "{error}"
        );
        assert_eq!(fs::read(app.join("replay/app.js")).unwrap(), previous);
    });
}

#[path = "module_target/account.rs"]
mod account;
