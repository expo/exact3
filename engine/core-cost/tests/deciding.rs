//! The deciding readings: each Rows operation, `engine/cost`'s own Rows turns and Notes'
//! turns at 10, 1,000 and 10,000 rows, in retired instructions with `engine/cost`'s
//! allocator, warm-ups and minima, by phase. The subjects are the current engine at 16
//! points as `engine/cost` brackets it (input, take, acknowledgement), the same at 16 and
//! at 17 points with its layout read in its own bracket before each take (`-split`), the
//! core as its product links it, and the core with every link answering at run time, as
//! the earlier readings ran it. The host's application is read in its own bracket and left
//! out of every total. Every kept frame of each core is compared with the current
//! engine's at 16 points, the core's only admitted body font.
#[path = "../../cost/src/resident.rs"]
mod resident;

use exact_core_cost::drive::{agree, by_kind, minima, rows_op_with, total, Op, Options};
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

/// One subject's readings: the cheapest of each phase, their sum by kind and the total of
/// the engine's work, which leaves the host's application out.
fn cell(v: &[Sample]) -> Value {
    let p = minima(v);
    let mut totals: Vec<u64> = v
        .iter()
        .map(|s| {
            let phases: Vec<_> = s
                .phases
                .iter()
                .map(|(n, c)| (n.clone(), c.instructions))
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
            report("DECIDING", head, &ROWS, &v, classes);
        }
    }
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

/// `engine/cost`'s Notes turns: Notes itself on the current engine at 16 and 17 points,
/// which the core refuses at construction, and Notes with the constructs the core lacks
/// cut out ([`NOTES_CUTS`]) on the current engine and on both cores, every frame compared.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn notes_on_both_engines() {
    release();
    let plan = notes_plan();
    let refusal = core(&decode(&plan)).err().expect("the core refuses Notes");
    println!("CUT core refuses: {refusal}");
    let cut = notes_cut_plan();
    assert_eq!(
        cut,
        product::notes_cut::BYTES,
        "the product's plan is the measured one"
    );
    let decoded = decode(&cut);
    let names = ["notes-16", "notes-17", "interim-16", "core", "core-dynamic"];
    for n in SIZES {
        for turn in 1..=7 {
            let (v, classes) = subjects(
                &names,
                |name| match name {
                    "notes-16" => exact_engine_cost::run(interim(&plan), n, turn),
                    "notes-17" => {
                        exact_engine_cost::run(exact_engine_cost::interim(&plan), n, turn)
                    }
                    "interim-16" => exact_engine_cost::run(interim(&cut), n, turn),
                    "core" => exact_engine_cost::run(product::notes_cut::core(&decoded), n, turn),
                    _ => exact_engine_cost::run(core(&decoded).unwrap(), n, turn),
                },
                &COMPARED,
            );
            // A cut row is comparable only where the cut leaves the current engine's own
            // work within 5% of whole Notes'; elsewhere its ratio is the cut's artefact.
            let (whole, cut) = (cell(&v[0])["total"].as_f64(), cell(&v[2])["total"].as_f64());
            let apart = (cut.unwrap() / whole.unwrap() - 1.).abs();
            let head =
                json!({"n": n, "turn": turn, "cut_apart": apart, "comparable": apart <= 0.05});
            report("CUT", head, &names, &v, classes);
        }
    }
}

/// Repeats one core operation at 10,000 rows on one booted product engine for a sampling
/// profiler to attach by PID: `EXACT_CORE_COST_PROFILE` names it (`press`, `reply-one`,
/// `insert-tail`, `move`, or `notes-type` on cut Notes). Run it by its exact name only.
#[test]
#[ignore = "holds one core operation for a profiler; needs EXACT_CORE_COST_PROFILE"]
fn hold_for_profile() {
    let n = 10_000;
    let named = std::env::var("EXACT_CORE_COST_PROFILE");
    if named.as_deref() == Ok("notes-type") {
        let plan = decode(product::notes_cut::BYTES);
        let times = drive::type_repeatedly(product::notes_cut::core(&plan), n, usize::MAX, 20);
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
