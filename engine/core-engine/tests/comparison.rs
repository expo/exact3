use exact_core_engine::CoreEngine;
use exact_engine_api::*;
use exact_engine_interim::{Interim, Links};
use exact_plan::Plan;
use exact_scene::{Observed, Phase, Snapshot};
use std::{
    collections::BTreeMap,
    fmt::{Debug, Write},
    path::Path,
};

#[path = "comparison/classify.rs"]
mod classify;
#[path = "../../core-difftest/tests/subject.rs"]
mod oracle;
#[path = "comparison/scene.rs"]
mod scene;

const VIEWPORT: Viewport = Viewport {
    width: 320.,
    height: 640.,
    font: 16.,
};

struct Measurer;

impl Platform for Measurer {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let advance = size * 0.6;
        let per_line = ((width / advance).floor() as usize).max(1);
        let (mut widest, mut lines) = (0, 0);
        for line in text.split('\n') {
            let chars = line.chars().count();
            widest = widest.max(chars.min(per_line));
            lines += chars.max(1).div_ceil(per_line);
        }
        Metrics::new(
            (advance * widest as f32).min(width),
            size * 1.2 * lines as f32,
            size * 0.8,
        )
    }
}

/// The comparison's host inputs: the viewport, the measurer both engines receive and the
/// column the current engine shows.
fn measured() -> exact_core_engine::HostInputs {
    exact_core_engine::HostInputs {
        viewport: VIEWPORT,
        platform: Box::new(SizeOnly(Measurer)),
        column: exact_kernel::style::metrics::column(),
    }
}

/// A size-only platform read from the styled request, as the current engine's own adapter
/// reads it: the runs' text, the first run's size and the offered width.
struct SizeOnly<P>(P);
impl<P: Platform> StyledPlatform for SizeOnly<P> {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        self.0.measure(&text, r.runs[0].style.font_size, width)
    }
}

struct Host<E> {
    engine: E,
    scene: Snapshot,
    identities: scene::Identities,
    turns: u64,
    /// Authored strings, each asked of `Find` at every checkpoint.
    names: Vec<String>,
    /// The revisions this host took, in order; a journal names one by its ordinal.
    received: Vec<u64>,
    previous: Option<scene::Scene>,
    handlers: Option<BTreeMap<(u32, &'static str), String>>,
}

impl<E: Engine + Deadlines> Host<E> {
    fn new(engine: E, plan: &Plan) -> Self {
        Self {
            engine,
            scene: Snapshot::default(),
            identities: scene::Identities::default(),
            turns: 0,
            names: plan.strings.iter().map(String::from).collect(),
            received: Vec::new(),
            previous: None,
            handlers: None,
        }
    }

    fn receive(&mut self) -> Result<Option<Verdict>, String> {
        let Some(revision) = self.engine.take_revision()? else {
            return Ok(None);
        };
        self.scene.apply(&revision)?;
        let h = revision.header;
        self.received.push(h.revision);
        Ok(Some(self.engine.acknowledge(Acknowledgement::new(
            h.session,
            h.revision,
            h.generation,
        ))))
    }

    fn new_turns(&mut self) -> Vec<Turn> {
        let mut turns = self.engine.turns(self.turns);
        self.turns += turns.len() as u64;
        for turn in &mut turns {
            if let Cause::Event(event) = &mut turn.cause {
                normalize_event(event, &self.identities, &self.received);
            }
        }
        turns
    }

    fn effects(&mut self) -> (Vec<Work<CapabilityInfo>>, Vec<Ticket>) {
        let work = self
            .engine
            .take_work()
            .into_iter()
            .map(|work| Work {
                capability: E::info(&work.capability),
                target: work.target,
                method: work.method,
                url: work.url,
                headers: work.headers,
                body: work.body,
                forced: work.forced,
            })
            .collect();
        (work, self.engine.take_cancelled())
    }

    fn send(&mut self, event: Event) -> (Verdict, Verdict) {
        (self.engine.post(event), self.engine.run())
    }

    fn target(&self) -> exact_scene::Target {
        let Some(item) = self.scene.tables().items.into_iter().next() else {
            return exact_scene::Target::default();
        };
        exact_scene::Target::new(
            self.scene.header.revision,
            item.node.node,
            item.node.generation,
        )
    }
}

/// A revision a journal names, as the ordinal of this host's publication that carried it:
/// 0 names none, and one this host never took is `u64::MAX`.
fn ordinal(revision: u64, received: &[u64]) -> u64 {
    match received.iter().position(|r| *r == revision) {
        _ if revision == 0 => 0,
        Some(i) => i as u64 + 1,
        None => u64::MAX,
    }
}

fn normalize_event(event: &mut Event, ids: &scene::Identities, received: &[u64]) {
    match event {
        Event::Press { node } | Event::Text { node, .. } | Event::Scroll { node, .. } => {
            *node = ids.get(*node);
        }
        Event::Observed { record, .. } => {
            record.node = ids.get(record.node);
            record.revision = ordinal(record.revision, received);
            // Each construction has its own document generation.
            record.generation = 0;
        }
        Event::Shown {
            revision, input, ..
        } => {
            *revision = ordinal(*revision, received);
            normalize_event(input, ids, received);
        }
        #[cfg(exact_native)]
        Event::Native { target, .. } | Event::Submit { target } => {
            target.node = ids.get(target.node);
            target.revision = ordinal(target.revision, received);
        }
        Event::Back | Event::Clock { .. } => {}
    }
}

#[derive(Default)]
struct Run {
    geometry: Option<String>,
    other: Option<String>,
    /// Both hosts refused the document at boot, for the same reason.
    refused: bool,
    differences: usize,
}

impl Run {
    fn difference(&mut self, step: &str, detail: String) {
        self.differences += 1;
        self.other
            .get_or_insert_with(|| format!("{step}\t{detail}"));
    }

    fn compare<T: PartialEq + Debug>(&mut self, step: &str, property: &str, core: T, interim: T) {
        if core != interim {
            self.difference(
                step,
                format!("{property}: core {core:?}, interim {interim:?}"),
            );
        }
    }

    fn checkpoint<A: Engine + Deadlines, B: Engine + Deadlines>(
        &mut self,
        step: &str,
        core: &mut Host<A>,
        interim: &mut Host<B>,
    ) {
        let mut published = [false; 2];
        for (i, name, verdict) in [
            (0, "core", core.receive()),
            (1, "interim", interim.receive()),
        ] {
            published[i] = matches!(verdict, Ok(Some(_)));
            match verdict {
                Ok(None | Some(Verdict::Accepted)) => {}
                result => self.difference(step, format!("{name} scene receive: {result:?}")),
            }
        }
        let a = observe(core, published[0]);
        let b = observe(interim, published[1]);
        let empty = scene::Scene::empty();
        let before = [
            core.previous.as_ref().unwrap_or(&empty),
            interim.previous.as_ref().unwrap_or(&empty),
        ];
        let found = classify::classify(&a, &b, before);
        if let Some(detail) = found.other {
            self.difference(step, detail);
        }
        if let Some(detail) = found.geometry {
            self.geometry
                .get_or_insert_with(|| format!("{step}\t{detail}"));
        }
        core.previous = Some(a.scene);
        interim.previous = Some(b.scene);
        self.compare(step, "turn journal", core.new_turns(), interim.new_turns());
        self.compare(step, "URL", core.engine.url(), interim.engine.url());
        self.compare(
            step,
            "work and cancellations",
            core.effects(),
            interim.effects(),
        );
        self.compare(
            step,
            "deadline",
            core.engine.deadline(),
            interim.engine.deadline(),
        );
        self.compare(
            step,
            "armed deadline",
            core.engine.armed_deadline(),
            interim.engine.armed_deadline(),
        );
        self.compare(
            step,
            "held completions",
            core.engine.completions_held(),
            interim.engine.completions_held(),
        );
    }

    /// Equal, geometry only, other, or refused by both at boot.
    fn class(&self) -> usize {
        match (&self.other, &self.geometry) {
            (Some(_), _) => 2,
            _ if self.refused => 3,
            (None, Some(_)) => 1,
            (None, None) => 0,
        }
    }
}

/// One host's checkpoint: its scene, every authored string `Find` resolves, and on the
/// first checkpoint what its handlers do on a fresh boot.
fn observe<E: Engine + Deadlines>(host: &mut Host<E>, published: bool) -> classify::Observation {
    let mut finds = BTreeMap::new();
    let mut observation = classify::Observation::read(
        published,
        &host.scene,
        &mut host.identities,
        BTreeMap::new(),
    );
    for name in &host.names {
        if let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
            test_id: name.clone(),
        }) {
            finds.insert(name.clone(), host.identities.get(node));
        }
    }
    observation.finds = finds;
    if let Some(handlers) = host.handlers.take() {
        observation.handlers = handlers;
    }
    observation
}

/// What pressing and typing into each node of a fresh boot does, by normalised node.
fn probe<E: Engine + Deadlines>(
    make: impl Fn() -> Option<Host<E>>,
) -> BTreeMap<(u32, &'static str), String> {
    let mut found = BTreeMap::new();
    let boot = || {
        let mut host = make()?;
        host.engine.open("/").ok()?;
        host.receive().ok()?;
        scene::Scene::read(&host.scene, &mut host.identities);
        Some(host)
    };
    let Some(host) = boot() else {
        return found;
    };
    for item in host.scene.tables().items {
        let node = item.node.node;
        let inputs = [
            ("press", Event::Press { node }),
            (
                "text",
                Event::Text {
                    node,
                    text: "probe".into(),
                },
            ),
        ];
        for (input, event) in inputs {
            let Some(mut fresh) = boot() else { continue };
            let verdicts = fresh.send(event);
            let writes = fresh.engine.turns(0).pop().map(|t| t.writes);
            let key = (host.identities.get(node), input);
            found.insert(key, format!("{verdicts:?} {writes:?}"));
        }
    }
    found
}

fn pair(plan: &Plan, selected: bool) -> Result<(Host<CoreEngine<'_>>, Host<Interim>), String> {
    let (mut core, mut interim) = hosts(plan, selected)?;
    core.handlers = Some(probe(|| hosts(plan, selected).ok().map(|h| h.0)));
    interim.handlers = Some(probe(|| hosts(plan, selected).ok().map(|h| h.1)));
    Ok((core, interim))
}

fn hosts(plan: &Plan, selected: bool) -> Result<(Host<CoreEngine<'_>>, Host<Interim>), String> {
    let core = if selected {
        CoreEngine::selected(
            plan,
            7,
            measured(),
            include!(concat!(env!("OUT_DIR"), "/hello.links.rs")),
        )
    } else {
        CoreEngine::new(plan, 7, measured())
    }
    .map_err(|e| format!("core constructor: {e}"))?;
    let interim = Interim::from_plan(&plan.encode(), 7, Box::new(Measurer), VIEWPORT, Links::ALL)
        .map_err(|e| format!("interim constructor: {e}"))?;
    Ok((Host::new(core, plan), Host::new(interim, plan)))
}

fn open(
    run: &mut Run,
    core: &mut Host<impl Engine + Deadlines>,
    interim: &mut Host<impl Engine + Deadlines>,
) {
    let (a, b) = (core.engine.open("/"), interim.engine.open("/"));
    // Refusal diagnostics may contain the engine's own compatible repair advice.
    let (a, b) = (a.map_err(|e| e.reason), b.map_err(|e| e.reason));
    run.refused = a.is_err() && a == b;
    run.compare("open", "canonical URL or refusal reason", &a, &b);
    run.checkpoint("open", core, interim);
    for (name, opened, revision) in [
        ("core", a.is_ok(), core.scene.header.revision),
        ("interim", b.is_ok(), interim.scene.header.revision),
    ] {
        if opened && revision == 0 {
            run.difference("open", format!("{name} opened without a first revision"));
        }
    }
}

fn hello_input(
    i: usize,
    target: exact_scene::Target,
    document: u32,
) -> Option<(&'static str, Event)> {
    let exact_scene::Target {
        revision,
        node,
        generation,
    } = target;
    let press = || Event::Press { node };
    let text = || Event::Text {
        node,
        text: "edit".into(),
    };
    let scroll = |motion| Event::Scroll {
        node,
        motion,
        position: None,
    };
    let observe = |kind, phase| Event::Observed {
        record: Observation::new(
            7,
            revision,
            document,
            node,
            generation,
            0,
            kind as u32,
            phase as u32,
        ),
        value: Vec::new(),
    };
    Some(match i {
        0 => ("press", press()),
        1 => ("text", text()),
        2 => ("back", Event::Back),
        3 => ("scroll-by", scroll(ScrollMotion::By(20.))),
        4 => ("scroll-start", scroll(ScrollMotion::Start)),
        5 => ("scroll-end", scroll(ScrollMotion::End)),
        6 => ("scroll-offset", scroll(ScrollMotion::Offset(10.))),
        7 => ("clock-next", Event::Clock { by_ms: None }),
        8 => ("clock-by", Event::Clock { by_ms: Some(100.) }),
        9 => ("clock-negative", Event::Clock { by_ms: Some(-1.) }),
        10 => (
            "shown-press",
            Event::Shown {
                revision,
                generation,
                input: Box::new(press()),
            },
        ),
        11 => (
            "shown-text",
            Event::Shown {
                revision,
                generation,
                input: Box::new(text()),
            },
        ),
        12 => ("observed-focus", observe(Observed::Focus, Phase::Completed)),
        13 => (
            "observed-navigation",
            observe(Observed::Navigation, Phase::Completed),
        ),
        14 => ("observed-scroll", observe(Observed::Scroll, Phase::Changed)),
        15 => ("observed-value", observe(Observed::Value, Phase::Changed)),
        16 => (
            "observed-composition",
            observe(Observed::Composition, Phase::Began),
        ),
        #[cfg(exact_native)]
        17 => (
            "native-key",
            Event::Native {
                target,
                kind: exact_scene::NativeEvent::Key,
                request: 0,
                value: "Enter".into(),
            },
        ),
        #[cfg(exact_native)]
        18 => ("submit", Event::Submit { target }),
        _ => return None,
    })
}

fn hello() -> Run {
    let plan = Plan::decode(include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"))).unwrap();
    let (mut a, mut b) = pair(&plan, true).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut a, &mut b);
    for viewport in [
        Viewport {
            width: 60.,
            ..VIEWPORT
        },
        Viewport {
            width: 280.,
            height: 400.,
            ..VIEWPORT
        },
    ] {
        run.compare(
            "resize",
            "verdict",
            a.engine.resize(viewport),
            b.engine.resize(viewport),
        );
        run.checkpoint("resize", &mut a, &mut b);
    }
    run.compare("idle", "verdict", a.engine.run(), b.engine.run());
    run.checkpoint("idle", &mut a, &mut b);
    for i in 0.. {
        let (Some((step, first)), Some((_, second))) = (
            hello_input(i, a.target(), a.scene.header.generation),
            hello_input(i, b.target(), b.scene.header.generation),
        ) else {
            break;
        };
        run.compare(step, "post and run verdicts", a.send(first), b.send(second));
        run.checkpoint(step, &mut a, &mut b);
    }
    for question in [
        Question::Find {
            test_id: "absent".into(),
        },
        Question::Sources,
        Question::SetToken {
            name: "ink".into(),
            value: "red".into(),
        },
    ] {
        run.compare(
            "sync",
            &format!("{question:?}"),
            a.engine.sync(question.clone()),
            b.engine.sync(question),
        );
    }
    run.compare(
        "text query",
        "answer",
        a.engine.sync(Question::Text {
            node: a.target().node,
        }),
        b.engine.sync(Question::Text {
            node: b.target().node,
        }),
    );
    run.compare(
        "site query",
        "answer",
        a.engine.sync(Question::Site {
            node: a.target().node,
        }),
        b.engine.sync(Question::Site {
            node: b.target().node,
        }),
    );
    run.compare(
        "bad URL",
        "typed refusal",
        a.engine.open("/missing").map_err(|e| e.reason),
        b.engine.open("/missing").map_err(|e| e.reason),
    );
    let posted = Event::Back;
    let arrival = Some(Arrival::try_from(1.).unwrap());
    run.compare(
        "worker input",
        "return event",
        a.engine.post_worker(posted.clone(), arrival),
        b.engine.post_worker(posted, arrival),
    );
    run.compare(
        "recorded resize",
        "timed input verdict",
        a.engine.resize_recorded(VIEWPORT, arrival),
        b.engine.resize_recorded(VIEWPORT, arrival),
    );
    run.compare(
        "live clock",
        "verdict",
        a.engine.live_clock(Box::new(|| 1.)),
        b.engine.live_clock(Box::new(|| 1.)),
    );
    // An arm another construction issued.
    let foreign = ArmedDeadline {
        time: Deadline {
            at_ms: 1.,
            now_ms: 0.,
            tolerance_ms: 0.,
        },
        construction: exact_engine_api::reply_authority::ReplyEpoch::default().construction(7),
        owner: 1,
    };
    run.compare(
        "foreign deadline",
        "verdict",
        a.engine.post_deadline(foreign, 1.),
        b.engine.post_deadline(foreign, 1.),
    );
    run.checkpoint("final idle", &mut a, &mut b);
    run
}

fn case_input<E: Engine + Deadlines>(
    host: &mut Host<E>,
    event: &contract_difftest::script::Event,
) -> Result<(Verdict, Verdict), Verdict> {
    use contract_difftest::script::Event as Input;
    let event = match event {
        Input::Tap(id) | Input::Type(id, _) => {
            let found = host.engine.sync(Question::Find {
                test_id: id.clone(),
            })?;
            let Answered::Node(Some(node)) = found else {
                return Err(Verdict::Dropped);
            };
            match event {
                Input::Tap(_) => Event::Press { node },
                Input::Type(_, text) => Event::Text {
                    node,
                    text: text.clone(),
                },
                _ => unreachable!(),
            }
        }
        Input::Clock(ms) | Input::TestClock(ms) => Event::Clock { by_ms: Some(*ms) },
        Input::Land | Input::InputLand => return Ok((Verdict::Idle, host.engine.run())),
    };
    Ok(host.send(event))
}

fn program(plan: &Plan, case: &contract_difftest::script::Case) -> Run {
    let mut run = Run::default();
    let (mut a, mut b) = match pair(plan, false) {
        Ok(pair) => pair,
        Err(error) => {
            run.difference("construct", error);
            return run;
        }
    };
    let launch = &case.launch;
    assert!(
        launch.time.is_none()
            && launch.place.is_none()
            && launch.shared.is_empty()
            && launch.claims.is_none()
            && launch.window_name.is_none()
            && !launch.rooted
            && !case.stored
            && !case.prerendered,
        "add an Engine input for {}'s launch facts",
        case.name
    );
    open(&mut run, &mut a, &mut b);
    let initial_clock = launch.clock.map(contract_difftest::script::Event::Clock);
    for event in initial_clock.iter().chain(&case.events) {
        let label = event.label();
        run.compare(
            &label,
            "input verdicts",
            case_input(&mut a, event),
            case_input(&mut b, event),
        );
        run.checkpoint(&label, &mut a, &mut b);
    }
    run
}

#[test]
fn host_publishes_authored_inherited_text_properties() {
    let plan = contract::compile(
        "component App\n  view\n    view color=\"#224466\" direction=\"rtl\" font-size=12\n      text \"label\" testId=\"label\"\n",
    ).unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    let query = Question::Find {
        test_id: "label".into(),
    };
    for (name, answered) in [
        ("core", core.engine.sync(query.clone())),
        ("interim", interim.engine.sync(query)),
    ] {
        assert!(
            matches!(answered, Ok(Answered::Node(Some(_)))),
            "{name}: {answered:?}"
        );
    }
}

fn census_plans() -> Vec<(String, Run)> {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let mut runs = Vec::new();
    let catalogue = if exact_core_plan::IMAGE_NODES {
        include_str!("../../core-plan/tests/census-images.tsv")
    } else {
        include_str!("../../core-plan/tests/census.tsv")
    };
    for row in catalogue.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        if fields.first() != Some(&"plan") || fields[3] != "0" {
            continue;
        }
        let (app, entry) = (fields[1], fields[2]);
        let dir = apps.join(app);
        let plan = if entry == "app" || entry.ends_with(".contract") {
            let path = dir.join(if entry == "app" {
                "app.contract"
            } else {
                entry
            });
            Plan::decode(&contract::compile_path(&path).unwrap().encode()).unwrap()
        } else {
            let manifest = contract::Manifest::read(&dir).unwrap();
            let entries = contract::snapshot::compile_entries(&dir, &manifest).unwrap();
            let plan = &entries.get(entry).unwrap().plan;
            Plan::decode_snapshot(&plan.encode(), entry).unwrap()
        };
        let (mut core, mut interim) = pair(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(
            !core.scene.tables().items.is_empty(),
            "{app}/{entry} must publish"
        );
        assert!(run.other.is_none(), "{app}/{entry}: {:?}", run.other);
        runs.push((format!("{app}/{entry}"), run));
    }
    assert!(runs.len() > 1);
    runs
}

fn ledger() -> (String, [usize; 4]) {
    let oracle = include_str!("../../core-difftest/tests/programs.tsv");
    let expected: BTreeMap<_, _> = oracle
        .lines()
        .skip(1)
        .take_while(|line| !line.starts_with("case\t"))
        .filter_map(|line| {
            let [family, equal, diff, unverified, _] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let admitted = equal.parse::<usize>().unwrap()
                + diff.parse::<usize>().unwrap()
                + unverified.parse::<usize>().unwrap();
            (admitted != 0).then_some((family.to_owned(), admitted))
        })
        .collect();
    assert!(
        !expected.is_empty(),
        "the oracle ledger must require admitted cases"
    );

    let (_project, cases) = oracle::oracle_programs();
    let mut admitted = BTreeMap::<String, usize>::new();
    let mut totals = [0; 4];
    let mut details = String::new();
    let mut note = |family: &str, case: &str, run: Run| {
        let class = ["equal", "geometry", "other", "refused"][run.class()];
        let detail = match (run.other, run.geometry) {
            (Some(other), _) if run.differences > 1 => {
                format!("{other} (and {} more)", run.differences - 1)
            }
            (Some(detail), _) | (None, Some(detail)) => detail,
            (None, None) if run.refused => "both hosts refused the document at boot".into(),
            (None, None) => "applied scenes agree".into(),
        };
        writeln!(details, "{family}\t{case}\t{class}\t{detail}").unwrap();
    };
    let h = hello();
    let hello_class = h.class();
    note("hello", "hello", h);
    let mut census_totals = [0; 4];
    for (name, run) in census_plans() {
        census_totals[run.class()] += 1;
        note("plan", &name, run);
    }
    for (family, case) in cases {
        let compiled =
            contract_difftest::compile(&case).unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let plan = Plan::decode(&compiled.encode()).unwrap();
        if !exact_core_plan::admit(&plan).unwrap().missing.is_empty() {
            continue;
        }
        *admitted.entry(family.clone()).or_default() += 1;
        let run = program(&plan, &case);
        totals[run.class()] += 1;
        note(&family, &case.name, run);
    }
    assert_eq!(
        admitted, expected,
        "run every family and admitted case counted by the semantics ledger"
    );
    let mut hello_totals = [0; 4];
    hello_totals[hello_class] = 1;
    let row = |name: &str, counts: [usize; 4]| {
        let [equal, geometry, other, refused] = counts;
        format!("{name}\t{equal}\t{geometry}\t{other}\t{refused}\n")
    };
    let header = "script\tequal\tgeometry\tother\trefused\n";
    let rows = row("hello", hello_totals) + &row("oracle", totals) + &row("plans", census_totals);
    (format!("{header}{rows}{details}"), totals)
}

fn check_ledger(actual: &str, expected: &str) -> Result<(), String> {
    let mut actual = actual.lines();
    let mut expected = expected.lines();
    for index in 1.. {
        let (a, e) = (actual.next(), expected.next());
        if a != e {
            return Err(format!(
                "ledger line {index}: observed {a:?}, recorded {e:?}"
            ));
        }
        if a.is_none() {
            return Ok(());
        }
    }
    unreachable!()
}

#[test]
fn host_comparison_matches_its_ledger() {
    let (actual, counts) = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(ledger)
        .unwrap()
        .join()
        .unwrap();
    if let Some(path) = std::env::var_os("EXACT_CORE_HOST_LEDGER_OUTPUT") {
        let name = if exact_core_plan::IMAGE_NODES {
            "ledger-images.tsv"
        } else {
            "ledger.tsv"
        };
        let stored = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join(name);
        assert_ne!(
            Path::new(&path).canonicalize().ok(),
            stored.canonicalize().ok()
        );
        std::fs::write(path, &actual).unwrap();
    }
    println!("applied scenes {counts:?}");
    let expected = if exact_core_plan::IMAGE_NODES {
        include_str!("ledger-images.tsv")
    } else {
        include_str!("ledger.tsv")
    };
    check_ledger(&actual, expected).unwrap();
}

#[path = "comparison/styled_routes.rs"]
mod styled_routes;

#[test]
fn applied_scene_updates_the_named_nodes_role_and_label() {
    let source = r#"component App
  state name = "old"
  action change(value: string)
    name = value
  view
    view
      text "send" input=change testId="send"
      text "named" role="status" aria-label=name testId=name
"#;
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for (index, name) in ["old", "new"].into_iter().enumerate() {
        if index == 1 {
            let event = contract_difftest::script::Event::Type("send".into(), name.into());
            for result in [
                case_input(&mut core, &event),
                case_input(&mut interim, &event),
            ] {
                assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
            }
            run.checkpoint("type", &mut core, &mut interim);
        }
        for (node, sides) in [
            (
                core.engine.sync(Question::Find {
                    test_id: name.into(),
                }),
                core.scene.tables().sides,
            ),
            (
                interim.engine.sync(Question::Find {
                    test_id: name.into(),
                }),
                interim.scene.tables().sides,
            ),
        ] {
            let Ok(Answered::Node(Some(node))) = node else {
                panic!("missing {name}")
            };
            assert_eq!(
                sides.roles[&u64::from(node)].0.role,
                exact_scene::Role::Status as u32
            );
            assert_eq!(sides.labels[&u64::from(node)].1, name);
        }
    }
    assert!(run.other.is_none(), "{:?}", run.other);
}

#[test]
fn back_hint_exposes_the_scene_of_the_compiled_plan() {
    let plan = contract::compile_path(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/web-fixture/back-hint/app.contract"),
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!(core.scene.tables().items.len(), 2);
    assert!(run.other.is_none(), "{:?}", run.other);
}

#[test]
fn applied_scene_reads_the_heading_level_on_its_heading() {
    let plan = contract::compile("component App\n  state kind = \"heading\"\n  view\n    text \"title\" role=kind aria-level=3 testId=\"title\"\n").unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for sides in [core.scene.tables().sides, interim.scene.tables().sides] {
        assert_eq!(sides.headings.len(), 1);
        assert_eq!(sides.headings.values().next().unwrap().0.level, 3);
    }
}

#[test]
fn navigation_entry_binds_the_keyed_node_to_its_outlet() {
    let plan = contract::compile(
        r#"routes nav
  home "/"
component App
  view
    view navigationBack="back" testId="outlet"
      view navigationKey=`${top(nav).id}` testId="page"
        text "home"
"#,
    )
    .unwrap();
    let plan = without_styles(plan);
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    fn check(host: &mut Host<impl Engine + Deadlines>) {
        let entries = host.scene.tables().sides.entries;
        let entry = &entries.values().next().unwrap().0;
        for (name, id) in [("page", entry.node), ("outlet", entry.outlet)] {
            assert_ne!(id, 0);
            assert_eq!(
                host.engine.sync(Question::Find {
                    test_id: name.into()
                }),
                Ok(Answered::Node(Some(id)))
            );
        }
    }
    check(&mut core);
    check(&mut interim);
}

/// Isolate the node and handler columns from the compiler's platform appearance.
fn without_styles(plan: Plan) -> Plan {
    retain_bindings(plan, |b| b.kind == exact_plan::BindingKind::Prop)
}
fn retain_bindings(mut plan: Plan, keep: impl Fn(&exact_plan::BindingsRow) -> bool) -> Plan {
    let mut bindings = Vec::new();
    for node in plan.nodes.to_mut() {
        let start = bindings.len() as u32;
        bindings.extend(
            node.bindings
                .iter()
                .map(|id| plan.bindings.get(id.0 as usize).unwrap())
                .filter(|b| keep(b)),
        );
        node.bindings = exact_plan::BindingsRange {
            start,
            len: bindings.len() as u32 - start,
        };
    }
    *plan.bindings.to_mut() = bindings;
    Plan::decode(&plan.encode()).unwrap()
}

#[test]
fn routed_open_preserves_local_state_and_publishes_the_route() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web-fixture/routes/navigate/app.contract");
    let plan = without_styles(contract::compile_path(&path).unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for path in ["/items/7", "/about", "/missing", "/"] {
        let actual = core.engine.open(path).map_err(|e| e.reason);
        let expected = interim.engine.open(path).map_err(|e| e.reason);
        assert_eq!(actual, expected);
        run.checkpoint(path, &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        assert_eq!(core.engine.url(), interim.engine.url());
    }
}

#[test]
fn text_input_publishes_its_value_after_typed_delivery() {
    let plan = without_styles(
        contract::compile(
            r#"component App
  state draft = "initial"
  action edit(value: string)
    draft = value
  view
    input value=draft input=edit aria-label="Draft" testId="field"
"#,
        )
        .unwrap(),
    );
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let event = contract_difftest::script::Event::Type("field".into(), "typed".into());
    for result in [
        case_input(&mut core, &event),
        case_input(&mut interim, &event),
    ] {
        assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    run.checkpoint("type", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for tables in [core.scene.tables(), interim.scene.tables()] {
        let node = tables.items[0].node;
        assert_eq!(node.kind, exact_scene::Kind::Field as u32);
        assert_eq!(tables.sides.texts[&u64::from(node.node)].1, "typed");
    }
}

#[test]
fn container_with_a_region_keeps_its_static_siblings_and_label() {
    let source = r#"component App
  state rows = ["a", "b"]
  action edit(v: string)
    rows = [v]
  view
    view
      view aria-label="group" testId="group"
        text "prefix" input=edit testId="edit"
        for row in rows key=row
          text row testId="row"
        text "suffix" testId="last"
"#;
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let event = contract_difftest::script::Event::Type("edit".into(), "c".into());
    for verdict in [
        case_input(&mut core, &event),
        case_input(&mut interim, &event),
    ] {
        assert_eq!(verdict, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    run.checkpoint("typed", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for texts in [
        core.engine.sync(Question::Text { node: 1 }),
        interim.engine.sync(Question::Text { node: 1 }),
    ] {
        assert_eq!(
            texts,
            Ok(Answered::Texts(vec![
                "prefix".into(),
                "c".into(),
                "suffix".into()
            ]))
        );
    }
}

#[test]
fn row_owned_state_follows_its_key_and_is_initialized_on_remount() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core-plan/tests/fixtures/owner/app.contract");
    let plan = contract::compile_path(&path).unwrap();
    assert!(plan.slots.iter().any(|s| s.owner.is_some()));
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    use contract_difftest::script::Event::Type;
    for (event, target, want) in [
        (Type("a".into(), "A!".into()), "a", "A!"),
        (Type("reverse".into(), String::new()), "a", "A!"),
        (Type("remove".into(), String::new()), "b", "b"),
        (Type("reverse".into(), String::new()), "a", "a"),
    ] {
        for result in [
            case_input(&mut core, &event),
            case_input(&mut interim, &event),
        ] {
            assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        run.checkpoint(target, &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        fn text(host: &mut Host<impl Engine + Deadlines>, name: &str) -> Answered {
            let Ok(Answered::Node(Some(id))) = host.engine.sync(Question::Find {
                test_id: name.into(),
            }) else {
                panic!("missing {name}")
            };
            host.engine.sync(Question::Text { node: id }).unwrap()
        }
        for value in [text(&mut core, target), text(&mut interim, target)] {
            assert_eq!(value, Answered::Texts(vec![want.into()]));
        }
    }
}

#[test]
fn fallback_role_tokens_resolve_without_synthesizing_a_heading() {
    let plan = contract::compile(
        "component App\n  state role = \"unknown HEADING\"\n  view\n    text \"label\" role=role\n",
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    assert!(core.scene.tables().sides.headings.is_empty());
    assert_eq!(core.scene.tables().sides.roles.len(), 1);
}

#[test]
fn shown_field_requires_a_live_displayed_target() {
    let plan=without_styles(contract::compile("component App\n  state v = \"initial\"\n  action edit(value: string)\n    v = value\n  view\n    input value=v input=edit aria-label=\"Draft\"\n").unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for (generation, advance, want) in [
        (1, 0, Verdict::Accepted),
        (2, 0, Verdict::Dropped),
        (1, 5, Verdict::Dropped),
    ] {
        fn shown(
            host: &mut Host<impl Engine + Deadlines>,
            generation: u32,
            advance: u64,
        ) -> Verdict {
            let t = host.target();
            host.send(Event::Shown {
                revision: t.revision + advance,
                generation,
                input: Box::new(Event::Text {
                    node: t.node,
                    text: "shown edit".into(),
                }),
            })
            .1
        }
        assert_eq!(shown(&mut core, generation, advance), want, "core");
        assert_eq!(shown(&mut interim, generation, advance), want, "interim");
        run.checkpoint("shown", &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
    }
}

#[test]
fn a_live_clock_is_sampled_for_a_mounted_action() {
    let plan=contract::compile("component App\n  state stamp = 0\n  action edit(v:string)\n    stamp=performanceNow()\n  view\n    text stamp.toString() input=edit testId=\"go\"\n").unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let mut drives = |value| {
        let edit = contract_difftest::script::Event::Type("go".into(), "tick".into());
        for result in [
            core.engine.live_clock(Box::new(move || value)),
            interim.engine.live_clock(Box::new(move || value)),
        ] {
            assert_eq!(result, Verdict::Accepted);
        }
        for result in [
            case_input(&mut core, &edit),
            case_input(&mut interim, &edit),
        ] {
            assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        run.checkpoint("sample", &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        assert_eq!(
            core.scene.tables().sides.texts.values().next().unwrap().1,
            value.to_string()
        );
    };
    drives(47.);
    drives(82.);
    let start = std::time::Instant::now();
    assert_eq!(
        core.engine
            .live_clock(Box::new(move || start.elapsed().as_secs_f64() * 1000.)),
        Verdict::Accepted
    );
    let event = contract_difftest::script::Event::Type("go".into(), "platform".into());
    assert_eq!(
        case_input(&mut core, &event),
        Ok((Verdict::Queued, Verdict::Accepted))
    );
}

#[test]
fn raw_semantic_tag_and_back_action_have_no_applied_row_on_back_hint() {
    use exact_kernel::PropId;
    let plan = contract::compile_path(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/web-fixture/back-hint/app.contract"),
    )
    .unwrap();
    fn read(plan: &Plan) -> exact_scene::Tables {
        let (mut core, mut interim) = pair(plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        interim.scene.tables()
    }
    let original = read(&plan);
    for prop in [PropId::SemanticTag, PropId::NavigationBack] {
        let mut changed = plan.clone();
        let mut keep = Vec::new();
        for n in changed.nodes.to_mut() {
            let start = keep.len() as u32;
            keep.extend(
                n.bindings
                    .iter()
                    .map(|id| plan.binding(id))
                    .filter(|b| b.kind != exact_plan::BindingKind::Prop || b.id != prop as u16),
            );
            n.bindings = exact_plan::BindingsRange {
                start,
                len: keep.len() as u32 - start,
            };
        }
        assert_eq!(keep.len() + 1, plan.bindings.len());
        *changed.bindings.to_mut() = keep;
        assert_eq!(
            read(&Plan::decode(&changed.encode()).unwrap()),
            original,
            "{prop:?}"
        );
    }
}

#[cfg(exact_native)]
#[test]
fn navigate_from_a_child_dispatches_the_route_handler_and_open_keeps_its_state() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web-fixture/routes/navigate/app.contract");
    let plan = without_styles(contract::compile_path(&path).unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    fn follow(host: &mut Host<impl Engine + Deadlines>) -> (Verdict, Verdict) {
        let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
            test_id: "url".into(),
        }) else {
            panic!("missing child")
        };
        let target = exact_scene::Target::new(
            host.scene.header.revision,
            node,
            host.scene.item(node).unwrap().node.generation,
        );
        host.send(Event::Native {
            target,
            kind: exact_scene::NativeEvent::Navigate,
            request: 1,
            value: "/items/7".into(),
        })
    }
    for verdict in [follow(&mut core), follow(&mut interim)] {
        assert_eq!(verdict, (Verdict::Queued, Verdict::Accepted));
    }
    run.checkpoint("navigate", &mut core, &mut interim);
    for result in [core.engine.open("/about"), interim.engine.open("/about")] {
        assert_eq!(result.unwrap(), "/about");
    }
    run.checkpoint("open", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for tables in [core.scene.tables(), interim.scene.tables()] {
        assert!(tables.sides.texts.values().any(|row| row.1 == "1"));
        assert!(tables.sides.texts.values().any(|row| row.1 == "/about"));
    }
}

#[cfg(exact_native)]
#[test]
fn bound_semantic_header_changes_the_applied_navigation_bar() {
    let mut plan = without_styles(
        contract::compile(
            r#"routes nav
  home "/"
component App
  state tag = "section"
  state kind = "heading"
  action change(value: string)
    tag = value
  view
    view navigationBack="back"
      view navigationKey=`${top(nav).id}`
        view aria-label=tag testId="header"
          text "One   two" role=kind aria-level=1
        text "edit" input=change testId="send"
"#,
        )
        .unwrap(),
    );
    // Contract spells a header as an element. Exercise the wire's bound semantic tag.
    let labels: Vec<_> = plan
        .bindings
        .to_mut()
        .iter_mut()
        .filter(|b| {
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_kernel::PropId::AccessibilityLabel as u16
        })
        .collect();
    assert_eq!(labels.len(), 1);
    labels.into_iter().next().unwrap().id = exact_kernel::PropId::SemanticTag as u16;
    let plan = Plan::decode(&plan.encode()).unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let cold = core.scene.tables().sides;
    assert!(run.other.is_none(), "{:?}", run.other);
    assert_eq!(cold.chrome.values().next().unwrap().0.header, 0);
    for (tag, title) in [("header", "One two"), ("section", "")] {
        let event = contract_difftest::script::Event::Type("send".into(), tag.into());
        for verdict in [
            case_input(&mut core, &event),
            case_input(&mut interim, &event),
        ] {
            assert_eq!(verdict, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        run.checkpoint(tag, &mut core, &mut interim);
        let a = core.scene.tables().sides;
        let b = interim.scene.tables().sides;
        let (chrome, text) = a.chrome.values().next().unwrap();
        assert_eq!(text, title);
        assert_eq!(chrome.header != 0, tag == "header");
        assert_eq!(a.covered.len(), usize::from(tag == "header"));
        if tag == "header" {
            assert!(run.other.is_none(), "{:?}", run.other);
            assert_eq!(a.chrome, b.chrome);
            assert_eq!(a.covered, b.covered);
        } else {
            assert_eq!(a, cold);
            assert!(run.other.as_deref().is_some_and(|d| d.contains("Chrome")));
            assert_ne!(b.chrome.values().next().unwrap().0.header, 0);
            assert_eq!(b.chrome.values().next().unwrap().1, "One two");
        }
    }
}

#[test]
fn invalid_bound_heading_refuses_before_any_new_property_is_presented() {
    let plan = contract::compile(
        r#"component App
  state level = 2
  state kind = "heading"
  state label = "old"
  action setLevel(v:string)
    label = v
    level = v == "bad" ? 7 : 3
  view
    text "title" role=kind aria-level=level aria-label=label input=setLevel testId="heading"
"#,
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    let bad = contract_difftest::script::Event::Type("heading".into(), "bad".into());
    assert_eq!(
        case_input(&mut core, &bad),
        Ok((Verdict::Queued, Verdict::CommitRefused))
    );
    assert_eq!(core.receive(), Ok(None));
    assert_eq!(
        case_input(&mut interim, &bad),
        Ok((Verdict::Queued, Verdict::Accepted))
    );
    assert!(interim
        .receive()
        .unwrap_err()
        .contains("Heading.level outside 1..=6"));
    for table in [core.scene.tables(), interim.scene.tables()] {
        assert_eq!(table.sides.headings.values().next().unwrap().0.level, 2);
        assert_eq!(table.sides.labels.values().next().unwrap().1, "old");
    }
    let good = contract_difftest::script::Event::Type("heading".into(), "good".into());
    for result in [
        case_input(&mut core, &good),
        case_input(&mut interim, &good),
    ] {
        assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    for publication in [core.receive(), interim.receive()] {
        assert_eq!(publication, Ok(Some(Verdict::Accepted)));
    }
    let a = scene::Scene::read(&core.scene, &mut core.identities);
    let b = scene::Scene::read(&interim.scene, &mut interim.identities);
    assert_eq!(a.first_difference(&b), None);
    assert_eq!(
        core.scene.tables().sides.labels.values().next().unwrap().1,
        "good"
    );
}

#[path = "comparison/navigation.rs"]
mod navigation;

#[path = "comparison/boundary.rs"]
mod boundary;
#[path = "comparison/seeds.rs"]
mod seeds;

#[path = "comparison/generated.rs"]
mod generated;
#[path = "comparison/styles.rs"]
mod styles;
