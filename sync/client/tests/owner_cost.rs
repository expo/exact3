#[allow(dead_code)]
mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::time::Instant;

use exact_sync_api::{Batch, Core, Handle, Head, Kept, Limits, RowChanges, Rows, Start, Stored};
use exact_sync_client::{ReferenceClient, notes};
use support::{
    ClientOwner, INCARNATION, INSTALLATION, Memory, Response, add, chain, edit, operation, row,
};

struct Counting;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Allocations {
    calls: usize,
    bytes: usize,
}

thread_local! {
    static ALLOCATIONS: Cell<Option<Allocations>> = const { Cell::new(None) };
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size);
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn count(size: usize) {
    ALLOCATIONS.with(|allocations| {
        if let Some(previous) = allocations.get() {
            allocations.set(Some(Allocations {
                calls: previous.calls + 1,
                bytes: previous.bytes + size,
            }));
        }
    });
}

const LIMITS: Limits = Limits {
    rows: 256,
    pending: 65,
    kept: 65,
    ..support::LIMITS
};

fn fixture(rows: u16) -> Memory {
    let mut port = Memory::default();
    port.stored.position = 1;
    let operation = operation(3, b"first", Some(b"x"));
    let frontier_chain = chain(&[operation.as_slice(); 32]);
    port.stored.head = Some(Head {
        incarnation: INCARNATION,
        installation: INSTALLATION,
        last_saved: 64,
        frontier: 32,
        strict_frontier: 32,
        frontier_chain,
    });
    port.stored.pending = (33..=64).map(|n| (n, operation.clone())).collect();
    port.stored.kept = (1..=32)
        .map(|n| {
            (
                n,
                Kept {
                    reason: 1,
                    operation: operation.clone(),
                },
            )
        })
        .collect();
    let image = row(&[b't'; 64], &[b'b'; 256]);
    port.stored
        .confirmed
        .insert(b"first".to_vec(), image.clone());
    port.stored
        .confirmed
        .extend((1..rows).map(|n| (format!("row-{n:03}").into_bytes(), image.clone())));
    port.durable = true;
    port
}

fn opened(port: Memory) -> ClientOwner {
    ClientOwner::open(port, INCARNATION, INSTALLATION, LIMITS).unwrap()
}

fn certified(rows: u16) -> ClientOwner {
    let mut owner = opened(fixture(rows));
    assert_eq!(owner.certify(), Ok(64));
    owner
}

fn one_row_reply() -> Vec<u8> {
    let mut reply = Response::at(2, &[]);
    let saved = operation(3, b"first", Some(b"x"));
    reply.chain = chain(&[saved.as_slice(); 32]);
    reply.frontier = 32;
    reply.acknowledged = 32;
    reply.images = &[(b"first", Some((&[b'u'; 64], &[b'b'; 256])))];
    reply.packet()
}

fn reading(operation: impl FnOnce()) -> (usize, f64) {
    let (allocations, micros) = allocation_reading(operation);
    (allocations.bytes, micros)
}

fn allocation_reading(operation: impl FnOnce()) -> (Allocations, f64) {
    let start = Instant::now();
    ALLOCATIONS.with(|a| assert_eq!(a.replace(Some(Allocations::default())), None));
    operation();
    let allocations = ALLOCATIONS.with(|a| a.replace(None).unwrap());
    (allocations, start.elapsed().as_secs_f64() * 1e6)
}

fn allocations(rows: u16, retain_identity: bool) -> [(usize, f64); 3] {
    let mut owner = certified(rows);
    let reply = one_row_reply();
    let intent = add(&[b't'; 64]);
    let edits = [edit(b"draft", Some(b"edited"))];
    let identity = retain_identity.then(|| owner.identity());
    let act = reading(|| assert_eq!(owner.act(&intent, &edits).unwrap().0.number, 65));
    drop(identity);
    let mut owner = certified(rows);
    let identity = retain_identity.then(|| owner.identity());
    let dismiss = reading(|| {
        owner
            .dismiss(
                Handle {
                    installation: INSTALLATION,
                    number: 1,
                },
                &edits,
            )
            .unwrap()
    });
    drop(identity);
    let mut owner = certified(rows);
    let identity = retain_identity.then(|| owner.identity());
    let install = reading(|| owner.install(&reply).unwrap());
    drop(identity);
    [act, dismiss, install]
}

fn within_law(small: [(usize, f64); 3], large: [(usize, f64); 3]) -> [bool; 3] {
    // One head, changed records and one device edit fit within 8 KiB per call across both copies.
    // A unique owner and port allocate the same total regardless of retained confirmed rows.
    std::array::from_fn(|i| small[i].0 == large[i].0 && large[i].0 <= 8192)
}

#[test]
fn unique_owner_allocates_for_changes() {
    let small = allocations(1, false);
    let large = allocations(256, false);
    println!("act, dismiss, install (bytes, µs) at 1 row: {small:?}; at 256 rows: {large:?}");
    assert_eq!(within_law(small, large), [true; 3]);
}

#[test]
fn retaining_a_form_refuses_the_unique_owner_cost_law() {
    assert_eq!(
        within_law(allocations(1, true), allocations(256, true)),
        [false; 3]
    );
}

fn admission_allocations(admit: impl Fn(&Stored, &Batch, Limits)) -> [(Allocations, f64); 4] {
    let batch = Batch {
        position: Some((1, 2)),
        confirmed: RowChanges::Edit(vec![edit(b"first", Some(b"changed"))]),
        pending: [(65, Some(b"new".to_vec()))].into(),
        kept: [(1, None)].into(),
        ..Batch::default()
    };
    [(1, 0), (1, 63), (256, 0), (256, 63)].map(|(rows, entries)| {
        let mut stored = fixture(rows).stored;
        if entries == 0 {
            stored.pending.clear();
            stored.kept.clear();
        } else {
            stored.pending.remove(&64);
        }
        allocation_reading(|| admit(black_box(&stored), black_box(&batch), LIMITS))
    })
}

fn admission_within_law(readings: [(Allocations, f64); 4]) -> bool {
    readings
        .iter()
        .all(|(allocation, _)| *allocation == Allocations::default())
}

#[test]
fn admission_allocates_for_neither_rows_nor_entries() {
    let readings = admission_allocations(|stored, batch, limits| {
        assert_eq!(stored.admit(batch, limits), Ok(()));
    });
    println!(
        "admit (allocations, µs) at (rows, entries) (1, 0), (1, 63), (256, 0), (256, 63): {readings:?}"
    );
    assert!(admission_within_law(readings));
}

#[test]
fn admission_cost_law_refuses_a_copy_of_the_held_records() {
    let readings = admission_allocations(|stored, batch, limits| {
        assert_eq!(black_box(stored.clone()).admit(batch, limits), Ok(()));
    });
    assert!(!admission_within_law(readings));
    assert!(readings[2].0.bytes > readings[0].0.bytes);
    assert!(readings[1].0.bytes > readings[0].0.bytes);
}

fn wide_key(n: usize) -> Vec<u8> {
    let mut key = format!("{n:03}").into_bytes();
    key.resize(128, b'k');
    key
}

fn wide_rows(rows: usize) -> Rows {
    (0..rows)
        .map(|n| (wide_key(n), row(&[b't'; 64], &[b'b'; 256])))
        .collect()
}

#[test]
fn a_slice_does_not_allocate_for_the_confirmed_collection() {
    let pending = (1..=64)
        .map(|n| (n, operation(3, &wide_key((n % 8) as usize * 4), Some(b"x"))))
        .collect();
    let mut stored = Stored {
        pending,
        ..Stored::default()
    };
    let mut slice = |rows| {
        stored.confirmed = wide_rows(rows);
        reading(|| {
            let view = ReferenceClient::read(black_box(&stored), Start::Low, 8, LIMITS);
            assert_eq!(black_box(view).len(), 8);
        })
        .0
    };
    let small = slice(32);
    let large = slice(256);
    let whole = reading(|| {
        let view = ReferenceClient::window(black_box(&stored), LIMITS);
        assert_eq!(black_box(view).len(), 256);
    })
    .0;
    println!("allocation bytes for read at 32 and 256 rows: {small}, {large}; whole: {whole}");
    assert!(large < 8192, "the 256-row slice allocated {large} bytes");
    assert!(large.abs_diff(small) <= 8 * (128 + 64 + 256 + 4));
    assert!(whole >= 10 * large, "whole {whole}, slice {large}");
}

#[test]
fn a_slice_with_64_changed_rows_does_not_allocate_for_the_confirmed_collection() {
    let title = [b'n'; 64];
    let body = [b'b'; 256];
    let pending = (0..64)
        .map(|n| (n as u64 + 1, operation(1, &wide_key(n), Some(&title))))
        .collect();
    let mut stored = Stored {
        pending,
        ..Stored::default()
    };
    let [small, large] = [96, 256].map(|rows| {
        stored.confirmed = wide_rows(rows);
        reading(|| {
            let view = black_box(ReferenceClient::read(
                black_box(&stored),
                Start::Low,
                8,
                LIMITS,
            ));
            assert_eq!(view.len(), 8);
            for entry in view {
                assert!(entry.pending);
                assert_eq!(
                    notes::row_parts(&entry.row),
                    Some((title.as_slice(), body.as_slice()))
                );
            }
        })
        .0
    });
    println!(
        "allocation bytes with 64 changed rows at 96 and 256 confirmed rows: {small}, {large}"
    );
    assert!(
        small.max(large) <= 56 * 1024,
        "allocated {small}, {large} bytes"
    );
    assert!(large.abs_diff(small) <= 8 * (128 + 64 + 256 + 4));
}

fn median(operation: impl Fn() -> f64) -> f64 {
    let mut samples: Vec<_> = (0..1000).map(|_| operation()).collect();
    samples.sort_unstable_by(f64::total_cmp);
    (samples[499] + samples[500]) / 2.0
}

fn elapsed<R>(call: impl FnOnce() -> R) -> f64 {
    let start = Instant::now();
    let result = black_box(call());
    let duration = start.elapsed().as_secs_f64() * 1e6;
    drop(result);
    duration
}

#[test]
#[ignore = "run the 1,000-sample timing in release"]
fn owner_medians() {
    let intent = add(&[b't'; 64]);
    let mut owner = certified(256);
    let reply = one_row_reply();
    assert!(owner.install(&reply).is_ok());
    let act = median(|| {
        let mut owner = certified(256);
        elapsed(|| owner.act(&intent, &[]).unwrap())
    });
    let install = median(|| {
        let mut owner = certified(256);
        elapsed(|| owner.install(&reply).unwrap())
    });
    let window = median(|| elapsed(|| owner.window().unwrap()));
    let open = median(|| {
        let port = fixture(256);
        elapsed(|| opened(port))
    });
    println!(
        "median µs (1,000 samples) act={act:.3} install={install:.3} window={window:.3} open={open:.3}"
    );
}
