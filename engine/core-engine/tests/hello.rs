//! Hello's plan as its product builds it, driven through `Engine` on the core with the links
//! generated for it and on the interim engine as the Apple session constructs it, gives the
//! same applied scene row for row, the same URLs and the same verdicts (LLP 1190 C10), at
//! the body sizes the platforms report and across a change of text size. Each step is
//! asserted on each engine, its verdict and what it did, before the two are compared, and
//! each observation the comparison reads is seeded alone. The press step's control is
//! Hello's product with one button added, built the same way, through the same script.
//! Where the engines differ by design, the difference is stated and compared as stated.
use exact_engine_api::*;
use exact_plan::Plan;
use exact_scene::{Revision, Snapshot};

/// The links the product's build generates for Hello's plan.
const LINKS: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/hello.links.rs"));
type Core = exact_core_engine::CoreEngine<
    { LINKS.data.is_some() },
    { exact_core_engine::edits(&LINKS) },
    { exact_core_engine::routes(&LINKS) },
    { LINKS.selection() },
>;

/// Hello's source with one button added, which the build derives from Hello's (its text
/// the label of a button whose press toggles it), and the links it generates for it.
const CONTROL: &str = include_str!(concat!(env!("OUT_DIR"), "/control.contract"));
const CONTROL_LINKS: exact_core_plan::Links =
    include!(concat!(env!("OUT_DIR"), "/control.links.rs"));
type Control = exact_core_engine::CoreEngine<
    { CONTROL_LINKS.data.is_some() },
    { exact_core_engine::edits(&CONTROL_LINKS) },
    { exact_core_engine::routes(&CONTROL_LINKS) },
    { CONTROL_LINKS.selection() },
>;

/// The body sizes the hosts report: the Mac's 13 points, the web's 16, and the body of each
/// of iOS's text sizes, from 14 through its default 17 to 53 at the largest accessibility
/// size.
const BODIES: [f32; 13] = [
    13., 14., 15., 16., 17., 19., 21., 23., 28., 33., 40., 47., 53.,
];

/// A measurer whose answer depends on the size and the offered width: half the size a
/// character, broken into lines at the offer.
struct Measured;
impl StyledPlatform for Measured {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs[0].style.font_size;
        let advance = size / 2.;
        let wrap = ((width / advance).floor() as usize).max(1);
        let n = text.chars().count();
        let lines = n.max(1).div_ceil(wrap);
        Metrics::new(
            (advance * n.min(wrap) as f32).min(width),
            size * lines as f32,
            size * 0.8,
        )
    }
}

fn hello_source() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract")
}

/// Hello's plan as the Apple tool compiles it for the product.
fn product_plan() -> Vec<u8> {
    contract::compile_path_mapped(&hello_source())
        .unwrap()
        .0
        .encode()
}

/// The control's plan as the Apple tool would compile it for Hello's product: at Hello's
/// path, with its manifest.
fn control_plan() -> Vec<u8> {
    let compiled = contract::compile_path_source_mapped(&hello_source(), CONTROL);
    compiled.unwrap().0.encode()
}

fn viewport(width: f32, font: f32) -> Viewport {
    Viewport {
        width,
        height: 700.,
        font,
    }
}

fn interim(bytes: &[u8], session: u64, v: Viewport) -> exact_core_engine::CoreEngine {
    exact_core_engine::CoreEngine::new(Plan::decode(bytes).unwrap(), session, host_inputs(v))
        .unwrap()
}

fn host_inputs(v: Viewport) -> exact_core_engine::HostInputs {
    exact_core_engine::HostInputs {
        viewport: v,
        platform: Box::new(Measured),
        column: exact_style_api::css::metrics::column(),
    }
}

fn core(plan: &Plan, session: u64, v: Viewport) -> Core {
    Core::product(plan, session, host_inputs(v), LINKS).unwrap()
}

fn control(plan: &Plan, session: u64, v: Viewport) -> Control {
    Control::product(plan, session, host_inputs(v), CONTROL_LINKS).unwrap()
}

/// What a host observes of an engine, each kind read by its own comparison.
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// A taken revision's rows, its document generation left out: the two engines number
    /// generations apart by design ([`the_engines_differ_as_designed_when_a_session_is_recreated`]).
    Rows(serde_json::Value),
    /// A take that published nothing.
    Nothing,
    /// The scene the host holds after applying a revision.
    Scene(String),
    /// A step's verdict.
    Verdict(&'static str, Verdict),
    /// A URL the engine returns.
    Url(String),
    /// A refusal's reason, detail and fix.
    Refusal(String, String, &'static str),
    /// Every record of the turn log, whole.
    Turns(Vec<String>),
    /// The first-line baselines a revision publishes, in its rows' order.
    Baselines(Vec<f32>),
}
impl Seen {
    /// The comparison that reads this observation.
    fn comparison(&self) -> &'static str {
        match self {
            Seen::Rows(_) | Seen::Nothing => "rows",
            Seen::Scene(_) => "scene",
            Seen::Verdict(..) => "verdict",
            Seen::Url(_) => "url",
            Seen::Refusal(..) => "refusal",
            Seen::Turns(_) => "turns",
            Seen::Baselines(_) => "baseline",
        }
    }
}

/// One observation perturbed alone where a host reads it, to show the comparison that
/// reads it rejects the change; or the core's text size change a point away; or the press
/// built from the presented receipt's document generation instead of the applied node's.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Seed {
    None,
    /// A published node's `x`, in the rows as taken.
    PublishedX,
    /// An applied node's `y`, in the scene the host holds.
    AppliedY,
    Url,
    Verdict,
    RefusalReason,
    TurnUrl,
    TextSize,
    /// A published first-line baseline, zero where it was not.
    Baseline,
    DocumentGeneration,
}

/// What a host sees of one engine: each observation in order, and the applied scene.
struct Host {
    engine: &'static str,
    seen: Vec<Seen>,
    scene: Snapshot,
    /// The receipt of the revision last presented.
    shown: Option<Acknowledgement>,
    /// The receipt of the revision last acknowledged.
    acknowledged: Option<Acknowledgement>,
    seed: Seed,
}
impl Host {
    fn new(engine: &'static str, seed: Seed) -> Self {
        Self {
            engine,
            seen: vec![],
            scene: Snapshot::default(),
            shown: None,
            acknowledged: None,
            seed,
        }
    }
    /// Whether `seed` perturbs this observation: the first of its kind.
    fn seeded(&mut self, seed: Seed) -> bool {
        let hit = self.seed == seed;
        if hit {
            self.seed = Seed::None;
        }
        hit
    }
    fn see(&mut self, what: Seen) {
        self.seen.push(what);
    }
    fn verdict(&mut self, step: &'static str, v: Verdict, expected: Verdict) {
        assert_eq!(v, expected, "{step} on {}", self.engine);
        let v = match self.seeded(Seed::Verdict) {
            true => Verdict::Dropped,
            false => v,
        };
        self.see(Seen::Verdict(step, v));
    }
    fn url(&mut self, url: String) {
        assert_eq!(url, "/", "the URL on {}", self.engine);
        let url = match self.seeded(Seed::Url) {
            true => "/seeded".into(),
            false => url,
        };
        self.see(Seen::Url(url));
    }
    /// Take what the engine publishes, apply it and acknowledge or refuse it, and return it.
    fn take<E: Engine>(&mut self, e: &mut E, acknowledge: bool) -> Option<Revision> {
        let Some(r) = e.take_revision().unwrap() else {
            self.see(Seen::Nothing);
            return None;
        };
        let h = r.header;
        let receipt = Acknowledgement::new(h.session, h.revision, h.generation);
        let mut rows = serde_json::to_value(&r).unwrap();
        rows["header"]["generation"] = 0.into();
        if self.seeded(Seed::PublishedX) {
            let x = rows["nodes"][0]["x"].as_f64().unwrap();
            rows["nodes"][0]["x"] = (x + 1.).into();
        }
        let baselines = baselines(&mut rows);
        self.see(Seen::Rows(rows));
        if !baselines.is_empty() {
            let mut baselines = baselines;
            if self.seeded(Seed::Baseline) {
                baselines[0] = 0.;
            }
            self.see(Seen::Baselines(baselines));
        }
        if acknowledge {
            self.scene.apply(&r).unwrap();
            let mut tables = self.scene.tables();
            #[cfg(exact_typography)]
            for (row, _) in tables.sides.typography.values_mut() {
                row.baseline = 0.;
            }
            if self.seeded(Seed::AppliedY) {
                tables.items[0].node.y += 1.;
            }
            self.see(Seen::Scene(format!("{tables:?}")));
            let v = e.acknowledge(receipt);
            self.verdict("acknowledge", v, Verdict::Accepted);
            self.acknowledged = Some(receipt);
        } else {
            let v = e.refuse(receipt);
            self.verdict("refuse", v, Verdict::Accepted);
        }
        self.shown = Some(receipt);
        Some(r)
    }
    /// Take a revision the step must publish, on `base` (0 for a whole one).
    fn publishes<E: Engine>(&mut self, e: &mut E, acknowledge: bool, base: u64, step: &str) {
        let r = self.take(e, acknowledge);
        let r = r.unwrap_or_else(|| panic!("{step} publishes nothing on {}", self.engine));
        assert_eq!(r.header.base, base, "{step}'s base on {}", self.engine);
    }
    /// Take a delta the step must publish on the revision last acknowledged.
    fn delta<E: Engine>(&mut self, e: &mut E, acknowledge: bool, step: &str) {
        let base = self.acknowledged.unwrap().revision;
        self.publishes(e, acknowledge, base, step);
    }
    fn nothing<E: Engine>(&mut self, e: &mut E, step: &str) {
        let r = self.take(e, true);
        assert!(r.is_none(), "{step} publishes on {}", self.engine);
    }
    /// The applied label's text, and its node's height where the label is a root: a button
    /// frames its label and publishes the label's own node empty.
    fn label(&self) -> (String, Option<f32>) {
        let tables = self.scene.tables();
        let (row, text) = tables.sides.texts.values().next().unwrap();
        let n = self.scene.item(row.node).unwrap().node;
        (
            text.clone(),
            tables.roots.contains(&row.node).then_some(n.height),
        )
    }
    /// The label reads `text`, at `size` points broken at `width` by the measurer.
    fn shows(&self, text: &str, width: f32, size: f32, step: &str) {
        let n = text.chars().count();
        let lines = n.div_ceil(((width / (size / 2.)).floor() as usize).max(1));
        let (shown, height) = self.label();
        assert_eq!(shown, text, "{step}: the label on {}", self.engine);
        if let Some(height) = height {
            let lines = size * lines as f32;
            assert_eq!(
                height, lines,
                "{step}: the label's lines on {}",
                self.engine
            );
        }
    }
    fn turns<E: Engine>(&mut self, e: &E) {
        let mut turns: Vec<_> = e.turns(0).into_iter().map(|t| format!("{t:?}")).collect();
        if self.seeded(Seed::TurnUrl) {
            turns[0] = turns[0].replace("url: \"/\"", "url: \"/seeded\"");
        }
        self.see(Seen::Turns(turns));
    }
}

/// Open `/` at the session's body size and present the first revision.
fn boot<E: Engine>(e: &mut E, host: &mut Host, body: f32) {
    let opened = e.open("/").unwrap();
    host.url(opened);
    host.url(e.url());
    let first = e.turns(0);
    assert_eq!(first.len(), 1, "the open's turn on {}", host.engine);
    assert_eq!(
        first[0].cause,
        Cause::Open("/".into()),
        "on {}",
        host.engine
    );
    host.publishes(e, true, 0, "the open");
    host.shows("Hello world", 390., body, "the open");
    host.nothing(e, "an acknowledged boot");
}

/// The label a press on the control's button toggles to.
fn toggled(label: &'static str) -> &'static str {
    match label {
        "Hello world" => "Hello again",
        _ => "Hello world",
    }
}

/// A press on the root as the host shows it, the node's generation from the applied node
/// and the revision from the presented receipt, then an idle run; it returns the label
/// shown after. Where the root takes input (the control's button) its handler runs: the turn
/// record names the press and the handler's write, and a delta on the revision last
/// acknowledged shows the label toggled. Hello's text takes none, so the press runs no
/// handler, records no turn and publishes nothing.
fn press<E: Engine>(
    e: &mut E,
    host: &mut Host,
    body: f32,
    label: &'static str,
    button: bool,
    step: &'static str,
) -> &'static str {
    let tables = host.scene.tables();
    let root = tables.roots[0];
    let shown = host.shown.unwrap();
    let generation = match host.seed {
        Seed::DocumentGeneration => shown.generation,
        _ => host.scene.item(root).unwrap().node.generation,
    };
    let event = Event::Shown {
        revision: shown.revision,
        generation,
        input: Box::new(Event::Press { node: root }),
    };
    let before = e.next_turn_index();
    let v = e.post(event.clone());
    host.verdict("post", v, Verdict::Queued);
    let ran = e.run();
    let after = match button {
        true => {
            host.verdict(step, ran, Verdict::Accepted);
            let turn = e.turns(before);
            assert_eq!(turn.len(), 1, "{step}'s turn on {}", host.engine);
            assert_eq!(turn[0].cause, Cause::Event(event), "on {}", host.engine);
            let wrote: Vec<_> = turn[0].writes.iter().map(|w| w.slot.as_str()).collect();
            assert_eq!(wrote, ["greeted"], "the handler's write on {}", host.engine);
            host.delta(e, true, step);
            toggled(label)
        }
        false => {
            host.verdict(step, ran, Verdict::Dropped);
            let next = e.next_turn_index();
            assert_eq!(next, before, "{step} on {}", host.engine);
            host.nothing(e, step);
            label
        }
    };
    host.shows(after, 390., body, step);
    let v = e.run();
    host.verdict("an idle run", v, Verdict::Idle);
    after
}

/// Boot at a body size and a press, a narrower offer that breaks the label, a text size
/// change and back, a refused revision and its whole resend, a press after that recovery, a
/// refused body, an unknown location, a route-free reopen, a width after the last
/// acknowledgement and the turn record. `button` is whether the root is the control's
/// button. Each step's verdict and effect is asserted on the engine before the two engines'
/// observations are compared.
fn script<E: Engine>(e: &mut E, host: &mut Host, body: f32, larger: f32, button: bool) {
    boot(e, host, body);
    let mut label = press(e, host, body, "Hello world", button, "a press at boot");
    for (step, size) in [
        ("a narrow offer", body),
        ("a larger text", larger),
        ("back", body),
    ] {
        let v = e.resize(viewport(60., size));
        host.verdict("resize", v, Verdict::Accepted);
        host.delta(e, true, step);
        host.shows(label, 60., size, step);
    }
    let v = e.resize(viewport(390., body));
    host.verdict("resize", v, Verdict::Accepted);
    host.delta(e, false, "a refused revision");
    host.shows(label, 60., body, "a refused revision");
    host.publishes(e, true, 0, "its whole resend");
    host.shows(label, 390., body, "its whole resend");
    host.nothing(e, "an acknowledged resend");
    label = press(e, host, body, label, button, "a press after the resend");
    for font in [f32::NAN, -1.] {
        let v = e.resize(viewport(390., font));
        host.verdict("resize to no body size", v, Verdict::AppRefused);
    }
    host.nothing(e, "a refused body");
    let r = e.open("/missing").unwrap_err();
    assert_eq!(
        format!("{:?}", r.reason),
        "UnknownRoute",
        "on {}",
        host.engine
    );
    let reason = match host.seeded(Seed::RefusalReason) {
        true => "Syntax".into(),
        false => format!("{:?}", r.reason),
    };
    host.see(Seen::Refusal(reason, r.detail, r.fix));
    host.url(e.url());
    let opened = e.open("/").unwrap();
    host.url(opened);
    host.nothing(e, "a route-free reopen");
    let step = "a width after the last acknowledgement";
    let v = e.resize(viewport(200., body));
    host.verdict("resize", v, Verdict::Accepted);
    host.delta(e, true, step);
    host.shows(label, 200., body, step);
    host.nothing(e, "an acknowledged width");
    host.turns(e);
}

/// The first-line baselines of a revision's typography rows, taken out of the rows. The
/// core lays text out on the 1/64-point grid and publishes its baseline there, and the
/// interim engine publishes the measurer's; they are compared as the comparison suite
/// classes a coordinate in its unit class ([`same_baselines`]). A build without typography
/// rows publishes none.
fn baselines(rows: &mut serde_json::Value) -> Vec<f32> {
    let Some(typography) = rows.get_mut("typography").and_then(|t| t.as_array_mut()) else {
        return vec![];
    };
    let take = |row: &mut serde_json::Value| row["baseline"].take().as_f64().unwrap() as f32;
    typography.iter_mut().map(take).collect()
}

#[path = "../../core-cost/src/classes/grid.rs"]
mod grid;

fn same_baselines(interim: &[f32], core: &[f32]) -> bool {
    interim.len() == core.len()
        && interim
            .iter()
            .zip(core)
            .all(|(&i, &c)| grid::coordinate(c.into(), i.into()) != grid::Class::Differs)
}

/// The comparison that first rejects the core's observations against the interim engine's,
/// and where.
fn rejection(interim: &Host, core: &Host) -> Option<(&'static str, usize)> {
    for (n, (i, c)) in interim.seen.iter().zip(&core.seen).enumerate() {
        let same = match (i, c) {
            (Seen::Baselines(i), Seen::Baselines(c)) => same_baselines(i, c),
            _ => i == c,
        };
        if !same {
            return Some((i.comparison(), n));
        }
    }
    (interim.seen.len() != core.seen.len()).then_some(("length", interim.seen.len()))
}

fn equal(interim: &Host, core: &Host, at: f32) {
    if let Some((comparison, n)) = rejection(interim, core) {
        let (i, c) = (interim.seen.get(n), core.seen.get(n));
        panic!("{comparison} rejects observation {n} at {at} points:\n{i:?}\n{c:?}");
    }
}

/// One way a core can fail at its boundary, which the script must refuse.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    /// Every shown press after a whole resend is dropped at the identity check.
    DropsPressesAfterAResend,
    /// The whole resend's acknowledgement is accepted and the resend left in flight.
    KeepsTheResendInFlight,
}

/// A core with a [`Fault`]: a double that forwards every call to the core but the faulty
/// one.
struct Faulty<E> {
    core: E,
    fault: Fault,
    refused: bool,
    /// The whole resend's revision, once taken.
    resent: Option<u64>,
}
impl<E: Engine> Faulty<E> {
    fn new(core: E, fault: Fault) -> Self {
        Self {
            core,
            fault,
            refused: false,
            resent: None,
        }
    }
}
impl<E: Engine> Engine for Faulty<E> {
    type Capability = E::Capability;
    fn info(capability: &Self::Capability) -> CapabilityInfo {
        E::info(capability)
    }
    fn post(&mut self, event: Event) -> Verdict {
        let event = match event {
            Event::Shown {
                revision,
                generation,
                input,
            } if self.fault == Fault::DropsPressesAfterAResend && self.resent.is_some() => {
                let generation = generation + 1;
                Event::Shown {
                    revision,
                    generation,
                    input,
                }
            }
            event => event,
        };
        self.core.post(event)
    }
    fn run(&mut self) -> Verdict {
        self.core.run()
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.core.sync(question)
    }
    fn deliver(&mut self, capability: &Self::Capability, reply: Reply) -> Verdict {
        self.core.deliver(capability, reply)
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.core.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.core.take_cancelled()
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.core.resize(viewport)
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        let kept = self.fault == Fault::KeepsTheResendInFlight;
        if kept && self.resent == Some(shown.revision) {
            return Verdict::Accepted;
        }
        self.core.acknowledge(shown)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.refused = true;
        self.core.refuse(shown)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        let r = self.core.take_revision()?;
        if let Some(h) = r.as_ref().map(|r| r.header) {
            if self.refused && h.base == 0 && self.resent.is_none() {
                self.resent = Some(h.revision);
            }
        }
        Ok(r)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.core.open(url)
    }
    fn url(&self) -> String {
        self.core.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.core.turns(from)
    }
    fn next_turn_index(&self) -> u64 {
        self.core.next_turn_index()
    }
    fn forget_turns(&mut self, before: u64) {
        self.core.forget_turns(before)
    }
}

/// The two hosts' observations of one plan through the script at a body size, the core's
/// host seeded. `button` is whether the plan is the control.
fn both<E: Engine>(
    bytes: &[u8],
    mut core: E,
    body: f32,
    larger: f32,
    seed: Seed,
    button: bool,
) -> (Host, Host) {
    let v = viewport(390., body);
    let (mut on_interim, mut on_core) = (Host::new("interim", Seed::None), Host::new("core", seed));
    script(
        &mut interim(bytes, 1, v),
        &mut on_interim,
        body,
        larger,
        button,
    );
    let shifted = if seed == Seed::TextSize { 1. } else { 0. };
    script(&mut core, &mut on_core, body, larger + shifted, button);
    (on_interim, on_core)
}

/// The two hosts' observations of Hello at a body size, the core seeded.
fn hello(bytes: &[u8], plan: &Plan, body: f32, larger: f32, seed: Seed) -> (Host, Host) {
    let core = core(plan, 1, viewport(390., body));
    both(bytes, core, body, larger, seed, false)
}

/// The two hosts' observations of the control at a body size, the core seeded and faulty.
fn controlled(body: f32, larger: f32, seed: Seed, fault: Fault) -> (Host, Host) {
    let bytes = control_plan();
    let plan = Plan::decode(&bytes).unwrap();
    let core = Faulty::new(control(&plan, 1, viewport(390., body)), fault);
    both(&bytes, core, body, larger, seed, true)
}

#[test]
fn hello_through_both_engines_is_one_scene_at_every_body_size() {
    let bytes = product_plan();
    let plan = Plan::decode(&bytes).unwrap();
    // The adapter's build compiles Hello's source without the app's manifest, so its plan
    // lacks the product's identifier; the links generated for either are the same.
    let built = Plan::decode(include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"))).unwrap();
    let links = |p: &Plan| exact_core_link::emit(p).unwrap();
    assert_eq!(links(&plan), links(&built), "the product's links");
    for (n, &body) in BODIES.iter().enumerate() {
        let larger = BODIES[(n + 3) % BODIES.len()];
        let (on_interim, on_core) = hello(&bytes, &plan, body, larger, Seed::None);
        equal(&on_interim, &on_core, body);
    }
}

/// A core built from plan bytes that are then dropped, with the plan decoded from them: the
/// engine owns what it runs, as a host's session keeps its engine across calls from bytes
/// it was only lent.
fn owned(body: f32) -> Core {
    let bytes = product_plan();
    let plan = Plan::decode(&bytes).unwrap();
    drop(bytes);
    Core::product(plan, 1, host_inputs(viewport(390., body)), LINKS).unwrap()
}

/// Hello's script runs unchanged on a core that outlives the bytes and the plan it was
/// built from, and its host sees what the interim engine's sees. A plan handed over by
/// reference count is shared with the engine, not copied.
#[test]
fn a_core_that_owns_its_plan_runs_hellos_script() {
    let bytes = product_plan();
    for (n, &body) in BODIES.iter().enumerate() {
        let larger = BODIES[(n + 3) % BODIES.len()];
        let (on_interim, on_core) = both(&bytes, owned(body), body, larger, Seed::None, false);
        equal(&on_interim, &on_core, body);
    }
    let shared = std::rc::Rc::new(Plan::decode(&bytes).unwrap());
    let core = Core::product(&shared, 1, host_inputs(viewport(390., 17.)), LINKS).unwrap();
    assert!(std::rc::Rc::strong_count(&shared) > 1, "the engine's plan");
    drop(core);
    assert_eq!(
        std::rc::Rc::strong_count(&shared),
        1,
        "a dropped engine's plan"
    );
}

/// The press Hello's script builds, at boot and after the whole resend, reaches the
/// handler on both engines where the plan has one: the control, Hello's product with one
/// button added, built and linked as Hello's is. The two engines' observations of the
/// whole script are equal there too.
#[test]
fn a_shown_press_reaches_its_handler_on_both_engines() {
    let bytes = control_plan();
    let built = include_str!(concat!(env!("OUT_DIR"), "/control.links.rs"));
    let links = exact_core_link::emit(&Plan::decode(&bytes).unwrap()).unwrap();
    assert_eq!(links, built, "the control's links");
    assert!(CONTROL_LINKS.routes.is_none() && CONTROL_LINKS.data.is_none());
    for (n, &body) in BODIES.iter().enumerate() {
        let larger = BODIES[(n + 3) % BODIES.len()];
        let (on_interim, on_core) = controlled(body, larger, Seed::None, Fault::None);
        equal(&on_interim, &on_core, body);
    }
}

/// A core that drops every shown press after a whole resend is refused at the press after
/// the resend.
#[test]
#[should_panic(expected = "a press after the resend on core")]
fn a_core_that_drops_presses_after_a_resend_is_refused() {
    controlled(17., 23., Seed::None, Fault::DropsPressesAfterAResend);
}

/// A core that accepts the resend's acknowledgement and leaves the resend in flight
/// publishes nothing for the width after it.
#[test]
#[should_panic(expected = "a width after the last acknowledgement publishes nothing on core")]
fn an_acknowledgement_that_leaves_its_revision_in_flight_is_refused() {
    let bytes = product_plan();
    let plan = Plan::decode(&bytes).unwrap();
    let core = Faulty::new(
        core(&plan, 1, viewport(390., 17.)),
        Fault::KeepsTheResendInFlight,
    );
    both(&bytes, core, 17., 23., Seed::None, false);
}

/// Each seed perturbs one observation of the core's host alone, and the comparison that
/// reads it rejects it: a published and an applied coordinate, a returned URL, a verdict, a
/// refusal's reason, a turn record's field and a text size change a point away.
#[test]
fn each_seeded_observation_is_rejected_by_the_comparison_that_reads_it() {
    let bytes = product_plan();
    let plan = Plan::decode(&bytes).unwrap();
    let seeds = [
        (Seed::PublishedX, "rows"),
        (Seed::AppliedY, "scene"),
        (Seed::Url, "url"),
        (Seed::Verdict, "verdict"),
        (Seed::RefusalReason, "refusal"),
        (Seed::TurnUrl, "turns"),
        (Seed::TextSize, "rows"),
        #[cfg(exact_typography)]
        (Seed::Baseline, "baseline"),
    ];
    let (on_interim, on_core) = hello(&bytes, &plan, 17., 23., Seed::None);
    assert_eq!(rejection(&on_interim, &on_core), None);
    for (seed, comparison) in seeds {
        let (on_interim, on_core) = hello(&bytes, &plan, 17., 23., seed);
        let rejected = rejection(&on_interim, &on_core).map(|r| r.0);
        assert_eq!(rejected, Some(comparison), "{seed:?}");
    }
}

/// A press built from the presented receipt's document generation, where the applied node's
/// is another, is dropped by the core's identity check before it reaches a handler.
#[test]
#[should_panic(expected = "a press at boot on core")]
fn a_press_built_from_the_document_generation_is_refused() {
    controlled(17., 23., Seed::DocumentGeneration, Fault::None);
}

/// Where the engines differ by design. The interim engine's scene producer numbers every
/// construction's document generation 1, the generation reserved for a producer with no
/// effects scoped to its construction; the core numbers each construction's from the
/// process's construction serial, so that nothing another construction issued is admitted.
/// So a receipt a retired session issued, presented to a session recreated under the same
/// id, is the recreated session's own on the interim engine: one for the revision it has
/// presented is accepted again, and one for a later revision is out of order. On the core
/// either is of a stale generation.
#[test]
fn the_engines_differ_as_designed_when_a_session_is_recreated() {
    let bytes = product_plan();
    let plan = Plan::decode(&bytes).unwrap();
    let v = viewport(390., 17.);
    fn present<E: Engine>(e: &mut E) -> Acknowledgement {
        let h = e.take_revision().unwrap().unwrap().header;
        let receipt = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(e.acknowledge(receipt), Verdict::Accepted);
        receipt
    }
    fn retired<E: Engine>(mut e: E) -> [Acknowledgement; 2] {
        e.open("/").unwrap();
        let first = present(&mut e);
        assert_eq!(e.resize(viewport(200., 17.)), Verdict::Accepted);
        [first, present(&mut e)]
    }
    let old_dynamic = retired(interim(&bytes, 1, v));
    let old_core = retired(core(&plan, 1, v));
    let (mut i, mut c) = (interim(&bytes, 1, v), core(&plan, 1, v));
    i.open("/").unwrap();
    c.open("/").unwrap();
    let (new_dynamic, new_core) = (present(&mut i), present(&mut c));
    assert!(old_dynamic[0].generation > 1);
    assert!(new_dynamic.generation > old_dynamic[1].generation);
    assert!(old_core[0].generation > 1);
    assert!(new_core.generation > old_core[1].generation);
    assert_eq!(i.acknowledge(old_dynamic[0]), Verdict::StaleGeneration);
    assert_eq!(i.acknowledge(old_dynamic[1]), Verdict::StaleGeneration);
    assert_eq!(c.acknowledge(old_core[0]), Verdict::StaleGeneration);
    assert_eq!(c.acknowledge(old_core[1]), Verdict::StaleGeneration);
}
