//! Runs one job: `floor JOB WARMUPS [flags]`, the job's module read from
//! `input/JOB.mjs`, printing the timed call in milliseconds.
use exact_js_floor::heap::Vm;
use exact_js_floor::value::*;
use exact_js_floor::Config;
use exact_js_syntax::Mode;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let job = &args[1];
    let warmups: usize = args.get(2).map_or(10, |s| s.parse().unwrap());
    let mut config = Config::default();
    let mut fuel = 2_000_000_000i64;
    let mut heap_mib = 2048usize;
    for flag in &args[3..] {
        match flag.split_once('=').unwrap_or((flag, "")) {
            ("fuel", v) => config.fuel = v.parse().unwrap(),
            ("mem", _) => config.mem = true,
            ("roots", v) => config.roots = v.parse().unwrap(),
            ("count", _) => config.count = true,
            ("threaded", _) => config.threaded = true,
            ("limit", v) => fuel = v.parse().unwrap(),
            ("heap", v) => heap_mib = v.parse().unwrap(),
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
        let init = vm.run_export("__init__", &[]);
        assert!(init.is_ok(), "__init__: {init:?}");
        let mut answer = UNDEF;
        for _ in 0..warmups {
            vm.fuel = fuel;
            answer = vm
                .run_export("main", &[])
                .unwrap_or_else(|e| panic!("main: {e:?}"));
        }
        vm.fuel = fuel;
        vm.count = 0;
        let before = vm.top;
        let start = Instant::now();
        let out = vm.run_export("main", &[]);
        let elapsed = start.elapsed();
        let v = out.unwrap_or_else(|e| panic!("main: {e:?}"));
        if warmups > 0 {
            assert_eq!(v, answer);
        }
        println!(
            "warm,{:.9},{},{},{},{}",
            elapsed.as_secs_f64() * 1000.,
            to_f64(v),
            vm.count,
            fuel - vm.fuel,
            vm.top.offset_from(before) * 8
        );
    }
}
