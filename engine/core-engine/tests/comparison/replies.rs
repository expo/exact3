use super::*;
use exact_engine_calls::AppSources;
use exact_engine_interim::Calling;
use exact_runner::DataSource;
use std::collections::BTreeSet;

#[path = "replies/actions.rs"]
mod actions;
#[path = "replies/hostile.rs"]
mod hostile;
#[path = "replies/plans.rs"]
mod plans;
#[path = "replies/requests.rs"]
mod requests;
#[path = "replies/strict.rs"]
pub(super) mod strict;
#[path = "replies/summed.rs"]
mod summed;

#[derive(Clone, Debug)]
enum Input {
    Resize(Viewport),
    Open(&'static str),
    Press(&'static str),
    Type(&'static str, &'static str),
    Reply(usize, Answer),
    Drain(bool, Answer),
    Replay(usize, Answer),
    Clock(f64),
    LendClock(f64),
    HoldNext,
    Acknowledge,
    Observe,
}

#[derive(Clone, Copy, Debug)]
enum Answer {
    Value(u8),
    Fraction,
    Items(&'static [&'static str]),
    Missing,
    OptionalMissing,
    Null,
    Mistyped,
    Empty,
    Padded(usize),
    Bytes(&'static [u8]),
    Status,
    Failure(FailureKind),
    CallFailure(CallFailureKind),
    WrongClass,
    /// A durable completion, which no one-shot work of either class takes.
    Durable,
    Hostile(strict::Hostile),
}

fn response(status: u16, body: impl Into<Vec<u8>>) -> Reply {
    Reply::Response {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.into(),
    }
}

impl Answer {
    fn for_release(self, release: &Release) -> Reply {
        if matches!(self, Self::Durable) {
            return Reply::Durable(DurableCompletion {
                operation: 1,
                attempt: 1,
                recovery: Recovery::Idempotent,
                outcome: Ok(exact_plan::Value::Number(1.).to_bytes()),
            });
        }
        if matches!(release, Release::Call(_)) {
            return match self {
                Self::Items(items) => Reply::Called(Ok(exact_plan::Value::list(
                    items
                        .iter()
                        .map(|id| exact_plan::Value::record(vec![exact_plan::Value::str(*id)]))
                        .collect(),
                )
                .to_bytes())),
                Self::Fraction => Reply::Called(Ok(exact_plan::Value::Number(0.5).to_bytes())),
                Self::Value(n) => {
                    Reply::Called(Ok(exact_plan::Value::Number(f64::from(n)).to_bytes()))
                }
                Self::CallFailure(kind) => Reply::Called(Err(CallFailure {
                    kind,
                    message: "fixture failure".into(),
                })),
                Self::WrongClass => response(200, b"1".to_vec()),
                _ => Reply::Called(Ok(exact_plan::Value::str("wrong type").to_bytes())),
            };
        }
        let body = match self {
            Self::Value(n) => {
                format!(r#"{{"item":{{"name":"number {n}","note":"yes"}},"count":{n}}}"#)
                    .into_bytes()
            }
            Self::Missing => br#"{"count":1}"#.to_vec(),
            Self::OptionalMissing => br#"{"item":{"name":"missing option"},"count":2}"#.to_vec(),
            Self::Null => br#"{"item":{"name":"null option","note":null},"count":3}"#.to_vec(),
            Self::Mistyped => {
                br#"{"item":{"name":"mistyped option","note":42},"count":4}"#.to_vec()
            }
            Self::Empty => vec![],
            Self::Padded(n) => {
                let mut body = br#"{"item":{"name":"padded"},"count":5}"#.to_vec();
                body.resize(n, b' ');
                body
            }
            Self::Bytes(bytes) => bytes.to_vec(),
            Self::Hostile(kind) => kind.body(),
            Self::Status => return response(503, vec![]),
            Self::Failure(kind) => {
                return Reply::Failed {
                    kind,
                    message: "fixture failure".into(),
                }
            }
            Self::WrongClass => return Reply::Called(Ok(exact_plan::Value::Number(1.).to_bytes())),
            Self::Fraction | Self::Items(_) | Self::CallFailure(_) => {
                unreachable!("call failure requires app work")
            }
            Self::Durable => unreachable!("a durable completion is answered above"),
        };
        response(200, body)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Release {
    Http(Work<CapabilityInfo>),
    Call(Call<CapabilityInfo>),
}

impl Release {
    fn ticket(&self) -> Ticket {
        match self {
            Self::Http(work) => work.capability.ticket,
            Self::Call(call) => call.capability.ticket,
        }
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Resize(Verdict),
    Open(Result<String, exact_location::Reason>),
    Press(Result<(Verdict, Verdict), String>),
    Delivery(Verdict),
    Clock(Verdict, Verdict),
    LendClock(Verdict),
    Observed,
}

struct Receipt {
    outcome: Outcome,
    revision: Result<Option<Verdict>, String>,
    scene: classify::Observation,
    turns: Vec<Turn>,
    releases: Vec<Release>,
    carrier_order: [Vec<Ticket>; 2],
    cancelled: Vec<Ticket>,
    url: String,
    deadline: Option<Deadline>,
    arm: Option<ArmedDeadline>,
    held: bool,
    texts: BTreeMap<u32, Result<Answered, Verdict>>,
}

struct Carrier<E: Engine> {
    host: Host<E>,
    calls: fn(&mut E) -> Vec<Call<E::Capability>>,
    issued: Vec<(E::Capability, Release)>,
    answered: BTreeSet<usize>,
    hold_next: bool,
    unacknowledged: Option<Acknowledgement>,
    cancelled: BTreeSet<Ticket>,
}

impl<E: Engine + Deadlines> Carrier<E> {
    fn new(host: Host<E>, calls: fn(&mut E) -> Vec<Call<E::Capability>>) -> Self {
        Self {
            host,
            calls,
            issued: Vec::new(),
            answered: BTreeSet::new(),
            hold_next: false,
            unacknowledged: None,
            cancelled: BTreeSet::new(),
        }
    }

    fn receipt(&mut self, input: &Input) -> Receipt {
        let outcome = match *input {
            Input::Resize(viewport) => Outcome::Resize(self.host.engine.resize(viewport)),
            Input::Open(url) => {
                Outcome::Open(self.host.engine.open(url).map_err(|refusal| refusal.reason))
            }
            Input::Press(test_id) | Input::Type(test_id, _) => {
                let result = match self.host.engine.sync(Question::Find {
                    test_id: test_id.into(),
                }) {
                    Ok(Answered::Node(Some(node))) => {
                        let event = match *input {
                            Input::Type(_, text) => Event::Text {
                                node,
                                text: text.into(),
                            },
                            _ => Event::Press { node },
                        };
                        Ok(self.host.send(event))
                    }
                    other => Err(format!("{test_id}: {other:?}")),
                };
                Outcome::Press(result)
            }
            Input::Reply(index, answer) | Input::Replay(index, answer) => {
                let reply = answer.for_release(&self.issued[index].1);
                return self.deliver(index, reply, matches!(input, Input::Replay(..)));
            }
            Input::LendClock(ms) => {
                Outcome::LendClock(self.host.engine.live_clock(Box::new(move || ms)))
            }
            Input::Clock(ms) => {
                let (post, turn) = self.host.send(Event::Clock { by_ms: Some(ms) });
                Outcome::Clock(post, turn)
            }
            Input::HoldNext => {
                self.hold_next = true;
                Outcome::Observed
            }
            Input::Acknowledge => {
                let receipt = self.unacknowledged.take().expect("held revision");
                assert_eq!(self.host.engine.acknowledge(receipt), Verdict::Accepted);
                Outcome::Observed
            }
            Input::Observe => Outcome::Observed,
            Input::Drain(..) => unreachable!("expand the schedule using reference releases"),
        };
        self.observe(outcome)
    }

    fn observe(&mut self, outcome: Outcome) -> Receipt {
        let revision = if self.hold_next {
            self.host.engine.take_revision().and_then(|revision| {
                let Some(revision) = revision else {
                    return Ok(None);
                };
                self.host.scene.apply(&revision)?;
                let h = revision.header;
                self.host.received.push(h.revision);
                self.unacknowledged =
                    Some(Acknowledgement::new(h.session, h.revision, h.generation));
                self.hold_next = false;
                Ok(Some(Verdict::Accepted))
            })
        } else {
            self.host.receive()
        };
        let scene = observe(&mut self.host, matches!(revision, Ok(Some(_))));
        let turns = self.host.new_turns();
        let mut incoming = BTreeMap::new();
        let mut carrier_order = [Vec::new(), Vec::new()];
        for work in self.host.engine.take_work() {
            let info = self.host.capability_info(&work.capability);
            let release = Release::Http(Work {
                capability: info,
                target: work.target,
                method: work.method,
                url: work.url,
                headers: work.headers,
                body: work.body,
                forced: work.forced,
            });
            carrier_order[0].push(release.ticket());
            assert!(incoming
                .insert(release.ticket(), (work.capability, release))
                .is_none());
        }
        for call in (self.calls)(&mut self.host.engine) {
            let release = Release::Call(Call {
                capability: self.host.capability_info(&call.capability),
                target: call.target,
                source: call.source,
                args: call.args,
            });
            carrier_order[1].push(release.ticket());
            assert!(incoming
                .insert(release.ticket(), (call.capability, release))
                .is_none());
        }
        let cancelled = self.host.engine.take_cancelled();
        self.cancelled.extend(cancelled.iter().copied());
        let start = self.issued.len();
        // Both carriers drain separately. The journal gives the order across them.
        for ticket in turns.iter().flat_map(|turn| &turn.released) {
            if let Some(work) = incoming.remove(ticket) {
                self.issued.push(work);
            }
        }
        // A host resize has no input turn. Its synchronous viewport can ask dependent
        // resources before the host returns, in issuing order.
        if matches!(outcome, Outcome::Resize(Verdict::Accepted)) {
            self.issued
                .extend(std::mem::take(&mut incoming).into_values());
        }
        assert!(
            incoming.is_empty(),
            "work was released outside its turn: {incoming:?}"
        );
        let releases = self.issued[start..]
            .iter()
            .map(|(_, r)| r.clone())
            .collect();
        let texts = self
            .host
            .scene
            .tables()
            .items
            .into_iter()
            .map(|item| {
                let node = item.node.node;
                (
                    self.host.identities.get(node),
                    self.host.engine.sync(Question::Text { node }),
                )
            })
            .collect();
        Receipt {
            outcome,
            revision,
            scene,
            turns,
            releases,
            carrier_order,
            cancelled,
            url: self.host.engine.url(),
            deadline: self.host.engine.deadline(),
            arm: self.host.engine.armed_deadline(),
            held: self.host.engine.completions_held(),
            texts,
        }
    }

    fn deliver(&mut self, index: usize, reply: Reply, replay: bool) -> Receipt {
        self.answered.insert(index);
        let cap = &self.issued[index].0;
        let verdict = if replay {
            self.host.engine.replay_delivery(cap, reply, None)
        } else {
            self.host.engine.deliver(cap, reply)
        };
        self.observe(Outcome::Delivery(verdict))
    }

    fn answer(&mut self, index: usize, answer: Reply) -> Receipt {
        self.answered.insert(index);
        let verdict = self.host.engine.deliver(&self.issued[index].0, answer);
        self.observe(Outcome::Delivery(verdict))
    }

    fn next(&self, reverse: bool) -> Option<usize> {
        let mut waiting = self.issued.iter().enumerate().filter(|(i, (_, release))| {
            !self.answered.contains(i) && !self.cancelled.contains(&release.ticket())
        });
        if reverse {
            waiting.next_back()
        } else {
            waiting.next()
        }
        .map(|(i, _)| i)
    }
}

pub(super) fn call_program(plan: &Plan, case: &contract_difftest::script::Case) -> Run {
    let mut core = Carrier::new(hosts(plan, false).unwrap().0, Calls::take_calls);
    let engine =
        Calling::<AppSources>::new(&plan.encode(), 7, Box::new(Measurer), VIEWPORT, Links::ALL)
            .unwrap();
    let mut interim = Carrier::new(Host::new(engine, plan), Calls::take_calls);
    let mut oracle = contract_difftest::oracle::Oracle::for_case(plan, case);
    let mut run = Run::default();
    compare(
        &mut run,
        "open",
        core.receipt(&Input::Open("/")),
        interim.receipt(&Input::Open("/")),
    );
    let initial_clock = case
        .launch
        .clock
        .map(contract_difftest::script::Event::Clock);
    let mut settle = |run: &mut Run,
                      core: &mut Carrier<CoreEngine<'_>>,
                      interim: &mut Carrier<Calling<AppSources>>| {
        for _ in 0..64 {
            let Some(index) = interim.next(false) else {
                return;
            };
            let Release::Call(work) = &interim.issued[index].1 else {
                panic!("synchronous app source answer")
            };
            let exact_plan::Value::List(args) = exact_plan::Value::from_bytes(&work.args).unwrap()
            else {
                panic!("encoded call arguments")
            };
            let value = oracle.query(&work.source, &args).unwrap();
            let answer = Reply::Called(Ok(value.to_bytes()));
            let label = format!("deliver {}", work.target);
            if index >= core.issued.len() {
                run.difference(
                    &label,
                    format!(
                        "core has {} releases, interim has {}",
                        core.issued.len(),
                        interim.issued.len()
                    ),
                );
                return;
            }
            compare(
                run,
                &label,
                core.answer(index, answer.clone()),
                interim.answer(index, answer),
            );
        }
        panic!("synchronous causes did not settle in 64 replies");
    };
    settle(&mut run, &mut core, &mut interim);
    for event in initial_clock.iter().chain(&case.events) {
        let a = case_input(&mut core.host, event).map_err(|v| format!("{v:?}"));
        let b = case_input(&mut interim.host, event).map_err(|v| format!("{v:?}"));
        compare(
            &mut run,
            &event.label(),
            core.observe(Outcome::Press(a)),
            interim.observe(Outcome::Press(b)),
        );
        settle(&mut run, &mut core, &mut interim);
    }
    run
}

/// Each outgoing request at its turn, field by field, so a difference names what left.
fn compare_releases(run: &mut Run, step: &str, a: &[Release], b: &[Release]) {
    run.compare(step, "released work count", a.len(), b.len());
    for (i, (a, b)) in a.iter().zip(b).enumerate() {
        let at = |field: &str| format!("released work {i} {field}");
        match (a, b) {
            (Release::Http(a), Release::Http(b)) => {
                run.compare(
                    step,
                    &at("ticket"),
                    a.capability.ticket,
                    b.capability.ticket,
                );
                run.compare(
                    step,
                    &at("generation"),
                    a.capability.generation,
                    b.capability.generation,
                );
                run.compare(step, &at("target"), &a.target, &b.target);
                run.compare(step, &at("method"), &a.method, &b.method);
                run.compare(step, &at("url"), &a.url, &b.url);
                run.compare(step, &at("headers"), &a.headers, &b.headers);
                run.compare(
                    step,
                    &at("body"),
                    String::from_utf8_lossy(&a.body),
                    String::from_utf8_lossy(&b.body),
                );
                run.compare(step, &at("forced"), a.forced, b.forced);
            }
            (Release::Call(a), Release::Call(b)) => {
                run.compare(
                    step,
                    &at("ticket"),
                    a.capability.ticket,
                    b.capability.ticket,
                );
                run.compare(step, &at("target"), &a.target, &b.target);
                run.compare(step, &at("source"), &a.source, &b.source);
                run.compare(step, &at("args"), &a.args, &b.args);
            }
            (a, b) => run.difference(
                step,
                format!("released work {i} class: core {a:?}, interim {b:?}"),
            ),
        }
        run.compare(step, &at("whole"), a, b);
    }
}

fn compare(run: &mut Run, step: &str, a: Receipt, b: Receipt) {
    compare_as(run, step, a, b, false);
}

/// Where `explained`, as the reply matrix records it, a summed difference stands only
/// where the test finds the texts that sum to it; a scroll offset stacks none.
fn compare_as(run: &mut Run, step: &str, a: Receipt, b: Receipt, explained: bool) {
    run.compare(step, "verdict", a.outcome, b.outcome);
    run.compare(step, "carrier order", a.carrier_order, b.carrier_order);
    compare_releases(run, step, &a.releases, &b.releases);
    run.compare(step, "cancelled tickets", a.cancelled, b.cancelled);
    let mut d = classify::classify(&a.scene, &b.scene);
    let sums = d
        .summed
        .take_if(|_| explained)
        .map(|_| summed::explain(&a.scene.scene, &b.scene.scene));
    let scene_fields = d.every.len();
    run.journal(step, a.turns, b.turns, &mut d);
    if explained {
        for (kind, detail) in &mut d.every[scene_fields..] {
            if *kind == "summed" {
                *kind = "other";
                d.other.get_or_insert_with(|| detail.clone());
            }
        }
        d.summed = None;
    }
    match sums {
        Some(Ok(sums)) => {
            let mut entries = d.every[..scene_fields]
                .iter_mut()
                .filter(|(kind, _)| *kind == "summed");
            for sum in &sums {
                entries.next().expect("classified scene coordinate").1 = sum.detail();
            }
            assert!(
                entries.next().is_none(),
                "every summed field has its measured stack"
            );
            d.summed = sums.first().map(summed::Sum::detail);
        }
        Some(Err(reason)) => {
            d.other.get_or_insert(reason);
        }
        None => {}
    }
    run.found(step, d);
    run.compare(step, "revision", a.revision, b.revision);
    run.compare(step, "later read", a.texts, b.texts);
    run.compare(step, "URL", a.url, b.url);
    run.compare(step, "deadline", a.deadline, b.deadline);
    run.compare(step, "armed deadline", a.arm, b.arm);
    run.compare(step, "held completions", a.held, b.held);
}

fn schedules(kind: plans::Kind) -> Vec<(&'static str, Vec<Input>)> {
    use Answer::*;
    use Input::*;
    if kind == plans::Kind::Graphql {
        let answer = Bytes(
            br#"{"data":{"answer":{"item":{"name":"graph","note":null},"count":7}},"errors":[]}"#,
        );
        let error = Bytes(br#"{"data":{"answer":{"item":{"name":"ignored"},"count":9}},"errors":[{"message":"failed"}]}"#);
        return vec![
            ("pointer", vec![Reply(0, answer), Reply(1, Value(1))]),
            ("errors", vec![Reply(0, error), Reply(1, Value(1))]),
            (
                "late",
                vec![Press("edit"), Reply(0, answer), Reply(2, answer)],
            ),
            (
                "send",
                vec![Press("send"), Reply(2, answer), Reply(0, error)],
            ),
            ("never", vec![Observe]),
        ];
    }
    if matches!(
        kind,
        plans::Kind::CatalogueNotes | plans::Kind::CatalogueNotesMutation
    ) {
        let list = Bytes(br#"[{"id":1,"title":"one"},{"id":2,"title":"two"}]"#);
        let one = Bytes(br#"{"id":1,"title":"one"}"#);
        let mut out = vec![
            ("list", vec![Reply(0, list)]),
            (
                "deep-link-reversed",
                vec![Open("/notes/1"), Reply(1, one), Reply(0, list)],
            ),
            (
                "late-detail",
                vec![Reply(0, list), Press("row-1"), Open("/"), Reply(1, one)],
            ),
            ("missing", vec![Reply(0, Missing)]),
            ("never", vec![Observe]),
        ];
        if kind == plans::Kind::CatalogueNotesMutation {
            out.push((
                "save-and-refresh",
                vec![
                    Reply(0, list),
                    Press("row-1"),
                    Reply(1, one),
                    Press("save"),
                    Reply(2, one),
                    Drain(false, list),
                ],
            ));
        }
        return out;
    }
    if kind == plans::Kind::CatalogueMutation {
        let value = Bytes(br#"{"title":"fetched"}"#);
        return vec![
            (
                "reused-route",
                vec![
                    Type("query", "one"),
                    Open("/detail/one"),
                    Drain(false, value),
                ],
            ),
            (
                "overlap",
                vec![
                    Type("query", "one"),
                    Press("save"),
                    Reply(1, value),
                    Reply(0, value),
                    Drain(false, value),
                ],
            ),
            (
                "late-route",
                vec![Open("/detail/one"), Open("/"), Reply(0, value)],
            ),
            (
                "reversed",
                vec![Type("query", "one"), Press("save"), Drain(true, value)],
            ),
            ("never", vec![Type("query", "one"), Press("save"), Observe]),
        ];
    }
    if kind == plans::Kind::CatalogueFetch {
        let value = Bytes(br#"{"data":{"answer":{"title":"fetched"}}}"#);
        return vec![
            ("ordered", vec![Drain(false, value)]),
            ("duplicate", vec![Reply(0, value), Reply(0, Missing)]),
            ("missing", vec![Reply(0, Missing)]),
            ("never", vec![Observe]),
        ];
    }
    if kind == plans::Kind::CatalogueRoute {
        let value = Bytes(br#"{"id":"a","title":"fetched"}"#);
        return vec![
            ("ordered", vec![Open("/items/a"), Drain(false, value)]),
            ("reversed", vec![Open("/items/a"), Drain(true, value)]),
            (
                "interleaved",
                vec![Open("/items/a"), Open("/items/b"), Drain(true, value)],
            ),
            (
                "late-reader",
                vec![
                    Open("/items/a"),
                    Press("cancelPrerequisite"),
                    Reply(0, value),
                    Reply(1, value),
                ],
            ),
            (
                "late-route",
                vec![
                    Open("/items/a"),
                    Open("/"),
                    Reply(0, value),
                    Reply(1, value),
                ],
            ),
            ("never", vec![Open("/items/a"), Observe]),
        ];
    }
    let mut list = vec![
        ("ordered", vec![Drain(false, Value(1))]),
        ("reversed", vec![Drain(true, Value(2))]),
        (
            "interleaved",
            vec![Reply(0, Value(1)), Press("edit"), Drain(true, Value(2))],
        ),
        (
            "late-refresh",
            vec![Press("refresh"), Reply(0, Value(1)), Drain(false, Value(2))],
        ),
        (
            "late-reader",
            vec![Press("hide"), Reply(0, Value(1)), Drain(false, Value(2))],
        ),
        (
            "duplicate",
            vec![Reply(0, Value(1)), Reply(0, Value(2)), Replay(0, Value(3))],
        ),
        ("never", vec![Observe]),
        (
            "wrong-class",
            vec![Reply(0, WrongClass), Reply(0, Value(1))],
        ),
    ];
    match kind {
        plans::Kind::Source | plans::Kind::Call => list.extend([
            (
                "unknown-source",
                vec![Reply(0, CallFailure(CallFailureKind::UnknownSource))],
            ),
            (
                "bad-arguments",
                vec![Reply(0, CallFailure(CallFailureKind::BadArguments))],
            ),
            (
                "unavailable",
                vec![Reply(0, CallFailure(CallFailureKind::Unavailable))],
            ),
            ("mistyped-call", vec![Reply(0, Mistyped)]),
        ]),
        _ => list.extend([
            ("network", vec![Reply(0, Failure(FailureKind::Network))]),
            ("timeout", vec![Reply(0, Failure(FailureKind::Timeout))]),
            ("refused", vec![Reply(0, Failure(FailureKind::Refused))]),
            (
                "status-failure",
                vec![Reply(0, Failure(FailureKind::Status))],
            ),
            (
                "decode-failure",
                vec![Reply(0, Failure(FailureKind::Decode))],
            ),
            ("http-status", vec![Reply(0, Status)]),
            ("required-missing", vec![Reply(0, Missing)]),
            ("optional-missing", vec![Reply(0, OptionalMissing)]),
            ("optional-null", vec![Reply(0, Null)]),
            ("optional-mistyped", vec![Reply(0, Mistyped)]),
            ("empty", vec![Reply(0, Empty)]),
        ]),
    }
    if kind == plans::Kind::Source {
        list.retain(|(label, _)| *label != "late-refresh");
    }
    if kind == plans::Kind::Route {
        list.push((
            "late-route",
            vec![
                Open("/item/a%20b"),
                Open("/"),
                Reply(2, Value(3)),
                Drain(false, Value(4)),
            ],
        ));
    }
    if kind == plans::Kind::Mutation {
        list.push((
            "overlap",
            vec![
                Press("send"),
                Press("send"),
                Reply(2, Value(3)),
                Drain(true, Value(4)),
            ],
        ));
        list.push((
            "two-in-one-turn",
            vec![Press("send-twice"), Drain(true, Value(4))],
        ));
        list.push((
            "mutation-failure",
            vec![
                Press("send"),
                Reply(2, Failure(FailureKind::Network)),
                Drain(false, Value(4)),
            ],
        ));
        list.push((
            "overlapping-mutation-failure",
            vec![
                Press("send"),
                Press("send"),
                Reply(2, Failure(FailureKind::Network)),
                Drain(false, Value(4)),
            ],
        ));
        list.push((
            "send-reversed",
            vec![Press("send"), Press("send"), Drain(true, Value(4))],
        ));
    }
    list
}

fn extra_schedules(fixture: &plans::Fixture) -> Vec<(&'static str, Vec<Input>)> {
    if let Some(schedules) = requests::authored_schedules(&fixture.name) {
        return schedules;
    }
    if fixture.name == "web-fixture/turn-shop/app" {
        use Input::{Press, Reply};
        let products = Answer::Bytes(br#"[{"id":0,"price":"4.50"}]"#);
        let item = Answer::Bytes(br#"{"id":0,"price":"4.50"}"#);
        return vec![
            (
                "save-on-search",
                vec![
                    Reply(0, products),
                    Press("search"),
                    Press("save"),
                    Reply(1, item),
                ],
            ),
            (
                "supersede-save",
                vec![
                    Press("save"),
                    Press("save"),
                    Reply(1, item),
                    Reply(2, item),
                    Reply(0, products),
                ],
            ),
            (
                "save-failed",
                vec![Press("save"), Reply(1, Answer::Status), Reply(0, products)],
            ),
            (
                "type-before-answer",
                vec![
                    Reply(0, products),
                    Press("save"),
                    Input::Type("quantity", "3"),
                    Reply(1, item),
                ],
            ),
        ];
    }
    if fixture.name == "web-fixture/tabs/app" {
        use Input::{Open, Press, Reply};
        let item = Answer::Bytes(br#"{"id":"a","title":"first"}"#);
        return vec![
            ("ordered", vec![Press("push-product"), Reply(0, item)]),
            (
                "late-route",
                vec![Open("/products/a"), Open("/"), Reply(0, item)],
            ),
            (
                "reversed",
                vec![
                    Open("/products/a"),
                    Open("/products/b"),
                    Reply(1, item),
                    Reply(0, item),
                ],
            ),
            ("never", vec![Open("/products/a"), Input::Observe]),
        ];
    }
    if fixture.name == "web-fixture/routes/app" {
        use Input::{Drain, Open, Press, Reply};
        let item = Answer::Bytes(br#"{"id":"a","title":"fetched"}"#);
        return vec![
            ("ordered", vec![Open("/items/a"), Reply(0, item)]),
            (
                "late-route",
                vec![Open("/items/a"), Open("/"), Reply(0, item)],
            ),
            (
                "saved",
                vec![
                    Open("/items/a"),
                    Reply(0, item),
                    Press("save"),
                    Drain(false, item),
                ],
            ),
            ("never", vec![Open("/items/a"), Input::Observe]),
        ];
    }
    if fixture.name == "web-fixture/delivery-turn/app" {
        use Input::{Open, Press, Reply};
        let reply = Answer::Bytes(br#"{"value":"fetched"}"#);
        return vec![
            ("ordered", vec![Open("/detail"), Reply(0, reply)]),
            (
                "filled-first",
                vec![Press("fill-8"), Open("/detail"), Reply(0, reply)],
            ),
            (
                "late-route",
                vec![Open("/detail"), Open("/"), Reply(0, reply)],
            ),
            ("never", vec![Open("/detail"), Input::Observe]),
        ];
    }
    let mut schedules = schedules(fixture.kind);
    if fixture.name == "web-fixture/requests/joined-handler-index.contract" {
        // Here the row commits its index. The detail request belongs to the open.
        for (_, steps) in &mut schedules {
            if let Some(at) = steps
                .iter()
                .position(|s| matches!(s, Input::Press("row-1")))
            {
                steps.insert(at + 1, Input::Open("/notes/1"));
            }
        }
    }
    if fixture.kind == plans::Kind::Mutation && fixture.name.split('/').nth(1) == Some("newest") {
        schedules.retain(|(label, _)| *label != "two-in-one-turn");
    }
    if fixture.name == "state-arguments" {
        const BODY_LIMIT: usize = 1 << 20;
        schedules.extend([
            (
                "body-at-carrier-limit",
                vec![Input::Reply(0, Answer::Padded(BODY_LIMIT))],
            ),
            (
                "body-past-carrier-limit",
                vec![Input::Reply(0, Answer::Padded(BODY_LIMIT + 1))],
            ),
        ]);
    }
    if fixture.name == "same-http-request" {
        schedules.push((
            "edit-while-pending",
            vec![Input::Press("edit"), Input::Drain(false, Answer::Value(3))],
        ));
    }
    if fixture.name == "mutations-sharing-a-refresh" {
        schedules.push((
            "overlapping-writers-fail-in-order",
            vec![
                Input::Press("send"),
                Input::Press("send-other"),
                Input::Reply(2, Answer::Failure(FailureKind::Network)),
                Input::Reply(3, Answer::Failure(FailureKind::Timeout)),
                Input::Drain(false, Answer::Value(4)),
            ],
        ));
    }
    if fixture.kind == plans::Kind::Mutation && fixture.name.split('/').nth(1) == Some("parallel") {
        schedules.push((
            "older-answer-last",
            vec![
                Input::Press("send"),
                Input::Press("send"),
                Input::Reply(3, Answer::Value(3)),
                Input::Reply(2, Answer::Value(4)),
                Input::Drain(false, Answer::Value(5)),
            ],
        ));
    }
    schedules.extend(strict::more_schedules(fixture));
    schedules
}

/// A schedule's class against the core, or the current engine's own summary.
enum Ran {
    Class(&'static str, Option<String>),
    Refused(Vec<String>),
    Summary(String),
}

/// One schedule through the current engine and, when admitted, the core. Every reply is
/// built once from the current engine's release and the same bytes reach both engines.
fn run_schedule<E: Engine + Deadlines>(
    fixture: &plans::Fixture,
    label: &str,
    steps: &[Input],
    current: impl Fn() -> Carrier<E>,
    host: exact_core_engine::HostInputs,
    against_core: bool,
    seed: strict::Seed,
) -> Ran {
    let missing = if against_core {
        exact_core_link::admit(&fixture.plan).unwrap().missing
    } else {
        BTreeMap::new()
    };
    if against_core && !missing.is_empty() {
        return Ran::Refused(missing.keys().cloned().collect());
    }
    let mut right = current();
    let mut left = against_core.then(|| {
        let engine = CoreEngine::new(&fixture.plan, 7, host).unwrap();
        Carrier::new(Host::new(engine, &fixture.plan), Calls::take_calls)
    });
    let mut run = Run::default();
    let mut controller = Vec::new();
    let mut seeding = strict::Seeding::new(seed, steps);
    let inputs = std::iter::once(Input::Open("/"))
        .chain(steps.iter().cloned())
        .chain([Input::Observe]);
    let mut perform = |input: &Input, right: &mut Carrier<E>| {
        let delivery = match *input {
            Input::Reply(index, answer) | Input::Replay(index, answer) => {
                Some((index, answer, matches!(input, Input::Replay(..))))
            }
            _ => None,
        };
        let (expected, shared) = match delivery {
            Some((index, answer, replay)) => {
                let release = &right
                    .issued
                    .get(index)
                    .unwrap_or_else(|| {
                        panic!(
                            "{} {label} {input:?}: reference released {} tickets",
                            fixture.name,
                            right.issued.len()
                        )
                    })
                    .1;
                let reply = answer.for_release(release);
                let core_reply = seeding
                    .answer_for(index, answer)
                    .for_release(&right.issued[index].1);
                (
                    right.deliver(index, reply, replay),
                    Some((index, core_reply, replay)),
                )
            }
            None => (right.receipt(input), None),
        };
        assert!(
            matches!(expected.revision, Ok(None) | Ok(Some(Verdict::Accepted))),
            "{} {label} {input:?}: {:?}",
            fixture.name,
            expected.revision
        );
        assert!(
            !matches!(
                expected.outcome,
                Outcome::Press(Err(_)) | Outcome::Open(Err(_))
            ),
            "{} {label} {input:?}: {:?}",
            fixture.name,
            expected.outcome
        );
        controller.push(format!(
            "{:?} +{} -{} {}{} {:?}",
            expected.outcome,
            expected.releases.len(),
            expected.cancelled.len(),
            if expected.scene.published {
                "publish"
            } else {
                "quiet"
            },
            if expected.turns.is_empty() {
                "/no-turn"
            } else {
                ""
            },
            expected.texts.values().next(),
        ));
        let Some(actual) = left.as_mut() else {
            return;
        };
        let ordinal = controller.len() - 1;
        let step = match input {
            Input::Reply(ticket, _) => format!("{ordinal} reply {ticket}"),
            Input::Replay(ticket, _) => format!("{ordinal} replay {ticket}"),
            _ => format!("{ordinal} {input:?}"),
        };
        let receipt = match shared {
            Some((index, _, _)) if index >= actual.issued.len() => {
                run.difference(
                    &step,
                    format!(
                        "core has {} releases, interim has {}",
                        actual.issued.len(),
                        right.issued.len()
                    ),
                );
                return;
            }
            Some((index, reply, replay)) => actual.deliver(index, reply, replay),
            None if seed == strict::Seed::WiderViewport && matches!(input, Input::Resize(_)) => {
                let Input::Resize(mut viewport) = *input else {
                    unreachable!()
                };
                viewport.width += 1.;
                actual.receipt(&Input::Resize(viewport))
            }
            None => actual.receipt(input),
        };
        compare_as(&mut run, &step, seeding.receipt(receipt), expected, true);
    };
    for input in inputs {
        if let Input::Drain(reverse, answer) = input {
            let mut remaining = 32;
            while let Some(next) = right.next(reverse) {
                assert!(
                    remaining > 0,
                    "{} {label}: draining never settled",
                    fixture.name
                );
                remaining -= 1;
                perform(&Input::Reply(next, answer), &mut right);
            }
        } else {
            perform(&input, &mut right);
        }
    }
    if !against_core {
        return Ran::Summary(controller.join(" | "));
    }
    if run.other.is_none() && run.summed.is_some() {
        return Ran::Class("summed", run.past_detail());
    }
    let class = ["equal", "unit", "differs", "refused"][run.class()];
    Ran::Class(class, run.past_detail())
}

fn current_carrier(fixture: &plans::Fixture) -> Box<dyn Fn() -> Carrier<Interim> + '_> {
    Box::new(|| Carrier::new(reference_host(&fixture.plan).unwrap(), |_| Vec::new()))
}

fn calling_carrier(fixture: &plans::Fixture) -> Box<dyn Fn() -> Carrier<Calling<AppSources>> + '_> {
    Box::new(|| {
        let engine = Calling::<AppSources>::new(
            &fixture.plan.encode(),
            7,
            Box::new(Measurer),
            VIEWPORT,
            Links::ALL,
        )
        .unwrap();
        Carrier::new(Host::new(engine, &fixture.plan), Calls::take_calls)
    })
}

/// Run one named schedule of one fixture through both engines.
fn run_named(
    fixture: &plans::Fixture,
    label: &str,
    steps: &[Input],
    against_core: bool,
    seed: strict::Seed,
) -> Ran {
    if fixture.kind.calls() {
        run_schedule(
            fixture,
            label,
            steps,
            calling_carrier(fixture),
            measured(),
            against_core,
            seed,
        )
    } else {
        run_schedule(
            fixture,
            label,
            steps,
            current_carrier(fixture),
            measured(),
            against_core,
            seed,
        )
    }
}

fn matrix(against_core: bool) {
    let mut fixtures = plans::fixtures();
    fixtures.extend(plans::catalogue());
    let mut totals = BTreeMap::<String, usize>::new();
    let mut ledger = String::new();
    for fixture in &fixtures {
        for (label, steps) in extra_schedules(fixture) {
            match run_named(fixture, label, &steps, against_core, strict::Seed::None) {
                Ran::Summary(summary) => println!("{}\t{label}\t{summary}", fixture.name),
                Ran::Refused(keys) => {
                    for key in &keys {
                        *totals.entry(format!("refused {key}")).or_default() += 1;
                    }
                    *totals.entry("refused".into()).or_default() += 1;
                    ledger.push_str(&format!(
                        "{}\t{label}\trefused {}\n",
                        fixture.name,
                        keys.join(" ")
                    ));
                }
                Ran::Class(class, detail) => {
                    *totals.entry(class.into()).or_default() += 1;
                    if let Some(detail) = &detail {
                        println!("{}\t{label}\t{class}\t{detail}", fixture.name);
                    }
                    let class = match detail {
                        Some(detail) => format!("{class} {detail}"),
                        None => class.into(),
                    };
                    ledger.push_str(&format!("{}\t{label}\t{class}\n", fixture.name));
                }
            }
        }
    }
    println!("reply plans={} {totals:?}", fixtures.len());
    if against_core {
        strict::check_reply_ledger(&ledger);
        assert_eq!(totals.get("differs").copied().unwrap_or(0), 0);
    }
}

#[test]
#[ignore = "runs the generated reply schedules in the hourly suite"]
fn current_engine_reply_schedules() {
    matrix(false);
}

#[test]
#[ignore = "runs the generated reply schedules in the hourly suite"]
fn replies_compare_on_every_admitted_plan() {
    matrix(true);
}

#[test]
fn source_slice_must_be_admitted() {
    let fixture = plans::fixtures().remove(0);
    assert_eq!(fixture.name, "source-slice");
    let admission = exact_core_link::admit(&fixture.plan).unwrap();
    assert!(admission.missing.is_empty(), "{:?}", admission.missing);
}

#[test]
fn fetch_slices_must_be_admitted() {
    for fixture in plans::fixtures()
        .into_iter()
        .filter(|f| matches!(f.kind, plans::Kind::Fetch | plans::Kind::Route))
    {
        let admission = exact_core_link::admit(&fixture.plan).unwrap();
        assert!(
            admission.missing.is_empty(),
            "{} {:?}",
            fixture.name,
            admission.missing
        );
    }
}

#[test]
fn fetch_mutations_must_be_admitted_in_each_mode() {
    for fixture in plans::fixtures()
        .into_iter()
        .filter(|f| f.kind == plans::Kind::Mutation)
    {
        let admission = exact_core_link::admit(&fixture.plan).unwrap();
        assert!(
            admission.missing.is_empty(),
            "{} {:?}",
            fixture.name,
            admission.missing
        );
    }
}

#[test]
fn refused_source_delivery_keeps_the_presented_value_reports_failure_and_spends_the_ticket() {
    let source = r#"component App
  resource answer = read() as shape number
  derive level = answer == 0 ? 1 : answer
  view
    column
      text `number ${answer}` role="heading" aria-level=level testId="answer"
      text `${pending(answer)} ${failed(answer)}` testId="phase"
      button "Retry" press=retry width=96 testId="retry"
  action retry
    refresh answer
"#;
    let plan = contract::compile(source).unwrap();
    let mut host = Carrier::new(hosts(&plan, false).unwrap().0, Calls::take_calls);
    let boot = host.receipt(&Input::Open("/"));
    assert_eq!(boot.releases.len(), 1);
    assert_eq!(boot.revision, Ok(Some(Verdict::Accepted)));
    let refused = host.receipt(&Input::Reply(0, Answer::Value(7)));
    assert_eq!(refused.outcome, Outcome::Delivery(Verdict::CommitRefused));
    assert_eq!(refused.revision, Ok(Some(Verdict::Accepted)));
    let text = |receipt: &Receipt, at: usize| format!("{:?}", receipt.texts.values().nth(at));
    assert_eq!(
        text(&refused, 1),
        text(&boot, 1),
        "the presented value is kept"
    );
    assert!(
        text(&refused, 2).contains("false true"),
        "{}",
        text(&refused, 2)
    );
    assert!(refused.releases.is_empty() && refused.cancelled.is_empty());
    let late = host.receipt(&Input::Reply(0, Answer::Value(2)));
    assert_eq!(late.outcome, Outcome::Delivery(Verdict::Consumed));
    assert_eq!(late.texts, refused.texts);
    let reissued = host.receipt(&Input::Press("retry"));
    assert_eq!(reissued.releases.len(), 1);
    assert_eq!(
        reissued.texts, boot.texts,
        "the replacement request is already pending"
    );
    let landed = host.receipt(&Input::Reply(1, Answer::Value(2)));
    assert_eq!(landed.outcome, Outcome::Delivery(Verdict::Accepted));
    assert!(landed.scene.published);
}

/// A durable completion answers no one-shot work. Delivered to an app call or to HTTP
/// work it is a refused reply that spends the capability, in the core as in the current
/// engine, journal and scene alike; a core that took it for the work's answer is caught.
#[test]
fn a_durable_completion_is_a_refused_reply_in_both_engines() {
    use Answer::{Durable, Value};
    use Input::{Open, Reply};
    for name in ["source-slice", "app-source", "state-arguments"] {
        let fixture = plans::fixtures()
            .into_iter()
            .find(|p| p.name == name)
            .unwrap();
        let steps = [Reply(0, Durable), Reply(0, Value(1))];
        match run_named(&fixture, "durable", &steps, true, strict::Seed::None) {
            Ran::Class("equal" | "unit", _) => {}
            Ran::Class(class, detail) => panic!("{name}: {class} {detail:?}"),
            Ran::Refused(keys) => panic!("{name}: refused {keys:?}"),
            Ran::Summary(summary) => panic!("{name}: {summary}"),
        }
        let core = || {
            let mut carrier =
                Carrier::new(hosts(&fixture.plan, false).unwrap().0, Calls::take_calls);
            carrier.receipt(&Open("/"));
            carrier
        };
        let mut host = core();
        let refused = host.receipt(&Reply(0, Durable));
        assert_eq!(refused.outcome, Outcome::Delivery(Verdict::ReplyRefused));
        let spent = host.receipt(&Reply(0, Value(1)));
        assert_eq!(spent.outcome, Outcome::Delivery(Verdict::Consumed));
        let mut taken = Run::default();
        compare(
            &mut taken,
            "a durable completion taken for the answer",
            core().receipt(&Reply(0, Value(1))),
            core().receipt(&Reply(0, Durable)),
        );
        assert!(taken.other.is_some(), "{name}: the seed is not caught");
    }
}

#[test]
fn reply_comparison_catches_each_seed_at_its_own_checkpoint() {
    use Answer::Value;
    use Input::{Open, Press, Reply};
    let fixture = plans::fixtures()
        .into_iter()
        .find(|p| p.name == "state-arguments")
        .unwrap();
    let boot = || {
        let mut carrier = Carrier::new(reference_host(&fixture.plan).unwrap(), |_| Vec::new());
        let initial = carrier.receipt(&Open("/"));
        assert_eq!(initial.releases.len(), 2);
        carrier
    };
    let mut wrong_ticket = Run::default();
    compare(
        &mut wrong_ticket,
        "wrong ticket",
        boot().receipt(&Reply(1, Value(1))),
        boot().receipt(&Reply(0, Value(1))),
    );
    let ticket = wrong_ticket.other.unwrap();
    assert!(
        ticket.contains("turn journal")
            && ticket.contains("Deliver(1)")
            && ticket.contains("Deliver(2)"),
        "{ticket}"
    );

    let mut changed_body = Run::default();
    compare(
        &mut changed_body,
        "changed body field",
        boot().receipt(&Reply(0, Value(2))),
        boot().receipt(&Reply(0, Value(1))),
    );
    let field = changed_body.other.unwrap();
    assert!(
        field.contains("number 1") && field.contains("number 2"),
        "{field}"
    );

    let mut dropped_cancellation = Run::default();
    let mut dropped = boot().receipt(&Press("refresh"));
    assert_eq!(dropped.cancelled.len(), 1);
    dropped.cancelled.clear();
    compare(
        &mut dropped_cancellation,
        "dropped cancellation",
        dropped,
        boot().receipt(&Press("refresh")),
    );
    let cancellation = dropped_cancellation.other.unwrap();
    assert!(
        cancellation.contains("cancelled tickets: core [], interim [1]"),
        "{cancellation}"
    );
    println!("seed refusals {ticket}\n{field}\n{cancellation}");
}

#[test]
fn an_optional_reply_field_reaches_a_later_action_and_matches_the_cold_scene() {
    let source = r#"shape Item
  note: option<string>
shape Answer
  item: Item
source read() as shape Answer
  url "https://source.example/answer"
component App
  resource answer = read() as shape Answer
  state seen = "unset"
  action remember
    seen = match answer.item.note { case some(value) => value, case none => "none" }
  view
    column
      text seen testId="seen"
      button "Remember" press=remember width=96 testId="remember"
"#;
    let plan = contract::compile(source).unwrap();
    for (answer, seen) in [
        (Answer::Value(1), "yes"),
        (Answer::OptionalMissing, "none"),
        (Answer::Null, "none"),
        (Answer::Mistyped, "none"),
        (Answer::Missing, "none"),
    ] {
        let mut core = Carrier::new(hosts(&plan, false).unwrap().0, Calls::take_calls);
        let mut current = Carrier::new(reference_host(&plan).unwrap(), |_| Vec::new());
        let mut run = Run::default();
        for input in [
            Input::Open("/"),
            Input::Reply(0, answer),
            Input::Press("remember"),
        ] {
            compare(
                &mut run,
                &format!("{input:?}"),
                core.receipt(&input),
                current.receipt(&input),
            );
        }
        assert!(run.class() < 2, "{:?}", run.other.or(run.summed));
        let expected = format!("state seen = \"{seen}\"");
        assert_eq!(source.matches("state seen = \"unset\"").count(), 1);
        let cold_source = source.replace("state seen = \"unset\"", &expected);
        let cold_plan = contract::compile(&cold_source).unwrap();
        let mut cold = Carrier::new(hosts(&cold_plan, false).unwrap().0, Calls::take_calls);
        let cold = cold.receipt(&Input::Open("/"));
        let live = observe(&mut core.host, true);
        let difference = classify::classify(&live, &cold.scene);
        assert_eq!((difference.geometry, difference.other), (None, None));
    }
}

#[test]
fn a_work_capability_cannot_reach_another_construction() {
    let fixture = plans::fixtures().remove(0);
    let mut old = Carrier::new(hosts(&fixture.plan, false).unwrap().0, Calls::take_calls);
    old.receipt(&Input::Open("/"));
    let (cap, work) = &old.issued[0];
    for (session, expected) in [(8, Verdict::WrongSession), (7, Verdict::StaleGeneration)] {
        let mut engine = CoreEngine::new(&fixture.plan, session, measured()).unwrap();
        engine.open("/").unwrap();
        let calls = engine.take_calls();
        assert_eq!(calls.len(), 2);
        let value = Answer::Value(1).for_release(work);
        assert_eq!(engine.deliver(cap, value.clone()), expected);
        assert_eq!(
            engine.deliver(&calls[0].capability, value),
            Verdict::Accepted
        );
    }
}
