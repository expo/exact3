//! LLP 1190 C9's cost laws on the core as its product links it, at 10 and 10,000 rows in
//! retired instructions, through `engine/cost`'s law: a flat operation costs at most 1.25
//! times as much at 10,000 rows as at 10 (a reply after the per-byte decoder allowance
//! `engine/cost` declares), and a bulk one at most 12 times per tenfold. Every law is read
//! and every failure reported. The current engine's press is the control leg: the same
//! reading of it must hold the flat law, or the instrument is refused.
#[path = "../../cost/src/resident.rs"]
mod resident;

use exact_core_cost::drive::{minima, rows_op_with, total, Op, Options};
use exact_core_cost::*;
use exact_engine_cost::{law, Sample};

/// `engine/cost`'s declared decoder allowance for Rows, instructions per body byte.
const DECODE: f64 = 123.;
const FLAT: f64 = 1.25;
const BULK: f64 = 12. * 12. * 12.;
const SIZES: [usize; 2] = [10, 10_000];

fn none<E>(_: &E) {}

fn cheapest(mut reading: impl FnMut() -> Sample) -> (f64, usize) {
    let v: Vec<Sample> = (0..7).map(|_| reading()).skip(2).collect();
    (total(&minima(&v)) as f64, v[0].body_bytes)
}

/// The ratio from the first size to the last, a reply's after its decoder allowance.
fn ratio(op: Op, mut at: impl FnMut(usize) -> (f64, usize)) -> f64 {
    let [small, large] = SIZES.map(|n| at(n));
    let residual = |(work, bytes): (f64, usize)| (work - DECODE * bytes as f64).max(1.);
    match op {
        Op::One(_) | Op::Equal => residual(large) / residual(small),
        _ => large.0 / small.0,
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
    let control = ratio(Op::Press(0), |n| {
        let plan = product::rows::BYTES;
        cheapest(|| rows_op_with(interim(plan), n, Op::Press(0), none, &Options::default()))
    });
    law(control, FLAT, None).unwrap_or_else(|why| panic!("the control leg fails: {why}"));
    println!("LAW current press {control}");
    let mut failures = vec![];
    for (op, bound) in [
        (Op::Press(0), FLAT),
        (Op::One(0), FLAT),
        (Op::Equal, FLAT),
        (Op::Scroll, FLAT),
        (Op::All, BULK),
        (Op::Insert(0), BULK),
        (Op::Move, BULK),
    ] {
        let r = ratio(op, |n| {
            let o = Options::default();
            cheapest(|| match op {
                Op::Scroll => rows_op_with(product::scroll::core(&scroll), n, op, none, &o),
                _ => rows_op_with(product::rows::core(&rows), n, op, none, &o),
            })
        });
        let name = op.name(10);
        println!("LAW core {name} {r} bound {bound}");
        if let Err(why) = law(r, bound, None) {
            failures.push(format!("{name}: {why}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
