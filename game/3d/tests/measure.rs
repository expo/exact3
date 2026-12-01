//! What the example costs the CPU a tick and a frame at 1,000 and 8,000 solids,
//! all moving and all still. A reading, not a bound:
//! `cargo test --release -p exact-game-3d --test suite -- --ignored --nocapture --exact measure::the_example_costs measure::the_passes_draw`.
#![cfg(not(target_arch = "wasm32"))]
use crate::scene;

use exact_game_core::Settings;
use scene::{draw, prepare, Args};
use std::time::Instant;

fn median(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

#[test]
#[ignore]
fn the_example_costs() {
    for count in [1_000, 8_000] {
        for moving in [false, true] {
            let (mut sim, mut view, mut renderer) = prepare(Args { count, moving });
            draw(&sim, &view, &mut renderer, 1.0, true);
            let (mut ticks, mut frames) = (Vec::new(), Vec::new());
            for _ in 0..200 {
                let start = Instant::now();
                renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
                ticks.push(start.elapsed().as_secs_f64() * 1e6);
                let start = Instant::now();
                std::hint::black_box(draw(&sim, &view, &mut renderer, 0.5, false));
                frames.push(start.elapsed().as_secs_f64() * 1e6);
            }
            println!(
                "{count} solids, {}: advance {:.1} µs, frame {:.1} µs",
                if moving { "moving" } else { "still" },
                median(ticks),
                median(frames)
            );
        }
    }
}

/// L8's reading: with nothing culled on the CPU, the draws and the vertices
/// each pass of a shadowed frame of the example asks for, at 1,000 and 8,000
/// solids beside its own: the three cascades, the scene, the effects and the
/// pass after them, in that order.
#[test]
#[ignore]
fn the_passes_draw() {
    use exact_gpu_device::Command;
    for count in [1_000, 8_000] {
        let args = Args {
            count,
            ..Args::default()
        };
        let solids = scene::shadowed_solids();
        let (sim, view, mut renderer) = scene::prepare_as::<true>(args, solids);
        let frame = draw(&sim, &view, &mut renderer, 1.0, true);
        let mut passes: Vec<(u64, u64)> = Vec::new();
        for command in &frame.commands {
            match command {
                Command::BeginRenderPass(_) => passes.push((0, 0)),
                Command::DrawIndexed(indices, _, instances) => {
                    let pass = passes.last_mut().expect("a draw inside a pass");
                    let n = (indices.end - indices.start) as u64;
                    pass.0 += 1;
                    pass.1 += n * (instances.end - instances.start) as u64;
                }
                Command::Draw(vertices, instances) => {
                    let pass = passes.last_mut().expect("a draw inside a pass");
                    let n = (vertices.end - vertices.start) as u64;
                    pass.0 += 1;
                    pass.1 += n * (instances.end - instances.start) as u64;
                }
                _ => {}
            }
        }
        let total: u64 = passes.iter().map(|p| p.1).sum();
        println!("{count} solids: (draws, vertices) by pass {passes:?}; {total} vertices");
    }
}
