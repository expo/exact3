use super::{Fixture, Schedule, Step, Trace, mark, result};
use exact_core_engine::{CoreEngine, HostInputs, never_wakes};
use exact_engine_api::{
    Acknowledgement, Cause, DEFAULT_VIEWPORT, Deadlines, Engine, Event, Metrics, Node, Platform,
    Reply, ShownIdentity, ShownInputs, StyledPlatform, Turn, Verdict, Viewport,
};
use exact_plan::{Plan, builder::PlanBuilder, generated::SourcesId};
use exact_scene::{Snapshot, Text};
use std::{cell::Cell, collections::VecDeque, rc::Rc};

#[path = "owner_pause.rs"]
mod owner_pause;

type Timed = CoreEngine;
type Quiet = CoreEngine;
const SESSION: u64 = 7;

fn fixture_reply() -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"{"enabled":true}"#.to_vec(),
    }
}

struct TextMetrics;
impl Platform for TextMetrics {
    fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: text.chars().count() as f32 * size,
            height: size,
            baseline: size,
        }
    }
}
impl StyledPlatform for TextMetrics {
    fn measure(&self, request: &exact_scene::text::Measurement<'_>) -> Metrics {
        let text: String = request.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = request.runs.first().map_or(16., |run| run.style.font_size);
        <Self as Platform>::measure(self, &text, size, f32::INFINITY)
    }
}

fn plan(fixture: Fixture) -> Plan {
    let source = match fixture {
        Fixture::Timer => include_str!("timer.contract"),
        Fixture::Reply => include_str!("reply.contract"),
        Fixture::Resize => include_str!("resize.contract"),
        Fixture::Polls => include_str!("polls.contract"),
        Fixture::Tied => include_str!("tied.contract"),
        Fixture::Clockless => include_str!("clockless.contract"),
    };
    let mut plan = compile(source);
    if fixture == Fixture::Polls {
        let mut builder = PlanBuilder::from_plan(plan.clone());
        for (source, period) in [("readEarly", 5), ("readLate", 8)] {
            let index = plan
                .sources
                .iter()
                .position(|row| plan.str(row.name) == source)
                .unwrap();
            builder.module(
                SourcesId(index.try_into().unwrap()),
                ("fixture", "@fixture/meters"),
                source,
                false,
                true,
                "always",
                "",
                &format!(r#"{{"takes":[],"default":{{"timestamp":0,"marker":{period}}},"poll":{{"option":"period","default":{period}}},"samples":{{"rate":1000}}}}"#),
            );
        }
        plan = builder.finish().expect("build two polled sources");
    }
    plan
}

fn compile(source: &str) -> Plan {
    let file = contract_syntax::parse(source).expect("parse ordering fixture");
    let checked = contract_types::check(&file, contract_lower::tags::style)
        .expect("typecheck ordering fixture");
    let analysis = contract_analyze::check(&checked).expect("analyze ordering fixture");
    contract_lower::lower(&checked, &analysis, None).expect("lower ordering fixture")
}

fn present(engine: &mut impl Engine, shown: &mut Snapshot) {
    if let Some(revision) = engine.take_revision().expect("take fixture publication") {
        let header = revision.header;
        shown.apply(&revision).expect("apply fixture publication");
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(
                header.session,
                header.revision,
                header.generation
            )),
            Verdict::Accepted,
        );
    }
}

fn text(shown: &Snapshot) -> String {
    let texts: Vec<_> = shown
        .reading_order()
        .into_iter()
        .filter_map(|node| shown.row::<Text>(node).map(|(_, text)| text.as_str()))
        .filter(|text| !matches!(*text, "first" | "second"))
        .collect();
    let [only] = texts.as_slice() else {
        panic!("one visible fixture state: {texts:?}")
    };
    (*only).to_owned()
}

struct Probe<E> {
    engine: E,
    shown: Snapshot,
    queued: VecDeque<(&'static str, Node)>,
    next: u64,
    journal: Vec<Turn>,
    trace: Trace,
}

impl<E: Engine> Probe<E> {
    fn new(mut engine: E) -> Self {
        assert_eq!(engine.open("/").expect("open fixture"), "/");
        let next = engine.turns(0).len() as u64;
        Self {
            engine,
            shown: Snapshot::default(),
            queued: VecDeque::new(),
            next,
            journal: Vec::new(),
            trace: Vec::new(),
        }
    }

    fn show(&mut self) {
        present(&mut self.engine, &mut self.shown);
    }

    fn node(&self, id: &str) -> Node {
        self.shown
            .reading_order()
            .into_iter()
            .find(|&node| {
                self.shown.takes_input(node) && self.shown.name(node).as_deref() == Some(id)
            })
            .expect("fixture button is shown")
    }

    fn raw(&mut self, id: &'static str) {
        let node = self.node(id);
        let verdict = self.engine.post(Event::Press { node });
        self.admission(id, node, verdict);
    }

    fn admission(&mut self, id: &'static str, node: Node, verdict: Verdict) {
        if verdict == Verdict::Queued {
            self.queued.push_back((id, node));
        }
        self.trace.push(result(id, verdict));
        self.collect();
    }

    fn collect(&mut self) {
        for turn in self.engine.turns(self.next) {
            self.next += 1;
            assert_eq!(turn.index + 1, self.next, "journal order");
            for write in &turn.writes {
                self.trace.push(mark(&write.slot, &write.value));
            }
            let input = match &turn.cause {
                Cause::Event(Event::Shown { input, .. }) => Some(input.as_ref()),
                Cause::Event(event) => Some(event),
                Cause::Deliver(_) | Cause::ClockFired(_) => None,
                Cause::Open(_) | Cause::Edit(_) => panic!("unexpected fixture turn: {turn:?}"),
            };
            if let Some(Event::Press { node }) = input {
                let (id, expected) = self
                    .queued
                    .pop_front()
                    .expect("result for an admitted press");
                assert_eq!(*node, expected, "FIFO target");
                self.trace.push(result(id, turn.verdict));
            }
            self.journal.push(turn);
        }
    }

    fn run_inputs(&mut self) {
        for _ in 0..=16 {
            let before = self.journal.len();
            let verdict = self.engine.run();
            self.collect();
            if verdict == Verdict::Idle {
                assert!(
                    self.queued.is_empty(),
                    "every admitted input received a result"
                );
                return;
            }
            let turns = &self.journal[before..];
            assert!(!turns.is_empty(), "a non-idle run records its turn");
            if let [turn] = turns
                && matches!(turn.cause, Cause::Event(_))
            {
                assert_eq!(turn.verdict, verdict, "input's own verdict");
            }
            self.show();
        }
        panic!("fixture input did not settle");
    }
}

impl Probe<Timed> {
    fn shown(&mut self, id: &'static str, identity: ShownIdentity) {
        let node = self.node(id);
        let verdict = self.engine.post_shown(
            identity,
            self.shown.header.revision,
            self.shown.item(node).unwrap().node.generation,
            Event::Press { node },
        );
        self.admission(id, node, verdict);
    }

    fn finish_wakes(&mut self, horizon: f64) {
        for _ in 0..=16 {
            let Some(deadline) = self
                .engine
                .deadline()
                .filter(|deadline| deadline.at_ms <= horizon)
            else {
                return;
            };
            let arm = self.engine.armed_deadline().expect("capture due wake");
            assert_eq!(arm.time, deadline);
            assert_eq!(self.engine.post_deadline(arm, horizon), Verdict::Queued);
            assert_eq!(self.engine.run(), Verdict::Accepted);
            self.collect();
            self.show();
        }
        panic!("fixture deadline did not settle");
    }

    fn replay_first(&mut self, plan: &Plan) {
        let clock: Vec<_> = self
            .journal
            .iter()
            .filter_map(|turn| {
                if let Cause::ClockFired(firing) = &turn.cause {
                    (!turn.writes.is_empty()).then_some((turn, firing))
                } else {
                    None
                }
            })
            .collect();
        let [(first, first_firing), (second, second_firing)] = clock.as_slice() else {
            panic!("two separately journaled handlers: {clock:?}");
        };
        assert_eq!(first_firing.step.unwrap().scheduled_ms, Some(5.));
        assert_eq!(second_firing.step.unwrap().scheduled_ms, Some(5.));
        let mut fresh = Probe::new(timed(plan));
        assert_eq!(
            fresh.engine.replay_clock_step(first_firing),
            Verdict::Accepted
        );
        fresh.collect();
        fresh.show();
        assert_eq!(fresh.journal, [(*first).clone()]);
        self.trace.push(mark("prefix", text(&fresh.shown)));
        assert_eq!(
            fresh.engine.replay_clock_step(second_firing),
            Verdict::Accepted
        );
        fresh.collect();
        fresh.show();
        assert_eq!(fresh.journal, [(*first).clone(), (*second).clone()]);
        assert_eq!(text(&fresh.shown), text(&self.shown));
    }

    fn replay_journal(&self, plan: &Plan) {
        let mut fresh = Probe::new(timed(plan));
        fresh.show();
        for turn in &self.journal {
            let verdict = match &turn.cause {
                Cause::ClockFired(firing) => fresh.engine.replay_clock_step(firing),
                Cause::Deliver(ticket) => {
                    let work = fresh
                        .engine
                        .take_work()
                        .into_iter()
                        .find(|work| Timed::info(&work.capability).ticket == *ticket)
                        .expect("the replay released the reply's ticket");
                    fresh
                        .engine
                        .replay_delivery(&work.capability, fixture_reply(), turn.arrival)
                }
                Cause::Event(event) => fresh.engine.replay_event(event.clone(), turn.arrival),
                Cause::Open(_) | Cause::Edit(_) => panic!("unexpected ordering turn {turn:?}"),
            };
            assert_eq!(verdict, turn.verdict, "replaying {turn:?}");
            fresh.show();
        }
        assert_eq!(fresh.engine.turns(fresh.next), self.journal);
        assert_eq!(text(&fresh.shown), text(&self.shown));
    }
}

fn timed(plan: &Plan) -> Timed {
    CoreEngine::new(
        plan,
        SESSION,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(TextMetrics),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .expect("select timed engine")
}

fn settable_clock(engine: &mut impl Deadlines) -> Rc<Cell<f64>> {
    let time = Rc::new(Cell::new(0.));
    let read = time.clone();
    assert_eq!(
        engine.live_clock(Box::new(move || read.get())),
        Verdict::Accepted
    );
    time
}

#[test]
fn an_untimed_post_after_idling_queues_behind_the_due_timer() {
    let plan = plan(Fixture::Timer);
    for shown in [false, true] {
        let run = |arrival: Option<f64>| {
            let mut probe = Probe::new(timed(&plan));
            let time = settable_clock(&mut probe.engine);
            probe.show();
            time.set(8.);
            if let Some(arrival) = arrival {
                let node = probe.node("first");
                let press = Event::Press { node };
                let verdict = if shown {
                    let identity = probe.engine.shown_identity();
                    let revision = probe.shown.header.revision;
                    let generation = probe.shown.item(node).unwrap().node.generation;
                    probe
                        .engine
                        .post_shown_at(identity, revision, generation, press, arrival)
                } else {
                    probe.engine.post_at(press, arrival)
                };
                probe.admission("first", node, verdict);
            } else if shown {
                let identity = probe.engine.shown_identity();
                probe.shown("first", identity);
            } else {
                probe.raw("first");
            }
            probe.run_inputs();
            probe.finish_wakes(8.);
            probe.replay_journal(&plan);
            probe.trace
        };
        let decided = vec![
            "first:Queued".into(),
            mark("timerAt", 8),
            mark("firstAt", 8),
            "first:Accepted".into(),
        ];
        assert_eq!(run(None), decided);
        let seed = run(Some(0.));
        assert_eq!(
            super::trace_diff(&decided, &seed).as_deref(),
            Some("record 1: expected Some(\"timerAt=8\"), got Some(\"firstAt=8\")")
        );
    }
}

#[test]
fn a_change_opened_by_due_work_keeps_its_parents_place() {
    let schedule = Schedule {
        name: "poll-at-five-change-before-post-at-six",
        fixture: Fixture::Polls,
        steps: &[Step::Post(6, "first", false), Step::Drive(10)],
    };
    let expected = super::model::decided(&schedule);
    assert_eq!(observe(&schedule), expected);
    assert!(
        expected
            .windows(2)
            .any(|pair| pair == ["earlyAt=10", "firstAt=10"])
    );
}

#[test]
fn a_resize_change_keeps_its_key_after_an_earlier_timer_samples_later() {
    let plan = compile(&include_str!("resize.contract").replace(
        "  view:\n",
        "  state timerAt = -1\n  action tick:\n    timerAt = performanceNow()\n  task timer mount:\n    after(3, tick)\n  view:\n",
    ));
    let mut probe = Probe::new(timed(&plan));
    let time = settable_clock(&mut probe.engine);
    probe.show();
    time.set(5.);
    assert_eq!(
        probe.engine.resize(Viewport {
            width: 600.,
            ..DEFAULT_VIEWPORT
        }),
        Verdict::Accepted
    );
    probe.show();
    time.set(6.);
    probe.raw("first");
    time.set(10.);
    probe.run_inputs();
    assert_eq!(
        probe.trace,
        [
            "first:Queued",
            "timerAt=10",
            "changeAt=10",
            "firstAt=10",
            "firstSaw=10",
            "first:Accepted"
        ]
    );
    assert_eq!(text(&probe.shown), "600/10/10/10");
}

#[test]
fn a_posted_change_uses_the_posts_arrival_key() {
    let plan = compile(&include_str!("timer.contract").replace(
        "  view:\n",
        r#"  state changeAt = -1
  state laterAt = -1
  action changed:
    changeAt = performanceNow()
  action later:
    laterAt = performanceNow()
  task changeAfterFirst when firstAt >= 0 key=1:
    change(changed)
  task laterAfterFirst when firstAt >= 0 key=1:
    after(4, later)
  view:
"#,
    ));
    let mut probe = Probe::new(timed(&plan));
    let time = settable_clock(&mut probe.engine);
    probe.show();
    time.set(1.);
    probe.raw("first");
    time.set(6.);
    probe.raw("second");
    time.set(10.);
    probe.run_inputs();
    assert_eq!(
        probe.trace,
        [
            "first:Queued",
            "second:Queued",
            "firstAt=10",
            "first:Accepted",
            "changeAt=10",
            "timerAt=10",
            "secondAt=10",
            "second:Accepted",
        ]
    );
    let arrivals: Vec<_> = probe
        .journal
        .iter()
        .filter(|turn| matches!(turn.cause, Cause::Event(_)))
        .map(|turn| {
            let arrival = turn.arrival.unwrap();
            (arrival.ms(), arrival.observed_ms())
        })
        .collect();
    assert_eq!(arrivals, [(1., Some(10.)), (6., Some(10.))]);
    assert_eq!(probe.engine.deadline().unwrap().at_ms, 14.);
    time.set(14.);
    probe.finish_wakes(14.);
    assert_eq!(probe.trace.last().map(String::as_str), Some("laterAt=14"));
    probe.replay_journal(&plan);
}

#[test]
fn a_drained_press_can_spend_an_arm_before_the_carriers_wake() {
    let plan = compile(&include_str!("timer.contract").replace(
        "  view:\n",
        "  state laterAt = -1\n  action later:\n    laterAt = performanceNow()\n  task laterWake mount:\n    after(9, later)\n  view:\n",
    ));
    let mut probe = Probe::new(timed(&plan));
    let time = settable_clock(&mut probe.engine);
    probe.show();
    let original = probe.engine.armed_deadline().unwrap();
    time.set(8.);
    probe.raw("first");
    time.set(10.);
    probe.run_inputs();
    assert_eq!(
        probe.trace,
        ["first:Queued", "timerAt=10", "firstAt=10", "first:Accepted"]
    );
    assert_eq!(
        probe.engine.post_deadline(original, 10.),
        Verdict::OwnerGone
    );
    assert_eq!(probe.engine.deadline().unwrap().at_ms, 9.);
    probe.finish_wakes(10.);
    assert_eq!(probe.trace.last().map(String::as_str), Some("laterAt=10"));
}

#[test]
fn a_late_live_drive_coalesces_repeats_and_a_seek_visits_each_beat() {
    let plan = compile(
        "component App:\n  state count = 0\n  state at = -1\n  action tick:\n    count = count + 1\n    at = performanceNow()\n  task pulse mount:\n    every(5, tick)\n  view:\n    text `${count}/${at}`\n",
    );
    for live in [false, true] {
        let mut probe = Probe::new(timed(&plan));
        if live {
            settable_clock(&mut probe.engine).set(17.);
        }
        probe.finish_wakes(17.);
        assert_eq!(text(&probe.shown), if live { "1/17" } else { "3/15" });
        assert_eq!(probe.engine.deadline().unwrap().at_ms, 20.);
        probe.replay_journal(&plan);
    }
}

pub(super) fn observe(schedule: &Schedule) -> Trace {
    let plan = plan(schedule.fixture);
    if schedule.fixture == Fixture::Clockless {
        return clockless(&plan, schedule, false);
    }
    let mut probe = Probe::new(timed(&plan));
    let time = settable_clock(&mut probe.engine);
    let mut shown_identity = None;
    if !matches!(schedule.steps.first(), Some(Step::Show(_))) {
        probe.show();
    }
    for &step in schedule.steps {
        probe.trace.push(format!("{step:?}"));
        match step {
            Step::Show(at) => {
                time.set(f64::from(at));
                shown_identity = Some(probe.engine.shown_identity());
                probe.show();
            }
            Step::Post(at, id, shown) => {
                time.set(f64::from(at));
                if shown {
                    let node = probe.node(id);
                    let verdict = probe.engine.post_shown_at(
                        shown_identity.expect("presentation identity"),
                        probe.shown.header.revision,
                        probe.shown.item(node).unwrap().node.generation,
                        Event::Press { node },
                        f64::from(at),
                    );
                    probe.admission(id, node, verdict);
                } else {
                    let node = probe.node(id);
                    let verdict = probe.engine.post_at(Event::Press { node }, f64::from(at));
                    probe.admission(id, node, verdict);
                }
            }
            Step::ReadQueue => {
                let len = probe.engine.posted_len();
                probe.trace.push(mark("queued", len));
                probe.collect();
            }
            Step::Deliver(at) => {
                let [work] = probe
                    .engine
                    .take_work()
                    .try_into()
                    .expect("one pending HTTP reply");
                time.set(f64::from(at));
                let verdict = probe.engine.deliver(&work.capability, fixture_reply());
                probe.collect();
                probe.trace.push(result("reply", verdict));
                probe.show();
            }
            Step::Resize(at) => {
                time.set(f64::from(at));
                let verdict = probe.engine.resize(Viewport {
                    width: 600.,
                    ..DEFAULT_VIEWPORT
                });
                probe.trace.push(result("resize", verdict));
                probe.collect();
                probe.show();
            }
            Step::Drive(at) => {
                time.set(f64::from(at));
                probe.run_inputs();
                probe.finish_wakes(f64::from(at));
            }
            Step::ReplayFirst => probe.replay_first(&plan),
        }
    }
    if schedule.fixture != Fixture::Resize {
        probe.replay_journal(&plan);
    }
    probe.trace.push(mark("shown", text(&probe.shown)));
    probe.trace
}

pub(super) fn resize_while_ack_is_held() -> Trace {
    let plan = compile(include_str!("held-resize.contract"));
    let mut probe = Probe::new(timed(&plan));
    let revision = probe
        .engine
        .take_revision()
        .unwrap()
        .expect("initial frame");
    let header = revision.header;
    probe.shown.apply(&revision).unwrap();
    let identity = probe.engine.shown_identity();
    probe.trace.push(mark("ack", "held"));
    probe.trace.push(mark("shown", text(&probe.shown)));

    probe.shown("first", identity);
    probe.trace.push(mark("unsettled", probe.queued.len()));

    probe.trace.push(mark("resize-width", 600));
    let verdict = probe.engine.resize(Viewport {
        width: 600.,
        ..DEFAULT_VIEWPORT
    });
    probe.collect();
    probe.trace.push(result("resize", verdict));
    probe.trace.push(mark("unsettled", probe.queued.len()));
    probe.trace.push(mark(
        "publication-held",
        probe.engine.take_revision().unwrap().is_none(),
    ));

    let verdict = probe.engine.acknowledge(Acknowledgement::new(
        header.session,
        header.revision,
        header.generation,
    ));
    probe.trace.push(result("ack", verdict));
    probe.show();
    probe.run_inputs();
    probe.trace.push(mark("shown", text(&probe.shown)));
    probe.trace
}

pub(super) fn reply_after_retiring_press_is_posted() -> Trace {
    let plan = compile(include_str!("retire.contract"));
    let mut trace = reply_and_retirement(&plan, false);
    trace.push("control:run press before delivery".into());
    trace.extend(reply_and_retirement(&plan, true));
    trace
}

fn reply_and_retirement(plan: &Plan, run_press_first: bool) -> Trace {
    let mut probe = Probe::new(timed(plan));
    let time = settable_clock(&mut probe.engine);
    probe.show();
    let [work] = probe
        .engine
        .take_work()
        .try_into()
        .expect("the gated resource's one-shot");
    let ticket = Timed::info(&work.capability).ticket;

    time.set(1.);
    probe
        .trace
        .push(format!("{:?}", Step::Post(1, "first", false)));
    probe.raw("first");
    if run_press_first {
        probe.trace.push(format!("{:?}", Step::Drive(1)));
        probe.run_inputs();
    }
    time.set(5.);
    probe.trace.push(format!("{:?}", Step::Deliver(5)));
    let verdict = probe.engine.deliver(
        &work.capability,
        Reply::Response {
            status: 200,
            headers: vec![],
            body: br#"{"value":9}"#.to_vec(),
        },
    );
    probe.collect();
    probe.trace.push(result("reply", verdict));
    probe.trace.push(mark("queued", probe.engine.posted_len()));
    probe.show();
    probe
        .trace
        .push(mark("shown-after-reply", text(&probe.shown)));

    time.set(6.);
    probe.trace.push(format!("{:?}", Step::Drive(6)));
    probe.run_inputs();
    probe.trace.push(mark(
        "ticket-cancelled",
        probe
            .journal
            .iter()
            .any(|turn| turn.cancelled.contains(&ticket)),
    ));
    probe.trace.push(mark("shown", text(&probe.shown)));
    probe.trace
}

fn clockless(plan: &Plan, schedule: &Schedule, classify_each_post: bool) -> Trace {
    let classifications = Cell::new(0);
    let classify = |plan: &Plan| {
        classifications.set(classifications.get() + 1);
        never_wakes(plan)
    };
    assert!(
        classify(plan),
        "select the clockless carrier from the decoded plan"
    );
    let engine = Quiet::new(
        plan,
        SESSION,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(TextMetrics),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .expect("select clockless engine");
    let mut probe = Probe::new(engine);
    probe.show();
    probe
        .trace
        .push(mark("classifications", classifications.get()));
    for &step in schedule.steps {
        probe.trace.push(format!("{step:?}"));
        match step {
            Step::Post(_, id, false) => {
                if classify_each_post {
                    assert!(classify(plan));
                }
                probe.raw(id);
            }
            Step::Drive(_) => probe.run_inputs(),
            other => panic!("requires a timed fixture: {other:?}"),
        }
    }
    probe.trace.push(mark("shown", text(&probe.shown)));
    probe
        .trace
        .push(mark("classifications", classifications.get()));
    probe.trace
}

#[test]
fn both_poll_deadlines_reach_a_published_sample() {
    let plan = plan(Fixture::Polls);
    let mut probe = Probe::new(timed(&plan));
    let time = settable_clock(&mut probe.engine);
    probe.show();
    for (at, values) in [
        (1., "5/8/0/0/1/-1/-1/"),
        (5., "5/8/5/0/1/5/-1/"),
        (8., "5/8/5/8/1/5/8/"),
    ] {
        assert_eq!(
            probe
                .engine
                .deadline()
                .expect("pending fixture occurrence")
                .at_ms,
            at
        );
        time.set(at);
        probe.finish_wakes(at);
        assert!(
            text(&probe.shown).starts_with(values),
            "expected published {values} at {at}, got {}",
            text(&probe.shown)
        );
    }
}

#[test]
fn a_platform_clock_reaches_the_same_press_and_timer() {
    let mut probe = Probe::new(timed(&plan(Fixture::Timer)));
    let origin = std::time::Instant::now();
    let elapsed = move || origin.elapsed().as_secs_f64() * 1000.;
    assert_eq!(
        probe.engine.live_clock(Box::new(elapsed)),
        Verdict::Accepted
    );
    probe.show();
    let at = probe
        .engine
        .deadline()
        .expect("timer pending before press")
        .at_ms;
    probe.raw("first");
    probe.run_inputs();
    if probe.engine.deadline().is_some() {
        std::thread::sleep(std::time::Duration::from_secs_f64(
            (at - elapsed()).max(0.) / 1000.,
        ));
    }
    let horizon = elapsed().max(at);
    probe.finish_wakes(horizon);
    let writes: Vec<_> = probe
        .journal
        .iter()
        .flat_map(|turn| turn.writes.iter().map(|write| (write, turn.arrival)))
        .collect();
    let [(first, first_arrival), (second, second_arrival)] = writes.as_slice() else {
        panic!("one press and one timer should write: {writes:?}");
    };
    let first_ms: f64 = first.value.parse().unwrap();
    let second_ms: f64 = second.value.parse().unwrap();
    assert!(
        first_ms <= second_ms,
        "write times should be in order: {writes:?}"
    );
    let (press_ms, timer_ms, press_arrival) = match (first.slot.as_str(), second.slot.as_str()) {
        ("firstAt", "timerAt") => (first_ms, second_ms, first_arrival),
        ("timerAt", "firstAt") => (second_ms, first_ms, second_arrival),
        slots => panic!("expected one write to firstAt and one to timerAt, got {slots:?}"),
    };
    assert!(press_ms >= 0. && timer_ms >= at);
    // The deadline is compared with press ingress, even when both handlers read the same time.
    let ingress = press_arrival.expect("recorded press ingress").ms();
    assert_eq!(
        first.slot == "timerAt",
        at <= ingress,
        "write order at press ingress {ingress} with deadline {at}"
    );
    let shown = text(&probe.shown);
    assert_eq!(
        shown.split('/').nth(1),
        Some("-1"),
        "the second press never ran"
    );
    assert!(probe.engine.deadline().is_none());
}

#[test]
fn clockless_selection_classifies_once() {
    let schedule = super::SCHEDULES
        .iter()
        .find(|schedule| schedule.fixture == Fixture::Clockless)
        .unwrap();
    let trace = observe(schedule);
    let model = super::model::decided(schedule);
    assert_eq!(trace, model);
}

#[test]
fn classifying_again_at_post_changes_the_trace() {
    let schedule = super::SCHEDULES
        .iter()
        .find(|schedule| schedule.fixture == Fixture::Clockless)
        .unwrap();
    let seed = clockless(&plan(Fixture::Clockless), schedule, true);
    let expected = super::model::decided(schedule);
    let mismatch = super::trace_diff(&expected, &seed).unwrap();
    assert_eq!(
        mismatch,
        "record 11: expected Some(\"classifications=1\"), got Some(\"classifications=3\")"
    );
    println!("per-post classification refused: {mismatch}");
}

#[test]
fn a_whole_wake_is_refused_as_the_first_prefix() {
    let schedule = super::SCHEDULES
        .iter()
        .find(|schedule| schedule.fixture == Fixture::Tied)
        .unwrap();
    let expected = observe(schedule);
    let mut seed = expected.clone();
    let record = seed
        .iter_mut()
        .find(|record| record.starts_with("prefix="))
        .unwrap();
    let mut fresh = Probe::new(timed(&plan(Fixture::Tied)));
    fresh.show();
    fresh.finish_wakes(5.);
    *record = mark("prefix", text(&fresh.shown));
    let mismatch = super::trace_diff(&expected, &seed).unwrap();
    assert_eq!(
        mismatch,
        "record 4: expected Some(\"prefix=5/-1\"), got Some(\"prefix=5/5\")"
    );
    println!("whole-wake replay refused: {mismatch}");
}

#[path = "reader.rs"]
mod reader;
