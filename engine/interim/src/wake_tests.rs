use super::{app_sources_catalogue::AppSources, completion_identity::resource_plan, *};
use exact_kernel::ViewId;
use exact_runner::presence::{Backend, MemoryVault, Op, Policy, Presence};

const COMPLETION: &str = include_str!("../../api/tests/completions/app.contract");
const KEYED: &str = include_str!("../../api/tests/completions/keyed.contract");
const SCROLL: &str = r#"component App
  state count = 0
  action add
    count = count + 1
  view
    column
      button "Add" press=add testId="add"
      scroll overflow="auto" width=64 height=32 testId="scroll"
        text "sendMIDI requestMIDIAccess startActivity" height=128
"#;

fn boot<D: DataSource>(plan: &Plan, data: D) -> Runner<D> {
    Runner::boot(
        Plan::decode(&plan.encode()).unwrap(),
        data,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap()
}

fn node<D: DataSource>(runner: &Runner<D>, id: &str) -> ViewId {
    let kernel = runner.kernel();
    kernel
        .node_by_key(kernel.find_first_by_test_id(id).unwrap())
        .unwrap()
        .id
}

fn deadline_contract(clockless: bool, due: Option<f64>) -> Result<(), f64> {
    match (clockless, due) {
        (true, Some(at)) => Err(at),
        _ => Ok(()),
    }
}

fn witness<D: DataSource>(
    plan: &Plan,
    runner: &Runner<D>,
    expected: f64,
    omit: impl FnOnce(&mut Plan),
) {
    let due = runner.timer_due_ms();
    assert_eq!(
        due,
        Some(expected),
        "the runner must produce the source's deadline"
    );
    assert_eq!(deadline_contract(never_wakes(plan), due), Ok(()));
    // Remove only the declaration the classifier sees. The runner still uses the real plan.
    let mut seed = plan.clone();
    omit(&mut seed);
    assert_eq!(deadline_contract(never_wakes(&seed), due), Err(expected));
}

#[test]
fn mutation_then_requires_a_clock() {
    let plan = contract::compile(
        r#"source write() as shape number
  url "https://fixture.example/write"
  method "POST"
component App
  state done = false
  mutation saved as shape number then finish
  action save
    send saved = write()
  action finish
    done = true
  view
    button "Save" press=save testId="save"
"#,
    )
    .unwrap();
    let mut runner = boot(&plan, ());
    runner.dispatch(node(&runner, "save"), Raw::Press).unwrap();
    let [work] = runner.take_requests().try_into().unwrap();
    assert_eq!(runner.timer_due_ms(), None);
    runner
        .fulfill(
            work.ticket,
            Outcome::Response(Response {
                status: 200,
                headers: vec![],
                body: b"1".to_vec(),
            }),
        )
        .unwrap();
    witness(&plan, &runner, 0., |seed| seed.mutations[0].then = None);
}

#[test]
fn change_action_holds_the_arriving_input() {
    let plan = contract::compile(
        r#"component App
  state changes = 0
  state tapped = false
  action changed
    changes = changes + 1
  action tap
    tapped = true
  task onMount key=1
    change(changed)
  view
    button "Tap" press=tap testId="tap"
"#,
    )
    .unwrap();
    let mut runner = boot(&plan, ());
    assert_eq!(runner.timer_due_ms(), Some(0.));
    let first = runner.dispatch_at(node(&runner, "tap"), Raw::Press, 100.);
    assert!(first.needs_apply && first.error.is_none());
    assert_eq!(first.receipts.len(), 1);
    assert_eq!(runner.slot("tapped"), Some(&Value::Bool(false)));
    witness(&plan, &runner, 100., |seed| seed.timers.clear());
    let finished = runner.advance_timed(100.);
    assert!(finished.error.is_none());
    assert_eq!(runner.slot("tapped"), Some(&Value::Bool(true)));
    assert_eq!(runner.timer_due_ms(), None);
}

struct ReplyNow<C>(std::marker::PhantomData<C>);

impl<C> DataSource for ReplyNow<C> {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        assert_eq!((source, args), ("reply", [Value::Bool(true)].as_slice()));
        Ok(Value::Bool(true))
    }
}

impl<C> TicketHistory for ReplyNow<C> {
    fn finished_ticket(&mut self, _: Ticket, _: Verdict) {}
    fn ticket_verdict(&self, _: Ticket) -> Option<Verdict> {
        None
    }
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool {
        false
    }
    #[cfg(exact_app_calls)]
    fn visit_ticket(&self) {}
}

impl<C: ClockStorage> Answering for ReplyNow<C> {
    const CALLS: bool = false;
    type Clock = C;
    fn fresh() -> Self {
        Self(std::marker::PhantomData)
    }
    fn issued(&mut self, _: &RequestOut, _: &Capability) -> bool {
        unreachable!("the fixture answers synchronously")
    }
    fn released(&mut self) -> Vec<Call<Capability>> {
        vec![]
    }
    fn land(&mut self, _: &Plan, _: Ticket, _: Reply) -> Result<Outcome, String> {
        unreachable!("the fixture answers synchronously")
    }
    fn wrote(_: &mut Runner<Self>, _: &mut Vec<Write>) {}
}

fn resume_held_press<C: ClockStorage>(development: bool, arrival: f64) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../runner/tests/fixtures/held_reply_cycle.contract");
    let mut engine = if development {
        Calling::<ReplyNow<C>>::from_app(&fixture, 7)
    } else {
        let plan = contract::compile_path(&fixture).unwrap().encode();
        Calling::<ReplyNow<C>>::new(
            &plan,
            7,
            Box::new(PlatformMeasure),
            DEFAULT_VIEWPORT,
            Links::ALL,
        )
    }
    .unwrap();
    engine.open("/").unwrap();
    let runner = engine.runner.as_mut().unwrap();
    let target = node(runner, "go");
    // Ordinary posted presses use direct dispatch. Start the timed arrival at
    // the runner seam and let the host-facing clock finish its held input.
    let first = runner.dispatch_at(target, Raw::Press, arrival);
    assert!(first.needs_apply && first.error.is_none());
    assert_eq!(first.receipts.len(), 1);
    let before = engine.next_turn_index();
    let queued = if C::SELECTED {
        let arm = engine.armed_deadline().unwrap();
        engine.post_deadline(arm, 0.0)
    } else {
        engine.post(Event::Clock { by_ms: Some(0.0) })
    };
    assert_eq!(queued, Verdict::Queued);
    let started = std::time::Instant::now();
    let verdict = engine.run();
    let runner = engine.runner.as_ref().unwrap();
    let limit = exact_runner::TIMER_FIRE_LIMIT;
    assert_eq!(
        verdict,
        Verdict::CommitRefused,
        "arrival {arrival}, {} steps, fires={:?}, hits={:?}",
        engine.next_turn_index() - before,
        runner.slot("fires"),
        runner.slot("hits")
    );
    let last = engine.turns(0).pop().unwrap();
    assert_eq!(last.verdict, verdict);
    if development {
        assert_eq!(
            engine.detail(last.index).unwrap().refusal,
            Some(format!("TimerFireLimit {{ limit: {limit} }}"))
        );
    }
    assert_eq!(runner.slot("fires"), Some(&Value::Number(limit as f64)));
    assert_eq!(runner.slot("hits"), Some(&Value::Number(1.0)));
    assert_eq!(runner.slot("pressAt"), Some(&Value::Number(arrival)));
    assert_eq!(runner.slot("afterPress"), Some(&Value::Bool(false)));
    assert_eq!(engine.next_turn_index() - before, limit as u64);
    assert_eq!(engine.run(), Verdict::Idle);
    assert_eq!(engine.post(Event::Press { node: target }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.runner.as_ref().unwrap().slot("hits"),
        Some(&Value::Number(2.0))
    );
    eprintln!(
        "{} {} clock at arrival {arrival}: {limit} steps, one held press and one posted press in {:?}",
        if development {
            "development"
        } else {
            "release"
        },
        if C::SELECTED { "captured" } else { "posted" },
        started.elapsed()
    );
}

#[test]
fn interim_stops_a_posted_clock_at_a_held_arrivals_due_fire_limit() {
    resume_held_press::<Clockless>(true, 1.);
}

#[test]
fn interim_stops_a_posted_clock_at_a_held_arrivals_due_fire_limit_in_release() {
    resume_held_press::<Clockless>(false, 100.);
}

#[test]
fn interim_stops_a_captured_clock_at_a_held_arrivals_due_fire_limit() {
    resume_held_press::<ClockArm>(true, 1.);
}

#[test]
fn interim_stops_a_captured_clock_at_a_held_arrivals_due_fire_limit_in_release() {
    resume_held_press::<ClockArm>(false, 100.);
}

struct TimerAnswer;

impl DataSource for TimerAnswer {
    fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(name.into()))
    }

    fn answer(
        &mut self,
        _: &mut exact_runner::Store,
        _: &str,
        _: &[Value],
    ) -> Result<exact_runner::Answer, DataError> {
        Ok(exact_runner::Answer::Later(
            exact_runner::Request::continuation(1).due(250),
        ))
    }
}

#[test]
fn an_opaque_app_source_can_arm_a_data_timer() {
    let declared = resource_plan(1);
    let mut plan = declared.clone();
    plan.fetches.clear();
    for with_signature in [true, false] {
        if !with_signature {
            plan.sources.clear();
        }
        let mut runner = boot(&plan, TimerAnswer);
        assert!(
            runner.take_requests().is_empty(),
            "the data timer holds its request"
        );
        assert_eq!(runner.data_timer_due_ms(), Some(250.));
        witness(&plan, &runner, 250., |seed| {
            seed.sources.clone_from(&declared.sources);
            seed.fetches.clone_from(&declared.fetches);
        });
    }

    // The app carrier answers through its completion door in production.
    plan.sources = declared.sources;
    let mut engine = Calling::<AppSources>::from_plan_inputs::<false>(
        &plan.encode(),
        7,
        Box::new(PlatformMeasure),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.open("/").unwrap();
    quiet(&engine, "app source boot");
    let [call] = engine.take_calls().try_into().unwrap();
    let reply = Reply::Called(Ok(Value::Number(9.).to_bytes()));
    assert_eq!(
        engine.deliver(&call.capability, reply.clone()),
        Verdict::Accepted
    );
    quiet(&engine, "app reply");
    assert_eq!(engine.deliver(&call.capability, reply), Verdict::Consumed);
    quiet(&engine, "duplicate app reply");
}

#[test]
fn a_presence_retry_has_a_deadline_on_an_idle_plan() {
    let mut plan = resource_plan(1);
    // The baked reader is the plan's evidence of store access. The actual
    // presence grant and backend are supplied separately by the host.
    plan.resources[0].reader = true;
    for fail in [false, true] {
        let vault = MemoryVault::default();
        let presence = Presence {
            policy: Policy::UserPresence,
            optional: false,
            words: vec![],
        };
        let mut backend = Backend::new(
            Box::new(vault.clone()),
            vec![("token".into(), Some(presence))],
        );
        let mut runner = Runner::boot_stored(
            Plan::decode(&plan.encode()).unwrap(),
            (),
            Kernel::with_monospace(),
            backend.snapshot_entries(true),
            Default::default(),
            "/",
        )
        .unwrap();
        if fail {
            runner.faults().arm("exact-presence:set", Some(1)).unwrap();
        }
        assert!(backend.enqueue("token", Op::Write(Some(b"fixture".to_vec())), None));
        runner.install_presence(backend, None);
        if fail {
            assert!(vault.memory().locked.is_empty());
            witness(&plan, &runner, 1000., |seed| {
                seed.resources[0].reader = false
            });
            let retry = runner.advance_timed(1000.);
            assert!(retry.error.is_none());
        }
        assert_eq!(vault.memory().locked.len(), 1);
        assert_eq!(runner.timer_due_ms(), None);
    }
}

struct PlatformMeasure;
impl Platform for PlatformMeasure {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

fn quiet<S: Answering>(engine: &Interim<S>, step: &str) {
    assert_eq!(
        engine.runner.as_ref().unwrap().timer_due_ms(),
        None,
        "{step}",
    );
}

type ClocklessHost = Interim<CapturedInputs<false, false>>;

fn open(plan: &Plan) -> ClocklessHost {
    assert!(never_wakes(plan), "the quiet fixture must be admitted");
    let mut engine = ClocklessHost::from_captured_plan::<true>(
        &plan.encode(),
        7,
        Box::new(PlatformMeasure),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.open("/").unwrap();
    quiet(&engine, "open");
    engine
}

fn post(engine: &mut ClocklessHost, event: Event, expected: Verdict) {
    assert_eq!(engine.post(event.clone()), Verdict::Queued);
    quiet(engine, "post");
    assert_eq!(engine.run(), expected, "{event:?}");
    quiet(engine, "run");
}

fn press(engine: &mut ClocklessHost, id: &str, expected: Verdict) {
    let node = node(engine.runner.as_ref().unwrap(), id);
    post(engine, Event::Press { node }, expected);
}

fn reply(engine: &mut ClocklessHost, cap: &Capability, body: &[u8], expected: Verdict) {
    let answer = Reply::Response {
        status: 200,
        headers: vec![],
        body: body.to_vec(),
    };
    assert_eq!(engine.deliver(cap, answer), expected);
    quiet(engine, "resource reply");
}

#[test]
fn completion_orders_leave_no_deadline_for_clockless_plans() {
    let plan = contract::compile(COMPLETION).unwrap();
    let mut engine = open(&plan);
    let [first] = engine.take_work().try_into().unwrap();
    quiet(&engine, "take first");
    let field = node(engine.runner.as_ref().unwrap(), "field");
    for text in ["first", "second"] {
        post(
            &mut engine,
            Event::Text {
                node: field,
                text: text.into(),
            },
            Verdict::Accepted,
        );
    }
    let mut other = ClocklessHost::from_captured_plan::<true>(
        &plan.encode(),
        8,
        Box::new(PlatformMeasure),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    other.open("/").unwrap();
    quiet(&other, "open another session");
    let [foreign] = other.take_work().try_into().unwrap();
    quiet(&other, "take foreign work");
    reply(
        &mut engine,
        &foreign.capability,
        br#"{"value":9}"#,
        Verdict::WrongSession,
    );
    let before = engine.walk().unwrap();
    press(&mut engine, "abort", Verdict::CommitRefused);
    assert_eq!(engine.walk().unwrap(), before);
    assert!(engine.take_work().is_empty());
    assert!(engine.take_cancelled().is_empty());
    quiet(&engine, "the abort released and cancelled no work");
    reply(
        &mut engine,
        &first.capability,
        br#"{"value":3}"#,
        Verdict::Accepted,
    );
    reply(
        &mut engine,
        &first.capability,
        br#"{"value":9}"#,
        Verdict::Consumed,
    );
    press(&mut engine, "change", Verdict::Accepted);
    let [stale] = engine.take_work().try_into().unwrap();
    quiet(&engine, "take stale");
    press(&mut engine, "change", Verdict::Accepted);
    let [latest] = engine.take_work().try_into().unwrap();
    quiet(&engine, "take replacement");
    reply(
        &mut engine,
        &stale.capability,
        br#"{"value":9}"#,
        Verdict::Cancelled,
    );
    reply(
        &mut engine,
        &latest.capability,
        br#"{"value":4}"#,
        Verdict::Accepted,
    );
    press(&mut engine, "add", Verdict::Accepted);

    let mut engine = open(&contract::compile(KEYED).unwrap());
    let [retired] = engine.take_work().try_into().unwrap();
    quiet(&engine, "take retiring row");
    press(&mut engine, "hide", Verdict::Accepted);
    reply(&mut engine, &retired.capability, b"9", Verdict::Cancelled);
    press(&mut engine, "show", Verdict::Accepted);
    let [replacement] = engine.take_work().try_into().unwrap();
    quiet(&engine, "take remounted row");
    reply(
        &mut engine,
        &replacement.capability,
        b"9",
        Verdict::Accepted,
    );

    let mut engine = open(&contract::compile(SCROLL).unwrap());
    let scroll = node(engine.runner.as_ref().unwrap(), "scroll");
    post(
        &mut engine,
        Event::Scroll {
            node: scroll,
            motion: ScrollMotion::By(10.),
            position: None,
        },
        Verdict::Accepted,
    );
    let turns = engine.turns(0);
    let Some(Turn {
        cause:
            Cause::Event(Event::Scroll {
                position: Some(position),
                ..
            }),
        ..
    }) = turns.last()
    else {
        panic!("the scroll turn must publish its position")
    };
    assert_eq!(position.offset, 10.);
    press(&mut engine, "add", Verdict::Accepted);
    let frame = engine.runner.as_mut().unwrap().frame(16.);
    assert!(frame.error.is_none());
    assert!(frame.receipts.is_empty());
    quiet(&engine, "frame");
}

#[test]
fn generated_completion_plans_leave_no_deadline() {
    for retained in [8, 64] {
        let mut engine = open(&resource_plan(retained));
        let work = engine.take_work();
        assert_eq!(work.len(), retained);
        quiet(&engine, "take generated work");
        let mut refused = work[0].capability.clone();
        refused.owner += 1;
        reply(&mut engine, &refused, b"9", Verdict::OwnerGone);
        for row in work.iter().rev() {
            reply(&mut engine, &row.capability, b"9", Verdict::Accepted);
        }
        reply(&mut engine, &work[0].capability, b"9", Verdict::Consumed);
        println!("generated resources: {retained} replies accepted");
    }
}

#[test]
fn delivered_product_plans_report_clock_selection() {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    for (app, expected, reason) in [
        ("hello", true, "no due source"),
        ("notes", true, "declared HTTP and a mutation without then"),
        ("apple-images", true, "declared HTTP"),
        ("apple-navigation", true, "no due source"),
        ("apple-list", false, "debounce task and loaded then"),
        ("web-fixture", false, "feed task on /live"),
    ] {
        let path = apps.join(app).join("app.contract");
        let plan = if app == "web-fixture" {
            contract::compile_path_mapped_with_omissions(&path, false)
                .unwrap()
                .0
        } else {
            contract::compile_path_mapped(&path).unwrap().0
        };
        let plan = Plan::decode(&plan.encode()).unwrap();
        assert_eq!(never_wakes(&plan), expected, "{app}: {reason}");
        println!("{app}: never_wakes={expected}; {reason}");
    }
}
