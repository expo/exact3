use exact_operation::form::{Compare, Fields, Form, Instruction, Type};
use exact_operation::{evaluate, Evaluation, Held, Reads, Value, Verdict};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::convert::Infallible;

mod form;
mod generated;
mod model;
mod notes;

thread_local! {
    static ALLOCATIONS: Cell<Option<usize>> = const { Cell::new(None) };
}

struct CountingAllocator;

fn count_allocation() {
    let _ = ALLOCATIONS.try_with(|count| {
        if let Some(value) = count.get() {
            count.set(Some(value + 1));
        }
    });
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_allocation();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count_allocation();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count_allocation();
        unsafe { System.realloc(pointer, layout, size) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn allocation_count<T>(work: impl FnOnce() -> T) -> (T, usize) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ALLOCATIONS.set(None);
        }
    }
    let previous = ALLOCATIONS.replace(Some(0));
    assert_eq!(previous, None);
    let reset = Reset;
    let result = work();
    let count = ALLOCATIONS.get().unwrap();
    drop(reset);
    (result, count)
}

fn without_alloc<T>(work: impl FnOnce() -> T) -> T {
    let (result, count) = allocation_count(work);
    assert_eq!(count, 0, "decode or evaluate allocated");
    result
}

#[test]
fn seeded_counting_allocator_detects_an_allocation() {
    let (_, count) = allocation_count(|| std::hint::black_box(Box::new(1)));
    assert_eq!(count, 1);
}

fn build(params: &[Type], codes: u8, code: &[Instruction<'_>]) -> Vec<u8> {
    let mut builder = exact_operation::form::Builder::new(params, codes);
    for &instruction in code {
        builder.push(instruction).unwrap();
    }
    builder.finish().unwrap()
}

struct Number(u64);

impl Number {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut word = self.0;
        word = (word ^ (word >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        word = (word ^ (word >> 27)).wrapping_mul(0x94d049bb133111eb);
        word ^ (word >> 31)
    }

    fn pick(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

fn key(collection: u16, arity: u8, slot: u8, absent: u8) -> Instruction<'static> {
    Instruction::Key {
        collection,
        arity,
        slot,
        absent,
    }
}

fn set(slot: u8, fields: &[u32]) -> Instruction<'_> {
    Instruction::Set {
        collection: 0,
        slot,
        fields: Fields::new(fields),
    }
}

fn field(slot: u8, field: u32, ty: Type) -> Instruction<'static> {
    Instruction::Field { slot, field, ty }
}
