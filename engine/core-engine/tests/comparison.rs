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
#[path = "comparison/coordinate.rs"]
mod coordinate;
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

/// Keep the stock line height and width. A common representable baseline lets
/// both hosts publish their typography row exactly, even in the native catalogue.
#[derive(Clone, Copy)]
struct GridBaseline;
impl Platform for GridBaseline {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let m = Measurer.measure(text, size, width);
        Metrics::new(m.width, m.height, (m.baseline * 64.).round() / 64.)
    }
}

fn grid_baseline_inputs() -> exact_core_engine::HostInputs {
    let mut host = measured();
    host.platform = Box::new(SizeOnly(GridBaseline));
    host
}

/// The comparison's host inputs: the viewport, the measurer both engines receive and the
/// column the current engine shows.
fn measured() -> exact_core_engine::HostInputs {
    measured_at(VIEWPORT)
}
fn measured_at(viewport: Viewport) -> exact_core_engine::HostInputs {
    exact_core_engine::HostInputs {
        viewport,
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
    generations: BTreeMap<u64, u64>,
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
            generations: BTreeMap::new(),
            handlers: None,
        }
    }

    fn capability_info(&mut self, cap: &E::Capability) -> CapabilityInfo {
        let mut info = E::info(cap);
        // An engine mints the epoch for its own construction. Compare equality
        // and epoch changes within the construction.
        let next = self.generations.len() as u64 + 1;
        info.generation = *self.generations.entry(info.generation).or_insert(next);
        info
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
                capability: self.capability_info(&work.capability),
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
    /// A difference past the unit and within one unit for each measured text.
    summed: Option<String>,
    other: Option<String>,
    /// Both hosts refused the document at boot, for the same reason.
    refused: bool,
    /// The core's detail of a boot it refused.
    boot: Option<String>,
    /// Every difference at every checkpoint: its step, its kind and its detail.
    every: Vec<(String, &'static str, String)>,
    /// What each host was given at each checkpoint, core then reference: a digest of
    /// its applied scene and of what `Find` resolves.
    given: Vec<[u64; 2]>,
}

/// A digest of everything a host holds of one checkpoint.
fn given(seen: &classify::Observation) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let scene = &seen.scene;
    format!("{:?}{:?}{:?}", scene.properties, scene.geometry, seen.finds).hash(&mut hasher);
    hasher.finish()
}

impl Run {
    /// Every difference past the unit, as `step\tdetail`, in the order recorded.
    fn past_unit(&self) -> Vec<String> {
        (self.every.iter())
            .filter(|(_, kind, _)| *kind != "geometry")
            .map(|(step, _, detail)| format!("{step}\t{detail}"))
            .collect()
    }

    fn past_detail(&self) -> Option<String> {
        let details = self.past_unit();
        (!details.is_empty()).then(|| details.join(" | "))
    }

    fn difference(&mut self, step: &str, detail: String) {
        self.other
            .get_or_insert_with(|| format!("{step}\t{detail}"));
        self.every.push((step.into(), "other", detail));
    }

    /// What a classified checkpoint found: every difference, and the first of each kind
    /// named as the caller left it. A caller may move a difference to another kind (the
    /// reply matrix refuses a sum it cannot explain), which the slots carry and the list
    /// does not.
    fn found(&mut self, step: &str, found: classify::Difference) {
        let others: Vec<_> = (found.every.iter())
            .filter(|(kind, _)| *kind == "other")
            .map(|(_, detail)| detail.clone())
            .collect();
        if let Some(moved) = found.other.filter(|detail| !others.contains(detail)) {
            self.difference(step, moved);
        }
        for detail in others {
            self.difference(step, detail);
        }
        for (slot, detail) in [
            (&mut self.summed, found.summed),
            (&mut self.geometry, found.geometry),
        ] {
            if let Some(detail) = detail {
                slot.get_or_insert_with(|| format!("{step}\t{detail}"));
            }
        }
        for (kind, detail) in found.every {
            if kind != "other" {
                self.every.push((step.into(), kind, detail));
            }
        }
    }

    fn compare<T: PartialEq + Debug>(&mut self, step: &str, property: &str, core: T, interim: T) {
        if core != interim {
            self.difference(
                step,
                format!("{property}: core {core:?}, interim {interim:?}"),
            );
        }
    }

    fn journal(
        &mut self,
        step: &str,
        mut left: Vec<Turn>,
        right: Vec<Turn>,
        found: &mut classify::Difference,
    ) {
        for (a, b) in left.iter_mut().zip(&right) {
            if let (Cause::Event(a), Cause::Event(b)) = (&mut a.cause, &b.cause) {
                classify::scroll_positions(a, b, found);
            }
        }
        self.compare(step, "turn journal", left, right);
    }

    fn checkpoint<A: Engine + Deadlines, B: Engine + Deadlines>(
        &mut self,
        step: &str,
        core: &mut Host<A>,
        interim: &mut Host<B>,
    ) {
        let receipts = [core.receive(), interim.receive()];
        let published = receipts.each_ref().map(|r| matches!(r, Ok(Some(_))));
        // A bad committed word refuses publication on both readers. Compare the exact
        // diagnosis and every observation of the last accepted scene and the new turn.
        let same_property_refusal = matches!(&receipts, [Err(a), Err(b)] if a == b &&
            (a.starts_with("role `") || a.starts_with("navigationBar `")));
        if !same_property_refusal
            && receipts
                .iter()
                .any(|r| !matches!(r, Ok(None) | Ok(Some(Verdict::Accepted))))
        {
            self.difference(
                step,
                format!(
                    "scene receipts: core {:?}, interim {:?}",
                    receipts[0], receipts[1]
                ),
            );
        }
        let a = observe(core, published[0]);
        let b = observe(interim, published[1]);
        self.given.push([given(&a), given(&b)]);
        let mut found = classify::classify(&a, &b);
        self.journal(step, core.new_turns(), interim.new_turns(), &mut found);
        self.found(step, found);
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

    /// Equal, unit, differs, or refused by both at boot.
    fn class(&self) -> usize {
        match (self.other.as_ref().or(self.summed.as_ref()), &self.geometry) {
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
    Ok((Host::new(core, plan), reference_host(plan)?))
}

/// Each published node by its path of child indices: its frame's bits.
fn frames_by_path(scene: &Snapshot) -> BTreeMap<Vec<usize>, [u32; 4]> {
    let mut out = BTreeMap::new();
    let mut pending: Vec<_> = scene
        .tables()
        .roots
        .iter()
        .enumerate()
        .map(|(i, &r)| (vec![i], r))
        .collect();
    while let Some((path, id)) = pending.pop() {
        let item = scene.item(id).expect("applied live node");
        let n = &item.node;
        out.insert(
            path.clone(),
            [n.x, n.y, n.width, n.height].map(f32::to_bits),
        );
        for (i, &c) in item.children.iter().enumerate() {
            let mut p = path.clone();
            p.push(i);
            pending.push((p, c));
        }
    }
    out
}

/// The core after edits setting `v` to "0" through `state`, against a cold core booted
/// with `v` at `state`; `None` where they publish the same frames or the plan is refused.
fn live_against_cold(source: &str, state: &str) -> Option<String> {
    let flips = state.parse::<usize>().unwrap() + 1;
    let cold_source = source
        .replacen("state v = \"0\"", &format!("state v = \"{state}\""), 1)
        .replacen(
            "state f = false",
            &format!("state f = {}", flips % 2 == 1),
            1,
        );
    let (plan, cold_plan) = (
        contract::compile(source).ok()?,
        contract::compile(&cold_source).ok()?,
    );
    if !exact_core_link::admit(&plan).is_ok_and(|a| a.missing.is_empty()) {
        return None;
    }
    let (mut live, _) = hosts(&plan, false).ok()?;
    let (mut cold, _) = hosts(&cold_plan, false).ok()?;
    for host in [&mut live, &mut cold] {
        host.engine.open("/").ok()?;
        host.receive().ok()?;
    }
    for i in 0..=state.parse::<usize>().unwrap() {
        let Ok(Answered::Node(Some(node))) = live.engine.sync(Question::Find {
            test_id: "label".into(),
        }) else {
            return Some("no edit target".into());
        };
        live.send(Event::Text {
            node,
            text: i.to_string(),
        });
        live.receive().ok()?;
    }
    let (a, b) = (frames_by_path(&live.scene), frames_by_path(&cold.scene));
    (a != b).then(|| {
        let first = a
            .iter()
            .find(|(k, v)| b.get(*k) != Some(*v))
            .map(|(k, v)| {
                format!(
                    "{k:?}: live {:?}, cold {:?}",
                    v.map(f32::from_bits),
                    b.get(k).map(|v| v.map(f32::from_bits))
                )
            })
            .unwrap_or_else(|| "node sets differ".into());
        first
    })
}

/// The reference: the current engine with the publisher a product whose registry selects
/// accessibility is linked with, which reads each node's accessibility state and progress
/// value into its authored row. Its host holds the revisions that publisher gives it and
/// nothing else.
fn reference_host(plan: &Plan) -> Result<Host<Interim>, String> {
    reference_host_at(plan, VIEWPORT)
}

fn reference_host_at(plan: &Plan, viewport: Viewport) -> Result<Host<Interim>, String> {
    reference_measured(plan, viewport, Box::new(Measurer))
}
fn reference_links() -> exact_engine_interim::Linked {
    exact_engine_interim::Linked(
        Links::ALL,
        exact_apple_session::accessibility::ACCESSIBLE_RECEIPTS,
    )
}
fn reference_measured(
    plan: &Plan,
    viewport: Viewport,
    platform: Box<dyn Platform>,
) -> Result<Host<Interim>, String> {
    let links = reference_links();
    let interim = Interim::from_plan(&plan.encode(), 7, platform, viewport, links)
        .map_err(|e| format!("interim constructor: {e}"))?;
    Ok(Host::new(field_policy(interim, plan), plan))
}

/// The current engine with the field policy a native product installs for a plan whose
/// fields take focus, blur or submit.
#[cfg_attr(not(exact_native), allow(unused_mut))]
fn field_policy(mut interim: Interim, plan: &Plan) -> Interim {
    #[cfg(exact_native)]
    {
        use exact_plan::EventKind::{Blur, Focus, Submit};
        let takes = |events: &[exact_plan::EventKind]| {
            plan.handlers.iter().any(|h| events.contains(&h.event))
        };
        if takes(&[Focus, Blur, Submit]) {
            interim.install_field_policy();
        }
        if takes(&[Submit]) {
            interim.install_field_submit();
        }
    }
    #[cfg(not(exact_native))]
    let _ = plan;
    interim
}

fn open(
    run: &mut Run,
    core: &mut Host<impl Engine + Deadlines>,
    interim: &mut Host<impl Engine + Deadlines>,
) {
    let (a, b) = (core.engine.open("/"), interim.engine.open("/"));
    // Refusal diagnostics may contain the engine's own compatible repair advice; the
    // core's detail is kept where only the core refused, so a table can name its fault.
    let detail = a.as_ref().err().map(|e| e.detail.clone());
    let (a, b) = (a.map_err(|e| e.reason), b.map_err(|e| e.reason));
    run.refused = a.is_err() && a == b;
    run.boot.clone_from(&detail);
    run.compare("open", "canonical URL or refusal reason", &a, &b);
    if let (Some(detail), Ok(_)) = (detail, &b) {
        run.other = run
            .other
            .take()
            .map(|d| format!("{d}\tcore detail {detail}"));
    }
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

fn compare_scroll(
    run: &mut Run,
    name: &str,
    a: u32,
    b: u32,
    core: &mut Host<impl Engine + Deadlines>,
    interim: &mut Host<impl Engine + Deadlines>,
) {
    for motion in [ScrollMotion::End, ScrollMotion::Offset(50.)] {
        let event = |node| Event::Scroll {
            node,
            motion,
            position: None,
        };
        let step = format!("{name} {motion:?}");
        let verdicts = (core.send(event(a)), interim.send(event(b)));
        run.compare(&step, "scroll verdicts", verdicts.0, verdicts.1);
        if verdicts.0 != (Verdict::Queued, Verdict::Accepted) {
            run.difference(
                &step,
                format!(
                    "scroll did not commit: core {:?}, interim {:?}",
                    verdicts.0, verdicts.1
                ),
            );
        }
        for (side, turns) in [
            ("core", core.engine.turns(core.turns)),
            ("interim", interim.engine.turns(interim.turns)),
        ] {
            if !turns.iter().any(|t| {
                matches!(
                    &t.cause,
                    Cause::Event(Event::Scroll {
                        position: Some(_),
                        ..
                    })
                )
            }) {
                run.difference(
                    &step,
                    format!("{side} published no settled scroll position"),
                );
            }
        }
        run.checkpoint(&step, core, interim);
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
    if (!plan.resources.is_empty() || !plan.mutations.is_empty()) && plan.fetches.is_empty() {
        return replies::call_program(plan, case);
    }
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

/// A container that writes a colour, a size, a weight and an alignment authors those rows
/// of its text and of the text in a button box. A field and a native button keep the
/// platform's, and a button box's implied alignment authors none.
#[test]
fn a_native_control_and_an_implied_declaration_author_no_text_row() {
    let plan = contract::compile(
        "component App\n  state v = \"x\"\n  action edit(t: string)\n    v = t\n  action go\n    v = \"y\"\n  view\n    column\n      view color=\"#224466\" font-size=12 font-weight=700 text-align=\"right\"\n        text \"label\" testId=\"label\"\n        input value=v input=edit aria-label=\"Field\" testId=\"field\"\n        button \"Go\" press=go testId=\"native\"\n        button press=go appearance=\"none\" testId=\"box\"\n          text \"inside\" testId=\"inside\"\n      button press=go appearance=\"none\" testId=\"bare\"\n        text \"bare\" testId=\"plain\"\n",
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
}

#[path = "comparison/ledger.rs"]
mod ledger;

#[path = "comparison/replies.rs"]
mod replies;

#[path = "comparison/styled_routes.rs"]
mod styled_routes;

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

#[path = "comparison/scenes.rs"]
mod scenes;

#[path = "comparison/navigation.rs"]
mod navigation;

#[path = "comparison/boundary.rs"]
mod boundary;
#[path = "comparison/seeds.rs"]
mod seeds;

#[path = "comparison/app_styles.rs"]
mod app_styles;
#[path = "comparison/browser.rs"]
mod browser;
#[path = "comparison/calls.rs"]
mod calls;
#[path = "comparison/cleared.rs"]
mod cleared;
#[path = "comparison/generated.rs"]
mod generated;
#[path = "comparison/presented.rs"]
mod presented;
#[path = "comparison/properties.rs"]
mod properties;
#[path = "comparison/routes.rs"]
mod routes;
#[path = "comparison/selection.rs"]
mod selection;
#[path = "comparison/styles.rs"]
mod styles;
#[path = "comparison/tables.rs"]
mod tables;

#[path = "comparison/lists.rs"]
mod lists;
#[path = "comparison/text_fields.rs"]
mod text_fields;

#[test]
fn ordinary_less_than_matches_numeric_and_utf16_ordering() {
    for (left, right, expected) in [
        ("-2", "1", true),
        ("1", "1", false),
        ("2", "1", false),
        ("\"a\"", "\"ab\"", true),
        ("\"ab\"", "\"a\"", false),
        ("\"z\"", "\"z\"", false),
        ("\"😀\"", "\"\u{e000}\"", true),
    ] {
        let source = format!("component App\n  state a = {left}\n  state b = {right}\n  state yes = false\n  action compare\n    yes = a < b\n  view\n    column\n      button height=24 press=compare aria-label=\"Compare\" testId=\"go\"\n      text (yes ? \"yes\" : \"no\") height=24 testId=\"answer\"\n");
        let plan = contract::compile(&source).unwrap();
        let a = exact_core_link::admit(&plan).unwrap();
        assert!(a.missing.is_empty(), "{:?}", a.missing);
        assert_eq!(a.used.get("opcode.Lt"), Some(&1));
        let (mut core, mut current) = hosts(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut current);
        fn press(host: &mut Host<impl Engine + Deadlines>) {
            let node = generated::find(host, "go").unwrap();
            assert_eq!(host.send(Event::Press { node }).1, Verdict::Accepted);
        }
        press(&mut core);
        press(&mut current);
        run.checkpoint("compare", &mut core, &mut current);
        assert!(run.class() <= 1, "{:?}", run.every);
        let node = generated::find(&mut core, "answer").unwrap();
        let word = if expected { "yes" } else { "no" };
        assert_eq!(
            core.engine.sync(Question::Text { node }),
            Ok(Answered::Texts(vec![word.into()]))
        );
    }
}
