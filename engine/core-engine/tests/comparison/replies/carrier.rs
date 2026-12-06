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
    /// The host cannot apply the next revision it takes: it refuses it and presents what
    /// the engine sends in its place.
    RefuseNext,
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
    /// A refused navigation whole: its reason, its detail and its fix.
    Open(Result<String, exact_location::Refusal>),
    Press(Result<(Verdict, Verdict), String>),
    Delivery(Verdict),
    Clock(Verdict, Verdict),
    LendClock(Verdict),
    Observed,
}

/// A revision the host took and did not present: one it refused, or one it could not
/// apply.
struct Unpresented {
    /// The publication it changes, by its ordinal among those the host took; none for a
    /// whole snapshot.
    base: Option<u64>,
    /// The scene it gives a copy of the host's own, or why it gives none.
    scene: Result<classify::Observation, String>,
}

struct Receipt {
    outcome: Outcome,
    revision: Result<Option<Verdict>, String>,
    unpresented: Option<Unpresented>,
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
    refuse_next: bool,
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
            refuse_next: false,
            unacknowledged: None,
            cancelled: BTreeSet::new(),
        }
    }

    fn receipt(&mut self, input: &Input) -> Receipt {
        let outcome = match *input {
            Input::Resize(viewport) => Outcome::Resize(self.host.engine.resize(viewport)),
            Input::Open(url) => Outcome::Open(self.host.engine.open(url)),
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
            Input::RefuseNext => {
                self.refuse_next = true;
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

    /// What a revision the host does not present holds: the scene it gives a copy of the
    /// host's own, numbered as the host numbers its nodes, and that scene's handles as
    /// the engine numbers them. It is held to the laws of a handle as a revision the
    /// host applies is.
    fn unpresented(
        &mut self,
        revision: &exact_scene::Revision,
    ) -> (Unpresented, Option<Vec<scene::Handle>>) {
        let h = &revision.header;
        let (mut copy, mut identities) = (self.host.scene.clone(), self.host.identities.clone());
        // The copy holds this revision, so its places are the engine's answer there and no
        // earlier one: a revision with no answer has no node placed.
        let stated = self.host.answers.get(&at(h)).cloned();
        identities.state(at(h), stated.unwrap_or_default());
        let scene = match self.host.laws.broken(revision) {
            Some(law) => Err(format!("handle law: {law}")),
            None => copy.apply(revision).map(|()| {
                // The engine's reader is held alone to this answer as to one presented.
                let unpresented = format!("unpresented revision {}", h.revision);
                self.host.alone.add(&unpresented, identities.alone(&copy));
                classify::Observation::read(true, &copy, &mut identities, BTreeMap::new())
            }),
        };
        let handles = scene.is_ok().then(|| scene::handles(&copy));
        let base = (h.whole == 0).then(|| ordinal(h.base, &self.host.received));
        (Unpresented { base, scene }, handles)
    }

    /// Take the next revision and refuse it unapplied, then present what the engine sends
    /// in its place, which is a whole scene. What the refused revision held is kept.
    fn refused(&mut self) -> (Result<Option<Verdict>, String>, Option<Unpresented>) {
        let revision = match self.host.take_as(true) {
            Ok(Some(revision)) => revision,
            Ok(None) => return (Ok(None), None),
            Err(refusal) => return (Err(refusal), None),
        };
        self.refuse_next = false;
        let (held, refused) = self.unpresented(&revision);
        let h = revision.header;
        let refusal = Acknowledgement::new(h.session, h.revision, h.generation);
        let receipt = match self.host.engine.refuse(refusal) {
            Verdict::Accepted => match self.host.receive() {
                Ok(None) => Err("nothing was sent in place of the refused revision".into()),
                Ok(Some(_)) if self.host.scene.header.whole == 0 => {
                    Err("a change was sent in place of the refused revision".into())
                }
                // No turn ran between the two: the scene sent in place of a refused
                // revision holds the handles that revision gave.
                Ok(Some(verdict)) => match (refused, scene::handles(&self.host.scene)) {
                    (Some(refused), sent) if refused != sent => Err(format!(
                        "handle law: the scene sent in place of a refused revision holds other handles: {sent:?}, refused {refused:?}"
                    )),
                    _ => Ok(Some(verdict)),
                },
                receipt => receipt,
            },
            verdict => Ok(Some(verdict)),
        };
        (receipt, Some(held))
    }

    fn observe(&mut self, outcome: Outcome) -> Receipt {
        let mut unpresented = None;
        let revision = if self.refuse_next {
            let (receipt, held) = self.refused();
            unpresented = held;
            receipt
        } else if self.hold_next {
            self.host.take().and_then(|revision| {
                let Some(revision) = revision else {
                    return Ok(None);
                };
                if let Err(refusal) = self.host.apply(&revision) {
                    self.host.unapplied = Some(revision);
                    return Err(refusal);
                }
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
        if let Some(revision) = self.host.unapplied.take() {
            unpresented = Some(self.unpresented(&revision).0);
        }
        // A carrier's host is given its scene by its own take alone, so the places read of
        // it are the answer recorded with the revision it holds, and none asked later.
        let held = Some(at(&self.host.scene.header));
        let placed = self.host.identities.stated_at() == held;
        assert!(
            placed || self.host.scene.tables().items.is_empty(),
            "a scene whose places are no answer at its revision"
        );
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
            unpresented,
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

/// Give each summed field of a classified scene the measured stack that sums to it, or the
/// row of a drifting column it places, or keep the reason it has neither as a difference
/// of its own.
fn stacks(
    d: &mut classify::Difference,
    scene_fields: usize,
    explained: Result<Vec<summed::Explained>, String>,
) -> Option<String> {
    let explained = match explained {
        Ok(explained) => explained,
        Err(reason) => {
            d.note(classify::Kind::Other, reason.clone());
            unexplained_hits(d);
            return Some(reason);
        }
    };
    let mut entries = d.every[..scene_fields]
        .iter_mut()
        .filter(|(kind, _)| *kind == "summed");
    let (mut first, mut drifts) = (None, false);
    let mut widths = Vec::new();
    for explained in &explained {
        let entry = entries.next().expect("classified scene coordinate");
        match explained {
            summed::Explained::Sum(sum) => {
                entry.1 = sum.detail();
                first.get_or_insert_with(|| sum.detail());
            }
            summed::Explained::Row(row) => {
                drifts = true;
                *entry = (row.kind(), row.detail());
            }
            summed::Explained::Widths {
                node,
                values: [core, current],
            } => {
                *entry = (named::NAMED, format!("{}: node {node} x sums two preceding widths, core {core:?}, current {current:?}", named::WIDTHS));
                widths.push(format!("node {node}'s left edges"));
            }
        }
    }
    assert!(
        entries.next().is_none(),
        "every summed field has its measured stack"
    );
    d.summed = first;
    if drifts {
        unexplained_hits(d);
    }
    for (kind, detail) in &mut d.every {
        if *kind == "summed hit" && widths.iter().any(|edge| detail.contains(edge)) {
            if let Some(edge) = detail.strip_suffix(coordinate::SUMMED) {
                *detail = format!("{edge}, the sum of preceding widths");
            }
        }
    }
    None
}

/// A tap explained by an edge whose sum is refused, or on a turn that holds a drifting
/// column, whose edges are no sums, is explained no longer.
fn unexplained_hits(d: &mut classify::Difference) {
    for (kind, detail) in &mut d.every {
        if *kind == "summed hit" {
            let edge = detail.strip_suffix(coordinate::SUMMED).unwrap();
            (*kind, *detail) = ("other", format!("{edge}, which differ"));
            d.other.get_or_insert_with(|| detail.clone());
        }
    }
}

/// The coordinates past the unit of two classified scenes, each explained by its texts or,
/// where the run's plan holds the column drift, as a row of a drifting column.
fn explain(
    run: &Run,
    a: &classify::Observation,
    b: &classify::Observation,
) -> Result<Vec<summed::Explained>, String> {
    if run.rows.contains(&named::DRIFT) {
        return summed::explain_drift(a, b);
    }
    if run.rows.contains(&named::WIDTHS) {
        return summed::explain_tab_widths(&a.scene, &b.scene);
    }
    let sums = summed::explain(&a.scene, &b.scene)?;
    Ok(sums.into_iter().map(summed::Explained::Sum).collect())
}

/// What the two hosts did not present is compared as they compare what they present: a
/// refused revision, or one that did not apply, on the scene it gives a copy of its
/// host's own.
fn compare_unpresented(
    run: &mut Run,
    step: &str,
    a: Option<Unpresented>,
    b: Option<Unpresented>,
    explained: bool,
) {
    const NAME: &str = "unpresented revision";
    let (a, b) = match (a, b) {
        (None, None) => return,
        (Some(a), Some(b)) => (a, b),
        (a, b) => {
            let (a, b) = (a.is_some(), b.is_some());
            return run.difference(step, format!("{NAME}: core {a}, interim {b}"));
        }
    };
    run.compare(step, &format!("{NAME} base"), a.base, b.base);
    // A revision that gives a copy of its host's scene nothing fails the turn on either
    // side, whatever the other did: two that fail alike were never compared.
    let (a, b) = match (a.scene, b.scene) {
        (Ok(a), Ok(b)) => (a, b),
        (a, b) => {
            let (a, b) = (a.err(), b.err());
            let detail = format!("{NAME} gave no scene: core {a:?}, interim {b:?}");
            return run.difference(step, detail);
        }
    };
    let mut d = classify::classify(&a, &b);
    if d.summed.take_if(|_| explained).is_some() {
        let fields = d.every.len();
        stacks(&mut d, fields, explain(run, &a, &b));
    }
    let named = |detail: &mut String| *detail = format!("{NAME}: {detail}");
    let slots = [&mut d.geometry, &mut d.summed, &mut d.other];
    slots.into_iter().flatten().for_each(named);
    d.every.iter_mut().for_each(|(_, detail)| named(detail));
    run.found(step, d);
}

/// Where `explained`, as the reply matrix records it, a summed difference stands only
/// where the test finds the texts that sum to it; a scroll offset stacks none. The reason
/// a summed coordinate of the presented scenes has no such texts is returned.
fn compare_as(
    run: &mut Run,
    step: &str,
    a: Receipt,
    b: Receipt,
    explained: bool,
) -> Option<String> {
    run.compare(step, "verdict", a.outcome, b.outcome);
    run.compare(step, "carrier order", a.carrier_order, b.carrier_order);
    compare_releases(run, step, &a.releases, &b.releases);
    run.compare(step, "cancelled tickets", a.cancelled, b.cancelled);
    let mut d = classify::classify(&a.scene, &b.scene);
    let sums = d
        .summed
        .take_if(|_| explained)
        .map(|_| explain(run, &a.scene, &b.scene));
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
    let unexplained = sums.and_then(|sums| stacks(&mut d, scene_fields, sums));
    run.found(step, d);
    compare_unpresented(run, step, a.unpresented, b.unpresented, explained);
    // A revision that did not apply fails the turn on either side, whatever the other
    // did: the scene its host holds is then out of date.
    let applied = |receipt: &Result<Option<Verdict>, String>| {
        matches!(receipt, Ok(None) | Ok(Some(Verdict::Accepted)))
    };
    if !(applied(&a.revision) && applied(&b.revision)) {
        let (a, b) = (&a.revision, &b.revision);
        run.difference(
            step,
            format!("revision did not apply: core {a:?}, interim {b:?}"),
        );
    }
    run.compare(step, "revision", a.revision, b.revision);
    run.compare(step, "later read", a.texts, b.texts);
    run.compare(step, "URL", a.url, b.url);
    run.compare(step, "deadline", a.deadline, b.deadline);
    run.compare(step, "armed deadline", a.arm, b.arm);
    run.compare(step, "held completions", a.held, b.held);
    unexplained
}
