//! Notebook (`apps/notes/fixtures/local`) through the development session, on the store the session
//! opens: two notes added are listed after the session is stopped without its close (its
//! process killed once the screen says both are saved) and after an orderly close, in a
//! session started again on the same data directory; a note opened from its row is saved
//! under a new title, which the next session lists.
//!
//! The seed is the app with its add replaced by a put under one fixed key, so the second
//! note replaces the first: each leg refuses it, naming the note it lost.
mod support;

use exact_engine_api::{Answered, Event, Node, Question, Verdict};
use exact_session::api::{Answer, Op, Until, Why};
use exact_session::client::Client;
use exact_session::Started;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use support::Scratch;

/// A bound that only ends a hung test.
const BOUND: Duration = Duration::from_secs(120);

/// The killed leg's settings, set by its parent: the app, the data and session directories.
const LEG: &str = "EXACT_NOTEBOOK_KILLED_LEG";

/// What the killed leg prints once the screen says both notes are saved.
const SAVED: &str = "notebook: both notes saved";

const ADD: &str = "    write added = notes.add(Note(title=draft, updatedAt=(wall.epochAtZero + performanceNow())))\n";

/// The seed's add: a put under one key, so each note replaces the last.
const ONE_KEY: &str = "    write added = notes.put(Note(id=\"one\", title=draft, updatedAt=(wall.epochAtZero + performanceNow())))\n";
const SAVE: &str = "    write saved = notes.put(Note(id=opened, title=title, updatedAt=(wall.epochAtZero + performanceNow())))\n";

fn notebook() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/fixtures/local")
}

/// A copy of the app at `<scratch>/app`, its add replaced by the seed's when `seeded`.
fn copied(scratch: &Scratch, seeded: bool) -> PathBuf {
    let app = scratch.0.join("app");
    exact_session::copy_app(&notebook(), &app).unwrap();
    if seeded {
        let path = app.join("app.contract");
        let source = std::fs::read_to_string(&path).unwrap();
        assert_eq!(source.matches(ADD).count(), 1, "the add's write, once");
        std::fs::write(path, source.replace(ADD, ONE_KEY)).unwrap();
    }
    app
}

/// Start the session for `app` in `dir`, its collection kept under `data`, opened and
/// showing its add button: the collection's first window is presented.
fn start(dir: &Path, app: &Path, data: &Path) -> Result<Client, String> {
    let hosts = exact_session::Hosts::default();
    let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
    let data = Some(data.to_path_buf());
    let client = match exact_session::start_app_with_data(dir, app, hosts, unused, data)? {
        Started::New(_) => Client::connect(dir).map_err(|e| e.to_string())?,
        Started::Attached => return Err(format!("a session already answers at {}", dir.display())),
    };
    match client.call(Op::Open("/".into())) {
        Ok(Answer::Opened(_)) => {}
        other => return Err(format!("open: {other:?}")),
    }
    shown(&client, "add", "Add note")?;
    Ok(client)
}

/// Wait until the node with `test_id` shows `text`.
fn shown(client: &Client, test_id: &str, text: &str) -> Result<(), String> {
    let wait = Op::Wait {
        until: Until::Shows {
            test_id: test_id.into(),
            text: text.into(),
        },
        within_ms: BOUND.as_millis() as u64,
        host: None,
    };
    match client.call(wait) {
        Ok(Answer::Held(_)) => Ok(()),
        other => Err(format!("{test_id} shows {text:?}: {other:?}")),
    }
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

fn input(client: &Client, event: Event) {
    let verdict = client.call(Op::Input(event));
    assert!(
        matches!(verdict, Ok(Answer::Verdict(Verdict::Accepted))),
        "{verdict:?}"
    );
}

/// Type `text` into the field `field` and press `button`, as a host does.
fn typed_then_pressed(client: &Client, field: &str, text: &str, button: &str) {
    let text = Event::Text {
        node: node(client, field),
        text: text.into(),
    };
    input(client, text);
    pressed(client, button);
}

/// Press `button`, as a host does.
fn pressed(client: &Client, button: &str) {
    let press = Event::Press {
        node: node(client, button),
    };
    input(client, press);
}

/// The screen's texts.
fn screen(client: &Client) -> Vec<String> {
    match client.call(Op::Screen) {
        Ok(Answer::Screen(Ok(screen))) => screen,
        other => panic!("the screen: {other:?}"),
    }
}

/// Wait until the screen shows no write in flight, `pending` naming its status text; a
/// refused write's status is the error.
fn settled(client: &Client, pending: &str) -> Result<(), String> {
    let began = Instant::now();
    loop {
        let screen = screen(client);
        if let Some(refused) = screen.iter().find(|t| t.starts_with("The note couldn't")) {
            return Err(refused.clone());
        }
        if !screen.iter().any(|t| t == pending) {
            return Ok(());
        }
        if began.elapsed() > BOUND {
            return Err(format!("still {pending:?} after {BOUND:?}: {screen:?}"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The titles the list shows, in its order.
fn listed(client: &Client) -> Vec<String> {
    let node = node(client, "notes");
    match client.call(Op::Sync(Question::Text { node })) {
        Ok(Answer::Answered(Answered::Texts(texts))) => texts,
        other => panic!("the list's texts: {other:?}"),
    }
}

/// Add "first" and "second" and wait until the screen says both are saved; the titles
/// listed then.
fn added(client: &Client) -> Result<Vec<String>, String> {
    for title in ["first", "second"] {
        add(client, title)?;
    }
    Ok(listed(client))
}

fn add(client: &Client, title: &str) -> Result<(), String> {
    typed_then_pressed(client, "draft", title, "add");
    settled(client, "Adding…")
}

/// Start a session again on `data` and read its list; then close it.
fn listed_again(scratch: &Scratch, app: &Path, data: &Path) -> Result<Vec<String>, String> {
    let again = start(&scratch.0.join("again"), app, data)?;
    let titles = listed(&again);
    again.call(Op::Close).map_err(|e| format!("{e:?}"))?;
    Ok(titles)
}

/// Both notes, in the session that added them and in the one started after it.
fn both(during: Vec<String>, after: Vec<String>) -> Result<(), String> {
    let want = ["second", "first"];
    if during != want {
        return Err(format!("the session lists {during:?}, not both notes"));
    }
    if after != want {
        return Err(format!("the next session lists {after:?}, not both notes"));
    }
    Ok(())
}

/// The first launch, in a child process the parent kills once it prints [`SAVED`]: the
/// session's end never runs.
#[test]
#[ignore = "the first launch of the killed leg, run by its parent"]
fn killed_leg() {
    let settings =
        std::env::var(LEG).expect("run by `notes_survive_a_session_stopped_without_close`");
    let [app, data, dir]: [&str; 3] = settings.split('\n').collect::<Vec<_>>().try_into().unwrap();
    let client = start(Path::new(dir), Path::new(app), Path::new(data)).unwrap();
    let titles = added(&client).unwrap();
    println!("{SAVED}: {}", titles.join(","));
    loop {
        std::thread::park();
    }
}

/// Add two notes in a child process, kill it once its screen says both are saved, and
/// list what a session started again on the same data shows.
fn stopped_without_close(seeded: bool) -> Result<(), String> {
    let scratch = Scratch::new(&format!("notebook-kill-{}", u8::from(seeded)));
    let app = copied(&scratch, seeded);
    let data = scratch.0.join("data");
    let first = scratch.0.join("first");
    let settings = format!("{}\n{}\n{}", app.display(), data.display(), first.display());
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "killed_leg", "--ignored", "--nocapture"])
        .env(LEG, settings)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let (tell, lines) = mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = tell.send(line);
        }
    });
    let saved = loop {
        match lines.recv_timeout(BOUND) {
            Ok(line) if line.starts_with(SAVED) => break Ok(line),
            Ok(_) => {}
            Err(e) => break Err(format!("the first launch said nothing saved: {e:?}")),
        }
    };
    child.kill().unwrap();
    child.wait().unwrap();
    let saved = saved?;
    let during = (saved[SAVED.len()..].trim_start_matches(": ").split(','))
        .map(str::to_owned)
        .collect();
    both(during, listed_again(&scratch, &app, &data)?)
}

/// Add two notes, close the session in order, and list what the next session shows.
fn closed_in_order(seeded: bool) -> Result<(), String> {
    let scratch = Scratch::new(&format!("notebook-close-{}", u8::from(seeded)));
    let app = copied(&scratch, seeded);
    let data = scratch.0.join("data");
    let first = start(&scratch.0.join("first"), &app, &data)?;
    let during = added(&first)?;
    match first.call(Op::Close) {
        Ok(Answer::Closed(_)) => {}
        other => return Err(format!("the close: {other:?}")),
    }
    both(during, listed_again(&scratch, &app, &data)?)
}

#[test]
fn notes_survive_a_session_stopped_without_close() {
    assert_eq!(stopped_without_close(false), Ok(()));
}

#[test]
fn notes_survive_an_orderly_close() {
    assert_eq!(closed_in_order(false), Ok(()));
}

/// The seed: one key for every add. Each leg refuses it, naming the note it lost.
#[test]
fn an_add_that_replaces_the_last_note_is_refused() {
    let refused = "the session lists [\"second\"], not both notes";
    assert_eq!(stopped_without_close(true), Err(refused.into()));
    assert_eq!(closed_in_order(true), Err(refused.into()));
}

fn row_identity(client: &Client, title: &str) -> (u64, String, Node) {
    let answer = client.call(Op::Why(format!("open-{title}")));
    if let Ok(Answer::Why(Ok(why))) = answer {
        if let Why::Node(row) = *why {
            let key: String = serde_json::from_str(&row.mount.keys[0]).unwrap();
            let id = format!("row-{key}");
            return (row.mount.site, id.clone(), node(client, &id));
        }
    }
    panic!("the displayed note {title:?} has no row identity");
}

fn displayed_ids(client: &Client, button_site: u64) -> Vec<String> {
    let answer = client.call(Op::Mounted(vec![button_site]));
    let Ok(Answer::Mounted(rows)) = answer else {
        panic!("the note buttons were not mounted: {answer:?}");
    };
    rows.into_iter()
        .map(|row| {
            let key: String = serde_json::from_str(&row.keys.unwrap()[0]).unwrap();
            format!("row-{key}")
        })
        .collect()
}

fn edited_last(wrong_key: bool) -> Result<(), String> {
    let scratch = Scratch::new(&format!("notebook-edit-{}", u8::from(wrong_key)));
    let app = copied(&scratch, false);
    if wrong_key {
        let path = app.join("app.contract");
        let source = std::fs::read_to_string(&path).unwrap();
        assert_eq!(source.matches(SAVE).count(), 1, "the save's write, once");
        let seeded = SAVE.replace("id=opened", "id=\"another-note\"");
        std::fs::write(path, source.replacen(SAVE, &seeded, 1)).unwrap();
    }
    let data = scratch.0.join("data");
    let first = start(&scratch.0.join("first"), &app, &data).unwrap();
    let mut ids = Vec::new();
    let mut identities = Vec::new();
    let mut site = 0;
    for title in ["first", "second", "third"] {
        add(&first, title)?;
        let (button_site, id, identity) = row_identity(&first, title);
        site = button_site;
        ids.insert(0, id.clone());
        identities.push((id, identity));
        assert_eq!(
            displayed_ids(&first, site),
            ids,
            "add {title} must put its ID first"
        );
    }
    assert_eq!(listed(&first), ["third", "second", "first"]);
    pressed(&first, "open-first");
    shown(&first, "title", "first")?;
    typed_then_pressed(&first, "title", "edited", "save");
    settled(&first, "Saving…")?;
    let titles = listed(&first);
    if titles != ["edited", "third", "second"] {
        return Err(format!(
            "editing the last note lists {titles:?}; expected edited first"
        ));
    }
    ids.rotate_right(1);
    assert_eq!(displayed_ids(&first, site), ids);
    for (id, identity) in &identities {
        assert_eq!(
            node(&first, id),
            *identity,
            "the existing row {id} was rebuilt"
        );
    }
    pressed(&first, "done");
    shown(&first, "add", "Add note")?;
    assert!(matches!(first.call(Op::Close), Ok(Answer::Closed(_))));
    let again = start(&scratch.0.join("again"), &app, &data)?;
    assert_eq!(displayed_ids(&again, site), ids);
    assert_eq!(listed(&again), ["edited", "third", "second"]);
    pressed(&again, "open-second");
    shown(&again, "title", "second")?;
    typed_then_pressed(&again, "title", "edited after relaunch", "save");
    settled(&again, "Saving…")?;
    ids.rotate_right(1);
    assert_eq!(
        displayed_ids(&again, site),
        ids,
        "a cold launch has a fresh timestamp"
    );
    assert_eq!(listed(&again), ["edited after relaunch", "edited", "third"]);
    assert!(matches!(again.call(Op::Close), Ok(Answer::Closed(_))));
    Ok(())
}

#[test]
fn the_last_note_moves_to_the_front_in_place_and_after_a_cold_open() {
    edited_last(false).unwrap();
}

#[test]
fn a_save_that_creates_another_note_is_refused() {
    let refused = edited_last(true).unwrap_err();
    assert_eq!(
        refused,
        "editing the last note lists [\"edited\", \"third\", \"second\", \"first\"]; expected edited first"
    );
    eprintln!("Seed refused: {refused}");
}

#[test]
fn development_keeps_the_seek_clock_while_notebook_writes_advance() {
    let scratch = Scratch::new("notebook-seek-clock");
    let app = copied(&scratch, false);
    let path = app.join("app.contract");
    let mut source = std::fs::read_to_string(&path).unwrap();
    for (from, to) in [
        (
            "  action add:\n",
            "  state reading = -1\n  action add:\n    reading = performanceNow()\n",
        ),
        (
            "    column gap=8:\n",
            "    column gap=8:\n      text `${reading}/${wall.epochAtZero}` testId=\"clock\"\n",
        ),
    ] {
        assert_eq!(source.matches(from).count(), 1);
        source = source.replacen(from, to, 1);
    }
    std::fs::write(path, source).unwrap();
    let client = start(&scratch.0.join("dev"), &app, &scratch.0.join("data")).unwrap();
    for title in ["first", "second"] {
        add(&client, title).unwrap();
        assert!(screen(&client).contains(&"0/0".into()));
    }
    assert_eq!(listed(&client), ["second", "first"]);
    input(&client, Event::Clock { by_ms: Some(32.) });
    add(&client, "third").unwrap();
    assert!(screen(&client).contains(&"32/0".into()));
    assert_eq!(listed(&client), ["third", "second", "first"]);
    assert!(matches!(client.call(Op::Close), Ok(Answer::Closed(_))));
}
