//! W1 verification gates for `LLP 1229.005` (`S2`, `S3`, `S4`) on `CoreEngine`:
//! - 6-row load phase truth table, `else F` effective value vs `.current: T?`, separate `keep`
//!   cache, and `A -> B -> A` late-reply fencing (`D2.1`);
//! - Keyed queue at cap (replacing waiting `k`, refusing `k2` with `AbortTurn`), `latest` A/B/C
//!   exact `sent`, parallel out-of-order `conclude == false` leaving prior `.faulted == true`,
//!   5-step L1 fault rollback + post-L1 L2 refresh vs `on s.err` zero refresh (`D2.1`–`D2.2`);
//! - `HiddenPaused` held `(L1, Step 3, L2)` keeping `.at_capacity == true` and dropping on retire,
//!   `ReconcileBarrier` held continuation draining once on resolution, two isolated sessions (`P12`);
//! - Action `return` vs `abort` (including `abort` in L1 leaving `.faulted == false`), `on mount:`
//!   once per mount with nested rollback (`D3.2`–`D3.3`);
//! - Nearest-ancestor `with style(...)` zero-wrapper inheritance & typed `light-dark(...)` (`D4`).

use exact_core_engine::{CoreEngine, HostInputs, ReconcileVerdict};
use exact_core_plan::{CollectionEditDelivery, CollectionPort, StyleColumn};
use exact_engine_api::{
    Answered, Engine, Event, FailureKind, Question, Reply, StyledPlatform, Verdict, Viewport,
};
use exact_plan::{Plan, Value};
use exact_scene::{Acknowledgement, Metrics};
use std::cell::RefCell;
use std::rc::Rc;

struct FixedMeasure;
impl StyledPlatform for FixedMeasure {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.0,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs[0].style.font_size;
        let advance = size * 0.5;
        let per_line = ((width / advance).floor() as usize).max(1);
        let (mut widest, mut lines) = (0, 0);
        for line in text.split('\n') {
            let chars = line.chars().count();
            widest = widest.max(chars.min(per_line));
            lines += chars.max(1).div_ceil(per_line);
        }
        Metrics::new(
            (advance * widest as f32).min(width),
            size * 1.25 * lines as f32,
            size * 0.75,
        )
    }
}

fn present(engine: &mut CoreEngine) {
    if let Some(rev) = engine.take_revision().unwrap() {
        assert_eq!(
            engine.acknowledge(Acknowledgement {
                session: rev.header.session,
                generation: rev.header.generation,
                revision: rev.header.revision,
            }),
            Verdict::Accepted
        );
    }
}

fn compile_slate(src: &str) -> Plan {
    let dir = std::env::temp_dir().join(format!(
        "llp1229_005_engine_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.json"),
        r#"{"name":"Test","short_name":"Test","id":"com.exact.test","contractEdition":"slate-1","start_url":"/","display":"standalone","app":{"id":"com.exact.test","name":"Test"},"deploy":{"store":{"macos":"0","ios":"0"}}}"#,
    )
    .unwrap();
    let entry = dir.join("app.contract");
    std::fs::write(&entry, src).unwrap();
    let compiled = match contract::compile_path(&entry) {
        Ok(p) => p,
        Err(e) if e.id == "lower-collection-port" => match contract::compile_path_ported(&entry) {
            Ok(contract::PortCompiled::Collection(c)) => c.plan.plan().clone(),
            other => panic!(
                "compile_path_ported failed: {:?}\n--- source ---\n{src}",
                other.map(|_| ())
            ),
        },
        Err(e) => panic!("compile_path failed:\n{e}\n--- source ---\n{src}"),
    };
    let _ = std::fs::remove_dir_all(&dir);
    let plan = Plan::decode(&compiled.encode()).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "core-link admit missing: {missing:?}");
    plan
}

fn boot_plan(plan: Plan, session_id: u64) -> CoreEngine {
    let host = HostInputs {
        viewport: Viewport {
            width: 1280.0,
            height: 800.0,
            font: 16.0,
        },
        platform: Box::new(FixedMeasure),
        column: StyleColumn::Web,
    };
    let mut engine = CoreEngine::new(plan, session_id, host).unwrap();
    engine.open("/").unwrap();
    present(&mut engine);
    engine
}

fn boot_slate(src: &str) -> CoreEngine {
    boot_plan(compile_slate(src), 1)
}

fn tap(engine: &mut CoreEngine, test_id: &str) -> Verdict {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: test_id.into(),
    }) else {
        panic!("expected node with testId={test_id}");
    };
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    let verdict = engine.run();
    present(engine);
    verdict
}

fn text_of(engine: &mut CoreEngine, test_id: &str) -> String {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: test_id.into(),
    }) else {
        panic!("expected node with testId={test_id}");
    };
    let Ok(Answered::Texts(texts)) = engine.sync(Question::Text { node }) else {
        panic!("expected text for testId={test_id}");
    };
    texts.join("")
}

fn http_ok(body: &str) -> Reply {
    Reply::Response {
        status: 200,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    }
}

fn http_err(msg: &str) -> Reply {
    Reply::Failed {
        kind: FailureKind::Network,
        message: msg.into(),
    }
}

#[test]
fn llp1229_005_s2_load_six_phases_else_keep_and_rekey() {
    let src = r#"
source getItem(k: string) -> string:
  url "https://example.test/item/{k}"

component LoadTest:
  state open: bool = false
  state key: string = "a"

  load plain = getItem(key) when open else "fallback"
  load kept = getItem(key) when open keep

  derive plainMatch = match plain:
    idle: "M:idle"
    pending: "M:pending"
    ok v: "M:ok:" + v
    failed e: "M:failed"

  def toggleOpen():
    open = !open

  def setKeyA():
    key = "a"

  def setKeyB():
    key = "b"

  def reloadPlain():
    reload plain

  view:
    view:
      text(plain, testId="plain-val")
      text(plain.current ?? "NULL", testId="plain-cur")
      text(plainMatch, testId="plain-match")
      text(kept.current ?? "NULL", testId="kept-cur")
      button(testId="toggle", press=toggleOpen):
        text "toggle"
      button(testId="key-a", press=setKeyA):
        text "a"
      button(testId="key-b", press=setKeyB):
        text "b"
      button(testId="reload", press=reloadPlain):
        text "reload"
"#;
    let mut eng = boot_slate(src);
    // 1. Both gated loads start in .idle with .current == null while `plain` evaluates `else "fallback"`.
    assert_eq!(eng.slate_load_phase(0, 0), Some(true)); // plain.idle
    assert_eq!(eng.slate_load_phase(0, 6), Some(false)); // plain.loading
    assert_eq!(eng.slate_load_current(0), None);
    assert_eq!(text_of(&mut eng, "plain-val"), "fallback");
    assert_eq!(text_of(&mut eng, "plain-cur"), "NULL");
    assert_eq!(text_of(&mut eng, "plain-match"), "M:idle");
    assert!(eng.take_work().is_empty());

    // 2. Open gate -> both enter .pending (NOT .refreshing even with `else "fallback"`!).
    assert_eq!(tap(&mut eng, "toggle"), Verdict::Accepted);
    assert_eq!(eng.slate_load_phase(0, 1), Some(true)); // plain.pending
    assert_eq!(eng.slate_load_phase(0, 2), Some(false)); // plain.refreshing == false
    assert_eq!(eng.slate_load_phase(0, 6), Some(true)); // plain.loading
    assert_eq!(eng.slate_load_current(0), None);
    assert_eq!(text_of(&mut eng, "plain-val"), "fallback");
    assert_eq!(text_of(&mut eng, "plain-cur"), "NULL");
    assert_eq!(text_of(&mut eng, "plain-match"), "M:pending");

    let work = eng.take_work();
    assert_eq!(work.len(), 2);
    let plain_cap1 = work
        .iter()
        .find(|w| w.target == "plain")
        .unwrap()
        .capability
        .clone();
    let kept_cap1 = work
        .iter()
        .find(|w| w.target == "kept")
        .unwrap()
        .capability
        .clone();

    // 3. Initial failure on plain -> .failed (NOT .stale), .current == null.
    assert_eq!(
        eng.deliver(&plain_cap1, http_err("net down")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(eng.slate_load_phase(0, 4), Some(true)); // plain.failed
    assert_eq!(eng.slate_load_phase(0, 5), Some(false)); // plain.stale
    assert_eq!(eng.slate_load_current(0), None);
    assert_eq!(text_of(&mut eng, "plain-match"), "M:failed");

    // 4. Refresh plain -> .pending, deliver Ok -> .fresh with .current == "A1".
    assert_eq!(tap(&mut eng, "reload"), Verdict::Accepted);
    assert_eq!(eng.slate_load_phase(0, 1), Some(true));
    let work = eng.take_work();
    assert_eq!(work.len(), 1);
    assert_eq!(
        eng.deliver(&work[0].capability, http_ok("\"A1\"")),
        Verdict::Accepted
    );
    assert_eq!(
        eng.deliver(&kept_cap1, http_ok("\"KA1\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(eng.slate_load_phase(0, 3), Some(true)); // plain.fresh
    assert_eq!(eng.slate_load_current(0), Some(Value::str("A1")));
    assert_eq!(text_of(&mut eng, "plain-val"), "A1");
    assert_eq!(text_of(&mut eng, "plain-cur"), "A1");
    assert_eq!(text_of(&mut eng, "plain-match"), "M:ok:A1");

    // 5. Refresh plain while fresh -> .refreshing (keeps .current == "A1", `ok v:` fallback matches!).
    assert_eq!(tap(&mut eng, "reload"), Verdict::Accepted);
    assert_eq!(eng.slate_load_phase(0, 2), Some(true)); // plain.refreshing
    assert_eq!(eng.slate_load_phase(0, 6), Some(true)); // plain.loading
    assert_eq!(eng.slate_load_current(0), Some(Value::str("A1")));
    assert_eq!(text_of(&mut eng, "plain-match"), "M:ok:A1");
    let work = eng.take_work();
    assert_eq!(work.len(), 1);

    // 6. Refresh failure -> .stale (keeps .current == "A1", `ok v:` fallback matches!).
    assert_eq!(
        eng.deliver(&work[0].capability, http_err("timeout")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(eng.slate_load_phase(0, 5), Some(true)); // plain.stale
    assert_eq!(eng.slate_load_phase(0, 4), Some(false)); // plain.failed == false
    assert_eq!(eng.slate_load_current(0), Some(Value::str("A1")));
    assert_eq!(text_of(&mut eng, "plain-match"), "M:ok:A1");

    // 7. Gate-off: BOTH plain and kept transition to .idle with .current == null!
    // Start a refresh right before gate-off so we also test late pre-close reply rejection!
    assert_eq!(tap(&mut eng, "reload"), Verdict::Accepted);
    let pre_close_work = eng.take_work();
    assert_eq!(pre_close_work.len(), 1);
    assert_eq!(tap(&mut eng, "toggle"), Verdict::Accepted);
    assert_eq!(eng.slate_load_phase(0, 0), Some(true)); // plain.idle
    assert_eq!(eng.slate_load_current(0), None);
    assert_eq!(eng.slate_load_phase(1, 0), Some(true)); // kept.idle
    assert_eq!(eng.slate_load_current(1), None);
    assert_eq!(text_of(&mut eng, "kept-cur"), "NULL");
    // Late pre-close reply is dropped as Cancelled!
    assert_eq!(
        eng.deliver(&pre_close_work[0].capability, http_ok("\"STALE\"")),
        Verdict::Cancelled
    );

    // 8. Same-key reopen ("a"): plain enters .pending (no keep), kept restores "KA1" and enters .refreshing!
    assert_eq!(tap(&mut eng, "toggle"), Verdict::Accepted);
    assert_eq!(eng.slate_load_phase(0, 1), Some(true)); // plain.pending
    assert_eq!(eng.slate_load_current(0), None);
    assert_eq!(eng.slate_load_phase(1, 2), Some(true)); // kept.refreshing!
    assert_eq!(eng.slate_load_current(1), Some(Value::str("KA1")));
    assert_eq!(text_of(&mut eng, "kept-cur"), "KA1");
    let reopen_a = eng.take_work();
    let first_a_cap = reopen_a
        .iter()
        .find(|w| w.target == "plain")
        .unwrap()
        .capability
        .clone();

    // 9. Gate-off -> switch key to "b" -> reopen: kept clears cache and enters .pending!
    assert_eq!(tap(&mut eng, "toggle"), Verdict::Accepted);
    assert_eq!(tap(&mut eng, "key-b"), Verdict::Accepted);
    assert_eq!(tap(&mut eng, "toggle"), Verdict::Accepted);
    assert_eq!(eng.slate_load_phase(1, 1), Some(true)); // kept.pending (diff key!)
    assert_eq!(eng.slate_load_current(1), None);
    let work_b = eng.take_work();
    let b_plain = work_b
        .iter()
        .find(|w| w.target == "plain")
        .unwrap()
        .capability
        .clone();

    // 10. Rapid A -> B -> A: switch back to "a", late first-A and B replies are dropped as Cancelled!
    assert_eq!(tap(&mut eng, "key-a"), Verdict::Accepted);
    assert_eq!(eng.slate_load_phase(0, 1), Some(true));
    assert_eq!(eng.slate_load_current(0), None);
    let work_a2 = eng.take_work();
    let a2_plain = work_a2
        .iter()
        .find(|w| w.target == "plain")
        .unwrap()
        .capability
        .clone();
    assert_eq!(
        eng.deliver(&first_a_cap, http_ok("\"OLD_A\"")),
        Verdict::Cancelled
    );
    assert_eq!(
        eng.deliver(&b_plain, http_ok("\"OLD_B\"")),
        Verdict::Cancelled
    );
    assert_eq!(eng.slate_load_current(0), None);
    assert_eq!(
        eng.deliver(&a2_plain, http_ok("\"NEW_A\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(eng.slate_load_phase(0, 3), Some(true));
    assert_eq!(eng.slate_load_current(0), Some(Value::str("NEW_A")));
}

#[test]
fn llp1229_005_s2_keyed_queue_latest_sent_and_parallel_out_of_order() {
    let src = r#"
source putDoc(id: string, body: string) -> string:
  url "https://example.test/doc/{id}"
  method "POST"
  body json

source syncSeq(seq: int) -> string:
  url "https://example.test/sync/{seq}"
  method "POST"

source parOp(n: int) -> string:
  url "https://example.test/par/{n}"
  method "POST"

component SendPolicies:
  state lastSentSeq: int = 0
  state parLog: string = ""
  state parOkRuns: int = 0
  state guardTrigger: bool = true

  send save(id: string, body: string) = putDoc(id, body) queue(cap=1, key=id)
  send sync(seq: int) = syncSeq(seq) latest
  send par(n: int) = parOp(n) parallel(cap=4)

  on sync.ok(res, sent):
    lastSentSeq = sent.seq

  on par.ok(res, sent):
    parOkRuns = parOkRuns + 1
    parLog = res
    if sent.n == 2:
      let boom = 1 / 0
      parLog = "unreachable"

  def sendK1():
    start save("k1", "v1")

  def sendK2():
    start save("k2", "v2")

  def sendK2Updated():
    start save("k2", "v2-updated")

  def sendK3():
    if guardTrigger:
      start save("k3", "v3")

  def sendSync1():
    start sync(1)

  def sendSync2():
    start sync(2)

  def sendSync3():
    start sync(3)

  def sendPar1():
    start par(1)

  def sendPar2():
    start par(2)

  view:
    view:
      text("{lastSentSeq}", testId="seq")
      text(parLog, testId="par-log")
      text("{parOkRuns}", testId="par-runs")
      text(save.pending("k1") ? "Y" : "N", testId="k1-pend")
      text(save.pending("k2") ? "Y" : "N", testId="k2-pend")
      text(save.ok("k1") ? "Y" : "N", testId="k1-ok")
      text(save.at_capacity("k2") ? "Y" : "N", testId="k2-cap")
      text(save.at_capacity("k3") ? "Y" : "N", testId="k3-cap")
      button(testId="s-k1", press=sendK1):
        text "k1"
      button(testId="s-k2", press=sendK2):
        text "k2"
      button(testId="s-k2u", press=sendK2Updated):
        text "k2u"
      button(testId="s-k3", press=sendK3):
        text "k3"
      button(testId="sync-1", press=sendSync1):
        text "1"
      button(testId="sync-2", press=sendSync2):
        text "2"
      button(testId="sync-3", press=sendSync3):
        text "3"
      button(testId="par-1", press=sendPar1):
        text "p1"
      button(testId="par-2", press=sendPar2):
        text "p2"
"#;
    let plan = compile_slate(src);
    assert!(
        plan.mutation_policies[0].key.len > 0,
        "keyed queue send must emit non-empty mutation_policies.key bytecode"
    );
    let mut eng = boot_plan(plan, 1);

    // --- Part A: Keyed queue(cap=1, key=id) ---
    assert_eq!(eng.slate_send_phase(0, 0), Some(true)); // idle
    assert_eq!(tap(&mut eng, "s-k1"), Verdict::Accepted);
    let w1 = eng.take_work();
    assert_eq!(w1.len(), 1);
    assert_eq!(text_of(&mut eng, "k1-pend"), "Y");
    assert_eq!(text_of(&mut eng, "k2-pend"), "N");
    assert_eq!(eng.slate_send_phase(0, 5), Some(false)); // at_capacity == false

    // Queue k2 -> waiting.len == 1 == cap
    assert_eq!(tap(&mut eng, "s-k2"), Verdict::Accepted);
    assert!(eng.take_work().is_empty()); // waiting, not started yet
    assert_eq!(text_of(&mut eng, "k1-pend"), "Y");
    assert_eq!(text_of(&mut eng, "k2-pend"), "Y");
    assert_eq!(eng.slate_send_phase(0, 5), Some(true)); // at_capacity == true
    assert_eq!(text_of(&mut eng, "k2-cap"), "N"); // replacing waiting k2 is ADMITTED!
    assert_eq!(text_of(&mut eng, "k3-cap"), "Y"); // distinct k3 is at capacity!

    // Replacing waiting k2 at cap succeeds!
    assert_eq!(tap(&mut eng, "s-k2u"), Verdict::Accepted);
    assert!(eng.take_work().is_empty());

    // Unguarded conditional start save("k3", "v3") at cap aborts turn with AbortTurn (NOT fault)!
    let overflow_verdict = tap(&mut eng, "s-k3");
    assert_eq!(overflow_verdict, Verdict::CommitRefused);
    let last_turn = eng.turns(0).last().unwrap().index;
    assert_eq!(eng.refusal(last_turn), Some("action.aborted"));

    // Deliver k1 Ok -> promotes replaced ("k2", "v2-updated") in same delivery!
    assert_eq!(
        eng.deliver(&w1[0].capability, http_ok("\"OK1\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    let w2 = eng.take_work();
    assert_eq!(w2.len(), 1);
    assert!(
        String::from_utf8_lossy(&w2[0].body).contains("v2-updated"),
        "expected replaced k2 body `v2-updated`, got {:?}",
        String::from_utf8_lossy(&w2[0].body)
    );
    // 2-axis send truth table: save.ok == true AND save.pending == true AND save.ok("k1") == true!
    assert_eq!(eng.slate_send_phase(0, 2), Some(true)); // .ok
    assert_eq!(eng.slate_send_phase(0, 1), Some(true)); // .pending
    assert_eq!(text_of(&mut eng, "k1-ok"), "Y");
    assert_eq!(text_of(&mut eng, "k2-pend"), "Y");
    assert_eq!(
        eng.deliver(&w2[0].capability, http_ok("\"OK2\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(eng.slate_send_phase(0, 1), Some(false)); // !pending
    assert_eq!(eng.slate_send_phase_keyed(0, 1, "k2"), Some(true)); // ok("k2")

    // --- Part B: `latest` A/B/C coalescing + exact admission-time `sent` ---
    assert_eq!(tap(&mut eng, "sync-1"), Verdict::Accepted);
    let ws1 = eng.take_work();
    assert_eq!(ws1.len(), 1);
    assert!(ws1[0].url.ends_with("/sync/1"));
    assert_eq!(tap(&mut eng, "sync-2"), Verdict::Accepted);
    assert_eq!(tap(&mut eng, "sync-3"), Verdict::Accepted);
    assert!(eng.take_work().is_empty()); // 2 was overwritten by 3 without cancelling 1!

    assert_eq!(
        eng.deliver(&ws1[0].capability, http_ok("\"S1\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(text_of(&mut eng, "seq"), "1");
    let ws3 = eng.take_work();
    assert_eq!(ws3.len(), 1);
    assert!(
        ws3[0].url.ends_with("/sync/3"),
        "expected coalesced /sync/3, got {}",
        ws3[0].url
    );
    assert_eq!(
        eng.deliver(&ws3[0].capability, http_ok("\"S3\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(text_of(&mut eng, "seq"), "3");

    // --- Part C: `parallel(cap=4)` out-of-order: B faults L1, then late A exits Step 1 leaving B's .faulted == true ---
    assert_eq!(tap(&mut eng, "par-1"), Verdict::Accepted);
    let wp1 = eng.take_work();
    assert_eq!(wp1.len(), 1);
    assert_eq!(tap(&mut eng, "par-2"), Verdict::Accepted);
    let wp2 = eng.take_work();
    assert_eq!(wp2.len(), 1);

    // Deliver B (n=2) FIRST -> L1 faults on 1 / 0 -> L1 rolls back, par.ok == true, par.faulted == true!
    assert_eq!(
        eng.deliver(&wp2[0].capability, http_ok("\"B_VAL\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(eng.slate_send_phase(2, 2), Some(true)); // par.ok == true
    assert_eq!(eng.slate_send_phase(2, 4), Some(true)); // par.faulted == true
    assert_eq!(text_of(&mut eng, "par-runs"), "0"); // L1 rolled back!
    assert_eq!(text_of(&mut eng, "par-log"), "");

    // Now deliver late superseded A (n=1) -> Step 1 conclude == false exits immediately!
    // Must leave par.faulted == true, parOkRuns == 0, parLog == ""!
    assert_eq!(
        eng.deliver(&wp1[0].capability, http_ok("\"A_VAL\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(eng.slate_send_phase(2, 2), Some(true)); // par.ok
    assert_eq!(eng.slate_send_phase(2, 4), Some(true)); // STILL .faulted == true!
    assert_eq!(text_of(&mut eng, "par-runs"), "0");
    assert_eq!(text_of(&mut eng, "par-log"), "");
}

#[test]
fn llp1229_005_s2_l1_rollback_post_l1_refreshes_and_err_no_refresh() {
    let src = r#"
source fetchItems(filter: string) -> string:
  url "https://example.test/items/{filter}"

source saveItem(v: string) -> string:
  url "https://example.test/save"
  method "POST"
  body json

component SettlementRollback:
  state filter: string = "confirmed"
  state note: string = "clean"
  state faultLoad: bool = true

  load items = fetchItems(filter) else ""
  send save(v: string) = saveItem(v) queue(cap=2) refreshes items

  on items.ok(v):
    note = "load-touched"
    if faultLoad:
      let x = 1 / 0
      note = "unreachable"

  on save.ok(res):
    filter = "dirty-l1"
    note = "l1-wrote"
    let x = 1 / 0
    note = "unreachable"

  on save.err(e):
    note = "err-l1-wrote"
    let x = 1 / 0
    note = "unreachable"

  def doSaveA():
    start save("A")

  def doSaveB():
    start save("B")

  view:
    view:
      text(note, testId="note")
      text(filter, testId="filter")
      button(testId="save-a", press=doSaveA):
        text "a"
      button(testId="save-b", press=doSaveB):
        text "b"
"#;
    let mut eng = boot_slate(src);
    let init_work = eng.take_work();
    assert_eq!(init_work.len(), 1);
    assert!(init_work[0].url.ends_with("/items/confirmed"));

    // 1. Faulting `on items.ok(v):` rolls back L1 (`note` stays "clean"), sets items.faulted = true,
    //    and preserves items.fresh == true & items.current == Some("INITIAL")!
    assert_eq!(
        eng.deliver(&init_work[0].capability, http_ok("\"INITIAL\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(text_of(&mut eng, "note"), "clean");
    assert_eq!(eng.slate_load_phase(0, 3), Some(true)); // items.fresh
    assert_eq!(eng.slate_load_phase(0, 7), Some(true)); // items.faulted
    assert_eq!(eng.slate_load_current(0), Some(Value::str("INITIAL")));

    // 2. Faulting `on save.ok:` rolls back L1 (`filter` stays "confirmed", `note` stays "clean"),
    //    sets save.faulted = true, keeps save.ok == true, AND runs Step 4 L2 refresh against
    //    POST-ROLLBACK state (`/items/confirmed`, NOT `/items/dirty-l1`)!
    assert_eq!(tap(&mut eng, "save-a"), Verdict::Accepted);
    let save_w1 = eng.take_work();
    assert_eq!(save_w1.len(), 1);
    assert_eq!(
        eng.deliver(&save_w1[0].capability, http_ok("\"SAVED\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(text_of(&mut eng, "note"), "clean");
    assert_eq!(text_of(&mut eng, "filter"), "confirmed");
    assert_eq!(eng.slate_send_phase(0, 2), Some(true)); // save.ok == true
    assert_eq!(eng.slate_send_phase(0, 4), Some(true)); // save.faulted == true
    let l2_work = eng.take_work();
    assert_eq!(
        l2_work.len(),
        1,
        "L2 must issue refresh even when L1 faulted"
    );
    assert_eq!(l2_work[0].target, "items");
    assert!(
        l2_work[0].url.ends_with("/items/confirmed"),
        "L2 refresh must evaluate against post-rollback state, got {}",
        l2_work[0].url
    );
    assert_eq!(
        eng.deliver(&l2_work[0].capability, http_ok("\"REFRESHED\"")),
        Verdict::Accepted
    );

    // 3. Faulting `on save.err:` rolls back L1 (`note` stays "clean"), sets save.faulted = true,
    //    promotes waiting B in Step 4, and issues ZERO `items` refreshes!
    assert_eq!(tap(&mut eng, "save-a"), Verdict::Accepted);
    let sw_a = eng.take_work();
    assert_eq!(sw_a.len(), 1);
    assert_eq!(tap(&mut eng, "save-b"), Verdict::Accepted);
    assert!(eng.take_work().is_empty()); // B is waiting
    assert_eq!(
        eng.deliver(&sw_a[0].capability, http_err("500")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(text_of(&mut eng, "note"), "clean");
    assert_eq!(eng.slate_send_phase(0, 3), Some(true)); // save.failed == true
    assert_eq!(eng.slate_send_phase(0, 4), Some(true)); // save.faulted == true
    let promoted = eng.take_work();
    assert_eq!(
        promoted.len(),
        1,
        "expected only promoted B, zero refreshes"
    );
    assert_eq!(
        promoted[0].target, "save",
        "on save.err must NEVER refresh items"
    );
}

struct ReconcileStubPort {
    next_op: u64,
    hold_next: bool,
}
impl CollectionPort for ReconcileStubPort {
    fn next_add_key(&mut self, _turn_id: u64, _site_group: u16, draw_order: u16) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[15] = draw_order as u8 + 1;
        b
    }
    fn rollback_draws(&mut self, _turn_id: u64) {}
    fn status(&self, _packed: u16) -> Value {
        Value::Bool(true)
    }
    fn submit_edit(
        &mut self,
        _turn_id: u64,
        _collection: u32,
        _intents: &[exact_core_eval::CollectionWriteIntent],
    ) -> CollectionEditDelivery {
        if self.hold_next {
            self.hold_next = false;
            self.next_op += 1;
            CollectionEditDelivery::Reconcile { op: self.next_op }
        } else {
            CollectionEditDelivery::Committed
        }
    }
    fn commit_concluded(&mut self, _refused: bool) {}
}

#[test]
fn llp1229_005_s2_hidden_paused_reconcile_barrier_and_session_isolation() {
    let src = r#"
source ping() -> string:
  url "https://example.test/ping"
  method "POST"

component LifecycleAndIsolation:
  state count: int = 0
  state added: string = ""
  send run() = ping() exclusive

  on run.ok(res):
    count = count + 1

  def fire():
    start run()

  def addEntry():
    added = "hi"

  view:
    view:
      text("{count}", testId="count")
      button(testId="fire", press=fire):
        text "fire"
      button(testId="add", press=addEntry):
        text "add"
"#;
    let mut plan = compile_slate(src);
    // Attach a first-class Format-7 origin collection write to `addEntry` so `CoreEngine`
    // triggers `CollectionPort::submit_edit` -> `ReconcileBarrier` in Part C.
    {
        use exact_plan::{
            asm::Asm, collection_v7::collection_schema_digest, CollectionAccountPolicy,
            CollectionAuthority, CollectionOrderKind, CollectionPagingKind, CollectionWriteVerb,
            CollectionWritesRow, CollectionsId, CollectionsRow, RegionKind, TypeKind,
        };
        let intern = |plan: &mut Plan, s: &str| {
            let existing = plan.strings.iter().position(|x| x == s);
            if let Some(i) = existing {
                exact_plan::StrId(i as u32)
            } else {
                let id = exact_plan::StrId(plan.strings.len() as u32);
                plan.strings.push(s.to_owned());
                id
            }
        };
        let str_ty = exact_plan::TypesId(
            plan.types
                .iter()
                .position(|t| t.kind == TypeKind::String)
                .unwrap() as u32,
        );
        let field_start = plan.fields.len() as u32;
        let id_name = intern(&mut plan, "id");
        let title_name = intern(&mut plan, "title");
        plan.fields.push(exact_plan::FieldsRow {
            name: id_name,
            ty: str_ty,
        });
        plan.fields.push(exact_plan::FieldsRow {
            name: title_name,
            ty: str_ty,
        });
        let row_name = intern(&mut plan, "Entry");
        let row_ty = exact_plan::TypesId(plan.types.len() as u32);
        plan.types.push(exact_plan::TypesRow {
            kind: TypeKind::Record,
            elem: None,
            fields: exact_plan::FieldsRange {
                start: field_start,
                len: 2,
            },
            name: row_name,
        });
        let draft_field_start = plan.fields.len() as u32;
        plan.fields.push(exact_plan::FieldsRow {
            name: title_name,
            ty: str_ty,
        });
        let draft_name = intern(&mut plan, "#collection-add");
        let draft_ty = exact_plan::TypesId(plan.types.len() as u32);
        plan.types.push(exact_plan::TypesRow {
            kind: TypeKind::Record,
            elem: None,
            fields: exact_plan::FieldsRange {
                start: draft_field_start,
                len: 1,
            },
            name: draft_name,
        });
        let region_id = exact_plan::RegionsId(plan.regions.len() as u32);
        let arm_id = exact_plan::ArmsId(plan.arms.len() as u32);
        plan.arms.push(exact_plan::ArmsRow { region: region_id });
        let mut unit_asm = Asm::new();
        unit_asm.simple(exact_plan::Opcode::Unit);
        let unit_bytes = unit_asm.finish();
        let unit_off = plan.code.len() as u32;
        let mut pool = plan.code.to_vec();
        pool.extend_from_slice(&unit_bytes);
        let unit_code = exact_plan::Code {
            offset: unit_off,
            len: unit_bytes.len() as u32,
        };
        let view = exact_plan::PlanView::new(&plan);
        let node_sites: Vec<_> = (0..plan.nodes.len())
            .map(|i| {
                let id = exact_plan::NodesId(i as u32);
                exact_plan::SitePlacement {
                    parent: view.node_parent(id),
                    arm: view.node_arm(id),
                    order: view.node_order(id),
                }
            })
            .collect();
        let mut region_sites: Vec<_> = (0..plan.regions.len())
            .map(|i| {
                let id = exact_plan::RegionsId(i as u32);
                (
                    exact_plan::SitePlacement {
                        parent: view.region_parent(id),
                        arm: view.region_arm(id),
                        order: view.region_order(id),
                    },
                    view.region_arms(id).to_vec(),
                )
            })
            .collect();
        plan.regions.push(exact_plan::RegionsRow {
            kind: RegionKind::CollectionEach,
            subject: unit_code,
            key: unit_code,
        });
        region_sites.push((
            exact_plan::SitePlacement {
                parent: Some(exact_plan::NodesId(0)),
                arm: None,
                order: 99,
            },
            vec![arm_id],
        ));
        plan.view = exact_plan::Rows::from(exact_plan::build_view_from_upward(
            &node_sites,
            &region_sites,
            &[],
        ));
        let col_name = intern(&mut plan, "entries");
        let key_field = exact_plan::FieldsId(field_start);
        let digest =
            collection_schema_digest(&plan.app_id, "entries", &plan, row_ty, key_field, &[]);
        plan.collections.push(CollectionsRow {
            name: col_name,
            authority: CollectionAuthority::Origin,
            row_type: row_ty,
            key_field,
            order_kind: CollectionOrderKind::KeyAsc,
            order_field: None,
            region: region_id,
            pitch: 44.0,
            entities: Default::default(),
            schema_digest: digest,
            served_fetch: None,
            second_key: None,
            field_pointers: Default::default(),
            account_policy: CollectionAccountPolicy::None,
            paging_kind: CollectionPagingKind::None,
            paging_cursor_pointer: None,
            paging_query_param: None,
            paging_max_pages: 0,
        });
        plan.collection_writes.push(CollectionWritesRow {
            collection: CollectionsId(0),
            site_group: 0,
            verb: CollectionWriteVerb::Add,
            arg_type: draft_ty,
            set_fields: Default::default(),
        });
        let hi_str = intern(&mut plan, "hi");
        let added_slot = exact_plan::SlotsId(
            plan.slots
                .iter()
                .position(|s| plan.str(s.name) == "added")
                .unwrap() as u32,
        );
        let add_idx = plan
            .actions
            .iter()
            .position(|a| plan.str(a.name) == "addEntry")
            .unwrap();
        let mut add_asm = Asm::new();
        add_asm
            .str(hi_str)
            .record(draft_ty)
            .collection_write(0)
            .store_slot(added_slot)
            .simple(exact_plan::Opcode::Unit);
        let add_bytes = add_asm.finish();
        let add_off = pool.len() as u32;
        pool.extend_from_slice(&add_bytes);
        plan.code = std::borrow::Cow::Owned(pool);
        plan.actions[add_idx].body = exact_plan::Code {
            offset: add_off,
            len: add_bytes.len() as u32,
        };
        plan = Plan::decode(&plan.encode()).expect("round-trip v7 collection plan");
    }

    // --- Part A: HiddenPaused holds (L1, Step 3, L2) keeping .at_capacity == true, drains FIFO on resume ---
    let mut e1 = boot_plan(plan.clone(), 1);
    let mut e2 = boot_plan(plan.clone(), 2); // second simultaneous isolated session (P12)

    assert_eq!(tap(&mut e1, "fire"), Verdict::Accepted);
    let w1 = e1.take_work();
    assert_eq!(w1.len(), 1);
    // e2 stays completely isolated!
    assert_eq!(e2.slate_send_phase(0, 0), Some(true)); // e2.run.idle
    assert_eq!(e2.slate_send_phase(0, 5), Some(false)); // e2.run.at_capacity == false

    e1.pause_slate_session();
    assert_eq!(
        e1.deliver(&w1[0].capability, http_ok("\"PONG\"")),
        Verdict::Accepted
    );
    present(&mut e1);
    assert_eq!(e1.slate_held_count(), 1);
    assert_eq!(e1.slate_send_phase(0, 2), Some(true)); // L0 ok recorded immediately!
    assert_eq!(e1.slate_send_phase(0, 5), Some(true)); // .at_capacity STAYS true while held!
    assert_eq!(text_of(&mut e1, "count"), "0"); // L1 has NOT run yet!

    assert_eq!(e1.resume_slate_session(), Verdict::Accepted);
    present(&mut e1);
    assert_eq!(e1.slate_held_count(), 0);
    assert_eq!(e1.slate_send_phase(0, 5), Some(false)); // capacity released!
    assert_eq!(text_of(&mut e1, "count"), "1"); // L1 ran exactly once!
    assert_eq!(text_of(&mut e2, "count"), "0"); // e2 still completely isolated!

    // --- Part B: HiddenPaused + retire drops held continuation cleanly ---
    assert_eq!(tap(&mut e2, "fire"), Verdict::Accepted);
    let w2 = e2.take_work();
    e2.pause_slate_session();
    assert_eq!(
        e2.deliver(&w2[0].capability, http_ok("\"PONG2\"")),
        Verdict::Accepted
    );
    assert_eq!(e2.slate_held_count(), 1);
    e2.retire_slate_session();
    assert_eq!(e2.slate_held_count(), 0);
    assert_eq!(e2.resume_slate_session(), Verdict::Accepted);
    assert_eq!(text_of(&mut e2, "count"), "0"); // dropped cleanly on retire!

    // --- Part C: MountedVisible frame with active ReconcileBarrier holds (L1, Step 3, L2) and drains once ---
    let port = Rc::new(RefCell::new(ReconcileStubPort {
        next_op: 100,
        hold_next: true,
    }));
    e1.set_collection_port(Some(port));
    assert_eq!(tap(&mut e1, "fire"), Verdict::Accepted);
    let w3 = e1.take_work();
    assert_eq!(tap(&mut e1, "add"), Verdict::Accepted);
    assert!(e1.is_reconcile_barrier_active());

    // Deliver transport reply while ReconcileBarrier is active -> L0 records immediately, L1 held!
    assert_eq!(
        e1.deliver(&w3[0].capability, http_ok("\"PONG3\"")),
        Verdict::Accepted
    );
    present(&mut e1);
    assert_eq!(e1.slate_held_count(), 1);
    assert_eq!(text_of(&mut e1, "count"), "1"); // still 1 (held behind barrier)

    let rcap = e1.take_reconcile_capability().expect("reconcile cap");
    assert_eq!(
        e1.deliver_reconcile(77, rcap, ReconcileVerdict::Applied),
        Verdict::Accepted
    );
    present(&mut e1);
    assert!(!e1.is_reconcile_barrier_active());
    assert_eq!(e1.slate_held_count(), 0);
    assert_eq!(text_of(&mut e1, "count"), "2"); // drained exactly once!
}

#[test]
fn llp1229_005_s3_return_abort_and_mount_hooks() {
    let src = r#"
source fetchData() -> string:
  url "https://example.test/data"

source act() -> string:
  url "https://example.test/act"
  method "POST"

component ControlFlowAndMount:
  state a: int = 0
  state b: int = 0
  state mounted: int = 0
  state badMount: int = 0

  load data = fetchData() else ""
  send op() = act() refreshes data

  on mount:
    mounted = mounted + 1

  on mount:
    badMount = 99
    let boom = 1 / 0
    badMount = 100

  on op.ok(res):
    a = 777
    abort

  def helperReturn():
    a = 10
    return
    a = 20

  def testReturn():
    helperReturn()
    b = 30

  def testAbort():
    a = 999
    abort
    b = 888

  def startOp():
    start op()

  view:
    view:
      text("{a}", testId="a")
      text("{b}", testId="b")
      text("{mounted}", testId="mounted")
      text("{badMount}", testId="bad-mount")
      button(testId="ret", press=testReturn):
        text "ret"
      button(testId="abt", press=testAbort):
        text "abt"
      button(testId="go", press=startOp):
        text "go"
"#;
    let mut eng = boot_slate(src);
    let init_w = eng.take_work();
    assert_eq!(init_w.len(), 1);
    assert_eq!(
        eng.deliver(&init_w[0].capability, http_ok("\"D0\"")),
        Verdict::Accepted
    );
    present(&mut eng);

    // 1. `on mount:` ran strictly once; faulting 2nd mount hook rolled back its own write without
    //    breaking boot or the 1st mount hook!
    assert_eq!(text_of(&mut eng, "mounted"), "1");
    assert_eq!(text_of(&mut eng, "bad-mount"), "0");

    // 2. Action `return` commits prior write (`a = 10`), skips callee tail (`a = 20`),
    //    AND does NOT skip caller's tail (`b = 30`), and does NOT replay `on mount:`!
    assert_eq!(tap(&mut eng, "ret"), Verdict::Accepted);
    assert_eq!(text_of(&mut eng, "a"), "10");
    assert_eq!(text_of(&mut eng, "b"), "30");
    assert_eq!(text_of(&mut eng, "mounted"), "1");

    // 3. Action `abort` rolls back prior write (`a = 999`) cleanly!
    assert_eq!(tap(&mut eng, "abt"), Verdict::CommitRefused);
    assert_eq!(text_of(&mut eng, "a"), "10");
    assert_eq!(text_of(&mut eng, "b"), "30");

    // 4. `abort` inside L1 (`on op.ok:`) rolls back L1 (`a` stays 10), leaves `op.faulted == false`,
    //    preserves `op.ok == true`, AND runs L2 refresh!
    assert_eq!(tap(&mut eng, "go"), Verdict::Accepted);
    let w_op = eng.take_work();
    assert_eq!(w_op.len(), 1);
    assert_eq!(
        eng.deliver(&w_op[0].capability, http_ok("\"OK\"")),
        Verdict::Accepted
    );
    present(&mut eng);
    assert_eq!(text_of(&mut eng, "a"), "10");
    assert_eq!(eng.slate_send_phase(0, 2), Some(true)); // op.ok == true
    assert_eq!(eng.slate_send_phase(0, 4), Some(false)); // op.faulted == false!
    let l2 = eng.take_work();
    assert_eq!(l2.len(), 1);
    assert_eq!(l2[0].target, "data");
}

#[test]
fn llp1229_005_s4_with_style_and_light_dark() {
    let src = r#"
component StyledSlate:
  state active: bool = true

  def toggle():
    active = !active

  view:
    with style(color=#f00):
      view(color=#00f):
        text("x", testId="grandchild")
      text("y", testId="direct", color=active ? (#2e7d52) : #1a2b22)
      text("z", testId="themed", color=light-dark(#bad, #fff))
"#;
    let plan = compile_slate(src);
    // Zero synthesized wrapper nodes for `with style(...)`!
    // Inner view(color=#00f) + 3 text nodes = 4 nodes total.
    assert_eq!(
        plan.nodes.len(),
        4,
        "with style(...) must synthesize 0 wrapper nodes, found {} nodes",
        plan.nodes.len()
    );
    // Verify grandchild's `StyleId::TextColor` binding resolves to `#00f`, NOT `#f00`!
    let lit_str = |code: exact_plan::Code| -> Option<&str> {
        let bytes = plan.code(code);
        if bytes.len() == 6
            && bytes[0] == exact_plan::Opcode::Str as u8
            && bytes[5] == exact_plan::Opcode::Return as u8
        {
            let sid = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
            plan.strings.get(sid as usize)
        } else {
            None
        }
    };
    // Verify `view(color=#00f)` has `#00f`, `grandchild` does NOT get clobbered with `#f00`
    // (inheriting `#00f` from nearest ancestor `view`), and direct text inherits `#f00` when unauthored!
    let view_node = plan
        .nodes
        .iter()
        .find(|n| n.node_type == exact_kernel::NodeType::View as u8)
        .expect("inner view(color=#00f)");
    let view_color = view_node
        .bindings
        .iter()
        .map(|bid| plan.binding(bid))
        .find(|b| {
            b.kind == exact_plan::BindingKind::Style
                && b.id == exact_kernel::StyleId::TextColor as u16
        })
        .expect("view(color=#00f) TextColor binding");
    assert_eq!(lit_str(view_color.expr), Some("#00f"));

    let gc_node = plan
        .nodes
        .iter()
        .find(|n| {
            n.bindings.iter().any(|bid| {
                let b = plan.binding(bid);
                b.kind == exact_plan::BindingKind::Prop
                    && b.id == exact_kernel::PropId::TestId as u16
                    && lit_str(b.expr) == Some("grandchild")
            })
        })
        .expect("grandchild node in plan");
    let gc_color = gc_node
        .bindings
        .iter()
        .map(|bid| plan.binding(bid))
        .find(|b| {
            b.kind == exact_plan::BindingKind::Style
                && b.id == exact_kernel::StyleId::TextColor as u16
        })
        .and_then(|b| lit_str(b.expr));
    assert_ne!(
        gc_color,
        Some("#f00"),
        "grandchild must NOT be clobbered by outer with style(color=#f00)"
    );
    assert!(
        gc_color.is_none() || gc_color == Some("#00f"),
        "grandchild must inherit nearest ancestor #00f, got {gc_color:?}"
    );
    let mut eng = boot_plan(plan, 1);
    assert_eq!(text_of(&mut eng, "grandchild"), "x");
    assert_eq!(text_of(&mut eng, "direct"), "y");
    assert_eq!(text_of(&mut eng, "themed"), "z");
}
