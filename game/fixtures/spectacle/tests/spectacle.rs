//! End-to-end simulation, determinism, interaction, and headless real-GPU
//! rendering tests across all four Exact3 Spectacle showstopper scenes (LLP 1208).

use exact_game_core::{
    InputEvent, InputKind, Player, Pointer, PointerPhase, Settings, Sim, Size, View, ViewId,
};
use exact_game_render_core::{Renderer, SampleCount, TARGET_FORMAT};
use exact_game_spectacle::{
    hud::{self, SAY},
    producers, Args, SpectacleGame, State, IDENTITY, SEED,
};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, ReplyBody, Size as GpuSize,
    SubmissionId, Texture, TextureDesc, TextureUsage,
};
use exact_gpu_wgpu::WgpuDevice;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 200;

fn say(sim: &mut Sim, text: &str) {
    sim.send(SAY, text.to_string()).expect("send say");
}

fn run_gpu_frame(gpu: &mut WgpuDevice, sub_id: &mut u64, frame: &Frame) -> Vec<u8> {
    *sub_id += 1;
    gpu.submit(SubmissionId(*sub_id), frame);
    let wanted = frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::ReadTexture { .. }))
        .count();
    let mut got: Vec<Vec<u8>> = Vec::new();
    let watchdog = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while got.len() < wanted {
        for reply in gpu.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } => got.push(bytes),
                ReplyBody::Fault { reason, .. } => panic!("GPU fault: {reason}"),
                ReplyBody::Refused(r) => panic!("GPU refused: {r:?}"),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < watchdog, "GPU readback timeout");
        std::thread::yield_now();
    }
    got.pop().unwrap_or_default()
}

fn render_scene(
    sim: &Sim,
    view: &View,
    renderer: &mut Renderer,
    gpu: &mut WgpuDevice,
    tex: Handle<Texture>,
    sub_id: &mut u64,
) -> Vec<u8> {
    let mut frame = renderer.frame(sim, view, 0.5, PresentTarget::SharedTexture(tex));
    frame.commands.insert(
        frame.commands.len().saturating_sub(1),
        Command::ReadTexture {
            texture: tex,
            into: 1,
        },
    );
    let bytes = run_gpu_frame(gpu, sub_id, &frame);
    assert_eq!(bytes.len(), (WIDTH * HEIGHT * 4) as usize);
    bytes
}

fn dump_ppm(name: &str, w: u32, h: u32, rgba: &[u8]) {
    let Ok(dir) = std::env::var("SPECTACLE_DUMP_DIR") else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    out.reserve((w * h * 3) as usize);
    for px in rgba.chunks_exact(4) {
        out.extend_from_slice(&px[0..3]);
    }
    let _ = std::fs::write(format!("{dir}/{name}.ppm"), out);
}

fn image_stats(pixels: &[u8]) -> (f32, f32, usize) {
    let mut sum = 0.0f64;
    let mut max_lum = 0.0f32;
    let mut non_black = 0usize;
    for px in pixels.chunks_exact(4) {
        let l = (0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32) / 255.0;
        sum += f64::from(l);
        if l > max_lum {
            max_lum = l;
        }
        if px[0] > 8 || px[1] > 8 || px[2] > 8 {
            non_black += 1;
        }
    }
    let mean = (sum / (pixels.len() / 4) as f64) as f32;
    (mean, max_lum, non_black)
}

fn mean_abs_diff(a: &[u8], b: &[u8]) -> f32 {
    let mut sum = 0u64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        sum += u64::from(x.abs_diff(y));
    }
    sum as f32 / a.len().max(1) as f32
}

#[test]
fn hud_commands_and_json_roundtrip_without_format_floats() {
    assert_eq!(hud::parse_command("scene 0"), Some(hud::Command::Scene(0)));
    assert_eq!(hud::parse_command("scene 3"), Some(hud::Command::Scene(3)));
    assert_eq!(hud::parse_command("scene 4"), None);
    assert_eq!(hud::parse_command("act"), Some(hud::Command::Act));
    assert_eq!(
        hud::parse_command("secondary"),
        Some(hud::Command::Secondary)
    );
    assert_eq!(
        hud::parse_command("toggle_gi"),
        Some(hud::Command::ToggleGi)
    );
    assert_eq!(hud::parse_command("zoom -2"), Some(hud::Command::Zoom(-2)));

    let st = State::new(2);
    let json = hud::encode_hud_json(&st.snapshot());
    assert!(json.contains("\"scene\":2"));
    assert!(json.contains("\"title\":\"Demolition Yard\""));
    assert!(json.contains("\"intact\":true"));
}

#[test]
fn determinism_and_save_load_across_scene_switches_and_actions() {
    let run = |with_save_reload: bool| -> u64 {
        let mut sim = Sim::new::<SpectacleGame>(Args::default(), SEED, IDENTITY).unwrap();
        for t in 0..180u64 {
            match t {
                5 => say(&mut sim, "act"),         // launch lantern in Scene 0
                20 => say(&mut sim, "scene 1"),    // switch to Harbor
                40 => say(&mut sim, "sea"),        // ramp to Storm
                70 => say(&mut sim, "scene 2"),    // switch to Demolition Yard
                80 => say(&mut sim, "act"),        // detonate watchtower + chain barrels
                120 => say(&mut sim, "scene 3"),   // switch to Wind Pavilion
                135 => say(&mut sim, "act"),       // trigger crosswind gust
                145 => say(&mut sim, "secondary"), // drop jelly
                _ => {}
            }
            sim.step(1);
            if with_save_reload && t == 95 {
                let saved = sim.save();
                sim = Sim::load::<SpectacleGame>(&saved).expect("load spectacle save");
            }
        }
        sim.hash()
    };

    let h_fresh = run(false);
    let h_reloaded = run(true);
    assert_eq!(
        h_fresh, h_reloaded,
        "spectacle save/load mid-chain-detonation must remain bit-exact"
    );
}

#[test]
fn pointer_orbit_and_tap_interaction_work_across_scenes() {
    let mut sim = Sim::new::<SpectacleGame>(Args::default(), SEED, IDENTITY).unwrap();
    let initial_yaw = sim.world().resource::<State>().camera.yaw;

    // Drag > 6 pt orbits camera without triggering tap interaction.
    let view_size = [960 * 64, 640 * 64];
    sim.input(InputEvent {
        at: sim.tick(),
        player: Player(0),
        kind: InputKind::Pointer(Pointer {
            position: [400 * 64, 300 * 64],
            view_size,
            view: 0,
            phase: PointerPhase::Down,
            ray: None,
        }),
    })
    .unwrap();
    sim.step(1);
    sim.input(InputEvent {
        at: sim.tick(),
        player: Player(0),
        kind: InputKind::Pointer(Pointer {
            position: [460 * 64, 320 * 64],
            view_size,
            view: 0,
            phase: PointerPhase::Move,
            ray: None,
        }),
    })
    .unwrap();
    sim.step(1);
    sim.input(InputEvent {
        at: sim.tick(),
        player: Player(0),
        kind: InputKind::Pointer(Pointer {
            position: [460 * 64, 320 * 64],
            view_size,
            view: 0,
            phase: PointerPhase::Up,
            ray: None,
        }),
    })
    .unwrap();
    sim.step(1);
    let orbited_yaw = sim.world().resource::<State>().camera.yaw;
    assert!(
        (orbited_yaw - initial_yaw).abs() > 0.1,
        "drag must orbit camera yaw"
    );

    // Quick tap (< 6 pt) on Scene 2 triggers pinpoint blast.
    say(&mut sim, "scene 2");
    sim.step(1);
    assert!(sim.world().resource::<State>().blast_intact);
    sim.input(InputEvent {
        at: sim.tick(),
        player: Player(0),
        kind: InputKind::Pointer(Pointer {
            position: [480 * 64, 320 * 64],
            view_size,
            view: 0,
            phase: PointerPhase::Down,
            ray: None,
        }),
    })
    .unwrap();
    sim.step(1);
    sim.input(InputEvent {
        at: sim.tick(),
        player: Player(0),
        kind: InputKind::Pointer(Pointer {
            position: [481 * 64, 321 * 64],
            view_size,
            view: 0,
            phase: PointerPhase::Up,
            ray: None,
        }),
    })
    .unwrap();
    sim.step(1);
    assert!(
        !sim.world().resource::<State>().blast_intact,
        "tap in Demolition Yard must detonate"
    );
}

#[test]
fn headless_gpu_renders_all_four_showstopper_scenes_cleanly() {
    let mut gpu =
        pollster::block_on(WgpuDevice::new(Capabilities::default())).expect("headless wgpu device");
    let mut sim = Sim::new::<SpectacleGame>(Args::default(), SEED, IDENTITY).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: WIDTH as f32,
            height: HEIGHT as f32,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, IDENTITY.logic);
    producers(&mut renderer);
    let settings = Settings::default();

    let tex = Handle::new(0, 1);
    let init = Frame {
        commands: vec![Command::CreateTexture(
            tex,
            TextureDesc {
                size: GpuSize {
                    width: WIDTH,
                    height: HEIGHT,
                },
                format: TARGET_FORMAT,
                usage: TextureUsage::RENDER_ATTACHMENT
                    | TextureUsage::TEXTURE_BINDING
                    | TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        )],
        bytes: Vec::new(),
    };
    let mut sub_id = 0u64;
    let _ = run_gpu_frame(&mut gpu, &mut sub_id, &init);

    // 1. Scene 0 — Lantern Dusk Valley (GI + volumetric god rays + AgX)
    renderer.advance(&mut sim, &mut [&mut view], 8, &settings);
    let dusk_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    dump_ppm("scene0_dusk", WIDTH, HEIGHT, &dusk_px);
    let (dusk_mean, dusk_max, dusk_lit) = image_stats(&dusk_px);
    eprintln!("Scene 0 Dusk: mean={dusk_mean:.3} max={dusk_max:.3} lit={dusk_lit}");
    assert!(
        dusk_mean > 0.08 && dusk_max > 0.55 && dusk_lit > (WIDTH * HEIGHT / 2) as usize,
        "Scene 0 (Lantern Dusk) rendered too dark: mean={dusk_mean} max={dusk_max} lit={dusk_lit}"
    );

    // Toggle GI off and confirm Radiance Cascades visibly changes courtyard illumination!
    say(&mut sim, "toggle_gi");
    renderer.advance(&mut sim, &mut [&mut view], 2, &settings);
    let dusk_no_gi = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    let gi_diff = mean_abs_diff(&dusk_px, &dusk_no_gi);
    eprintln!("Scene 0 GI toggle diff={gi_diff:.3}");
    assert!(
        gi_diff > 0.5,
        "toggling Radiance Cascades GI should visibly change Scene 0 pixels (diff={gi_diff})"
    );

    // 2. Scene 1 — Storm Harbor (Gerstner ocean water + buoyancy + pier + lighthouse)
    say(&mut sim, "scene 1");
    renderer.advance(&mut sim, &mut [&mut view], 35, &settings);
    let harbor_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    dump_ppm("scene1_harbor", WIDTH, HEIGHT, &harbor_px);
    let (harbor_mean, harbor_max, harbor_lit) = image_stats(&harbor_px);
    eprintln!("Scene 1 Harbor: mean={harbor_mean:.3} max={harbor_max:.3} lit={harbor_lit}");
    assert!(
        harbor_mean > 0.10 && harbor_max > 0.55 && harbor_lit > (WIDTH * HEIGHT / 2) as usize,
        "Scene 1 (Storm Harbor) rendered too dark: mean={harbor_mean} max={harbor_max} lit={harbor_lit}"
    );
    assert!(
        mean_abs_diff(&dusk_px, &harbor_px) > 12.0,
        "Scene 1 must render visually distinct from Scene 0"
    );

    // 3. Scene 2 — Demolition Yard (intact watchtower + active chain detonation + fireball + shockwave + scorch)
    say(&mut sim, "scene 2");
    renderer.advance(&mut sim, &mut [&mut view], 2, &settings);
    let blast_intact_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    dump_ppm("scene2_intact", WIDTH, HEIGHT, &blast_intact_px);
    say(&mut sim, "act");
    renderer.advance(&mut sim, &mut [&mut view], 16, &settings);
    let blast_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    dump_ppm("scene2_blast", WIDTH, HEIGHT, &blast_px);
    let (blast_mean, blast_max, blast_lit) = image_stats(&blast_px);
    eprintln!("Scene 2 Blast: mean={blast_mean:.3} max={blast_max:.3} lit={blast_lit}");
    assert!(
        blast_mean > 0.10 && blast_max > 0.65 && blast_lit > (WIDTH * HEIGHT / 2) as usize,
        "Scene 2 (Demolition Yard) rendered too dark: mean={blast_mean} max={blast_max} lit={blast_lit}"
    );
    assert!(
        mean_abs_diff(&harbor_px, &blast_px) > 12.0,
        "Scene 2 must render visually distinct from Scene 1"
    );

    // 4. Scene 3 — Wind Pavilion (XPBD cloth banners + swinging ropes + bouncing jellies)
    say(&mut sim, "scene 3");
    renderer.advance(&mut sim, &mut [&mut view], 42, &settings);
    let soft_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    dump_ppm("scene3_soft", WIDTH, HEIGHT, &soft_px);
    let (soft_mean, soft_max, soft_lit) = image_stats(&soft_px);
    eprintln!("Scene 3 Soft: mean={soft_mean:.3} max={soft_max:.3} lit={soft_lit}");
    assert!(
        soft_mean > 0.10 && soft_max > 0.55 && soft_lit > (WIDTH * HEIGHT / 2) as usize,
        "Scene 3 (Wind Pavilion) rendered too dark: mean={soft_mean} max={soft_max} lit={soft_lit}"
    );
    assert!(
        mean_abs_diff(&blast_px, &soft_px) > 12.0,
        "Scene 3 must render visually distinct from Scene 2"
    );

    // Verify clean round-trip switch back to Scene 0 with zero GPU errors
    say(&mut sim, "scene 0");
    renderer.advance(&mut sim, &mut [&mut view], 4, &settings);
    let back_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    let (back_mean, _, _) = image_stats(&back_px);
    assert!(back_mean > 0.08, "return to Scene 0 must render cleanly");
}
