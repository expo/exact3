//! The session's diagnostic ids, each produced by its fixture through the built `exact`:
//! the fixture's `command` lines run in a copy of its input, each `exact` line as one
//! process and each `cp <from> <to>` as a copy. Comments describe additional fixture
//! steps. Every command but the last passes; the last
//! gives exactly the fixture's record, from a verb whose row lists it. Run with
//! `EXACT_BLESS=1` to write the records `exact` now produces.
mod support;

use exact_diag::catalog::{Entry, ENTRIES};
use serde_json::{json, Value};
use std::path::Path;
use support::{exact, Scratch};

fn run_commands(dir: &Path, command: &str) -> Result<Value, String> {
    let mut lines = command
        .lines()
        .filter(|line| !line.starts_with('#'))
        .peekable();
    let mut last = Value::Null;
    while let Some(line) = lines.next() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["cp", from, to] => drop(std::fs::copy(dir.join(from), dir.join(to)).unwrap()),
            ["exact", rest @ ..] => last = exact(dir, rest)?,
            _ => return Err(format!("neither `exact` nor `cp`: {line}")),
        }
        if words[0] == "exact" && last["verdict"] != "pass" && lines.peek().is_some() {
            return Err(format!("`{line}` did not pass: {last}"));
        }
    }
    Ok(last)
}

fn install_input(entry: &Entry, dir: &Path) -> Result<String, String> {
    for file in entry.input {
        let path = dir.join(file.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, file.bytes).unwrap();
    }
    let command = entry.input.iter().find(|f| f.path == "command");
    Ok(String::from_utf8_lossy(command.ok_or("no command")?.bytes).into_owned())
}

fn check(entry: &Entry) -> Result<(), String> {
    let name = entry.id.name;
    let scratch = Scratch::new(name);
    let dir = scratch.0.join("in");
    let command = install_input(entry, &dir)?;
    let stale_generation = name == exact_diag::ids::SESSION_STALE_GENERATION.name;
    if stale_generation {
        let backend = scratch.0.join("backend");
        let front = exact_session::default_dir(&dir).unwrap();
        let make = exact_session::core_engine_for(&dir, &backend);
        exact_session::start_for(Some(&dir), &backend, make, Default::default())?;
        support::proxy(&front, &backend, support::Seed::RestoreBeforeAnswer);
        let client = exact_session::client::Client::connect(&front).unwrap();
        assert!(matches!(
            client.call(exact_session::api::Op::Url),
            Ok(exact_session::api::Answer::Url(_))
        ));
    }
    let last = run_commands(&dir, &command)?;
    if stale_generation {
        let why = exact(&dir, &["why", "1"])?;
        let text = why["result"]["text"].as_str().unwrap_or_default();
        if !text.contains("restore to ") || !text.contains("abandoned generation ") {
            return Err(format!(
                "why did not name the restore that abandoned the request: {why}"
            ));
        }
        let listed = exact(&dir, &["requests"])?;
        let repaired = exact(&dir, &["answer", "1", "--failed", "fresh"])?;
        if listed["verdict"] != "pass" || repaired["verdict"] != "pass" {
            return Err(format!(
                "finding and answering the current request failed: {listed}; {repaired}"
            ));
        }
    }
    if dir.join(".exact").exists() {
        let _ = exact_session::close(&exact_session::default_dir(&dir).unwrap());
    }
    let findings = last["findings"].as_array().cloned().unwrap_or_default();
    let [record] = findings.as_slice() else {
        return Err(format!("{} findings, not one: {last}", findings.len()));
    };
    if record["id"] != name {
        return Err(format!("the last line gives {}, not {name}", record["id"]));
    }
    let verb = last["verb"].as_str().unwrap_or_default();
    let row = exact_cli_row(verb);
    if !row.iter().any(|id| id == name) {
        return Err(format!(
            "`{verb}` emits {name}, but its row does not list it"
        ));
    }
    let produced = serde_json::to_string_pretty(record).unwrap() + "\n";
    if std::env::var_os("EXACT_BLESS").is_some() {
        let path = format!(
            "{}/../diag/fixtures/{name}/record.json",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::write(path, &produced).unwrap();
    } else if serde_json::from_str::<Value>(entry.record).ok().as_ref() != Some(record) {
        return Err(format!(
            "exact produces\n{produced}but record.json holds\n{}",
            entry.record
        ));
    }
    Ok(())
}

#[test]
fn stale_generation_example_explains_the_required_restore() {
    let scratch = Scratch::new("answer-without-restore");
    let entry = ENTRIES
        .iter()
        .find(|entry| entry.id.name == exact_diag::ids::SESSION_STALE_GENERATION.name)
        .expect("the stale-generation diagnostic has a fixture");
    let command = install_input(entry, &scratch.0).unwrap();
    let answer = run_commands(&scratch.0, &command).unwrap();
    assert_eq!(answer["verdict"], "pass", "{answer}");

    let explanation = entry.explain();
    assert!(
        explanation.contains("The CLI command alone cannot produce this refusal.")
            && explanation.contains("# After answer selects the capability, the fixture restores"),
        "`exact answer` passed without a restore, but the example did not explain why"
    );
}

/// The refusals a verb's row lists, as `exact ops` prints them.
fn exact_cli_row(verb: &str) -> Vec<String> {
    let row = exact(std::path::Path::new("."), &["ops", verb]).unwrap_or_default();
    let refusals = row["result"]["operations"][0]["refusals"]
        .as_array()
        .cloned();
    let names = refusals.unwrap_or_default().into_iter();
    names.filter_map(|v| v.as_str().map(String::from)).collect()
}

#[test]
fn every_session_id_is_produced_by_its_fixture() {
    // `verify` is served by the session, so its ids are produced here too.
    let session = ENTRIES
        .iter()
        .filter(|e| matches!(e.layer, "session" | "verify"))
        .filter(|e| e.id.name != exact_diag::ids::SESSION_SOURCE_MOVED.name);
    let failures: Vec<String> = session
        .filter_map(|e| check(e).err().map(|why| format!("{}: {why}", e.id.name)))
        .collect();
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

#[test]
#[ignore = "the source-moved fixture needs a Chromium carrier"]
fn source_moved_is_produced_by_its_web_fixture() {
    let entry = ENTRIES
        .iter()
        .find(|entry| entry.id.name == exact_diag::ids::SESSION_SOURCE_MOVED.name)
        .unwrap();
    check(entry).unwrap();
}

#[test]
fn a_legacy_answer_refusal_offers_one_current_request_and_names_the_cli_repair() {
    use exact_engine_api::Engine;
    use exact_session::api::{Answer, Op};
    use exact_session::client::Client;
    use serde_json::json;

    let scratch = Scratch::new("legacy-answer");
    let app = scratch.0.join("app");
    support::copy_app(&app);
    let backend = scratch.0.join("backend");
    let front = exact_session::default_dir(&app).unwrap();
    let make = exact_session::core_engine_for(&app, &backend);
    exact_session::start_for(Some(&app), &backend, make, Default::default()).unwrap();
    support::proxy(&front, &backend, support::Seed::LegacyOwnerBeforeAnswer);
    let mut client = Client::connect(&front).unwrap();
    assert!(matches!(
        client.call(Op::Open("/".into())),
        Ok(Answer::Opened(Ok(_)))
    ));
    let [issued] = client.take_work().try_into().unwrap();
    let before = client.checkpoint();
    let refused = exact(&app, &["answer", "1", "--failed", "old reply"]).unwrap();
    assert_eq!(refused["result"]["checkpoint"], before);
    assert_eq!(
        refused["findings"][0]["fixes"][0]["action"]["argv"],
        json!(["exact", "requests"]),
        "{refused}"
    );
    assert_eq!(client.take_work(), [issued]);
    assert!(client.take_work().is_empty());
    let delivered = exact(&app, &["answer", "1", "--failed", "current reply"]).unwrap();
    assert_eq!(delivered["verdict"], "pass", "{delivered}");
    exact_session::close(&backend).unwrap();
}

#[test]
fn a_hostless_selected_edit_reopens_and_can_be_applied_again() {
    let scratch = Scratch::new("selected-style-replay");
    let path = scratch.0.join("app.contract");
    let source = include_str!("held-style.contract");
    std::fs::write(&path, source).unwrap();
    let ok = |words: &[&str]| {
        let envelope = exact(&scratch.0, words).unwrap();
        assert_eq!(envelope["verdict"], "pass", "{envelope}");
        envelope["result"].clone()
    };
    ok(&["open", "/"]);
    let selected = ok(&["select", "pane-left"]);
    let set = || {
        ok(&[
            "set-style",
            "--property",
            "padding",
            "--expect",
            "12",
            "--value",
            "16",
        ])
    };
    let first = set();
    let from = source.find("gap=6 padding=12").unwrap() + "gap=6 padding=".len();
    let range = from..from + "12".len();
    let mut expected = source.to_owned();
    expected.replace_range(range.clone(), "16");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
    assert_eq!(
        first["place"],
        serde_json::json!({"file":"app.contract", "start":range.start, "end":range.end, "was":"12"})
    );
    ok(&["reopen", first["checkpoint"].as_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
    assert_eq!(
        ok(&["show"])["selection"]["node"],
        selected["selection"]["node"]
    );
    ok(&["reopen", selected["checkpoint"].as_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    let next = set();
    assert_ne!(first["edit"], next["edit"]);
    assert_eq!(first["checkpoint"], next["checkpoint"]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
    ok(&["close"]);
}

#[test]
fn a_hostless_style_edit_preserves_the_selection_for_the_next_edit() {
    for id in ["pane-left", "literal"] {
        let scratch = Scratch::new(id);
        let path = scratch.0.join("app.contract");
        let source = include_str!("held-style.contract");
        std::fs::write(&path, source).unwrap();
        let ok = |words: &[&str]| {
            let envelope = exact(&scratch.0, words).unwrap();
            assert_eq!(envelope["verdict"], "pass", "{id} {words:?}: {envelope}");
            envelope["result"].clone()
        };
        ok(&["open", "/"]);
        ok(&["select", id]);
        let edit = |expect: &str, value: &str| {
            ok(&[
                "set-style",
                "--property",
                "padding",
                "--expect",
                expect,
                "--value",
                value,
            ])
        };
        let first = edit("12", "160");
        let show = ok(&["show"]);
        assert_eq!(show["selection"]["node"]["test_id"], id, "{show}");
        let second = edit("160", "14");
        assert_eq!(second["place"]["was"], "160");
        assert_ne!(first["edit"], second["edit"]);
        let start = first["place"]["start"].as_u64().unwrap() as usize;
        let mut expected = source.to_owned();
        expected.replace_range(start..start + 2, "14");
        assert_eq!(std::fs::read_to_string(path).unwrap(), expected);
        assert_eq!(ok(&["show"])["selection"]["node"]["test_id"], id);
        ok(&["close"]);
    }
}

#[test]
fn the_legacy_style_request_returns_changed_lines_over_the_socket() {
    use exact_session::api::{receive, send};
    use std::io::BufReader;
    use std::os::unix::net::UnixStream;

    let scratch = Scratch::new("legacy-style-wire");
    let app = scratch.0.join("app");
    let dir = scratch.0.join("session");
    std::fs::create_dir(&app).unwrap();
    let source = app.join("app.contract");
    let before = include_str!("held-style.contract");
    std::fs::write(&source, before).unwrap();
    let make = exact_session::core_engine_for(&app, &dir);
    exact_session::start_for(Some(&app), &dir, make, Default::default()).unwrap();
    let mut stream = UnixStream::connect(exact_session::socket(&dir)).unwrap();
    let mut replies = BufReader::new(stream.try_clone().unwrap());
    let call = |stream: &mut UnixStream, replies: &mut BufReader<_>, seq, op| {
        send(stream, &json!({"seq":seq,"op":op})).unwrap();
        let reply: Value = receive(replies).unwrap().unwrap();
        assert_eq!(reply["seq"], seq);
        reply
    };
    let opened = call(&mut stream, &mut replies, 1, json!({"open":"/"}));
    assert_eq!(opened["result"]["Ok"]["opened"]["Ok"], "/");
    let edited = call(
        &mut stream,
        &mut replies,
        2,
        json!({"set_style":{"test_id":"literal","property":"padding","value":"16"}}),
    );
    let lines: Vec<String> =
        serde_json::from_value(edited["result"]["Ok"]["style_set"]["Ok"].clone()).unwrap_or_else(
            |err| panic!("legacy set_style reply is not a list of changed lines: {err}; {edited}"),
        );
    assert!(lines.iter().any(|line| line.contains("padding=16")));
    assert_eq!(
        std::fs::read_to_string(&source).unwrap(),
        before.replace(
            "padding=12 testId=\"literal\"",
            "padding=16 testId=\"literal\""
        )
    );
    let refused = call(
        &mut stream,
        &mut replies,
        3,
        json!({"set_style":{"test_id":"missing","property":"padding","value":"17"}}),
    );
    let legacy = &refused["result"]["Ok"]["style_set"]["Err"];
    assert_eq!(legacy.as_object().unwrap().len(), 2, "{refused}");
    assert_eq!(legacy["target"], true);
    assert!(legacy["message"].is_string());
    assert_eq!(refused["checkpoint"], edited["checkpoint"]);
    let receipt = call(
        &mut stream,
        &mut replies,
        4,
        json!({"edit_style":{"test_id":"literal","property":"padding","value":"17","expect":"16"}}),
    );
    let edit = &receipt["result"]["Ok"]["style_edited"]["Ok"];
    assert!(edit["edit"].is_string(), "{receipt}");
    assert_eq!(edit["place"]["was"], "16");
}

#[test]
fn an_absent_style_property_has_an_empty_expected_spelling() {
    let scratch = Scratch::new("style-empty-expect");
    let path = scratch.0.join("app.contract");
    let source = "component App\n  view\n    column testId=\"sample\"\n";
    std::fs::write(&path, source).unwrap();
    let run = |words: &[&str]| exact(&scratch.0, words).unwrap();
    assert_eq!(run(&["open", "/"])["verdict"], "pass");
    let selected = run(&["select", "sample"]);
    assert_eq!(selected["verdict"], "pass", "{selected}");
    let edit = |expect: &str| {
        run(&[
            "set-style",
            "--property",
            "padding",
            "--expect",
            expect,
            "--value",
            "16",
        ])
    };
    let accepted = edit("");
    assert_eq!(
        accepted["verdict"], "pass",
        "empty spelling must allow insertion: {accepted}"
    );
    assert_eq!(accepted["result"]["place"]["was"], "");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        source.trim_end().to_owned() + " padding=16\n"
    );
    let removed = run(&[
        "set-style",
        "--property",
        "padding",
        "--expect",
        "16",
        "--remove",
    ]);
    assert_eq!(removed["verdict"], "pass", "{removed}");
    let refused = edit("12");
    assert_eq!(
        refused["findings"][0]["id"], "session.expectation",
        "{refused}"
    );
    assert!(
        refused["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("The present spelling is \"\""),
        "{refused}"
    );
    assert_eq!(
        refused["result"]["checkpoint"],
        removed["result"]["checkpoint"]
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), source);
    assert_eq!(run(&["close"])["verdict"], "pass");
}

#[test]
fn answer_reports_a_spent_commit_refusal_as_settled() {
    let scratch = Scratch::new("refused-reply-cli");
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("refused-reply.contract"),
    )
    .unwrap();
    let dir = exact_session::default_dir(&app).unwrap();
    let make = exact_session::core_engine_for(&app, &dir);
    exact_session::start_for(Some(&app), &dir, make, Default::default()).unwrap();
    let opened = exact(&app, &["open", "/"]).unwrap();
    assert_eq!(opened["verdict"], "pass", "{opened}");
    let answer = exact(&app, &["answer", "1", "--failed", "network failed"]).unwrap();
    let requests = exact(&app, &["requests"]).unwrap();
    exact_session::close(&dir).unwrap();

    assert_eq!(answer["verdict"], "pass", "{answer}");
    assert_eq!(answer["result"]["commit"]["verdict"], "CommitRefused");
    assert!(
        answer["result"]["commit"]["cause"]
            .as_str()
            .is_some_and(|cause| cause.contains("NonFiniteValue")),
        "{answer}"
    );
    assert_eq!(
        requests["result"]["outstanding"],
        serde_json::json!([]),
        "{requests}"
    );
}
