use std::process::Command;

#[test]
fn a_build_without_bun_reports_its_brotli_counts() {
    let temp = tempfile::tempdir().unwrap();
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
    let output = Command::new(env!("CARGO_BIN_EXE_exact"))
        .arg("--static-web")
        .env("PATH", temp.path())
        .arg("build")
        .arg(app)
        .arg("--out")
        .arg(temp.path().join("site"))
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(result["findings"].as_array().unwrap().is_empty());
    let files = result["result"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    for file in files {
        assert!(file["brotli"].as_u64().unwrap() > 0);
        assert!(temp
            .path()
            .join("site")
            .join(file["file"].as_str().unwrap())
            .is_file());
    }
}

#[test]
fn binary_returns_one_envelope_with_the_matching_exit_code() {
    let temp = tempfile::tempdir().unwrap();
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
    let out = temp.path().join("site");
    for expected in [0, 3] {
        let output = Command::new(env!("CARGO_BIN_EXE_exact"))
            .arg("--static-web")
            .args([
                "build",
                app.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(expected));
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["envelope"], 1);
        assert_eq!(result["exit_code"], expected);
        assert_eq!(result["receipt"]["argv"][0], "build");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_exact"))
        .arg("--static-web")
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["verdict"], "usage");
    assert_eq!(result["findings"][0]["id"], "web.usage");
}

#[test]
fn seeded_static_web_agent_manifest_flag_is_opt_in() {
    let temp = tempfile::tempdir().unwrap();
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
    let default_out = temp.path().join("default-site");
    let manifest_out = temp.path().join("manifest-site");
    let prev_out = temp.path().join("manifest-dev-site");

    // 1. Default build omits .well-known/exact-agent.json.
    let def = Command::new(env!("CARGO_BIN_EXE_exact"))
        .arg("--static-web")
        .args([
            "build",
            app.to_str().unwrap(),
            "--out",
            default_out.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(def.status.code(), Some(0));
    assert!(!default_out.join(".well-known/exact-agent.json").exists());

    // 2. Opt-in --agent-manifest emits .well-known/exact-agent.json with 0 B delta on route files.
    let with_manifest = Command::new(env!("CARGO_BIN_EXE_exact"))
        .arg("--static-web")
        .args([
            "build",
            app.to_str().unwrap(),
            "--out",
            manifest_out.to_str().unwrap(),
            "--agent-manifest",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(with_manifest.status.code(), Some(0));
    let sidecar_path = manifest_out.join(".well-known/exact-agent.json");
    assert!(sidecar_path.is_file());
    let sidecar: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&sidecar_path).unwrap()).unwrap();
    assert_eq!(sidecar["schema_version"], 1);
    assert!(sidecar["manifest_digest"].as_str().unwrap().len() == 64);

    // Every default file matches byte-for-byte (0 B route HTML/CSS/JS growth).
    let def_json: serde_json::Value = serde_json::from_slice(&def.stdout).unwrap();
    for entry in def_json["result"]["files"].as_array().unwrap() {
        let rel = entry["file"].as_str().unwrap();
        assert_eq!(
            std::fs::read(default_out.join(rel)).unwrap(),
            std::fs::read(manifest_out.join(rel)).unwrap(),
            "default file `{rel}` changed when --agent-manifest was enabled"
        );
    }

    // 3. Compatible with --dev and --previous.
    let dev_prev = Command::new(env!("CARGO_BIN_EXE_exact"))
        .arg("--static-web")
        .args([
            "build",
            app.to_str().unwrap(),
            "--out",
            prev_out.to_str().unwrap(),
            "--dev",
            "--previous",
            manifest_out.to_str().unwrap(),
            "--agent-manifest",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(dev_prev.status.code(), Some(0));
    assert!(prev_out.join(".well-known/exact-agent.json").is_file());

    // 4. Repeated --agent-manifest and --fragment + --agent-manifest fail closed (exit 2).
    for bad_args in [
        vec![
            "build",
            app.to_str().unwrap(),
            "--out",
            temp.path().join("bad1").to_str().unwrap(),
            "--agent-manifest",
            "--agent-manifest",
            "--json",
        ],
        vec![
            "build",
            app.to_str().unwrap(),
            "--out",
            temp.path().join("bad2").to_str().unwrap(),
            "--fragment",
            "mount",
            "--agent-manifest",
            "--json",
        ],
    ] {
        let bad = Command::new(env!("CARGO_BIN_EXE_exact"))
            .arg("--static-web")
            .args(&bad_args)
            .output()
            .unwrap();
        assert_eq!(bad.status.code(), Some(2));
        let parsed: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
        assert_eq!(parsed["verdict"], "usage");
    }
}

#[test]
fn exact_build_web_writes_site_and_artifacts_and_refuses_missing_app() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Repro","app":{"id":"org.example.repro","name":"Repro"}}"#,
    )
    .unwrap();
    std::fs::write(
        app.join("app.contract"),
        "component App:\n  view:\n    text \"Hi\"\n",
    )
    .unwrap();

    // `exact build web --out DIR` actually builds the static site and reports real artifacts.
    let out = temp.path().join("site");
    let built = Command::new(env!("CARGO_BIN_EXE_exact"))
        .current_dir(&app)
        .args(["build", "web", "--out", out.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert_eq!(
        built.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&built.stdout).unwrap();
    assert_eq!(parsed["verdict"], "pass");
    assert!(
        !parsed["artifacts"].as_array().unwrap().is_empty(),
        "exact build web must report written artifacts: {parsed}"
    );
    assert!(
        out.join("index.html").is_file(),
        "index.html must be written"
    );

    // `exact build web --plan` checks host readiness without writing files.
    let plan_out = temp.path().join("plan-out");
    let planned = Command::new(env!("CARGO_BIN_EXE_exact"))
        .current_dir(&app)
        .args([
            "build",
            "web",
            "--plan",
            "--out",
            plan_out.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(planned.status.code(), Some(0));
    assert!(!plan_out.exists(), "--plan must not write output files");

    // `exact build web` in a directory without an app must fail loudly rather than passing silently.
    let empty = temp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let refused = Command::new(env!("CARGO_BIN_EXE_exact"))
        .current_dir(&empty)
        .args([
            "build",
            "web",
            "--out",
            temp.path().join("empty-out").to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_ne!(refused.status.code(), Some(0), "missing app must refuse");
}
