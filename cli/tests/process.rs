//! The binary: its exit status agrees with the envelope's verdict for every
//! verb, `--json` prints one envelope on stdout, and a refusal for a
//! terminal goes to stderr (LLP 1172.010 E6).

use std::process::Command;

#[test]
#[cfg(all(debug_assertions, unix))]
fn the_process_cli_does_not_link_module_startup() {
    let mut nm = if cfg!(target_os = "macos") {
        let mut command = Command::new("xcrun");
        command.arg("llvm-nm");
        command
    } else {
        Command::new("nm")
    };
    let symbols = nm
        .args(["--demangle", "--defined-only", env!("CARGO_BIN_EXE_exact")])
        .output()
        .unwrap();
    assert!(symbols.status.success(), "{:?}", symbols.stderr);
    let symbols = String::from_utf8_lossy(&symbols.stdout);
    assert!(
        symbols.contains("exact_session::startup::start_process"),
        "the binary's process startup should be visible in the symbol table"
    );
    let linked: Vec<_> = symbols
        .lines()
        .filter(|symbol| is_module_startup(symbol))
        .collect();
    assert!(linked.is_empty(), "module startup symbols: {linked:?}");
}

#[cfg(all(debug_assertions, unix))]
fn is_module_startup(symbol: &str) -> bool {
    symbol.contains("exact_session::carried::start_module")
        || symbol.contains("exact_session::origin::start_module")
}

#[test]
#[cfg(all(debug_assertions, unix))]
fn the_link_check_detects_both_module_starters_and_their_closures() {
    for starter in [
        "exact_session::carried::start_module",
        "exact_session::origin::start_module",
    ] {
        assert!(is_module_startup(starter));
        assert!(is_module_startup(&format!("{starter}::{{closure}}")));
        assert!(is_module_startup(&format!("{starter}::<Fixture>")));
    }
    assert!(!is_module_startup("exact_session::origin::start"));
}

fn exact(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(args)
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .output()
        .unwrap();
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (
        out.status.code().expect("exited, not killed"),
        text(out.stdout),
        text(out.stderr),
    )
}

#[test]
fn exit_status_agrees_with_the_verdict_for_every_verb() {
    let cases: &[(&[&str], i32, &str)] = &[
        (&["help"], 0, "pass"),
        (&["version"], 0, "pass"),
        (&["ops", "fix"], 0, "pass"),
        (&["explain", "cli.internal"], 0, "pass"),
        (&["fix", "no-such-records.json"], 2, "usage"),
        (&["explain", "nothing.here"], 2, "usage"),
        (&["version", "web"], 2, "usage"),
        (&["help", "deploy"], 2, "usage"),
        (&["ops", "--nope"], 2, "usage"),
        (&[], 2, "usage"),
        (&["fix", "--help"], 0, "pass"),
        (&["version", "ios", "--help"], 2, "usage"),
        (&["version", "extra", "--help"], 2, "usage"),
        (&["--help", "--bogus"], 2, "usage"),
        (&["-h", "extra"], 2, "usage"),
    ];
    for &(args, code, verdict) in cases {
        let mut with_json = args.to_vec();
        with_json.push("--json");
        let (status, stdout, _) = exact(&with_json);
        let envelope: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(
            (status, envelope["verdict"].as_str().unwrap()),
            (code, verdict),
            "exact {args:?}"
        );
        assert_eq!(envelope["exit_code"], code);
    }
}

#[test]
fn a_terminal_gets_results_on_stdout_and_refusals_on_stderr() {
    let (status, stdout, stderr) = exact(&["version"]);
    assert_eq!(status, 0);
    assert!(
        stdout.starts_with("exact 0.") && stderr.is_empty(),
        "{stdout}"
    );

    let (status, stdout, stderr) = exact(&["verison"]);
    assert_eq!(status, 2);
    assert!(stdout.is_empty());
    assert!(
        stderr.contains("error[cli.unknown-verb]") && stderr.contains("usage (exit 2)"),
        "{stderr}"
    );
}

#[test]
#[cfg(unix)]
fn an_argument_that_is_not_unicode_is_refused_in_an_envelope() {
    use std::os::unix::ffi::OsStrExt;
    let out = Command::new(env!("CARGO_BIN_EXE_exact"))
        .arg("explain")
        .arg(std::ffi::OsStr::from_bytes(b"cli.\xffid"))
        .arg("--json")
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let envelope: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("{e}: {stdout}{}", String::from_utf8_lossy(&out.stderr)));
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(envelope["findings"][0]["id"], "cli.argument-encoding");
    assert_eq!(envelope["receipt"]["argv"][2], "cli.\u{fffd}id");
}

#[test]
fn exact_check_json_piped_into_exact_fix_stdin_repairs_in_one_shot() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("exact_check_fix_pipe_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    std::fs::write(
        dir.join("parts.contract"),
        "component Badge(label: string):\n  view:\n    text(label)\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("app.contract"),
        "component App:\n  state n: number = 0\n  action inc:\n    n = n + 1\n  view:\n    row(alignItems=\"center\"):\n      hstack:\n        Badge(label=\"ok\")\n      button(\"Go\", onClick=inc)\n",
    )
    .unwrap();

    // First check: exits 1 (`findings`, never 4 `cli.internal`), emits exact_diag::Fix edits.
    let check1 = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(["check", "app.contract", "--json"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(
        check1.status.code(),
        Some(1),
        "expected exit 1 (findings), stderr: {}",
        String::from_utf8_lossy(&check1.stderr)
    );
    let env1: serde_json::Value = serde_json::from_slice(&check1.stdout).unwrap();
    assert_eq!(env1["verdict"], "findings");
    assert!(
        env1["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["id"] != "cli.internal"),
        "exact check must never emit cli.internal: {env1}"
    );

    // Pipe check JSON straight into `exact fix - --json`.
    let mut fix_child = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(["fix", "-", "--json"])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    fix_child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&check1.stdout)
        .unwrap();
    let fix_out = fix_child.wait_with_output().unwrap();
    assert_eq!(
        fix_out.status.code(),
        Some(0),
        "exact fix - must succeed, stdout={}, stderr={}",
        String::from_utf8_lossy(&fix_out.stdout),
        String::from_utf8_lossy(&fix_out.stderr)
    );

    // Re-check after one-shot pipe: exits 0 (pass)!
    let check2 = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(["check", "app.contract", "--json"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(
        check2.status.code(),
        Some(0),
        "re-check after `exact check --json | exact fix -` must exit 0, stdout={}",
        String::from_utf8_lossy(&check2.stdout)
    );

    // Structured `?` hole parity in `exact check --json`: emits typed `result.holes` and
    // populates `expected` / `actual: "?"` on the `exact_diag::Diagnostic`.
    std::fs::write(
        dir.join("hole.contract"),
        "component App:\n  state msg: string = \"hi\"\n  view:\n    text(?)\n",
    )
    .unwrap();
    let check_hole = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(["check", "hole.contract", "--json"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(check_hole.status.code(), Some(1));
    let hole_env: serde_json::Value = serde_json::from_slice(&check_hole.stdout).unwrap();
    let holes = hole_env["result"]["holes"]
        .as_array()
        .expect("exact check --json must emit result.holes array");
    assert_eq!(holes.len(), 1, "{hole_env}");
    assert_eq!(holes[0]["expected"], "string", "{hole_env}");
    assert_eq!(
        holes[0]["candidates"],
        serde_json::json!(["msg"]),
        "{hole_env}"
    );
    assert_eq!(hole_env["findings"][0]["expected"], "string", "{hole_env}");
    assert_eq!(hole_env["findings"][0]["actual"], "?", "{hole_env}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// Each check reads the editor buffer even when the saved entry would pass.
#[test]
fn check_admits_the_editor_buffer_for_the_selected_host_or_preview() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("exact_check_buffer_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let saved = "component App:\n  view:\n    text \"Hello\"";
    std::fs::write(dir.join("app.contract"), saved).unwrap();
    let edit = dir.join("edit");
    // UIKit accepts blur. Contrast still exercises refusal of an unsupported value.
    std::fs::write(&edit, format!("{saved} filter=\"contrast(1.5)\"\n")).unwrap();
    for host in ["ios", "android", "macos", "--strict"] {
        let out = Command::new(env!("CARGO_BIN_EXE_exact"))
            .args(["check", host, "--stdin", "--json"])
            .current_dir(&dir)
            .stdin(std::fs::File::open(&edit).unwrap())
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(1), "{report}");
        let capability = if host == "ios" {
            "value.style.filter"
        } else {
            "style.filter"
        };
        assert_eq!(report["findings"][0]["actual"], capability);
        assert_eq!(report["findings"][0]["range"]["line"], 3);
    }
    // Check the opposite direction too. A valid buffer replaces an inadmissible saved file.
    std::fs::copy(&edit, dir.join("app.contract")).unwrap();
    std::fs::write(&edit, saved).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(["check", "--strict", "--stdin", "--json"])
        .current_dir(&dir)
        .stdin(std::fs::File::open(&edit).unwrap())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn android_check_uses_the_packagers_collection_port() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.contract");
    let collection = include_str!("../../contract/corpus/origin-collection.contract");
    std::fs::write(dir.path().join("notes.contract"), collection).unwrap();
    let check = |target: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_exact"))
            .args(["check", "--json"])
            .args(target)
            .current_dir(dir.path())
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    std::fs::write(&entry, "component App:\n  view:\n    text \"Ready\"\n").unwrap();
    assert_eq!(check(&["android"])["verdict"], "pass");
    std::fs::write(
        &entry,
        "use Notes from \"./notes.contract\"\ncomponent App:\n  view:\n    Notes()\n",
    )
    .unwrap();
    assert_eq!(check(&[])["verdict"], "pass");
    let report = check(&["android"]);
    assert_eq!(report["verdict"], "findings", "{report}");
    let finding = &report["findings"][0];
    assert_eq!(finding["actual"], "[lower-collection-port]");
    let range = &finding["range"];
    assert_eq!(range["file"], "notes.contract");
    assert_eq!(
        &collection
            [range["start"].as_u64().unwrap() as usize..range["end"].as_u64().unwrap() as usize],
        "collection"
    );
}

#[test]
fn strict_check_reports_preview_refusals_at_each_use() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.contract");
    let source = "component App:\n  view:\n    column:\n      text \"One\" -exact-layout-transition=\"500ms ease-in-out\"\n      text \"Two\" -exact-layout-transition=\"200ms ease\"\n";
    std::fs::write(entry, source).unwrap();
    let run = |flags: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_exact"))
            .args(["check", "--json"])
            .args(flags)
            .current_dir(dir.path())
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    assert_eq!(run(&[])["verdict"], "pass");
    let report = run(&["--strict"]);
    assert_eq!(report["verdict"], "findings", "{report}");
    let finding = &report["findings"][0];
    assert_eq!(finding["actual"], "style.layout_transition");
    assert_eq!(finding["range"]["line"], 4);
    assert_eq!(finding["related"][0]["range"]["line"], 5);

    // Startup reports the refused capability in the session diagnostic.
    let open = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(["open", "/", "--json"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let startup: serde_json::Value = serde_json::from_slice(&open.stdout).unwrap();
    assert!(!open.status.success(), "{startup}");
    if !cfg!(unix) {
        assert_eq!(startup["findings"][0]["id"], "cli.host-unsupported");
        return;
    }
    let message = startup["findings"][0]["message"].as_str().unwrap();
    assert!(
        message.contains(finding["actual"].as_str().unwrap()),
        "{message}"
    );
    assert!(
        message.contains("\"style.layout_transition\": 2"),
        "{message}"
    );
}

#[test]
fn tool_table_refusals_locate_the_tool_names_even_when_they_share_an_action() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"component App:
  state servings = 0
  tool servingsRead reads "Read the serving count." = readCount
    returns servings
  tool dailyTotal reads "Read the daily total." = readCount
    returns servings
  action readCount:
    servings = servings
  view:
    text servings.toString()
"#;
    std::fs::write(dir.path().join("meals.contract"), source).unwrap();
    for host in ["--strict", "android", "ios", "macos"] {
        let out = Command::new(env!("CARGO_BIN_EXE_exact"))
            .current_dir(dir.path())
            .args(["check", host, "meals.contract", "--json"])
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(1), "{report}");
        let finding = &report["findings"][0];
        assert_eq!(finding["actual"], "table.tools");
        assert_eq!(finding["related"].as_array().unwrap().len(), 1, "{finding}");
        for (range, name, line) in [
            (&finding["range"], "servingsRead", 3),
            (&finding["related"][0]["range"], "dailyTotal", 5),
        ] {
            assert_eq!(range["file"], "meals.contract");
            assert_eq!(range["line"], line);
            let at = range["start"].as_u64().unwrap() as usize;
            let end = range["end"].as_u64().unwrap() as usize;
            assert_eq!(&source[at..end], name);
        }
    }
}

#[test]
fn a_disabled_press_cue_needs_no_presenter() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"component App:
  state on = false
  action toggle:
    on = !on
  view:
    column:
      button "Toggle" press=toggle testId="toggle" -exact-press-haptic=(on ? "none" : "none")
      text (on ? "On" : "Off") testId="status" -exact-press-haptic="impact-light"
"#;
    let entry = dir.path().join("app.contract");
    std::fs::write(&entry, source).unwrap();
    std::fs::write(
        dir.path().join("app.test.contract"),
        "test \"toggle\":\n  tap \"toggle\"\n  expect text \"status\" == \"On\"\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_exact"))
            .current_dir(dir.path())
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        (out.status.code().unwrap(), report)
    };
    for host in ["--strict", "android", "macos", "ios"] {
        let (code, report) = run(&["check", host]);
        assert_eq!(code, 0, "{report}");
    }
    let (code, report) = run(&["test"]);
    assert_eq!(code, 0, "{report}");
    let active = source.replace(r#"? "none""#, r#"? "selection""#)
        + r#"      text "Open diary" href="/" -exact-press-haptic="selection"
"#;
    std::fs::write(entry, active).unwrap();
    for host in ["--strict", "android", "macos"] {
        let (code, report) = run(&["check", host]);
        assert_eq!(code, 1, "{report}");
        let finding = &report["findings"][0];
        assert_eq!(finding["actual"], "value.style.press_haptic", "{report}");
        assert_eq!(finding["range"]["line"], 7);
        assert_eq!(finding["related"].as_array().unwrap().len(), 1);
        assert_eq!(finding["related"][0]["range"]["line"], 9);
    }
}

#[test]
fn host_fact_refusals_locate_only_the_incompatible_resources() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"type Valid = { locale: string }
type Unsupported = { unavailableField: string }
component App:
  resource valid = exactTime() as shape Valid
  resource first = exactTime() as shape Unsupported
  resource second = exactTime() as shape Unsupported
  view:
    column:
      text valid.locale
      text first.unavailableField
      text second.unavailableField
"#;
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    for host in ["--strict", "ios"] {
        let out = Command::new(env!("CARGO_BIN_EXE_exact"))
            .args(["check", host, "--json"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(1), "{report}");
        let finding = &report["findings"][0];
        assert_eq!(finding["actual"], "resources.host-fact-fields");
        assert_eq!(finding["range"]["line"], 5);
        assert_eq!(finding["related"].as_array().unwrap().len(), 1);
        assert_eq!(finding["related"][0]["range"]["line"], 6);
    }
}

#[test]
fn web_check_uses_the_selected_entry_and_unsaved_source() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let saved = "component App:\n  view:\n    text \"Hello\"\n";
    let refused = "component App:\n  view:\n    input type=\"file\" aria-label=\"Attach\"\n";
    std::fs::write(
        dir.join("app.json"),
        r#"{"name":"Editor","app":{"id":"org.example.editor","name":"Editor"}}"#,
    )
    .unwrap();
    std::fs::write(dir.join("app.contract"), saved).unwrap();
    std::fs::write(dir.join("editor.contract"), refused).unwrap();
    let run = |args: &[&str], stdin: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_exact"))
            .args(["check", "web", "--json"])
            .args(args)
            .current_dir(dir)
            .stdin(std::fs::File::open(dir.join(stdin)).unwrap())
            .output()
            .unwrap();
        let envelope: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        (output.status.success(), envelope)
    };
    assert!(run(&[], "app.contract").0);
    let (ok, from_disk) = run(&["editor.contract"], "app.contract");
    assert!(!ok, "{from_disk}");
    assert!(
        from_disk["findings"].to_string().contains("picker"),
        "{from_disk}"
    );
    assert_eq!(from_disk["findings"][0]["range"]["file"], "editor.contract");
    let (ok, unsaved) = run(
        &["--stdin", "--stdin-as", "new.contract"],
        "editor.contract",
    );
    assert!(!ok, "{unsaved}");
    assert!(
        unsaved["findings"].to_string().contains("picker"),
        "{unsaved}"
    );
    assert!(
        run(
            &["--stdin", "--stdin-as", "editor.contract"],
            "app.contract"
        )
        .0
    );
    assert_eq!(unsaved["findings"][0]["range"]["file"], "new.contract");
    let child = dir.join("sections");
    std::fs::create_dir(&child).unwrap();
    std::fs::write(
        child.join("attachment.contract"),
        refused.replace("App:", "Attachment:"),
    )
    .unwrap();
    std::fs::write(dir.join("composed.contract"), "use Attachment from \"./sections/attachment.contract\"\ncomponent App:\n  view:\n    Attachment()\n").unwrap();
    let (ok, imported) = run(&["composed.contract"], "app.contract");
    assert!(!ok, "{imported}");
    let range = &imported["findings"][0]["range"];
    assert_eq!(
        std::path::Path::new(range["file"].as_str().unwrap()),
        std::path::Path::new("sections/attachment.contract")
    );
    assert_eq!(range["line"], 3);
    assert!(!dir.join("new.contract").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("editor.contract")).unwrap(),
        refused
    );
}

#[test]
fn android_setup_and_build_use_the_selected_sdk_platform() {
    let scratch = tempfile::tempdir().unwrap();
    let sdk = scratch.path().join("sdk");
    std::fs::create_dir(&sdk).unwrap();
    let command = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_exact"));
        command
            .current_dir(scratch.path())
            .env("ANDROID_HOME", &sdk)
            .args(args);
        command
    };
    let run = |args: &[&str]| {
        let output = command(args).arg("--json").output().unwrap();
        (
            output.status.code().unwrap(),
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        )
    };
    let (status, setup) = run(&["setup", "--check"]);
    assert_eq!(status, 0);
    assert_eq!(setup["result"]["targets"]["android"]["ready"], false);
    let terminal = || {
        let output = command(&["setup", "--check"]).output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let missing = terminal();
    for (name, status) in setup["result"]["targets"].as_object().unwrap() {
        let detail = if let Some(remedy) = status["remedy"].as_str() {
            format!("{name} unavailable — {remedy}")
        } else {
            format!("{name} ready ({})", status["mode"].as_str().unwrap())
        };
        assert!(
            missing.lines().any(|line| line.trim() == detail),
            "{detail} missing from {missing}"
        );
    }
    let (status, build) = run(&["build", "android", "--release"]);
    assert_eq!(status, 3);
    assert_eq!(build["findings"][0]["actual"], "setup.missing-android-sdk");
    assert_eq!(
        build["findings"][0]["fixes"][0]["action"]["argv"],
        serde_json::json!(["exact", "setup", "--check", "--json"])
    );

    let platform = sdk.join("platforms/android-36");
    std::fs::create_dir_all(&platform).unwrap();
    std::fs::write(platform.join("android.jar"), []).unwrap();
    assert_eq!(
        run(&["setup", "--check"]).1["result"]["targets"]["android"]["ready"],
        true
    );
    assert!(terminal()
        .lines()
        .any(|line| line.trim() == "android ready (local-android-sdk)"));
    let (status, build) = run(&["build", "android", "--plan"]);
    assert_eq!(status, 0);
    assert_eq!(build["result"]["build_mode"], "local-android-sdk");
}

#[test]
fn ported_styles_and_actions_use_the_selected_host_and_grants() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"component App:
  state on = true
  action go:
    copyText("x")
    setRootFontSize("135%")
  view:
    column padding-left=(on ? "var(--exact-safe-area-inset-left)" : "0px"):
      text "Test" contextmenu=go
      text "Select" user-select="none"
      text "Turn" rotate="45deg"
      text "Hidden" visibility="hidden"
      text "Blur" filter="blur(2px)"
      text "Outline" outline-style="none"
      text "Small" font-size="0.66rem"
      text "Body" font-size="min(-exact-body, 19px)"
      text "Press" -exact-press-haptic="impact-light"
      text "Layout" -exact-layout-transition="500ms ease-in-out"
"#;
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    let check = |host: &str, grant: bool, refusal: Option<(&str, &str)>| {
        let grants = if grant {
            vec!["clipboard.write"]
        } else {
            vec![]
        };
        let manifest = serde_json::json!({
            "app": {"id":"org.example.port", "name":"Port"}, "grants": grants
        });
        std::fs::write(dir.path().join("app.json"), manifest.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_exact"))
            .args(["check", host, "--strict", "--json"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            out.status.code(),
            Some(i32::from(refusal.is_some())),
            "{report}"
        );
        if let Some((key, token)) = refusal {
            let findings = report["findings"].as_array().unwrap();
            assert_eq!(findings.len(), 1, "{report}");
            assert_eq!(findings[0]["actual"], key, "{report}");
            let range = &findings[0]["range"];
            assert_eq!(range["file"], "app.contract");
            let start = source.find(token).unwrap();
            assert_eq!(range["start"], start);
            assert_eq!(range["end"], start + token.len());
        }
    };
    check("ios", false, Some(("command.copyText", "copyText")));
    check("ios", true, None);
    for host in ["android", "macos"] {
        check(host, true, Some(("style.filter", "filter")));
    }
}

#[test]
fn push_only_succeeds_for_an_explicit_local_check() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_exact"))
            .current_dir(dir.path())
            .args(["push", "--json"])
            .args(args)
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            out.status.success(),
            report["verdict"] == "pass",
            "{report}"
        );
        report
    };
    let manifest =
        r#"{"collections":{},"byte_store":{"min_reader_version":1,"written_version":1}}"#;
    std::fs::write(dir.path().join("current.json"), manifest).unwrap();
    std::fs::write(dir.path().join("broken.json"), "{").unwrap();
    let malformed = run(&[
        "--check",
        "--recovery",
        "current.json",
        "--candidate",
        "broken.json",
    ]);
    assert_eq!(malformed["verdict"], "usage", "{malformed}");
    assert_eq!(malformed["findings"][0]["id"], "cli.argument-malformed");
    let pair = ["--candidate", "current.json", "--recovery", "current.json"];
    for args in [&[][..], &pair[..]] {
        let report = run(args);
        assert_eq!(report["verdict"], "environment", "{report}");
        assert_eq!(report["findings"][0]["id"], "push.unavailable");
    }
    for flag in ["--candidate", "--recovery"] {
        let report = run(&["--check", flag, "current.json"]);
        assert_eq!(report["findings"][0]["id"], "cli.missing-argument");
    }
    let checked = run(&["--check"]);
    assert_eq!(checked["verdict"], "pass", "{checked}");
    assert_eq!(checked["result"]["verdict"], "admitted-no-evolution-check");
    assert_eq!(checked["result"]["published"], false);
    let checked = run(&[
        "--check",
        "--candidate",
        "current.json",
        "--recovery",
        "current.json",
    ]);
    assert_eq!(checked["verdict"], "pass", "{checked}");
    assert_eq!(checked["result"]["verdict"], "rollback-safe");
    assert_eq!(checked["result"]["published"], false);
}
