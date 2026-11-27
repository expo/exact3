//! What a frame of the drawn garden costs the CPU, natively: a tick, its present and
//! the renderer's advance and frame, at 2,000 and 21,100 plants, at rest and with
//! one plant in a hundred tended each tick; growth drawn smoothly and by stage;
//! the garden drawn with its art, every group arrived.
//! A reading, not a check:
//!
//! `cargo test --release -p exact-game-plant-life --test frame -- --ignored --nocapture`

mod support;

use exact_game_core::{Settings, Size, View, ViewId};
use exact_game_gpu_target::*;
use exact_game_plant_life::*;
use std::time::{Duration, Instant};
use support::*;

mod exact_game_gpu_target {
    pub use exact_gpu_device::{Capabilities, Command as Device, Handle, PresentTarget};
}

fn stats(times: &mut [Duration]) -> (f64, f64, f64) {
    times.sort();
    let us = |d: Duration| d.as_secs_f64() * 1e6;
    let mean = times.iter().map(|d| us(*d)).sum::<f64>() / times.len() as f64;
    (us(times[times.len() / 2]), mean, us(times[times.len() - 1]))
}

#[test]
#[ignore = "a measurement, not a check"]
fn the_cost_of_a_frame_of_the_drawn_garden() {
    let settings = Settings::default();
    let frames: u32 = std::env::var("FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60);
    let baked = support::art::baked();
    println!("plants smooth changing | tick µs | present µs | render advance µs | frame µs | total median/mean/worst µs | look rows | uploaded B | draws (instances)");
    for plants in [2_000u32, 21_100] {
        for smooth in [false, true] {
            for changing in [false, true] {
                let mut g = Garden::of(
                    exact_game_core::Sim::new::<Drawn>(Args::default(), 3, IDENTITY).unwrap(),
                );
                g.send(Command::Fill(plants));
                if !smooth {
                    g.tap("smooth");
                }
                g.step(s(16 * 60));
                let mut view = View::new(
                    ViewId(0),
                    Size {
                        width: 1280.0,
                        height: 720.0,
                    },
                    1.0,
                )
                .lit();
                let mut renderer =
                    exact_game_render_core::Renderer::new(Capabilities::default(), 1, 1);
                host::producers(&mut renderer);
                exact_game_plant_life::art::arrive_all(
                    &mut renderer,
                    &baked.catalogue,
                    &baked.records,
                )
                .unwrap();
                renderer.advance(&mut g.sim, &mut [&mut view], 1, &settings);
                let target = PresentTarget::SharedTexture(Handle::new(0, 1));
                let _ = renderer.frame(&g.sim, &view, 1.0, target.clone());
                let tended: Vec<_> = g
                    .r()
                    .query::<&Plant>()
                    .iter()
                    .map(|(e, _)| e)
                    .step_by(100)
                    .collect();
                let (mut ticks, mut presents, mut syncs, mut draws, mut totals) =
                    (vec![], vec![], vec![], vec![], vec![]);
                let (mut rows, mut bytes, mut calls, mut instances) = (0u64, 0u64, 0u64, 0u64);
                for frame in 0..frames {
                    if changing {
                        let flip = frame % 2 == 0;
                        g.edit(|w| {
                            for &e in &tended {
                                w.require_mut::<Plant>(e).watered = flip;
                            }
                        });
                    }
                    let start = Instant::now();
                    g.sim.step(1);
                    let ticked = Instant::now();
                    let report = g.sim.present(&settings);
                    let presented = Instant::now();
                    let before = renderer.counters().bytes_uploaded;
                    renderer.sync(&g.sim, &[]);
                    g.sim.view(&mut view, &settings);
                    renderer.sync(&g.sim, &[&view]);
                    let synced = Instant::now();
                    let f = renderer.frame(&g.sim, &view, 1.0, target.clone());
                    let drawn = Instant::now();
                    for c in &f.commands {
                        if let Device::Draw(_, n) | Device::DrawIndexed(_, _, n) = c {
                            (calls, instances) =
                                (calls + 1, instances + u64::from(n.end - n.start));
                        }
                    }
                    bytes += renderer.counters().bytes_uploaded - before;
                    rows += report.added + report.changed + report.removed;
                    ticks.push(ticked - start);
                    presents.push(presented - ticked);
                    syncs.push(synced - presented);
                    draws.push(drawn - synced);
                    totals.push(drawn - start);
                }
                let (tm, pm, sm, dm) = (
                    stats(&mut ticks).0,
                    stats(&mut presents).0,
                    stats(&mut syncs).0,
                    stats(&mut draws).0,
                );
                let (median, mean, worst) = stats(&mut totals);
                println!(
                    "{plants} {smooth} {changing} | {tm:.0} | {pm:.0} | {sm:.0} | {dm:.0} | {median:.0}/{mean:.0}/{worst:.0} | {} | {} | {} ({})",
                    rows / u64::from(frames),
                    bytes / u64::from(frames),
                    calls / u64::from(frames),
                    instances / u64::from(frames)
                );
            }
        }
    }
}
