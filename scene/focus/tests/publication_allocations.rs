use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;

#[allow(dead_code)]
#[path = "support/dom_focus.rs"]
mod dom_focus;
#[path = "publication/fixture.rs"]
mod fixture;
#[allow(dead_code)]
#[path = "publication/shipped.rs"]
mod shipped;
use dom_focus::DomFocusExt;
use fixture::{boot, id};
use shipped::Shipped;

// The allocation counter is armed only in this dedicated test binary.
static MEASUREMENT: Mutex<()> = Mutex::new(());

struct CountAllocations {
    armed: AtomicBool,
    count: AtomicUsize,
}

impl CountAllocations {
    fn add_allocation(&self) {
        if self.armed.load(Relaxed) {
            self.count.fetch_add(1, Relaxed);
        }
    }
}

unsafe impl GlobalAlloc for CountAllocations {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.add_allocation();
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        self.add_allocation();
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountAllocations =
    CountAllocations { armed: AtomicBool::new(false), count: AtomicUsize::new(0) };

struct Armed;

impl Drop for Armed {
    fn drop(&mut self) {
        ALLOCATOR.armed.store(false, Relaxed);
    }
}

fn allocated<T>(query: impl FnOnce() -> T) -> (usize, T) {
    let _measurement = MEASUREMENT.lock().unwrap();
    ALLOCATOR.count.store(0, Relaxed);
    ALLOCATOR.armed.store(true, Relaxed);
    let armed = Armed;
    let answer = query();
    drop(armed);
    (ALLOCATOR.count.load(Relaxed), answer)
}

#[test]
fn shipped_arrow_keeps_the_reference_allocation_count() {
    let runner = boot(concat!(
        "component App\n  view\n    row role=\"radiogroup\"\n",
        "      button \"A\" role=\"radio\" testId=\"a\"\n",
        "      button \"B\" role=\"radio\" testId=\"b\"\n",
    ));
    let kernel = runner.kernel();
    let at = id(kernel, "a");
    let expected = id(kernel, "b");
    let (baseline, want) = allocated(|| Shipped(kernel).role_step_order(at, "ArrowRight", None));
    let (current, got) = allocated(|| kernel.role_step_order(at, "ArrowRight", None));
    eprintln!(
        "two-member radiogroup ArrowRight: reference {baseline}, kernel {current} allocations"
    );
    assert_eq!(got.unwrap().order, [expected]);
    assert_eq!(want.unwrap().order, [expected]);
    assert_eq!(current, baseline);
}
