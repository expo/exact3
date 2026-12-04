//! W9 merge-yield gate measurement over `(CoreSession, AbstractActor, DurabilitySnapshot)`
//! (LLP 1201 D3, Slice S3).
//!
//! Compares `Merge::Path` against `Merge::ExactState` keyed on `CoreSession::canonical_state()`
//! (`semantic_digest`), abstract actor state, and `store/memory`'s `DurabilitySnapshot`.
#![forbid(unsafe_code)]

use exact_core::CoreSession;
use exact_explore_fault_api::{SimEvent, StoreFaultKind};
use exact_store_api::{Batch, Bound, Durability, Operation, Range, Store, StoreDirectory};
use exact_store_memory::Directories;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct JointKey {
    core_semantic_digest: u128,
    actor_filter: String,
    actor_sort_asc: bool,
    actor_next_op_id: u64,
    store_live: BTreeMap<Vec<u8>, Vec<u8>>,
    store_durable: BTreeMap<Vec<u8>, Vec<u8>>,
    store_pending_relaxed: usize,
}

struct WalkReading {
    path_states: usize,
    exact_states: usize,
    unique_keys: usize,
    merge_yield_pct: f64,
    defects_path: usize,
    defects_exact: usize,
}

/// Replay a prefix of `SimEvent`s from a clean `(CoreSession, AbstractActor, Directories)`
/// state, returning the joint canonical key and whether a seeded defect fired.
fn eval_schedule(
    events: &[SimEvent],
    include_monotone_op_id: bool,
    seed_relaxed_loss_bug: bool,
) -> (JointKey, bool) {
    let dirs = Directories::default();
    let store_path = Path::new("w9/actor");
    let mut epoch = 1u64;
    let mut store = dirs.open(store_path, epoch).expect("open store");
    let mut core = CoreSession::new(1);
    let label_slot = core
        .turn(|t| t.create_text("filter=all;sort=asc;rows=0"))
        .expect("boot");

    let mut filter = String::from("all");
    let mut sort_asc = true;
    let mut next_op_id = 0u64;
    let mut expected_durable: BTreeMap<String, String> = BTreeMap::new();
    let mut defect = false;

    for ev in events {
        match ev {
            SimEvent::UiInput { target, action } => match target.as_str() {
                "filter" => filter = action.clone(),
                "toggle-sort" => sort_asc = !sort_asc,
                "refresh" => {}
                "write-strict" => {
                    next_op_id += 1;
                    let key = format!("k/{action}");
                    let val = format!("v/{action}");
                    let batch = Batch::new([Operation::Put(
                        key.as_bytes().to_vec(),
                        val.as_bytes().to_vec(),
                    )])
                    .expect("strict batch");
                    store
                        .commit(&batch, Durability::Strict)
                        .expect("strict commit");
                    expected_durable.insert(key, val);
                }
                "write-relaxed" => {
                    next_op_id += 1;
                    let key = format!("r/{action}");
                    let val = format!("v/{action}");
                    let batch = Batch::new([Operation::Put(
                        key.as_bytes().to_vec(),
                        val.as_bytes().to_vec(),
                    )])
                    .expect("relaxed batch");
                    store
                        .commit(&batch, Durability::Relaxed)
                        .expect("relaxed commit");
                    if seed_relaxed_loss_bug {
                        // Seeded bug: actor mistakenly treats a relaxed write as durable.
                        expected_durable.insert(key, val);
                    }
                }
                _ => {}
            },
            SimEvent::StoreFault {
                fault:
                    StoreFaultKind::Crash {
                        keep_relaxed_prefix,
                    },
            } => {
                dirs.close(store).expect("close before crash");
                dirs.crash(store_path, usize::from(*keep_relaxed_prefix))
                    .expect("crash store");
                epoch += 1;
                store = dirs.open(store_path, epoch).expect("reopen after crash");
                for (k, v) in &expected_durable {
                    if store.get(k.as_bytes()).expect("get").as_deref() != Some(v.as_bytes()) {
                        defect = true;
                    }
                }
            }
            _ => {}
        }

        // Materialize observable UI into `CoreSession`.
        let confirmed_len = count_live_rows(&store);
        let rendered = format!(
            "filter={filter};sort={};rows={confirmed_len}",
            if sort_asc { "asc" } else { "desc" },
        );
        core.turn(|t| t.set_text(label_slot, &rendered))
            .expect("render");
    }

    let core_state = core.canonical_state().expect("debug canonical projection");
    let durability = dirs.snapshot(store_path).expect("snapshot");

    let key = JointKey {
        core_semantic_digest: core_state.semantic_digest,
        actor_filter: filter,
        actor_sort_asc: sort_asc,
        actor_next_op_id: if include_monotone_op_id {
            next_op_id
        } else {
            0
        },
        store_live: durability.live,
        store_durable: durability.durable,
        store_pending_relaxed: durability.pending_relaxed,
    };
    (key, defect)
}

fn count_live_rows(store: &impl Store) -> usize {
    let mut count = 0usize;
    let range = Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: 1024,
        reverse: false,
    };
    store
        .range(range, &mut |_, _| {
            count += 1;
            true
        })
        .expect("range");
    count
}

fn measure_bfs(
    alphabet: &[SimEvent],
    max_depth: usize,
    include_monotone_op_id: bool,
    seed_relaxed_loss_bug: bool,
) -> WalkReading {
    // 1. Merge::Path walk (no deduplication).
    let mut path_states = 0usize;
    let mut defects_path = 0usize;
    let mut path_queue: VecDeque<Vec<SimEvent>> = VecDeque::new();
    path_queue.push_back(Vec::new());
    while let Some(prefix) = path_queue.pop_front() {
        let (_key, defect) = eval_schedule(&prefix, include_monotone_op_id, seed_relaxed_loss_bug);
        path_states += 1;
        if defect {
            defects_path += 1;
        }
        if prefix.len() < max_depth {
            for ev in alphabet {
                let mut next = prefix.clone();
                next.push(ev.clone());
                path_queue.push_back(next);
            }
        }
    }

    // 2. Merge::ExactState walk (prune previously seen `JointKey`).
    let mut exact_states = 0usize;
    let mut defects_exact = 0usize;
    let mut seen: BTreeSet<JointKey> = BTreeSet::new();
    let mut exact_queue: VecDeque<Vec<SimEvent>> = VecDeque::new();
    exact_queue.push_back(Vec::new());
    while let Some(prefix) = exact_queue.pop_front() {
        let (key, defect) = eval_schedule(&prefix, include_monotone_op_id, seed_relaxed_loss_bug);
        exact_states += 1;
        if defect {
            defects_exact += 1;
        }
        if !seen.insert(key) {
            continue;
        }
        if prefix.len() < max_depth {
            for ev in alphabet {
                let mut next = prefix.clone();
                next.push(ev.clone());
                exact_queue.push_back(next);
            }
        }
    }

    let merge_yield_pct = if path_states == 0 {
        0.0
    } else {
        (1.0 - (exact_states as f64 / path_states as f64)) * 100.0
    };

    WalkReading {
        path_states,
        exact_states,
        unique_keys: seen.len(),
        merge_yield_pct,
        defects_path,
        defects_exact,
    }
}

#[test]
fn w9_merge_yield_measurement_across_ui_and_stateful_actor_workloads() {
    // Workload A: Commuting / idempotent UI controls over a read-only store (depth 5, 4 actions).
    let ui_alphabet = vec![
        SimEvent::UiInput {
            target: "filter".into(),
            action: "all".into(),
        },
        SimEvent::UiInput {
            target: "filter".into(),
            action: "open".into(),
        },
        SimEvent::UiInput {
            target: "toggle-sort".into(),
            action: "flip".into(),
        },
        SimEvent::UiInput {
            target: "refresh".into(),
            action: "now".into(),
        },
    ];
    let reading_ui = measure_bfs(&ui_alphabet, 4, false, false);
    eprintln!(
        "W9 Workload A (commuting UI, depth=4): path_states={} exact_states={} unique_keys={} merge_yield={:.1}%",
        reading_ui.path_states,
        reading_ui.exact_states,
        reading_ui.unique_keys,
        reading_ui.merge_yield_pct
    );
    assert_eq!(reading_ui.path_states, 341);
    assert_eq!(reading_ui.unique_keys, 4);
    assert!(
        reading_ui.merge_yield_pct >= 90.0,
        "commuting UI should achieve >=90% merge yield, got {:.1}%",
        reading_ui.merge_yield_pct
    );

    // Workload B1: Stateful actor with strict/relaxed writes + crash/reopen, WITHOUT monotone op_id.
    let store_alphabet = vec![
        SimEvent::UiInput {
            target: "write-strict".into(),
            action: "a".into(),
        },
        SimEvent::UiInput {
            target: "write-relaxed".into(),
            action: "b".into(),
        },
        SimEvent::StoreFault {
            fault: StoreFaultKind::Crash {
                keep_relaxed_prefix: 0,
            },
        },
        SimEvent::UiInput {
            target: "toggle-sort".into(),
            action: "flip".into(),
        },
    ];
    let reading_idempotent_store = measure_bfs(&store_alphabet, 4, false, false);
    eprintln!(
        "W9 Workload B1 (store + crash, no monotone op_id, depth=4): path_states={} exact_states={} unique_keys={} merge_yield={:.1}%",
        reading_idempotent_store.path_states,
        reading_idempotent_store.exact_states,
        reading_idempotent_store.unique_keys,
        reading_idempotent_store.merge_yield_pct
    );
    assert!(
        reading_idempotent_store.merge_yield_pct >= 70.0,
        "non-monotone store + crash should achieve >=70% merge yield, got {:.1}%",
        reading_idempotent_store.merge_yield_pct
    );

    // Workload B2: Same workload WITH a monotone `next_op_id` counter (typical outbox actor).
    let reading_monotone = measure_bfs(&store_alphabet, 4, true, false);
    eprintln!(
        "W9 Workload B2 (store + crash, monotone op_id, depth=4): path_states={} exact_states={} unique_keys={} merge_yield={:.1}%",
        reading_monotone.path_states,
        reading_monotone.exact_states,
        reading_monotone.unique_keys,
        reading_monotone.merge_yield_pct
    );
    assert!(
        reading_monotone.merge_yield_pct < reading_idempotent_store.merge_yield_pct,
        "monotone op_id must measurably lower merge yield ({:.1}% vs {:.1}%)",
        reading_monotone.merge_yield_pct,
        reading_idempotent_store.merge_yield_pct
    );

    // Workload C: Seeded durability bug (relaxed write treated as durable) is caught by BOTH
    // Merge::Path and Merge::ExactState, with Merge::ExactState exploring strictly fewer states.
    let reading_defect = measure_bfs(&store_alphabet, 3, false, true);
    eprintln!(
        "W9 Workload C (seeded relaxed-crash defect, depth=3): path_states={} exact_states={} defects_path={} defects_exact={}",
        reading_defect.path_states,
        reading_defect.exact_states,
        reading_defect.defects_path,
        reading_defect.defects_exact
    );
    assert!(reading_defect.defects_path > 0);
    assert!(reading_defect.defects_exact > 0);
    assert!(reading_defect.exact_states < reading_defect.path_states);
}
