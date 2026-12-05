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

use exact_core_cost::calibrate::{
    calibrate_list_decoder, judge_calibrated, judge_layout_only, notes_layout, rows_layout,
};
use exact_core_cost::drive::{
    body as rows_body, cheapest as lowest, instructions, rows_op_with, Op, Options, BLOCKED,
};
use exact_core_cost::judge::*;
use exact_core_cost::*;
use exact_engine_cost::{law, Sample};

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
            let plan = product::rows::BYTES;
            let o = Options::default();
            cheapest(|| rows_op_with(interim(plan), n, press, none, &o)).work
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
    // whole and by bracket. Record reply readings for calibrated decoder envelope checks.
    let mut rows_reads: std::collections::BTreeMap<String, Vec<Reading>> = Default::default();
    let mut failures = judge_rows(|subject, op, n| {
        let reading = cheapest(|| match subject {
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
        });
        if matches!(op, Op::Equal | Op::One(_)) {
            rows_reads
                .entry(rows_name(subject, op, n))
                .or_default()
                .push(reading.clone());
        }
        reading
    });
    // Notes' seven turns, each whole and by bracket, with the bodies the turn decodes: the
    // list, or the mutation's and the list's.
    let notes = decode(product::notes::BYTES);
    let mut notes_reads: std::collections::BTreeMap<usize, Vec<Reading>> = Default::default();
    failures.extend(judge_notes(|turn, n| {
        let run = || exact_engine_cost::run_with(product::notes::core(&notes), n, turn, true);
        let list = |changed| exact_core_cost::notes::list(n, changed).len();
        let bytes = match turn {
            1 | 3 => list(false),
            2 => list(true),
            4 => br#"{"id":1,"title":"Note 1"}"#.len(),
            7 => br#"{"id":1,"title":"Note 1x"}"#.len() + list(true),
            _ => 0,
        };
        let reading = Reading {
            bytes,
            ..cheapest(run)
        };
        if matches!(turn, 2 | 3 | 7) {
            notes_reads.entry(turn).or_default().push(reading.clone());
        }
        reading
    }));

    // Calibrated decoder envelope checks (LLP 1190 C9): independently calibrate the
    // streaming list decoder on Rows and Notes reply bodies at all four sizes, check
    // gross action against `envelope(N) + 1.25 * max(4, diff(10))`, and verify a seeded
    // `extra_linear_row_work` defect passes legacy allowances while failing calibration.
    for (op_name, make_op) in [
        ("reply-equal", (|_: usize| Op::Equal) as fn(usize) -> Op),
        ("reply-one-head", (|_: usize| Op::One(0)) as fn(usize) -> Op),
        (
            "reply-one-middle",
            (|n: usize| Op::One(n / 2)) as fn(usize) -> Op,
        ),
        (
            "reply-one-tail",
            (|n: usize| Op::One(n - 1)) as fn(usize) -> Op,
        ),
    ] {
        let envelopes: Vec<f64> = SIZES
            .iter()
            .map(|&n| {
                calibrate_list_decoder(
                    &rows,
                    &rows_body(n, Op::Boot),
                    &rows_body(n, make_op(n)),
                    None,
                )
            })
            .collect();
        if let Some(reads) = rows_reads.get(op_name) {
            failures.extend(judge_calibrated(op_name, reads, &envelopes));
            if op_name == "reply-one-middle" {
                let seeded: Vec<Reading> = reads
                    .iter()
                    .zip(SIZES)
                    .map(|(r, n)| Reading {
                        work: r.work + 600. * n as f64,
                        input: r.input + 600. * n as f64,
                        ..r.clone()
                    })
                    .collect();
                assert!(
                    brackets("seed-extra-linear", Law::Residual, DECODE, &seeded, true).is_empty(),
                    "extra_linear_row_work hides under the legacy 123 insns/B allowance"
                );
                assert!(
                    !judge_calibrated("seed-extra-linear", &seeded, &envelopes).is_empty(),
                    "calibrated decoder envelope must refuse extra_linear_row_work"
                );
            }
        }
    }
    for (turn, name, changed, extra) in [
        (2usize, "notes-list-reply", true, None),
        (3usize, "notes-equal-reply", false, None),
        (
            7usize,
            "notes-save-and-refresh",
            true,
            Some(&br#"{"id":1,"title":"Note 1x"}"#[..]),
        ),
    ] {
        let envelopes: Vec<f64> = SIZES
            .iter()
            .map(|&n| {
                calibrate_list_decoder(
                    &notes,
                    &exact_core_cost::notes::list(n, false),
                    &exact_core_cost::notes::list(n, changed),
                    extra,
                )
            })
            .collect();
        if let Some(reads) = notes_reads.get(&turn) {
            failures.extend(judge_calibrated(name, reads, &envelopes));
        }
    }

    // Layout-only readings (LLP 1190 C9): bracket `LayoutDriver::flush` directly via
    // `Links::layout` on a same-height title edit in Rows and Notes at all four sizes, and
    // verify that a seeded defect (`same_height_title_dirties_list`) is refused.
    fn layout_cheapest(mut run: impl FnMut() -> u64) -> f64 {
        let mut best = u64::MAX;
        for iter in 0..7 {
            let v = run();
            if iter >= 2 {
                best = best.min(v);
            }
        }
        best as f64
    }
    let rows_title_layout: Vec<f64> = SIZES
        .iter()
        .map(|&n| {
            layout_cheapest(|| {
                let mut calls = 0usize;
                let mut got = 0u64;
                let e = product::rows::core_with_layout(&rows, rows_layout::<false>);
                rows_op_with(
                    e,
                    n,
                    Op::One(n / 2),
                    |_| {
                        if calls == 0 {
                            exact_core_cost::calibrate::start_layout_capture();
                        } else {
                            got = exact_core_cost::calibrate::stop_layout_capture();
                        }
                        calls += 1;
                    },
                    &Options {
                        frames: false,
                        ..Options::default()
                    },
                );
                got
            })
        })
        .collect();
    failures.extend(judge_layout_only("rows-title-edit", &rows_title_layout));

    let notes_title_layout: Vec<f64> = SIZES
        .iter()
        .map(|&n| {
            layout_cheapest(|| {
                let mut calls = 0usize;
                let mut got = 0u64;
                let e = product::notes::core_with_layout(&notes, notes_layout::<false>);
                exact_core_cost::drive::notes_reply(e, n, |_| {
                    if calls == 0 {
                        exact_core_cost::calibrate::start_layout_capture();
                    } else {
                        got = exact_core_cost::calibrate::stop_layout_capture();
                    }
                    calls += 1;
                });
                got
            })
        })
        .collect();
    failures.extend(judge_layout_only("notes-title-edit", &notes_title_layout));

    // Seeded layout defect: dirtying every row's text on a same-height title edit must
    // fail the 1.25x layout-only flat law.
    let seeded_layout: Vec<f64> = [10usize, 100, 1_000, 1_000]
        .iter()
        .map(|&n| {
            let mut calls = 0usize;
            let mut got = 0u64;
            let e = product::rows::core_with_layout(&rows, rows_layout::<true>);
            rows_op_with(
                e,
                n,
                Op::One(n / 2),
                |_| {
                    if calls == 0 {
                        exact_core_cost::calibrate::start_layout_capture();
                    } else {
                        got = exact_core_cost::calibrate::stop_layout_capture();
                    }
                    calls += 1;
                },
                &Options {
                    frames: false,
                    ..Options::default()
                },
            );
            got as f64
        })
        .collect();
    assert!(
        !judge_layout_only("seed-same-height-dirties-list", &seeded_layout).is_empty(),
        "layout-only flat law must refuse same_height_title_dirties_list"
    );

    // Virtualized Rows window exchange (LLP 1190 C9, E18): one 24 px scroll step in the
    // middle of a 96 px port over 24 px rows exchanges one row at each edge with flat cost
    // across 100, 1,000 and 10,000 rows.
    let exchange_sizes = [100usize, 1_000, 10_000];
    let exchange_reads: Vec<Reading> = exchange_sizes
        .iter()
        .map(|&n| {
            cheapest(|| {
                let e = product::window::core(&window);
                exact_core_cost::drive::window_exchange_op(e, n, &blocked())
            })
        })
        .collect();
    for (&n, r) in exchange_sizes.iter().zip(&exchange_reads) {
        println!(
            "WINDOW_EXCHANGE n={n} work={} input={} ack={} rev={}",
            r.work as u64, r.input as u64, r.acknowledge as u64, r.revisions as u64
        );
    }
    let exchange_whole: Vec<f64> = exchange_reads.iter().map(|r| r.work).collect();
    for i in 0..exchange_whole.len() - 1 {
        let g = exchange_whole[i + 1] / exchange_whole[i];
        if let Err(why) = law(g, 1.25, None) {
            failures.push(format!(
                "window-exchange whole {} -> {}: {why}",
                exchange_sizes[i],
                exchange_sizes[i + 1]
            ));
        }
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
