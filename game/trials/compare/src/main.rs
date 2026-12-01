//! The exact3 side of the comparison, and the report.
//!
//! - `cubes <n>`, `forest <trees> <day|night|fell>`, `checkpoint <entities>`: one
//!   cell's readings (release build).
//! - `arithmetic <n>`: packed cube arithmetic, checked against the simulation.
//! - `count cubes <n>`, `count forest <trees> <kind>`: its counted work
//!   (development build).
//! - `count-once <n>`: one settled cubes tick's rows, pages, bytes and holds.
//! - `profile <n> <ticks>`: a steady cubes run for a function profiler.
//! - `arithmetic <n>`: the cube arithmetic in packed columns, checked bit for bit.
//! - `agree-cubes <n>`, `agree-forest <trees>`: the lines after the fixed script.
//! - `report <readings>`: the tables and the margins; exits 1 if the ports
//!   disagree, and lists every margin met or missed.
//! - `frame <n> <all|one-percent|still>`: one drawn cell's readings on this
//!   machine's adapter (release build).
//! - `frame-coverage <n> <file> [<width> <height>] [one-rate|small]`: the picture
//!   after 600 ticks, as RGBA bytes; the last word draws a port wrong on purpose.
//! - `frame-mask <file> <width> <height>`: a picture's covered pixels, as text.
//! - `frame-report <readings>`: the coverage check, the table and the margin;
//!   exits 1 if the pictures disagree.

use exact_game_compare::cubes::CubesArgs;
use exact_game_compare::cubes::Seeded;
use exact_game_compare::drive::{self, Cell, Kind};
use exact_game_compare::forest::Options;
use exact_game_compare::frame::gpu::{self, SIDE, SIZE};
use exact_game_compare::frame::table::{self, Mask};
use exact_game_compare::frame::{DrawnArgs, Turning};
use exact_game_compare::garden::{self, State as GardenState};
use exact_game_compare::{agree, report};
use std::path::Path;

fn cell(args: &[String]) -> Cell {
    let number = |i: usize| -> u32 { args[i].parse().expect("a count") };
    match args[0].as_str() {
        "cubes" => Cell::cubes(number(1)),
        "forest" => Cell::forest(number(1), Kind::parse(&args[2])),
        other => panic!("no workload `{other}`: cubes or forest"),
    }
}

/// The drawn cubes at a size, turning as a cell says.
fn drawn(n: u32, turning: Turning, seeded: Seeded) -> DrawnArgs {
    DrawnArgs {
        cubes: CubesArgs { n, seeded },
        turning,
    }
}

/// `frame-coverage`'s arguments after the file: a size, then a seed.
fn coverage(rest: &[String]) -> ([u32; 2], Seeded, f32) {
    let (size, rest) = match rest {
        [w, h, rest @ ..] if w.parse::<u32>().is_ok() => {
            ([w.parse().unwrap(), h.parse().expect("a height")], rest)
        }
        rest => (SIZE, rest),
    };
    match rest.first().map(String::as_str) {
        None => (size, Seeded::None, SIDE),
        Some("one-rate") => (size, Seeded::OneRate, SIDE),
        Some("small") => (size, Seeded::None, SIDE * 0.5),
        Some(other) => panic!("no seed `{other}`: one-rate or small"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize| -> u32 { args[i].parse().expect("a count") };
    match args.first().map(String::as_str) {
        Some("cubes" | "forest") => drive::cell(cell(&args)),
        Some("checkpoint") => drive::checkpoint(number(1)),
        Some("garden") => garden::cell(number(1), GardenState::parse(&args[2])),
        Some("garden-attribution") => exact_game_compare::garden_attribution::run(number(1), number(2) as usize),
        Some("garden-work") => garden::work(number(1), false, true),
        Some("garden-work-stepped") => garden::work(number(1), false, false),
        Some("garden-played-day") => garden::played_day(number(1)),
        Some("garden-work-seeded") => garden::work(number(1), true, true),
        Some("garden-checkpoint") => garden::checkpoint(number(1), GardenState::parse(&args[2])),
        Some("count") => drive::count(cell(&args[1..])),
        Some("count-once") => drive::count_once(number(1)),
        Some("profile") => drive::profile(number(1), number(2) as usize),
        Some("arithmetic") => drive::arithmetic(number(1)),
        Some("agree-cubes") => print!(
            "{}",
            agree::cubes(CubesArgs {
                n: number(1),
                ..CubesArgs::default()
            })
        ),
        Some("agree-forest") => print!(
            "{}",
            agree::forest(Options {
                trees: number(1),
                ..Options::default()
            })
        ),
        Some("agree-garden") => {
            print!("{}", garden::state(number(1), GardenState::parse(&args[2])))
        }
        Some("compare-garden") => {
            let exact2 = std::fs::read_to_string(&args[1]).expect("exact2 garden state");
            let exact3 = std::fs::read_to_string(&args[2]).expect("exact3 garden state");
            match garden::compare(&exact2, &exact3) {
                Ok(agreement) => println!("compared {}", agreement.compared),
                Err(refusal) => {
                    eprintln!("{refusal}");
                    std::process::exit(1);
                }
            }
        }
        Some(verb @ ("draw-probe" | "draw-samples")) => {
            let scene = drawn(number(1), Turning::parse(&args[2]), Seeded::None);
            let lit = match args.get(3).map(String::as_str) {
                None | Some("unlit") => false,
                Some("lit") => true,
                _ => panic!("choose lit or unlit"),
            };
            if let Err(error) = gpu::paired_cell(scene, verb == "draw-probe", lit) {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        Some("frame") => {
            let args = drawn(number(1), Turning::parse(&args[2]), Seeded::None);
            if let Err(error) = gpu::cell(args) {
                eprintln!("the frame cell did not run: {error}");
                std::process::exit(1);
            }
        }
        Some("frame-coverage") => {
            let (size, seeded, side) = coverage(&args[3..]);
            let drawn = drawn(number(1), Turning::All, seeded);
            match gpu::coverage(drawn, side, size) {
                Ok(bytes) => std::fs::write(&args[2], bytes).expect("the picture is written"),
                Err(error) => {
                    eprintln!("no picture: {error}");
                    std::process::exit(1);
                }
            }
        }
        Some("frame-mask") => {
            let bytes = std::fs::read(&args[1]).expect("a picture");
            match Mask::of(&bytes, [number(2), number(3)]) {
                Ok(mask) => print!("{}", mask.text()),
                Err(refusal) => {
                    eprintln!("no mask: {refusal}");
                    std::process::exit(1);
                }
            }
        }
        Some("frame-report") => match table::report(Path::new(&args[1])) {
            Ok((tables, verdicts)) => {
                println!("## Margin\n");
                println!("| margin | verdict | reading |");
                println!("|---|---|---|");
                for v in &verdicts {
                    let met = if v.met { "met" } else { "**missed**" };
                    println!("| {} | {met} | {} |", v.margin, v.reading);
                }
                println!("\n{tables}");
            }
            Err(refusal) => {
                eprintln!("the pictures disagree, so no timing is reported: {refusal}");
                std::process::exit(1);
            }
        },
        Some("report") => match report::report(Path::new(&args[1])) {
            Ok((tables, verdicts)) => {
                println!("{tables}");
                println!("## Margins\n");
                println!("| margin | verdict | reading |");
                println!("|---|---|---|");
                for v in &verdicts {
                    let met = if v.met { "met" } else { "**missed**" };
                    println!("| {} | {met} | {} |", v.margin, v.reading);
                }
            }
            Err(refusal) => {
                eprintln!("the ports disagree, so no timing is reported: {refusal}");
                std::process::exit(1);
            }
        },
        _ => panic!(
            "usage: cubes <n> | forest <trees> <day|night|fell> | garden <n> <state> | garden-work <n> | garden-work-seeded <n> | \
             checkpoint <entities> | garden-checkpoint <n> <state> | \
             count <cubes|forest> … | count-once <n> | profile <n> <ticks> | arithmetic <n> | \
             agree-cubes <n> | agree-forest <trees> | agree-garden <n> <state> | \
             compare-garden <exact2> <exact3> | report <dir> | \
             frame <n> <cell> | frame-coverage <n> <file> … | frame-mask <file> <w> <h> | \
             frame-report <dir>"
        ),
    }
}
