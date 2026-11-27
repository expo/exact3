//! One test per process so the counting allocator sees only this workload.
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::*;
use exact_js_vm_fixtures::sparse;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
fn add(n: usize) {
    let live = LIVE.fetch_add(n, Relaxed) + n;
    PEAK.fetch_max(live, Relaxed);
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;
// SAFETY: forward each allocation, layout and pointer unchanged to System.
// Counters use only atomics and never allocate inside the allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(l) };
        if !ptr.is_null() {
            add(l.size())
        }
        ptr
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        LIVE.fetch_sub(l.size(), Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let ptr = unsafe { System.realloc(p, l, n) };
        if !ptr.is_null() {
            if n >= l.size() {
                add(n - l.size())
            } else {
                LIVE.fetch_sub(l.size() - n, Relaxed);
            }
        }
        ptr
    }
}
struct NoEffects;
impl Host for NoEffects {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}
#[test]
fn overhead_bound_under_sparse_pages() {
    for scale in [1, 8] {
        // The verified program is immutable and shared by every realm running it.
        let mut program = sparse(4 * scale);
        program.functions.retain(|f| f.name != "buffer");
        program.required_units = BuiltinUnit::Core as u32;
        let code = Realm::verify_bytecode(&program.encode()).unwrap();
        let baseline = LIVE.load(Relaxed);
        PEAK.store(baseline, Relaxed);
        let limits = Limits {
            heap_bytes: scale as usize * 512 * 1024,
            ..Default::default()
        };
        let mut r = Realm::new(limits, SessionInputs::default());
        r.load(code).unwrap();
        for name in ["fill96", "fill128"] {
            assert!(matches!(
                r.start_call(name, &[], &[], &Shape::Unit, &mut NoEffects),
                CallOutcome::Settled(Ok(_))
            ));
        }
        let charged = r.charged_bytes();
        let actual = LIVE.load(Relaxed) - baseline;
        let peak = PEAK.load(Relaxed) - baseline;
        let bound = charged * 115 / 100 + 256 * 1024;
        assert!(
            actual <= bound && peak <= bound,
            "scale={scale}, live={actual}, peak={peak}, charged={charged}, bound={bound}"
        );
        let excess = std::hint::black_box(vec![0u8; bound]);
        assert!(
            LIVE.load(Relaxed) - baseline > bound,
            "counter missed the retained allocation"
        );
        drop(excess);
        eprintln!("scale={scale} charged={charged} live={actual} peak={peak} bound={bound}");
    }
}
