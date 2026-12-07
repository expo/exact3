//! Wave 1 D3.3 unwind/overflow tick-budget falsification gate and Apple Metal
//! M3/M4 resting + suspension lifecycle checks (`LLP 1221.000` D3.3, D4.2).
#![cfg(target_os = "macos")]

use exact_apple_world::{AppleWindow, RenderedWorld, Sides, WorldSession};
use exact_game_host::{Frame, FrameClock, HostTime, Made, ViewFacts, WallTime, World};
use exact_game_render_core::{Renderer, ShaderKeys};
use exact_gpu_bake::{bake_game, shader_key, GameShaderLedger, GameTarget, ShaderRequest};
use exact_gpu_device::{Capabilities, Command, VertexLayout};
use exact_gpu_manifest::{MetalMathMode, MetalTarget};
use exact_gpu_metal::WINDOW_FORMAT;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PERIOD: u64 = 16_666_667;
const WIDTH: u32 = 272;
const HEIGHT: u32 = 272;

fn facts() -> ViewFacts {
    ViewFacts {
        points: [WIDTH as f32, HEIGHT as f32],
        scale: 1.0,
        safe: [0.0; 4],
    }
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    pred()
}

fn measure_tick_p95_us(
    mut world: Box<dyn World<exact_game_hosted::DeviceEvent>>,
    frames: usize,
) -> (f64, f64) {
    world
        .shaders(WINDOW_FORMAT, 1, &mut |_| Ok(()))
        .expect("shaders");
    world.view(facts()).expect("view");
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    // Warm up 16 frames before measuring steady-state tick + frame encoding cost.
    for i in 0..16u64 {
        frame.commands.clear();
        frame.bytes.clear();
        world
            .frame(
                FrameClock {
                    began: HostTime(i * PERIOD),
                    target: HostTime((i + 1) * PERIOD),
                    period: PERIOD,
                },
                &mut frame,
            )
            .expect("warmup frame");
    }
    let mut samples_us = Vec::with_capacity(frames);
    for i in 16..(16 + frames as u64) {
        frame.commands.clear();
        frame.bytes.clear();
        let t0 = Instant::now();
        world
            .frame(
                FrameClock {
                    began: HostTime(i * PERIOD),
                    target: HostTime((i + 1) * PERIOD),
                    period: PERIOD,
                },
                &mut frame,
            )
            .expect("measured frame");
        samples_us.push(t0.elapsed().as_nanos() as f64 / 1_000.0);
    }
    samples_us.sort_by(|a, b| a.total_cmp(b));
    let p50 = samples_us[samples_us.len() / 2];
    let p95 = samples_us[(samples_us.len() * 95) / 100];
    (p50, p95)
}

#[test]
fn d33_release_tick_p95_stays_within_d9_planar_and_spatial_bars() {
    let Made::Ready { world: drift, .. } = exact_game_drift::hosted_from_args("{}", None)
        .expect("drift")
        .into_made(None, WallTime(0))
        .expect("made")
    else {
        panic!("unexpected set-aside");
    };
    let Made::Ready { world: greybox, .. } = exact_game_greybox::hosted_from_args("{}", None)
        .expect("greybox")
        .into_made(None, WallTime(0))
        .expect("made")
    else {
        panic!("unexpected set-aside");
    };
    let Made::Ready {
        world: plant_life, ..
    } = exact_game_plant_life::contract_hud::hosted_with_bundle(
        exact_game_plant_life::Args::default(),
        None,
    )
    .expect("plant-life")
    .into_made(None, WallTime(0))
    .expect("made")
    else {
        panic!("unexpected set-aside");
    };
    let (drift_p50, drift_p95) = measure_tick_p95_us(drift, 300);
    let (grey_p50, grey_p95) = measure_tick_p95_us(greybox, 300);
    let (pl_p50, pl_p95) = measure_tick_p95_us(plant_life, 300);
    eprintln!(
        "d33_tick_readings: drift p50={drift_p50:.1}us p95={drift_p95:.1}us (bar <=4000us); greybox p50={grey_p50:.1}us p95={grey_p95:.1}us (bar <=12000us); plant-life p50={pl_p50:.1}us p95={pl_p95:.1}us (bar <=12000us)"
    );
    let mult = if cfg!(debug_assertions) { 4.0 } else { 1.0 };
    assert!(
        drift_p95 <= 4_000.0 * mult,
        "drift tick p95 {drift_p95:.1}us exceeded D9 planar bar"
    );
    assert!(
        grey_p95 <= 12_000.0 * mult,
        "greybox tick p95 {grey_p95:.1}us exceeded D9 spatial bar"
    );
    assert!(
        pl_p95 <= 12_000.0 * mult,
        "plant-life tick p95 {pl_p95:.1}us exceeded D9 spatial bar"
    );
}

fn bake_drift_metal() -> Vec<u8> {
    let Made::Ready { mut world, .. } = exact_game_drift::hosted_from_args("{}", None)
        .unwrap()
        .into_made(None, WallTime(0))
        .unwrap()
    else {
        panic!("set-aside");
    };
    world.shaders(WINDOW_FORMAT, 0, &mut |_| Ok(())).unwrap();
    world.view(facts()).unwrap();
    let mut modules: Vec<(String, Vec<Vec<VertexLayout>>)> = Vec::new();
    let mut handles = BTreeMap::new();
    for idx in 0..4 {
        let mut frame = Frame {
            commands: Vec::new(),
            bytes: Vec::new(),
        };
        world
            .frame(
                FrameClock {
                    began: HostTime(idx * PERIOD),
                    target: HostTime((idx + 1) * PERIOD),
                    period: PERIOD,
                },
                &mut frame,
            )
            .unwrap();
        for cmd in &frame.commands {
            match cmd {
                Command::CreateShaderModule(h, code, _) => {
                    let s = String::from_utf8(
                        frame.bytes[code.offset as usize..][..code.length as usize].to_vec(),
                    )
                    .unwrap();
                    let i = modules
                        .iter()
                        .position(|(t, _)| *t == s)
                        .unwrap_or_else(|| {
                            modules.push((s, Vec::new()));
                            modules.len() - 1
                        });
                    handles.insert(h.index, i);
                }
                Command::CreateRenderPipeline(_, desc) => {
                    let ls = &mut modules[handles[&desc.shader.index]].1;
                    if !ls.contains(&desc.vertices) {
                        ls.push(desc.vertices.clone());
                    }
                }
                _ => {}
            }
        }
    }
    let mut reqs = Vec::new();
    for (text, ls) in &modules {
        for layout in ls {
            reqs.push(ShaderRequest {
                source_sha256: exact_gpu_manifest::sha256(text.as_bytes()),
                wgsl: text,
                vertices: layout,
            });
        }
    }
    let ledger: GameShaderLedger<'_> = [("drift", reqs)].into();
    let manifest = bake_game(
        &ledger,
        "drift",
        &GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast),
    )
    .unwrap();
    let mut r = Renderer::new(Capabilities::default(), 1, 0);
    r.record_selections().unwrap();
    exact_game_drift::interactive::producers(&mut r);
    let keys: ShaderKeys = r
        .shader_table(|t| shader_key(t).expect("key"))
        .expect("table");
    [keys.encode(), manifest].concat()
}

#[test]
fn m3_m4_rendered_world_rests_when_hidden_and_recovers_after_suspend() {
    let bundle = bake_drift_metal();
    let wake = Arc::new(|| {});
    let sides = Sides::new(wake);
    let sides_inner = sides.clone();
    let session = WorldSession::start_rendered(
        "drift-m3-m4",
        AppleWindow::Standalone,
        facts(),
        sides,
        None,
        move |_args, kept, at| {
            let hosted = exact_game_drift::hosted_from_args("{}", Some(&bundle))?;
            RenderedWorld::from_hosted(hosted, sides_inner, kept, at)
        },
    )
    .expect("start_rendered");

    assert!(
        wait_until(Duration::from_secs(5), || session.pictures() >= 1),
        "drift should render initial pictures before hiding"
    );
    // M3: hiding stops pacing so zero extra pictures are produced while hidden.
    assert!(session.set_visible(false));
    std::thread::sleep(Duration::from_millis(80));
    let hidden_count = session.pictures();
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        session.pictures(),
        hidden_count,
        "M3: hidden RenderedWorld must rest without drawing extra pictures"
    );

    // M4: suspend (backgrounding) saves cleanly and foreground resume continues rendering.
    assert!(session.set_suspended(true));
    assert!(
        wait_until(Duration::from_secs(5), || session.saved().is_some()),
        "M4: suspension must capture a durable save"
    );
    assert!(session.set_suspended(false));
    assert!(session.set_visible(true));
    assert!(
        wait_until(Duration::from_secs(5), || session.pictures() > hidden_count),
        "M4: resumed visible RenderedWorld must resume producing pictures (pics={}, hidden={}, ended={}, refusal={:?})", session.pictures(), hidden_count, session.ended(), session.refusal()
    );
    assert_eq!(session.refusal(), None);
    session.close();
}
