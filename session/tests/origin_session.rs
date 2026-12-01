//! The development session on an app whose plan has one origin collection: the
//! partition's writer runs on its own thread over the data directory the session's caller
//! gives, and a note added through the session's input entry is there after the session
//! ends and a second starts on the same directory.
//!
//! The fixture is the Notes source of `contract/corpus/origin-collection.contract` with
//! test identities on the draft field, the add button, the list and its rows.
mod support;

use exact_engine_api::{Answered, Event, Node, Question, Verdict};
use exact_session::api::{Answer, Handler, Op, Range, Until};
use exact_session::client::Client;
use exact_session::Started;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use support::Scratch;

/// How long a wait for the collection's answers may take before the test fails: a bound
/// that only ends a hung test.
const BOUND_MS: u64 = 120_000;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/origin-notes")
}

/// Start the session for `app` in `<scratch>/<name>`, its collection kept under `data`.
fn start(scratch: &Scratch, name: &str, app: &Path, data: &Path) -> Result<Client, String> {
    let dir = scratch.0.join(name);
    let hosts = exact_session::Hosts::default();
    let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
    let data = Some(data.to_path_buf());
    let client = match exact_session::start_app_with_data(&dir, app, hosts, unused, data)? {
        Started::New(_) => Client::connect(&dir).map_err(|e| e.to_string())?,
        Started::Attached => return Err(format!("a session already answers at {}", dir.display())),
    };
    match client.call(Op::Open("/".into())) {
        Ok(Answer::Opened(_)) => {}
        other => return Err(format!("open: {other:?}")),
    }
    // A collection admits edits once its first window is presented; an add before then
    // is refused at admission.
    shown(&client, "ready", "Ready");
    Ok(client)
}

fn node(client: &Client, test_id: &str) -> Node {
    let find = Op::Sync(Question::Find {
        test_id: test_id.into(),
    });
    match client.call(find) {
        Ok(Answer::Answered(Answered::Node(Some(node)))) => node,
        other => panic!("find {test_id}: {other:?}"),
    }
}

fn input(client: &Client, event: Event) -> Verdict {
    match client.call(Op::Input(event)) {
        Ok(Answer::Verdict(verdict)) => verdict,
        other => panic!("input: {other:?}"),
    }
}

/// Type `title` into the draft and press add, as a host does.
fn add(client: &Client, title: &str) {
    let text = Event::Text {
        node: node(client, "draft"),
        text: title.into(),
    };
    assert_eq!(input(client, text), Verdict::Accepted);
    let press = Event::Press {
        node: node(client, "add"),
    };
    assert_eq!(input(client, press), Verdict::Accepted);
}

/// Wait until the list shows `title`.
fn shows(client: &Client, title: &str) {
    shown(client, "notes", title)
}

/// Wait until the node with `test_id` shows `text`.
fn shown(client: &Client, test_id: &str, text: &str) {
    let wait = Op::Wait {
        until: Until::Shows {
            test_id: test_id.into(),
            text: text.into(),
        },
        within_ms: BOUND_MS,
        host: None,
    };
    match client.call(wait) {
        Ok(Answer::Held(_)) => {}
        other => panic!("{test_id} shows {text:?}: {other:?}"),
    }
}

/// A note added in one session is in the list of the next session on the same data
/// directory, started right after the first ends.
#[test]
fn a_note_added_in_one_session_is_there_in_the_next() {
    let scratch = Scratch::new("origin-relaunch");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let data = scratch.0.join("data");
    let first = start(&scratch, "s", &app, &data).expect("the first session starts");
    add(&first, "first note");
    shows(&first, "first note");
    first.call(Op::Close).expect("the first session ends");
    let second = start(&scratch, "s", &app, &data).expect("the second session starts");
    shows(&second, "first note");
    second.call(Op::Close).expect("the second session ends");
}

/// The session's start for `app` in `<scratch>/<name>` with `data`, refused or not.
fn started(scratch: &Scratch, name: &str, app: &Path, data: Option<PathBuf>) -> Result<(), String> {
    let hosts = exact_session::Hosts::default();
    let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
    let dir = scratch.0.join(name);
    exact_session::start_app_with_data(&dir, app, hosts, unused, data).map(drop)
}

/// An origin app started with no data directory is refused at start, by the collection's
/// name and the missing directory.
#[test]
fn an_origin_app_with_no_data_directory_is_refused_at_start() {
    let scratch = Scratch::new("origin-no-data");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let refused = started(&scratch, "s", &app, None).expect_err("refused at start");
    assert!(
        refused.contains("`notes`") && refused.contains("data directory"),
        "{refused}"
    );
}

/// A second session on a directory another holds fails its start with the launch's reason,
/// and the first keeps working.
#[test]
fn a_second_session_on_a_held_directory_is_refused_and_the_first_keeps_working() {
    let scratch = Scratch::new("origin-two");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let data = scratch.0.join("data");
    let first = start(&scratch, "a", &app, &data).expect("the first session starts");
    let refused = started(&scratch, "b", &app, Some(data.clone())).expect_err("refused");
    assert!(refused.contains("cannot open"), "{refused}");
    add(&first, "after the refusal");
    shows(&first, "after the refusal");
    first.call(Op::Close).expect("the first session ends");
}

/// A reopen, which rebuilds the engine, is refused by name on an origin session, and the
/// session keeps serving: a note added after the refusal persists.
#[test]
fn a_remake_is_refused_by_name_and_the_session_keeps_serving() {
    let scratch = Scratch::new("origin-remake");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let data = scratch.0.join("data");
    let first = start(&scratch, "s", &app, &data).expect("the session starts");
    let opened = first.checkpoint();
    add(&first, "before");
    shows(&first, "before");
    let refused = first
        .call(Op::Reopen(opened))
        .expect_err("a remake is refused");
    assert!(
        refused.message.contains("does not reload in place"),
        "{refused:?}"
    );
    add(&first, "after");
    shows(&first, "after");
    first.call(Op::Close).expect("the session ends");
    let second = start(&scratch, "s", &app, &data).expect("the next session starts");
    shows(&second, "after");
    second.call(Op::Close).expect("the next session ends");
}

/// An origin app whose manifest states no id is refused at start: its collection would be
/// kept under an id made from its directory's name. The same app with its id stated starts.
#[test]
fn an_origin_app_with_no_stated_id_is_refused_at_start() {
    let scratch = Scratch::new("origin-no-id");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    std::fs::remove_file(app.join("app.json")).unwrap();
    let data = scratch.0.join("data");
    let refused = started(&scratch, "s", &app, Some(data.clone())).expect_err("refused");
    assert_eq!(
        refused,
        "the collection `notes` is kept under the app's id; state `id` in app.json"
    );
    assert!(!data.exists(), "nothing is opened");
    std::fs::copy(fixture().join("app.json"), app.join("app.json")).unwrap();
    let client = start(&scratch, "t", &app, &data).expect("the stated id starts");
    client.call(Op::Close).expect("the session ends");
}

/// An origin app's ordinary work runs: an HTTP source's request is taken and answered
/// through the session, the resource shows the answer, and an add still commits.
#[test]
fn an_origin_apps_ordinary_request_is_answered_and_an_add_still_commits() {
    let scratch = Scratch::new("origin-http");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let source = std::fs::read_to_string(app.join("app.contract")).unwrap();
    let edits = [
        (
            "component Notes\n",
            "source read() as shape number\n  url \"https://example.test/value\"\ncomponent Notes\n  resource answer = read() as shape number else empty()\n",
        ),
        (
            "      button \"Add note\" press=add testId=\"add\"\n",
            "      button \"Add note\" press=add testId=\"add\"\n      text `value ${answer}` testId=\"answer\"\n",
        ),
    ];
    let mut source = source;
    for (from, to) in edits {
        assert_eq!(source.matches(from).count(), 1, "{from:?} once");
        source = source.replacen(from, to, 1);
    }
    std::fs::write(app.join("app.contract"), source).unwrap();
    let data = scratch.0.join("data");
    let client = start(&scratch, "s", &app, &data).expect("the session starts");
    let Ok(Answer::Work(work)) = client.call(Op::TakeWork) else {
        panic!("the session gives its work");
    };
    assert_eq!(work.len(), 1, "one HTTP request: {work:?}");
    let answer = Op::Answer {
        capability: work[0].capability.clone(),
        reply: exact_engine_api::Reply::Response {
            status: 200,
            headers: vec![],
            body: b"42".to_vec(),
        },
    };
    assert!(
        matches!(client.call(answer), Ok(Answer::Verdict(Verdict::Accepted))),
        "the answer is accepted"
    );
    shown(&client, "answer", "value 42");
    add(&client, "after the answer");
    shows(&client, "after the answer");
    client.call(Op::Close).expect("the session ends");
}

/// Every operation that would rebuild an origin session's engine or edit its app's sources
/// is refused by name before anything moves: with an add's press queued and not run, each
/// is refused with the sentence, no turn is recorded, and the press is still queued.
#[test]
fn every_edit_is_refused_by_name_before_anything_moves() {
    use exact_session_host::StyleChange;
    let scratch = Scratch::new("origin-edits");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let data = scratch.0.join("data");
    let client = start(&scratch, "s", &app, &data).expect("the session starts");
    let checkpoint = client.checkpoint();
    let text = Event::Text {
        node: node(&client, "draft"),
        text: "queued".into(),
    };
    assert_eq!(input(&client, text), Verdict::Accepted);
    let press = Event::Press {
        node: node(&client, "add"),
    };
    assert!(matches!(
        client.call(Op::Post(press)),
        Ok(Answer::Verdict(Verdict::Queued))
    ));
    let turns = |client: &Client| match client.call(Op::Turns(0)) {
        Ok(Answer::Turns(turns)) => turns.len(),
        other => panic!("turns: {other:?}"),
    };
    let before = turns(&client);
    let color = || StyleChange::Set("red".to_owned());
    let edits = [
        Op::SetStyle {
            test_id: "draft".into(),
            property: "color".into(),
            value: color(),
        },
        Op::EditStyle {
            host: None,
            test_id: Some("draft".into()),
            property: "color".into(),
            value: color(),
            expect: None,
        },
        Op::EditToken {
            name: "color.accent".into(),
            value: "red".into(),
        },
        Op::Sync(Question::SetToken {
            name: "color.accent".into(),
            value: "red".into(),
        }),
        Op::Studio {
            op: exact_studio::api::Op::Edit {
                token: "color.accent".into(),
                value: "red".into(),
            },
            bounds: None,
        },
        Op::Reopen(checkpoint),
    ];
    for edit in edits {
        let name = format!("{edit:?}");
        let refused = client.call(edit).expect_err(&name);
        assert_eq!(
            refused.message,
            "an app with an origin collection does not reload in place yet; restart the session",
            "{name}"
        );
        assert_eq!(turns(&client), before, "{name}: no turn ran");
    }
    let Ok(Answer::Screen(Ok(screen))) = client.call(Op::Screen) else {
        panic!("the screen");
    };
    // The draft field shows the title; no row shows it yet.
    let shown = screen.iter().filter(|t| *t == "queued").count();
    assert_eq!(shown, 1, "{screen:?}");
    assert!(matches!(
        client.call(Op::Run),
        Ok(Answer::Verdict(Verdict::Accepted))
    ));
    shows(&client, "queued");
    client.call(Op::Close).expect("the session ends");
}

/// An origin session's records and lookups name the app's sources, whatever the working
/// directory: an add's record names its handler's file and line, and a style trace of the
/// list answers.
#[test]
fn an_origin_sessions_records_name_the_apps_sources() {
    let scratch = Scratch::new("origin-sources");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let data = scratch.0.join("data");
    assert!(!std::env::current_dir().unwrap().starts_with(&app));
    let client = start(&scratch, "s", &app, &data).expect("the session starts");
    add(&client, "sourced");
    shows(&client, "sourced");
    let Ok(Answer::Record(turns)) = client.call(Op::Record(Range::Since(None))) else {
        panic!("the turn record");
    };
    let add = turns.iter().find_map(|turn| match &turn.handler {
        Handler::Action { name, at } if name == "add" => Some(at.clone()),
        _ => None,
    });
    assert_eq!(add, Some(Some("app.contract:10:3".into())), "{turns:?}");
    let trace = client.call(Op::StyleTrace {
        target: "notes".into(),
        property: "height".into(),
    });
    assert!(matches!(trace, Ok(Answer::StyleTrace(Ok(_)))), "{trace:?}");
    client.call(Op::Close).expect("the session ends");
}
