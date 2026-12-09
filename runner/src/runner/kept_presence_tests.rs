//! A presence secret in a session (LLP 1133.010 D5, D12): a launch that
//! begins locked shows no kept answer and holds no bytes, a locked write
//! goes to the backend and not the host's plain store, `get` fails the
//! answer that reads a locked name, and `unlock` answers on the store's own
//! path behind the agent's ticket, never for a tool.
use super::*;
use crate::presence::{Backend, MemoryVault, Occupancy, Vault};
use crate::{Answer, Dispatch, HoldAnswer, Outcome, Reply, Request, Store, Work};
use exact_kernel::{Kernel, NodeType};
use exact_plan::{builder::PlanBuilder, Plan, TypeKind, Value};
use std::sync::{Arc, Mutex};

const GRANTS: &str = "secret.keep token user-presence optional\ndevice.local-auth purpose.lock";

#[derive(Default)]
struct Source {
    ready: bool,
}

impl DataSource for Source {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        unreachable!("the fixture implements answer")
    }

    fn answer(&mut self, store: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
        let who = store.get("token").map_or("signed out", |_| "signed in");
        Ok(Answer::Now(Value::str(who)))
    }

    fn parse(
        &mut self,
        _: &mut Store,
        _: &str,
        _: &[Value],
        _: Outcome,
    ) -> Result<Answer, DataError> {
        unreachable!("answers now")
    }

    fn ready(&self) -> bool {
        self.ready
    }

    fn grants(&self) -> &str {
        GRANTS
    }
}

fn plan() -> Plan {
    let mut b = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1);
    let string = b.primitive(TypeKind::String);
    let mut a = exact_plan::asm::Asm::new();
    a.number(0.);
    let a = b.code(a);
    let session = b.resource(
        "session",
        "session",
        &[a],
        string,
        Some(&Value::str("signed out")),
    );
    b.set_resource_reader(session, true);
    b.set_resource_initial_args(session, &[Value::Number(0.)]);
    b.set_resource_placeholder_value(session, &Value::str("…"));
    b.node(NodeType::View as u8, None, None, 0, &[], &[], None);
    b.finish().unwrap()
}

fn launch(ready: bool, snapshot: Vec<(String, Vec<u8>)>) -> Runner<Source> {
    Runner::boot_stored(
        plan(),
        Source { ready },
        Kernel::with_monospace(),
        snapshot,
        Default::default(),
        "/",
    )
    .unwrap()
}

/// What a host's boot hands the runner: its plain store as `vault` holds
/// it, reconciled, with the occupancy and whether it keeps locked secrets.
fn reconciled(vault: &MemoryVault) -> (Backend, Vec<(String, Vec<u8>)>) {
    let lines = vec![(
        "token".to_owned(),
        crate::grants::parse(GRANTS)
            .unwrap()
            .presence()
            .next()
            .map(|(_, p)| p),
    )];
    let backend = Backend::new(Box::new(vault.clone()), lines);
    let mut snapshot: Vec<(String, Vec<u8>)> = vault.memory().plain.into_iter().collect();
    snapshot.push((
        kept::kept_name("session"),
        kept::encode(&[Value::Number(0.)], &Value::str("signed in, kept")),
    ));
    snapshot.extend(backend.snapshot_entries(true));
    (backend, snapshot)
}

fn holds_no(r: &Runner<Source>, secret: &str) {
    let carried = r.carry();
    let bytes = secret.as_bytes();
    let found = |v: &[u8]| v.windows(bytes.len()).any(|w| w == bytes);
    assert!(
        !carried.store.iter().any(|(_, v)| found(v)),
        "carried: {:?}",
        carried.store
    );
    assert!(!r.store.snapshot().iter().any(|(_, v)| found(v)));
    assert!(!r.store_names().iter().any(|n| n.contains(secret)));
    assert!(
        !r.journal().any(|l| l.contains(secret)),
        "the journal names no value"
    );
}

#[test]
fn a_launch_that_begins_locked_shows_no_kept_answer_and_holds_no_bytes() {
    let vault = MemoryVault::default();
    vault.clone().put_plain("token", Some(b"id001")).unwrap();
    // Unlocked, the kept answer shows before the source is ready.
    let (backend, snapshot) = reconciled(&vault);
    let mut open = launch(false, snapshot);
    open.install_presence(backend, None);
    assert_eq!(
        open.resource("session"),
        Some(&Value::str("signed in, kept"))
    );
    assert!(open.store_names().contains(&"token: plain".to_owned()));

    // Locked: the placeholder, and no bytes anywhere a value goes.
    let mut backend = Backend::new(
        Box::new(vault.clone()),
        vec![(
            "token".into(),
            crate::grants::parse(GRANTS)
                .unwrap()
                .presence()
                .next()
                .map(|(_, p)| p),
        )],
    );
    backend.enqueue("token", crate::presence::Op::Protect, Some(1));
    backend.pump(&crate::presence::Env {
        can_lock: true,
        moves: true,
        now_ms: 0.,
        faults: crate::presence::Faults::NONE,
    });
    assert_eq!(backend.occupancy("token"), Some(Occupancy::Locked));
    let (backend, snapshot) = reconciled(&vault);
    let mut r = launch(false, snapshot);
    r.install_presence(backend, None);
    assert_eq!(r.resource("session"), Some(&Value::str("…")));
    assert!(r.journal().any(|l| l.contains("kept answers not shown")));
    assert!(r
        .store_names()
        .contains(&"token: locked, user-presence".to_owned()));
    holds_no(&r, "id001");
}

#[test]
fn a_locked_write_goes_to_the_backend_and_a_get_of_it_fails_the_answer() {
    let vault = MemoryVault::default();
    let (backend, snapshot) = reconciled(&vault);
    let mut r = launch(true, snapshot);
    r.install_presence(backend, None);
    // An optional name starts plain: its write is the backend's, which keeps it plain.
    r.store.set("token", "id001").unwrap();
    assert!(
        r.take_store_writes().is_empty(),
        "no host write of a presence name"
    );
    assert_eq!(
        vault.memory().plain.get("token").map(Vec::as_slice),
        Some(&b"id001"[..])
    );
    let protect = Request::native(br#"{"presence":"protect","name":"token"}"#.to_vec());
    let outcome = run(&mut r, &protect);
    assert_eq!(body(&outcome), r#"{}"#);
    r.adopt_presence();
    assert!(r.store.locked("token"));
    // The rotated token is kept locked, and never in the store.
    r.store.set("token", "id2").unwrap();
    assert!(r.take_store_writes().is_empty());
    assert!(vault.memory().plain.is_empty(), "{:?}", vault.memory());
    holds_no(&r, "id2");
    let mut store = std::mem::take(&mut r.store);
    let answer = r.data.answer(&mut store, "session", &[]);
    r.store = store;
    let refused = r.refuse_locked(answer).unwrap_err();
    assert!(
        refused.to_string().contains("InvalidAccessError"),
        "{refused}"
    );
}

#[test]
fn unlock_answers_behind_the_agent_s_ticket_and_never_for_a_tool() {
    let vault = MemoryVault::default();
    let (backend, snapshot) = reconciled(&vault);
    let mut r = launch(true, snapshot);
    r.install_presence(backend, None);
    r.store.set("token", "id001").unwrap();
    r.take_store_writes();
    run(
        &mut r,
        &Request::native(br#"{"presence":"protect","name":"token"}"#.to_vec()),
    );
    r.adopt_presence();
    let unlock = Request::native(
        br#"{"presence":"unlock","name":"token","reason":"reason.unlock"}"#.to_vec(),
    );
    // A tool's call fails before anything is asked (D12).
    let refused = r.as_origin(super::modules::CallOrigin::Tool, |r| run(r, &unlock));
    assert!(
        body(&refused).contains("person-required"),
        "{}",
        body(&refused)
    );
    assert!(r.device_holds().is_empty());
    // The app's: a `presence` ticket, whose `allow` answers the value on this
    // call's reply alone.
    let (slot, reply) = pending();
    let Dispatch::Run(Work::Later(work)) = r.native_work(&unlock) else {
        panic!("a held call")
    };
    work(reply);
    let hold = r.device_holds()[0].clone();
    assert_eq!(hold.capability, "presence");
    assert!(
        hold.args.contains("\"reason\":\"reason.unlock\""),
        "{}",
        hold.args
    );
    assert!(slot.lock().unwrap().is_none());
    r.answer_hold(hold.ticket, &HoldAnswer::Choice("allow".into()))
        .unwrap();
    let outcome = slot.lock().unwrap().take().expect("answered");
    assert_eq!(body(&outcome), r#"{"value":"id001"}"#);
    holds_no(&r, "id001");
    assert!(r.store.locked("token"), "an unlock never removes the lock");
}

fn pending() -> (Arc<Mutex<Option<Outcome>>>, Reply) {
    let slot = Arc::new(Mutex::new(None));
    let to = slot.clone();
    (slot, Reply::new(move |o| *to.lock().unwrap() = Some(o)))
}

fn run(r: &mut Runner<Source>, request: &Request) -> Outcome {
    match r.native_work(request) {
        Dispatch::Run(Work::Now(work)) => work(),
        Dispatch::Run(Work::Later(work)) => {
            let (slot, reply) = pending();
            work(reply);
            let outcome = slot.lock().unwrap().take();
            outcome.expect("answered at once")
        }
        _ => panic!("a presence call is the runner's"),
    }
}

#[test]
fn a_declared_presence_secret_without_a_backend_is_refused_before_a_check() {
    let plan = contract::compile(UNLOCKS).unwrap();
    let mut r = Runner::boot_stored(
        plan,
        Unlocks::default(),
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert!(r.store.presence_of("token").is_some());
    for (at_ms, button) in [(0., "one"), (10., "two")] {
        assert!(r.advance(at_ms).unwrap().is_empty());
        let kernel = r.kernel();
        let key = kernel.find_first_by_test_id(button).unwrap();
        let view = kernel.node_by_key(key).unwrap().id;
        r.dispatch(view, crate::Event::Press).unwrap();
        let requests = r.take_requests();
        let [unlock] = requests.as_slice() else {
            panic!("the press must issue one unlock");
        };
        let Dispatch::Run(Work::Now(work)) = r.native_work(&unlock.request) else {
            panic!("an unlock without a backend must answer immediately");
        };
        let outcome = work();
        let response: serde_json::Value = serde_json::from_str(&body(&outcome)).unwrap();
        assert_eq!(
            response,
            serde_json::json!({
                "error": "NotSupportedError",
                "message": "this device keeps no locked secret"
            })
        );
        assert!(r.device_holds().is_empty());
        assert!(r.take_presence_asks().is_empty());
        assert!(!r.store.locked("token"));
        r.fulfill(unlock.ticket, outcome).unwrap();
    }
}

fn body(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Response(r) => String::from_utf8_lossy(&r.body).into_owned(),
        other => panic!("{other:?}"),
    }
}

fn unavailable_presence(
    occupancy: Occupancy,
) -> (
    Runner<Source>,
    MemoryVault,
    Arc<Mutex<Option<&'static str>>>,
) {
    let mut memory = MemoryVault::default();
    let policy = crate::grants::parse(GRANTS)
        .unwrap()
        .presence()
        .next()
        .unwrap()
        .1;
    match occupancy {
        Occupancy::Plain => memory.put_plain("token", Some(b"id001")).unwrap(),
        Occupancy::Locked => {
            memory.add_locked("token", 1, &policy, b"id001").unwrap();
            memory
                .put_record("token", Some(b"locked user-presence optional"))
                .unwrap();
        }
        _ => unreachable!(),
    }
    let failure = Arc::new(Mutex::new(Some("generations")));
    let vault = crate::presence::tests::UnavailableVault {
        memory: memory.clone(),
        failure: failure.clone(),
    };
    let backend = Backend::new(Box::new(vault), vec![("token".into(), Some(policy))]);
    let mut plan = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 0);
    plan.node(NodeType::View as u8, None, None, 0, &[], &[], None);
    let mut runner = Runner::boot_stored(
        plan.finish().unwrap(),
        Source { ready: true },
        Kernel::with_monospace(),
        backend.snapshot_entries(true),
        Default::default(),
        "/",
    )
    .unwrap();
    runner.install_presence(backend, None);
    assert_eq!(runner.store.occupancy("token"), Some(Occupancy::Pending));
    (runner, memory, failure)
}

#[test]
fn presence_retry_deadline_finishes_an_idle_unlock_without_another_request() {
    for repeated_failure in [false, true] {
        let (mut r, vault, failure) = unavailable_presence(Occupancy::Locked);
        assert!(!r.has_timers(), "no authored timer can rescue this request");
        let unlock = Request::native(br#"{"presence":"unlock","name":"token"}"#.to_vec());
        let (slot, reply) = pending();
        let Dispatch::Run(Work::Later(work)) = r.native_work(&unlock) else {
            panic!("the unlock waits for reconciliation")
        };
        work(reply);
        assert!(r.device_holds().is_empty());
        let mut due = r
            .timer_due_ms()
            .expect("the pending probe must wake its host");
        assert_eq!(due, 1000.0);
        r.advance(due - 1.0).unwrap();
        assert!(r.device_holds().is_empty());
        if repeated_failure {
            r.advance(due).unwrap();
            assert!(r.device_holds().is_empty());
            let next = r
                .timer_due_ms()
                .expect("a failed retry must schedule another");
            assert!(next > due);
            due = next;
        }
        *failure.lock().unwrap() = None;
        r.advance(due).unwrap();
        assert_eq!(r.store.occupancy("token"), Some(Occupancy::Locked));
        assert_eq!(r.timer_due_ms(), None);
        assert_eq!(r.device_holds().len(), 1);
        let hold = r.device_holds()[0].clone();
        assert!(slot.lock().unwrap().is_none());
        r.answer_hold(hold.ticket, &HoldAnswer::Choice("allow".into()))
            .unwrap();
        assert_eq!(
            body(&slot.lock().unwrap().take().unwrap()),
            r#"{"value":"id001"}"#
        );
        assert_eq!(
            vault.memory().locked.values().collect::<Vec<_>>(),
            [&b"id001".to_vec()]
        );
        holds_no(&r, "id001");
    }
}

#[test]
fn presence_retry_deadline_publishes_recovered_occupancy_without_a_call() {
    for occupancy in [Occupancy::Plain, Occupancy::Locked] {
        let (mut r, _, failure) = unavailable_presence(occupancy);
        let due = r
            .timer_due_ms()
            .expect("reconciliation must wake an idle host");
        *failure.lock().unwrap() = None;
        let receipts = r.advance(due).unwrap();
        assert_eq!(receipts.len(), 1, "the recovered occupancy is committed");
        assert_eq!(r.store.occupancy("token"), Some(occupancy));
        assert_eq!(r.timer_due_ms(), None);
        assert!(
            r.device_holds().is_empty(),
            "reconciliation never authenticates"
        );
        if occupancy == Occupancy::Plain {
            assert_eq!(r.store.get("token"), Some("id001"));
        } else {
            holds_no(&r, "id001");
        }
    }
}

#[test]
fn presence_retry_deadline_retries_a_failed_forget_without_another_request() {
    let (mut r, vault, failure) = unavailable_presence(Occupancy::Locked);
    *failure.lock().unwrap() = None;
    r.advance(r.timer_due_ms().unwrap()).unwrap();
    *failure.lock().unwrap() = Some("delete");
    r.store.forget("token").unwrap();
    assert!(r.take_store_writes().is_empty());
    let due = r
        .timer_due_ms()
        .expect("a failed forget must wake its host");
    assert!(due > r.now_ms());
    r.advance(due).unwrap();
    assert!(!vault.memory().locked.is_empty());
    assert!(!vault.memory().records.is_empty());
    let next = r.timer_due_ms().expect("the queued forget retains a retry");
    assert!(
        next > due,
        "failed deletion must not cause an overdue wake loop"
    );
    *failure.lock().unwrap() = None;
    r.advance(next).unwrap();
    assert!(vault.memory().locked.is_empty());
    assert!(vault.memory().records.is_empty());
    assert_eq!(r.store.occupancy("token"), Some(Occupancy::Absent));
    assert_eq!(r.timer_due_ms(), None);
    assert!(r.device_holds().is_empty());
}

#[test]
fn presence_retry_deadline_waits_for_an_authenticated_read_before_replacing_its_item() {
    let (mut r, vault, failure) = unavailable_presence(Occupancy::Locked);
    *failure.lock().unwrap() = None;
    r.advance(r.timer_due_ms().unwrap()).unwrap();
    *failure.lock().unwrap() = Some("add");
    r.store.set("token", "id2").unwrap();
    assert!(r.take_store_writes().is_empty());
    let due = r
        .timer_due_ms()
        .expect("the refused write must wake its host");
    *failure.lock().unwrap() = None;
    let unlock = Request::native(br#"{"presence":"unlock","name":"token"}"#.to_vec());
    let (slot, reply) = pending();
    let Dispatch::Run(Work::Later(work)) = r.native_work(&unlock) else {
        panic!("the check waits for the person")
    };
    work(reply);
    let hold = r.device_holds()[0].clone();
    assert_eq!(
        r.timer_due_ms(),
        None,
        "a pending check suspends the write retry"
    );
    r.advance(due).unwrap();
    assert_eq!(
        vault.memory().locked.values().collect::<Vec<_>>(),
        [&b"id001".to_vec()]
    );
    assert!(slot.lock().unwrap().is_none());
    r.answer_hold(hold.ticket, &HoldAnswer::Choice("allow".into()))
        .unwrap();
    assert_eq!(
        body(&slot.lock().unwrap().take().unwrap()),
        r#"{"value":"id001"}"#
    );
    assert_eq!(
        r.timer_due_ms(),
        Some(due),
        "the finished read releases the retry"
    );
    r.advance(due).unwrap();
    assert_eq!(
        vault.memory().locked.values().collect::<Vec<_>>(),
        [&b"id2".to_vec()]
    );
    assert_eq!(r.timer_due_ms(), None);
    holds_no(&r, "id2");
}

#[test]
fn presence_retry_deadline_preserves_the_virtual_request_stop_when_recovery_asks_data() {
    struct RequestOnRecovery;
    impl DataSource for RequestOnRecovery {
        fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
            unreachable!("the fixture implements answer")
        }
        fn answer(&mut self, store: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
            Ok(if store.locked("token") {
                Answer::Now(Value::str("locked"))
            } else {
                Answer::Later(Request::get("https://example.test/recovered"))
            })
        }
        fn ready(&self) -> bool {
            true
        }
        fn grants(&self) -> &str {
            "secret.keep token user-presence optional\ndevice.local-auth purpose.lock\nnet.fetch https://example.test"
        }
    }
    let mut memory = MemoryVault::default();
    memory.put_plain("token", Some(b"id001")).unwrap();
    let failure = Arc::new(Mutex::new(Some("generations")));
    let vault = crate::presence::tests::UnavailableVault {
        memory,
        failure: failure.clone(),
    };
    let policy = crate::grants::parse(GRANTS)
        .unwrap()
        .presence()
        .next()
        .unwrap()
        .1;
    let backend = Backend::new(Box::new(vault), vec![("token".into(), Some(policy))]);
    let mut r = Runner::boot_stored(
        plan(),
        RequestOnRecovery,
        Kernel::with_monospace(),
        backend.snapshot_entries(true),
        Default::default(),
        "/",
    )
    .unwrap();
    r.install_presence(backend, None);
    assert!(r.take_requests().is_empty());
    let due = r.timer_due_ms().unwrap();
    *failure.lock().unwrap() = None;
    let advanced = r.advance_until_request(due);
    assert!(advanced.error.is_none(), "{:?}", advanced.error);
    assert!(advanced.stopped_on_request);
    assert_eq!(advanced.now_ms, due);
    assert_eq!(advanced.receipts.len(), 1);
    assert_eq!(r.take_requests().len(), 1);
    assert_eq!(r.store.occupancy("token"), Some(Occupancy::Plain));
    assert_eq!(r.timer_due_ms(), None);
}

/// Two mutations, each data code's `store.unlock` of `token`: fetch tickets
/// 1, 2, …; `aborted` is what the module's door said since the last take.
#[derive(Default)]
struct Unlocks {
    fetches: u64,
    aborted: Arc<Mutex<Vec<u64>>>,
}

impl DataSource for Unlocks {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        unreachable!("the fixture implements answer")
    }
    fn answer(&mut self, _: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
        self.fetches += 1;
        let mut request = Request::native(br#"{"presence":"unlock","name":"token"}"#.to_vec());
        request.fetch = Some(self.fetches);
        Ok(Answer::Later(request))
    }
    fn parse(
        &mut self,
        _: &mut Store,
        _: &str,
        _: &[Value],
        _: Outcome,
    ) -> Result<Answer, DataError> {
        Ok(Answer::Now(Value::Bool(true)))
    }
    fn take_aborted(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.aborted.lock().unwrap())
    }
    fn ready(&self) -> bool {
        true
    }
    fn grants(&self) -> &str {
        GRANTS
    }
}

const UNLOCKS: &str = r#"component App
  mutation first as shape bool
  mutation second as shape bool
  action one
    send first = unlock()
  action two
    send second = unlock()
  view
    column
      button press=one testId="one"
        text "One"
      button press=two testId="two"
        text "Two"
"#;

type Slot = Arc<Mutex<Option<Outcome>>>;
type UnlockSession = (Runner<Unlocks>, Arc<Mutex<Vec<u64>>>, [(u64, Slot); 2]);

/// A session whose `token` is locked, and its two unlocks pressed and
/// dispatched in order: each one's ticket and reply slot.
fn two_unlocks() -> UnlockSession {
    let vault = MemoryVault::default();
    vault.clone().put_plain("token", Some(b"id001")).unwrap();
    let policy = crate::grants::parse(GRANTS)
        .unwrap()
        .presence()
        .next()
        .unwrap()
        .1;
    let mut backend = Backend::new(Box::new(vault), vec![("token".into(), Some(policy))]);
    backend.enqueue("token", crate::presence::Op::Protect, None);
    backend.pump(&crate::presence::Env {
        can_lock: true,
        moves: true,
        now_ms: 0.,
        faults: crate::presence::Faults::NONE,
    });
    let source = Unlocks::default();
    let aborted = source.aborted.clone();
    let plan = contract::compile(UNLOCKS).expect("the fixture compiles");
    let snapshot = backend.snapshot_entries(true);
    let mut r = Runner::boot_stored(
        plan,
        source,
        Kernel::with_monospace(),
        snapshot,
        Default::default(),
        "/",
    )
    .unwrap();
    r.install_presence(backend, None);
    assert!(r.store.locked("token"));
    let calls = ["one", "two"].map(|id| {
        let k = r.kernel();
        let button = k.node_by_key(k.find_by_test_id(id)[0]).unwrap().id;
        r.dispatch(button, crate::Event::Press).unwrap();
        let out = r.take_requests().remove(0);
        let (slot, reply) = pending();
        let Dispatch::Run(Work::Later(work)) = r.native_work(&out.request) else {
            panic!("the unlock waits for the person")
        };
        work(reply);
        (out.ticket, slot)
    });
    (r, aborted, calls)
}

/// The app aborts fetch `fetch`, and the host answers its request aborted.
fn abort(r: &mut Runner<Unlocks>, aborted: &Mutex<Vec<u64>>, fetch: u64) -> u64 {
    aborted.lock().unwrap().push(fetch);
    assert!(r.collected_aborts());
    let (ticket, outcome) = r.take_request_refusal(false).expect("an answer is owed");
    r.fulfill(ticket, outcome).unwrap();
    ticket
}

#[test]
fn an_unlock_the_app_aborts_while_queued_leaves_its_queue_and_never_asks() {
    let (mut r, aborted, [(_, first), (second_ticket, second)]) = two_unlocks();
    let holds = r.device_holds();
    assert_eq!(holds.len(), 1, "one check at a time on a name");
    let hold = holds[0].clone();
    assert_eq!(abort(&mut r, &aborted, 2), second_ticket);
    r.answer_hold(hold.ticket, &HoldAnswer::Choice("allow".into()))
        .unwrap();
    assert_eq!(
        body(&first.lock().unwrap().take().unwrap()),
        r#"{"value":"id001"}"#
    );
    assert!(
        r.device_holds().is_empty(),
        "the aborted unlock asked: {:?}",
        r.device_holds()
    );
    assert!(!matches!(second.lock().unwrap().take(), Some(o) if body(&o).contains("value")));
    assert!(r
        .journal()
        .any(|l| l.contains("store unlock token: let go")));
}

#[test]
fn an_unlock_the_app_aborts_during_its_check_retires_the_ticket_and_frees_the_name() {
    let (mut r, aborted, [(first_ticket, first), (_, second)]) = two_unlocks();
    let hold = r.device_holds()[0].clone();
    assert_eq!(abort(&mut r, &aborted, 1), first_ticket);
    // The agent's ticket for the first is retired, and the next call on the
    // name is asked at once rather than behind an answer no one will give.
    let holds = r.device_holds().to_vec();
    assert_eq!(holds.len(), 1, "{holds:?}");
    assert_ne!(holds[0].ticket, hold.ticket);
    assert!(r
        .answer_hold(hold.ticket, &HoldAnswer::Choice("allow".into()))
        .is_err());
    r.answer_hold(holds[0].ticket, &HoldAnswer::Choice("allow".into()))
        .unwrap();
    assert_eq!(
        body(&second.lock().unwrap().take().unwrap()),
        r#"{"value":"id001"}"#
    );
    assert!(!matches!(first.lock().unwrap().take(), Some(o) if body(&o).contains("value")));
}

/// A launch the runner sees begin locked shows no declared source's kept answer and keeps none
/// of its replies (LLP 1162.000 D2), though the request names no secret.
#[test]
fn a_launch_that_begins_locked_keeps_and_seeds_no_declared_answer() {
    let source = "shape Note\n  title: string\n\nsource allNotes() as shape Note[]\n  url \"https://notes.example/notes\"\n\ncomponent App\n  resource list = allNotes() as shape Note[] else empty() keep\n  view\n    text \"a\"\n";
    let vault = locked_token();
    let kept = Value::list(vec![Value::record(vec![Value::str("Kept")])]);
    for locked in [false, true] {
        let (backend, mut snapshot) = reconciled(&vault);
        if !locked {
            snapshot.retain(|(name, _)| !name.starts_with(Store::PRESENCE));
        }
        let plan = contract::compile(source).unwrap();
        let key = super::kept_declared::request_key(&plan, 0, &[]).unwrap();
        let image = vec![(kept::kept_name("list"), kept::encode(&[key], &kept))];
        let mut r = Runner::boot_fresh_with_delivery_linked(
            KeptSource::selection(),
            plan,
            KeptSource(image),
            Kernel::with_monospace(),
            snapshot,
            Default::default(),
            Default::default(),
            "/",
        )
        .unwrap();
        r.install_presence(backend, None);
        assert_eq!(r.store.opened_locked(), locked);
        let shown = r.resource("list").cloned();
        assert_eq!(
            shown,
            Some(if locked {
                Value::list(vec![])
            } else {
                kept.clone()
            }),
            "locked {locked}"
        );
        r.take_kept_writes();
        r.take_requests();
        let (_, ticket) = r
            .in_flight()
            .into_iter()
            .find(|(n, _)| n == "list")
            .unwrap();
        let reply = Outcome::Response(crate::Response {
            status: 200,
            headers: vec![],
            body: br#"[{"title":"Fresh"}]"#.to_vec(),
        });
        r.fulfill(ticket, reply).unwrap();
        assert_eq!(r.take_kept_writes(), !locked, "locked {locked}");
    }
}

/// A vault whose `token` is kept locked behind user presence.
fn locked_token() -> MemoryVault {
    let vault = MemoryVault::default();
    vault.clone().put_plain("token", Some(b"id001")).unwrap();
    let presence = crate::grants::parse(GRANTS)
        .unwrap()
        .presence()
        .next()
        .map(|(_, p)| p);
    let mut backend = Backend::new(Box::new(vault.clone()), vec![("token".into(), presence)]);
    backend.enqueue("token", crate::presence::Op::Protect, Some(1));
    backend.pump(&crate::presence::Env {
        can_lock: true,
        moves: true,
        now_ms: 0.,
        faults: crate::presence::Faults::NONE,
    });
    vault
}

/// A launch that begins locked shows no kept answer, and still forgets the entry an earlier
/// build kept for an account-scoped row (a literal `Authorization` header): the image the host
/// takes next holds the public entry beside it, as it was, and not the account's. A locked
/// launch whose image holds the public entry alone holds it too, so that the image a write to
/// forget another plan's obsolete entry (`session`, in the snapshot) replaces keeps it, and the
/// next launch, unlocked, shows it.
#[test]
fn a_locked_launch_scrubs_an_account_entry_from_the_kept_image() {
    let source = "shape Note\n  title: string\n\nsource mine() as shape Note[]\n  url \"https://notes.example/mine\"\n  header \"Authorization\" \"Bearer test\"\n\nsource everyone() as shape Note[]\n  url \"https://notes.example/everyone\"\n\ncomponent App\n  resource list = mine() as shape Note[] else empty() keep\n  resource shared = everyone() as shape Note[] else empty() keep\n  view\n    text \"a\"\n";
    let plan = contract::compile(source).unwrap();
    let scoped: Vec<_> = (plan.resource_sources().iter())
        .map(|source| source.account_scoped())
        .collect();
    assert_eq!(scoped, [true, false]);
    let entry = |name: &str, i: usize, title: &str| {
        let key = super::kept_declared::request_key(&plan, i, &[]).unwrap();
        let value = Value::list(vec![Value::record(vec![Value::str(title)])]);
        (kept::kept_name(name), kept::encode(&[key], &value))
    };
    let (account, public) = (entry("list", 0, "Account A"), entry("shared", 1, "Shared"));
    let shared = Value::list(vec![Value::record(vec![Value::str("Shared")])]);
    let vault = locked_token();
    // A launch over `image`, locked or not, with the snapshot's obsolete `session` entry or
    // without it: whether the host takes a new image, and the entries that image holds.
    let launch = |image: Vec<(String, Vec<u8>)>, locked: bool, obsolete: bool| {
        let (backend, mut snapshot) = reconciled(&vault);
        snapshot.retain(|(name, _)| {
            (locked || !name.starts_with(Store::PRESENCE))
                && (obsolete || !name.starts_with(Store::KEPT))
        });
        let mut r = Runner::boot_fresh_with_delivery_linked(
            KeptSource::selection(),
            plan.clone(),
            KeptSource(image),
            Kernel::with_monospace(),
            snapshot,
            Default::default(),
            Default::default(),
            "/",
        )
        .unwrap();
        r.install_presence(backend, None);
        assert_eq!(r.store.opened_locked(), locked);
        let empty = Value::list(vec![]);
        let shown = [&empty, if locked { &empty } else { &shared }];
        for (name, shown) in ["list", "shared"].into_iter().zip(shown) {
            assert_eq!(r.resource(name), Some(shown), "{name}, locked {locked}");
        }
        let replaced = r.take_kept_writes();
        let kept: Vec<_> = (r.kept_entries())
            .map(|(name, bytes)| (name.to_string(), bytes.to_vec()))
            .collect();
        (replaced, kept)
    };
    for obsolete in [true, false] {
        assert_eq!(
            launch(vec![account.clone(), public.clone()], true, obsolete),
            (true, vec![public.clone()]),
            "the account's entry leaves the image; the public one stays (obsolete {obsolete})"
        );
        let (replaced, image) = launch(vec![public.clone()], true, obsolete);
        assert_eq!(
            (replaced, &image),
            (obsolete, &vec![public.clone()]),
            "a public-only image is held, unshown"
        );
        // The image the host took is the next launch's, and that launch, unlocked, shows it.
        assert_eq!(launch(image, false, false), (false, vec![public.clone()]));
    }
}

/// A source that selects the declared kept path and holds the host's image until the boot takes
/// it.
struct KeptSource(Vec<(String, Vec<u8>)>);

impl DataSource for KeptSource {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }

    fn grants(&self) -> &str {
        GRANTS
    }
}

impl KeptSource {
    fn selection() -> crate::RunnerSelection<Self> {
        crate::RunnerSelection::from(crate::RunnerLinks::ALL).with_kept_entry(Some(
            crate::KeptEntry::linked(|s| std::mem::take(&mut s.0), |_, _| false),
        ))
    }
}
