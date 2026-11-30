use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use exact_kernel::arena::NodeArena;
use exact_kernel::layout::{LayoutMirror, LayoutTree, Unmirrored};
use exact_kernel::selector::SelectorIndex;
use exact_kernel::txn::{self, Target};
use exact_kernel::{Kernel, NodeType, Op, PropId, PropValue};

#[derive(Clone, Copy, Default, Debug)]
struct Allocations {
    calls: usize,
    bytes: usize,
    live: isize,
    peak: isize,
}

thread_local! {
    static ALLOCATIONS: Cell<Allocations> = const { Cell::new(Allocations {
        calls: 0, bytes: 0, live: 0, peak: 0,
    }) };
}

fn record(bytes: usize, freed: usize, allocation: bool) {
    let _ = ALLOCATIONS.try_with(|cell| {
        let mut count = cell.get();
        count.calls += usize::from(allocation);
        count.bytes += bytes;
        count.live += bytes as isize - freed as isize;
        count.peak = count.peak.max(count.live);
        cell.set(count);
    });
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            record(layout.size(), 0, true);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        record(0, layout.size(), false);
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let next = unsafe { System.realloc(ptr, layout, size) };
        if !next.is_null() {
            record(size, layout.size(), true);
        }
        next
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn measured<T>(f: impl FnOnce() -> T) -> (T, Allocations) {
    let start = ALLOCATIONS.with(|cell| {
        let start = cell.get().live;
        cell.set(Allocations {
            live: start,
            peak: start,
            ..Allocations::default()
        });
        start
    });
    let result = f();
    let mut count = ALLOCATIONS.with(Cell::get);
    count.live -= start;
    count.peak -= start;
    (result, count)
}

fn create(id: u32) -> Op {
    Op::CreateView {
        id,
        node_type: NodeType::View,
    }
}

#[test]
fn create_move_destroy_churn_allocations() {
    let mut measurements = Vec::new();
    for mirrored in [false, true] {
        let mut arena = NodeArena::new();
        let mut layout: Box<dyn LayoutMirror> = if mirrored {
            Box::new(LayoutTree::new())
        } else {
            Box::new(Unmirrored)
        };
        let mut selectors = SelectorIndex::default();
        let mut apply = |arena: &mut NodeArena, ops: &[Op], batch| {
            txn::apply(
                Target {
                    arena,
                    layout: layout.as_mut(),
                    selectors: &mut selectors,
                },
                ops,
                batch,
                0,
                batch,
            )
            .unwrap()
        };
        let mut initial: Vec<_> = (1..=3).chain(10..230).map(create).collect();
        initial.extend([
            Op::SetChildren {
                id: 1,
                children: vec![2, 3],
            },
            Op::SetChildren {
                id: 2,
                children: (10..230).collect(),
            },
            Op::AttachRoot { id: 1 },
        ]);
        apply(&mut arena, &initial, 0);
        let mut total = Allocations::default();
        for round in 0..500u32 {
            let first = 10 + round * 20;
            let next = first + 220;
            let destination = if round % 2 == 0 { 3 } else { 2 };
            let mut ops: Vec<_> = (next..next + 20).map(create).collect();
            ops.push(Op::SetChildren {
                id: destination,
                children: (first..next + 20).collect(),
            });
            ops.extend((first..first + 20).map(|id| Op::DestroyView { id }));
            let destroyed: Vec<_> = (first..first + 20)
                .map(|id| arena.key_of(id).unwrap())
                .collect();
            let (receipt, count) = measured(|| apply(&mut arena, &ops, u64::from(round) + 1));
            total.calls += count.calls;
            total.bytes += count.bytes;
            total.peak = total.peak.max(count.peak);
            assert_eq!(receipt.created.len(), 20);
            assert_eq!(receipt.destroyed, destroyed);
            assert_eq!(arena.live_count(), 223);
            assert_eq!(
                receipt
                    .created
                    .iter()
                    .map(|key| arena.local_id(key.index))
                    .collect::<Vec<_>>(),
                (next..next + 20).collect::<Vec<_>>()
            );
        }
        eprintln!(
            "mirrored={mirrored}: {} allocations, {} requested bytes, {} peak live bytes",
            total.calls, total.bytes, total.peak,
        );
        measurements.push((mirrored, total));
    }
    // Without reservations: 536,507 / 545,519 allocations, 191,308,872 /
    // 199,982,068 requested bytes, and 172,484 / 246,788 peak live bytes.
    // Leave room for small changes while retaining the allocation reduction
    // and keeping peak memory within 1% of the unreserved transaction.
    for (mirrored, total) in measurements {
        let (calls, bytes, peak) = if mirrored {
            (540_000, 198_000_000, 249_000)
        } else {
            (531_000, 190_000_000, 174_000)
        };
        assert!(total.calls < calls, "{total:?}");
        assert!(total.bytes < bytes, "{total:?}");
        assert!(total.peak < peak, "{total:?}");
    }
}

/// One root over `n` rows.
fn rows(n: u32) -> Kernel {
    let mut kernel = Kernel::with_monospace();
    let mut ops: Vec<_> = (1..n + 2).map(create).collect();
    ops.extend([
        Op::SetChildren {
            id: 1,
            children: (2..n + 2).collect(),
        },
        Op::AttachRoot { id: 1 },
    ]);
    kernel.apply(0, 1, &ops).unwrap();
    kernel
}

/// Commit one row's new name, in one phase or staged, and accept it.
fn rename(kernel: &mut Kernel, staged: bool, batch: u64, name: &str) {
    let ops = [Op::SetProp {
        id: 2,
        prop: PropId::SharedElement,
        value: PropValue::Str(name.into()),
    }];
    if staged {
        kernel.begin_document_commit(0, batch, &ops, None).unwrap();
        kernel.finish_document_commit().unwrap();
    } else {
        kernel.apply(0, batch, &ops).unwrap();
    }
}

/// What a commit asks: of the allocator, and of the arena in rows walked or copied whole.
/// The rows are counted in development builds, where the arena counts them.
#[derive(Clone, Copy, Debug)]
struct Work {
    allocations: Allocations,
    rows: usize,
}

/// The rows the arena has handed to walks of every slot and to copies of itself.
fn rows_walked(kernel: &Kernel) -> usize {
    #[cfg(debug_assertions)]
    let rows = kernel.arena().rows_walked();
    #[cfg(not(debug_assertions))]
    let rows = {
        let _ = kernel;
        0
    };
    rows
}

/// What one accepted commit of a one-row edit asks over `n` rows, after one commit of the
/// same kind has given every buffer its size. `beside` runs in the same bracket.
fn accepted(n: u32, staged: bool, beside: impl Fn(&Kernel, &mut Vec<u32>)) -> Work {
    let mut kernel = rows(n);
    let mut storage = Vec::with_capacity(n as usize + 2);
    rename(&mut kernel, staged, 2, "first");
    beside(&kernel, &mut storage);
    let before = rows_walked(&kernel);
    let allocations = measured(|| {
        rename(&mut kernel, staged, 3, "other");
        beside(&kernel, &mut storage);
    })
    .1;
    Work {
        allocations,
        rows: rows_walked(&kernel) - before,
    }
}

fn alone(_: &Kernel, _: &mut Vec<u32>) {}

/// The seed a count of allocations cannot see: every row's id copied into storage that
/// is already allocated.
fn copying_a_column(kernel: &Kernel, into: &mut Vec<u32>) {
    let arena = kernel.arena();
    into.clear();
    into.extend(arena.iter_live().map(|slot| arena.local_id(slot)));
}

/// The law at one size: an accepted commit walks or copies no row of the tree whole.
fn bounded(work: Work) -> Result<(), String> {
    if work.rows == 0 {
        Ok(())
    } else {
        Err(format!("the commit walked or copied {} rows", work.rows))
    }
}

/// The law across sizes: an accepted commit asks the allocator for the same whatever the
/// size of the tree.
fn flat(small: Work, large: Work) -> Result<(), String> {
    let (small, large) = (small.allocations, large.allocations);
    if (small.calls, small.bytes) == (large.calls, large.bytes) {
        Ok(())
    } else {
        Err(format!(
            "the commit's work grew with the tree: {small:?} to {large:?}"
        ))
    }
}

#[test]
fn an_accepted_one_phase_commit_does_no_work_that_grows_with_the_tree() {
    let (small, large) = (accepted(1_000, false, alone), accepted(8_000, false, alone));
    eprintln!("one phase: {small:?} at 1,000 rows, {large:?} at 8,000");
    flat(small, large).unwrap();
    bounded(small).unwrap();
    bounded(large).unwrap();
}

/// The seed: a staged commit keeps a copy of the tree to be undone from, and the law
/// refuses it. No runner without a lists entry stages one (`apply_once`).
#[test]
fn the_work_law_refuses_a_commit_that_copies_the_tree() {
    let (small, large) = (accepted(1_000, true, alone), accepted(8_000, true, alone));
    eprintln!("staged: {small:?} at 1,000 rows, {large:?} at 8,000");
    flat(small, large).unwrap_err();
    assert!(
        large.allocations.bytes - small.allocations.bytes > 7_000 * 64,
        "the copy is at least a row's columns for each row: {small:?} to {large:?}"
    );
}

/// The seed the allocator's count accepts: a whole column copied into storage already
/// allocated. The count of rows refuses it at each size.
#[cfg(debug_assertions)]
#[test]
fn the_work_law_refuses_a_column_copied_into_storage_already_allocated() {
    let small = accepted(1_000, false, copying_a_column);
    let large = accepted(8_000, false, copying_a_column);
    eprintln!("copied beside: {small:?} at 1,000 rows, {large:?} at 8,000");
    flat(small, large).expect("the copy asks the allocator for nothing");
    for (work, rows) in [(small, 1_000), (large, 8_000)] {
        let refused = bounded(work).unwrap_err();
        assert!(work.rows > rows, "{refused}");
        eprintln!("refused at {rows} rows: {refused}");
    }
    // The copy a staged commit takes is counted too.
    let (small, large) = (accepted(1_000, true, alone), accepted(8_000, true, alone));
    assert!(
        small.rows > 1_000 && large.rows > 8_000,
        "{small:?} {large:?}"
    );
}
