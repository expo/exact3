//! Host-side foresight, butterfly divergence, retroactive tuning,
//! entity-carry rewind, retained-pose hitstop, and playable PNG moments
//! (LLP 1183.016, LLP 1183.018).
//!
//! Single-threaded CoW rollouts run between ticks on the simulation's owning
//! thread (`&mut Sim` / `&Checkpoint`) under explicit tick, fork-byte,
//! page-copy, and trace-sample budgets. On native targets,
//! [`rollout_branches_parallel`] fans independent branches across OS worker
//! threads via [`exact_game_core::FrozenSnapshot`] without sharing `!Send` `Rc`
//! storage across threads. Nothing calls `fork` inside `tick` (LLP 1183.003 T4).
#![forbid(unsafe_code)]

pub mod carry;
pub mod hitstop;
pub mod moment;

pub use carry::{CarryEnvelope, ScrubWindow};
pub use hitstop::HitstopPoseTracker;
pub use moment::{
    decode_playable_png, encode_playable_png, inject_moment_into_png, MomentRefusal,
    PlayableMoment, CHUNK_TYPE, MAX_MOMENT_BYTES,
};

use exact_game_core::{
    Checkpoint, Entity, ForkBudget, FrozenSnapshot, Game, InputEvent, Read, Sim, Tick, World,
};
use exact_game_math::Vec3;
use std::collections::BTreeMap;

/// Explicit resource bounds enforced across every foresight rollout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForesightBudget {
    pub branches: u32,
    pub horizon_ticks: u32,
    pub fork_bytes: u64,
    pub max_trace_samples: usize,
    pub max_pages_copied: u64,
}

impl Default for ForesightBudget {
    fn default() -> Self {
        Self {
            branches: 16,
            horizon_ticks: 90,
            fork_bytes: 2 * 1024 * 1024,
            max_trace_samples: 8192,
            max_pages_copied: 100_000,
        }
    }
}

/// One candidate input event applied during a foresight branch rollout.
#[derive(Clone, Debug, PartialEq)]
pub struct BranchInput {
    pub offset_tick: u32,
    pub event: InputEvent,
}

/// Sampled 3D position ribbon emitted for a host-side overlay pass (LLP 1183.008.021 L6).
#[derive(Clone, Debug, PartialEq)]
pub struct BranchTrace {
    pub branch_index: usize,
    pub samples: Vec<(Tick, Vec3)>,
    pub end_hash: u64,
    pub truncated: bool,
}

/// Result of a multi-branch precognition rollout.
#[derive(Clone, Debug)]
pub struct PrecognitionReport {
    pub branches: Vec<BranchTrace>,
    pub total_samples: usize,
    pub pages_copied: u64,
    pub truncated: bool,
}

/// Rolls out up to `budget.branches` candidate input schedules sequentially on
/// `&mut Sim` between ticks, sampling `sample_pos` each tick into host-side
/// trajectory ribbons. Leaves `sim` bit-unchanged.
pub fn rollout_branches(
    sim: &mut Sim,
    candidates: &[Vec<BranchInput>],
    budget: ForesightBudget,
    mut sample_pos: impl FnMut(&Read<'_>) -> Option<Vec3>,
) -> Result<PrecognitionReport, String> {
    let branch_cap = candidates.len().min(budget.branches as usize);
    let mut branches = Vec::with_capacity(branch_cap);
    let mut total_samples = 0usize;
    let mut pages_copied = 0u64;
    let mut any_truncated = candidates.len() > branch_cap;
    let fork_budget = ForkBudget {
        ticks: u64::from(budget.horizon_ticks) + 1,
        bytes: budget.fork_bytes,
    };

    for (branch_index, schedule) in candidates.iter().take(branch_cap).enumerate() {
        let mut child = sim
            .fork(fork_budget)
            .map_err(|e| format!("foresight fork refused: {e}"))?;
        let mut sorted = schedule.clone();
        sorted.sort_by_key(|b| b.offset_tick);
        let mut idx = 0usize;
        let mut samples = Vec::new();
        let mut branch_truncated = false;

        let before_pages = child.pages_copied();

        for step in 0..budget.horizon_ticks {
            if total_samples >= budget.max_trace_samples || pages_copied >= budget.max_pages_copied
            {
                branch_truncated = true;
                any_truncated = true;
                break;
            }
            while idx < sorted.len() && sorted[idx].offset_tick <= step {
                child
                    .input(sorted[idx].event.clone())
                    .map_err(|e| format!("foresight input refused: {e}"))?;
                idx += 1;
            }
            child.step(1);
            if let Some(pos) = sample_pos(&child.world()) {
                samples.push((child.tick(), pos));
                total_samples += 1;
            }
            let copied_now = child.pages_copied().saturating_sub(before_pages);
            if pages_copied.saturating_add(copied_now) > budget.max_pages_copied {
                branch_truncated = true;
                any_truncated = true;
                break;
            }
        }

        pages_copied =
            pages_copied.saturating_add(child.pages_copied().saturating_sub(before_pages));

        branches.push(BranchTrace {
            branch_index,
            samples,
            end_hash: child.hash(),
            truncated: branch_truncated,
        });
    }

    Ok(PrecognitionReport {
        branches,
        total_samples,
        pages_copied,
        truncated: any_truncated,
    })
}

/// Multi-core counterpart to [`rollout_branches`] over a `Send + Sync`
/// [`FrozenSnapshot`] (LLP 1183.018 F3).
///
/// Each worker thread opens one local parent [`Sim`] from `snapshot` and forks
/// its assigned branches under `ForkBudget`. Deterministic per-branch sample
/// and page-copy caps prevent thread-scheduling nondeterminism; when budgets
/// do not truncate mid-sequence, `(branch_index, samples, end_hash)` match
/// single-threaded [`rollout_branches`] bit-for-bit.
#[cfg(not(target_arch = "wasm32"))]
pub fn rollout_branches_parallel<G: Game>(
    snapshot: &FrozenSnapshot,
    candidates: &[Vec<BranchInput>],
    budget: ForesightBudget,
    threads: usize,
    sample_pos: &(impl Fn(&Read<'_>) -> Option<Vec3> + Sync),
) -> Result<PrecognitionReport, String> {
    let branch_cap = candidates.len().min(budget.branches as usize);
    let any_truncated = candidates.len() > branch_cap;
    if branch_cap == 0 {
        return Ok(PrecognitionReport {
            branches: Vec::new(),
            total_samples: 0,
            pages_copied: 0,
            truncated: any_truncated,
        });
    }
    let worker_count = threads.max(1).min(branch_cap);
    let fork_budget = ForkBudget {
        ticks: u64::from(budget.horizon_ticks) + 1,
        bytes: budget.fork_bytes,
    };

    let mut worker_results: Vec<Result<Vec<(BranchTrace, u64)>, String>> =
        std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(worker_count);
            for worker_idx in 0..worker_count {
                handles.push(s.spawn(move || -> Result<Vec<(BranchTrace, u64)>, String> {
                    let mut parent = snapshot
                        .open::<G>()
                        .map_err(|e| format!("foresight snapshot open refused: {e}"))?;
                    let mut out = Vec::new();
                    for branch_index in (worker_idx..branch_cap).step_by(worker_count) {
                        let schedule = &candidates[branch_index];
                        let sample_cap = (budget.max_trace_samples / branch_cap)
                            + usize::from(branch_index < budget.max_trace_samples % branch_cap);
                        let page_cap = (budget.max_pages_copied / branch_cap as u64)
                            + u64::from(
                                (branch_index as u64) < budget.max_pages_copied % branch_cap as u64,
                            );

                        let mut child = parent
                            .fork(fork_budget)
                            .map_err(|e| format!("foresight fork refused: {e}"))?;
                        let mut sorted = schedule.clone();
                        sorted.sort_by_key(|b| b.offset_tick);
                        let mut idx = 0usize;
                        let mut samples = Vec::new();
                        let mut branch_truncated = false;

                        let before_pages = child.pages_copied();

                        for step in 0..budget.horizon_ticks {
                            let copied_before = child.pages_copied().saturating_sub(before_pages);

                            if samples.len() >= sample_cap || copied_before >= page_cap {
                                branch_truncated = true;
                                break;
                            }
                            while idx < sorted.len() && sorted[idx].offset_tick <= step {
                                child
                                    .input(sorted[idx].event.clone())
                                    .map_err(|e| format!("foresight input refused: {e}"))?;
                                idx += 1;
                            }
                            child.step(1);
                            if let Some(pos) = sample_pos(&child.world()) {
                                samples.push((child.tick(), pos));
                            }
                            let copied_now = child.pages_copied().saturating_sub(before_pages);
                            if copied_now > page_cap {
                                branch_truncated = true;
                                break;
                            }
                        }

                        let branch_pages = child.pages_copied().saturating_sub(before_pages);

                        out.push((
                            BranchTrace {
                                branch_index,
                                samples,
                                end_hash: child.hash(),
                                truncated: branch_truncated,
                            },
                            branch_pages,
                        ));
                    }
                    Ok(out)
                }));
            }
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });

    let mut pairs = Vec::with_capacity(branch_cap);
    for res in worker_results.drain(..) {
        pairs.extend(res?);
    }
    pairs.sort_by_key(|(trace, _)| trace.branch_index);
    let mut branches = Vec::with_capacity(branch_cap);
    let mut total_samples = 0usize;
    let mut pages_copied = 0u64;
    let mut truncated = any_truncated;
    for (trace, pages) in pairs {
        total_samples += trace.samples.len();
        pages_copied = pages_copied.saturating_add(pages);
        truncated |= trace.truncated;
        branches.push(trace);
    }
    Ok(PrecognitionReport {
        branches,
        total_samples,
        pages_copied,
        truncated,
    })
}

/// Result of re-running a past input window under an edited parameter set
/// ("Retroactive Tuning").
#[derive(Clone, Debug, PartialEq)]
pub struct RetroactiveDiff {
    pub original_ribbon: Vec<(Tick, Vec3)>,
    pub tuned_ribbon: Vec<(Tick, Vec3)>,
    /// Earliest tick where the tuned world's state hash differed from the original.
    pub first_divergent_tick: Option<Tick>,
}

/// Replays `recorded_inputs` from `ancestor` twice: once unmodified and once
/// after applying `apply_tuning` via `Sim::edit`, returning both ribbons and the
/// exact tick where the two histories first diverged.
pub fn retroactive_rerun(
    ancestor: &Checkpoint,
    recorded_inputs: &[BranchInput],
    horizon_ticks: u32,
    mut apply_tuning: impl FnMut(&mut World),
    mut sample_pos: impl FnMut(&Read<'_>) -> Option<Vec3>,
) -> Result<RetroactiveDiff, String> {
    let mut sorted = recorded_inputs.to_vec();
    sorted.sort_by_key(|b| b.offset_tick);

    let mut orig = ancestor.open();
    let mut tuned = ancestor.open();
    tuned.edit(&mut apply_tuning);

    let mut original_ribbon = Vec::with_capacity(horizon_ticks as usize);
    let mut tuned_ribbon = Vec::with_capacity(horizon_ticks as usize);
    let mut first_divergent_tick = None;
    let mut idx = 0usize;

    for step in 0..horizon_ticks {
        while idx < sorted.len() && sorted[idx].offset_tick <= step {
            orig.input(sorted[idx].event.clone())
                .map_err(|e| format!("orig input refused: {e}"))?;
            tuned
                .input(sorted[idx].event.clone())
                .map_err(|e| format!("tuned input refused: {e}"))?;
            idx += 1;
        }
        orig.step(1);
        tuned.step(1);
        if first_divergent_tick.is_none() && orig.hash() != tuned.hash() {
            first_divergent_tick = Some(orig.tick());
        }
        if let Some(p) = sample_pos(&orig.world()) {
            original_ribbon.push((orig.tick(), p));
        }
        if let Some(p) = sample_pos(&tuned.world()) {
            tuned_ribbon.push((tuned.tick(), p));
        }
    }

    Ok(RetroactiveDiff {
        original_ribbon,
        tuned_ribbon,
        first_divergent_tick,
    })
}

/// Earliest tick where one entity's observed saved state differed between two
/// parallel forks ("Butterfly View").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntityDivergence {
    pub entity: Entity,
    pub first_tick: Tick,
}

/// Steps two forks opened from `base` tick-by-tick over `horizon_ticks` —
/// applying `perturb_b` to branch B — and records each entity's earliest tick
/// where `observe_entity` returned different canonical values.
///
/// Compares actual observed values rather than page-pointer inequality so moving
/// physics bodies that copy pages on both branches never produce false positives.
pub fn butterfly_divergence<V: PartialEq>(
    base: &Checkpoint,
    horizon_ticks: u32,
    mut perturb_b: impl FnMut(&mut Sim),
    mut observe_entities: impl FnMut(&Read<'_>) -> Vec<(Entity, V)>,
) -> Vec<EntityDivergence> {
    let mut a = base.open();
    let mut b = base.open();
    perturb_b(&mut b);

    let mut first_diff: BTreeMap<Entity, Tick> = BTreeMap::new();
    for _ in 0..horizon_ticks {
        a.step(1);
        b.step(1);
        let tick = a.tick();
        if a.hash() == b.hash() {
            continue;
        }
        let obs_a = observe_entities(&a.world());
        let obs_b = observe_entities(&b.world());
        let mut map_b: BTreeMap<Entity, V> = obs_b.into_iter().collect();
        for (entity, val_a) in obs_a {
            if first_diff.contains_key(&entity) {
                continue;
            }
            match map_b.remove(&entity) {
                Some(val_b) if val_b == val_a => {}
                _ => {
                    first_diff.insert(entity, tick);
                }
            }
        }
        for (entity, _) in map_b {
            first_diff.entry(entity).or_insert(tick);
        }
    }

    let mut out: Vec<EntityDivergence> = first_diff
        .into_iter()
        .map(|(entity, first_tick)| EntityDivergence { entity, first_tick })
        .collect();
    out.sort_by_key(|d| (d.first_tick.0, d.entity));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_game_core::{components, Data, Game, Identity, Input, Registration};

    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    struct Mover {
        x: f32,
        vx: f32,
    }
    components! { saved: [Mover] }

    struct LineGame;
    impl Game for LineGame {
        type Args = ();
        fn registration() -> Registration {
            Registration::new().list(list())
        }
        fn setup(w: &mut World, _: &()) {
            w.spawn(Mover { x: 0.0, vx: 1.0 });
            w.spawn(Mover { x: 10.0, vx: 2.0 });
        }
        fn tick(w: &mut World, _: &Input, _: &()) {
            let dt = w.dt();
            for (_, mut m) in w.query::<&mut Mover>().iter() {
                m.x += m.vx * dt;
            }
        }
    }

    #[test]
    fn butterfly_ignores_identical_moving_bodies_and_pinpoints_perturbed_entity() {
        let mut sim = Sim::new::<LineGame>((), 1, Identity::default()).unwrap();
        let ckpt = sim.checkpoint();
        let entities: Vec<Entity> = sim
            .world()
            .query::<&Mover>()
            .iter()
            .map(|(e, _)| e)
            .collect();
        assert_eq!(entities.len(), 2);
        let first_e = entities[0];

        // Both entities move every tick (so both copy pages on both branches!),
        // yet only first_e's velocity is perturbed in branch B.
        let diffs = butterfly_divergence(
            &ckpt,
            10,
            |b| {
                b.edit(|w| {
                    w.insert(first_e, Mover { x: 0.0, vx: 3.0 });
                });
            },
            |r| {
                r.query::<&Mover>()
                    .iter()
                    .map(|(e, m)| (e, m.x.to_bits()))
                    .collect()
            },
        );
        assert_eq!(
            diffs.len(),
            1,
            "unperturbed moving body must not report divergence"
        );
        assert_eq!(diffs[0].entity, first_e);
        assert_eq!(diffs[0].first_tick, Tick(1));
    }

    #[test]
    fn retroactive_rerun_tracks_tuned_trajectory_and_divergence_tick() {
        let mut sim = Sim::new::<LineGame>((), 1, Identity::default()).unwrap();
        let ckpt = sim.checkpoint();
        let first_e = sim.world().query::<&Mover>().iter().next().unwrap().0;

        let diff = retroactive_rerun(
            &ckpt,
            &[],
            12,
            |w| {
                w.insert(first_e, Mover { x: 0.0, vx: 5.0 });
            },
            |r| r.get::<Mover>(first_e).map(|m| Vec3::new(m.x, 0.0, 0.0)),
        )
        .unwrap();
        assert_eq!(diff.first_divergent_tick, Some(Tick(1)));
        assert!(
            diff.tuned_ribbon.last().unwrap().1.x > diff.original_ribbon.last().unwrap().1.x * 4.0
        );
    }

    #[test]
    fn rollout_enforces_sample_budget_and_preserves_parent_hash() {
        let mut sim = Sim::new::<LineGame>((), 1, Identity::default()).unwrap();
        let before = sim.hash();
        let budget = ForesightBudget {
            branches: 2,
            horizon_ticks: 20,
            max_trace_samples: 10,
            ..ForesightBudget::default()
        };
        let report = rollout_branches(&mut sim, &[vec![], vec![], vec![]], budget, |r| {
            r.query::<&Mover>()
                .iter()
                .next()
                .map(|(_, m)| Vec3::new(m.x, 0.0, 0.0))
        })
        .unwrap();
        assert!(report.truncated);
        assert_eq!(report.total_samples, 10);
        assert_eq!(sim.hash(), before);
    }

    #[test]
    fn rollout_enforces_page_copy_budget_sequential_and_parallel() {
        let mut sim = Sim::new::<LineGame>((), 1, Identity::default()).unwrap();
        let before = sim.hash();
        let candidates = vec![vec![], vec![], vec![]];
        let budget = ForesightBudget {
            branches: 3,
            horizon_ticks: 12,
            max_pages_copied: 1,
            ..ForesightBudget::default()
        };
        let sample = |r: &Read<'_>| {
            r.query::<&Mover>()
                .iter()
                .next()
                .map(|(_, m)| Vec3::new(m.x, 0.0, 0.0))
        };

        // Sequential rollout: branch 0 copies the shared Mover page on tick 1 and completes
        // its 12 ticks (1 page copied); branches 1 and 2 stop immediately because the
        // accumulated page-copy budget of 1 is exhausted.
        let seq = rollout_branches(&mut sim, &candidates, budget, sample).unwrap();
        assert!(seq.truncated);
        assert_eq!(seq.pages_copied, 1);
        assert_eq!(seq.total_samples, 12);
        assert_eq!(seq.branches.len(), 3);
        assert!(!seq.branches[0].truncated);
        assert_eq!(seq.branches[0].samples.len(), 12);
        assert!(seq.branches[1].truncated);
        assert_eq!(seq.branches[1].samples.len(), 0);
        assert!(seq.branches[2].truncated);
        assert_eq!(seq.branches[2].samples.len(), 0);
        assert_eq!(sim.hash(), before);

        // Parallel rollout: branch 0 gets page_cap = 1 (copies its shared Mover page on tick 1
        // and stops before tick 2 because copied_before >= page_cap); branches 1 and 2 get
        // page_cap = 0 and truncate immediately with 0 samples.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let snapshot = sim.freeze();
            for threads in [1, 2, 4] {
                let par = rollout_branches_parallel::<LineGame>(
                    &snapshot,
                    &candidates,
                    budget,
                    threads,
                    &sample,
                )
                .unwrap();
                assert!(par.truncated);
                assert_eq!(par.pages_copied, 1);
                assert_eq!(par.total_samples, 1);
                assert_eq!(par.branches.len(), 3);
                assert!(par.branches[0].truncated);
                assert_eq!(par.branches[0].samples.len(), 1);
                assert!(par.branches[1].truncated);
                assert_eq!(par.branches[1].samples.len(), 0);
                assert!(par.branches[2].truncated);
                assert_eq!(par.branches[2].samples.len(), 0);
            }
        }
    }
}
