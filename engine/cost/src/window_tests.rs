use super::*;
use std::collections::BTreeSet;

#[path = "window_state_tests.rs"]
mod state;

const ROW: usize = 32;
const START: usize = 3;
const WINDOW: usize = 9;
const PHASES: [&str; 5] = ["input", "publication", "empty", "acknowledgement", "work"];
const WORK: usize = 4;
// Two polls of three calls. Nearly all of the bracket's reading is its own
// counter calls, and that cost moves with the machine and its load: on one
// arm64 Mac in one day the total read 18,026 and 20,167 for the same code.
// The ceiling is therefore two empty brackets, the cheapest of nine read in
// this run, plus an allowance for the polls and for work the system charges
// to a longer bracket.
const WORK_POLLS: u64 = 2;
const WORK_ALLOWANCE: u64 = 3_000;
const EDGE_SIZE: usize = 10;
const SIZES: [usize; 4] = [12, 100, 1000, 10000];
const MOVES: [usize; 4] = [1, 2, 4, 8];
const FLAT: f64 = 1.25;
type Costs = [Cost; PHASES.len()];

#[derive(Clone, Copy, PartialEq)]
enum Seed {
    None,
    PrefixLookup,
    FinalWorkPoll,
    EnteredPairs,
    UnchangedArray,
}

#[derive(Clone, Copy, Default)]
struct ExtraWork<'a> {
    prefix: &'a [Value],
    final_poll: &'a [Value],
    entered: &'a [Value],
    unchanged_array: Option<&'a exact_plan::Value>,
}

#[derive(Clone, Copy)]
enum Position {
    First,
    Middle,
    Last,
}

impl Position {
    const ALL: [Self; 3] = [Self::First, Self::Middle, Self::Last];

    fn name(self) -> &'static str {
        match self {
            Self::First => "first",
            Self::Middle => "middle",
            Self::Last => "last",
        }
    }

    fn start(self, n: usize) -> usize {
        let last = n - WINDOW - 1 + START;
        match self {
            Self::First => START,
            Self::Middle => (START + last) / 2,
            Self::Last => last,
        }
    }
}

#[derive(Clone, Copy)]
enum Counter {
    Off,
    Time,
    Instructions,
}

impl Counter {
    fn for_host() -> Self {
        if std::env::consts::OS == "macos" {
            Self::Instructions
        } else {
            Self::Time
        }
    }

    fn bracket<T>(self, step: impl FnOnce() -> T) -> (T, Cost) {
        match self {
            Self::Instructions => measured(step),
            Self::Time => {
                let start = Instant::now();
                let result = step();
                (
                    result,
                    Cost {
                        ns: start.elapsed().as_nanos() as u64,
                        instructions: 0,
                    },
                )
            }
            Self::Off => (step(), Cost::default()),
        }
    }

    fn count(self, cost: &Cost) -> u64 {
        match self {
            Self::Instructions => cost.instructions,
            Self::Time => cost.ns,
            Self::Off => unreachable!("a law needs a counter"),
        }
    }
}

fn reported(s: &Snapshot, node: Node, row: usize) -> Event {
    let value = (row * ROW).to_string().into_bytes();
    let record = exact_scene::Observation {
        session: s.header.session,
        revision: s.header.revision,
        generation: s.header.generation,
        node,
        node_generation: s.item(node).unwrap().node.generation,
        interaction: 0,
        kind: exact_scene::Observed::Scroll as u32,
        phase: exact_scene::Phase::Changed as u32,
        value_offset: 0,
        value_count: value.len() as u32,
    };
    Event::Observed { record, value }
}

#[inline(never)]
fn window_input(
    engine: &mut exact_core_engine::CoreEngine,
    report: Event,
    offset: usize,
    extra: ExtraWork<'_>,
) {
    walk_prefix(extra.prefix, offset);
    walk_entered_pairs(extra.entered);
    if let Some(array) = extra.unchanged_array {
        let mut encoded = String::new();
        exact_runner::agent::untyped_json(array, &mut encoded);
        std::hint::black_box(encoded);
    }
    // The worker offers a report to the engine's worker receiver first.
    let verdict = engine
        .post_worker(report, None)
        .unwrap_or_else(|report| engine.post(report));
    assert_eq!(verdict, Verdict::Queued);
    accepted(engine.run());
    assert_eq!(engine.run(), Verdict::Idle);
}

fn walk_prefix(retained: &[Value], offset: usize) {
    // The seeded lookup materializes each row on the way to the offset.
    for row in retained.iter().take(offset) {
        std::hint::black_box(row.to_string());
    }
}

fn walk_entered_pairs(entered: &[Value]) {
    for _ in entered {
        for row in entered {
            for _ in 0..32 {
                std::hint::black_box(row.to_string());
            }
        }
    }
}

#[inline(never)]
fn window_take(
    engine: &mut exact_core_engine::CoreEngine,
    entered: &[Value],
) -> Option<exact_scene::Revision> {
    let revision = engine.take_revision().unwrap();
    if revision.is_some() {
        walk_entered_pairs(entered);
    }
    revision
}

#[inline(never)]
fn window_acknowledge(engine: &mut exact_core_engine::CoreEngine, ack: Acknowledgement) {
    accepted(engine.acknowledge(ack));
}

#[inline(never)]
fn window_work(
    engine: &mut exact_core_engine::CoreEngine,
    retained: &[Value],
) -> (usize, usize, String) {
    walk_prefix(retained, retained.len());
    (
        engine.take_work().len(),
        engine.take_cancelled().len(),
        engine.url(),
    )
}

fn published_rows(s: &Snapshot) -> BTreeSet<usize> {
    let mut rows = BTreeSet::new();
    for (_, text) in s.tables().sides.texts.into_values() {
        if let Some(row) = text.strip_prefix("Note ") {
            let id = row.split_once(' ').unwrap().0.parse().unwrap();
            assert!(rows.insert(id), "row {id} was published twice");
        }
    }
    rows
}

fn drain(
    engine: &mut exact_core_engine::CoreEngine,
    s: &mut Snapshot,
    counter: Counter,
    phases: &mut Costs,
    extra: ExtraWork<'_>,
) -> usize {
    for revisions in 0..64 {
        let (taken, cost) = match counter {
            Counter::Off => (engine.take_revision().unwrap(), Cost::default()),
            _ => counter.bracket(|| window_take(engine, extra.entered)),
        };
        // The worker polls effects after every publication attempt, including an empty take.
        let retained = if taken.is_none() {
            extra.final_poll
        } else {
            &[]
        };
        let ((work, cancelled, url), cost_of_work) =
            counter.bracket(|| window_work(engine, retained));
        add(&mut phases[WORK], cost_of_work);
        assert_eq!(
            (work, cancelled, url.as_str()),
            (0, 0, "/"),
            "unexpected scroll effects"
        );
        let Some(revision) = taken else {
            phases[2] = cost;
            return revisions;
        };
        add(&mut phases[1], cost);
        s.apply(&revision).unwrap();
        let h = revision.header;
        let ack = Acknowledgement::new(h.session, h.revision, h.generation);
        match counter {
            Counter::Off => accepted(engine.acknowledge(ack)),
            _ => add(
                &mut phases[3],
                counter.bracket(|| window_acknowledge(engine, ack)).1,
            ),
        }
    }
    panic!("scroll publication never settles; bound the fill");
}

fn add(total: &mut Cost, cost: Cost) {
    total.instructions += cost.instructions;
    total.ns += cost.ns;
}

fn window_sample(
    plan: Fixture<'_>,
    n: usize,
    position: Position,
    rows: usize,
    counter: Counter,
    seed: Seed,
) -> Costs {
    let mut engine = core_engine(plan.bytes());
    let mut s = Snapshot::default();
    engine.open("/").unwrap();
    if matches!(plan, Fixture::Reply(_)) {
        let ticket = work(&mut engine, "GET", "/notes");
        accepted(engine.deliver(&ticket, response(&bodies(n, false))));
    }
    let start = position.start(n);
    let end = start + rows;
    let retained = if seed != Seed::None {
        let retained: Vec<Value> = serde_json::from_slice(&bodies(n, false)).unwrap();
        assert_eq!(retained.len(), n);
        retained
    } else {
        Vec::new()
    };
    let node = find(&mut engine, "window");
    let mut phases = std::array::from_fn(|_| Cost::default());
    drain(
        &mut engine,
        &mut s,
        Counter::Off,
        &mut phases,
        ExtraWork::default(),
    );
    if matches!(plan, Fixture::State(_)) {
        assert!(published_rows(&s).contains(&1), "state rows appear on open");
    }
    event(&mut engine, reported(&s, node, start));
    drain(
        &mut engine,
        &mut s,
        Counter::Off,
        &mut phases,
        ExtraWork::default(),
    );
    assert_eq!(s.item(node).unwrap().node.height, (START * ROW) as f32);
    let before = check_window(&s, node, n, start);
    let report = reported(&s, node, end);
    let mut extra = ExtraWork::default();
    let array;
    match seed {
        Seed::None => (),
        Seed::PrefixLookup => extra.prefix = &retained,
        Seed::FinalWorkPoll => extra.final_poll = &retained,
        Seed::UnchangedArray => {
            array = exact_plan::Value::list(
                retained
                    .iter()
                    .map(|row| {
                        exact_plan::Value::record(vec![
                            exact_plan::Value::Number(row["id"].as_f64().unwrap()),
                            exact_plan::Value::str(row["title"].as_str().unwrap()),
                        ])
                    })
                    .collect(),
            );
            extra.unchanged_array = Some(&array);
        }
        Seed::EnteredPairs => {
            let first_entered = start - START + WINDOW;
            extra.entered = &retained[first_entered..first_entered + rows];
        }
    };
    phases[0] = counter
        .bracket(|| window_input(&mut engine, report, end, extra))
        .1;
    assert!(drain(&mut engine, &mut s, counter, &mut phases, extra) > 0);
    let after = check_window(&s, node, n, end);
    assert_eq!(after.difference(&before).count(), rows);
    assert_eq!(before.difference(&after).count(), rows);
    if matches!(plan, Fixture::State(_)) {
        let turns = engine.turns(0);
        assert!(turns
            .last()
            .unwrap()
            .writes
            .iter()
            .all(|w| w.slot != "list"));
    }
    phases
}

fn check_window(s: &Snapshot, node: Node, n: usize, offset: usize) -> BTreeSet<usize> {
    let first = offset - START + 1;
    let last = first + WINDOW - 1;
    let spacers = usize::from(first > 1) + usize::from(last < n);
    let rows = published_rows(s);
    assert_eq!(
        rows,
        (first..=last).collect(),
        "{n} rows at offset {offset}"
    );
    assert_eq!(s.item(node).unwrap().children.len(), WINDOW + spacers);
    rows
}

fn cell(
    plan: Fixture<'_>,
    n: usize,
    position: Position,
    rows: usize,
    counter: Counter,
    seed: Seed,
) -> Costs {
    for _ in 0..2 {
        window_sample(plan, n, position, rows, counter, seed);
    }
    let samples: Vec<_> = (0..7)
        .map(|_| window_sample(plan, n, position, rows, counter, seed))
        .collect();
    let phases = std::array::from_fn(|i| Cost {
        instructions: samples.iter().map(|s| s[i].instructions).min().unwrap(),
        ns: median(samples.iter().map(|s| s[i].ns).collect()),
    });
    let readings = PHASES
        .iter()
        .zip(&phases)
        .map(|(name, c)| {
            let instructions = matches!(counter, Counter::Instructions).then_some(c.instructions);
            json!({"name":name, "instructions":instructions, "ns":c.ns})
        })
        .collect::<Vec<_>>();
    println!(
        "WINDOW {}",
        json!({"n":n, "position":position.name(), "start":position.start(n),
            "entered":rows, "source":plan.source(), "seeded":seed != Seed::None, "phases":readings})
    );
    phases
}

#[derive(Clone, Copy)]
enum Fixture<'a> {
    Reply(&'a [u8]),
    State(&'a [u8]),
}

impl<'a> Fixture<'a> {
    fn bytes(self) -> &'a [u8] {
        match self {
            Self::Reply(bytes) | Self::State(bytes) => bytes,
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::Reply(_) => "reply",
            Self::State(_) => "state",
        }
    }
}

fn flat(phase: &str, ratio: f64, reading: &str) -> Result<(), String> {
    println!(
        "WINDOW LAW {}",
        json!({"phase":phase, "reading":reading, "ratio":ratio, "bound":FLAT})
    );
    law(ratio, FLAT, None).map_err(|e| format!("window {phase} at {reading}: {e}"))
}

fn compare(counter: Counter, phase: &str, a: &Cost, b: &Cost, reading: &str) -> Result<(), String> {
    flat(
        phase,
        counter.count(b) as f64 / counter.count(a) as f64,
        reading,
    )
}

fn empty_bracket() -> u64 {
    (0..9)
        .map(|_| measured(|| ()).1.instructions)
        .min()
        .unwrap()
}

fn work_ceiling(costs: &Costs, reading: &str) -> Result<(), String> {
    let empty = empty_bracket();
    println!(
        "WINDOW WORK {}",
        json!({"reading": reading, "work": costs[WORK].instructions, "empty_bracket": empty})
    );
    ceiling(
        costs[WORK].instructions,
        WORK_POLLS * empty + WORK_ALLOWANCE,
    )
    .map_err(|e| format!("window work at {reading}: {e}"))
}

fn marginal_law(phase: &str, counts: [u64; MOVES.len()]) -> Vec<String> {
    let marginal = |i: usize| (counts[i + 1] as f64 - counts[i] as f64) / MOVES[i] as f64;
    let first = marginal(0);
    let limit = first.max(0.0) * FLAT;
    let mut errors = Vec::new();
    if first <= 0.0 {
        // A second row that costs nothing bounds no later row.
        errors.push(format!(
            "window {phase} marginal cost at k=1 is {first}: the law needs a positive first increment"
        ));
    }
    for (i, k) in MOVES[..MOVES.len() - 1].iter().enumerate() {
        let cost = marginal(i);
        let ratio = (first > 0.0).then(|| cost / first);
        println!(
            "WINDOW MARGINAL {}",
            json!({"phase":phase, "k":k, "cost":cost, "ratio":ratio, "limit":limit})
        );
        if cost > limit {
            errors.push(format!("window {phase} marginal cost at k={k}: {cost} exceeds {limit} (ratio {ratio:?}, bound {FLAT}). Reduce work per entered row"));
        }
    }
    errors
}

fn entered_law(counter: Counter, moved: &[Costs; MOVES.len()]) -> Vec<String> {
    PHASES[..2]
        .iter()
        .enumerate()
        .flat_map(|(i, phase)| {
            marginal_law(phase, std::array::from_fn(|k| counter.count(&moved[k][i])))
        })
        .collect()
}

fn read_window(sizes: &[usize], counter: Counter) -> Vec<String> {
    let bytes = wide_plan(true);
    let plan = Fixture::Reply(&bytes);
    let first = Position::First;
    cell(plan, EDGE_SIZE, first, 1, counter, Seed::None);
    let smallest = SIZES[0];
    let baseline =
        Position::ALL.map(|position| cell(plan, smallest, position, 1, counter, Seed::None));
    let mut errors = Vec::new();
    for &n in sizes {
        let one = if n == smallest {
            baseline.clone()
        } else {
            Position::ALL.map(|position| cell(plan, n, position, 1, counter, Seed::None))
        };
        if matches!(counter, Counter::Instructions) {
            for (position, costs) in Position::ALL.into_iter().zip(&one) {
                errors
                    .extend(work_ceiling(costs, &format!("{} at {n} rows", position.name())).err());
            }
            for (i, phase) in PHASES.into_iter().enumerate() {
                if n != smallest {
                    for (p, position) in Position::ALL.into_iter().enumerate() {
                        errors.extend(
                            compare(
                                counter,
                                phase,
                                &baseline[p][i],
                                &one[p][i],
                                &format!("{} at {smallest} to {n} rows", position.name()),
                            )
                            .err(),
                        );
                    }
                }
                errors.extend(
                    compare(
                        counter,
                        phase,
                        &one[0][i],
                        &one[2][i],
                        &format!("first to last at {n} rows"),
                    )
                    .err(),
                );
            }
        }
        if n == SIZES[3] {
            let moved = std::array::from_fn(|i| {
                if i == 0 {
                    one[0].clone()
                } else {
                    cell(plan, n, first, MOVES[i], counter, Seed::None)
                }
            });
            let marginal = entered_law(counter, &moved);
            if matches!(counter, Counter::Instructions) {
                errors.extend(marginal);
                for (entered, costs) in MOVES.into_iter().zip(&moved).skip(1) {
                    let reading = format!("{entered} entered rows at {n}");
                    errors.extend(work_ceiling(costs, &reading).err());
                    for (i, phase) in PHASES.into_iter().enumerate().skip(2) {
                        errors
                            .extend(compare(counter, phase, &one[0][i], &costs[i], &reading).err());
                    }
                }
            }
        }
    }
    errors
}

pub(in crate::tests) fn window_blocking() -> Vec<String> {
    read_window(&SIZES[..2], Counter::Instructions)
}

pub(in crate::tests) fn window_hourly() -> Vec<String> {
    let mut errors = read_window(&SIZES, Counter::Instructions);
    errors.extend(state::window_move(Counter::Instructions));
    errors
}

#[test]
fn a_host_scroll_exchanges_one_row_with_one_or_two_spacers() {
    let bytes = wide_plan(true);
    let plan = Fixture::Reply(&bytes);
    window_sample(
        plan,
        EDGE_SIZE,
        Position::First,
        1,
        Counter::Off,
        Seed::None,
    );
    for n in SIZES[..2].iter().copied() {
        for position in Position::ALL {
            window_sample(plan, n, position, 1, Counter::Off, Seed::None);
        }
    }
}

#[test]
#[ignore = "measurement: fixed viewport, one row and marginal cost"]
fn window_move() {
    let counter = Counter::for_host();
    let mut errors = read_window(&SIZES, counter);
    errors.extend(state::window_move(counter));
    finish(errors);
}

#[test]
#[ignore = "negative command: walking retained rows must fail the input law"]
fn seeded_window_walk_fails_the_input_law() {
    let bytes = wide_plan(true);
    let plan = Fixture::Reply(&bytes);
    let counter = Counter::for_host();
    let (small, large) = (SIZES[0], SIZES[3]);
    let first_small = cell(plan, small, Position::First, 1, counter, Seed::PrefixLookup);
    let first_large = cell(plan, large, Position::First, 1, counter, Seed::PrefixLookup);
    compare(
        counter,
        PHASES[0],
        &first_small[0],
        &first_large[0],
        "seeded first, small to large",
    )
    .expect("walking to the first offset passes the old law");
    let last_small = cell(plan, small, Position::Last, 1, counter, Seed::PrefixLookup);
    let last_large = cell(plan, large, Position::Last, 1, counter, Seed::PrefixLookup);
    finish(
        [
            compare(
                counter,
                PHASES[0],
                &last_small[0],
                &last_large[0],
                "seeded last, small to large",
            ),
            compare(
                counter,
                PHASES[0],
                &first_large[0],
                &last_large[0],
                "seeded first to last at 10000 rows",
            ),
        ]
        .into_iter()
        .filter_map(Result::err)
        .collect(),
    );
}

#[test]
#[ignore = "negative command: walking retained rows in the final work poll must fail"]
fn seeded_final_work_poll_fails_the_work_law() {
    let bytes = wide_plan(true);
    let plan = Fixture::Reply(&bytes);
    let counter = Counter::for_host();
    let n = SIZES[3];
    let baseline = cell(plan, n, Position::First, 1, counter, Seed::None);
    let seeded = cell(plan, n, Position::First, 1, counter, Seed::FinalWorkPoll);
    let mut errors = Vec::new();
    if matches!(counter, Counter::Instructions) {
        errors.extend(work_ceiling(&seeded, "seeded final poll").err());
    }
    errors.extend(
        compare(
            counter,
            PHASES[WORK],
            &baseline[WORK],
            &seeded[WORK],
            "seeded final poll",
        )
        .err(),
    );
    finish(errors);
}

#[test]
fn seeded_fixed_cost_cannot_hide_quadratic_window_work() {
    let counts = MOVES.map(|k| 500_000 + 50_000 * (k * k) as u64);
    assert_eq!(marginal_law("input", counts).len(), 2);
    assert!(marginal_law("input", [20, 24, 24, 23]).is_empty());
}

#[test]
#[ignore = "negative command: quadratic work must fail marginal input and publication"]
fn seeded_entered_pairs_fail_the_marginal_law() {
    let bytes = wide_plan(true);
    let plan = Fixture::Reply(&bytes);
    let counter = Counter::for_host();
    let moved = MOVES.map(|rows| {
        cell(
            plan,
            SIZES[3],
            Position::First,
            rows,
            counter,
            Seed::EnteredPairs,
        )
    });
    finish(entered_law(counter, &moved));
}
