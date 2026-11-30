//! Runs one job: `floor JOB WARMUPS [flags]`, the job's module read from
//! `input/JOB.mjs`, printing the timed call in milliseconds; with `fork`,
//! also the time to take the image, to fork, and of the fork's first runs;
//! with `carry`, the module is initialised by `js/vm`, which calls `main`
//! once (`carry=N`: that many times), and its heap adopted.
use exact_js_floor::heap::Vm;
use exact_js_floor::value::*;
use exact_js_floor::Config;
use exact_js_syntax::Mode;
use exact_js_vm::Realm;
use exact_js_vm_api::*;
use std::time::Instant;

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}

/// A realm of `js/vm` with the built-in units a program asks for.
fn reference(units: u32) -> Realm {
    use exact_js_bigint::{BigIntTypedArrays, BigInts};
    use exact_js_typed_arrays::TypedArrays;
    let has = |u: BuiltinUnit| units & u as u32 != 0;
    let limits = Limits {
        heap_bytes: 256 << 20,
        call_fuel: 2_000_000_000,
        ..Default::default()
    };
    let inputs = SessionInputs::default();
    let mut r = match (has(BuiltinUnit::TypedArrays), has(BuiltinUnit::BigInt)) {
        (true, true) => Realm::with_builtins(limits, inputs, &BigIntTypedArrays),
        (true, false) => Realm::with_builtins(limits, inputs, &TypedArrays),
        (false, _) => Realm::new(limits, inputs),
    };
    if has(BuiltinUnit::BigInt) {
        r = r.with_bigint_provider(&BigInts);
    }
    if has(BuiltinUnit::Normalize) {
        r = r.with_normalizer(&exact_js_normalize::Unicode18);
    }
    if has(BuiltinUnit::Intl) {
        r = r.with_intl(&exact_js_intl::EN);
    }
    if has(BuiltinUnit::RegExp) {
        r = r.with_regexp(if has(BuiltinUnit::RegExpProperties) {
            &exact_js_regexp::REGEXP_WITH_PROPERTIES
        } else {
            &exact_js_regexp::RegExp
        });
    }
    r.with_throw_sites()
}

/// The program initialised by `js/vm` and called there `calls` times: its
/// answer, and its heap as plain data.
fn carried(
    a: &exact_js_vm_api::bytecode::BytecodeArtifact,
    calls: usize,
) -> (f64, exact_js_vm::carry::Carry) {
    let p = exact_js_vm::verify_with_units(&a.encode(), a.required_units).unwrap();
    let mut r = reference(a.required_units);
    r.load(p).unwrap();
    match r.start_call("__init__", &[], &[], &Shape::Unit, &mut Local) {
        CallOutcome::Settled(Ok(Value::Unit)) => {}
        e => panic!("__init__: {e:?}"),
    }
    let mut answer = f64::NAN;
    for _ in 0..calls {
        match r.start_call("main", &[], &[], &Shape::Number, &mut Local) {
            CallOutcome::Settled(Ok(Value::Number(n))) => answer = n,
            e => panic!("{e:?}"),
        }
    }
    (answer, r.carry())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let job = &args[1];
    let warmups: usize = args.get(2).map_or(10, |s| s.parse().unwrap());
    let mut config = Config::default();
    let mut fuel = 2_000_000_000i64;
    let mut heap_mib = 2048usize;
    let mut fork = false;
    let mut carry = None;
    for flag in &args[3..] {
        match flag.split_once('=').unwrap_or((flag, "")) {
            ("fuel", v) => config.fuel = v.parse().unwrap(),
            ("mem", _) => config.mem = true,
            ("roots", v) => config.roots = v.parse().unwrap(),
            ("count", _) => config.count = true,
            ("threaded", _) => config.threaded = true,
            ("limit", v) => fuel = v.parse().unwrap(),
            ("heap", v) => heap_mib = v.parse().unwrap(),
            ("fork", _) => fork = true,
            ("carry", v) => carry = Some(v.parse().unwrap_or(1)),
            _ => panic!("unknown flag {flag}"),
        }
    }
    let src = std::fs::read_to_string(format!("input/{job}.mjs")).unwrap();
    let m = exact_js_syntax::parse(&src, Mode::Module, &Default::default()).unwrap();
    let a = exact_js_compile::compile_artifact(&m).unwrap();
    // SAFETY: the realm is used on this thread alone.
    unsafe {
        let mut vm = Vm::new(heap_mib << 17);
        config.install(&mut vm);
        vm.load(&a, config.options());
        vm.fuel = fuel;
        let mut expected = None;
        if let Some(calls) = carry {
            let (answer, heap) = carried(&a, calls);
            vm.adopt(&heap);
            expected = Some(answer).filter(|_| calls > 0);
        } else {
            let init = vm.run_export("__init__", &[]);
            assert!(init.is_ok(), "__init__: {init:?}");
        }
        let mut answer = UNDEF;
        for _ in 0..warmups {
            vm.fuel = fuel;
            answer = vm
                .run_export("main", &[])
                .unwrap_or_else(|e| panic!("main: {e:?}"));
        }
        vm.fuel = fuel;
        vm.count = 0;
        vm.ops.fill(0);
        let missed = vm.misses;
        let raised = vm.raised;
        let before = vm.top;
        let start = Instant::now();
        let out = vm.run_export("main", &[]);
        let elapsed = start.elapsed();
        let v = out.unwrap_or_else(|e| panic!("main: {e:?} at {:?}", vm.stop_site()));
        if warmups > 0 {
            assert_eq!(v, answer);
        }
        if let Some(expected) = expected {
            assert_eq!(to_f64(v), expected, "the answer js/vm gives");
        }
        println!(
            "warm,{:.9},{},{},{},{},{},{}",
            elapsed.as_secs_f64() * 1000.,
            to_f64(v),
            vm.count,
            fuel - vm.fuel,
            vm.top.offset_from(before) * 8,
            vm.misses - missed,
            vm.collections
        );
        if vm.raised != raised {
            // A program that catches these may be on a path js/vm's run
            // did not take.
            println!("raised,{}", vm.raised - raised);
        }
        if config.count {
            // The timed call's instructions by name; a quickened form
            // counts under its own name.
            let quick = [
                "Halt", "CtorFix", "Fuel", "GetOwn", "GetProto", "GetLen", "SetOwn", "SetAdd",
                "GenFix", "Nop", "GetTwo", "GetMany", "SetMany",
            ];
            for (n, &k) in vm.ops.iter().enumerate() {
                if k != 0 {
                    let name = match exact_js_vm_api::bytecode::Op::decode(n as u8) {
                        Some(op) if n < 200 => format!("{op:?}"),
                        _ => quick.get(n.wrapping_sub(200)).unwrap_or(&"?").to_string(),
                    };
                    println!("op,{name},{k}");
                }
            }
        }
        if fork {
            // The image, the fork, and the fork's first and second runs.
            let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.;
            let t = Instant::now();
            let image = vm.image();
            let imaged = ms(t);
            let t = Instant::now();
            let mut f = vm.fork(&a, config.options());
            let forked = ms(t);
            config.install(&mut f);
            f.fuel = fuel;
            let t = Instant::now();
            let first = f.run_export("main", &[]);
            let cold = ms(t);
            assert_eq!(first.ok(), Some(v));
            f.fuel = fuel;
            let t = Instant::now();
            let second = f.run_export("main", &[]);
            let warm = ms(t);
            assert_eq!(second.ok(), Some(v));
            println!(
                "fork,{imaged:.6},{forked:.6},{},{cold:.6},{warm:.6}",
                image.len()
            );
        }
    }
}
