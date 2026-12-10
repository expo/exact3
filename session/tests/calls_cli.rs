//! Acceptance for app calls in a session (LLP 1172.005 E20, LLP 1172.025 A2): Caltrain
//! opens hostless to Home through the built `exact`, one process per verb. Home shows the
//! default station's name and its departures; `exact requests` lists each call the open
//! issued by its source, settled; `exact record` shows a call's issue and its delivery.
//!
//! The hourly leg runs the `exact-session` that `exact open` starts, which builds the
//! carrier from Caltrain's data crate (cold, then warm from its cache).
mod support;

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Instant;
use support::walk::{run, Wrong};
use support::Scratch;

fn tree() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A copy of Caltrain at `to`, without session state, whose `data` names the tree's data
/// crate: the crate's own manifest finds its dependencies from where it is.
pub fn caltrain_copy(to: &Path) {
    let from = tree().join("apps/caltrain");
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(&from).unwrap().flatten() {
        let (name, path) = (entry.file_name(), entry.path());
        match name.to_str() {
            Some(".exact" | "target") => {}
            Some("data") => {
                std::os::unix::fs::symlink(path.canonicalize().unwrap(), to.join(name)).unwrap()
            }
            _ => copy(&path, &to.join(name)),
        }
    }
}

fn copy(from: &Path, to: &Path) {
    if !from.is_dir() {
        std::fs::copy(from, to).unwrap();
        return;
    }
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        copy(&entry.path(), &to.join(entry.file_name()));
    }
}

fn texts(e: &Value) -> Vec<String> {
    let texts = e["result"]["texts"].as_array().cloned().unwrap_or_default();
    texts
        .iter()
        .filter_map(|t| t.as_str().map(String::from))
        .collect()
}

fn holds(name: &str, ok: bool, seen: &Value) -> Result<(), Wrong> {
    ok.then_some(())
        .ok_or_else(|| (name.to_string(), seen.to_string()))
}

/// The six app sources Home asks.
pub const SOURCES: [&str; 6] = [
    "board",
    "defaultLocation",
    "nearest",
    "search",
    "station",
    "stations",
];

/// `exact open /`, then Home read back: the checkpoint the open left.
pub fn home(app: &Path) -> Result<String, Wrong> {
    let opened = run(app, "open /", &["open", "/"])?;
    holds("open /", opened["verdict"] == "pass", &opened)?;
    let checkpoint = opened["result"]["checkpoint"].as_str().unwrap_or_default();
    let name = run(app, "show station-name", &["show", "station-name"])?;
    let named = texts(&name).iter().any(|t| t == "Mountain View");
    holds("the default station's name", named, &name)?;
    let board = run(app, "show board-north", &["show", "board-north"])?;
    let rows = texts(&board).iter().any(|t| t.contains("San Francisco"));
    holds("a departure row", rows, &board)?;
    let listed = run(app, "requests", &["requests"])?;
    let calls = listed["result"]["calls"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let source = |c: &Value| c["source"].as_str().unwrap_or_default().to_string();
    for want in ["defaultLocation", "station", "board", "nearest", "stations"] {
        let mut asked = calls.iter().filter(|c| source(c) == want);
        let settled = asked.any(|c| c["settled"] == "answered");
        holds(&format!("{want} listed and answered"), settled, &listed)?;
    }
    let outstanding = calls.iter().any(|c| c["settled"] == "outstanding");
    holds("no call outstanding", !outstanding, &listed)?;
    let record = run(app, "record --since", &["record", "--since"])?;
    let text = record["result"]["text"].as_str().unwrap_or_default();
    let ticket = calls
        .iter()
        .find(|c| source(c) == "defaultLocation")
        .and_then(|c| c["ticket"].as_u64())
        .unwrap_or_default();
    let issued = format!("issued {ticket} call defaultLocation for location");
    let delivered = format!("input deliver {ticket} called");
    let shown = text.contains(&issued) && text.contains(&delivered);
    holds(
        "the record shows the call's issue and delivery",
        shown,
        &record,
    )?;
    let why = run(
        app,
        "why the location's call",
        &["why", &ticket.to_string()],
    )?;
    let text = why["result"]["text"].as_str().unwrap_or_default();
    let answered = text.contains("completed by turn") && text.contains(&delivered);
    holds("why the location's call", answered, &why)?;
    Ok(checkpoint.to_string())
}

fn close(app: &Path) {
    let _ = exact_session::close(&exact_session::default_dir(app).unwrap());
}

/// Through the `exact-session` `exact open` starts: the carrier is built from Caltrain's
/// data crate on the first open, and taken from its cache on the second.
#[test]
#[ignore = "hourly: the carrier's cold build"]
fn hourly_the_built_carrier_reaches_home() {
    let scratch = Scratch::new("calls-built");
    let app = scratch.0.join("caltrain");
    caltrain_copy(&app);
    let mut times = vec![];
    let result = (|| {
        for _ in 0..2 {
            let started = Instant::now();
            run(&app, "open /", &["open", "/"])?;
            times.push(started.elapsed());
            close(&app);
        }
        home(&app)
    })();
    close(&app);
    eprintln!("first opens, cold then warm: {times:?}");
    assert_eq!(result.map(drop), Ok(()));
}

/// This test binary as a carrier process: re-run with `EXACT_TEST_CARRIER` naming a log, its
/// test `carrier` serves Caltrain's crate, logging each call, and, for a search for
/// `panic`, `abort` or `wrong`, panics, dies, or answers a value of another type.
#[test]
fn carrier() {
    if let Some(log) = std::env::var_os("EXACT_TEST_CARRIER") {
        let log = PathBuf::from(log);
        logged(&log, &format!("pid {}", std::process::id()));
        exact_engine_carrier::serve(Probed(caltrain_data::Caltrain, log));
        std::process::exit(0);
    }
}

struct Probed(caltrain_data::Caltrain, PathBuf);

impl exact_data_seam::DataSource for Probed {
    fn query(
        &mut self,
        source: &str,
        args: &[exact_plan::Value],
    ) -> Result<exact_plan::Value, exact_data_seam::DataError> {
        logged(&self.1, source);
        let asked = (source == "search").then(|| args.first().and_then(|a| a.as_str()));
        match asked.flatten() {
            Some("panic") => panic!("asked to panic"),
            Some("abort") => std::process::abort(),
            Some("wrong") => Ok(exact_plan::Value::str("not a list")),
            _ => self.0.query(source, args),
        }
    }
}

fn logged(log: &Path, line: &str) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

/// The calls the carrier ran, and the pid of the last carrier started.
fn ran(log: &Path) -> (usize, Option<String>) {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let pid = text
        .lines()
        .filter_map(|l| l.strip_prefix("pid "))
        .next_back();
    let calls = text.lines().filter(|l| !l.starts_with("pid ")).count();
    (calls, pid.map(String::from))
}

/// The search call for `query`, as `exact requests` lists it: how it settled.
fn search(app: &Path, query: &str) -> Result<String, Wrong> {
    let listed = run(app, "requests", &["requests"])?;
    let calls = listed["result"]["calls"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let quoted = format!("[\"{query}\",");
    let found = calls.iter().rev().find(|c| {
        c["source"] == "search" && c["args"].as_str().is_some_and(|a| a.starts_with(&quoted))
    });
    let settled = found.and_then(|c| c["settled"].as_str()).map(String::from);
    settled.ok_or_else(|| (format!("search {query} listed"), listed.to_string()))
}

fn typed(app: &Path, query: &str) -> Result<Value, Wrong> {
    let words = ["type", "station-search", "--text", query];
    run(app, &format!("type {query}"), &words)
}

/// The session in this process, at the directory `exact` looks in, with this test binary as
/// its carrier: Home; a reopen that runs no call; then a function that panics, a carrier
/// that dies and the one started after it, and an answer of another type.
#[test]
#[ignore = "blocks in its own row, apart from notes: cargo test -p exact-session --lib --test calls_cli -- --ignored caltrain_"]
fn caltrain_home_and_its_carrier_through_exact() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let scratch = Scratch::new("calls");
    let app = scratch.0.join("caltrain");
    caltrain_copy(&app);
    let log = scratch.0.join("carrier.log");
    let starts = std::sync::Arc::new(AtomicUsize::new(0));
    let (counted, logs) = (starts.clone(), log.clone());
    let carrying: exact_session::Carrying = std::sync::Arc::new(move |_| {
        let (counted, logs) = (counted.clone(), logs.clone());
        Ok(Box::new(move || {
            counted.fetch_add(1, SeqCst);
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.args(["carrier", "--exact", "--test-threads=1"]);
            command.env("EXACT_TEST_CARRIER", &logs);
            command
        }))
    });
    let dir = exact_session::default_dir(&app).unwrap();
    let hosts = exact_session::Hosts::default();
    let started = exact_session::start_app(&dir, &app, hosts, carrying);
    assert!(matches!(started, Ok(exact_session::Started::New(_))));
    let result = (|| -> Result<Option<String>, Wrong> {
        let home = home(&app)?;
        let (before, _) = ran(&log);
        let reopened = run(&app, "reopen Home", &["reopen", &home])?;
        let same = reopened["result"]["checkpoint"] == home.as_str();
        holds("the reopen reaches Home's checkpoint", same, &reopened)?;
        let name = run(&app, "show station-name", &["show", "station-name"])?;
        holds(
            "the reopen shows Home",
            texts(&name) == ["Mountain View"],
            &name,
        )?;
        holds("the reopen ran no call", ran(&log).0 == before, &reopened)?;
        let pressed = run(&app, "press change-station", &["press", "change-station"])?;
        holds(
            "press change-station",
            pressed["verdict"] == "pass",
            &pressed,
        )?;
        let typed_ok = |e: Value| holds("type", e["verdict"] == "pass", &e);
        typed_ok(typed(&app, "panic")?)?;
        let panicked = search(&app, "panic")?;
        let named = panicked.starts_with("failed: search: the function panicked: asked to panic");
        holds("a panic fails its call", named, &Value::String(panicked))?;
        typed_ok(typed(&app, "abort")?)?;
        let died = search(&app, "abort")?;
        let ended = died.starts_with("failed: search: the carrier ended");
        holds(
            "a carrier that dies fails its call",
            ended,
            &Value::String(died),
        )?;
        typed_ok(typed(&app, "san")?)?;
        let again = search(&app, "san")?;
        let restarted = again == "answered" && starts.load(SeqCst) == 2;
        holds(
            "the next call starts another",
            restarted,
            &Value::String(again),
        )?;
        let wrong = typed(&app, "wrong")?;
        let cause = "search answered a value that is not its declared type";
        let message = wrong["findings"][0]["message"].as_str().unwrap_or_default();
        holds(
            "a wrong type is refused naming its source",
            message.contains(cause),
            &wrong,
        )?;
        let refused = search(&app, "wrong")?;
        let spent = refused.starts_with(&format!("refused: {cause}"));
        holds(
            "a wrong type spends its call",
            spent,
            &Value::String(refused),
        )?;
        // No app function ran in the session's process, so none on the engine's thread.
        let pid = ran(&log).1;
        let elsewhere = pid
            .as_ref()
            .is_some_and(|p| *p != std::process::id().to_string());
        holds(
            "the carrier is a process of its own",
            elsewhere,
            &Value::Null,
        )?;
        Ok(pid)
    })();
    close(&app);
    let pid = result.clone().ok().flatten().unwrap_or_default();
    let mut alive = std::process::Command::new("kill");
    let alive = alive
        .args(["-0", &pid])
        .stderr(std::process::Stdio::null())
        .status();
    let ended = alive.is_ok_and(|s| !s.success());
    assert_eq!(result.map(drop), Ok(()));
    assert!(ended, "the carrier {pid} outlived its session");
}

#[test]
fn a_carrier_that_stops_reading_leaves_host_records_and_close_responsive() {
    use exact_session::{
        api::{Answer, Op},
        client::Client,
        Hosts, Started,
    };
    use exact_session_host::Record;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::time::Duration;

    let scratch = Scratch::new("calls-blocked-input");
    let app = &scratch.0;
    let source = format!(
        r#"type Label = {{
  title: string,
}}
component App:
  resource first = greet("first") as shape Label
  resource second = greet("{}") as shape Label
  view:
    column:
      text first.title
      text second.title
"#,
        "x".repeat(256 * 1024)
    );
    std::fs::write(app.join("app.contract"), source).unwrap();
    std::fs::write(
        app.join("app.json"),
        include_str!("../ios/tests/call-fixture/app.json"),
    )
    .unwrap();
    let marker = app.join("read");
    let read = marker.clone();
    let carrying: exact_session::Carrying = Arc::new(move |_| {
        let read = read.clone();
        Ok(Box::new(move || {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "read -r line; : > \"$1\"; exec sleep 8", "carrier"]);
            command.arg(&read);
            command
        }))
    });
    let dir = exact_session::default_dir(app).unwrap();
    let hosts = Hosts::default().carrier(
        "engine",
        Arc::new(|app, dir| {
            Ok(Box::new(exact_session_host_engine::Interim::launch(
                app, dir,
            )?))
        }),
    );
    let Started::New(session) = exact_session::start_app(&dir, app, hosts, carrying).unwrap()
    else {
        panic!("a new session");
    };
    let mut opening = UnixStream::connect(exact_session::socket(&dir)).unwrap();
    writeln!(
        opening,
        "{}",
        serde_json::to_string(&exact_session::api::Request {
            seq: 1,
            op: Op::Open("/".into()),
        })
        .unwrap()
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !marker.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let stream = UnixStream::connect(exact_session::socket(&dir)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let client = Client::over(stream).unwrap();
    let host = client.call(Op::Host {
        host: "engine".into(),
        record: serde_json::to_value(Record::Url).unwrap(),
    });
    let closed = client.call(Op::Close);
    if closed.is_err() {
        let _ = exact_session::close(&dir);
    }
    session.join();
    assert!(marker.exists(), "the carrier read its first call");
    assert!(matches!(host, Ok(Answer::Host(_))), "host record: {host:?}");
    assert!(matches!(closed, Ok(Answer::Closed(_))), "close: {closed:?}");
}
