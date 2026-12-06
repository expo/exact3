//! End-to-end tests for Contract vNext Slice 3 (`LLP 1217.000` D3/D4/D5, `LLP 1191` S4b):
//! `api` transport groups, inferred resource shapes, unordered clauses, scalar `empty(val)`,
//! closed mutation lifecycle (`latest`, `drop`, `on ok/failed/cancelled`, `cancel`, `is Ok|Pending|Failed|Idle|Cancelled`),
//! task enhancements (`immediate=true`, bounded dynamic `after(expr)`, inline & direct `send` bodies),
//! bounded child component ownership with mount-guard fencing, and child `key=` state reset.

use exact_kernel::{Kernel, PropId, PropValue, ViewId};
use exact_plan::Value;
use exact_runner::{Answer, DataError, DataSource, Outcome, Request, Response, Runner, Store};
use std::cell::Cell;

#[derive(Default)]
struct MockNet {
    async_save: bool,
    fail_save: Cell<bool>,
    save_calls: Vec<String>,
    resource_calls: Vec<String>,
}

impl DataSource for MockNet {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        let arg = args
            .first()
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if source == "loadGreeting" {
            self.resource_calls.push(arg.clone());
            return Ok(Value::str(&format!("hello:{arg}")));
        }
        Ok(Value::str("ok"))
    }

    fn answer(&mut self, _: &mut Store, source: &str, args: &[Value]) -> Result<Answer, DataError> {
        let arg = args
            .first()
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match source {
            "saveNote" => {
                self.save_calls.push(arg.clone());
                if self.async_save {
                    Ok(Answer::Later(Request::post_json(
                        "https://api.test/save",
                        &arg,
                    )))
                } else if self.fail_save.get() {
                    Err(DataError::Failed(
                        exact_runner::failure::FailureCode::Error,
                        "boom".into(),
                        "ERR".into(),
                    ))
                } else {
                    Ok(Answer::Now(Value::record(vec![Value::str(&format!(
                        "saved:{arg}"
                    ))])))
                }
            }
            "loadGreeting" => {
                self.resource_calls.push(arg.clone());
                Ok(Answer::Now(Value::str(&format!("hello:{arg}"))))
            }
            _ => Ok(Answer::Now(Value::str("ok"))),
        }
    }

    fn parse(
        &mut self,
        _: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        if source == "saveNote" {
            if self.fail_save.get() {
                return Err(DataError::Failed(
                    exact_runner::failure::FailureCode::Error,
                    "server boom".into(),
                    "500".into(),
                ));
            }
            let arg = args.first().and_then(Value::as_str).unwrap_or("");
            if let Outcome::Response(r) = outcome {
                let body = String::from_utf8_lossy(&r.body);
                return Ok(Answer::Now(Value::record(vec![Value::str(&format!(
                    "{body}:{arg}"
                ))])));
            }
        }
        Err(DataError::Unavailable("unexpected".into()))
    }
}

fn reply(body: &str) -> Outcome {
    Outcome::Response(Response {
        status: 200,
        body: body.as_bytes().to_vec(),
        headers: Vec::new(),
    })
}

fn find_view<D: DataSource>(r: &Runner<D>, target: &str) -> Option<ViewId> {
    fn walk<D: DataSource>(r: &Runner<D>, view: ViewId, target: &str) -> Option<ViewId> {
        let node = r.kernel().node(view)?;
        if let Some(PropValue::Str(s)) = node.props.get(PropId::TestId) {
            if s.as_str() == target {
                return Some(view);
            }
        }
        for child in node.children() {
            if let Some(found) = walk(r, child, target) {
                return Some(found);
            }
        }
        None
    }
    r.roots().into_iter().find_map(|root| walk(r, root, target))
}

fn text_by_id<D: DataSource>(r: &Runner<D>, id: &str) -> String {
    let view = find_view(r, id).unwrap_or_else(|| panic!("missing testId `{id}`"));
    let node = r.kernel().node(view).unwrap();
    match node.props.get(PropId::Text) {
        Some(PropValue::Str(s)) => s.to_string(),
        _ => String::new(),
    }
}

#[test]
fn api_group_inferred_resource_unordered_clauses_and_scalar_empty_compile() {
    let src = r#"shape Note
  id: string
  title: string

api NotesApi
  url "https://api.example.com/v1"
  header "Accept" "application/json"
  source listNotes() as shape Note[]
    get "/notes"
  source fetchTitle(id: string) as shape string
    get "/notes/{id}/title"
  source createNote(title: string) as shape Note
    post "/notes"
    body json

component App
  state ready = true
  resource notes = listNotes() else empty() when ready
  resource title = fetchTitle("n1") else empty("Untitled")
  mutation create as shape Note refreshes notes latest
  action addNote
    send create = createNote("hi")
  view
    column
      text(title, testId="title")
      text(`${notes.length}`, testId="count")
"#;
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    assert!(
        plan.timers.is_empty(),
        "on ok/failed/cancelled must use native hooks with zero synthetic timers"
    );
    // Verify `api` inherited base URL + verb shorthands onto `plan.fetches`.
    assert_eq!(plan.fetches.len(), 3);
    let urls: Vec<&str> = plan.fetches.iter().map(|f| plan.str(f.url)).collect();
    assert_eq!(
        urls,
        [
            "https://api.example.com/v1/notes",
            "https://api.example.com/v1/notes/{id}/title",
            "https://api.example.com/v1/notes",
        ]
    );
}

#[test]
fn closed_mutation_lifecycle_drop_cancel_fencing_and_is_predicates() {
    let src = r#"shape Saved
  label: string

component App
  budget(timers=0)
  state log = "init"
  state fails = 0
  state cancels = 0
  mutation save as shape Saved drop
    on ok(v)
      log = v.label
    on failed(e)
      fails = fails + 1
      log = `err:${e.message}`
    on cancelled
      cancels = cancels + 1
      log = "cancelled"
  action go(name: string)
    send save = saveNote(name)
  action abort
    cancel save
  derive stateLabel = save is Pending ? "pending" : (save is Failed ? "failed" : (save is Ok ? "ok" : "idle"))
  view
    column
      text(log, testId="log")
      text(stateLabel, testId="state")
      text(`${fails}:${cancels}`, testId="counts")
"#;
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    assert!(
        plan.timers.is_empty(),
        "on ok/failed/cancelled must use native hooks with zero synthetic timers"
    );
    let mut r = Runner::boot(
        plan,
        MockNet {
            async_save: true,
            ..Default::default()
        },
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();

    // Initially Idle.
    assert_eq!(text_by_id(&r, "state"), "idle");
    assert_eq!(text_by_id(&r, "log"), "init");

    // First send goes in flight -> Pending.
    r.act("go", vec![Value::str("first")]).unwrap();
    assert_eq!(text_by_id(&r, "state"), "pending");
    let reqs1 = r.take_requests();
    assert_eq!(reqs1.len(), 1);

    // Second send while pending is DROPPED (`drop` mode).
    r.act("go", vec![Value::str("second")]).unwrap();
    assert!(
        r.take_requests().is_empty(),
        "`drop` must ignore overlapping send"
    );

    // Cancel in-flight mutation -> fires `on cancelled`, clears Pending.
    r.act("abort", vec![]).unwrap();
    r.advance(5.0).unwrap();
    assert_eq!(text_by_id(&r, "state"), "idle");
    assert_eq!(text_by_id(&r, "log"), "cancelled");
    assert_eq!(text_by_id(&r, "counts"), "0:1");

    // Late reply for the cancelled ticket MUST be fenced out (ignored)!
    let _ = r.fulfill(reqs1[0].ticket, reply("late"));
    r.advance(10.0).unwrap();
    assert_eq!(text_by_id(&r, "log"), "cancelled");

    // Next send succeeds -> fires `on ok(v)` and becomes `Ok`.
    r.act("go", vec![Value::str("good")]).unwrap();
    let reqs2 = r.take_requests();
    assert_eq!(reqs2.len(), 1);
    r.fulfill(reqs2[0].ticket, reply("ok")).unwrap();
    r.advance(20.0).unwrap();
    assert_eq!(text_by_id(&r, "state"), "ok");
    assert_eq!(text_by_id(&r, "log"), "ok:good");

    // Next send fails -> fires `on failed(e)` and becomes `Failed`.
    r.data().fail_save.set(true);
    r.act("go", vec![Value::str("bad")]).unwrap();
    let reqs3 = r.take_requests();
    assert_eq!(reqs3.len(), 1);
    let _ = r.fulfill(reqs3[0].ticket, reply("ignored"));
    r.advance(30.0).unwrap();
    assert_eq!(text_by_id(&r, "state"), "failed");
    assert_eq!(text_by_id(&r, "log"), "err:server boom");
    assert_eq!(text_by_id(&r, "counts"), "1:1");
}

#[test]
fn task_immediate_inline_body_direct_send_and_bounded_dynamic_after() {
    let src = r#"shape Saved
  label: string

component App
  state ticks = 0
  state attempt = 0
  state retries = 0
  state synced = "no"
  state online = false
  mutation syncMut as shape Saved
    on ok(v)
      synced = v.label
  task poll mount
    every(1000, immediate=true)
      ticks = ticks + 1
  task backoff when attempt > 0 key=attempt
    after(attempt == 1 ? 100 : 300)
      retries = retries + 1
  task autoSync when online
    send syncMut = saveNote("auto")
  action setAttempt(n: number)
    attempt = n
  action goOnline
    online = true
  view
    column
      text(`${ticks}`, testId="ticks")
      text(`${retries}`, testId="retries")
      text(synced, testId="synced")
"#;
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    let mut r = Runner::boot(
        plan,
        MockNet::default(),
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();

    // `every(1000, immediate=true)` fires immediately (at 1ms) before the first 1000ms interval.
    r.advance(10.0).unwrap();
    assert_eq!(text_by_id(&r, "ticks"), "1");
    r.advance(1010.0).unwrap();
    assert_eq!(text_by_id(&r, "ticks"), "2");

    // Bounded dynamic `after(attempt == 1 ? 100 : 300)` (Runner::advance takes absolute ms).
    r.act("setAttempt", vec![Value::Number(1.0)]).unwrap();
    r.advance(1060.0).unwrap();
    assert_eq!(text_by_id(&r, "retries"), "0");
    r.advance(1120.0).unwrap();
    assert_eq!(text_by_id(&r, "retries"), "1");

    r.act("setAttempt", vec![Value::Number(2.0)]).unwrap();
    r.advance(1270.0).unwrap();
    assert_eq!(text_by_id(&r, "retries"), "1");
    r.advance(1450.0).unwrap();
    assert_eq!(text_by_id(&r, "retries"), "2");

    // Direct `send` inside `task autoSync when online`.
    r.act("goOnline", vec![]).unwrap();
    r.advance(1460.0).unwrap();
    assert_eq!(text_by_id(&r, "synced"), "saved:auto");
}

#[test]
fn bounded_child_ownership_mount_fencing_and_key_reset() {
    let src = r#"shape Saved
  label: string

component App
  state open = true
  state group = "a"
  state noteId = "n1"
  action close
    open = false
  action switchGroup
    group = "b"
  view
    column
      if open
        Editor(id=noteId)
      Counter(key=group)

component Editor(id: string)
  state status = "ready"
  state draft = "" persist
  resource greeting = loadGreeting(id) as shape string else empty("...")
  mutation save as shape Saved
    on ok(v)
      status = v.label
  action triggerSave
    send save = saveNote(id)
  view
    column
      text(greeting, testId="greeting")
      text(status, testId="editor-status")
      button(press=triggerSave, testId="save-btn")
        text("Save")

component Counter
  state count = 0
  action inc
    count = count + 1
  view
    column
      text(`${count}`, testId="counter")
      button(press=inc, testId="inc-btn")
        text("+")
"#;
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    let mut r = Runner::boot(
        plan,
        MockNet {
            async_save: true,
            ..Default::default()
        },
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();

    // Bounded child's resource answered while mounted.
    assert_eq!(text_by_id(&r, "greeting"), "hello:n1");
    assert_eq!(text_by_id(&r, "editor-status"), "ready");

    // Trigger save in mounted child -> request goes in flight.
    let save_btn = find_view(&r, "save-btn").unwrap();
    r.dispatch(save_btn, exact_runner::Event::Press).unwrap();
    let reqs = r.take_requests();
    assert_eq!(reqs.len(), 1);

    // Unmount child (`open = false`) BEFORE reply lands!
    r.act("close", vec![]).unwrap();
    r.advance(10.0).unwrap();
    assert!(find_view(&r, "editor-status").is_none());

    // Late reply arrives after unmount -> fenced out cleanly without error!
    let _ = r.fulfill(reqs[0].ticket, reply("late-after-unmount"));
    r.advance(20.0).unwrap();

    // `key=` reset on `Counter(key=group)`: increment to 2, then switch `group` -> resets to 0!
    let inc_btn = find_view(&r, "inc-btn").unwrap();
    r.dispatch(inc_btn, exact_runner::Event::Press).unwrap();
    r.dispatch(inc_btn, exact_runner::Event::Press).unwrap();
    assert_eq!(text_by_id(&r, "counter"), "2");

    r.act("switchGroup", vec![]).unwrap();
    assert_eq!(text_by_id(&r, "counter"), "0");
}

#[test]
fn loop_placed_child_effects_and_persist_remain_refused() {
    let with_res = r#"component App
  state ids = ["a", "b"]
  view
    for id in ids key=id
      Row()
component Row
  resource r = loadGreeting("x") as shape string else empty("")
  view
    text(r)
"#;
    let err = contract::compile(with_res).unwrap_err();
    assert_eq!(err.id, "type-child-resource", "{err}");

    let with_persist = r#"component App
  state ids = ["a", "b"]
  view
    for id in ids key=id
      Row()
component Row
  state s = "" persist
  view
    text(s)
"#;
    let err = contract::compile(with_persist).unwrap_err();
    assert_eq!(err.id, "type-persist-child", "{err}");
}
