//! The floor and `js/vm` built for `wasm32-unknown-unknown`, driven from a
//! JavaScript host: the judge's own readings over the floor's kernels and
//! `js/vm`'s drawn programs, and one job's timed call. The host gives the
//! clock (`now`, in milliseconds) and the job's source through `input`.
#![allow(clippy::missing_safety_doc)]
#[allow(dead_code)]
#[path = "../../vm/src/loop_cases.rs"]
mod cases;
#[allow(dead_code)]
#[path = "../tests/support/mod.rs"]
mod support;
use exact_js_floor::{heap::Vm, value::*, Config};
use exact_js_vm_api::*;
use support::*;

#[link(wasm_import_module = "host")]
unsafe extern "C" {
    fn now() -> f64;
    fn log(text: *const u8, len: usize);
}

static mut INPUT: Vec<u8> = Vec::new();
static mut ANSWER: f64 = 0.0;

/// Room for a job's source of `len` bytes; the host writes it there.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn input(len: usize) -> *mut u8 {
    let input = &mut *std::ptr::addr_of_mut!(INPUT);
    *input = vec![0; len];
    input.as_mut_ptr()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn answer() -> f64 {
    ANSWER
}

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {}
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err("no host".into())
    }
}

/// The job in `input`, `warmups` calls of `main` and then the timed one,
/// on the floor (`engine` 0) or `js/vm` (1): the timed call's milliseconds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn job(warmups: u32, engine: u32) -> f64 {
    let src = String::from_utf8_lossy(&*std::ptr::addr_of!(INPUT)).into_owned();
    let m =
        exact_js_syntax::parse(&src, exact_js_syntax::Mode::Module, &Default::default()).unwrap();
    let a = exact_js_compile::compile_artifact(&m).unwrap();
    if engine == 1 {
        let verified = exact_js_vm::verify_with_units(&a.encode(), a.required_units).unwrap();
        let limits = Limits {
            heap_bytes: 256 << 20,
            call_fuel: 2_000_000_000,
            ..Default::default()
        };
        let units = a.required_units;
        let has = |u: BuiltinUnit| units & u as u32 != 0;
        let inputs = SessionInputs::default();
        let mut r = if has(BuiltinUnit::TypedArrays) {
            exact_js_vm::Realm::with_builtins(limits, inputs, &exact_js_bigint::BigIntTypedArrays)
        } else {
            exact_js_vm::Realm::new(limits, inputs)
        };
        if has(BuiltinUnit::BigInt) {
            r = r.with_bigint_provider(&exact_js_bigint::BigInts);
        }
        if has(BuiltinUnit::RegExp) {
            r = r.with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES);
        }
        r.load(verified).unwrap();
        let _ = r.start_call("__init__", &[], &[], &Shape::Unit, &mut Local);
        let mut call = |r: &mut exact_js_vm::Realm| match r.start_call(
            "main",
            &[],
            &[],
            &Shape::Number,
            &mut Local,
        ) {
            CallOutcome::Settled(Ok(Value::Number(n))) => n,
            _ => f64::NAN,
        };
        for _ in 0..warmups {
            call(&mut r);
        }
        let t = now();
        ANSWER = call(&mut r);
        return now() - t;
    }
    let config = Config {
        fuel: 2,
        mem: true,
        roots: 2,
        ..Default::default()
    };
    let mut vm = Vm::new(160 << 17);
    config.install(&mut vm);
    vm.load(&a, config.options());
    vm.fuel = 2_000_000_000;
    if let Err(e) = vm.run_export("__init__", &[]) {
        let text = format!("__init__: {e:?}");
        log(text.as_ptr(), text.len());
        return -1.0;
    }
    for _ in 0..warmups {
        vm.fuel = 2_000_000_000;
        let _ = vm.run_export("main", &[]);
    }
    vm.fuel = 2_000_000_000;
    let t = now();
    let out = vm.run_export("main", &[]);
    let ms = now() - t;
    ANSWER = out.map(to_f64).unwrap_or(f64::NAN);
    ms
}

static mut TALLY: [u64; 9] = [0; 9];
fn keep(t: &Tally) {
    // SAFETY: the module runs on one thread.
    unsafe {
        TALLY = [
            t.calls as u64,
            t.answers as u64,
            t.left_out as u64,
            t.cuts_agree as u64,
            t.cuts as u64,
            t.heap_agree as u64,
            t.heap_points as u64,
            0,
            0,
        ]
    };
}
/// One of the tally's nine numbers: calls, answers, left out, cuts
/// agreeing, cuts, heap points agreeing, heap points.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tally(i: u32) -> f64 {
    TALLY[i as usize] as f64
}

/// The judge over the floor's kernels, as `every_kernel_the_floor_runs`.
#[unsafe(no_mangle)]
pub extern "C" fn judge_kernels() {
    let mut total = Tally::default();
    for k in kernels::KERNELS {
        let p = Program::new(&kernels::source(k, 6));
        let case = Case {
            calls: vec![("main", vec![]), ("main", vec![])],
            boundary: (Boundary::Fork, 0),
        };
        total.add(&judge(&p, &case, None, 400));
    }
    keep(&total);
}

/// The judge over `js/vm`'s drawn programs, as
/// `drawn_programs_live_forked_and_restored`.
#[unsafe(no_mangle)]
pub extern "C" fn judge_drawn() {
    let p = Program::new(&format!(
        "{}\nexport function probe(i,n,r){{return main(i,n,{{x:5}},r)}}",
        cases::SOURCE
    ));
    let mut rng = cases::Rng(1);
    let mut total = Tally::default();
    let mut drawn = 0;
    while drawn < 24 {
        let case = cases::generate(&mut rng);
        if case.assembled {
            continue;
        }
        drawn += 1;
        let boundary = match case.boundary.0 {
            cases::Boundary::Fork => Boundary::Fork,
            cases::Boundary::Restore => Boundary::Restore,
            _ => Boundary::None,
        };
        let calls = case
            .calls
            .iter()
            .map(|&(s, n)| ("probe", vec![s as i32, n as i32, i32::from(case.record)]))
            .collect();
        let t = judge(
            &p,
            &Case {
                calls,
                boundary: (boundary, case.boundary.1),
            },
            None,
            64,
        );
        total.add(&t);
    }
    keep(&total);
}

fn main() {}
