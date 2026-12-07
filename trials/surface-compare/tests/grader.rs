//! The grader's own checks, each seen to fail: a call failure arrives as
//! the kind the test declared; an armed fault that matches no call, a run
//! that never settles, a refusal while landing, an answer the program's
//! source cannot take and a wrong accessible label each fail the test that
//! holds them, by name.

use serde_json::json;
use surface_compare::compile::compile_contract;
use surface_compare::grade::{self, Failure, Outcome, Task};

const APP: &str = r#"shape Note
  id: string
  text: string

component App
  resource notes = loadNotes() as shape Note[]
  mutation added as shape Note refreshes notes then landed
  state sent = 0
  derive why = match failure(notes) { case some(f) => `${f.code}: ${f.message}`, case none => "ok" }
  action add
    send added = addNote("x")
  action landed
    sent = sent + 1
  view
    column
      text why testId="why"
      text `${sent}` testId="sent"
      button "Add" press=add aria-label="Add a note" testId="add"
"#;

fn task(accept: &str, answers: serde_json::Value, effects: serde_json::Value) -> Task {
    Task { id: "grader".into(), accept: accept.into(), answers, effects }
}

fn answers() -> serde_json::Value {
    json!([
        {"source": "loadNotes", "args": [], "reply": [{"id": "1", "text": "a"}]},
        {"source": "addNote", "args": ["x"], "reply": {"id": "2", "text": "x"}}
    ])
}

fn run(app: &str, t: &Task) -> Outcome {
    let plan = compile_contract(app).unwrap_or_else(|e| panic!("{e:#?}"));
    grade::run(&plan, t).unwrap_or_else(|e| panic!("the task data is refused: {e}"))
}

fn reasons(failures: &[Failure]) -> Vec<String> {
    failures.iter().map(|f| format!("{}: {}", f.test, f.reason)).collect()
}

/// Each declared kind reaches the program as the failure Contract's test
/// driver lands for it, its message naming that kind: never a network
/// failure, and never one kind for another.
#[test]
fn a_call_failure_arrives_as_the_declared_kind() {
    for (word, kind) in [
        ("unavailable", "Unavailable"),
        ("bad-arguments", "BadArguments"),
        ("unknown-source", "UnknownSource"),
    ] {
        let want = format!("error: loadNotes: the verification world returned {kind}");
        let accept = format!(
            "test \"t\"\n  fail call \"loadNotes\" as {word} times 1\n  expect text \"why\" == \"{want}\"\n"
        );
        let calls = json!([format!("loadNotes() failed as {word}")]);
        let out = run(APP, &task(&accept, answers(), json!({"t": {"calls": calls}})));
        assert_eq!(reasons(&out.failures), Vec::<String>::new(), "{word}");
    }
    // The seed: a test expecting a network failure for `unavailable` fails.
    let accept = "test \"t\"\n  fail call \"loadNotes\" as unavailable times 1\n  expect text \"why\" == \"offline: loadNotes is offline\"\n";
    let calls = json!(["loadNotes() failed as unavailable"]);
    let out = run(APP, &task(accept, answers(), json!({"t": {"calls": calls}})));
    assert!(reasons(&out.failures).iter().any(|r| r.contains("`why` shows")), "{out:#?}");
}

/// A fault armed for a source the test never calls fails the test, at
/// the line that armed it.
#[test]
fn an_armed_fault_that_never_fires_fails_the_test() {
    let accept = "test \"t\"\n  fail call \"addNote\" as unavailable times 1\n  expect text \"why\" == \"ok\"\n";
    let out = run(APP, &task(accept, answers(), json!({"t": {"calls": ["loadNotes()"]}})));
    assert_eq!(
        reasons(&out.failures),
        ["t: `fail call \"addNote\" as unavailable times 1` matched no call: the program never asked `addNote`"]
    );
    assert_eq!(out.failures[0].line, 2);
    // The same fault, fired, passes.
    let fired = "test \"t\"\n  fail call \"addNote\" as unavailable times 1\n  tap \"add\"\n";
    let calls = json!(["loadNotes()", "addNote(\"x\") failed as unavailable", "loadNotes()"]);
    let out = run(APP, &task(fired, answers(), json!({"t": {"calls": calls}})));
    assert_eq!(reasons(&out.failures), Vec::<String>::new());
}

/// Two mutations whose `then`s send each other are refused while they
/// land; the grader fails the test with that refusal rather than reading a
/// configuration that never settled.
#[test]
fn a_refusal_while_landing_fails_the_test() {
    let looping = APP
        .replace("then landed\n", "then landed\n  mutation echo as shape Note then again\n")
        .replace("    sent = sent + 1\n", "    sent = sent + 1\n    send echo = addNote(\"x\")\n  action again\n    send added = addNote(\"x\")\n");
    assert_ne!(looping, APP);
    let accept = "test \"t\"\n  tap \"add\"\n";
    let out = run(&looping, &task(accept, answers(), json!({"t": {}})));
    assert_eq!(
        reasons(&out.failures),
        ["t: landing what was sent was refused: TimerFireLimit { limit: 4096 }"]
    );
    assert!(out.trace.iter().any(|l| l.starts_with("unsettled ")));
    let out = run(APP, &task(accept, answers(), json!({"t": {}})));
    assert_eq!(reasons(&out.failures), Vec::<String>::new());
}

/// A step whose landing needs more rounds than it is allowed fails the
/// test: a send lands in one round and is seen settled in the next, so one
/// round is too few, and the grader's limit is enough.
#[test]
fn a_run_still_landing_at_its_limit_fails_the_test() {
    let plan = compile_contract(APP).unwrap();
    let accept = "test \"t\"\n  tap \"add\"\n  expect text \"sent\" == \"1\"\n";
    let t = task(accept, answers(), json!({"t": {}}));
    let out = grade::run_within(&plan, &t, 1).unwrap();
    assert_eq!(reasons(&out.failures), ["t: the app was still landing work after 1 rounds"]);
    let out = grade::run_within(&plan, &t, grade::DRAIN).unwrap();
    assert_eq!(reasons(&out.failures), Vec::<String>::new());
}

/// An answer that does not fit the program's reply type fails the test by
/// name, and landing it is not passed over.
#[test]
fn an_answer_the_program_cannot_take_fails_the_test() {
    let misfit = json!([
        {"source": "loadNotes", "args": [], "reply": [{"id": "1", "text": "a"}]},
        {"source": "addNote", "args": ["x"], "reply": {"id": 2, "text": "x"}}
    ]);
    let accept = "test \"t\"\n  tap \"add\"\n";
    let out = run(APP, &task(accept, misfit, json!({"t": {}})));
    let found = reasons(&out.failures);
    assert!(
        found.iter().any(|r| r.contains("the server's answer to addNote(\"x\") does not fit")),
        "{found:#?}"
    );
}

/// A candidate whose source takes other arguments than the answers give is
/// the candidate's failure, not a refusal of the task's data.
#[test]
fn a_source_of_another_arity_is_the_programs_failure() {
    let wide = APP.replace("loadNotes()", "loadNotes(\"all\")");
    let accept = "test \"t\"\n  expect text \"why\" == \"ok\"\n";
    let plan = compile_contract(&wide).unwrap();
    let out = grade::run(&plan, &task(accept, answers(), json!({"t": {}}))).unwrap();
    let found = reasons(&out.failures);
    assert!(
        found.iter().any(|r| r.contains(
            "the program's source `loadNotes` takes 1 arguments; the server's answer gives 0"
        )),
        "{found:#?}"
    );
    // Malformed task data is still the task's: an answer without a source.
    let bad = task(accept, json!([{"args": []}]), json!({"t": {}}));
    assert!(grade::run(&plan, &bad).is_err());
}

/// A required accessible label: the right one passes; a wrong one and a
/// missing one each fail by the control's name; a control never shown
/// fails too.
#[test]
fn accessible_labels_are_checked_by_name() {
    let accept = "test \"t\"\n  expect text \"add\" == \"Add\"\n";
    let effects = |label: &str| json!({"t": {"labels": {"add": label}}});
    let out = run(APP, &task(accept, answers(), effects("Add a note")));
    assert_eq!(reasons(&out.failures), Vec::<String>::new());
    let wrong = APP.replace("aria-label=\"Add a note\"", "aria-label=\"Wrong\"");
    let out = run(&wrong, &task(accept, answers(), effects("Add a note")));
    assert_eq!(
        reasons(&out.failures),
        ["t: `add`'s accessible label is \"Wrong\", not \"Add a note\""]
    );
    let missing = APP.replace(" aria-label=\"Add a note\"", "");
    let out = run(&missing, &task(accept, answers(), effects("Add a note")));
    assert_eq!(
        reasons(&out.failures),
        ["t: `add` has no accessible label; expected \"Add a note\""]
    );
    let gone = APP.replace("testId=\"add\"", "testId=\"plus\"");
    let accept = "test \"t\"\n  expect text \"why\" == \"ok\"\n";
    let out = run(&gone, &task(accept, answers(), effects("Add a note")));
    assert_eq!(
        reasons(&out.failures),
        ["t: `add` is never shown, so its accessible label \"Add a note\" is not there"]
    );
}

/// A location whose cold open never settles fails the test that ends
/// there, by name, though the live run settled: the live run stops the
/// sending before it goes to `/loop`, and a cold open there starts two
/// mutations that send each other.
#[test]
fn a_cold_open_that_never_settles_fails_the_test() {
    let app = r#"shape Note
  id: string
  text: string

routes nav
  home "/"
  spin "/loop"

component App
  derive screen = top(nav)
  state stopped = false
  mutation added as shape Note then again
  mutation echo as shape Note then go
  action stop
    stopped = true
  action open
    nav = push(nav, path("spin"))
  action go
    send added = addNote("x")
  action again
    send echo = addNote("x")
  task spin when screen.name == "spin" && !stopped key=screen.name
    change(go)
  view
    column
      text screen.name testId="screen"
      button "Stop" press=stop testId="stop"
      button "Open" press=open testId="open"
"#;
    let accept =
        "test \"t\"\n  tap \"stop\"\n  tap \"open\"\n  expect text \"screen\" == \"spin\"\n";
    let cold = json!({"t": {"url": "/loop", "cold": ["screen"]}});
    let out = run(app, &task(accept, answers(), cold));
    assert_eq!(
        reasons(&out.failures),
        ["t: opening /loop cold: landing what was sent was refused: TimerFireLimit { limit: 4096 }"]
    );
    // The same run without the `cold` expectation passes.
    let out = run(app, &task(accept, answers(), json!({"t": {"url": "/loop"}})));
    assert_eq!(reasons(&out.failures), Vec::<String>::new());
}
