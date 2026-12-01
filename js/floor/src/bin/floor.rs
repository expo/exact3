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

fn loaded(a: &exact_js_vm_api::bytecode::BytecodeArtifact) -> Realm {
    let p = exact_js_vm::verify_with_units(&a.encode(), a.required_units).unwrap();
    let mut r = reference(a.required_units);
    r.load(p).unwrap();
    match r.start_call("__init__", &[], &[], &Shape::Unit, &mut Local) {
        CallOutcome::Settled(Ok(Value::Unit)) => r,
        e => panic!("__init__: {e:?}"),
    }
}

fn oracle(a: &exact_js_vm_api::bytecode::BytecodeArtifact, warmups: usize) {
    let t = Instant::now();
    let mut r = loaded(a);
    let evaluated = t.elapsed().as_secs_f64() * 1000.;
    let call = |r: &mut Realm| match r.start_call("main", &[], &[], &Shape::Number, &mut Local) {
        CallOutcome::Settled(Ok(Value::Number(n))) => n,
        e => panic!("{e:?}"),
    };
    for _ in 0..warmups {
        call(&mut r);
    }
    #[cfg(debug_assertions)]
    r.reset_counts();
    let start_fuel = r.fuel_spent();
    let before = r.ic_stats();
    let start = Instant::now();
    let n = call(&mut r);
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let after = r.ic_stats();
    let hits =
        |s: &exact_js_vm::IcStats| s.monomorphic_hits + s.polymorphic_hits + s.megamorphic_hits;
    println!(
        "warm,{ms:.9},{n},0,{},{},0,0",
        r.fuel_spent() - start_fuel,
        r.charged_bytes()
    );
    #[cfg(debug_assertions)]
    {
        let c = r.counts();
        println!(
            "work,{},{},{},{}",
            c.ops.iter().map(|n| n.get()).sum::<u64>(),
            c.allocations.iter().map(|n| n.get()).sum::<u64>(),
            hits(&after) - hits(&before),
            c.collections.get()
        );
    }
    let _ = (hits, before, after);
    println!("init,{evaluated:.6}");
}

/// The program initialised by `js/vm` and called there `calls` times: its
/// answer, and its heap as plain data.
fn carried(
    a: &exact_js_vm_api::bytecode::BytecodeArtifact,
    calls: usize,
) -> (f64, exact_js_vm::carry::Carry) {
    let mut r = loaded(a);
    let mut answer = f64::NAN;
    for _ in 0..calls {
        match r.start_call("main", &[], &[], &Shape::Number, &mut Local) {
            CallOutcome::Settled(Ok(Value::Number(n))) => answer = n,
            e => panic!("{e:?}"),
        }
    }
    // The migration's first half: a js/vm realm restored from its image,
    // then read out as plain data.
    let t = Instant::now();
    let image = Realm::encode_snapshot(&r.snapshot().unwrap());
    let encoded = t.elapsed().as_secs_f64() * 1000.;
    let t = Instant::now();
    let mut r = reference(a.required_units)
        .restore_in_session(
            &image,
            Limits {
                heap_bytes: 256 << 20,
                call_fuel: 2_000_000_000,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let restored = t.elapsed().as_secs_f64() * 1000.;
    let t = Instant::now();
    let carry = r.carry();
    let read = t.elapsed().as_secs_f64() * 1000.;
    eprintln!(
        "migrate,{},{encoded:.6},{restored:.6},{read:.6}",
        image.bytes.len()
    );
    (answer, carry)
}

/// Bytes to the first call's answer through the engine interface, by each
/// path: fresh (verify, translate, evaluate and call) and a launch image
/// taken as evaluation ends (digest, verify, read with its code
/// translated, call). Prints `launch,` then the fresh path's verify,
/// load, first call and total, the image's bytes, and the image path's
/// open, first call and total, in milliseconds.
fn launched(a: &exact_js_vm_api::bytecode::BytecodeArtifact) {
    use exact_js_floor::realm::FloorRealm;
    let limits = Limits {
        heap_bytes: 160 << 20,
        call_fuel: 2_000_000_000,
        task_fuel: 2_000_000_000,
        snapshot_holder_bytes: 160 << 20,
    };
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.;
    let call = |r: &mut FloorRealm| match r.start_call("main", &[], &[], &Shape::Number, &mut Local)
    {
        CallOutcome::Settled(Ok(Value::Number(n))) => n,
        e => panic!("{e:?}"),
    };
    let bytes = a.encode();
    let t0 = Instant::now();
    let program = FloorRealm::verify_bytecode(&bytes).unwrap();
    let verified = ms(t0);
    let t = Instant::now();
    let mut fresh = FloorRealm::new(limits, Default::default());
    fresh.load(program.clone()).unwrap();
    let loaded = ms(t);
    let t = Instant::now();
    let answer = call(&mut fresh);
    let first = ms(t);
    let total = ms(t0);
    // The launch image: a realm whose evaluation has just ended.
    let mut built = FloorRealm::new(limits, Default::default());
    built.load(program).unwrap();
    match built.start_call("__init__", &[], &[], &Shape::Unit, &mut Local) {
        CallOutcome::Settled(Ok(_)) => {}
        e => panic!("__init__: {e:?}"),
    }
    let image = FloorRealm::encode_snapshot(&built.snapshot().unwrap());
    let t0 = Instant::now();
    let mut opened = FloorRealm::from_launch_snapshot(&image, limits, Default::default()).unwrap();
    let open = ms(t0);
    let t = Instant::now();
    assert_eq!(call(&mut opened), answer);
    let image_first = ms(t);
    let image_total = ms(t0);
    println!(
        "launch,{verified:.6},{loaded:.6},{first:.6},{total:.6},{},{open:.6},{image_first:.6},{image_total:.6}",
        image.bytes.len()
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let job = &args[1];
    let warmups: usize = args.get(2).map_or(10, |s| s.parse().unwrap());
    let mut config = Config::default();
    let mut fuel = 2_000_000_000i64;
    let mut heap_mib = 2048usize;
    let mut oracle_only = false;
    let mut fork = false;
    let mut launch = false;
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
            ("launch", _) => launch = true,
            ("oracle", _) => oracle_only = true,
            ("carry", v) => carry = Some(v.parse().unwrap_or(1)),
            _ => panic!("unknown flag {flag}"),
        }
    }
    let src = std::fs::read_to_string(format!("input/{job}.mjs")).unwrap();
    let m = exact_js_syntax::parse(&src, Mode::Module, &Default::default()).unwrap();
    let a = exact_js_compile::compile_artifact(&m).unwrap();
    if oracle_only {
        return oracle(&a, warmups);
    }
    if launch {
        return launched(&a);
    }
    // SAFETY: the realm is used on this thread alone.
    unsafe {
        let mut vm = Vm::new(heap_mib << 17);
        config.install(&mut vm);
        // Evaluation from the artifact's bytes: verified as `js/vm`
        // verifies them, translated, and the module body run.
        let bytes = a.encode();
        let t = Instant::now();
        assert!(exact_js_vm::verify_with_units(&bytes, a.required_units).is_ok());
        let verified = t.elapsed().as_secs_f64() * 1000.;
        let t = Instant::now();
        vm.load(&a, config.options());
        let loaded = t.elapsed().as_secs_f64() * 1000.;
        vm.fuel = fuel;
        let mut expected = None;
        let mut evaluated = 0.;
        if let Some(calls) = carry {
            let (answer, heap) = carried(&a, calls);
            let t = Instant::now();
            vm.adopt(&heap);
            eprintln!("adopt,{:.6}", t.elapsed().as_secs_f64() * 1000.);
            expected = Some(answer).filter(|_| calls > 0);
        } else {
            let t = Instant::now();
            let init = vm.run_export("__init__", &[]);
            evaluated = t.elapsed().as_secs_f64() * 1000.;
            assert!(init.is_ok(), "__init__: {init:?}");
        }
        let init_fuel = fuel - vm.fuel;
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
        let collections = vm.collections;
        vm.allocations = 0;
        vm.read_hits = 0;
        let start = Instant::now();
        let out = vm.run_export("main", &[]);
        let elapsed = start.elapsed();
        let v = out.unwrap_or_else(|e| panic!("main: {e:?}"));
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
            vm.top.offset_from(vm.arena.add(vm.space)) * 8,
            vm.misses - missed,
            vm.collections - collections
        );
        println!("init,{verified:.6},{loaded:.6},{evaluated:.6},{init_fuel}");
        if vm.raised != raised {
            // A program that catches these may be on a path js/vm's run
            // did not take.
            println!("raised,{}", vm.raised - raised);
        }
        if config.count {
            println!(
                "work,{},{},{},{}",
                vm.count,
                vm.allocations,
                vm.read_hits,
                vm.collections - collections
            );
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
            // The floor's own image: written, read into a fresh realm, run.
            let t = Instant::now();
            let words = vm.write_image();
            let written = ms(t);
            let t = Instant::now();
            let mut g = Vm::read_image(&words, vm.arena_words, &a, config.options());
            let read = ms(t);
            config.install(&mut g);
            g.fuel = fuel;
            let t = Instant::now();
            let first = g.run_export("main", &[]);
            let cold = ms(t);
            assert_eq!(first.ok(), Some(v));
            println!("image,{written:.6},{read:.6},{},{cold:.6}", words.len() * 8);
        }
    }
}
