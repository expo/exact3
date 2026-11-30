use crate::{
    durable::{audit_order, Fault, FaultStore},
    fixture::*,
    order::cut_cmp,
    reference::{Commit, Reference},
};
use exact_collection::Engine;
use exact_collection_api::*;
use exact_store_api::{Store, StoreDirectory};
use exact_store_memory::Directories;
use std::{path::Path, time::Instant};

pub(super) fn mark(lo: Cut, hi: Cut, coverage: Coverage) -> Delta {
    delta(DeltaEdit::Mark(Mark {
        span: Span { lo, hi, ..all() },
        coverage,
    }))
}

pub(super) fn cut(id: &str, at: f64) -> Cut {
    Cut::Before(
        SCHEMA
            .collection(MESSAGES)
            .unwrap()
            .position(&message(id, at))
            .unwrap(),
    )
}

pub(super) fn put(id: &str, at: f64) -> Delta {
    delta(DeltaEdit::Put(message(id, at)))
}

fn schedule(variant: u32) -> Vec<Batch> {
    let a = cut("a", 1.0);
    let b = cut("b\0", 2.0);
    let c = cut("c", 3.0);
    let after_b = match &b {
        Cut::Before(position) => Cut::After(position.clone()),
        _ => unreachable!(),
    };
    let start = [Cut::Low, a.clone(), b.clone()][variant as usize % 3].clone();
    let end = if variant < 3 { c.clone() } else { Cut::High };
    let interior = [Cut::High, c.clone(), after_b.clone()][variant as usize % 3].clone();
    let mut dense = vec![
        mark(Cut::Low, Cut::High, Coverage::Loaded),
        put("a", 1.0),
        put("b\0", 2.0),
        put("c", 3.0),
    ];
    dense.extend((0..12).map(|i| put(&format!("dense{i}"), f64::from(i) / 4.0)));
    [
        dense,
        vec![mark(b.clone(), after_b.clone(), Coverage::Hole)],
        vec![
            mark(start, end, Coverage::Hole),
            put("a", 1.0),
            mark(b.clone(), Cut::High, Coverage::Hole),
        ],
        vec![put("a", 1.0), put("b\0", 2.0), put("c", 4.0)],
        vec![mark(Cut::Low, interior, Coverage::Loaded)],
        vec![
            delta(DeltaEdit::Remove(key("b\0"))),
            delta(DeltaEdit::Remove(key("b\0"))),
            put("a", 5.0),
        ],
        vec![mark(a, c, Coverage::Hole), put("c", 3.0)],
    ]
    .into_iter()
    .enumerate()
    .map(|(i, deltas)| batch(i as u64 + 1, deltas))
    .collect()
}

fn verify<S: Store>(
    schema: &Descriptor<'_>,
    engine: &Engine<'_, S>,
    reference: &Reference<'_>,
    cuts: &[Cut],
) {
    for source in schema.sources {
        let actual = engine.resume(source.id).unwrap();
        let expected = reference.resume(source.id).unwrap();
        assert_eq!(
            (actual.head, &actual.tokens),
            (expected.head, &expected.tokens)
        );
    }
    for id in ["a", "b\0", "c"]
        .map(str::to_owned)
        .into_iter()
        .chain((0..12).map(|i| format!("dense{i}")))
    {
        let actual = engine.lookup(MESSAGES, &key(&id)).unwrap();
        let expected = reference
            .lookup(MESSAGES, key(&id))
            .unwrap()
            .map(|row| row.row.clone());
        assert_eq!(actual, expected, "visible row {id:?} diverged");
    }
    let collection = schema.collection(MESSAGES).unwrap();
    for cut in cuts {
        for before in [true, false] {
            let loaded = reference.state.collections[&MESSAGES]
                .intervals
                .iter()
                .any(|span| {
                    let left = cut_cmp(collection, &span.lo, cut);
                    let right = cut_cmp(collection, cut, &span.hi);
                    if before {
                        left.is_lt() && right.is_le()
                    } else {
                        left.is_le() && right.is_lt()
                    }
                });
            let expected = if loaded {
                Coverage::Loaded
            } else {
                Coverage::Hole
            };
            assert_eq!(
                engine
                    .coverage(MESSAGES, &all().prefix, cut, before)
                    .unwrap(),
                expected,
                "coverage diverged at {cut:?}, before={before}"
            );
        }
    }
    audit_order(schema, engine.store()).unwrap();
}

fn compare<S: Store>(
    schema: &'static Descriptor<'static>,
    variant: u32,
    drain_at: Option<usize>,
    open: impl Fn() -> S,
    close: impl Fn(S),
) -> usize {
    let inputs = schedule(variant);
    let mut cuts = vec![Cut::Low, Cut::High];
    for edit in inputs.iter().flat_map(|batch| &batch.deltas) {
        if let DeltaEdit::Mark(Mark { span, .. }) = &edit.edit {
            for cut in [&span.lo, &span.hi] {
                if !cuts.contains(cut) {
                    cuts.push(cut.clone());
                }
            }
        }
    }
    let open = || Engine::new(schema, FaultStore::new(open())).unwrap();
    let mut reference = Reference::new(schema, 1);
    let mut engine = open();
    let mut accepted = 0;
    for (step, input) in inputs.into_iter().enumerate() {
        if drain_at == Some(step) {
            engine.reclaim().unwrap();
            verify(schema, &engine, &reference, &cuts);
        }
        let input = roundtrip(&input);
        if step == 2 {
            engine.store().fault.set(Fault::Busy);
            assert_eq!(
                engine.source_grant(0).apply(&input),
                reference.apply_with(input.clone(), Commit::Busy)
            );
            verify(schema, &engine, &reference, &cuts);
        }
        let actual = engine.source_grant(0).apply(&input);
        assert_eq!(
            actual,
            reference.apply(input),
            "variant {variant}, step {step}"
        );
        accepted += usize::from(matches!(actual, ApplyReply::Accepted(_)));
        verify(schema, &engine, &reference, &cuts);
        if step == 2 || drain_at == Some(step) {
            close(engine.into_store().into_inner());
            engine = open();
            verify(schema, &engine, &reference, &cuts);
        }
    }
    if drain_at.is_some() {
        for _ in 0..8 {
            let more = engine.reclaim().unwrap();
            verify(schema, &engine, &reference, &cuts);
            if !more {
                break;
            }
        }
        assert!(!engine.reclaim().unwrap(), "drain must reach rest");
    }
    assert_eq!(accepted, 7, "accepted mark schedule below floor");
    close(engine.into_store().into_inner());
    accepted
}

/// Every schedule against the reference with every field inline, then with the text apart.
pub fn compare_backends() {
    let start = Instant::now();
    for (name, schema) in [("inline", &SCHEMA), ("apart", &APART_SCHEMA)] {
        let mut map_accepted = 0;
        #[cfg(not(target_arch = "wasm32"))]
        let mut sqlite_accepted = 0;
        for variant in 0..6 {
            for drain_at in std::iter::once(None).chain((0..=7).map(Some)) {
                let map = Directories::default();
                let path = Path::new("marks");
                map_accepted += compare(
                    schema,
                    variant,
                    drain_at,
                    || map.open(path, 1).unwrap(),
                    |store| map.close(store).unwrap(),
                );
                #[cfg(not(target_arch = "wasm32"))]
                {
                    use exact_store_sqlite::SqliteDirectory;
                    let dir = tempfile::tempdir().unwrap();
                    sqlite_accepted += compare(
                        schema,
                        variant,
                        drain_at,
                        || SqliteDirectory::open_exclusive(dir.path(), 1).unwrap(),
                        |store| SqliteDirectory.close(store).unwrap(),
                    );
                }
            }
        }
        println!("map {name}: {map_accepted} accepted in 54 schedules");
        #[cfg(not(target_arch = "wasm32"))]
        println!("SQLite {name}: {sqlite_accepted} accepted in 54 schedules");
    }
    println!("marks comparison elapsed {:?}", start.elapsed());
}

#[test]
fn reclaim_retires_the_detached_pair_and_the_job() {
    use exact_collection::storage::{collection_prefix, primary_key};
    let map = Directories::default();
    let store = map.open(Path::new("reclaim"), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, store).unwrap();
    for input in [
        batch(1, [put("hidden", 0.0)]),
        batch(2, [mark(Cut::Low, Cut::High, Coverage::Hole)]),
    ] {
        assert!(matches!(
            engine.source_grant(0).apply(&input),
            ApplyReply::Accepted(_)
        ));
    }
    let primary = primary_key(SCHEMA.collection(MESSAGES).unwrap(), &key("hidden")).unwrap();
    assert!(engine.store().get(&primary).unwrap().is_some());
    assert_eq!(engine.lookup(MESSAGES, &key("hidden")).unwrap(), None);

    assert!(!engine.reclaim().unwrap());
    assert!(
        engine.store().get(&primary).unwrap().is_none(),
        "detached primary survives drain"
    );
    let job = [
        collection_prefix(MESSAGES).as_slice(),
        &[4],
        &1_u64.to_be_bytes(),
    ]
    .concat();
    assert!(
        engine.store().get(&job).unwrap().is_none(),
        "job survives drain"
    );
    assert_eq!(engine.resume(CHAT).unwrap().head, 2);
    audit_order(&SCHEMA, engine.store()).unwrap();
}

#[test]
fn reclaim_decodes_composite_order_suffixes_in_both_directions() {
    use crate::{drive::Step, generate::descriptor_steps, order::attach};
    let map = Directories::default();
    let mut engine = Engine::new(
        &MIXED_SCHEMA,
        map.open(Path::new("mixed-marks"), 1).unwrap(),
    )
    .unwrap();
    let (_, steps) = descriptor_steps(&MIXED_SCHEMA);
    for source in MIXED_SCHEMA.sources {
        let first = steps
            .iter()
            .find_map(|step| match step {
                Step::Apply(input, Commit::Accept, _) if input.source == source.id => Some(input),
                _ => None,
            })
            .unwrap();
        let Delta {
            collection,
            edit: DeltaEdit::Put(row),
        } = &first.deltas[0]
        else {
            panic!("descriptor schedule starts with a put");
        };
        let row = attach(MIXED_SCHEMA.collection(*collection).unwrap(), row.clone()).unwrap();
        let mut input = first.clone();
        input.deltas.truncate(1);
        assert!(matches!(
            engine.source_grant(0).apply(&input),
            ApplyReply::Accepted(_)
        ));
        let span = Span {
            prefix: row.at.position.order[..2].to_vec(),
            lo: Cut::Before(row.at.position.clone()),
            hi: Cut::After(row.at.position),
        };
        engine.mark_hole(*collection, &span).unwrap();
        assert_eq!(
            engine.lookup(*collection, &row.at.identity.key).unwrap(),
            None
        );
    }
    while engine.reclaim().unwrap() {}
    audit_order(&MIXED_SCHEMA, engine.store()).unwrap();
    for collection in MIXED_SCHEMA.collections {
        let lo = [
            exact_collection::storage::collection_prefix(collection.id).as_slice(),
            &[1],
        ]
        .concat();
        let hi = [
            exact_collection::storage::collection_prefix(collection.id).as_slice(),
            &[3],
        ]
        .concat();
        engine
            .store()
            .range(
                exact_store_api::Range {
                    lo: std::ops::Bound::Included(&lo),
                    hi: std::ops::Bound::Excluded(&hi),
                    limit: 1,
                    reverse: false,
                },
                &mut |_, _| panic!("detached composite row survives drain"),
            )
            .unwrap();
    }
}
