//! `1190/bounded-turns` (LLP 1190 C4): bounded retirement of a release owner and its job.
//!
//! `cost.turn-checkpoints` is closed: every poll of a core turn, every unmount step, and
//! every retirement step plus final owner drop is held directly to `BOUND` (1,000,000
//! retired instructions) with zero held exceptions.
use super::*;
use exact_layout::{
    Available, ConstraintSpace, DeterministicShaper, EnvRevision, LayoutReleases, LayoutUnit,
    LiveJob, Poll, Shaper, SimpleTree, SolverRegistry,
};

/// The row of `engine/core-plan/tests/awaited.tsv` that held `1190/bounded-turns` before
/// resumable turns and `Engine::retire_step` closed it.
pub(super) const ROW: &str = "cost.turn-checkpoints";
/// Noise tolerance kept for the unit check of `verdict`.
const NOISE: f64 = 0.05;

/// Whether the awaited record still holds `cost.turn-checkpoints` (must be `false`).
pub(super) fn stands() -> bool {
    let table = include_str!("../../../core-plan/tests/awaited.tsv");
    table.lines().any(|l| l.split('\t').next() == Some(ROW))
}

/// What the readings and their entries do not agree on.
pub(super) fn verdict(readings: &[(String, u64)], held: &[(&str, u64)], row: bool) -> Vec<String> {
    let mut failures = vec![];
    let entry = |name: &str| held.iter().find(|(n, _)| *n == name).map(|e| e.1);
    for (name, reading) in readings {
        let recorded = entry(name).filter(|_| row);
        match recorded {
            _ if *reading <= BOUND => (),
            None if row => failures.push(format!(
                "{name} reads {reading}, past the bound, and no entry names it"
            )),
            None => failures.push(format!("{name} reads {reading}, past the bound")),
            Some(was) if *reading as f64 > was as f64 * (1. + NOISE) => failures.push(format!(
                "{name} reads {reading}, more than {NOISE} above the {was} recorded"
            )),
            Some(_) => (),
        }
    }
    for (name, was) in held.iter().filter(|_| row) {
        match readings.iter().find(|(n, _)| n == name) {
            None => failures.push(format!("{name}, recorded at {was}, names no reading")),
            Some((_, reading)) if *reading <= BOUND => failures.push(format!(
                "{name} reads {reading} and meets the bound: delete its entry, and with the \
                 last entry the row {ROW}, which turns `1190/bounded-turns` over"
            )),
            Some(_) => (),
        }
    }
    failures
}

#[test]
fn a_held_reading_is_judged_by_its_entry_and_the_bound() {
    let read = |n: u64| vec![("list layout".to_string(), n)];
    let held: &[(&str, u64)] = &[("list layout", 2_000_000)];
    let refused = |readings: &[(String, u64)], held, row, why: &str| {
        let failures = verdict(readings, held, row);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].contains(why), "{failures:?}");
    };
    assert!(verdict(&read(2_000_000), held, true).is_empty());
    assert!(verdict(&read(1_500_000), held, true).is_empty());
    assert!(verdict(&read(2_100_000), held, true).is_empty());
    refused(&read(2_100_001), held, true, "above the 2000000 recorded");
    refused(&read(1_000_000), held, true, "meets the bound");
    refused(&read(1_000_001), &[], true, "no entry names it");
    refused(&[], held, true, "names no reading");
    // Without the row an entry excuses nothing, and a reading under the bound owes none.
    refused(&read(2_000_000), held, false, "past the bound");
    assert!(verdict(&read(1_000_000), held, false).is_empty());
    assert!(verdict(&read(1_000_000), &[], true).is_empty());
}

fn solvers() -> SolverRegistry {
    let mut r = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_flex::register_flex(&mut r);
    exact_layout_grid::register_grid(&mut r);
    r
}

fn space(width: i32) -> ConstraintSpace {
    ConstraintSpace::root(
        [
            Available::Definite(LayoutUnit::from_raw(width * 64)),
            Available::MaxContent,
        ],
        EnvRevision(1),
    )
}

/// The list laid out once in a job of `owner`, every shaping reply delivered.
fn laid_out<O: std::borrow::Borrow<LayoutReleases>>(job: &mut LiveJob<SimpleTree, O>) {
    loop {
        match job.step(&mut Budget::new(u32::MAX)) {
            Poll::Yielded => (),
            Poll::Done(_) => return,
            Poll::Refused(reason) => panic!("{reason:?}"),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
        }
    }
}

/// Retiring a 10,001-box list through its release owner — after normal job drop, after
/// panic unwind through the live job, and via `LayoutSession::retire` — keeps every
/// handoff, every release step, and the final owner drop under 1,000,000 instructions.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn an_owner_retires_in_bounded_steps() {
    assert!(!cfg!(debug_assertions));
    assert!(!stands(), "cost.turn-checkpoints is closed");
    let drain_owner = |owner: LayoutReleases, samples: &mut Vec<(u64, u64)>| {
        loop {
            let (done, cost, system) = counter::marked(|| owner.step(&mut Budget::new(1)));
            samples.push((cost.instructions, system));
            if done {
                break;
            }
        }
        let (_, cost, system) = counter::marked(|| drop(owner));
        samples.push((cost.instructions, system));
    };
    let queued = |unwind: bool| {
        let mut samples = vec![];
        let owner = LayoutReleases::default();
        let (data, root, solver) = build(Tree::List);
        let mut job = owner.job(1, 1, data, solvers());
        job.start(root, space(390), solver).unwrap();
        laid_out(&mut job);
        if unwind {
            let (_, cost, system) = counter::marked(|| {
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    let _job = job;
                    std::panic::resume_unwind(Box::new(()));
                }));
                assert!(res.is_err());
            });
            samples.push((cost.instructions, system));
        } else {
            let (_, cost, system) = counter::marked(|| drop(job));
            samples.push((cost.instructions, system));
        }
        drain_owner(owner, &mut samples);
        samples
    };
    let owned = || {
        let mut samples = vec![];
        let (data, root, solver) = build(Tree::List);
        let mut session = LayoutReleases::default().into_job(1, 1, data, solvers());
        session.start(root, space(390), solver).unwrap();
        laid_out(&mut session);
        let (owner, cost, system) = counter::marked(|| session.retire());
        samples.push((cost.instructions, system));
        drain_owner(owner, &mut samples);
        samples
    };
    let endings: [(&str, &dyn Fn() -> Vec<(u64, u64)>); 3] = [
        ("queued-owner", &|| queued(false)),
        ("unwind-owner", &|| queued(true)),
        ("owned-job-and-final-owner", &owned),
    ];
    let mut readings = vec![];
    for (name, ending) in endings {
        let passes: Vec<_> = (0..4).map(|_| ending()).collect();
        let (peak, raw, crossings) = judged(name, &passes);
        println!(
            "END list {name} {peak} raw {raw}, {crossings} readings past the bound raw in {} steps",
            passes[0].len()
        );
        readings.push((name.to_string(), peak));
    }
    let failures = verdict(&readings, &[], stands());
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
