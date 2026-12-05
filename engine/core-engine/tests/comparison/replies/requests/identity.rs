//! Turns that keep nodes and make others again, drawn (LLP 1190 C10).
//!
//! Each drawn plan shows lists, arms, a window or a stack of visits whose contents a
//! typed mode selects, so one turn drops, moves, empties, refills and switches whatever
//! two modes differ by, and a navigation in the same turn pushes a visit or drops one or
//! two. Both engines must keep the same nodes and make the same nodes again at every
//! turn, which the canonical form of identity judges (`scene::Identities`): the family
//! compares every row and every frame of both scenes under it, a frame by the classes of
//! the host comparison, and no generation as a number. Each plan
//! is drawn twice: as written, where the core turns the rows of a plan whose one region
//! is a keyed list one at a time, and inside a list of one row with no node of its own,
//! where the core reconciles the forest whole.
//!
//! Each engine alone is held to the laws of a handle at every revision its host applies
//! or refuses (`scene::Laws`), to keeping and making the same nodes whether its host
//! acknowledges each revision as it comes, late, or refuses it and presents the whole
//! scene sent in its place, and to giving the same calls the same handles again
//! (`each_alone`).
use super::*;
use contract_difftest::rng::Rng;

const MODES: [&str; 4] = ["a", "b", "c", "d"];
/// The mode in which every list and arm is empty.
const EMPTY: &str = "z";
const KEYS: [&str; 5] = ["p", "q", "r", "s", "t"];
const INNER: [&str; 3] = ["1", "2", "3"];
const ON: [&str; 1] = ["on"];
/// A window's keys, which no drawn order shows in key order.
const WINDOWED: [&str; 10] = ["e", "b", "h", "a", "g", "c", "f", "d", "j", "i"];
#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    /// One keyed list of texts.
    Rows,
    /// Two keyed lists with a text between them.
    Beside,
    /// Keyed rows, each a box holding a text and an arm.
    Arms,
    /// Keyed rows, each a box holding nothing but a keyed list.
    Nested,
    /// Keyed rows, each a box holding an arm and a keyed list.
    NestedArm,
    /// Keyed rows, each a box holding an arm that holds a keyed list.
    ArmNested,
    /// Keyed rows whose arm and nested list stand in the row itself, with no box.
    Direct,
    /// An arm, a keyed list and an arm of three nodes, side by side.
    Plain,
    /// A windowed list, the plan's one region.
    Window,
    /// A windowed list whose rows hold an arm.
    WindowRows,
    /// A windowed list inside an arm, before a keyed list.
    WindowArm,
    /// A stack of visits, each holding an arm and a keyed list.
    Visits,
    /// An arm before a stack of visits, each holding a keyed list.
    VisitsPlain,
}

const SHAPES: [Shape; 13] = [
    Shape::Rows,
    Shape::Beside,
    Shape::Arms,
    Shape::Nested,
    Shape::NestedArm,
    Shape::ArmNested,
    Shape::Direct,
    Shape::Plain,
    Shape::Window,
    Shape::WindowRows,
    Shape::WindowArm,
    Shape::Visits,
    Shape::VisitsPlain,
];

impl Shape {
    fn routed(self) -> bool {
        matches!(self, Shape::Visits | Shape::VisitsPlain)
    }
    fn windowed(self) -> bool {
        matches!(self, Shape::Window | Shape::WindowRows | Shape::WindowArm)
    }
    /// The construct the core refuses the plan for. It hosts a windowed list that is the
    /// plan's one region, outside every arm and list, whose rows hold no region: the
    /// other windows are drawn so that their refusal is by name.
    fn refused(self, whole: bool) -> Option<&'static str> {
        match self {
            Shape::WindowRows if !whole => Some("list.row-regions"),
            Shape::WindowArm | Shape::WindowRows => Some("list.window-template"),
            Shape::Window if whole => Some("list.window-template"),
            _ => None,
        }
    }
}

/// The keys each mode shows, drawn for each list or arm a plan declares.
struct Tables {
    rng: Rng,
}

impl Tables {
    fn drawn(seed: u64) -> Self {
        Self {
            rng: Rng::new(seed),
        }
    }

    /// The expression that is, in each mode, some of `from` in an order of its own, and
    /// in the empty mode nothing.
    fn keys(&mut self, from: &[&'static str]) -> String {
        let lists: Vec<String> = (0..MODES.len())
            .map(|_| {
                let mut keys = from.to_vec();
                for i in (1..keys.len()).rev() {
                    keys.swap(i, self.rng.range(0, i));
                }
                keys.truncate(self.rng.range(0, keys.len()));
                literal(&keys)
            })
            .collect();
        let mut s = String::new();
        for (mode, list) in MODES.iter().zip(&lists) {
            write!(s, "(mode == \"{mode}\" ? {list} : ").unwrap();
        }
        s.push_str("[]");
        s.push_str(&")".repeat(lists.len()));
        s
    }
}

fn literal(keys: &[&str]) -> String {
    let quoted: Vec<_> = keys.iter().map(|k| format!("\"{k}\"")).collect();
    format!("[{}]", quoted.join(","))
}

const PORT: &str = "list listStyle=\"none\" virtualized=true estimated-item-height=32 height=96 width=120 testId=\"port\"";

/// The shape's nodes, at no indentation.
fn body(shape: Shape, t: &mut Tables) -> String {
    let on = |t: &mut Tables| format!("{}.includes(\"on\")", t.keys(&ON));
    match shape {
        Shape::Rows => format!("for k in {} key=k\n  text k\n", t.keys(&KEYS)),
        Shape::Beside => format!(
            "for k in {} key=k\n  text k\ntext \"between\"\nfor k in {} key=k\n  text k\n",
            t.keys(&KEYS),
            t.keys(&KEYS)
        ),
        Shape::Arms => format!(
            "for k in {} key=k\n  column\n    text k\n    if {}.includes(k)\n      text \"on\"\n",
            t.keys(&KEYS),
            t.keys(&KEYS)
        ),
        Shape::Nested => format!(
            "for k in {} key=k\n  column\n    for j in {} key=j\n      text j\n",
            t.keys(&KEYS),
            t.keys(&INNER)
        ),
        Shape::NestedArm => format!(
            "for k in {} key=k\n  column\n    if {}.includes(k)\n      text \"on\"\n    for j in {} key=j\n      text j\n",
            t.keys(&KEYS),
            t.keys(&KEYS),
            t.keys(&INNER)
        ),
        Shape::ArmNested => format!(
            "for k in {} key=k\n  column\n    text k\n    if {}.includes(k)\n      for j in {} key=j\n        text j\n",
            t.keys(&KEYS),
            t.keys(&KEYS),
            t.keys(&INNER)
        ),
        Shape::Direct => format!(
            "for k in {} key=k\n  if {}.includes(k)\n    text k\n  for j in {} key=j\n    text j\nfor k in {} key=k\n  text k\n",
            t.keys(&KEYS),
            t.keys(&KEYS),
            t.keys(&INNER),
            t.keys(&KEYS)
        ),
        Shape::Plain => format!(
            "if {}\n  text \"plain\"\nfor k in {} key=k\n  text k\nif {}\n  column\n    text \"x\"\n    text \"y\"\n",
            on(t),
            t.keys(&KEYS),
            on(t)
        ),
        Shape::Window => format!(
            "{PORT}\n  for k in {} key=k\n    view height=24\n      view height=8\n",
            t.keys(&WINDOWED)
        ),
        Shape::WindowRows => format!(
            "{PORT}\n  for k in {} key=k\n    view height=24\n      view height=8\n      if {}.includes(k)\n        view height=4\n",
            t.keys(&WINDOWED),
            t.keys(&WINDOWED)
        ),
        Shape::WindowArm => format!(
            "if {}\n  {PORT}\n    for k in {} key=k\n      view height=24\n        view height=8\ntext \"after\"\nfor k in {} key=k\n  text k\n",
            on(t),
            t.keys(&WINDOWED),
            t.keys(&KEYS)
        ),
        Shape::Visits => format!(
            "for visit in stack(nav) key=visit.id\n  column\n    text visit.name\n    if {}\n      text \"flag\"\n    for k in {} key=k\n      text k\n",
            on(t),
            t.keys(&KEYS)
        ),
        Shape::VisitsPlain => format!(
            "if {}\n  text \"plain\"\nfor visit in stack(nav) key=visit.id\n  column\n    text visit.name\n    for k in {} key=k\n      text k\n",
            on(t),
            t.keys(&KEYS)
        ),
    }
}

/// The plan: the shape's nodes under the inputs that drive it. `whole` puts them inside a
/// list of one row.
fn source(shape: Shape, t: &mut Tables, whole: bool) -> String {
    let mut s = String::new();
    if shape.routed() {
        s.push_str("routes nav\n  home \"/\"\n  detail \"/detail\"\n");
    }
    s.push_str("component App\n  state mode = \"a\"\n");
    let mut inputs = vec![("set", "")];
    if shape.routed() {
        inputs.extend([
            ("push", "push(nav, \"/detail\")"),
            ("back", "back(nav)"),
            ("home", "back(back(nav))"),
        ]);
    }
    for (name, nav) in &inputs {
        writeln!(s, "  action {name}(v: string)\n    mode = v").unwrap();
        if !nav.is_empty() {
            writeln!(s, "    nav = {nav}").unwrap();
        }
    }
    s.push_str("  view\n    column\n");
    for (name, _) in &inputs {
        writeln!(s, "      text \"{name}\" input={name} testId=\"{name}\"").unwrap();
    }
    let body = body(shape, t);
    let pad = if whole {
        s.push_str("      for tab in [\"t\"] key=tab\n");
        8
    } else {
        6
    };
    for line in body.lines() {
        writeln!(s, "{}{line}", " ".repeat(pad)).unwrap();
    }
    s
}

#[derive(Clone, Debug)]
enum Turn {
    Type(&'static str, &'static str),
    Scroll(ScrollMotion),
}

/// What a schedule knows as it is drawn: the mode shown, and how many visits stand.
struct Drawing {
    shape: Shape,
    mode: &'static str,
    visits: usize,
    turns: Vec<Turn>,
}

impl Drawing {
    fn new(shape: Shape) -> Self {
        Self {
            shape,
            mode: MODES[0],
            visits: 1,
            turns: Vec::new(),
        }
    }

    /// One turn that shows `mode`. A routed plan's turn also pushes a visit or drops one
    /// or two, as `input` says or as is drawn.
    fn show(&mut self, rng: &mut Rng, mode: &'static str, input: Option<&'static str>) {
        let input = input.unwrap_or_else(|| {
            if !self.shape.routed() {
                return "set";
            }
            let mut inputs = vec!["set"];
            if self.visits < 4 {
                inputs.extend(["push", "push"]);
            }
            if self.visits > 1 {
                inputs.extend(["back", "back"]);
            }
            if self.visits > 2 {
                inputs.extend(["home", "home"]);
            }
            *rng.pick(&inputs)
        });
        match input {
            "push" => self.visits += 1,
            "back" => self.visits -= 1,
            "home" => self.visits -= 2,
            _ => {}
        }
        self.mode = mode;
        self.turns.push(Turn::Type(input, mode));
    }

    /// A round: one mode; then another mode, or a window's travel one time in three;
    /// then, one round in three, every list emptied and the mode before it shown again,
    /// which refills each list with the keys it held.
    fn round(&mut self, rng: &mut Rng) {
        let other = |rng: &mut Rng, mode: &str| {
            let others: Vec<_> = MODES.into_iter().filter(|m| *m != mode).collect();
            *rng.pick(&others)
        };
        let first = other(rng, self.mode);
        self.show(rng, first, None);
        if self.shape.windowed() && rng.chance(1, 3) {
            let motion = *rng.pick(&[
                ScrollMotion::End,
                ScrollMotion::Start,
                ScrollMotion::By(56.),
                ScrollMotion::By(-56.),
            ]);
            self.turns.push(Turn::Scroll(motion));
        } else {
            let second = other(rng, self.mode);
            self.show(rng, second, None);
        }
        if rng.chance(1, 3) {
            let held = self.mode;
            self.show(rng, EMPTY, Some("set"));
            self.show(rng, held, Some("set"));
        }
    }
}

/// How a host takes the revisions of a schedule.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Takes {
    /// Each as it comes, acknowledged at once.
    Prompt,
    /// Every second one acknowledged only after the turn that follows it, whose own
    /// revision the host is given only then.
    Late,
    /// Each refused, and the whole scene sent in its place presented.
    Refused,
}

/// What a receipt holds of its revisions, as a failure: one presented that did not apply,
/// and one its host refused or could not apply that gave a copy of the host's scene none,
/// which is where a law of a handle broken in it is read.
fn unsound(receipt: &Receipt) -> Option<String> {
    match (&receipt.revision, &receipt.unpresented) {
        (Ok(None | Some(Verdict::Accepted)), None) => None,
        (Ok(None | Some(Verdict::Accepted)), Some(held)) => {
            let why = held.scene.as_ref().err()?;
            Some(format!("its unpresented revision: {why}"))
        }
        (refused, _) => Some(format!("its revision {refused:?}")),
    }
}

/// One turn. A scroll that is refused, or whose revision its host does not take whole, is
/// a failure of the schedule and never an agreement: both engines must queue and accept
/// it, as a typed input's helper requires (`step`).
fn turn<E: Engine + Deadlines>(host: &mut Carrier<E>, turn: &Turn) -> Result<Receipt, String> {
    let receipt = match turn {
        Turn::Type(input, text) => host.receipt(&Input::Type(input, text)),
        Turn::Scroll(motion) => {
            let port = host.host.engine.sync(Question::Find {
                test_id: "port".into(),
            });
            let sent = match port {
                Ok(Answered::Node(Some(node))) => Ok(host.host.send(Event::Scroll {
                    node,
                    motion: *motion,
                    position: None,
                })),
                other => Err(format!("port: {other:?}")),
            };
            host.observe(Outcome::Press(sent))
        }
    };
    if receipt.outcome != Outcome::Press(Ok((Verdict::Queued, Verdict::Accepted))) {
        return Err(format!("{turn:?} was not run: {:?}", receipt.outcome));
    }
    match unsound(&receipt) {
        None => Ok(receipt),
        Some(why) => Err(format!("{turn:?}: {why}")),
    }
}

/// One engine alone through `turns` under one way of taking its revisions: the handles
/// its host holds after each turn whose scene the host was given, as the engine numbers
/// them. `Err` where a turn did not run or any receipt of the way is unsound: the one a
/// turn gives, and each one the way's own steps give, a refusal, a hold and a late
/// acknowledgement among them, since each takes a revision where one waits.
fn alone<E: Engine + Deadlines>(
    mut host: Carrier<E>,
    turns: &[Turn],
    takes: Takes,
) -> Result<Vec<Vec<scene::Handle>>, String> {
    let pass = |host: &mut Carrier<E>, input: Input| match unsound(&host.receipt(&input)) {
        None => Ok(()),
        Some(why) => Err(format!("{input:?}: {why}")),
    };
    let before = |host: &mut Carrier<E>| match takes {
        Takes::Prompt | Takes::Late => Ok(()),
        Takes::Refused => pass(host, Input::RefuseNext),
    };
    before(&mut host)?;
    pass(&mut host, Input::Open("/"))?;
    let held = |host: &Carrier<E>| scene::handles(&host.host.scene);
    let mut shown = vec![held(&host)];
    for (n, input) in turns.iter().enumerate() {
        // A late host holds every second revision through the turn after it.
        if takes == Takes::Late && n % 2 == 0 {
            pass(&mut host, Input::HoldNext)?;
        }
        before(&mut host)?;
        turn(&mut host, input)?;
        if takes == Takes::Late && n % 2 == 1 && host.unacknowledged.is_some() {
            pass(&mut host, Input::Acknowledge)?;
            pass(&mut host, Input::Observe)?;
        }
        shown.push(held(&host));
    }
    Ok(shown)
}

/// Both engines through `turns`: the first turn after which their scenes differ, with
/// the first rows that do. `Err` where the core refuses the plan.
fn first_difference(
    plan: &Plan,
    turns: &[Turn],
    seed: scene::Seed,
) -> Result<(Option<String>, bool), String> {
    moved_or_not(plan, turns, seed, false)
}

/// `first_difference`, the core's host reading the first frame of each scene eight
/// points lower where `moved`: a difference of geometry alone.
fn moved_or_not(
    plan: &Plan,
    turns: &[Turn],
    seed: scene::Seed,
    moved: bool,
) -> Result<(Option<String>, bool), String> {
    let (mut a, b) = hosts(plan, false)?;
    a.identities.seed = seed;
    let mut core = Carrier::new(a, Calls::take_calls);
    let mut current = Carrier::new(b, |_| Vec::new());
    let differ = |a: &Receipt, b: &Receipt| {
        let (a, b) = (&a.scene, &b.scene);
        let mut lower = scene::Scene {
            count: a.scene.count,
            geometry: a.scene.geometry.clone(),
            properties: a.scene.properties.clone(),
        };
        if let Some((_, y)) = (lower.geometry.iter_mut()).find(|((_, f), _)| moved && f == "y") {
            *y = (y.as_f64().unwrap() + 8.).into();
        }
        // Every row and every frame, by the classes of the host comparison: a frame
        // within the unit agrees, one past it by a unit for each text stacked above it
        // agrees where those texts are found, and any other differs.
        let found = classify::Difference::scene(&lower, &b.scene);
        let past = |(kind, _): &&(&str, String)| *kind == "other";
        let mut rows: Vec<String> = (found.every.iter().filter(past))
            .map(|(_, detail)| detail.clone())
            .collect();
        if found.summed.is_some() {
            rows.extend(summed::explain(&lower, &b.scene).err());
        }
        if a.published != b.published {
            rows.push(format!("published {} against {}", a.published, b.published));
        }
        (!rows.is_empty()).then(|| rows[..rows.len().min(3)].join("; "))
    };
    let a = step(&mut core, Input::Open("/"));
    let b = step(&mut current, Input::Open("/"));
    let mut first = differ(&a, &b).map(|rows| format!("open: {rows}"));
    for (n, input) in turns.iter().enumerate() {
        if first.is_some() {
            break;
        }
        let (a, b) = (turn(&mut core, input), turn(&mut current, input));
        first = match (a, b) {
            (Ok(a), Ok(b)) => differ(&a, &b),
            (a, b) => Some(format!(
                "core {:?}, current {:?}",
                a.err().unwrap_or_default(),
                b.err().unwrap_or_default()
            )),
        }
        .map(|rows| format!("turn {n} {input:?} after {:?}: {rows}", &turns[..n]));
    }
    Ok((first, core.host.identities.acted > 0))
}

/// Each engine alone through `turns` under each way of taking its revisions. Two things
/// are held of it (LLP 1190 C10), and every way that breaks one is a line:
///
/// - the same calls give the same handles: the turns run again, taken the same way, with
///   each lookup where it stood, leave the host the pairs the first run left it, as the
///   engine numbers them, at every publication (`engine way replayed:`). The second
///   run's host reads `breaks`.
/// - the same nodes are kept and made however the host takes its revisions: the handles
///   by first appearance, each beside the handle that held its id before it, are those
///   of taking each as it comes (`engine way:`). Which unused number a new node takes
///   may differ with the way, and is not held.
///
/// A way in which a turn did not run or a receipt is unsound is a line of its own
/// (`engine way did not run:`), and never an agreement.
fn each_alone(plan: &Plan, turns: &[Turn], breaks: Option<scene::Break>) -> Vec<String> {
    let mut apart = Vec::new();
    let core = |breaks: Option<scene::Break>| {
        let (mut core, _) = hosts(plan, false).unwrap();
        core.breaks = breaks.map(|seed| (seed, false));
        Carrier::new(core, Calls::take_calls)
    };
    let current = |breaks: Option<scene::Break>| {
        let mut current = reference_host(plan).unwrap();
        current.breaks = breaks.map(|seed| (seed, false));
        Carrier::new(current, |_| Vec::new())
    };
    ways("core", &core, turns, breaks, &mut apart);
    ways("current", &current, turns, breaks, &mut apart);
    apart
}

/// `each_alone`'s lines for one engine.
fn ways<E: Engine + Deadlines>(
    engine: &str,
    make: &dyn Fn(Option<scene::Break>) -> Carrier<E>,
    turns: &[Turn],
    breaks: Option<scene::Break>,
    apart: &mut Vec<String>,
) {
    let mut prompt = None;
    for takes in [Takes::Prompt, Takes::Late, Takes::Refused] {
        // The run that reads `breaks` first: one that does not run needs no other.
        let ran = alone(make(breaks), turns, takes).and_then(|again| {
            let first = alone(make(None), turns, takes)?;
            let prompt = match &prompt {
                Some(prompt) => prompt,
                None if takes == Takes::Prompt => prompt.insert(first.clone()),
                None => prompt.insert(alone(make(None), turns, Takes::Prompt)?),
            };
            Ok((first, again, scene::ordinals(prompt)))
        });
        match ran {
            Ok((first, again, prompt)) => {
                if first != again {
                    apart.push(format!(
                        "{engine} {takes:?} replayed: {again:?}, at first {first:?}"
                    ));
                }
                let first = scene::ordinals(&first);
                if first != prompt {
                    apart.push(format!(
                        "{engine} {takes:?}: {first:?}, as it comes {prompt:?}"
                    ));
                }
            }
            Err(why) => apart.push(format!("{engine} {takes:?} did not run: {why}")),
        }
    }
}

fn compiled(source: &str) -> Plan {
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{e}\n{source}"));
    Plan::decode(&plan.encode()).unwrap()
}

/// The plans drawn of each shape, in each of the two ways, and the schedules of each.
const DRAWS: u64 = 6;
const SCHEDULES: u64 = 6;
const ROUNDS: usize = 4;

/// What the family found under one seed.
#[derive(Default)]
struct Found {
    plans: usize,
    schedules: usize,
    /// The schedules in which the seed acted.
    acted: usize,
    differing: usize,
    refused: usize,
    /// A schedule that differs with no seed, one a seed acted in that agrees, a plan
    /// refused or admitted against its shape, and an engine that publishes other handles
    /// to a host that takes its revisions another way.
    failures: Vec<String>,
}

/// Every drawn plan's schedules, the core's host reading its scene under `seed`.
fn family(seed: scene::Seed) -> Found {
    family_under(seed, None)
}

/// `family`, each engine alone reading `breaks` in the runs that are held to the first.
fn family_under(seed: scene::Seed, breaks: Option<scene::Break>) -> Found {
    let mut found = Found::default();
    for shape in SHAPES {
        for whole in [false, true] {
            let mut tally = [0; 3];
            let mut why = None;
            for draw in 0..DRAWS {
                let drawn = 0x5eed_0000 + draw * 64 + shape as u64;
                let source = source(shape, &mut Tables::drawn(drawn), whole);
                let plan = compiled(&source);
                let expected = shape.refused(whole);
                let mut refused = None;
                for schedule in 0..SCHEDULES {
                    let mut rng = Rng::new(drawn * 131 + schedule);
                    let mut drawing = Drawing::new(shape);
                    for _ in 0..ROUNDS {
                        drawing.round(&mut rng);
                    }
                    let (first, acted) = match first_difference(&plan, &drawing.turns, seed) {
                        Ok(read) => read,
                        Err(refusal) => {
                            refused = Some(refusal);
                            break;
                        }
                    };
                    found.schedules += 1;
                    tally[1] += 1;
                    found.acted += usize::from(acted);
                    found.differing += usize::from(first.is_some());
                    tally[2] += usize::from(first.is_some());
                    // With no seed no schedule differs; with one, each it acts in.
                    if first.is_some() != acted {
                        found.failures.push(format!(
                            "{shape:?} whole {whole} draw {draw} schedule {schedule}: {seed:?} acted {acted}, {first:?}\n{source}"
                        ));
                    }
                    if seed == scene::Seed::None {
                        let apart = each_alone(&plan, &drawing.turns, breaks);
                        found.failures.extend(apart.into_iter().map(|apart| {
                            format!("{shape:?} whole {whole} draw {draw} schedule {schedule}: {apart}\n{source}")
                        }));
                    }
                }
                let named =
                    (refused.as_ref().zip(expected)).is_some_and(|(why, key)| why.contains(key));
                if refused.is_some() != expected.is_some() || (refused.is_some() && !named) {
                    found.failures.push(format!(
                        "{shape:?} whole {whole} draw {draw}: refused {refused:?}, expected {expected:?}\n{source}"
                    ));
                }
                match refused {
                    Some(refusal) => {
                        found.refused += 1;
                        why = Some(refusal);
                    }
                    None => {
                        found.plans += 1;
                        tally[0] += 1;
                    }
                }
            }
            if seed == scene::Seed::None {
                println!(
                    "{shape:?} whole {whole}: {} plans, {} schedules, {} differ; refused {}",
                    tally[0],
                    tally[1],
                    tally[2],
                    why.unwrap_or_default()
                );
            }
        }
    }
    found
}

fn on_a_deep_stack<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    (std::thread::Builder::new().stack_size(16 << 20))
        .spawn(run)
        .unwrap()
        .join()
        .unwrap()
}

/// The two engines keep and make again the same nodes on every drawn schedule, and each
/// alone publishes the same handles however its host takes its revisions.
#[test]
fn drawn_turns_keep_and_remake_the_same_nodes() {
    let found = on_a_deep_stack(|| family(scene::Seed::None));
    println!(
        "identity: {} plans, {} schedules, {} differ; {} plans refused",
        found.plans, found.schedules, found.differing, found.refused
    );
    assert_eq!(
        [found.plans, found.schedules, found.refused],
        [COUNTS[0], COUNTS[1], COUNTS[2]]
    );
    assert!(found.failures.is_empty(), "{}", found.failures.join("\n\n"));
}

/// The plans the core admits, their schedules, and the plans it refuses by name.
const COUNTS: [usize; 3] = [126, 756, 30];

/// Each seed of identity is refused on every drawn schedule it acts in, and acts in
/// most: a node the core keeps read as made again, a node it makes read as the node it
/// removed in that turn, a kept node read at the next generation, and a node it makes
/// read as a handle retired earlier.
#[test]
fn each_seed_of_identity_is_refused_wherever_it_acts() {
    use scene::Seed;
    for seed in [
        Seed::Remade,
        Seed::Kept,
        Seed::Renumbered,
        Seed::Republished,
        Seed::Reused,
    ] {
        let found = on_a_deep_stack(move || family(seed));
        println!(
            "{seed:?}: acted in {} of {} schedules, {} differ",
            found.acted, found.schedules, found.differing
        );
        assert!(found.acted * 2 > found.schedules, "{seed:?} acted in few");
        assert!(found.failures.is_empty(), "{}", found.failures.join("\n\n"));
    }
}

/// A text that shows the mode, mounted while the mode is not `empty`: removed, mounted
/// again above generation 1, and then changed where it stands to a text of another
/// height.
const SHOWN: &str = r#"component App
  state mode = "a"
  action set(v: string)
    mode = v
  view
    column
      text "set" input=set testId="set"
      if mode != "empty"
        text mode
"#;

/// Each law of a handle refuses its seed, on each engine alone: a defect made in one
/// revision the engine gives its host is refused at that revision, by the law it breaks,
/// before the host's scene reads it. Without a seed every revision of the schedule
/// applies on both engines.
#[test]
fn each_law_of_a_handle_refuses_its_seed() {
    use scene::Break;
    let plan = compiled(SHOWN);
    const TALLER: &str = "a text long enough to stand on a second line";
    let modes = ["empty", "a", TALLER, "empty", TALLER];
    let turns = modes.map(|mode| Turn::Type("set", mode));
    let seeds = [
        (None, ""),
        (Some(Break::Zero), "is published at generation zero"),
        (Some(Break::Renumbered), "and is not removed"),
        (Some(Break::WentBack), "goes back from generation 2 to 1"),
        (
            Some(Break::Republished),
            "was retired and is published again",
        ),
        (
            Some(Break::Returned),
            "returns at generation 1, not above the 2 it held",
        ),
    ];
    for (seed, law) in seeds {
        let (mut core, mut current) = hosts(&plan, false).unwrap();
        (core.breaks, current.breaks) = (seed.map(|s| (s, false)), seed.map(|s| (s, false)));
        let refusal = |host: &mut dyn FnMut(&Input) -> Receipt| {
            let inputs = std::iter::once(Input::Open("/"))
                .chain(modes.iter().map(|mode| Input::Type("set", mode)));
            inputs
                .map(|input| host(&input).revision)
                .find_map(Result::err)
        };
        let mut core = Carrier::new(core, Calls::take_calls);
        let mut current = Carrier::new(current, |_| Vec::new());
        let refused = [
            ("core", refusal(&mut |input| core.receipt(input))),
            ("current", refusal(&mut |input| current.receipt(input))),
        ];
        for (engine, refused) in refused {
            match seed {
                None => assert_eq!(refused, None, "{engine} breaks a law unseeded"),
                Some(seed) => {
                    let refused = refused.unwrap_or_else(|| panic!("{engine}: {seed:?} applies"));
                    assert!(
                        refused.starts_with("handle law: ") && refused.contains(law),
                        "{engine} {seed:?}: {refused}"
                    );
                    println!("{seed:?}\t{engine}\t{refused}");
                }
            }
        }
    }
    // An engine gives the same calls the same handles, and keeps and makes the same
    // nodes however its host takes its revisions. A node stated at another generation
    // from a refused revision on leaves every revision applying and the same nodes kept,
    // and is refused as the same calls' other handles; a scene sent in place of a
    // refused revision that states a kept node anew is refused there.
    let turns = turns.to_vec();
    assert_eq!(each_alone(&plan, &turns, None), Vec::<String>::new());
    let scheduled = each_alone(&plan, &turns, Some(Break::Scheduled));
    let replaced = each_alone(&plan, &turns, Some(Break::Replaced));
    for engine in ["core", "current"] {
        let line = |apart: &[String], way: &str| {
            let start = format!("{engine} Refused{way}");
            apart.iter().find(|line| line.starts_with(&start)).cloned()
        };
        let apart =
            line(&scheduled, " replayed: ").unwrap_or_else(|| panic!("{engine}: {scheduled:?}"));
        println!("Scheduled\t{apart}");
        let sent = "the scene sent in place of a refused revision holds other handles";
        let refused = line(&replaced, " did not run: ").unwrap_or_default();
        assert!(refused.contains(sent), "{engine}: {replaced:?}");
        println!("Replaced\t{refused}");
    }
    assert_eq!(scheduled.len(), 2, "every revision applies: {scheduled:?}");
}

/// Across ways of taking revisions the handles are read by first appearance, each beside
/// the handle that held its id before it. Node 7 removed and a node mounted under id 7
/// one way and under id 8 another read apart, as they do to a caller that kept the bare
/// id 7 and reaches the new node one way alone. Two ids no handle held read alike,
/// whichever numbers they are: which unused number a new node takes is not held.
#[test]
fn an_id_taken_again_one_way_alone_reads_apart_and_two_unused_ids_alike() {
    let run = |made: scene::Handle| vec![vec![(7, 1)], vec![], vec![made]];
    assert_ne!(scene::ordinals(&run((7, 2))), scene::ordinals(&run((8, 2))));
    assert_eq!(
        scene::ordinals(&run((4, 2))),
        scene::ordinals(&run((65537, 2)))
    );
}

/// Every receipt of a way is held to the laws. A retired handle published again reaches
/// a late host in the revision it takes with its acknowledgement, and a refusing host in
/// a revision it refuses, whose replacement applies: each way fails by that law, as
/// taking each revision as it comes does.
#[test]
fn a_retired_handle_published_again_fails_every_way() {
    let plan = compiled(SHOWN);
    let turns = ["empty", "a"].map(|mode| Turn::Type("set", mode));
    let apart = each_alone(&plan, &turns, Some(scene::Break::Republished));
    for engine in ["core", "current"] {
        for takes in [Takes::Prompt, Takes::Late, Takes::Refused] {
            let start = format!("{engine} {takes:?} did not run: ");
            let law = "was retired and is published again";
            let failed = |line: &&String| line.starts_with(&start) && line.contains(law);
            assert!(apart.iter().any(|line| failed(&line)), "{start}{apart:?}");
        }
    }
    assert_eq!(apart.len(), 6, "{apart:?}");
}

/// Seeded at generation zero the family fails on every schedule, on each engine, under
/// every way: the zero is in the first revision, which a refusing host refuses and whose
/// replacement applies.
#[test]
fn a_generation_of_zero_fails_the_family_under_every_way() {
    let zero = Some(scene::Break::Zero);
    let found = on_a_deep_stack(move || family_under(scene::Seed::None, zero));
    assert_eq!(found.schedules, COUNTS[1]);
    for engine in ["core", "current"] {
        for takes in [Takes::Prompt, Takes::Late, Takes::Refused] {
            let way = format!(": {engine} {takes:?} did not run: ");
            let law = "is published at generation zero";
            let failed = |line: &&String| line.contains(&way) && line.contains(law);
            let failed = found.failures.iter().filter(failed).count();
            println!(
                "{engine} {takes:?}: {failed} of {} schedules fail",
                found.schedules
            );
            assert_eq!(failed, found.schedules, "{engine} {takes:?}");
        }
    }
    assert_eq!(found.failures.len(), 6 * found.schedules);
}

/// A revision its host refuses is held to the laws of a handle as one it applies is: a
/// node published at generation zero in a refused revision alone is refused there, on
/// each engine.
#[test]
fn a_refused_revision_is_held_to_the_laws_of_a_handle() {
    let plan = compiled(SHOWN);
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    let zero = Some((scene::Break::Zero, false));
    (core.breaks, current.breaks) = (zero, zero);
    let mut core = Carrier::new(core, Calls::take_calls);
    let mut current = Carrier::new(current, |_| Vec::new());
    let unpresented = |host: &mut dyn FnMut(&Input) -> Receipt| {
        host(&Input::RefuseNext);
        let receipt = host(&Input::Open("/"));
        let held = receipt.unpresented.expect("a refused revision");
        (held.scene.err(), receipt.revision)
    };
    for (engine, (law, sent)) in [
        ("core", unpresented(&mut |input| core.receipt(input))),
        ("current", unpresented(&mut |input| current.receipt(input))),
    ] {
        assert_eq!(
            law.as_deref(),
            Some("handle law: node 1 is published at generation zero"),
            "{engine}"
        );
        // The scene sent in its place is the engine's own, and applies.
        assert_eq!(sent, Ok(Some(Verdict::Accepted)), "{engine}");
    }
}

/// A row that keeps its handle, its parent and its text and stands at another height is
/// a difference of the family: every frame is compared, as every row is.
#[test]
fn a_moved_row_with_a_wrong_frame_is_refused() {
    let shape = Shape::Rows;
    let plan = compiled(&source(shape, &mut Tables::drawn(0x5eed_0000), false));
    let mut drawing = Drawing::new(shape);
    drawing.round(&mut Rng::new(1));
    let read = |moved| moved_or_not(&plan, &drawing.turns, scene::Seed::None, moved).unwrap();
    assert_eq!(read(false).0, None);
    let moved = read(true).0.expect("a frame eight points lower differs");
    println!("moved: {moved}");
    assert!(moved.contains(" y: core "), "{moved}");
}
