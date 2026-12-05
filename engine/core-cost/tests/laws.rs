//! LLP 1190 C9's cost laws on the core as its product links it, at 10, 100, 1,000 and
//! 10,000 rows in retired instructions, through `engine/cost`'s law: a flat operation costs
//! at most 1.25 times as much at each larger size as at 10 (a reply after the per-byte
//! decoder allowance `engine/cost` declares), and a bulk one at most 12 times per tenfold
//! over each interval. The operations are Rows' at the first, a middle and the last
//! target, a scroll's, a property edit on the rows' parent, a one-row reply into a keyed
//! list at the three targets, and Notes' seven turns; each is judged whole and by bracket:
//! its input, each publication attempt for each node it changes, the empty take and a
//! blocked one among them, and its acknowledgement (`src/judge.rs`, whose seeds
//! `tests/judge.rs` holds). Every law is read and every failure reported. The current
//! engine's press is the control leg: the same reading of it must hold the flat law, or the
//! instrument is refused.
//!
//! The counter these readings take exists only on macOS, so the file compiles only there.
#![cfg(target_os = "macos")]
#[path = "../../cost/src/resident.rs"]
mod resident;

use exact_core_cost::drive::{
    cheapest as lowest, instructions, rows_op_with, Op, Options, BLOCKED,
};
use exact_core_cost::judge::*;
use exact_core_cost::*;
use exact_core_cost::harness::{law, Sample};

fn none<E>(_: &E) {}

/// The cheapest of five readings after two warm ones, by bracket, with the nodes each
/// publication attempt changes and the bytes of the body the reading names. An attempt that
/// changes none is the lowest of the five: it is read whole and is a ten-thousandth of a
/// bulk turn, so that turn's cheapest says nothing of it.
fn cheapest(mut reading: impl FnMut() -> Sample) -> Reading {
    let v: Vec<Sample> = (0..7).map(|_| reading()).skip(2).collect();
    let publications = &v[0].publications;
    assert!(v.iter().all(|s| &s.publications == publications));
    let mut phases = lowest(&v);
    let takes = ["take", "layout+scene", BLOCKED];
    let mut made = 0;
    for (i, (label, cost)) in phases.iter_mut().enumerate() {
        if takes.contains(&label.as_str()) {
            if publications[made] == 0 {
                let each = v.iter().map(|s| instructions(&s.phases[i].1));
                *cost = each.min().expect("five readings");
            }
            made += 1;
        }
    }
    Reading::of(&phases, publications, v[0].body_bytes)
}

/// Each revision is followed by a take that its acknowledgement has not yet let through.
fn blocked<E>() -> Options<E> {
    Options {
        blocked: true,
        ..Options::default()
    }
}

#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn the_core_meets_the_cost_laws() {
    assert!(
        !cfg!(debug_assertions),
        "cost requires cargo test --release"
    );
    let rows = decode(product::rows::BYTES);
    let scroll = decode(product::scroll::BYTES);
    let parent = decode(product::parent::BYTES);
    let (list, window) = (decode(product::list::BYTES), decode(product::window::BYTES));
    let press = Op::Press(0);
    let control: Vec<f64> = (SIZES.iter())
        .map(|&n| {
            let o = Options::default();
            cheapest(|| rows_op_with(core(&rows).unwrap(), n, press, none, &o)).work
        })
        .collect();
    for (a, b, growth, bound) in growths(Law::Flat, &control) {
        law(growth, bound, None)
            .unwrap_or_else(|why| panic!("the control leg fails from {a} to {b}: {why}"));
    }
    println!(
        "LAW current press {}",
        control[SIZES.len() - 1] / control[0]
    );
    // Every Rows operation at its three targets, the scroll, a property of the rows' parent,
    // and the one-row reply into the rows as a keyed list, mounted whole and windowed: each
    // whole and by bracket.
    let mut failures = judge_rows(|subject, op, n| {
        cheapest(|| match subject {
            Subject::Rows => {
                let e = product::rows::core(&rows);
                rows_op_with(e, n, op, none, &blocked())
            }
            Subject::Scroll => {
                let e = product::scroll::core(&scroll);
                rows_op_with(e, n, op, none, &blocked())
            }
            Subject::Parent => {
                let e = product::parent::core(&parent);
                rows_op_with(e, n, op, none, &blocked())
            }
            Subject::List => {
                let e = product::list::core(&list);
                rows_op_with(e, n, op, none, &blocked())
            }
            Subject::Window => {
                let e = product::window::core(&window);
                rows_op_with(e, n, op, none, &blocked())
            }
        })
    });
    // Notes' seven turns, each whole and by bracket, with the bodies the turn decodes: the
    // list, or the mutation's and the list's.
    let notes = decode(product::notes::BYTES);
    failures.extend(judge_notes(|turn, n| {
        let run = || exact_core_cost::harness::run_with(product::notes::core(&notes), n, turn, true);
        let list = |changed| exact_core_cost::notes::list(n, changed).len();
        let bytes = match turn {
            1 | 3 => list(false),
            2 => list(true),
            4 => br#"{"id":1,"title":"Note 1"}"#.len(),
            7 => br#"{"id":1,"title":"Note 1x"}"#.len() + list(true),
            _ => 0,
        };
        Reading {
            bytes,
            ..cheapest(run)
        }
    }));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
