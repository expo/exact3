//! One plan through its schedules on the core and on the current engine, each turn classed
//! on its own (LLP 1190 C10). The carrier, the receipt and its comparison are the reply
//! matrix's; this adds the schedule shapes the property names and the count by turn.
use super::*;
use contract_difftest::rng::Rng;
use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// One step of a schedule.
#[allow(private_interfaces)]
#[derive(Clone, Debug)]
pub(crate) enum Step {
    /// An input of the reply matrix.
    In(Input),
    /// A press on the nth node of the reference's scene that takes input.
    Press(usize),
    /// Text typed into that node.
    Type(usize, &'static str),
    /// The nth scrolling node of the reference's scene, scrolled to its end.
    Scroll(usize),
    Back,
    /// An answer to the oldest request the reference still waits on, or to the newest.
    Answer(bool, Answer),
    /// A schedule's first step: the host refuses the revision the open publishes.
    RefuseFirst,
    /// A schedule's first step: the host presents the revision the open publishes and
    /// does not acknowledge it.
    HoldFirst,
    /// Each host notes the nth node of its scene that takes input as it shows it now:
    /// its revision, its node and the node's generation. No engine is asked anything.
    Aim(usize),
    /// A press on the node last aimed at, as the revision that showed it named it.
    Fire,
}

impl Step {
    pub(crate) fn press(id: &'static str) -> Self {
        Self::In(Input::Press(id))
    }
    /// The host holds the next revision without acknowledging it.
    pub(crate) fn held() -> Self {
        Self::In(Input::HoldNext)
    }
    pub(crate) fn typed(id: &'static str, text: &'static str) -> Self {
        Self::In(Input::Type(id, text))
    }
    pub(crate) fn open(location: &'static str) -> Self {
        Self::In(Input::Open(location))
    }
    /// The host's body font changes to 20 points.
    pub(crate) fn body() -> Self {
        Self::body_at(LARGE.font)
    }
    /// The host's body font changes to `font` points.
    pub(crate) fn body_at(font: f32) -> Self {
        Self::In(Input::Resize(Viewport { font, ..VIEWPORT }))
    }
    /// The host narrows to 200 points.
    pub(crate) fn narrow() -> Self {
        Self::In(Input::Resize(Viewport {
            width: 200.,
            ..VIEWPORT
        }))
    }
    /// The host refuses the next revision it takes.
    pub(crate) fn refuse() -> Self {
        Self::In(Input::RefuseNext)
    }
}

/// The comparison's viewport at a 20-point body.
const LARGE: Viewport = Viewport {
    font: 20.,
    ..VIEWPORT
};

/// The body font the reply matrix's hosts boot with.
const BODY: f32 = VIEWPORT.font;

/// How one turn compared.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Class {
    /// Every observation is equal, each coordinate to the bit.
    Equal,
    /// Every observation is equal and each coordinate is within the unit.
    Unit(String),
    /// A coordinate past the unit that the measured texts it stacks sum to: the turn's
    /// first, and every one it holds, each once, as its node, field and texts with the
    /// two values exactly (`witness`).
    Summed(String, BTreeSet<String>),
    /// Anything else, with the first difference, or the first that an awaited row holds.
    Differs(String),
    /// The reference gave nothing to compare with.
    Unjudged(String),
}

pub(crate) struct Judged {
    pub step: String,
    /// The engine was asked to take nothing: the host observed, or held, refused or
    /// acknowledged a revision.
    pub checkpoint: bool,
    /// The step of the schedule that ran this turn.
    pub at: usize,
    pub class: Class,
    /// The points asked at which the two scenes select different nodes: those an edge
    /// within the unit explains, those a summed edge explains, those between edges that
    /// differ, and those no edge explains.
    pub hits: [usize; 4],
    /// The first entry of each of those four, as the comparison recorded it.
    pub tapped: [Option<String>; 4],
    /// The nodes of the scenes compared, as `classify::Difference::placed` counts them.
    pub placed: [usize; 4],
    /// Of a differing turn: what awaited rows explain the whole of its difference, each
    /// held to its witness. None where anything else of the turn differs.
    pub excused: Option<Excused>,
}

/// A differing turn that awaited rows explain whole.
#[derive(Default)]
pub(crate) struct Excused {
    /// How many differences each row explains.
    pub rows: BTreeMap<&'static str, usize>,
    /// The coordinates past the unit that their texts sum to, as of a summed turn.
    pub sums: BTreeSet<String>,
}

/// What a turn does to one engine. A reply is built once, from the reference's release,
/// and the same bytes reach both engines.
enum Act<'a> {
    In(&'a Input),
    Deliver(usize, Reply, bool),
    /// An event at a node, named as the comparison numbers the nodes of both scenes.
    Node(u32, Touch),
    Back,
    /// A press as the host posts one: at the target the core's host aimed at, and the
    /// current engine's.
    Shown(exact_scene::Target, exact_scene::Target),
}

/// A summed coordinate as the record holds it: its node, its field, the number of its
/// texts and the two values, exactly as the scenes hold them. The units before them are
/// those values' difference rounded for a reader, and decide nothing: two coordinates
/// shown as the same units are one line only where both values are the same.
fn witness(detail: &str) -> &str {
    let named = detail.split(": ").last().unwrap_or(detail);
    named.strip_suffix(coordinate::SUMMED).unwrap_or(named)
}

/// Every summed coordinate of a turn's entries, each once.
fn summed_witnesses(every: &[(String, &'static str, String)]) -> BTreeSet<String> {
    let sums = every.iter().filter(|(_, kind, _)| *kind == "summed");
    sums.map(|(_, _, detail)| witness(detail).to_owned())
        .collect()
}

/// What awaited rows explain of a turn whose every other observation agrees: nothing where
/// they explain none of it.
fn excused(run: &Run) -> Option<Excused> {
    let mut excused = Excused {
        rows: BTreeMap::new(),
        sums: summed_witnesses(&run.every),
    };
    for (_, _, detail) in run
        .every
        .iter()
        .filter(|(_, kind, _)| *kind == named::NAMED)
    {
        let mut rows = run.rows.iter().filter(|row| detail.contains(**row));
        let row = rows.next().expect("a named difference names its row");
        *excused.rows.entry(row).or_default() += 1;
    }
    (!excused.rows.is_empty()).then_some(excused)
}

#[derive(Clone, Copy)]
enum Touch {
    Press,
    Type(&'static str),
    Scroll,
}

fn perform<E: Engine + Deadlines>(carrier: &mut Carrier<E>, act: &Act, core: bool) -> Receipt {
    match act {
        Act::Shown(a, b) => {
            let target = if core { a } else { b };
            let verdicts = carrier.host.send(Event::Shown {
                revision: target.revision,
                generation: target.generation,
                input: Box::new(Event::Press { node: target.node }),
            });
            carrier.observe(Outcome::Press(Ok(verdicts)))
        }
        Act::In(input) => carrier.receipt(input),
        Act::Deliver(index, reply, replay) => carrier.deliver(*index, reply.clone(), *replay),
        Act::Back => {
            let verdicts = carrier.host.send(Event::Back);
            carrier.observe(Outcome::Press(Ok(verdicts)))
        }
        Act::Node(normal, touch) => {
            let raw = (carrier.host.identities.map().into_iter())
                .find(|(_, n)| n == normal)
                .map(|(raw, _)| raw);
            let outcome = match raw {
                None => Err(format!("no node {normal}")),
                Some(node) => Ok(carrier.host.send(match *touch {
                    Touch::Press => Event::Press { node },
                    Touch::Type(text) => Event::Text {
                        node,
                        text: text.into(),
                    },
                    Touch::Scroll => Event::Scroll {
                        node,
                        motion: ScrollMotion::End,
                        position: None,
                    },
                })),
            };
            carrier.observe(Outcome::Press(outcome))
        }
    }
}

/// The nodes of a host's scene that take input, or that scroll, as the comparison
/// numbers them.
fn targets<E: Engine + Deadlines>(host: &Host<E>, scrolling: bool) -> Vec<u32> {
    (host.scene.tables().items.into_iter())
        .filter(|item| {
            if scrolling {
                item.node.flags & exact_scene::flag::SCROLLS != 0
            } else {
                host.scene.takes_input(item.node.node)
            }
        })
        .map(|item| host.identities.get(item.node.node))
        .collect()
}

/// The base the held revision states: none for a whole snapshot, else the ordinal of the
/// publication it changes among those this host presented.
fn base<E: Engine + Deadlines>(host: &Host<E>) -> Option<u64> {
    let header = &host.scene.header;
    (header.whole == 0).then(|| ordinal(header.base, &host.received))
}

/// A step's name in a report: its kind, without the bytes of an answer.
fn name(step: &Step) -> String {
    let short = |answer: &Answer| {
        let text = format!("{answer:?}");
        text.split('(').next().unwrap_or_default().to_owned()
    };
    match step {
        Step::In(Input::Reply(i, a)) => format!("Reply({i}, {})", short(a)),
        Step::In(Input::Replay(i, a)) => format!("Replay({i}, {})", short(a)),
        Step::In(Input::Drain(reverse, a)) => format!("Drain({reverse}, {})", short(a)),
        Step::Answer(newest, a) => format!("Answer({newest}, {})", short(a)),
        Step::In(Input::Resize(v)) => format!("Resize({}x{}@{})", v.width, v.height, v.font),
        Step::In(input) => format!("{input:?}"),
        other => format!("{other:?}"),
    }
}

/// A schedule as its steps' names.
pub(crate) fn spelt(steps: &[Step]) -> String {
    steps.iter().map(name).collect::<Vec<_>>().join(", ")
}

/// The core and the current engine at one plan, and every turn they have taken.
pub(crate) struct Pair<A: Engine, B: Engine = Interim> {
    core: Carrier<A>,
    reference: Carrier<B>,
    pub judged: Vec<Judged>,
    /// The schedule ended: at a turn that differs, or one the reference could not take.
    stopped: bool,
    schedule: String,
    at: usize,
    /// The body font the host last asked for.
    body: f32,
    /// Revisions the host refused and both engines replaced, and turns taken while a
    /// presented revision was unacknowledged.
    pub refused: usize,
    pub unacknowledged: usize,
    /// What each host last aimed at.
    aimed: Option<(exact_scene::Target, exact_scene::Target)>,
    /// The awaited rows whose named differences this plan may show.
    rows: Vec<&'static str>,
    /// The plan, the step the boot was given and the steps begun since, which
    /// `own_turn` takes again.
    plan: Plan,
    first: Option<Step>,
    begun: Vec<Step>,
    /// The turns are run and none is compared.
    apart: bool,
}

impl<A: Engine + Deadlines + Calls + Placed, B: Engine + Deadlines + Placed> Pair<A, B> {
    /// Both engines at one plan: the core as `wrap` gives it, and the current engine as
    /// `beside` gives it, which is as it is except where one defect is seeded in both.
    pub(crate) fn boot(
        plan: &Plan,
        schedule: &str,
        wrap: &dyn Fn(CoreEngine) -> A,
        beside: &dyn Fn(Interim) -> B,
        rows: &[&'static str],
        first: Option<&Step>,
    ) -> Self {
        let engine = CoreEngine::new(plan, 7, measured()).expect("an admitted plan constructs");
        let reference = beside(reference_host(plan).unwrap().engine);
        let mut pair = Self {
            core: Carrier::new(Host::new(wrap(engine), plan), Calls::take_calls),
            reference: Carrier::new(Host::new(reference, plan), |_| Vec::new()),
            judged: Vec::new(),
            stopped: false,
            schedule: schedule.into(),
            at: 0,
            body: BODY,
            refused: 0,
            unacknowledged: 0,
            aimed: None,
            rows: rows.to_vec(),
            plan: plan.clone(),
            first: first.cloned(),
            begun: Vec::new(),
            apart: false,
        };
        match first {
            Some(Step::RefuseFirst) => {
                pair.core.refuse_next = true;
                pair.reference.refuse_next = true;
            }
            Some(Step::HoldFirst) => {
                pair.core.hold_next = true;
                pair.reference.hold_next = true;
            }
            _ => {}
        }
        pair.turn("Open(\"/\")".into(), Act::In(&Input::Open("/")));
        pair
    }

    /// Count a turn. After one that differs the two engines hold different states, so the
    /// schedule ends there and what would follow is not counted as further differences.
    /// One that awaited rows explain whole leaves them in one state, and the schedule
    /// goes on.
    fn note(&mut self, step: String, class: Class) {
        self.judge(step, class, None, Default::default(), [0; 4]);
    }

    fn judge(
        &mut self,
        step: String,
        class: Class,
        excused: Option<Excused>,
        taps: ([usize; 4], [Option<String>; 4]),
        placed: [usize; 4],
    ) {
        let (hits, tapped) = taps;
        self.stopped |= matches!(class, Class::Differs(_)) && excused.is_none();
        let checkpoint = ["Observe", "HoldNext", "RefuseNext", "Acknowledge"].contains(&&*step);
        let step = format!("{}/{} {step}", self.schedule, self.judged.len());
        self.judged.push(Judged {
            step,
            checkpoint,
            at: self.at,
            class,
            hits,
            tapped,
            placed,
            excused,
        });
    }

    /// What a scroll meets, on a plan whose turns may show the engines' rules unlike.
    fn scroll(&self, act: &Act) -> Result<Option<scrolled::Scroll>, String> {
        let Act::Node(normal, Touch::Scroll) = act else {
            return Ok(None);
        };
        if !self.rows.contains(&scrolled::SCROLL) {
            return Ok(None);
        }
        fn raw<E: Engine>(host: &Host<E>, normal: u32) -> Option<u32> {
            let mut held = host.identities.map().into_iter();
            held.find(|(_, n)| *n == normal).map(|(raw, _)| raw)
        }
        let (a, b) = (&self.core.host, &self.reference.host);
        let (Some(x), Some(y)) = (raw(a, *normal), raw(b, *normal)) else {
            return Ok(None);
        };
        scrolled::Scroll::read((a, x), (b, y), ScrollMotion::End, || self.own_turn())
    }

    /// The two scenes of the turn the engines stand at: the hosts', or, where a revision
    /// is held and the hosts are behind, those of the steps before this one run again on
    /// two engines apart and then presented.
    fn own_turn(&self) -> [Snapshot; 2] {
        if self.core.unacknowledged.is_none() {
            return [
                self.core.host.scene.clone(),
                self.reference.host.scene.clone(),
            ];
        }
        let (_, before) = self.begun.split_last().expect("the scroll's step");
        let first = self.first.as_ref();
        let mut pair = Pair::boot(&self.plan, "apart", &|core| core, &as_it_is, &[], first);
        pair.apart = true;
        for (at, step) in before.iter().enumerate() {
            pair.step(at, step);
        }
        pair.settle(before.len());
        assert!(!pair.stopped && pair.core.unacknowledged.is_none());
        [pair.core.host.scene, pair.reference.host.scene]
    }

    /// One turn on the reference, then on the core, and their comparison.
    fn turn(&mut self, step: String, act: Act) {
        if self.apart {
            perform(&mut self.reference, &act, false);
            perform(&mut self.core, &act, true);
            return;
        }
        let stage = Cell::new("reference");
        let pending = self.reference.refuse_next;
        self.unacknowledged += usize::from(self.reference.unacknowledged.is_some());
        let mut replaced = false;
        let scroll = self.scroll(&act);
        let ran = catch_unwind(AssertUnwindSafe(|| {
            let expected = perform(&mut self.reference, &act, false);
            stage.set("core");
            let actual = perform(&mut self.core, &act, true);
            stage.set("comparison");
            let accepted: Result<Option<Verdict>, String> = Ok(Some(Verdict::Accepted));
            replaced = actual.revision == accepted && expected.revision == accepted;
            let bases = (base(&self.core.host), base(&self.reference.host));
            let mut run = Run {
                rows: self.rows.clone(),
                ..Run::default()
            };
            let mut actual = actual;
            match &scroll {
                Err(why) => run.difference(&step, why.clone()),
                Ok(None) => {}
                Ok(Some(scroll)) => {
                    use Outcome::Press;
                    let (Press(Ok(a)), Press(Ok(b))) = (&actual.outcome, &expected.outcome) else {
                        panic!("a scroll's outcome is two verdicts")
                    };
                    match scroll.verdicts(*a, *b) {
                        Ok(()) => {
                            actual.outcome = Press(Ok(*b));
                            run.scroll = Some(scroll.clone());
                        }
                        Err(why) => run.difference(&step, why),
                    }
                }
            }
            // A turn one engine refused, then a revision that did not apply, explain the
            // differences of the scene that follow them.
            run.compare(&step, "verdict", &actual.outcome, &expected.outcome);
            run.compare(&step, "revision", &actual.revision, &expected.revision);
            run.compare(&step, "revision base", bases.0, bases.1);
            let unexplained = compare_as(&mut run, &step, actual, expected, true);
            (run, unexplained)
        }));
        let detail = |detail: String| match detail.split_once('\t') {
            Some((_, detail)) => detail.to_owned(),
            None => detail,
        };
        let (mut hits, mut tapped): ([usize; 4], [Option<String>; 4]) = Default::default();
        let placed = ran.as_ref().map_or([0; 4], |(run, _)| run.placed);
        if let Ok((run, _)) = &ran {
            for (_, kind, detail) in &run.every {
                // One entry holds every point at which one pair of nodes is selected.
                let points = match detail.split_once("hit: at ") {
                    Some((_, at)) => at.split(" core selects ").next().unwrap(),
                    None => "",
                };
                let points = points.matches('(').count();
                let class = match *kind {
                    "unit hit" => 0,
                    "summed hit" => 1,
                    "other" if points == 0 => continue,
                    "other" if detail.ends_with(", which differ") => 2,
                    "other" => 3,
                    _ => continue,
                };
                hits[class] += points;
                // The witness is the entry with its first point alone.
                tapped[class].get_or_insert_with(|| {
                    let (before, rest) = detail.split_once("hit: at ").unwrap();
                    let (at, selected) = rest.split_once(" core selects ").unwrap();
                    let (first, more) = (at.split_inclusive(')').next().unwrap(), points - 1);
                    format!("{before}hit: at {first} and {more} more, core selects {selected}")
                });
            }
        }
        let excused = match &ran {
            Ok((run, _)) if run.other.is_none() => excused(run),
            _ => None,
        };
        let class = match ran {
            Ok((run, _)) if excused.is_some() => {
                let mut named = run.every.into_iter().filter(|e| e.1 == named::NAMED);
                Class::Differs(named.next().expect("an excused difference").2)
            }
            Ok((run, unexplained)) => match (run.other, run.summed, run.geometry) {
                // The reason a summed coordinate has no texts that sum to it is kept
                // beside whatever the turn names first.
                (Some(other), ..) => match unexplained {
                    Some(reason) if !other.ends_with(&reason) => {
                        Class::Differs(format!("{}; and {reason}", detail(other)))
                    }
                    _ => Class::Differs(detail(other)),
                },
                (None, Some(summed), _) => {
                    let summed = detail(summed);
                    let mut every = summed_witnesses(&run.every);
                    every.insert(witness(&summed).to_owned());
                    Class::Summed(summed, every)
                }
                (None, None, Some(unit)) => Class::Unit(detail(unit)),
                (None, None, None) => Class::Equal,
            },
            Err(panic) => {
                self.stopped = true;
                let message = (panic.downcast_ref::<String>().cloned())
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_else(|| "a panic without a message".into());
                match stage.get() {
                    "reference" => Class::Unjudged(format!("the reference panicked: {message}")),
                    stage => Class::Differs(format!("panic in the {stage}: {message}")),
                }
            }
        };
        // A refused revision ran where each engine sent a whole scene in its place.
        self.refused += usize::from(pending && !self.reference.refuse_next && replaced);
        self.judge(step, class, excused, (hits, tapped), placed);
    }

    fn reply(&mut self, step: String, index: usize, answer: Answer, replay: bool) {
        let Some((_, release)) = self.reference.issued.get(index) else {
            let released = self.reference.issued.len();
            let gap = format!("the reference released {released} requests, none numbered {index}");
            return self.note(step, Class::Unjudged(gap));
        };
        let reply = answer.for_release(release);
        if index >= self.core.issued.len() {
            self.stopped = true;
            let (core, interim) = (self.core.issued.len(), self.reference.issued.len());
            let detail = format!("released work count: core {core}, interim {interim}");
            return self.note(step, Class::Differs(detail));
        }
        self.turn(step, Act::Deliver(index, reply, replay));
    }

    fn touch(&mut self, step: String, n: usize, touch: Touch) {
        let scrolling = matches!(touch, Touch::Scroll);
        if let Some(&node) = targets(&self.reference.host, scrolling).get(n) {
            self.turn(step, Act::Node(node, touch));
        }
    }

    /// Run one step. A step with nothing to act on (no request waiting, no revision held,
    /// no such node) is no turn and is not counted.
    pub(crate) fn step(&mut self, at: usize, step: &Step) {
        if self.stopped {
            return;
        }
        self.at = at;
        self.begun.push(step.clone());
        if let Step::In(Input::Resize(viewport)) = step {
            self.body = viewport.font;
        }
        let label = name(step);
        match step {
            Step::In(Input::Drain(reverse, answer)) => {
                for _ in 0..32 {
                    let Some(next) = self.reference.next(*reverse) else {
                        return;
                    };
                    self.reply(label.clone(), next, *answer, false);
                    if self.stopped {
                        return;
                    }
                }
                self.stopped = true;
                self.note(label, Class::Unjudged("draining never settled".into()));
            }
            Step::Answer(newest, answer) => {
                if let Some(next) = self.reference.next(*newest) {
                    self.reply(label, next, *answer, false);
                }
            }
            Step::In(Input::Reply(index, answer)) => self.reply(label, *index, *answer, false),
            Step::In(Input::Replay(index, answer)) => self.reply(label, *index, *answer, true),
            Step::In(Input::Acknowledge) => {
                let held = (
                    self.core.unacknowledged.is_some(),
                    self.reference.unacknowledged.is_some(),
                );
                match held {
                    (true, true) => self.turn(label, Act::In(&Input::Acknowledge)),
                    (false, false) => {}
                    (core, interim) => {
                        self.stopped = true;
                        let detail = format!("held revision: core {core}, interim {interim}");
                        self.note(label, Class::Differs(detail));
                    }
                }
            }
            Step::In(Input::Press(id) | Input::Type(id, _)) => {
                let found = self.reference.host.engine.sync(Question::Find {
                    test_id: (*id).into(),
                });
                if matches!(found, Ok(Answered::Node(Some(_)))) {
                    let Step::In(input) = step else {
                        unreachable!()
                    };
                    self.turn(label, Act::In(input));
                } else {
                    let gap = format!("the reference shows no {id:?}: {found:?}");
                    self.note(label, Class::Unjudged(gap));
                }
            }
            Step::In(input) => self.turn(label, Act::In(input)),
            Step::Press(n) => self.touch(label, *n, Touch::Press),
            Step::Type(n, text) => self.touch(label, *n, Touch::Type(text)),
            Step::Scroll(n) => self.touch(label, *n, Touch::Scroll),
            Step::Back => self.turn(label, Act::Back),
            Step::Aim(n) => {
                let aim = |host_targets: Vec<u32>, scene: &Snapshot, ids: &scene::Identities| {
                    let normal = *host_targets.get(*n)?;
                    let raw = ids.map().into_iter().find(|(_, node)| *node == normal)?.0;
                    let generation = scene.item(raw)?.node.generation;
                    Some(exact_scene::Target::new(
                        scene.header.revision,
                        raw,
                        generation,
                    ))
                };
                // The nth control of the current engine's scene, as each host shows it.
                let shown = targets(&self.reference.host, false);
                let (core, reference) = (&self.core.host, &self.reference.host);
                let aimed = aim(shown.clone(), &core.scene, &core.identities).zip(aim(
                    shown,
                    &reference.scene,
                    &reference.identities,
                ));
                self.aimed = aimed;
            }
            Step::Fire => {
                if let Some((core, reference)) = self.aimed {
                    self.turn(label, Act::Shown(core, reference));
                }
            }
            // What the open's revision met was set before the open.
            Step::RefuseFirst | Step::HoldFirst => {}
        }
    }

    /// The end of the core's first scroller, as its host's scene places it.
    pub(crate) fn end(&self) -> f64 {
        let scene = &self.core.host.scene;
        let mut items = scene.tables().items.into_iter();
        let scrolls = |item: &exact_scene::Item| item.node.flags & exact_scene::flag::SCROLLS != 0;
        let list = items.find(scrolls).expect("a scroller").node.node;
        scrolled::maximum(scene, list)
    }

    /// Present whatever is held or pending, so the last turn's scene is compared.
    pub(crate) fn settle(&mut self, at: usize) {
        self.step(at, &Step::In(Input::Acknowledge));
        self.step(at, &Step::In(Input::Observe));
    }

    /// The next step of a drawn schedule: one the reference can take now.
    fn draw(&mut self, rng: &mut Rng, alphabet: &Alphabet) -> Step {
        const TEXTS: [&str; 3] = ["", "7", "First"];
        const SIZES: [(f32, f32); 3] = [(200., 640.), (480., 800.), (320., 640.)];
        let body = self.body;
        let reference = &mut self.reference;
        let held = reference.unacknowledged.is_some();
        let shown = |reference: &mut Carrier<B>, id: &str| {
            let found = reference
                .host
                .engine
                .sync(Question::Find { test_id: id.into() });
            matches!(found, Ok(Answered::Node(Some(_))))
        };
        for _ in 0..8 {
            let controls = targets(&reference.host, false).len() as u64;
            return match rng.below(26) {
                0..=4 if controls > 0 => Step::Press(rng.below(controls) as usize),
                5..=6 if controls > 0 => {
                    Step::Type(rng.below(controls) as usize, *rng.pick(&TEXTS))
                }
                7 => match targets(&reference.host, true).len() as u64 {
                    0 => continue,
                    scrolls => Step::Scroll(rng.below(scrolls) as usize),
                },
                8..=10 => {
                    let ids: Vec<_> = (alphabet.presses.iter().copied())
                        .filter(|id| shown(reference, id))
                        .collect();
                    match ids.is_empty() {
                        true => continue,
                        false => Step::In(Input::Press(*rng.pick(&ids))),
                    }
                }
                11 => {
                    let typed: Vec<_> = (alphabet.typed.iter().copied())
                        .filter(|(id, _)| shown(reference, id))
                        .collect();
                    match typed.is_empty() {
                        true => continue,
                        false => {
                            let (id, text) = *rng.pick(&typed);
                            Step::In(Input::Type(id, text))
                        }
                    }
                }
                12..=14 => Step::In(Input::Open(*rng.pick(&alphabet.urls))),
                15 => Step::Back,
                16..=20 if reference.next(false).is_some() => {
                    Step::Answer(rng.chance(1, 2), *rng.pick(&alphabet.answers))
                }
                21 => {
                    let (width, height) = *rng.pick(&SIZES);
                    Step::In(Input::Resize(Viewport {
                        width,
                        height,
                        font: body,
                    }))
                }
                22 if !held && !reference.hold_next => Step::In(Input::HoldNext),
                22 | 23 if held => Step::In(Input::Acknowledge),
                24 if !reference.refuse_next => Step::In(Input::RefuseNext),
                25 => Step::In(Input::Clock(50.)),
                _ => continue,
            };
        }
        Step::In(Input::Observe)
    }
}

/// What a drawn schedule chooses from beside the nodes the scene shows: the identifiers,
/// locations and answers the plan's matrix schedules use, and its declared routes.
pub(crate) struct Alphabet {
    presses: Vec<&'static str>,
    typed: Vec<(&'static str, &'static str)>,
    urls: Vec<&'static str>,
    answers: Vec<Answer>,
}

impl Alphabet {
    fn of(plan: &Plan, matrix: &[(&'static str, Vec<Input>)]) -> Self {
        let mut alphabet = Self {
            presses: Vec::new(),
            typed: Vec::new(),
            urls: vec!["/", "/no-such-place"],
            answers: vec![Answer::Failure(FailureKind::Network)],
        };
        let mut seen = BTreeSet::new();
        for input in matrix.iter().flat_map(|(_, steps)| steps) {
            if !seen.insert(format!("{input:?}")) {
                continue;
            }
            match *input {
                Input::Press(id) if !alphabet.presses.contains(&id) => alphabet.presses.push(id),
                Input::Type(id, text) => alphabet.typed.push((id, text)),
                Input::Open(url) if !alphabet.urls.contains(&url) => alphabet.urls.push(url),
                Input::Reply(_, answer) | Input::Drain(_, answer) | Input::Replay(_, answer)
                    if seen.insert(format!("{answer:?}")) =>
                {
                    alphabet.answers.push(answer)
                }
                _ => {}
            }
        }
        for route in plan.routes.iter() {
            let location: Vec<_> = (plan.str(route.pattern).split('/'))
                .map(|segment| {
                    if segment.starts_with(':') {
                        "a"
                    } else {
                        segment
                    }
                })
                .collect();
            let location = location.join("/");
            if !alphabet.urls.contains(&location.as_str()) {
                alphabet.urls.push(location.leak());
            }
        }
        alphabet
    }
}

/// A plan the core admits whole, with the schedules the reply and request matrices run it
/// through (none for a plan with neither a route nor a source).
pub(crate) struct Subject {
    pub name: String,
    pub plan: Plan,
    matrix: Vec<(&'static str, Vec<Input>)>,
}

impl Subject {
    /// A plan outside the census, which no matrix runs: admitted whole, as each of the
    /// census's is.
    pub(crate) fn of(name: &str, plan: Plan) -> Self {
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        assert!(
            missing.is_empty(),
            "{name} is not admitted whole: {missing:?}"
        );
        Self {
            name: name.into(),
            plan,
            matrix: Vec::new(),
        }
    }
}

/// Drive the shown features of each fixture through the turn schedules.
fn turn_matrix(fixture: &plans::Fixture) -> Vec<(&'static str, Vec<Input>)> {
    use Input::{Open, Press, Reply};
    match fixture.name.as_str() {
        "apple-fields/app" => vec![(
            "edit-field-traits",
            vec![
                Press("advance"),
                Input::Type("name", "Name"),
                Press("advance"),
                Input::Type("tinted", "Text"),
            ],
        )],
        "apple-tabs/app" => vec![
            (
                "select-and-return",
                vec![
                    Reply(0, Answer::Bytes(br#"[{"id":1,"title":"Item"}]"#)),
                    Press("tab-search"),
                    Press("tab-saved"),
                    Press("tab-home"),
                ],
            ),
            ("cover-and-uncover", vec![Press("cover"), Press("uncover")]),
        ],
        "web-fixture/viewport-pointer/style/app" => vec![(
            "reopen-viewport-style",
            vec![
                Input::Resize(Viewport {
                    width: 480.0,
                    ..VIEWPORT
                }),
                Open("/"),
                Input::Observe,
            ],
        )],
        _ => extra_schedules(fixture),
    }
}

/// The census's admitted plans, in its order.
pub(crate) fn subjects() -> Vec<Subject> {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let mut matrix: BTreeMap<_, _> = (plans::catalogue().into_iter())
        .map(|fixture| (fixture.name.clone(), turn_matrix(&fixture)))
        .collect();
    (crate::ledger::plan_census().lines())
        .filter_map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            (fields[0] == "plan" && fields[3] == "0").then(|| (fields[1], fields[2]))
        })
        .map(|(app, entry)| {
            let name = format!("{app}/{entry}");
            let plan = crate::ledger::compile_entry(&apps, app, entry);
            let missing = exact_core_link::admit(&plan).unwrap().missing;
            assert!(
                missing.is_empty(),
                "{name} is not admitted whole: {missing:?}"
            );
            Subject {
                matrix: matrix.remove(&name).unwrap_or_default(),
                name,
                plan,
            }
        })
        .collect()
}

/// The count of one plan's turns by class, and the first witness of each class that is not
/// agreement.
#[derive(Default)]
pub(crate) struct Reading {
    pub schedules: usize,
    pub turns: usize,
    pub equal: usize,
    pub unit: usize,
    pub summed: usize,
    pub differing: usize,
    pub unjudged: usize,
    /// The checkpoints, which ask the engine to take nothing and are no turns: how many,
    /// and those equal, within the unit, summed, differing and unjudged.
    pub checkpoints: [usize; 6],
    /// Revisions a host refused and both engines replaced, and turns taken while a
    /// presented revision was unacknowledged.
    pub refused: usize,
    pub unacknowledged: usize,
    pub first_unit: Option<(String, String)>,
    pub first_summed: Option<(String, String)>,
    /// Every coordinate past the unit that a summed turn or checkpoint holds, as the
    /// node, the field, the texts that sum to it and its two values, with the turns and
    /// the checkpoints that hold it.
    pub witnesses: BTreeMap<String, [usize; 2]>,
    /// The points asked at which the two scenes select different nodes, by what explains
    /// each: an edge within the unit, a summed edge, an edge that differs, or nothing.
    /// Of each: the points, and the turns and the checkpoints that hold one.
    pub hits: [[usize; 3]; 4],
    /// The first turn that holds one of each, and the entry it recorded first.
    pub tapped: [Option<(String, String)>; 4],
    /// The nodes read, over every turn and checkpoint, as
    /// `classify::Difference::placed` counts them.
    pub placed: [usize; 4],
    /// The differing turns by the field each names first, but for those awaited rows
    /// explain whole.
    pub findings: BTreeMap<String, Finding>,
    /// The differing turns and checkpoints that awaited rows explain whole, by row, and
    /// how many differences the row explains in them.
    pub named: BTreeMap<&'static str, [usize; 3]>,
    pub gaps: Vec<(String, String)>,
    /// Each engine's reader of places held alone, the core's and then the current
    /// engine's, at every answer its host's scene or a copy of it came to hold
    /// (`scene::Alone`), each breach named by its schedule and revision.
    pub readers: [scene::Alone; 2],
}

/// The differing turns of one plan that name one field.
pub(crate) struct Finding {
    pub count: usize,
    /// The first such turn and its first difference.
    pub step: String,
    pub detail: String,
    /// The schedule that holds the turn, through it.
    pub steps: Vec<Step>,
}

impl Reading {
    /// `count` drawn schedules of `length` steps, each begun by `first` where one is given.
    #[allow(clippy::too_many_arguments)]
    fn draw<A: Engine + Deadlines + Calls + Placed>(
        &mut self,
        (plan, rows): (&Plan, &[&'static str]),
        alphabet: &Alphabet,
        kind: &str,
        count: u64,
        first: Option<Step>,
        length: usize,
        wrap: &dyn Fn(CoreEngine) -> A,
    ) {
        for seed in 1..=count {
            let mut rng = Rng::new(seed);
            let schedule = format!("{kind}:{seed}");
            let mut pair = Pair::boot(plan, &schedule, wrap, &as_it_is, rows, None);
            let mut steps = Vec::new();
            for at in 0..length {
                let step = match (at, &first) {
                    (0, Some(first)) => first.clone(),
                    _ => pair.draw(&mut rng, alphabet),
                };
                pair.step(at, &step);
                steps.push(step);
            }
            pair.settle(length.saturating_sub(1));
            self.count(&steps, pair);
        }
    }

    fn count<A: Engine, B: Engine>(&mut self, steps: &[Step], pair: Pair<A, B>) {
        self.schedules += 1;
        self.refused += pair.refused;
        self.unacknowledged += pair.unacknowledged;
        let alone = [pair.core.host.alone, pair.reference.host.alone];
        for (held, read) in self.readers.iter_mut().zip(alone) {
            held.add(&pair.schedule, read);
        }
        for turn in pair.judged {
            let first = |slot: &mut Option<(String, String)>, detail: String| {
                slot.get_or_insert((turn.step.clone(), detail));
            };
            // A checkpoint is counted beside the turns and never as one.
            let [count, equal, unit, summed, differing, unjudged] = if turn.checkpoint {
                let [a, b, c, d, e, f] = &mut self.checkpoints;
                [a, b, c, d, e, f]
            } else {
                [
                    &mut self.turns,
                    &mut self.equal,
                    &mut self.unit,
                    &mut self.summed,
                    &mut self.differing,
                    &mut self.unjudged,
                ]
            };
            *count += 1;
            for (held, read) in self.placed.iter_mut().zip(turn.placed) {
                *held += read;
            }
            for (held, points) in self.hits.iter_mut().zip(turn.hits) {
                held[0] += points;
                held[1 + usize::from(turn.checkpoint)] += usize::from(points > 0);
            }
            for (slot, entry) in self.tapped.iter_mut().zip(turn.tapped) {
                if let Some(entry) = entry {
                    first(slot, entry);
                }
            }
            match turn.class {
                Class::Equal => *equal += 1,
                Class::Unit(detail) => {
                    *unit += 1;
                    first(&mut self.first_unit, detail);
                }
                Class::Summed(detail, every) => {
                    *summed += 1;
                    first(&mut self.first_summed, detail);
                    for witness in every {
                        self.witnesses.entry(witness).or_default()[usize::from(turn.checkpoint)] +=
                            1;
                    }
                }
                Class::Differs(_) if turn.excused.is_some() => {
                    *differing += 1;
                    let excused = turn.excused.expect("an excused turn");
                    for (row, differences) in excused.rows {
                        let held = self.named.entry(row).or_default();
                        held[usize::from(turn.checkpoint)] += 1;
                        held[2] += differences;
                    }
                    for witness in excused.sums {
                        self.witnesses.entry(witness).or_default()[usize::from(turn.checkpoint)] +=
                            1;
                    }
                }
                Class::Differs(detail) => {
                    *differing += 1;
                    let finding = self.findings.entry(field(&detail)).or_insert(Finding {
                        count: 0,
                        step: turn.step,
                        detail,
                        steps: steps[..steps.len().min(turn.at + 1)].to_vec(),
                    });
                    finding.count += 1;
                }
                Class::Unjudged(detail) => {
                    *unjudged += 1;
                    self.gaps.push((turn.step, detail));
                }
            }
        }
    }
}

/// The current engine as it is.
fn as_it_is(interim: Interim) -> Interim {
    interim
}

/// One schedule from boot, every turn judged, with no awaited row.
pub(crate) fn run<A: Engine + Deadlines + Calls + Placed, B: Engine + Deadlines + Placed>(
    plan: &Plan,
    schedule: &str,
    steps: &[Step],
    wrap: &dyn Fn(CoreEngine) -> A,
    beside: &dyn Fn(Interim) -> B,
) -> Pair<A, B> {
    run_as(plan, &[], schedule, steps, wrap, beside)
}

/// One schedule from boot, every turn judged, where a plan may show the named differences
/// of `rows`.
pub(crate) fn run_as<A: Engine + Deadlines + Calls + Placed, B: Engine + Deadlines + Placed>(
    plan: &Plan,
    rows: &[&'static str],
    schedule: &str,
    steps: &[Step],
    wrap: &dyn Fn(CoreEngine) -> A,
    beside: &dyn Fn(Interim) -> B,
) -> Pair<A, B> {
    let mut pair = Pair::boot(plan, schedule, wrap, beside, rows, steps.first());
    for (at, step) in steps.iter().enumerate() {
        pair.step(at, step);
    }
    pair.settle(steps.len().saturating_sub(1));
    pair
}

/// The schedules every plan runs. A resize at each size a host reports, with one revision
/// presented and left unacknowledged through a turn and one refused; the open's own
/// revision refused, and held; the host's body font changed to 20 points, the offer
/// narrowed there, and the body returned; and a press as a host posts one, at a node as
/// a revision showed it: the revision held, one a resize has since replaced, one from
/// before a press on the next node, and one from before a location no route matches and
/// a return. The next turn after each agrees too.
fn protocol() -> [(&'static str, Vec<Step>); 5] {
    use Input::{Acknowledge, HoldNext, Observe, RefuseNext, Resize};
    let narrow = Viewport {
        width: 200.,
        ..VIEWPORT
    };
    let wide = Viewport {
        width: 480.,
        height: 800.,
        ..VIEWPORT
    };
    let steps = |inputs: &[Input]| inputs.iter().cloned().map(Step::In).collect::<Vec<_>>();
    let after = |first: Step, inputs: &[Input]| {
        let mut all = vec![first];
        all.append(&mut steps(inputs));
        all
    };
    [
        (
            "protocol",
            steps(&[
                Resize(narrow),
                HoldNext,
                Resize(wide),
                Resize(narrow),
                Acknowledge,
                Observe,
                RefuseNext,
                Resize(VIEWPORT),
                Resize(wide),
            ]),
        ),
        (
            "first-refused",
            after(Step::RefuseFirst, &[Resize(narrow), Resize(wide)]),
        ),
        (
            "first-held",
            after(
                Step::HoldFirst,
                &[Resize(narrow), Acknowledge, Observe, Resize(wide)],
            ),
        ),
        ("body", body(LARGE.font)),
        (
            "shown",
            vec![
                Step::Aim(0),
                Step::Fire,
                Step::Aim(0),
                Step::In(Resize(narrow)),
                Step::Fire,
                Step::Aim(0),
                Step::Press(1),
                Step::Fire,
                Step::Aim(0),
                Step::open("/no-such-place"),
                Step::open("/"),
                Step::Fire,
            ],
        ),
    ]
}

/// The host's body font changed to `font` points, the offer narrowed there, and the body
/// returned.
fn body(font: f32) -> Vec<Step> {
    let large = Viewport { font, ..VIEWPORT };
    let narrow = Viewport {
        width: 200.,
        ..large
    };
    [large, narrow, VIEWPORT]
        .map(|viewport| Step::In(Input::Resize(viewport)))
        .to_vec()
}

/// How many schedules of each kind a plan is drawn.
#[derive(Clone, Copy)]
pub(crate) struct Draws {
    /// Drawn schedules at the body the hosts boot with.
    pub drawn: u64,
    /// Drawn schedules that begin by changing the body font.
    pub body: u64,
    /// The steps of each.
    pub length: usize,
}

/// Each matrix schedule of a plan as the reading runs it, by its name: as the matrix runs
/// it (`matrix:`), with its first revision held through the next turn (`held:`), and with
/// its first revision refused (`refused:`).
pub(crate) fn matrix(subject: &Subject) -> Vec<(String, Vec<Step>)> {
    let mut schedules = Vec::new();
    for (label, inputs) in &subject.matrix {
        let plain: Vec<_> = inputs.iter().cloned().map(Step::In).collect();
        let mut held = plain.clone();
        held.insert(0, Step::In(Input::HoldNext));
        held.insert(held.len().min(3), Step::In(Input::Acknowledge));
        let mut refused = plain.clone();
        refused.insert(0, Step::In(Input::RefuseNext));
        for (kind, steps) in [("matrix", plain), ("held", held), ("refused", refused)] {
            schedules.push((format!("{kind}:{label}"), steps));
        }
    }
    schedules
}

/// Every schedule of one plan: the four every plan runs; each matrix schedule as
/// the matrix runs it, with its first revision held through the next turn, and with its
/// first revision refused; and the drawn schedules.
pub(crate) fn read<A: Engine + Deadlines + Calls + Placed>(
    subject: &Subject,
    wrap: &dyn Fn(CoreEngine) -> A,
    draws: Draws,
) -> Reading {
    let plan = &subject.plan;
    let rows = &crate::awaited(&subject.name)[..];
    let mut reading = Reading::default();
    let protocol = protocol().map(|(schedule, steps)| (schedule.to_owned(), steps));
    for (schedule, steps) in protocol.into_iter().chain(matrix(subject)) {
        let pair = run_as(plan, rows, &schedule, &steps, wrap, &as_it_is);
        reading.count(&steps, pair);
    }
    let alphabet = Alphabet::of(plan, &subject.matrix);
    let kinds = [
        ("draw", draws.drawn, None),
        ("body", draws.body, Some(Step::body())),
    ];
    for (kind, count, first) in kinds {
        let subject = (plan, rows);
        reading.draw(subject, &alphabet, kind, count, first, draws.length, wrap);
    }
    reading
}

/// One plan at one body size: the host's body font changed to `font` points, the offer
/// narrowed there and the body returned, and `draws.body` drawn schedules that begin by
/// changing the body to it.
pub(crate) fn at_body<A: Engine + Deadlines + Calls + Placed>(
    subject: &Subject,
    wrap: &dyn Fn(CoreEngine) -> A,
    font: f32,
    draws: Draws,
) -> Reading {
    let plan = &subject.plan;
    let mut reading = Reading::default();
    let steps = body(font);
    reading.count(&steps, run(plan, "body", &steps, wrap, &as_it_is));
    let alphabet = Alphabet::of(plan, &subject.matrix);
    let first = Some(Step::body_at(font));
    reading.draw(
        (plan, &[]),
        &alphabet,
        "body",
        draws.body,
        first,
        draws.length,
        wrap,
    );
    reading
}

/// One schedule read alone.
pub(crate) fn alone<A: Engine + Deadlines + Calls + Placed>(
    plan: &Plan,
    steps: &[Step],
    wrap: &dyn Fn(CoreEngine) -> A,
) -> Reading {
    alone_beside(plan, steps, wrap, &as_it_is)
}

/// The same, with the current engine as `beside` gives it.
pub(crate) fn alone_beside<
    A: Engine + Deadlines + Calls + Placed,
    B: Engine + Deadlines + Placed,
>(
    plan: &Plan,
    steps: &[Step],
    wrap: &dyn Fn(CoreEngine) -> A,
    beside: &dyn Fn(Interim) -> B,
) -> Reading {
    let mut reading = Reading::default();
    reading.count(steps, run(plan, "schedule", steps, wrap, beside));
    reading
}

/// One schedule of a subject read alone, with the rows recorded for its plan and the
/// current engine as `beside` gives it.
pub(crate) fn alone_as<A: Engine + Deadlines + Calls + Placed, B: Engine + Deadlines + Placed>(
    subject: &Subject,
    rows: &[&'static str],
    steps: &[Step],
    wrap: &dyn Fn(CoreEngine) -> A,
    beside: &dyn Fn(Interim) -> B,
) -> Reading {
    let mut reading = Reading::default();
    let pair = run_as(&subject.plan, rows, "schedule", steps, wrap, beside);
    reading.count(steps, pair);
    reading
}

/// The field a schedule's differing turn names first, if one differs.
pub(crate) fn differs<A: Engine + Deadlines + Calls + Placed>(
    plan: &Plan,
    steps: &[Step],
    wrap: &dyn Fn(CoreEngine) -> A,
) -> Option<(String, String)> {
    differs_beside(plan, steps, wrap, &as_it_is)
}

/// The same, with the current engine as `beside` gives it.
pub(crate) fn differs_beside<
    A: Engine + Deadlines + Calls + Placed,
    B: Engine + Deadlines + Placed,
>(
    plan: &Plan,
    steps: &[Step],
    wrap: &dyn Fn(CoreEngine) -> A,
    beside: &dyn Fn(Interim) -> B,
) -> Option<(String, String)> {
    let judged = run(plan, "schedule", steps, wrap, beside).judged;
    judged.into_iter().find_map(|turn| match turn.class {
        Class::Differs(detail) => Some((turn.step, detail)),
        _ => None,
    })
}

/// The shortest schedule found, by leaving out one step at a time, that still ends in a
/// differing turn of the same field.
pub(crate) fn shortest<A: Engine + Deadlines + Calls + Placed>(
    plan: &Plan,
    mut steps: Vec<Step>,
    field: &str,
    wrap: &dyn Fn(CoreEngine) -> A,
) -> Vec<Step> {
    let mut at = 0;
    while at < steps.len() {
        let mut fewer = steps.clone();
        fewer.remove(at);
        match differs(plan, &fewer, wrap) {
            Some((_, detail)) if self::field(&detail) == field => {
                steps = fewer;
                at = 0;
            }
            _ => at += 1,
        }
    }
    steps
}

/// The field a difference names: its text before the values, with no node number.
pub(crate) fn field(detail: &str) -> String {
    let name = detail.split(':').next().unwrap_or_default();
    let name: String = name.chars().filter(|c| !c.is_ascii_digit()).collect();
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}
