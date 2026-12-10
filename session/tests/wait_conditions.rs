mod support;
use support::{exact, Scratch};
#[test]
fn state_and_presented_cli() {
    let scratch = Scratch::new("wait-conditions");
    let app = scratch.0.join("app");
    support::copy_app(&app);
    let run = |words: &[&str]| exact(&app, words).unwrap();
    assert_eq!(run(&["open", "/notes/1"])["verdict"], "pass");
    let state = |expr: &str| run(&["wait", "--state", expr, "--within", "0"]);
    let hold = state("draft == Draft.Clean");
    eprintln!("engine state hold: {hold}");
    assert_eq!(hold["verdict"], "pass");
    let arithmetic = state("(1 + 2) == 3");
    assert!(
        arithmetic["result"]["held"]
            .as_str()
            .unwrap()
            .contains("left = 3"),
        "{arithmetic}"
    );
    let miss = state("draft == Draft.Editing(openId, \"ready\")");
    eprintln!("engine state miss: {miss}");
    assert_eq!(miss["findings"][0]["id"], "session.wait-missed");
    let message = miss["findings"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("false") && message.contains("ready") && message.contains("left"),
        "{message}"
    );
    for (expr, wanted) in [
        ("draft", "record"),
        ("undeclaredName == true", "undeclaredName"),
    ] {
        let refusal = state(expr);
        eprintln!("engine state refusal: {refusal}");
        assert_eq!(refusal["findings"][0]["id"], "session.refused");
        assert!(refusal["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains(wanted));
    }
    assert_eq!(
        run(&["type", "title", "--text", "ready"])["verdict"],
        "pass"
    );
    assert_eq!(
        state("draft == Draft.Editing(openId, \"ready\")")["verdict"],
        "pass"
    );
    // `title` reads the `detail` resource: a state wait reads state and derives of state.
    let resource = state("title == \"ready\"");
    assert_eq!(
        resource["findings"][0]["id"], "session.refused",
        "{resource}"
    );
    assert!(resource["findings"][0]["message"]
        .as_str()
        .unwrap()
        .contains("`detail` is a resource"));
    assert_eq!(run(&["clock", "+5"])["verdict"], "pass");
    assert_eq!(run(&["clock", "settle"])["verdict"], "pass");
    assert_eq!(
        state("draft == Draft.Editing(openId, \"ready\") && isOpen")["verdict"],
        "pass"
    );
    let hold = run(&["wait", "--presented", "--within", "0"]);
    eprintln!("engine presented hold: {hold}");
    assert_eq!(hold["verdict"], "pass");
    assert!(hold["result"]["held"]
        .as_str()
        .unwrap()
        .contains("presented equals applied"));
    let miss = run(&["wait", "999999", "--presented", "--within", "0"]);
    eprintln!("engine presented miss: {miss}");
    assert_eq!(miss["findings"][0]["id"], "session.wait-missed");
    for name in ["engine", "applied", "presented"] {
        assert!(miss["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains(name));
    }
    let refusal = run(&["wait", "invalid", "--presented", "--within", "0"]);
    eprintln!("engine presented refusal: {refusal}");
    assert_eq!(
        refusal["findings"][0]["id"],
        "session.conflicting-arguments"
    );
    assert_eq!(run(&["show"])["verdict"], "pass");
    run(&["close"]);
}

#[test]
fn record_array_waits_read_the_engine() {
    check_record_array_waits(&[None]);
}

#[test]
#[ignore = "hourly: starts a browser for each wait fixture"]
fn hourly_web_record_array_waits_read_both_hosts() {
    check_record_array_waits(&[None, Some("web")]);
}

fn check_record_array_waits(hosts: &[Option<&str>]) {
    let scratch = Scratch::new("wait-record-array");
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Rows","app":{"id":"com.example.wait-rows","name":"Rows"}}"#,
    )
    .unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("support/state-records.contract"),
    )
    .unwrap();
    let mut failures = vec![];
    for &host in hosts {
        let run = |verb, tail: &[&str]| {
            let mut words = vec![verb];
            words.extend(host);
            words.extend(tail);
            exact(&app, &words).unwrap()
        };
        let open = run("open", &["/"]);
        assert_eq!(open["verdict"], "pass", "{host:?}: {open}");
        let observe = |expected: &str| {
            let expression = format!("label == {expected:?}");
            run("wait", &["--state", &expression, "--within", "0"])
        };
        let before = observe("Ready");
        let press = run("press", &["change"]);
        assert_eq!(press["verdict"], "pass", "{host:?}: {press}");
        let after = observe("Changed");
        let miss = observe("Ready");
        let missed_value = miss["findings"][0]["message"].as_str().unwrap_or_default();
        if before["verdict"] != "pass"
            || after["verdict"] != "pass"
            || miss["findings"][0]["id"] != "session.wait-missed"
            || !missed_value.contains("left = \"Changed\"; right = \"Ready\"")
        {
            failures.push(format!(
                "{host:?}: before {before}; after {after}; miss {miss}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn wait_refuses_a_running_plan_with_reordered_fields() {
    check_reordered_fields(&[None]);
}

#[test]
#[ignore = "hourly: presents the original schema in a browser"]
fn hourly_web_wait_refuses_a_running_plan_with_reordered_fields() {
    check_reordered_fields(&[None, Some("web")]);
}

#[test]
#[ignore = "requires a dedicated iOS simulator"]
fn hourly_ios_wait_refuses_a_running_plan_with_reordered_fields() {
    check_reordered_fields(&[Some("ios")]);
}

fn check_reordered_fields(hosts: &[Option<&str>]) {
    let scratch = Scratch::new("wait-state-schema");
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Names","app":{"id":"com.example.wait-state-schema","name":"Names"}}"#,
    )
    .unwrap();
    let original = r#"type Name = {
  first: string,
  last: string,
}
component App:
  state row = Name(first="first-value", last="last-value")
  view:
    text row.last
"#;
    let source = app.join("app.contract");
    std::fs::write(&source, original).unwrap();
    let run = |verb, host, tail: &[&str]| {
        let mut words = vec![verb];
        words.extend(host);
        words.extend(tail);
        exact(&app, &words).unwrap()
    };
    let mut failures = vec![];
    let mut checkpoints = Vec::new();
    for &host in hosts {
        let open = run("open", host, &["/"]);
        assert_eq!(open["verdict"], "pass", "{host:?}: {open}");
    }
    for &host in hosts {
        let matched = run(
            "wait",
            host,
            &["--state", r#"row.last == "last-value""#, "--within", "0"],
        );
        assert_eq!(matched["verdict"], "pass", "{host:?}: {matched}");
        checkpoints.push(matched["result"]["checkpoint"].clone());
    }
    let fields = "  first: string,\n  last: string,";
    assert_eq!(original.matches(fields).count(), 1);
    let edited = original.replace(fields, "  last: string,\n  first: string,");
    std::fs::write(&source, edited).unwrap();
    for &host in hosts {
        let answer = run(
            "wait",
            host,
            &["--state", r#"row.last == "last-value""#, "--within", "0"],
        );
        if answer["findings"][0]["id"] != "session.refused"
            || !answer["findings"][0]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("state schema mismatch")
        {
            failures.push(format!("{host:?}: {answer}"));
        }
    }
    std::fs::write(&source, original).unwrap();
    for (&host, checkpoint) in hosts.iter().zip(checkpoints) {
        let answer = run(
            "wait",
            host,
            &["--state", r#"row.last == "last-value""#, "--within", "0"],
        );
        assert_eq!(answer["verdict"], "pass", "{host:?}: {answer}");
        assert_eq!(answer["result"]["checkpoint"], checkpoint, "{host:?}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
