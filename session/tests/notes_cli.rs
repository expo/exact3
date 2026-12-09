//! Acceptance B: the built `exact`, one process per operation as a person runs it, through
//! the notes slice: the list, Back cancelling a detail request, the cached list, a note, a
//! typed edit, a failed save and a successful one answered by hand, Back, an inspection, a
//! token set and restored across reopens, and a reopen of an earlier checkpoint. Each
//! envelope's verdict, checkpoint and result fields are checked, and each envelope against
//! its verb's schema. The token edit reads the colour a title presents with `exact style`,
//! and the walk ends with `exact close`.
//! The session's seeds run the same walk and are refused at a named step.
mod support;

use serde_json::json;
use std::path::Path;
use support::walk::{self, run, walk};
use support::{exact, Scratch, Seed};

/// A copy of the notes app whose session is closed when the copy is dropped.
fn copied(scratch: &Scratch) -> std::path::PathBuf {
    let app = scratch.0.join("app");
    support::copy_app(&app);
    app
}

fn close(app: &Path) {
    let _ = exact_session::close(&exact_session::default_dir(app).unwrap());
}

#[test]
fn notes_cli() {
    let scratch = Scratch::new("cli");
    let app = copied(&scratch);
    let dir = exact_session::default_dir(&app).unwrap();
    let walked = walk(&app, None).and_then(|()| walk::close(&app, &dir, &[]));
    close(&app);
    assert_eq!(walked, Ok(()));
}

/// The walk with the session in this process and `seed`'s carrier where `exact` looks.
fn seeded(name: &str, seed: Seed) -> Option<String> {
    let scratch = Scratch::new(name);
    let app = copied(&scratch);
    // Under the app's `.exact`, so the session acts for the app, as `exact open`'s does.
    let (real, served) = (app.join(".exact/real"), app.clone());
    let started = exact_session::start(&real, move || exact_session::core_engine(&served));
    assert!(matches!(started, Ok(exact_session::Started::New(_))));
    support::proxy(&exact_session::default_dir(&app).unwrap(), &real, seed);
    let walked = walk(&app, None).and_then(|()| walk::close(&app, &real, &[]));
    let _ = exact_session::close(&real);
    walked.err().map(|(step, _)| step)
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_a_style_read_answered_from_the_last_edit_sent() {
    let step = seeded("lastedit", Seed::AnswersLastEdit);
    let read = "reopen before the edit: the colour as it was";
    assert_eq!(step.as_deref(), Some(read));
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_a_close_that_answers_and_leaves_the_session_running() {
    let step = seeded("answers", Seed::AnswersClose);
    let gone = "close removes the session's socket and directory";
    assert_eq!(step.as_deref(), Some(gone));
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_a_reply_whose_checkpoint_names_the_wrong_turn() {
    assert_eq!(
        seeded("turn", Seed::NamesTheWrongTurn).as_deref(),
        Some("open /")
    );
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_a_reopen_that_replays_one_event_short() {
    assert_eq!(
        seeded("short", Seed::ReopensOneShort).as_deref(),
        Some("reopen after the edit: the edited app")
    );
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_an_answered_request_left_outstanding() {
    let step = seeded("kept", Seed::KeepsAnswered);
    assert_eq!(step.as_deref(), Some("nothing outstanding after Back"));
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_a_wait_that_reports_its_condition_held_when_it_did_not() {
    let step = seeded("false", Seed::WaitsFalsely);
    assert_eq!(step.as_deref(), Some("a wait that misses"));
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_a_back_that_does_not_report_the_cancelled_request() {
    let step = seeded("drops", Seed::DropsCancelled);
    assert_eq!(step.as_deref(), Some("Back cancels the detail request"));
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_an_open_of_the_cached_list_that_releases_a_request() {
    let step = seeded("cached", Seed::ReleasesOnOpen);
    assert_eq!(step.as_deref(), Some("open / : the cached list"));
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_a_token_edit_that_leaves_the_checkpoint_where_it_was() {
    let step = seeded("edit", Seed::EditKeepsCheckpoint);
    assert_eq!(step.as_deref(), Some("set the token: the checkpoint moves"));
}

#[test]
#[ignore = "hourly: full Notes CLI walk"]
fn seeded_a_reopen_that_replays_against_the_current_file() {
    let step = seeded("file", Seed::ReplaysCurrentFile);
    assert_eq!(
        step.as_deref(),
        Some("reopen before the edit: the app as it was")
    );
}

/// `exact type` posts its input and runs it in one request: a second client reading after
/// each of its replies, until the one that ran the turn, sees the title before the turn.
#[test]
fn a_read_by_another_client_does_not_run_an_input_posted_and_not_yet_run() {
    let scratch = Scratch::new("between");
    let app = copied(&scratch);
    let (real, served) = (scratch.0.join("real"), app.clone());
    let started = exact_session::start(&real, move || exact_session::core_engine(&served));
    assert!(matches!(started, Ok(exact_session::Started::New(_))));
    let mut direct = exact_session::client::Client::connect(&real).unwrap();
    direct.open("/notes/2").unwrap();
    let work = direct.take_work();
    let note = work
        .into_iter()
        .find(|w| w.url.ends_with("/notes/2"))
        .unwrap()
        .capability;
    let body = std::fs::read(app.join("data/note-2.json")).unwrap();
    let reply = exact_engine_api::Reply::Response {
        status: 200,
        headers: vec![],
        body,
    };
    use exact_engine_api::Engine;
    assert_eq!(
        direct.deliver(&note, reply),
        exact_engine_api::Verdict::Accepted
    );
    let memory = support::proxy(
        &exact_session::default_dir(&app).unwrap(),
        &real,
        Seed::ReadsTitle,
    );
    let typed = exact(&app, &["type", "title", "--text", "Ideas, sorted"]).unwrap();
    let read = memory.lock().unwrap().read.clone();
    let shown = run(&app, "show", &["show", "title"]).unwrap();
    let _ = exact_session::close(&real);
    assert_eq!(typed["verdict"], "pass", "{typed}");
    assert!(
        !read.is_empty() && read.iter().all(|t| t == &["Ideas"]),
        "{read:?}"
    );
    assert_eq!(shown["result"]["texts"], json!(["Ideas, sorted"]));
}
