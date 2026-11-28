//! The spike's runner, with the harness's row protocol: `spike <kernel>
//! <warmups>` evaluates the kernel's realm, makes `warmups` calls of `main`,
//! then times one and prints `warm,<ms>`. `spike js <dir>` writes each
//! kernel's body; `spike check` runs each once and prints its work.

use exact_js_spike::kernels::{kernel, KERNELS};
use exact_js_spike::realm::{Outcome, Vm, R_MAIN};
use exact_js_spike::value::Value;
use std::time::Instant;

/// Fuel for one call: the VM reading's call fuel, above what any kernel spends.
const FUEL: i64 = 2_000_000_000;

fn call(vm: &mut Vm, _: Value, code: f64) {
    let main = vm.roots[R_MAIN];
    match vm.start(main, FUEL) {
        Outcome::Done(v) if v.as_num() == Some(code) => {}
        other => panic!("wrong answer: {other:?}"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let fuse = std::env::var("SPIKE_FUSE").map_or(true, |v| v != "0");
    match args.get(1).map(String::as_str) {
        Some("js") => {
            for k in KERNELS {
                std::fs::write(format!("{}/{}.js", args[2], k.name), k.js()).unwrap();
            }
        }
        Some("check") => {
            for k in KERNELS {
                let (mut vm, main) = (k.build)(fuse);
                let before = vm.fuel_spent();
                let t = Instant::now();
                call(&mut vm, main, k.code());
                let ms = t.elapsed().as_secs_f64() * 1e3;
                println!(
                    "{:24} {:8.3} ms  fuel {:>11}  gcs {:>5}  copied {:>10}  slow get/set/idx/num {}/{}/{}/{}  charge {}",
                    k.name,
                    ms,
                    vm.fuel_spent() - before,
                    vm.stats.gcs,
                    vm.stats.copied_words,
                    vm.stats.get_slow,
                    vm.stats.set_slow,
                    vm.stats.idx_slow,
                    vm.stats.num_slow,
                    vm.charged_bytes()
                );
            }
        }
        Some(name) => {
            let k = kernel(name).unwrap_or_else(|| panic!("no kernel {name}"));
            let warmups: usize = args[2].parse().unwrap();
            let (mut vm, main) = (k.build)(fuse);
            // SPIKE_THREADED=1: closure-threaded dispatch, where it covers main.
            let threaded = std::env::var("SPIKE_THREADED").is_ok_and(|v| v == "1");
            let fid = vm.h.words[vm.roots[R_MAIN].as_obj().unwrap() as usize + 2].as_raw() as usize;
            let ops = if threaded {
                let f = &vm.prog.funcs[fid];
                Some(exact_js_spike::threaded::compile(&f.code, &f.consts).expect("main is outside the threaded subset"))
            } else {
                None
            };
            let once = |vm: &mut Vm| match &ops {
                Some(ops) => match vm.run_threaded(ops, FUEL) {
                    Outcome::Done(v) if v.as_num() == Some(k.code()) => {}
                    o => panic!("wrong answer: {o:?}"),
                },
                None => call(vm, main, k.code()),
            };
            for _ in 0..warmups {
                once(&mut vm);
            }
            let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
            let t = Instant::now();
            once(&mut vm);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            println!("warm,{ms:.9},{},0,{}", load.split_whitespace().next().unwrap_or("0"), vm.charged_bytes());
        }
        None => {
            for k in KERNELS {
                println!("{} j1-{}", k.name, k.id);
            }
        }
    }
}
