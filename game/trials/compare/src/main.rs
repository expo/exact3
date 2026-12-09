//! Standalone benchmark driver for the cubes, forest, garden, and offscreen drawn-frame
//! workloads.
//!
//! - `cubes <n>`, `forest <trees> <day|night|fell>`, `checkpoint <entities>`: one
//!   cell's readings (release build).
//! - `garden <n> <growing|settled>`, `garden-attribution <n> <ticks>`, `garden-work <n>`,
//!   `garden-work-stepped <n>`, `garden-played-day <n>`, `garden-work-seeded <n>`,
//!   `garden-checkpoint <n> <growing|settled>`: Plant Life workload readings.
//! - `count cubes <n>`, `count forest <trees> <kind>`: counted work (development build).
//! - `count-once <n>`: one settled cubes tick's rows, pages, bytes and holds.
//! - `profile <n> <ticks>`: a steady cubes run for a function profiler.
//! - `arithmetic <n>`: packed cube arithmetic, checked against the simulation.
//! - `frame <n> <all|one-percent|still|spin-reads>`: one drawn cell's readings on this
//!   machine's adapter (release build).

use exact_game_compare::cubes::{CubesArgs, Seeded};
use exact_game_compare::drive::{self, Cell, Kind};
use exact_game_compare::frame::gpu;
use exact_game_compare::frame::{DrawnArgs, Turning};
use exact_game_compare::garden::{self, State as GardenState};

fn cell(args: &[String]) -> Cell {
    let number = |i: usize| -> u32 { args[i].parse().expect("a count") };
    match args[0].as_str() {
        "cubes" => Cell::cubes(number(1)),
        "forest" => Cell::forest(number(1), Kind::parse(&args[2])),
        other => panic!("no workload `{other}`: cubes or forest"),
    }
}

fn drawn(n: u32, turning: Turning, seeded: Seeded) -> DrawnArgs {
    DrawnArgs {
        cubes: CubesArgs { n, seeded },
        turning,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize| -> u32 { args[i].parse().expect("a count") };
    match args.first().map(String::as_str) {
        Some("cubes" | "forest") => drive::cell(cell(&args)),
        Some("checkpoint") => drive::checkpoint(number(1)),
        Some("garden") => garden::cell(number(1), GardenState::parse(&args[2])),
        Some("garden-attribution") => {
            exact_game_compare::garden_attribution::run(number(1), number(2) as usize)
        }
        Some("garden-work") => garden::work(number(1), false, true),
        Some("garden-work-stepped") => garden::work(number(1), false, false),
        Some("garden-played-day") => garden::played_day(number(1)),
        Some("garden-work-seeded") => garden::work(number(1), true, true),
        Some("garden-checkpoint") => garden::checkpoint(number(1), GardenState::parse(&args[2])),
        Some("count") => drive::count(cell(&args[1..])),
        Some("count-once") => drive::count_once(number(1)),
        Some("profile") => drive::profile(number(1), number(2) as usize),
        Some("arithmetic") => drive::arithmetic(number(1)),
        Some("frame") => {
            let args = drawn(number(1), Turning::parse(&args[2]), Seeded::None);
            if let Err(error) = gpu::cell(args) {
                eprintln!("the frame cell did not run: {error}");
                std::process::exit(1);
            }
        }
        _ => panic!(
            "usage: cubes <n> | forest <trees> <day|night|fell> | garden <n> <state> | \
             garden-attribution <n> <ticks> | garden-work <n> | garden-work-stepped <n> | \
             garden-played-day <n> | garden-work-seeded <n> | checkpoint <entities> | \
             garden-checkpoint <n> <state> | count <cubes|forest> … | count-once <n> | \
             profile <n> <ticks> | arithmetic <n> | frame <n> <cell>"
        ),
    }
}
