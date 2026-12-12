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

/// Native checks must report the unsaved source and its range even if the saved entry passes.
#[test]
fn native_check_admits_the_editor_buffer() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("exact_check_buffer_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let saved = "component App:\n  view:\n    text \"Hello\"";
    std::fs::write(dir.join("app.contract"), saved).unwrap();
    let edit = dir.join("edit");
    std::fs::write(&edit, format!("{saved} filter=\"blur(2px)\"\n")).unwrap();
    for host in ["ios", "android", "macos"] {
        let out = Command::new(env!("CARGO_BIN_EXE_exact"))
            .args(["check", host, "--stdin", "--json"])
            .current_dir(&dir)
            .stdin(std::fs::File::open(&edit).unwrap())
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(1), "{report}");
        assert_eq!(report["findings"][0]["actual"], "style.filter");
        assert_eq!(report["findings"][0]["range"]["line"], 3);
    }
    std::fs::remove_dir_all(dir).unwrap();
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
    assert!(!dir.join("new.contract").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("editor.contract")).unwrap(),
        refused
    );
}
