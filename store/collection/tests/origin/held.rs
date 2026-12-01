//! The bytes an edit holds at its peak, counted by this test binary's allocator on the
//! thread that measures and on no other.

use super::{probe::*, *};
use exact_store_api::MAX_BATCH_BYTES;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Held;

thread_local! {
    /// The bytes held since the measurement began, and their peak.
    static HELD: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
}

#[global_allocator]
static ALLOCATOR: Held = Held;

unsafe impl GlobalAlloc for Held {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        held(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        held(layout.size() as isize);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, old: Layout, size: usize) -> *mut u8 {
        held(size as isize - old.size() as isize);
        unsafe { System.realloc(ptr, old, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        held(-(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn held(bytes: isize) {
    let _ = HELD.try_with(|held| {
        if let Some((now, peak)) = held.get() {
            held.set(Some((now + bytes, peak.max(now + bytes))));
        }
    });
}

/// `run`'s result and the most bytes it held at once beyond what it was given.
fn peak<T>(run: impl FnOnce() -> T) -> (T, isize) {
    HELD.with(|held| held.set(Some((0, 0))));
    let result = run();
    let (_, peak) = HELD.with(Cell::take).expect("armed");
    (result, peak)
}

/// The peak of `origin_repeated_puts_charge_only_the_final_batch`'s edit, eight puts of
/// one key's row of 4 MiB less 1 KiB, as `main`'s stage holds it: each put's row is kept
/// as its encoded bytes alone and no stored row stays decoded. Counted on the pinned
/// toolchain with the representation `main` has.
const MAIN_PEAK: isize = 37_740_939;

/// The edit's peak, measured; what `beside` returns, given the edit's writes, is held
/// through the edit (a seed holds a decoded copy of each put's row beside its bytes).
fn repeated_puts_peak<T>(beside: impl FnOnce(&[Write]) -> T) -> isize {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let title = "x".repeat(MAX_BATCH_BYTES - 1024);
    let mut writes = vec![Write::Put(row("b", &title)); 7];
    writes.push(Write::Put(row("b", &format!("last{title}"))));
    let edit = input(1, zero, writes.clone());
    let (reply, peak) = peak(|| {
        let held = beside(&writes);
        let reply = engine.edit(edit);
        drop(held);
        reply
    });
    assert!(matches!(
        reply,
        EditDelivery::Answer(EditReply::Committed { .. })
    ));
    peak
}

#[test]
fn origin_an_edit_with_no_set_holds_at_its_peak_what_main_holds() {
    let peak = repeated_puts_peak(|_| ());
    assert!(
        peak <= MAIN_PEAK,
        "the edit held {peak} bytes, over main's {MAIN_PEAK}"
    );
}

/// Seed: an edit that keeps each put's row decoded beside its bytes, as a stage that
/// decodes every put for a later set would.
#[test]
fn seeded_edit_that_keeps_each_put_decoded_is_refused() {
    let peak = repeated_puts_peak(|writes| writes.to_vec());
    assert!(peak > MAIN_PEAK, "the seed held {peak} bytes");
}
