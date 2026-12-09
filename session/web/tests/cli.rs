//! The real page through the built command line, with the same notes walk as the engine.
//! `exact close web` ends the page alone and the next verb launches it again; `exact close`
//! ends the session. Each close leaves no browser and no port.
#[path = "../../../cli/tests/support/mod.rs"]
mod schema;
#[path = "../../tests/support/walk.rs"]
mod walk;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
fn binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    let profile =
        if dir.ends_with("out") && dir.ancestors().nth(3).is_some_and(|p| p.ends_with("build")) {
            dir.ancestors().nth(4).unwrap()
        } else {
            dir.parent().unwrap()
        };
    profile.join("exact")
}
fn exact(app: &Path, words: &[&str]) -> Result<Value, String> {
    let output = Command::new(binary())
        .args(words)
        .arg("--json")
        .current_dir(app)
        .output()
        .map_err(|e| e.to_string())?;
    let envelope: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    eprintln!(
        "exact {} --json\n{}",
        words.join(" "),
        String::from_utf8_lossy(&output.stdout).trim()
    );
    let row = Command::new(binary())
        .args(["ops", words[0], "--json"])
        .output()
        .map_err(|e| e.to_string())?;
    let row: Value = serde_json::from_slice(&row.stdout).map_err(|e| e.to_string())?;
    let broken = schema::validate(&row["result"]["operations"][0]["output_schema"], &envelope);
    if !broken.is_empty() {
        return Err(format!("{}: {broken:?}", words.join(" ")));
    }
    Ok(envelope)
}
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        if entry.file_name() == ".exact" {
            continue;
        }
        let dest = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}
struct Cleanup(Vec<PathBuf>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for dir in &self.0 {
            let _ = exact_session::close(dir);
        }
    }
}
fn resources(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("web/resources.json")).unwrap()).unwrap()
}
fn alive(pid: &Value) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}
fn released(resources: &Value) {
    assert!(!alive(&resources["browser"]));
    assert!(
        std::net::TcpListener::bind(("127.0.0.1", resources["port"].as_u64().unwrap() as u16))
            .is_ok()
    );
}

#[test]
fn hosted_answer_reports_the_spent_reply_cause() {
    let app = tempfile::Builder::new()
        .prefix("exwr-")
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::write(
        app.path().join("app.json"),
        r#"{"name":"Reply fixture","app":{"id":"org.exact.fixture.reply","name":"Reply fixture"}}"#,
    )
    .unwrap();
    std::fs::write(
        app.path().join("app.contract"),
        include_str!("../../tests/refused-reply.contract"),
    )
    .unwrap();
    let dir = exact_session::default_dir(app.path()).unwrap();
    let _cleanup = Cleanup(vec![dir]);
    let run = |words: &[&str]| exact(app.path(), words).unwrap();
    let opened = run(&["open", "web", "/"]);
    assert_eq!(opened["result"]["released"][0]["ticket"], 1, "{opened}");
    let answered = run(&["answer", "web", "1", "--failed", "network failed"]);
    assert_eq!(answered["verdict"], "pass", "{answered}");
    let commit = &answered["result"]["commit"];
    assert_eq!(commit["verdict"], "CommitRefused", "{answered}");
    assert_eq!(
        commit["cause"], "NonFiniteValue { name: \"score\" }",
        "{answered}"
    );
    let requests = run(&["requests", "web"]);
    assert_eq!(requests["result"]["outstanding"], serde_json::json!([]));
}

#[test]
fn notes_cli_web() {
    assert!(Command::new(env!("CARGO"))
        .args(["build", "--quiet", "-p", "exact-cli", "--bins"])
        .status()
        .unwrap()
        .success());
    let scratch = tempfile::Builder::new()
        .prefix("exwc-")
        .tempdir_in("/tmp")
        .unwrap();
    let real = scratch.path().join("real");
    let app = real.join("app");
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes"),
        &app,
    );
    let dir = exact_session::default_dir(&app).unwrap();
    let second_dir = scratch.path().join("second");
    let _cleanup = Cleanup(vec![dir.clone(), second_dir.clone()]);
    let start = std::time::Instant::now();
    let walked = walk::kept_web(&app);
    if walked.is_err() {
        let _ = exact_session::close(&dir);
        panic!("{walked:?}");
    }
    let inspected = exact(&app, &["inspect", "web", "row-2"]).unwrap();
    assert_eq!(inspected["verdict"], "pass");
    assert_eq!(inspected["result"]["file"], "app.contract");
    let read_colour = || {
        let words = ["style", "web", "title-1", "--property", "text_color"];
        let read = exact(&app, &words).unwrap();
        assert_eq!(read["verdict"], "pass", "{read}");
        read["result"]["value"].clone()
    };
    assert_eq!(read_colour(), "#1d4ed8ff");
    let start_edit = std::time::Instant::now();
    let edited = exact(
        &app,
        &["set-token", "web", "note.ink", "--value", "#B91C1C"],
    )
    .unwrap();
    eprintln!("command to presented colour: {:?}", start_edit.elapsed());
    assert_eq!(edited["verdict"], "pass");
    assert_eq!(edited["result"]["applied"], "kept");
    assert_eq!(read_colour(), "#b91c1cff");
    eprintln!("web CLI walk completed in {:?}", start.elapsed());
    let first = resources(&dir);
    let closed = exact(&app, &["close", "web"]).unwrap();
    assert_eq!(
        closed["result"]["closed"],
        serde_json::json!(["web"]),
        "{closed}"
    );
    released(&first);
    assert_eq!(exact(&app, &["requests"]).unwrap()["verdict"], "pass");
    assert_eq!(
        exact(&app, &["open", "web", "/"]).unwrap()["verdict"],
        "pass"
    );
    let first = resources(&dir);
    let alias = scratch.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let mut second = Command::new(binary())
        .arg("--session")
        .args([&alias.join("app"), &second_dir])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::BufRead;
    let mut ready = String::new();
    std::io::BufReader::new(second.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim(), "ready");
    let client = exact_session::client::Client::connect(&second_dir).unwrap();
    let answer = client
        .call(exact_session::api::Op::Host {
            host: "web".into(),
            record: serde_json::json!({"open":"/"}),
        })
        .unwrap();
    assert!(matches!(answer, exact_session::api::Answer::Host(_)));
    let other = resources(&second_dir);
    assert_ne!(first["port"], other["port"]);
    assert_ne!(first["browser"], other["browser"]);
    walk::close(&app, &dir, &["web"]).unwrap();
    released(&first);
    assert!(alive(&other["browser"]));
    use exact_session::api::{Answer, Op};
    use exact_session_host::{Answered, Applied, Record};
    let send = |record: Record| {
        let answer = client
            .call(Op::Host {
                host: "web".into(),
                record: serde_json::to_value(record).unwrap(),
            })
            .unwrap();
        let carried = match answer {
            Answer::Host(host) | Answer::Edited { host, .. } => host,
            other => panic!("{other:?}"),
        };
        let answer: exact_session_host::Answer = serde_json::from_value(carried).unwrap();
        answer.result.unwrap()
    };
    assert!(matches!(
        send(Record::Open("/nowhere".into())),
        Answered::Opened(Ok(url)) if url == "/nowhere"
    ));
    let test_id = "not-found".to_owned();
    assert!(matches!(
        send(Record::SetStyle {
            test_id: test_id.clone(),
            property: "gap".into(),
            value: "16".into(),
        }),
        Answered::StyleSet(Applied::Kept)
    ));
    assert!(matches!(
        send(Record::Style { test_id, property: "row_gap".into() }),
        Answered::Style(Some(gap)) if gap == "16px"
    ));
    exact_session::close(&second_dir).unwrap();
    assert!(second.wait().unwrap().success());
    released(&other);
    eprintln!("close and concurrent same-app sessions: distinct browsers and ports, both released");
    seeded_unregistered_web_is_refused_by_the_walk();
}

fn seeded_unregistered_web_is_refused_by_the_walk() {
    let scratch = tempfile::Builder::new()
        .prefix("exwn-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path().join("app");
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes"),
        &app,
    );
    let dir = exact_session::default_dir(&app).unwrap();
    let _cleanup = Cleanup(vec![dir.clone()]);
    assert!(matches!(
        exact_session::start(&dir, exact_session::core_engine_for(&app, &dir)),
        Ok(exact_session::Started::New(_))
    ));
    let wrong = walk::kept_web(&app).unwrap_err();
    assert_eq!(wrong.0, "open /");
    assert!(
        wrong.1.contains("the session holds no `web`"),
        "{}",
        wrong.1
    );
}

#[test]
fn feed_four_rows_web() {
    four_rows("feed");
}

#[test]
fn notes_four_rows_web() {
    four_rows("notes");
}

fn four_rows(name: &str) {
    assert!(Command::new(env!("CARGO"))
        .args(["build", "--quiet", "-p", "exact-cli", "--bins"])
        .status()
        .unwrap()
        .success());
    let scratch = tempfile::Builder::new()
        .prefix("ex-four-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path().join("app");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let spec = if name == "feed" {
        walk::interfaces::fixtures::feed(&app, &repo.join("apps/web-fixture/feed"));
        &walk::interfaces::FEED
    } else {
        copy(&repo.join("apps/notes"), &app);
        walk::interfaces::fixtures::notes(&app);
        &walk::interfaces::NOTES
    };
    let dir = exact_session::default_dir(&app).unwrap();
    let _cleanup = Cleanup(vec![dir.clone()]);
    let result = walk::interfaces::run_walk(&app, Some("web"), spec);
    eprintln!("{name} Chrome four rows: {result:?}");
    assert_eq!(result, Ok(if name == "feed" { 116 } else { 16 }));
    walk::close(&app, &dir, &["web"]).unwrap();
}

#[test]
fn hello_screen_and_presented_rows() {
    assert!(Command::new(env!("CARGO"))
        .args(["build", "--quiet", "-p", "exact-cli", "--bins"])
        .status()
        .unwrap()
        .success());
    let scratch = tempfile::Builder::new()
        .prefix("ex-hello-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path().join("app");
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello"),
        &app,
    );
    let source = std::fs::read(app.join("app.contract")).unwrap();
    let dir = exact_session::default_dir(&app).unwrap();
    let _cleanup = Cleanup(vec![dir]);
    let opened = exact(&app, &["open", "web", "/"]).unwrap();
    assert_eq!(opened["verdict"], "pass", "{opened}");
    let shown = exact(&app, &["show", "web"]).unwrap();
    assert_eq!(
        shown["result"]["texts"],
        serde_json::json!(["Hello world"]),
        "{shown}"
    );
    let held = exact(&app, &["wait", "web", "--presented", "--within", "0"]).unwrap();
    eprintln!("Chrome presented hold: {held}");
    assert_eq!(held["verdict"], "pass", "{held}");
    let miss = exact(
        &app,
        &["wait", "web", "999999", "--presented", "--within", "0"],
    )
    .unwrap();
    eprintln!("Chrome presented miss: {miss}");
    assert_eq!(miss["findings"][0]["id"], "session.wait-missed");
    for name in ["engine", "applied", "presented"] {
        assert!(miss["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains(name));
    }
    let refusal = exact(
        &app,
        &["wait", "web", "invalid", "--presented", "--within", "0"],
    )
    .unwrap();
    eprintln!("Chrome presented refusal: {refusal}");
    assert_eq!(
        refusal["findings"][0]["id"],
        "session.conflicting-arguments"
    );
    let missing = exact(&app, &["show", "web", "missing"]).unwrap();
    assert_eq!(missing["findings"][0]["id"], "session.no-target");
    assert_eq!(std::fs::read(app.join("app.contract")).unwrap(), source);
    exact(&app, &["close"]).unwrap();
}

#[test]
// The page answers the state paths the expression reads; the session evaluates. Typing into
// the page alone makes the page and the session's engine differ, so an answer taken from the
// engine is refused by the row that waits on the page.
fn state_wait_rows_web() {
    let scratch = tempfile::Builder::new()
        .prefix("ex-state-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path().join("app");
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes"),
        &app,
    );
    let _cleanup = Cleanup(vec![exact_session::default_dir(&app).unwrap()]);
    assert_eq!(
        exact(&app, &["open", "/notes/1"]).unwrap()["verdict"],
        "pass"
    );
    assert_eq!(
        exact(&app, &["open", "web", "/notes/1"]).unwrap()["verdict"],
        "pass"
    );
    let wait = |host: Option<&str>, expression: &str| {
        let mut words = vec!["wait"];
        words.extend(host);
        words.extend(["--state", expression, "--within", "0"]);
        exact(&app, &words).unwrap()
    };
    let held = wait(Some("web"), "draft == Draft.Clean");
    eprintln!("Chrome state hold: {held}");
    assert_eq!(held["verdict"], "pass", "{held}");
    for expression in ["draft", "undeclaredName == true", "title == \"\""] {
        let refusal = wait(Some("web"), expression);
        eprintln!("Chrome state refusal {expression}: {refusal}");
        assert_eq!(refusal["findings"][0]["id"], "session.refused", "{refusal}");
    }
    assert_eq!(
        exact(&app, &["type", "web", "title", "--text", "ready"]).unwrap()["verdict"],
        "pass"
    );
    // The page holds `draft` and not the route, so the wait names the note and not `openId`.
    let ready = r#"draft == Draft.Editing(parseId<Note, string>("1"), "ready")"#;
    let host = wait(Some("web"), ready);
    assert_eq!(host["verdict"], "pass", "the page's state: {host}");
    let engine = wait(None, ready);
    assert_eq!(
        engine["findings"][0]["id"], "session.wait-missed",
        "{engine}"
    );
    let miss = wait(
        Some("web"),
        r#"draft == Draft.Editing(parseId<Note, string>("1"), "other")"#,
    );
    eprintln!("Chrome state miss: {miss}");
    assert_eq!(miss["findings"][0]["id"], "session.wait-missed", "{miss}");
    let last = miss["findings"][0]["message"].as_str().unwrap();
    assert!(
        last.contains(
            r#"= false; left = ["Editing","1","ready"]; right = ["Editing","1","other"]"#
        ),
        "a miss names both sides' last values: {last}"
    );
}

#[test]
// A page held between applying and presenting: the presented wait misses at the applied
// revision, naming both, until the page presents.
fn presented_wait_waits_for_the_page_web() {
    let scratch = tempfile::Builder::new()
        .prefix("ex-held-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path().join("app");
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello"),
        &app,
    );
    let _cleanup = Cleanup(vec![exact_session::default_dir(&app).unwrap()]);
    let held = |words: &[&str]| {
        let output = Command::new(binary())
            .args(words)
            .arg("--json")
            .env("EXACT_SESSION_HOLD_PRESENTATION", "1")
            .current_dir(&app)
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(held(&["open", "web", "/"])["verdict"], "pass");
    let miss = held(&["wait", "web", "--presented", "--within", "0"]);
    eprintln!("Chrome presented miss while held: {miss}");
    assert_eq!(miss["findings"][0]["id"], "session.wait-missed", "{miss}");
    let last = miss["findings"][0]["message"].as_str().unwrap();
    assert!(
        last.contains("applied 1 presented 0; wanted 1"),
        "names the applied and presented revisions: {last}"
    );
}

#[test]
fn platform_input_refusals_distinguish_absence_from_ineligible_controls() {
    let scratch = tempfile::Builder::new()
        .prefix("exwi-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path();
    std::fs::write(
        app.join("app.contract"),
        include_str!("support/native-input.contract"),
    )
    .unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Inputs","app":{"id":"web-inputs","name":"Inputs"}}"#,
    )
    .unwrap();
    let _cleanup = Cleanup(vec![exact_session::default_dir(app).unwrap()]);
    let run = |words: &[&str]| exact(app, words).unwrap();
    let opened = run(&["open", "web", "/"]);
    assert_eq!(opened["verdict"], "pass", "{opened}");
    let mut failures = Vec::new();
    for (verb, target, args, id) in [
        ("press", "missing", &[][..], "session.no-target"),
        ("press", "count", &[][..], "session.refused"),
        ("press", "disabled", &[][..], "session.refused"),
        ("press", "hidden-button", &[][..], "session.refused"),
        (
            "type",
            "missing",
            &["--text", "Lost"][..],
            "session.no-target",
        ),
        ("type", "count", &["--text", "Lost"][..], "session.refused"),
        (
            "scroll",
            "missing",
            &["--to", "end"][..],
            "session.no-target",
        ),
        ("scroll", "count", &["--to", "end"][..], "session.refused"),
    ] {
        let mut words = vec![verb, "web", target];
        words.extend(args);
        let reply = run(&words);
        if reply["findings"][0]["id"] != id
            || reply["result"]["checkpoint"] != opened["result"]["checkpoint"]
        {
            failures.push(format!("{verb} {target}: {reply}"));
        }
    }
    let count = run(&["show", "web", "count"]);
    if count["result"]["texts"] != serde_json::json!(["Count: 0"]) {
        failures.push(format!("visible count: {count}"));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let pressed = run(&["press", "web", "enabled"]);
    assert_eq!(pressed["result"]["through"], "platform", "{pressed}");
}

#[test]
fn the_workload_selects_a_mounted_node_in_the_resident_browser() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tools = serde_json::json!({"CARGO_BIN_EXE_exact": binary()});
    // Each browser suite gets its own driver and process descriptors.
    for suite in [
        "apps/forma-workload/tests/web-selection.test.mjs",
        "apps/forma-workload/tests/web-selection-authored.test.mjs",
        "session/tests/held-style.test.mjs",
        "session/tests/undo.test.mjs",
    ] {
        let result = Command::new("bun")
            .args(["test", suite])
            .current_dir(&repo)
            .env("EXACT_TEST_TOOLS", tools.to_string())
            .output()
            .expect("run the Forma selection check with Bun");
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        eprintln!("{}", String::from_utf8_lossy(&result.stderr));
    }
}

#[test]
#[ignore = "needs the previous resident built by the compatibility check"]
fn a_receipt_request_to_an_old_resident_refuses_before_writing() {
    use std::fs;

    let old =
        std::env::var_os("EXACT_SESSION_LEGACY_BIN").expect("supply the previous exact binary");
    let scratch = tempfile::Builder::new()
        .prefix("exact-skew-")
        .tempdir()
        .unwrap();
    let app = scratch.path().canonicalize().unwrap();
    let source = app.join("app.contract");
    let design = app.join("app.forma");
    fs::write(
        &source,
        "component App\n  view\n    text \"A\" testId=\"edit\" opacity=1 color=\"note.ink\"\n",
    )
    .unwrap();
    fs::write(&design, include_str!("../../../apps/notes/app.forma")).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Edit","app":{"id":"test.edit","name":"Edit"}}"#,
    )
    .unwrap();
    let legacy = |words: &[&str]| -> Value {
        let out = Command::new(&old)
            .args(words)
            .arg("--json")
            .current_dir(&app)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let _cleanup = Cleanup(vec![exact_session::default_dir(&app).unwrap()]);
    legacy(&["open", "/"]);
    legacy(&["open", "web", "/"]);
    let has_receipt = |verb| {
        legacy(&["ops", verb])["result"]["operations"][0]["output_schema"]["properties"]["result"]
            ["anyOf"]
            .as_array()
            .unwrap()
            .iter()
            .any(|shape| shape["properties"].get("edit").is_some())
    };
    let style_receipts = has_receipt("set-style");
    if style_receipts {
        legacy(&[
            "set-style",
            "web",
            "edit",
            "--property",
            "opacity",
            "--value",
            "0.75",
        ]);
    }
    let checkpoint = legacy(&["show", "web"])["result"]["checkpoint"].clone();
    let mut failures = vec![];
    for (words, path) in [
        (
            &[
                "set-style",
                "web",
                "edit",
                "--property",
                "opacity",
                "--value",
                "0.5",
            ][..],
            &source,
        ),
        (
            &["set-token", "web", "note.ink", "--value", "#b91c1c"][..],
            &design,
        ),
        (&["undo", "web"][..], &source),
    ] {
        if words[0] != "undo" && has_receipt(words[0]) {
            continue;
        }
        let before = fs::read(path).unwrap();
        let result = exact(&app, words);
        if fs::read(path).unwrap() != before {
            failures.push(format!(
                "{} wrote source before its refusal: {result:?}",
                words[0]
            ));
        } else {
            let answer = result.unwrap();
            assert_ne!(answer["verdict"], "pass", "{answer}");
            assert!(
                answer["findings"][0]["message"]
                    .as_str()
                    .unwrap()
                    .contains("unknown variant"),
                "{answer}"
            );
        }
    }
    let after = legacy(&["show", "web"])["result"]["checkpoint"].clone();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(after, checkpoint);
}
