//! The deciding readings: each Rows operation, `engine/cost`'s own Rows turns and Notes'
//! turns at 10, 1,000 and 10,000 rows, in retired instructions with `engine/cost`'s
//! allocator, warm-ups and the cheapest complete turn, by phase. The subjects are the current engine at 16
//! points as `engine/cost` brackets it (input, take, acknowledgement), the same at 16 and
//! at 17 points with its layout read in its own bracket before each take (`-split`), the
//! core as its product links it, and the core with every link answering at run time, as
//! the earlier readings ran it. The host's application is read in its own bracket and left
//! out of every total. Every kept frame of each core is compared with the current
//! engine's at 16 points, the body font both subjects read.
//!
//! The counter these readings take exists only on macOS, so the file compiles only there.
#![cfg(target_os = "macos")]
#[path = "../../cost/src/resident.rs"]
mod resident;

use exact_core_cost::drive::{
    agree, by_kind, cheapest, consecutive, rows_op_with, total, Consecutive, Op, Options,
};
use exact_core_cost::*;
use exact_engine_cost::Sample;
use exact_engine_interim::Interim;
use serde_json::{json, Value};

const WARMUPS: usize = 2;
const READINGS: usize = 5;
const SIZES: [usize; 3] = [10, 1_000, 10_000];

fn layout(e: &mut Interim) {
    e.image_layout(|_, _, _| ()).unwrap();
}
fn unkept() -> Options<Interim> {
    Options {
        layout: Some(layout),
        frames: false,
    }
}

fn none<E>(_: &E) {}

fn release() {
    assert!(
        !cfg!(debug_assertions),
        "cost requires cargo test --release"
    );
}

/// One subject's readings: the phases of its cheapest complete turn, their sum by kind and
/// the total of the engine's work, which leaves the host's application out.
fn cell(v: &[Sample]) -> Value {
    let p = cheapest(v);
    let mut totals: Vec<u64> = v
        .iter()
        .map(|s| {
            let phases: Vec<_> = s
                .phases
                .iter()
                .map(|(n, c)| (n.clone(), exact_core_cost::drive::instructions(c)))
                .collect();
            total(&phases)
        })
        .collect();
    totals.sort_unstable();
    json!({"total": total(&p), "median": totals[totals.len() / 2], "kinds": by_kind(&p),
        "phases": p, "revision_bytes": v[0].bytes, "changed_nodes": v[0].changed,
        "revisions": v[0].revisions})
}

/// Runs `reading` for each subject in turn, warm-ups first, compares each core's frames
/// with the 16-point current engine's on every reading, and drops the frames after.
fn subjects(
    names: &[&str],
    mut reading: impl FnMut(&str) -> Sample,
    compared: &[(&str, &str)],
) -> (Vec<Vec<Sample>>, Vec<String>) {
    let mut kept = vec![vec![]; names.len()];
    let mut classes = vec![String::new(); compared.len()];
    for i in 0..WARMUPS + READINGS {
        let mut this: Vec<Sample> = names.iter().map(|n| reading(n)).collect();
        for (k, (reference, core)) in compared.iter().enumerate() {
            let at = |name: &str| names.iter().position(|n| *n == name).unwrap();
            let class = agree(&this[at(reference)], &this[at(core)])
                .unwrap_or_else(|why| panic!("{core} against {reference}: {why}"));
            if i == 0 {
                classes[k] = format!("{core}: {class:?}");
            }
        }
        for (s, out) in this.iter_mut().zip(&mut kept) {
            s.frames.clear();
            if i >= WARMUPS {
                out.push(s.clone());
            }
        }
    }
    (kept, classes)
}

fn report(tag: &str, head: Value, names: &[&str], v: &[Vec<Sample>], classes: Vec<String>) {
    let mut line = head;
    let cells: Vec<Value> = v.iter().map(|s| cell(s)).collect();
    for (name, c) in names.iter().zip(&cells) {
        line[name] = c.clone();
    }
    line["classes"] = json!(classes);
    println!("{tag} {line}");
}

const ROWS: [&str; 5] = [
    "interim-16",
    "interim-16-split",
    "interim-17-split",
    "core",
    "core-dynamic",
];
const COMPARED: [(&str, &str); 2] = [("interim-16", "core"), ("interim-16", "core-dynamic")];

#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn rows_on_both_engines() {
    release();
    let rows = exact_engine_cost::rows_plan();
    assert_eq!(
        rows,
        product::rows::BYTES,
        "the product's plan is the measured one"
    );
    let scroll = product::scroll::BYTES;
    let (rows_plan, scroll_plan) = (decode(&rows), decode(scroll));
    let (mut failures, mut presses) = (vec![], vec![]);
    for n in SIZES {
        let mut ops = Op::matrix(n);
        ops.push(Op::Scroll);
        for op in ops {
            let (bytes, plan) = match op {
                Op::Scroll => (scroll, &scroll_plan),
                _ => (&rows[..], &rows_plan),
            };
            let (v, classes) = subjects(
                &ROWS,
                |name| match name {
                    "interim-16" => {
                        let e = interim_at(bytes, 16.);
                        rows_op_with(e, n, op, none, &Options::default())
                    }
                    "interim-16-split" => {
                        rows_op_with(interim_at(bytes, 16.), n, op, none, &unkept())
                    }
                    "interim-17-split" => {
                        rows_op_with(interim_at(bytes, 17.), n, op, none, &unkept())
                    }
                    "core" if matches!(op, Op::Scroll) => {
                        let e = product::scroll::core(plan);
                        rows_op_with(e, n, op, none, &Options::default())
                    }
                    "core" => {
                        let e = product::rows::core(plan);
                        rows_op_with(e, n, op, none, &Options::default())
                    }
                    _ => rows_op_with(core(plan).unwrap(), n, op, none, &Options::default()),
                },
                &COMPARED,
            );
            let head = json!({"n": n, "op": op.name(n), "body_bytes": v[0][0].body_bytes});
            let name = op.name(n);
            let ratio =
                cell(&v[3])["total"].as_f64().unwrap() / cell(&v[0])["total"].as_f64().unwrap();
            failures.extend(decided(&name, n, ratio, &classes));
            if name.starts_with("press") {
                presses.push((name.clone(), n, cell(&v[3])["total"].as_f64().unwrap()));
            }
            report("DECIDING", head, &ROWS, &v, classes);
        }
    }
    // A press grows at most 1.25 times from 10 rows to each larger size.
    for (name, n, at) in &presses {
        let small = presses
            .iter()
            .find(|p| p.0 == *name && p.1 == SIZES[0])
            .unwrap()
            .2;
        if *n != SIZES[0] && at / small > 1.25 {
            failures.push(format!(
                "{name}: grows {:.2} times from 10 rows",
                at / small
            ));
        }
    }
    for f in &failures {
        println!("DECIDED {f}");
    }
    assert!(failures.is_empty(), "{} bounds fail", failures.len());
}

/// An insert, a removal or a keyed move against the current engine (LLP 1190 C9.2), in
/// each cell `OVER` does not name.
const EDIT: f64 = 1.5;
/// What a cell in `OVER` may read above its reading there: the difference between two
/// builds' readings, 0.005 as read.
const BETWEEN_BUILDS: f64 = 0.02;

/// The cells read over `EDIT`: by operation and position, the reading at 10, 1,000 and
/// 10,000 rows, and `None` where the cell meets `EDIT` and is held to it. A cell is held
/// to its own reading and `BETWEEN_BUILDS`, so one that rises is refused though another
/// reads higher. Two things the core does put them over (LLP 1190 C9.2): the column's
/// layout in the solvers' kept job asks every row two questions wherever the edit falls,
/// and a pending delta keeps the original of each row an edit moves.
const OVER: [(&str, [Option<f64>; 3]); 7] = [
    // The walk, and an original kept for each row after the edit. An insert at 10 rows
    // meets `EDIT` where a removal does not: the core adds about as much to each, and
    // the current engine inserts a row for more than it removes one.
    ("insert-head", [None, Some(1.555), Some(1.554)]),
    ("insert-middle", [None, Some(1.562), Some(1.552)]),
    ("remove-head", [Some(1.540), Some(1.565), Some(1.553)]),
    ("remove-middle", [Some(1.567), Some(1.581), Some(1.552)]),
    // The walk alone: an edit at the tail moves no row.
    ("insert-tail", [None, Some(1.583), Some(1.555)]),
    ("remove-tail", [Some(1.594), Some(1.578), Some(1.546)]),
    // The walk, and every row an updated record, against a current engine that moves a
    // row for less than it inserts one.
    ("move-head-to-tail", [Some(1.578), Some(1.738), Some(1.719)]),
];

/// The bound a structural edit is held to at `n` rows: its own reading and the difference
/// between builds where `OVER` names the cell, and `EDIT` in every other.
fn edit(name: &str, n: usize) -> f64 {
    let read = SIZES.iter().position(|&size| size == n).and_then(|at| {
        let (_, sizes) = OVER.iter().find(|(op, _)| *op == name)?;
        sizes[at]
    });
    read.map_or(EDIT, |r| r + BETWEEN_BUILDS)
}

/// The bound an operation the record says passes is held to against the current engine
/// at `n` rows, and its frames' class: every frame of both cores equal.
fn decided(name: &str, n: usize, ratio: f64, classes: &[String]) -> Vec<String> {
    let mut out = vec![];
    let bound = match name.split('-').next() {
        Some("press") => Some(2.),
        Some("reply") if name.starts_with("reply-one") => Some(2.),
        Some("insert" | "remove" | "move") => Some(edit(name, n)),
        _ => None,
    };
    if let Some(b) = bound.filter(|&b| ratio > b) {
        out.push(format!(
            "{name} at {n}: {ratio:.3} times the current engine, over {b:.3}"
        ));
    }
    for c in classes {
        if !c.ends_with(": Equal") {
            out.push(format!("{name} at {n}: {c}"));
        }
    }
    out
}

/// `engine/cost`'s own Rows turns, run unchanged on each subject: the first-row press, an
/// equal reply, one changed row and every row changed. `engine-cost` is the current engine
/// as that crate constructs it, at 17 points; its take holds layout and publication.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn cost_rows_turns_on_both_engines() {
    release();
    let plan = exact_engine_cost::rows_plan();
    let decoded = decode(&plan);
    let names = ["engine-cost", "interim-16", "core", "core-dynamic"];
    for n in SIZES {
        for turn in 1..=4 {
            let (v, classes) = subjects(
                &names,
                |name| match name {
                    "engine-cost" => {
                        exact_engine_cost::rows_run(exact_engine_cost::interim(&plan), n, turn)
                    }
                    "interim-16" => exact_engine_cost::rows_run(interim(&plan), n, turn),
                    "core" => exact_engine_cost::rows_run(product::rows::core(&decoded), n, turn),
                    _ => exact_engine_cost::rows_run(core(&decoded).unwrap(), n, turn),
                },
                &COMPARED,
            );
            report(
                "E18ROWS",
                json!({"n": n, "turn": turn}),
                &names,
                &v,
                classes,
            );
        }
    }
}

/// Notes' JSON decoding allowance, instructions a byte (LLP 1190 C9).
const NOTES_DECODE: f64 = 122.;
/// A flat operation, and a reply's action residual, grow at most 1.25 times from 10 to
/// 10,000 notes; cold construction and bulk work at most 12 times per tenfold.
const FLAT: f64 = 1.25;
const BULK: f64 = 12. * 12. * 12.;

#[derive(Clone, Copy, Debug)]
enum Law {
    Flat,
    Residual,
    Bulk,
}

/// One Notes operation's bars as LLP 1190 states them: whether it is held to twice the
/// current engine at every size, the growth law it answers to, and what the record says
/// of each, met or missed, for a single turn and for 200 consecutive turns.
#[derive(Clone, Copy)]
struct Bar {
    name: &'static str,
    twice: bool,
    law: Law,
    met: [bool; 2],
    consecutive: [bool; 2],
}

/// One subject at one size: the engine's work, its action (every input bracket) and the
/// bytes of the bodies the operation decodes.
#[derive(Clone, Copy, Default, Debug)]
struct Read {
    total: f64,
    action: f64,
    bytes: usize,
}

impl Read {
    fn of(v: &[Sample]) -> Self {
        let p = cheapest(v);
        Read {
            total: total(&p) as f64,
            action: by_kind(&p)["input"].as_u64().unwrap_or(0) as f64,
            bytes: v[0].body_bytes,
        }
    }
    fn mean(v: &[Sample]) -> Self {
        let n = v.len() as f64;
        let mut r = Read::default();
        for s in v {
            let p: Vec<_> = s
                .phases
                .iter()
                .map(|(n, c)| (n.clone(), exact_core_cost::drive::instructions(c)))
                .collect();
            r.total += total(&p) as f64 / n;
            r.action += by_kind(&p)["input"].as_u64().unwrap_or(0) as f64 / n;
            r.bytes += s.body_bytes;
        }
        r.bytes /= v.len();
        r
    }
    /// The comparator `max(1, action − allowance × bytes)`.
    fn residual(self) -> f64 {
        (self.action - NOTES_DECODE * self.bytes as f64).max(1.)
    }
}

/// The growth a law reads from one size to a larger one; a clamped residual's base is
/// at least four instructions.
fn growth(law: Law, small: Read, large: Read) -> f64 {
    match law {
        Law::Residual => large.residual() / small.residual().max(4.),
        Law::Flat | Law::Bulk => large.total / small.total,
    }
}

/// Each growth a law judges and its bound: selective work from the first size to every
/// larger one, against the flat bound; bulk work over every measured interval, against
/// twelve times per tenfold of that interval.
fn growths(law: Law, at: impl Fn(usize) -> Read) -> Vec<(usize, usize, f64, f64)> {
    let pairs: Vec<(usize, usize)> = match law {
        Law::Flat | Law::Residual => SIZES[1..].iter().map(|&n| (SIZES[0], n)).collect(),
        Law::Bulk => SIZES.windows(2).map(|w| (w[0], w[1])).collect(),
    };
    pairs
        .into_iter()
        .map(|(a, b)| {
            let bound = match law {
                Law::Flat | Law::Residual => FLAT,
                Law::Bulk => 12f64.powf((b as f64 / a as f64).log10()),
            };
            (a, b, growth(law, at(a), at(b)), bound)
        })
        .collect()
}

/// Judges `bar` on each size's current-engine and core readings, prints the verdict under
/// `tag`, and returns a failure for each bar whose verdict is not the one the record
/// states: a met bound that fails, or a missed one that now holds.
fn judge(
    tag: &str,
    bar: &Bar,
    reads: &std::collections::BTreeMap<usize, [Read; 2]>,
) -> Vec<String> {
    let ratios: Vec<f64> = SIZES
        .iter()
        .map(|n| reads[n][1].total / reads[n][0].total)
        .collect();
    let [small, large] = [reads[&SIZES[0]], reads[&SIZES[2]]];
    let core = growth(bar.law, small[1], large[1]);
    let current = growth(bar.law, small[0], large[0]);
    let bound = match bar.law {
        Law::Flat | Law::Residual => FLAT,
        Law::Bulk => BULK,
    };
    let twice = ratios.iter().all(|r| *r <= 2.);
    let judged = growths(bar.law, |n| reads[&n][1]);
    let grows = judged
        .iter()
        .all(|&(_, _, g, b)| exact_engine_cost::law(g, b, None).is_ok());
    let residuals: Vec<f64> = SIZES.iter().map(|n| reads[n][1].residual()).collect();
    println!(
        "{tag} {}",
        json!({"op": bar.name, "ratios": ratios, "twice": bar.twice.then_some(twice),
            "law": format!("{:?}", bar.law), "bound": bound, "core_growth": core,
            "current_growth": current, "grows_within": grows, "core_residuals": residuals,
            "judged": judged,
            "reads": format!("{reads:?}")})
    );
    let mut out = vec![];
    if bar.twice && twice != bar.met[0] {
        out.push(format!(
            "{tag} {}: twice the current engine is {}, the record says {}",
            bar.name,
            if twice { "met" } else { "missed" },
            if bar.met[0] { "met" } else { "missed" }
        ));
    }
    if grows != bar.met[1] {
        out.push(format!(
            "{tag} {}: growth {judged:?} (from, to, growth, bound) is {}, the record says {}",
            bar.name,
            if grows { "met" } else { "missed" },
            if bar.met[1] { "met" } else { "missed" }
        ));
    }
    out
}

/// Notes' operations, by `engine/cost`'s turn number and as the consecutive driver names
/// them, with the record's verdicts.
const NOTES_BARS: [(usize, Bar); 7] = [
    (
        1,
        Bar {
            name: "open",
            twice: false,
            law: Law::Bulk,
            met: [true, true],
            consecutive: [true, true],
        },
    ),
    (
        2,
        Bar {
            name: "list-reply",
            twice: false,
            law: Law::Residual,
            met: [true, false],
            consecutive: [true, false],
        },
    ),
    (
        3,
        Bar {
            name: "equal-reply",
            twice: false,
            law: Law::Residual,
            met: [true, true],
            consecutive: [true, true],
        },
    ),
    // The root is laid out again and asks its columns, whose cached answers settle the
    // question without a visit to the list's rows (LLP 1190 C4): the turn is flat.
    (
        4,
        Bar {
            name: "press-to-detail",
            twice: true,
            law: Law::Flat,
            met: [true, true],
            consecutive: [true, true],
        },
    ),
    (
        5,
        Bar {
            name: "type",
            twice: true,
            law: Law::Flat,
            met: [true, true],
            consecutive: [true, true],
        },
    ),
    // As the press to the detail: the list's column answers from the job's cache.
    (
        6,
        Bar {
            name: "back",
            twice: true,
            law: Law::Flat,
            met: [true, true],
            consecutive: [true, true],
        },
    ),
    (
        7,
        Bar {
            name: "save-and-refresh",
            twice: false,
            law: Law::Residual,
            met: [true, false],
            consecutive: [true, false],
        },
    ),
];

/// `engine/cost`'s seven Notes turns on the real plan: the current engine at 16 points,
/// the core as its product links it and with every link, every frame compared. Each
/// turn is judged by the law LLP 1190 states for it on the core as its product links
/// it, and each verdict is asserted to be the one the record states.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn notes_on_both_engines() {
    release();
    let plan = notes_plan();
    assert_eq!(
        plan,
        product::notes::BYTES,
        "the product's plan is the measured one"
    );
    let decoded = decode(&plan);
    let names = ["interim-16", "core", "core-dynamic"];
    let mut reads =
        std::collections::BTreeMap::<usize, std::collections::BTreeMap<usize, [Read; 2]>>::new();
    let mut failures = vec![];
    for n in SIZES {
        for (turn, bar) in &NOTES_BARS {
            let (mut v, classes) = subjects(
                &names,
                |name| match name {
                    "interim-16" => exact_engine_cost::run(interim(&plan), n, *turn),
                    "core" => exact_engine_cost::run(product::notes::core(&decoded), n, *turn),
                    _ => exact_engine_cost::run(core(&decoded).unwrap(), n, *turn),
                },
                &COMPARED[..],
            );
            // The bodies each turn decodes: the list, or the mutation's and the list's.
            let list = |changed| exact_core_cost::notes::list(n, changed).len();
            let bytes = match turn {
                1 | 3 => list(false),
                2 => list(true),
                4 => br#"{"id":1,"title":"Note 1"}"#.len(),
                7 => br#"{"id":1,"title":"Note 1x"}"#.len() + list(true),
                _ => 0,
            };
            for subject in &mut v {
                for s in subject.iter_mut() {
                    s.body_bytes = bytes;
                }
            }
            for c in &classes {
                if !c.ends_with(": Equal") {
                    failures.push(format!("{} at {n}: {c}", bar.name));
                }
            }
            reads
                .entry(*turn)
                .or_default()
                .insert(n, [Read::of(&v[0]), Read::of(&v[1])]);
            report("WHOLE", json!({"n": n, "turn": turn}), &names, &v, classes);
        }
    }
    for (turn, bar) in &NOTES_BARS {
        failures.extend(judge("WHOLE-BAR", bar, &reads[turn]));
    }
    for f in &failures {
        println!("DECIDED {f}");
    }
    assert!(
        failures.is_empty(),
        "{} verdicts differ from the record",
        failures.len()
    );
}

/// Each Notes operation taken 200 times in a row on one engine at 10, 1,000 and 10,000
/// notes (a cold open 20 times, each on a fresh engine), each followed by a shown read, on
/// the core as its product links it and on the current engine at 16 points, after two
/// warm-up runs. The first, second and last turns keep their frames, taken outside every
/// bracket, and each is compared with the current engine's. Each operation is judged by
/// its law on the means, and each verdict is asserted to be the one the record states.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn notes_consecutive_turns_on_both_engines() {
    use exact_core_cost::drive::{notes_consecutive, NotesTurn};
    release();
    const TIMES: usize = 200;
    let plan = notes_plan();
    let decoded = decode(product::notes::BYTES);
    let mut reads =
        std::collections::BTreeMap::<&str, std::collections::BTreeMap<usize, [Read; 2]>>::new();
    let mut failures = vec![];
    for n in SIZES {
        for turn in NotesTurn::ALL {
            let times = if turn == NotesTurn::Open { 20 } else { TIMES };
            let keep = |k: usize| k < 2 || k == times - 1;
            let run = |core: bool, keep: &dyn Fn(usize) -> bool| -> Vec<Sample> {
                if core {
                    notes_consecutive(|| product::notes::core(&decoded), n, turn, times, keep)
                } else {
                    notes_consecutive(|| interim(&plan), n, turn, times, keep)
                }
            };
            let mut line = json!({"n": n, "op": turn.name(), "turns": times});
            let mut both: Vec<Vec<Sample>> = vec![];
            for (name, core) in [("interim-16", false), ("core", true)] {
                for _ in 0..WARMUPS {
                    run(core, &|_| false);
                }
                let v = run(core, &keep);
                let totals: Vec<u64> = v
                    .iter()
                    .map(|s| {
                        let p: Vec<_> = s
                            .phases
                            .iter()
                            .map(|(n, c)| (n.clone(), exact_core_cost::drive::instructions(c)))
                            .collect();
                        total(&p)
                    })
                    .collect();
                let worst = *totals.iter().max().unwrap();
                line[name] = json!({"mean": Read::mean(&v).total, "worst": worst,
                    "worst_at": totals.iter().position(|&w| w == worst), "least": totals.iter().min()});
                both.push(v);
            }
            for k in (0..times).filter(|&k| keep(k)) {
                match agree(&both[0][k], &both[1][k]) {
                    Ok(class) if format!("{class:?}") == "Equal" => {}
                    other => failures.push(format!("{} at {n}, turn {k}: {other:?}", turn.name())),
                }
            }
            let pair = [Read::mean(&both[0]), Read::mean(&both[1])];
            line["ratio"] = json!(pair[1].total / pair[0].total);
            reads.entry(turn.name()).or_default().insert(n, pair);
            println!("WHOLE-CONSECUTIVE {line}");
        }
    }
    for (_, bar) in &NOTES_BARS {
        let bar = Bar {
            met: bar.consecutive,
            ..*bar
        };
        failures.extend(judge("WHOLE-CONSECUTIVE-BAR", &bar, &reads[bar.name]));
    }
    for f in &failures {
        println!("DECIDED {f}");
    }
    assert!(
        failures.is_empty(),
        "{} verdicts differ from the record",
        failures.len()
    );
}

/// Consecutive turns on one engine: 200 shown presses of one row, 200 shown characters
/// typed into Notes and 200 one-row replies, each with the shown press that follows
/// it, at 10, 1,000 and 10,000 rows on the core as its product links it and on the current
/// engine at 16 points. A shown input's acceptance reads the shown snapshot, so each turn
/// pays for what the publications before it deferred. Each run is read after two warm-up
/// runs; the mean and the worst turn are reported beside each other, and the press, the
/// typed character and the one-row reply are held to twice the current engine's mean.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn consecutive_turns_on_both_engines() {
    release();
    const TIMES: usize = 200;
    let rows = decode(product::rows::BYTES);
    let notes = decode(product::notes::BYTES);
    let whole = notes_plan();
    let mut failures = vec![];
    for n in SIZES {
        for kind in [
            Consecutive::Press(0),
            Consecutive::Press(n / 2),
            Consecutive::Press(n - 1),
            Consecutive::Type,
            Consecutive::Reply(0),
        ] {
            let run = |core: bool| match (kind, core) {
                (Consecutive::Type, true) => {
                    consecutive(product::notes::core(&notes), n, kind, TIMES)
                }
                (Consecutive::Type, false) => consecutive(interim(&whole), n, kind, TIMES),
                (_, true) => consecutive(product::rows::core(&rows), n, kind, TIMES),
                (_, false) => consecutive(interim(product::rows::BYTES), n, kind, TIMES),
            };
            let mut line = json!({"n": n, "op": kind.name(n), "turns": TIMES});
            let mut means = [0.; 2];
            for (k, (name, core)) in [("interim-16", false), ("core", true)]
                .into_iter()
                .enumerate()
            {
                for _ in 0..WARMUPS {
                    run(core);
                }
                let v = run(core);
                let mean = v.iter().sum::<u64>() as f64 / v.len() as f64;
                let worst = *v.iter().max().unwrap();
                let at = v.iter().position(|&w| w == worst).unwrap();
                means[k] = mean;
                line[name] = json!({"mean": mean, "worst": worst, "worst_at": at,
                    "first": v[0], "least": v.iter().min()});
            }
            let ratio = means[1] / means[0];
            line["ratio"] = json!(ratio);
            println!("CONSECUTIVE {line}");
            if ratio > 2. {
                failures.push(format!(
                    "{} at {n}: {ratio:.3} times the current engine's mean",
                    kind.name(n)
                ));
            }
        }
    }
    for f in &failures {
        println!("DECIDED {f}");
    }
    assert!(failures.is_empty(), "{} bounds fail", failures.len());
}

/// Repeats one core operation at 10,000 rows on one booted product engine for a sampling
/// profiler to attach by PID: `EXACT_CORE_COST_PROFILE` names it (`press`, `reply-one`,
/// `insert-tail`, `move`, or `notes-type` on Notes). Run it by its exact name only.
#[test]
#[ignore = "holds one core operation for a profiler; needs EXACT_CORE_COST_PROFILE"]
fn hold_for_profile() {
    let n = 10_000;
    let named = std::env::var("EXACT_CORE_COST_PROFILE");
    if named.as_deref() == Ok("notes-type") {
        let plan = decode(product::notes::BYTES);
        let times = drive::type_repeatedly(product::notes::core(&plan), n, usize::MAX, 20);
        println!("HELD notes-type {times} times");
        return;
    }
    let op = match named.as_deref() {
        Ok("press") => Op::Press(0),
        Ok("reply-one") => Op::One(0),
        Ok("insert-tail") => Op::Insert(n),
        Ok("move") => Op::Move,
        v => panic!("name the operation to hold, not {v:?}"),
    };
    let plan = decode(product::rows::BYTES);
    let times = drive::repeat(product::rows::core(&plan), n, op, usize::MAX, 20);
    println!("HELD {} {times} times", op.name(n));
}

/// Seed: bulk readings of 1, 20 and 260 at 10, 1,000 and 10,000 notes cost 13 times over
/// the last tenfold and are refused though the whole span is within twelve cubed; a
/// selective spike at the middle size is refused though the last size is within the
/// flat bound. Readings within both pass.
#[test]
fn every_interval_and_every_larger_size_is_judged() {
    let at = |totals: [f64; 3]| {
        move |n: usize| Read {
            total: totals[SIZES.iter().position(|&s| s == n).unwrap()],
            action: totals[SIZES.iter().position(|&s| s == n).unwrap()],
            bytes: 0,
        }
    };
    let holds = |law: Law, totals: [f64; 3]| {
        growths(law, at(totals))
            .iter()
            .all(|&(_, _, g, b)| exact_engine_cost::law(g, b, None).is_ok())
    };
    assert!(!holds(Law::Bulk, [1., 20., 260.]));
    assert!(holds(Law::Bulk, [1., 20., 240.]));
    assert!(!holds(Law::Flat, [100., 200., 110.]));
    assert!(!holds(Law::Residual, [100., 200., 110.]));
    assert!(holds(Law::Flat, [100., 110., 120.]));
}

/// Seed: a cell that meets 1.5 is refused just over it, though the same operation at
/// another size is allowed more; a cell read over 1.5 passes at its own reading and is
/// refused just over its own bound, at a ratio another cell is allowed; and a frame class
/// that is not equal is refused at any ratio.
#[test]
fn an_edit_over_its_bound_is_refused() {
    let equal = ["core: Equal".to_string()];
    let refused = |name: &str, n: usize, ratio: f64| decided(name, n, ratio, &equal).len() == 1;
    for name in ["insert-head", "insert-middle", "insert-tail"] {
        assert!(!refused(name, 10, 1.5), "{name}");
        assert!(refused(name, 10, 1.51), "{name}");
        assert!(!refused(name, 1_000, 1.51), "{name}");
    }
    let mut over = 0;
    for (name, sizes) in OVER {
        for (n, read) in SIZES.iter().zip(sizes) {
            let Some(read) = read else { continue };
            assert!(read > EDIT, "{name} at {n} is no exception");
            assert!(!refused(name, *n, read), "{name} at {n}");
            assert!(refused(name, *n, read + 0.03), "{name} at {n}");
            over += 1;
        }
    }
    assert_eq!(over, 18);
    assert!(!refused("move-head-to-tail", 1_000, 1.74));
    assert!(refused("move-head-to-tail", 10, 1.61));
    assert!(refused("move-head-to-tail", 10_000, 1.75));
    assert!(!refused("remove-tail", 10, 1.61));
    assert!(refused("remove-tail", 10_000, 1.58));
    assert!(refused("insert-tail", 1_000, 1.61));
    assert_eq!(
        decided("insert-tail", 10, 1., &["core: Unit".to_string()]).len(),
        1
    );
}

/// Seed: the press to the detail and Back, recorded as met, pass on flat readings within
/// twice the current engine, and are refused where the core grows 1.3 times from 10 notes
/// or reads over twice the current engine at one size.
#[test]
fn a_met_verdict_is_refused_on_readings_that_miss() {
    let reads = |core: [f64; 3]| {
        let of = |total: f64| Read {
            total,
            action: total,
            bytes: 0,
        };
        SIZES
            .iter()
            .zip(core)
            .map(|(&n, total)| (n, [of(100.), of(total)]))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    for (_, bar) in NOTES_BARS {
        if !["press-to-detail", "back"].contains(&bar.name) {
            continue;
        }
        for bar in [
            bar,
            Bar {
                met: bar.consecutive,
                ..bar
            },
        ] {
            assert!(judge("SEED", &bar, &reads([110., 112., 115.])).is_empty());
            assert_eq!(judge("SEED", &bar, &reads([110., 112., 143.])).len(), 1);
            assert_eq!(judge("SEED", &bar, &reads([110., 112., 210.])).len(), 2);
        }
    }
}
