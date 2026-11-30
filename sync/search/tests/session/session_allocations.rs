use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Allocations {
    pub(super) calls: usize,
    pub(super) bytes: usize,
}

thread_local! {
    static ALLOCATIONS: Cell<Option<Allocations>> = const { Cell::new(None) };
}

struct Counting;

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
    ALLOCATIONS.with(|reading| {
        if let Some(previous) = reading.get() {
            reading.set(Some(Allocations {
                calls: previous.calls + 1,
                bytes: previous.bytes + size,
            }));
        }
    });
}

pub(super) fn allocated<T>(operation: impl FnOnce() -> T) -> (T, Allocations) {
    ALLOCATIONS.with(|reading| assert_eq!(reading.replace(Some(Allocations::default())), None));
    let result = black_box(operation());
    let count = ALLOCATIONS.with(|reading| reading.replace(None).unwrap());
    (result, count)
}
