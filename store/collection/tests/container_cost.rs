#![cfg(not(target_arch = "wasm32"))]

#[allow(dead_code)]
#[path = "model/fixture.rs"]
mod fixture;

use exact_collection::Engine;
use exact_collection_api::*;
use exact_store_api::{Store, StoreDirectory};
use exact_store_memory::Directories;
use exact_store_sqlite::SqliteDirectory;
use fixture::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

struct Counting;

thread_local! {
    static ALLOCATIONS: Cell<Option<usize>> = const { Cell::new(None) };
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, old: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(ptr, old, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn count() {
    let _ = ALLOCATIONS.try_with(|count| {
        if let Some(current) = count.get() {
            count.set(Some(current + 1));
        }
    });
}

fn measure(work: impl FnOnce()) -> usize {
    ALLOCATIONS.set(Some(0));
    let start = Instant::now();
    work();
    let elapsed = start.elapsed();
    let allocations = ALLOCATIONS.replace(None).unwrap();
    println!(
        "{allocations} allocations {:.3} ms",
        elapsed.as_secs_f64() * 1000.0
    );
    allocations
}

fn row(index: usize) -> Row {
    // The fixed permutation gives the primary and order indexes different insertion orders.
    let id = (index * 40_503) % 65_536;
    let mut row = message(&format!("{id:05}"), index as f64);
    row.fields[4] = Value::Text("x".repeat(500));
    row
}

fn put(index: usize) -> Delta {
    delta(DeltaEdit::Put(row(index)))
}

fn mark(span: Span) -> Delta {
    delta(DeltaEdit::Mark(Mark {
        span,
        coverage: Coverage::Loaded,
    }))
}

fn accepted(engine: &mut Engine<'_, impl Store>, input: &Batch) -> Counts {
    let mut reply = engine.source_grant(1).apply(input);
    if reply == ApplyReply::Refused(Refusal::Busy) {
        // Give the worker its maintenance turns before retrying the same batch.
        while engine.maintain().unwrap() {}
        reply = engine.source_grant(1).apply(input);
    }
    match reply {
        ApplyReply::Accepted(ack) => ack.counts,
        reply => panic!("batch {} did not commit: {reply:?}", input.seq),
    }
}

fn sync(rows: usize) -> Vec<Batch> {
    (0..rows.div_ceil(1_000))
        .map(|index| {
            let mut input = batch(
                index as u64 + 1,
                (index * 1_000..rows.min((index + 1) * 1_000)).map(put),
            );
            if (index + 1) % 10 != 0 && index + 1 != rows.div_ceil(1_000) {
                input.durability = Durability::Relaxed;
            }
            input
        })
        .collect()
}

fn fill(engine: &mut Engine<'_, impl Store>, inputs: &[Batch]) -> u64 {
    for input in inputs {
        assert_eq!(
            accepted(engine, input).inserted as usize,
            input.deltas.len()
        );
    }
    inputs.last().unwrap().seq + 1
}

fn at(index: usize) -> Located {
    let collection = SCHEMA.collection(MESSAGES).unwrap();
    let position = collection.position(&row(index)).unwrap();
    Located {
        identity: Identity {
            collection: MESSAGES,
            key: position.key.clone(),
        },
        position,
    }
}

fn point_cost(
    engine: &mut Engine<'_, impl Store>,
    retained: usize,
    edits: usize,
    seed: bool,
) -> usize {
    let seq = fill(engine, &sync(retained));
    let mut input = batch(seq, [put(0)]);
    input.durability = Durability::Relaxed;
    let mut next = input.deltas[0].clone();
    let DeltaEdit::Put(body) = &mut input.deltas[0].edit else {
        unreachable!()
    };
    body.fields[4] = Value::Text("y".repeat(500));
    print!("point {retained}/{edits}: ");
    measure(|| {
        for index in 0..edits {
            input.seq = seq + index as u64;
            if index + 1 == edits {
                input.durability = Durability::Strict;
            }
            if seed {
                black_box(vec![0_u8; 64]);
            }
            let counts = accepted(engine, &input);
            assert_eq!(counts.edited, 1);
            std::mem::swap(&mut input.deltas[0], &mut next);
        }
    })
}

fn window_cost(engine: &mut Engine<'_, impl Store>, retained: usize, refills: usize) -> usize {
    let seq = fill(engine, &sync(retained));
    accepted(engine, &batch(seq, [mark(all())]));
    let demands: Vec<_> = (1..=refills)
        .map(|step| step * 65)
        .chain([retained - 1])
        .map(|index| {
            let mut demand = demand(Anchor::At(at(index)));
            demand.after = 32;
            demand.velocity_rows_per_second = 500.0;
            demand
        })
        .collect();
    print!("window {retained}/{refills}: ");
    measure(|| {
        let mut start = demand(Anchor::Start);
        start.after = 32;
        start.velocity_rows_per_second = 500.0;
        let first = engine.open(start).unwrap();
        let lease = first.lease;
        assert!(engine.return_credit(lease, first.next).unwrap().is_none());
        for demand in demands {
            let Anchor::At(expected) = &demand.anchor else {
                unreachable!()
            };
            let expected = expected.identity.clone();
            let receipt = engine.move_to(lease, demand).unwrap().unwrap();
            assert_eq!(receipt.anchor.as_ref().unwrap().identity, expected);
            assert!(matches!(receipt.changes, Changes::Edit(ref edits) if !edits.is_empty()));
            assert!(engine.return_credit(lease, receipt.next).unwrap().is_none());
        }
        engine.close(lease).unwrap();
    })
}

fn memory() -> exact_store_memory::Memory {
    Directories::default()
        .open(Path::new("container cost"), 1)
        .unwrap()
}

fn sqlite(run: impl FnOnce(exact_store_sqlite::Sqlite)) {
    let directory = tempfile::tempdir().unwrap();
    run(SqliteDirectory::open_exclusive(directory.path(), 1).unwrap());
}

fn reading(store: impl Store, workload: &str) {
    let mut engine = Engine::new(&SCHEMA, store).unwrap();
    match workload {
        "point" => {
            point_cost(&mut engine, 1_000, 10_000, false);
        }
        "page" => {
            let seq = fill(&mut engine, &sync(1_000));
            let ticket = engine.source_grant(1).begin_page(MESSAGES, all()).unwrap();
            let input = batch(
                seq,
                [delta(DeltaEdit::Replace(Page {
                    ticket,
                    served_position: None,
                    rows: (1_000..2_000).map(row).collect(),
                }))],
            );
            print!("page: ");
            measure(|| {
                let counts = accepted(&mut engine, &input);
                assert_eq!((counts.inserted, counts.removed), (1_000, 1_000));
            });
        }
        "sync" => {
            let inputs = sync(64_000);
            print!("sync: ");
            measure(|| {
                fill(&mut engine, &inputs);
            });
        }
        "window" => {
            window_cost(&mut engine, 24_000, 200);
        }
        "mark" => {
            let past = Span {
                hi: Cut::Before(at(0).position),
                ..all()
            };
            let tickets: Vec<_> = (0..64)
                .map(|_| {
                    engine
                        .source_grant(1)
                        .begin_page(MESSAGES, past.clone())
                        .unwrap()
                })
                .collect();
            let span = Span {
                lo: Cut::After(at(0).position),
                ..all()
            };
            let mut input = batch(1, [mark(span)]);
            input.durability = Durability::Relaxed;
            print!("marks: ");
            measure(|| {
                for seq in 1..=1_000 {
                    input.seq = seq;
                    if seq == 1_000 {
                        input.durability = Durability::Strict;
                    }
                    accepted(&mut engine, &input);
                }
            });
            for ticket in tickets {
                engine.source_grant(1).cancel_page(&ticket).unwrap();
            }
        }
        _ => unreachable!(),
    }
}

const WORKLOADS: [&str; 5] = ["point", "page", "sync", "window", "mark"];

#[test]
#[ignore = "five alternating baseline and candidate release readings"]
fn readings_map() {
    for workload in WORKLOADS {
        reading(memory(), workload);
    }
}

#[test]
#[ignore = "five alternating baseline and candidate release readings"]
fn readings_sqlite() {
    for workload in WORKLOADS {
        sqlite(|store| reading(store, workload));
    }
}

fn allocation_bound(allocations: usize, limit: usize) -> Result<(), usize> {
    if allocations > limit {
        println!("refused {allocations} allocations against a bound of {limit}");
        Err(allocations)
    } else {
        println!("{allocations} allocations against a bound of {limit}");
        Ok(())
    }
}

#[test]
#[ignore = "run by collection-container-cost"]
fn allocation_bounds() {
    const EDITS: usize = 128;
    const REFILLS: usize = 8;
    for retained in [1_000, 8_000] {
        println!("map, {retained} retained");
        let mut map = Engine::new(&SCHEMA, memory()).unwrap();
        let count = point_cost(&mut map, retained, EDITS, false);
        assert_eq!(allocation_bound(count, 107 * EDITS), Ok(()));
        let mut map = Engine::new(&SCHEMA, memory()).unwrap();
        let count = window_cost(&mut map, retained, REFILLS);
        assert_eq!(allocation_bound(count, 4_820 * (REFILLS + 2)), Ok(()));
        println!("SQLite, {retained} retained");
        sqlite(|store| {
            let mut engine = Engine::new(&SCHEMA, store).unwrap();
            let count = point_cost(&mut engine, retained, EDITS, false);
            assert_eq!(allocation_bound(count, 118 * EDITS + 20), Ok(()));
        });
        sqlite(|store| {
            let mut engine = Engine::new(&SCHEMA, store).unwrap();
            let count = window_cost(&mut engine, retained, REFILLS);
            assert_eq!(allocation_bound(count, 4_830 * (REFILLS + 2)), Ok(()));
        });
    }
}

#[test]
#[ignore = "run by collection-container-cost"]
fn allocation_bounds_refuse_an_extra_allocation_per_edit() {
    const EDITS: usize = 128;
    for retained in [1_000, 8_000] {
        let mut map = Engine::new(&SCHEMA, memory()).unwrap();
        let count = point_cost(&mut map, retained, EDITS, true);
        assert_eq!(allocation_bound(count, 107 * EDITS), Err(count));
    }
}
