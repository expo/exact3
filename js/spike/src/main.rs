use exact_js_core_spike::{
    Config, Dispatch, FuelMode, GeneratorLayout, Kernel, RunState, Vm, kernel, names,
};
use std::hint::black_box;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(name) = args.next() else {
        eprintln!("usage: exact-js-core-spike <kernel> [warmups] [dispatch] [fuel] [generator]");
        std::process::exit(2);
    };
    if name == "list" {
        names().iter().for_each(|name| println!("{name}"));
        return;
    }
    let kind = Kernel::parse(&name).unwrap_or_else(|| panic!("unknown kernel {name}"));
    let warmups: usize = args.next().as_deref().unwrap_or("10").parse().unwrap();
    let dispatch = match args.next().as_deref().unwrap_or("super") {
        "match" => Dispatch::Match,
        "threaded" => Dispatch::Threaded,
        "super" => Dispatch::Super,
        value => panic!("unknown dispatch {value}"),
    };
    let fuel = match args.next().as_deref().unwrap_or("edge") {
        "instruction" => FuelMode::Instruction,
        "block" => FuelMode::Block,
        "edge" => FuelMode::Edge,
        value => panic!("unknown fuel {value}"),
    };
    let generator_layout = match args.next().as_deref().unwrap_or("move") {
        "move" => GeneratorLayout::MoveOnSuspend,
        "heap" => GeneratorLayout::HeapFromStart,
        value => panic!("unknown generator layout {value}"),
    };
    let cache_width = args.next().as_deref().unwrap_or("4").parse().unwrap();
    let config = Config {
        dispatch,
        fuel,
        generator_layout,
        cache_width,
        ..Config::default()
    };
    for _ in 0..warmups {
        checked(kind, config);
    }
    let mut vm = Vm::new(kernel(kind), config).unwrap();
    let start = Instant::now();
    let state = vm.run(u64::MAX / 4).unwrap();
    let elapsed = start.elapsed();
    let answer = match state {
        RunState::Complete(value) => value.as_number().unwrap(),
        RunState::Stopped => panic!("fuel stopped an unbounded run"),
    };
    assert_eq!(answer, kind.answer());
    black_box(answer);
    let stats = vm.stats();
    println!(
        "warm,{:.9},{answer},{},{},{},{},{},{}",
        elapsed.as_secs_f64() * 1000.0,
        vm.fuel_spent(),
        stats.instructions,
        stats.allocations,
        stats.collections,
        stats.cache_hits,
        stats.slow_properties,
    );
}

fn checked(kind: Kernel, config: Config) {
    let mut vm = Vm::new(kernel(kind), config).unwrap();
    let RunState::Complete(answer) = vm.run(u64::MAX / 4).unwrap() else {
        panic!("warmup stopped");
    };
    assert_eq!(answer.as_number().unwrap(), kind.answer());
    black_box(answer);
}
