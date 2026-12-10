//! The development session on an app whose plan has one origin collection: the
//! partition's writer runs on its own thread over the data directory the session's caller
//! gives, and a note added through the session's input entry is there after the session
//! ends and a second starts on the same directory.
//!
//! The fixture is the Notes source of `contract/corpus/origin-collection.contract` with
//! test identities on the draft field, the add button, the list and its rows.
mod support;

use exact_engine_api::{Answered, Event, Node, Question, Verdict};
use exact_session::api::{Answer, Handler, Input, Op, Range, Until};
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
    start_with(scratch, name, app, Some(data.to_path_buf()))
}

/// [`start`], with no data directory given keeping the collection in the app's default.
fn start_with(
    scratch: &Scratch,
    name: &str,
    app: &Path,
    data: Option<PathBuf>,
) -> Result<Client, String> {
    let dir = scratch.0.join(name);
    let hosts = exact_session::Hosts::default();
    let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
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
    let data = scratch.0.join("first launch/nested/data");
    let first = start(&scratch, "s", &app, &data).expect("the first session starts");
    add(&first, "first note");
    shows(&first, "first note");
    first.call(Op::Close).expect("the first session ends");
    let second = start(&scratch, "s", &app, &data).expect("the second session starts");
    shows(&second, "first note");
    second.call(Op::Close).expect("the second session ends");
}

#[test]
fn session_leaves_a_missing_reserved_ancestor_uncreated() {
    let scratch = Scratch::new("origin-reserved-parent");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let stage = scratch.0.join("account.stage");
    let result = start(&scratch, "s", &app, &stage.join("nested/data"));
    let Err(error) = result else {
        panic!("the session accepted a reserved ancestor");
    };
    assert!(error.contains("name ends in .stage"), "{error}");
    assert!(!stage.exists());
}

struct Resident(std::process::Child);

impl Resident {
    fn start(app: &Path, dir: &Path) -> (Self, Client) {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let mut resident = Self(
            Command::new(support::exact_binary())
                .arg("--session")
                .args([app, dir])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut ready = String::new();
        BufReader::new(resident.0.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "ready");
        let client = Client::connect(dir).unwrap();
        assert!(matches!(
            client.call(Op::Open("/".into())),
            Ok(Answer::Opened(_))
        ));
        shown(&client, "ready", "Ready");
        println!("resident {} started", resident.0.id());
        (resident, client)
    }

    fn close(&mut self, client: &Client) {
        assert!(matches!(client.call(Op::Close), Ok(Answer::Closed(_))));
        assert!(self.0.wait().unwrap().success());
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn data_files(data: &Path, label: &str) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    let mut dirs = vec![data.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                files.insert(
                    path.strip_prefix(data).unwrap().to_owned(),
                    std::fs::read(path).unwrap(),
                );
            }
        }
    }
    let listing: Vec<_> = files
        .iter()
        .map(|(path, bytes)| (path, bytes.len()))
        .collect();
    println!("{label}: {listing:?}");
    files
}

#[test]
fn origin_notes_rows_survive_process_death_and_orderly_close() {
    use std::os::unix::process::ExitStatusExt;

    let scratch = Scratch::new("origin-process");
    for stop in ["killed", "closed"] {
        let app = scratch.0.join(stop);
        exact_session::copy_app(&fixture(), &app).unwrap();
        let contract = app.join("app.contract");
        let source = std::fs::read_to_string(&contract).unwrap();
        let source = source
            .replace("  state draft", "  state submitted = false\n  state draft")
            .replace(
                "    write notes.add",
                "    submitted = true\n    write added = notes.add",
            )
            .replace(
                "      if current(notes)",
                "      if submitted and not pending(added) and not failed(added)\n        text \"Saved\" testId=\"saved\"\n      if current(notes)",
            );
        std::fs::write(contract, source).unwrap();
        let data = app.join(".exact/data");
        let dir = exact_session::default_dir(&app).unwrap();
        let (mut first, client) = Resident::start(&app, &dir);
        data_files(&data, &format!("{stop}: first start"));
        add(&client, "kept across restart");
        shown(&client, "saved", "Saved");
        if stop == "killed" {
            first.0.kill().unwrap();
            assert_eq!(first.0.wait().unwrap().signal(), Some(9));
        } else {
            first.close(&client);
        }
        let before = data_files(&data, &format!("{stop}: before restart"));
        let (mut second, client) = Resident::start(&app, &dir);
        shows(&client, "kept across restart");
        let after = data_files(&data, &format!("{stop}: second start"));
        assert_eq!(
            before.get(Path::new("selector")),
            after.get(Path::new("selector"))
        );
        let changed: std::collections::BTreeSet<_> = before
            .keys()
            .chain(after.keys())
            .filter(|path| before.get(*path) != after.get(*path))
            .collect();
        println!("{stop}: changed across restart: {changed:?}");
        second.close(&client);
    }
}

/// The session's start for `app` in `<scratch>/<name>` with `data`, refused or not.
fn started(scratch: &Scratch, name: &str, app: &Path, data: Option<PathBuf>) -> Result<(), String> {
    let hosts = exact_session::Hosts::default();
    let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
    let dir = scratch.0.join(name);
    exact_session::start_app_with_data(&dir, app, hosts, unused, data).map(drop)
}

#[test]
fn first_launch_publishes_the_default_data_ancestor() {
    let scratch = Scratch::new("origin-default");
    for location in ["separate", "default", "inside"] {
        let app = scratch.0.join(format!("app-{location}"));
        exact_session::copy_app(&fixture(), &app).unwrap();
        let stage = app.join(".exact.stage");
        std::fs::create_dir(&stage).unwrap();
        assert!(!app.join(".exact").exists());
        let dir = match location {
            "default" => exact_session::default_dir(&app).unwrap(),
            "inside" => app.join(".exact/session"),
            _ => scratch.0.join("session"),
        };
        let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
        let session = exact_session::start_app_with_data(
            &dir,
            &app,
            exact_session::Hosts::default(),
            unused,
            None,
        )
        .unwrap();
        assert!(matches!(session, Started::New(_)));
        assert!(
            !stage.exists(),
            "publication resumes the staged .exact directory"
        );
        assert_eq!(
            std::fs::read(app.join(".exact/.gitignore")).unwrap(),
            b"*\n"
        );
        assert!(app.join(".exact/data/selector").is_file());
        let client = Client::connect(&dir).unwrap();
        client.call(Op::Close).unwrap();
    }
}

#[test]
fn relative_app_uses_the_durably_published_default_data_directory() {
    const CHILD: &str = "EXACT_SESSION_RELATIVE_APP";
    if let Some(dir) = std::env::var_os(CHILD).map(PathBuf::from) {
        let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
        let session = exact_session::start_app_with_data(
            &dir,
            Path::new("app"),
            exact_session::Hosts::default(),
            unused,
            None,
        )
        .unwrap();
        let Started::New(handle) = session else {
            panic!("a new session starts");
        };
        let client = Client::connect(&dir).unwrap();
        assert!(matches!(
            client.call(Op::Open("/".into())),
            Ok(Answer::Opened(_))
        ));
        shown(&client, "ready", "Ready");
        add(&client, "durable note");
        shows(&client, "durable note");
        assert!(matches!(client.call(Op::Close), Ok(Answer::Closed(_))));
        handle.join();
        return;
    }

    let scratch = Scratch::new("origin-relative");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    // A prior publication left this directory at its staging name.
    let staged = app.join(".exact.stage");
    std::fs::create_dir(&staged).unwrap();
    std::fs::write(
        staged.join(".exact-ancestor-pending"),
        b"exact-native-ancestor-v1\n",
    )
    .unwrap();
    std::fs::write(staged.join("kept"), b"kept").unwrap();
    let dir = app.join(".exact/session");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .current_dir(&scratch.0)
        .env(CHILD, &dir)
        .args([
            "--exact",
            "relative_app_uses_the_durably_published_default_data_directory",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!staged.exists());
    assert_eq!(std::fs::read(app.join(".exact/kept")).unwrap(), b"kept");
    let data = app.join(".exact/data");
    let client = start(&scratch, "reopen", &app, &data).unwrap();
    shows(&client, "durable note");
    client.call(Op::Close).unwrap();
}

fn hello(scratch: &Scratch) -> PathBuf {
    let app = scratch.0.join("app");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
    exact_session::copy_app(&source, &app).unwrap();
    app
}

fn start_hello(app: &Path, dir: &Path) -> Result<Started, String> {
    exact_session::start_app(
        dir,
        app,
        exact_session::Hosts::default(),
        Arc::new(|_: &Path| unreachable!("Hello has no app source")),
    )
}

#[test]
fn hello_lookup_and_launch_leave_an_unrelated_stage_untouched() {
    let scratch = Scratch::new("plain-no-store");
    let app = hello(&scratch);
    let stage = app.join(".exact.stage");
    std::fs::create_dir(&stage).unwrap();
    std::fs::write(stage.join("unrelated"), b"kept").unwrap();

    let dir = exact_session::default_dir(&app).unwrap();
    assert!(!app.join(".exact").exists(), "lookup creates no directory");
    let Started::New(handle) = start_hello(&app, &dir).unwrap() else {
        panic!("Hello starts");
    };
    let client = Client::connect(&dir).unwrap();
    assert!(matches!(
        client.call(Op::Open("/".into())),
        Ok(Answer::Opened(_))
    ));
    assert_eq!(std::fs::read(stage.join("unrelated")).unwrap(), b"kept");
    assert!(!app.join(".exact/data").exists());
    assert!(matches!(client.call(Op::Close), Ok(Answer::Closed(_))));
    handle.join();
}

#[test]
fn attaching_to_hello_does_not_lock_or_publish_storage() {
    let scratch = Scratch::new("plain-attach-no-store");
    let app = hello(&scratch);
    let dir = exact_session::default_dir(&app).unwrap();
    let Started::New(handle) = start_hello(&app, &dir).unwrap() else {
        panic!("Hello starts");
    };
    let client = Client::connect(&dir).unwrap();

    // Held namespaces and a foreign marker would both refuse storage preparation.
    let namespace = std::fs::File::open(&app).unwrap();
    namespace.try_lock().unwrap();
    let storage = std::fs::File::open(app.join(".exact")).unwrap();
    storage.try_lock().unwrap();
    let marker = app.join(".exact/.exact-ancestor-pending");
    std::fs::write(&marker, b"foreign").unwrap();
    assert!(matches!(start_hello(&app, &dir), Ok(Started::Attached)));
    assert_eq!(std::fs::read(&marker).unwrap(), b"foreign");
    assert!(!app.join(".exact/data").exists());
    assert!(matches!(client.call(Op::Close), Ok(Answer::Closed(_))));
    handle.join();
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

/// Starts two sessions on one app's default data directory, the second refused while the
/// first works on; with `seeded`, the witness the first's launch left in `.exact` is
/// removed between the two. Answers whether the second's start changed an entry of the
/// app's directory, as moving `.exact` away and back does.
fn second_on_default_data(seeded: bool) -> bool {
    use std::os::unix::fs::MetadataExt;

    let name = ["origin-two-default", "origin-two-seed"][usize::from(seeded)];
    let scratch = Scratch::new(name);
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let first = start_with(&scratch, "a", &app, None).expect("the first session starts");
    let witness = app.join(".exact/.exact-ancestor-published");
    assert!(witness.is_file(), "the first launch leaves its witness");
    if seeded {
        std::fs::remove_file(&witness).unwrap();
    }
    let changed = |path: &Path| {
        let meta = std::fs::metadata(path).unwrap();
        (
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        )
    };
    let before = changed(&app);
    let refused = started(&scratch, "b", &app, None).expect_err("refused");
    assert!(
        refused.contains("another session holds the directory open"),
        "{refused}"
    );
    let moved = changed(&app) != before;
    add(&first, "after the refusal");
    shows(&first, "after the refusal");
    first.call(Op::Close).expect("the first session ends");
    moved
}

/// The same on the default data directory: the first session's launch published `.exact`
/// and left its witness there, so the second's start, refused because the first holds the
/// data, changes no entry of the app's directory and the first keeps working. Seed: with the
/// witness removed, the second's start moves `.exact`, and the check sees it.
#[test]
fn a_second_session_on_held_default_data_is_refused_and_leaves_exact_in_place() {
    assert!(
        !second_on_default_data(false),
        "the refused start moved .exact"
    );
    assert!(
        second_on_default_data(true),
        "the seed's move of .exact is not seen"
    );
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
            "source read() -> number:\n  url \"https://example.test/value\"\ncomponent Notes:\n  resource answer = read() as shape number else empty()\n",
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
    let Ok(Answer::Record(turns)) = client.call(Op::Record(Range::Since(None))) else {
        panic!("the turn record");
    };
    // The writer's answers are turns too, journaled with no reply: an origin session
    // never replays. The request's answer is one turn, its reply journaled.
    let ticket = work[0].capability.ticket;
    let delivered: Vec<_> = (turns.iter())
        .filter_map(|turn| match &turn.input {
            Input::Deliver { ticket: t, reply } if *t == ticket => Some(reply.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(delivered, ["response 200"], "one delivery, journaled");
    add(&client, "after the answer");
    shows(&client, "after the answer");
    client.call(Op::Close).expect("the session ends");
    let again = start(&scratch, "s", &app, &data).expect("the session starts again");
    shows(&again, "after the answer");
    again.call(Op::Close).expect("the session ends again");
}

/// Every operation that would rebuild an origin session's engine or edit its app's sources
/// is refused by name before anything moves: with an add's press queued and not run, each
/// is refused with the sentence, the turn record and the checkpoint (the journal's digest)
/// are as they were, and the press is still queued. The source is broken first, so a
/// compile, had one run, would have answered with the source's diagnostic instead.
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
    let journal = |client: &Client| {
        let record = client.call(Op::Record(Range::Since(None)));
        (format!("{record:?}"), client.checkpoint())
    };
    let before = journal(&client);
    let source = std::fs::read_to_string(app.join("app.contract")).unwrap();
    std::fs::write(app.join("app.contract"), format!("{source}\nbroken (\n")).unwrap();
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
        assert!(journal(&client) == before, "{name}: the journal moved");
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
    let Ok(Answer::StyleTrace(Ok(values))) = &trace else {
        panic!("the style trace: {trace:?}");
    };
    // The list's height traces to its authored `384` in app.contract, on the list's line.
    let source = std::fs::read_to_string(app.join("app.contract")).unwrap();
    let line = source
        .lines()
        .position(|l| l.contains("list virtualized"))
        .unwrap()
        + 1;
    let ranges: Vec<_> = (values.iter())
        .filter_map(|value| match &value.origin {
            exact_style_api::StyleOrigin::Authored { range } => Some(range),
            _ => None,
        })
        .map(|r| {
            let text = &source[r.start as usize..r.end as usize];
            (r.file.as_str(), r.line, text)
        })
        .collect();
    assert_eq!(ranges.len(), 1, "{trace:?}");
    let (file, at, text) = ranges[0];
    assert_eq!((file, at), ("app.contract", line as u32), "{trace:?}");
    assert!(text.contains("384"), "{text:?}");
    client.call(Op::Close).expect("the session ends");
}

/// `exact <words>` in `dir`, as a person runs it, passing; its result.
fn ran(dir: &Path, words: &[&str]) -> serde_json::Value {
    let envelope = support::exact(dir, words).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(envelope["verdict"], "pass", "exact {words:?}: {envelope}");
    envelope["result"].clone()
}

/// `exact open /` in `app` until the collection is presented, as a person starts it.
fn opened(app: &Path) {
    ran(app, &["open", "/"]);
    let within = BOUND_MS.to_string();
    ran(
        app,
        &["wait", "ready", "--shows", "Ready", "--within", &within],
    );
}

/// Type `title` and press add through the built `exact`, then wait until the list shows it.
fn added(app: &Path, title: &str) {
    ran(app, &["type", "draft", "--text", title]);
    ran(app, &["press", "add"]);
    let within = BOUND_MS.to_string();
    ran(
        app,
        &["wait", "notes", "--shows", title, "--within", &within],
    );
}

/// The texts the list shows, read through the built `exact`.
fn listed(app: &Path) -> Vec<String> {
    let texts = ran(app, &["show", "notes"])["texts"].clone();
    serde_json::from_value(texts).expect("the list's texts")
}

/// The sessions `exact open` started for these apps, closed when a check ends, passing or not.
struct Closes(Vec<PathBuf>);

impl Drop for Closes {
    fn drop(&mut self) {
        for app in &self.0 {
            if let Ok(dir) = exact_session::default_dir(app) {
                let _ = exact_session::close(&dir);
            }
        }
    }
}

/// `exact open` gives an origin app its rows under `<app>/.exact/data`: a note added in one
/// session is there in the next; a second session on the app while the first runs attaches
/// (one session, one writer); a copy of the app directory keeps its own rows.
#[test]
fn exact_open_keeps_an_origin_apps_rows_beside_its_session() {
    let scratch = Scratch::new("origin-open");
    let app = scratch.0.join("app");
    let copy = scratch.0.join("copy");
    let _closes = Closes(vec![app.clone(), copy.clone()]);
    exact_session::copy_app(&fixture(), &app).unwrap();
    opened(&app);
    added(&app, "first note");
    let data = app.join(".exact/data");
    assert!(data.is_dir(), "the rows are kept under {}", data.display());
    let second = std::process::Command::new(support::exact_binary())
        .arg("--session")
        .arg(&app)
        .arg(exact_session::default_dir(&app).unwrap())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&second.stdout).trim(), "attached");
    exact_session::copy_app(&app, &copy).unwrap();
    opened(&copy);
    assert!(!listed(&copy).contains(&"first note".to_string()));
    added(&copy, "copied note");
    // Every edit was answered: the close counts none, beside what it always said.
    let closed = serde_json::json!({ "closed": ["engine"], "session": "closed", "unsaved": 0 });
    assert_eq!(ran(&copy, &["close"]), closed);
    assert_eq!(ran(&app, &["close"]), closed);
    opened(&app);
    let shown = listed(&app);
    assert!(shown.contains(&"first note".to_string()), "{shown:?}");
    assert!(!shown.contains(&"copied note".to_string()), "{shown:?}");
    ran(&app, &["close"]);
    opened(&copy);
    let shown = listed(&copy);
    assert!(shown.contains(&"copied note".to_string()), "{shown:?}");
    assert!(!shown.contains(&"first note".to_string()), "{shown:?}");
    // As a person reads it, the count is not printed.
    let printed = std::process::Command::new(support::exact_binary())
        .arg("close")
        .current_dir(&copy)
        .output()
        .unwrap();
    assert!(printed.status.success(), "{printed:?}");
    let text = String::from_utf8_lossy(&printed.stdout);
    let lines: Vec<_> = text.lines().take(3).collect();
    assert_eq!(
        lines[..2],
        ["closed [\"engine\"]; the session is closed", ""],
        "{text}"
    );
    assert!(lines[2].starts_with("pass (exit 0)"), "{text}");
    assert!(!text.contains("unsaved"), "{text}");
}

/// Every edit a host would write to the app's sources is refused by name on an origin
/// session before any host is asked: a hosted token edit, a host's token and style records,
/// a hosted style edit and a host's undo, sent as a client sends them, both through the web
/// paint ingress (a `web` carrier that edits in place) and to a host that does not. The
/// app's files and the turn record are as they were.
#[test]
fn every_hosted_source_edit_is_refused_by_name() {
    use exact_session_host::{InPlaceStyle, Record, StyleChange};
    let scratch = Scratch::new("origin-hosted");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let design = "forma notes\n\ntheme\n  note.ink = #1d4ed8  scheme=fixed\n";
    std::fs::write(app.join("app.forma"), design).unwrap();
    let dir = scratch.0.join("s");
    // `web` edits in place, so the paint ingress takes its edits; `ios` is not registered.
    let never = |_: &Path, _: &Path| -> Result<Box<dyn InPlaceStyle>, String> {
        unreachable!("no host launches for a refused edit")
    };
    let hosts = exact_session::Hosts::default().carrier_with_in_place_style("web", Arc::new(never));
    let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
    let data = Some(scratch.0.join("data"));
    let started = exact_session::start_app_with_data(&dir, &app, hosts, unused, data).unwrap();
    assert!(matches!(started, Started::New(_)));
    let client = Client::connect(&dir).unwrap();
    assert!(matches!(
        client.call(Op::Open("/".into())),
        Ok(Answer::Opened(_))
    ));
    shown(&client, "ready", "Ready");
    let files =
        || ["app.contract", "app.forma", "app.json"].map(|f| std::fs::read(app.join(f)).unwrap());
    let record = |client: &Client| format!("{:?}", client.call(Op::Record(Range::Since(None))));
    let (before, recorded) = (files(), record(&client));
    let token = |host: &str| Op::EditHostToken {
        host: host.into(),
        name: "note.ink".into(),
        value: "#ff0000".into(),
        range: None,
    };
    let host_record = |host: &str, record: serde_json::Value| Op::Host {
        host: host.into(),
        record,
    };
    let set_token = serde_json::to_value(Record::SetToken {
        name: "note.ink".into(),
        value: "#ff0000".into(),
        range: None,
    })
    .unwrap();
    let set_style = serde_json::to_value(Record::SetStyle {
        test_id: "draft".into(),
        property: "color".into(),
        value: StyleChange::Set("red".to_owned()),
    })
    .unwrap();
    let style = |host: &str, expect: Option<&str>| Op::EditStyle {
        host: Some(host.into()),
        test_id: Some("draft".into()),
        property: "color".into(),
        value: StyleChange::Set("red".to_owned()),
        expect: expect.map(str::to_owned),
    };
    let undo = |host: &str| Op::UndoHost {
        host: host.into(),
        expect: None,
    };
    let edits = [
        token("web"),
        token("ios"),
        host_record("web", set_token.clone()),
        host_record("ios", set_token),
        host_record("web", set_style.clone()),
        host_record("ios", set_style),
        style("web", None),
        style("web", Some("1.abc")),
        style("ios", None),
        undo("web"),
        undo("ios"),
    ];
    let sentence =
        "an app with an origin collection does not reload in place yet; restart the session";
    let answered: Vec<_> = (edits.into_iter())
        .map(|edit| (format!("{edit:?}"), client.call(edit)))
        .filter(|(_, answer)| !matches!(answer, Err(r) if r.message == sentence))
        .collect();
    assert!(answered.is_empty(), "not refused by name: {answered:#?}");
    assert!(files() == before, "the app's files are as they were");
    assert_eq!(record(&client), recorded, "no turn was recorded");
    add(&client, "after the refusals");
    shows(&client, "after the refusals");
    client.call(Op::Close).expect("the session ends");
}
