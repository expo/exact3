//! End-to-end S2 vertical deterministic simulation slice (LLP 1201 D3–D5):
//! drives `exact_collection::Engine` over the durability-honest `exact_store_memory`
//! double using `SimEvent` schedules, deterministic shrinking, and provenance receipts.
#![forbid(unsafe_code)]

use exact_collection::Engine;
use exact_collection_api::{
    ApplyReply, Batch, Collection, CollectionId, Delta, DeltaEdit, Descriptor, Durability, Field,
    Holding, Projection, Row, Scalar, Source, SourceId, SourceState, Value,
};
use exact_explore_fault_api::{FaultPlan, ScheduleTrace, SimEvent, StoreFaultKind};
use exact_session_verify_api::{
    ActorLanguage, ActorProvenance, Claim, CoverageOutcome, EffectTier, Evidence, ExecutionOutcome,
    Fact, GeometryOracle, JsEngineKind, JsTarget, Merge, Provenance, Receipt, RustArtifactKind,
    RustTarget, StorageModelKind, UiEngineKind, Walked,
};
use exact_store_api::StoreDirectory;
use exact_store_memory::Directories;
use std::collections::BTreeMap;
use std::path::Path;

const NOTES: CollectionId = 1;
const SOURCE: SourceId = 1;

const FIELDS: &[Field] = &[
    Field {
        number: 1,
        scalar: Scalar::Text,
        nullable: false,
        apart: None,
    },
    Field {
        number: 2,
        scalar: Scalar::Text,
        nullable: false,
        apart: None,
    },
];

const ORDER: &[Projection] = &[Projection {
    field: 1,
    descending: false,
}];

static SCHEMA: Descriptor<'static> = Descriptor {
    sources: &[Source {
        id: SOURCE,
        collections: &[NOTES],
    }],
    collections: &[Collection {
        id: NOTES,
        holding: Holding::Windowed,
        shape: 1,
        version: 1,
        fields: FIELDS,
        primary: &[1],
        order: ORDER,
        prefix_len: 0,
    }],
};

fn note_row(id: &str, title: &str) -> Row {
    Row {
        shape: 1,
        version: 1,
        fields: vec![Value::Text(id.into()), Value::Text(title.into())],
    }
}

struct SimOutcome {
    live_rows: BTreeMap<String, String>,
    strict_rows: BTreeMap<String, String>,
    relaxed_written: Vec<(String, String)>,
}

/// Runs a `SimEvent` sequence against a fresh `exact_collection::Engine` backed by
/// durability-honest `exact_store_memory::Directories`.
fn run_collection_sim(events: &[SimEvent]) -> SimOutcome {
    let dirs = Directories::default();
    let path = Path::new("dst/notes");
    let mut epoch = 1u64;
    let mut seq = 1u64;
    let mut engine = Engine::new(&SCHEMA, dirs.open(path, epoch).unwrap()).unwrap();
    let mut strict_rows = BTreeMap::new();
    let mut relaxed_since_strict: Vec<(String, String)> = Vec::new();
    let mut all_relaxed = Vec::new();

    for event in events {
        match event {
            SimEvent::UiInput { target, action }
                if target == "put-strict" || target == "put-relaxed" =>
            {
                let (id, title) = action.split_once(':').expect("id:title");
                let durability = if target == "put-strict" {
                    Durability::Strict
                } else {
                    Durability::Relaxed
                };
                let batch = Batch {
                    source: SOURCE,
                    seq,
                    state: SourceState::Keep,
                    durability: durability.clone(),
                    deltas: vec![Delta {
                        collection: NOTES,
                        edit: DeltaEdit::Put(note_row(id, title)),
                    }],
                };
                let reply = engine.source_grant(1).apply(&batch);
                assert!(
                    matches!(reply, ApplyReply::Accepted(_)),
                    "unexpected {reply:?}"
                );
                seq += 1;
                if durability == Durability::Strict {
                    for (k, v) in relaxed_since_strict.drain(..) {
                        strict_rows.insert(k, v);
                    }
                    strict_rows.insert(id.into(), title.into());
                } else {
                    relaxed_since_strict.push((id.into(), title.into()));
                    all_relaxed.push((id.into(), title.into()));
                }
            }
            SimEvent::StoreFault {
                fault:
                    StoreFaultKind::Crash {
                        keep_relaxed_prefix,
                    },
            } => {
                let store = engine.into_store();
                dirs.close(store).unwrap();
                dirs.crash(path, usize::from(*keep_relaxed_prefix)).unwrap();
                let kept = usize::from(*keep_relaxed_prefix).min(relaxed_since_strict.len());
                for (k, v) in relaxed_since_strict.drain(..kept) {
                    strict_rows.insert(k, v);
                }
                relaxed_since_strict.clear();
                epoch += 1;
                engine = Engine::new(&SCHEMA, dirs.open(path, epoch).unwrap()).unwrap();
                seq = engine.resume(SOURCE).unwrap().head + 1;
            }
            _ => {}
        }
    }

    let mut live_rows = BTreeMap::new();
    for id in strict_rows.keys().chain(all_relaxed.iter().map(|(k, _)| k)) {
        if let Some(row) = engine.lookup(NOTES, &[Value::Text(id.clone())]).unwrap() {
            let [Value::Text(k), Value::Text(v)]: [Value; 2] =
                row.fields.try_into().expect("two fields")
            else {
                panic!("expected two text fields");
            };
            live_rows.insert(k, v);
        }
    }

    SimOutcome {
        live_rows,
        strict_rows,
        relaxed_written: all_relaxed,
    }
}

fn ui(target: &str, action: &str) -> SimEvent {
    SimEvent::UiInput {
        target: target.into(),
        action: action.into(),
    }
}

#[test]
fn strict_collection_writes_survive_crash_and_relaxed_writes_follow_prefix() {
    let plan = FaultPlan {
        seed: 7,
        max_steps: 10,
        max_reorder_window: 2,
        events: vec![
            ui("put-strict", "n1:StrictOne"),
            ui("put-relaxed", "n2:RelaxedOne"),
            ui("put-relaxed", "n3:RelaxedTwo"),
            SimEvent::StoreFault {
                fault: StoreFaultKind::Crash {
                    keep_relaxed_prefix: 0,
                },
            },
        ],
    };
    assert_eq!(plan.validate(), Ok(()));
    let out = run_collection_sim(&plan.events);
    assert_eq!(out.live_rows, out.strict_rows);
    assert_eq!(
        out.live_rows.get("n1").map(String::as_str),
        Some("StrictOne")
    );
    assert_eq!(out.live_rows.get("n2"), None);
    assert_eq!(out.live_rows.get("n3"), None);

    // Keeping a relaxed prefix of 1 preserves n2 and drops n3.
    let mut prefix_events = plan.events;
    *prefix_events.last_mut().unwrap() = SimEvent::StoreFault {
        fault: StoreFaultKind::Crash {
            keep_relaxed_prefix: 1,
        },
    };
    let out_prefix = run_collection_sim(&prefix_events);
    assert_eq!(out_prefix.live_rows, out_prefix.strict_rows);
    assert_eq!(
        out_prefix.live_rows.get("n2").map(String::as_str),
        Some("RelaxedOne")
    );
    assert_eq!(out_prefix.live_rows.get("n3"), None);
}

#[test]
fn seeded_faulty_strict_assumption_shrinks_to_minimal_crash_witness() {
    let crash = SimEvent::StoreFault {
        fault: StoreFaultKind::Crash {
            keep_relaxed_prefix: 0,
        },
    };
    let trace = ScheduleTrace {
        seed: 123,
        events: vec![
            ui("noop", "ignore-1"),
            ui("put-strict", "s1:Safe"),
            ui("noop", "ignore-2"),
            ui("put-relaxed", "r1:Volatile"),
            ui("noop", "ignore-3"),
            crash.clone(),
            ui("noop", "ignore-4"),
        ],
    };
    // Seeded buggy invariant: falsely assumes every relaxed write survives crash.
    let fails_buggy_invariant = |events: &[SimEvent]| {
        let out = run_collection_sim(events);
        out.relaxed_written
            .iter()
            .any(|(id, title)| out.live_rows.get(id) != Some(title))
    };

    let minimal = trace.shrink(fails_buggy_invariant).unwrap();
    assert_eq!(minimal.seed, 123);
    assert_eq!(
        minimal.events,
        vec![ui("put-relaxed", "r1:Volatile"), crash]
    );
    for index in 0..minimal.events.len() {
        let mut shorter = minimal.events.clone();
        shorter.remove(index);
        assert!(!fails_buggy_invariant(&shorter));
    }
}

#[test]
fn dst_vertical_slice_emits_honest_provenance_qualified_receipt() {
    let walked = Walked {
        roots: vec!["/".into()],
        depth: 4,
        budget: 64,
        states: 4,
        deepest: 4,
        events: 4,
        cut: 0,
        merge: Merge::Path,
        exact_degraded: vec![],
        varied: vec!["store-crash".into()],
        fixed: vec!["durability-honest-double".into()],
        elapsed_ms: 2,
    };
    let claims: Vec<Claim> = Fact::ALL
        .into_iter()
        .map(|fact| Claim::held(fact, Evidence::of(walked.clone()), "dst".into(), vec![]))
        .collect();
    let prov = Provenance {
        ui_engine: UiEngineKind::Core {
            version: "1".into(),
        },
        rust_verified_on: RustArtifactKind::NativeAudited,
        rust_shipped_targets: vec![RustTarget::Native],
        js_verified_on: JsEngineKind::None,
        js_shipped_targets: vec![],
        storage_model: StorageModelKind::DurabilityHonestDouble,
        geometry_oracle: GeometryOracle::InterimMonospace,
        actors: vec![ActorProvenance {
            name: "notes-collection".into(),
            tier: EffectTier::DeterministicActor,
            language: ActorLanguage::Rust,
            qualified_determinism: true,
            assumed_protocols: vec![],
        }],
        external_sim: None,
        sampled_parity_held: false,
        all_paths_replayed_on_targets: false,
    };
    let receipt = Receipt::with_provenance(
        "notes-dst".into(),
        vec!["hostless-dst".into()],
        claims.clone(),
        vec![],
        prov,
    )
    .unwrap();
    assert_eq!(receipt.execution(), ExecutionOutcome::ZeroDefects);
    assert_eq!(receipt.coverage(), CoverageOutcome::Complete);
    assert!(receipt.exit_ok());

    // Swapping in a stand-in JS simulator forces Tested + Incomplete even on identical claims.
    let mut stand_in = receipt.provenance().unwrap().clone();
    stand_in.js_verified_on = JsEngineKind::ExactJsSim {
        ledger_digest: "deadbeef".into(),
    };
    stand_in.js_shipped_targets = vec![JsTarget::NativeShipped];
    stand_in.sampled_parity_held = true;
    let capped = Receipt::with_provenance(
        "notes-dst".into(),
        vec!["hostless-dst".into()],
        claims,
        vec![],
        stand_in,
    )
    .unwrap();
    assert_eq!(capped.coverage(), CoverageOutcome::Incomplete);
    assert!(!capped.exit_ok());
}
