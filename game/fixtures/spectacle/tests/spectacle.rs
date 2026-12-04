//! End-to-end simulation, determinism, interaction, and headless real-GPU
//! rendering tests across all six Exact3 Spectacle showstopper scenes (LLP 1208).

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
    assert_eq!(hud::parse_command("scene 4"), Some(hud::Command::Scene(4)));
    assert_eq!(hud::parse_command("scene 5"), Some(hud::Command::Scene(5)));
    assert_eq!(hud::parse_command("scene 6"), None);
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
    assert!(json.contains("\"flying\":false"));
    let citadel = hud::encode_hud_json(&State::new(4).snapshot());
    assert!(citadel.contains("\"title\":\"Cliff Citadel\""));
    assert!(citadel.contains("\"flying\":true"));
    let woods = hud::encode_hud_json(&State::new(5).snapshot());
    assert!(woods.contains("\"title\":\"Beechwood\""));
    assert!(woods.contains("\"flying\":true"));
}

#[test]
fn determinism_and_save_load_across_scene_switches_and_actions() {
    let run = |with_save_reload: bool| -> u64 {
        let mut sim = Sim::new::<SpectacleGame>(Args::default(), SEED, IDENTITY).unwrap();
        for t in 0..230u64 {
            match t {
                5 => say(&mut sim, "act"),         // launch lantern in Scene 0
                20 => say(&mut sim, "scene 1"),    // switch to Harbor
                40 => say(&mut sim, "sea"),        // ramp to Storm
                70 => say(&mut sim, "scene 2"),    // switch to Demolition Yard
                80 => say(&mut sim, "act"),        // detonate watchtower + chain barrels
                120 => say(&mut sim, "scene 3"),   // switch to Wind Pavilion
                135 => say(&mut sim, "act"),       // trigger crosswind gust
                145 => say(&mut sim, "secondary"), // drop jelly
                170 => say(&mut sim, "scene 4"),   // switch to Cliff Citadel, in flight
                185 => say(&mut sim, "act"),       // kindle another roof
                200 => say(&mut sim, "secondary"), // land the flight
                _ => {}
            }
            sim.step(1);
            if with_save_reload && (t == 95 || t == 125 || t == 192) {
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

/// The wood's walk, its look and its gust are session state: a save and load
/// mid-walk, after a gust and a stop, is bit-exact, and the view it draws is the
/// same.
#[test]
fn woods_save_and_load_mid_walk_after_a_gust_stays_bit_exact() {
    let run = |with_save_reload: bool| -> (u64, State) {
        let mut sim = Sim::new::<SpectacleGame>(Args { scene: 5 }, SEED, IDENTITY).unwrap();
        for t in 0..160u64 {
            match t {
                20 => say(&mut sim, "act"),
                70 => say(&mut sim, "secondary"),
                110 => say(&mut sim, "secondary"),
                _ => {}
            }
            sim.step(1);
            if with_save_reload && (t == 40 || t == 90) {
                let saved = sim.save();
                sim = Sim::load::<SpectacleGame>(&saved).expect("load spectacle save");
            }
        }
        let st = *sim.world().resource::<State>();
        (sim.hash(), st)
    };
    let ((fresh, st), (reloaded, _)) = (run(false), run(true));
    assert_eq!(
        fresh, reloaded,
        "the wood's walk and gust survive save and load"
    );
    // It walked for all but the forty ticks it stood still, and the gust began at
    // the tick its command was read, after twenty.
    assert_eq!(
        (st.flight_ticks, st.gust, st.flying),
        (120, 20, true),
        "the walk stops and goes on, and the gust is kept"
    );
}

#[test]
fn citadel_save_and_load_mid_flight_among_fires_stays_bit_exact() {
    let run = |with_save_reload: bool| -> u64 {
        let mut sim = Sim::new::<SpectacleGame>(Args { scene: 4 }, SEED, IDENTITY).unwrap();
        for t in 0..160u64 {
            match t {
                20 => say(&mut sim, "act"),
                70 => say(&mut sim, "secondary"),
                110 => say(&mut sim, "secondary"),
                _ => {}
            }
            sim.step(1);
            if with_save_reload && (t == 40 || t == 90) {
                let saved = sim.save();
                sim = Sim::load::<SpectacleGame>(&saved).expect("load spectacle save");
            }
        }
        sim.hash()
    };
    assert_eq!(
        run(false),
        run(true),
        "the citadel's flight and fires survive save and load"
    );
}

#[test]
fn citadel_flies_its_path_kindles_roofs_and_lands_into_an_orbit() {
    let mut sim = Sim::new::<SpectacleGame>(Args { scene: 4 }, SEED, IDENTITY).unwrap();
    let fires = |sim: &Sim| {
        sim.world()
            .resource::<exact_game_spectacle::scene_citadel::CitadelFires>()
            .count
    };
    assert!(
        sim.world().resource::<State>().flying,
        "the citadel opens in flight"
    );
    assert_eq!(fires(&sim), 4, "the citadel opens with its quarter burning");
    let (eye0, _) = exact_game_spectacle::scene_citadel::flight(0.0);
    let (eye1, _) = exact_game_spectacle::scene_citadel::flight(10.0);
    assert!(
        (eye1 - eye0).length() > 10.0,
        "the flight carries the eye across the scene"
    );

    say(&mut sim, "act");
    sim.step(2);
    assert_eq!(fires(&sim), 5, "Kindle sets another roof alight");

    sim.step(120);
    say(&mut sim, "secondary");
    sim.step(2);
    let st = sim.world().resource::<State>();
    assert!(!st.flying, "Free Look lands the flight");
    let (eye, _) = exact_game_spectacle::scene_citadel::flight(st.flight_ticks as f32 / 60.0);
    let orbit = st.camera.pose(st.total_ticks).translation;
    assert!(
        (orbit - eye).length() < 0.5,
        "landing hands the camera over where the flight was: {orbit:?} vs {eye:?}"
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
fn headless_gpu_renders_all_six_showstopper_scenes_cleanly() {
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

    // 5. Scene 4 — Cliff Citadel (town, cliffs, falls, fires and smoke under a cloud deck)
    say(&mut sim, "scene 4");
    renderer.advance(&mut sim, &mut [&mut view], 30, &settings);
    let citadel_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    dump_ppm("scene4_citadel", WIDTH, HEIGHT, &citadel_px);
    let (cit_mean, cit_max, cit_lit) = image_stats(&citadel_px);
    eprintln!("Scene 4 Citadel: mean={cit_mean:.3} max={cit_max:.3} lit={cit_lit}");
    assert!(
        cit_mean > 0.10 && cit_max > 0.55 && cit_lit > (WIDTH * HEIGHT / 2) as usize,
        "Scene 4 (Cliff Citadel) rendered too dark: mean={cit_mean} max={cit_max} lit={cit_lit}"
    );
    assert!(
        mean_abs_diff(&soft_px, &citadel_px) > 12.0,
        "Scene 4 must render visually distinct from Scene 3"
    );

    // 6. Scene 5 — Beechwood (a walk through lit mist, under the wood's own cascades)
    say(&mut sim, "scene 5");
    renderer.advance(&mut sim, &mut [&mut view], 60, &settings);
    let woods_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    dump_ppm("scene5_woods", WIDTH, HEIGHT, &woods_px);
    let woods_lit = |px: &[u8], when: &str| {
        let (mean, max, lit) = image_stats(px);
        eprintln!("Scene 5 Woods {when}: mean={mean:.3} max={max:.3} lit={lit}");
        assert!(
            mean > 0.10 && max > 0.55 && lit > (WIDTH * HEIGHT / 2) as usize,
            "Scene 5 (Beechwood) {when} rendered too dark: mean={mean} max={max} lit={lit}"
        );
    };
    woods_lit(&woods_px, "first");
    assert!(
        mean_abs_diff(&citadel_px, &woods_px) > 12.0,
        "Scene 5 must render visually distinct from Scene 4"
    );

    // Verify clean round-trip switch back to Scene 0 with zero GPU errors
    say(&mut sim, "scene 0");
    renderer.advance(&mut sim, &mut [&mut view], 4, &settings);
    let back_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    let (back_mean, _, _) = image_stats(&back_px);
    assert!(back_mean > 0.08, "return to Scene 0 must render cleanly");

    // The wood is drawn again when it is shown again.
    say(&mut sim, "scene 5");
    renderer.advance(&mut sim, &mut [&mut view], 60, &settings);
    let again_px = render_scene(&sim, &view, &mut renderer, &mut gpu, tex, &mut sub_id);
    dump_ppm("scene5_woods_again", WIDTH, HEIGHT, &again_px);
    woods_lit(&again_px, "again");
    let (same, other) = (
        mean_abs_diff(&woods_px, &again_px),
        mean_abs_diff(&back_px, &again_px),
    );
    eprintln!("Scene 5 again: diff from the first walk={same:.3}, from Scene 0={other:.3}");
    assert!(
        same * 2.0 < other,
        "Scene 5 shown again must draw the wood: diff from the first walk {same}, from Scene 0 {other}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn direct_metal_device_renders_all_six_scenes_with_baked_shaders() {
    use exact_game_render_core::ShaderKeys;
    use exact_gpu_bake::{bake_game, shader_key, GameShaderLedger, GameTarget, ShaderRequest};
    use exact_gpu_device::{SurfaceId, VertexLayout};
    use exact_gpu_manifest::{decode_metal_manifest, sha256, MetalMathMode, MetalTarget};
    use exact_gpu_metal::MetalDevice;
    use std::collections::BTreeMap;

    // 1. Capture every shader module & vertex layout across all 6 scenes + toggles
    let mut rec = Renderer::new(Capabilities::default(), 1, IDENTITY.logic);
    rec.record_selections().expect("record_selections");
    producers(&mut rec);
    let mut rec_sim = Sim::new::<SpectacleGame>(Args::default(), SEED, IDENTITY).unwrap();
    let mut rec_view = View::new(
        ViewId(0),
        Size {
            width: WIDTH as f32,
            height: HEIGHT as f32,
        },
        1.0,
    )
    .lit();
    let settings = Settings::default();
    let mut modules: Vec<(String, Vec<Vec<VertexLayout>>)> = Vec::new();
    let mut handles: BTreeMap<u32, usize> = BTreeMap::new();
    let mut capture = |sim: &mut Sim, ticks: u64| {
        rec.advance(sim, &mut [&mut rec_view], ticks, &settings);
        let frame = rec.frame(
            sim,
            &rec_view,
            0.5,
            PresentTarget::Surface {
                surface: SurfaceId(0),
                texture: Handle::new(0, 1),
            },
        );
        for cmd in &frame.commands {
            match cmd {
                Command::CreateShaderModule(handle, code, _) => {
                    let bytes = &frame.bytes[code.offset as usize..][..code.length as usize];
                    let text = String::from_utf8(bytes.to_vec()).expect("utf8 wgsl");
                    handles.insert(handle.index, modules.len());
                    modules.push((text, Vec::new()));
                }
                Command::CreateRenderPipeline(_, desc) => {
                    if let Some(&idx) = handles.get(&desc.shader.index) {
                        let layouts = &mut modules[idx].1;
                        if !layouts.contains(&desc.vertices) {
                            layouts.push(desc.vertices.clone());
                        }
                    }
                }
                _ => {}
            }
        }
    };
    capture(&mut rec_sim, 6);
    say(&mut rec_sim, "toggle_gi");
    capture(&mut rec_sim, 2);
    say(&mut rec_sim, "toggle_gi");
    say(&mut rec_sim, "scene 1");
    capture(&mut rec_sim, 30);
    say(&mut rec_sim, "scene 2");
    capture(&mut rec_sim, 2);
    say(&mut rec_sim, "act");
    capture(&mut rec_sim, 14);
    say(&mut rec_sim, "scene 3");
    capture(&mut rec_sim, 36);
    say(&mut rec_sim, "scene 4");
    capture(&mut rec_sim, 18);
    say(&mut rec_sim, "act");
    capture(&mut rec_sim, 10);
    say(&mut rec_sim, "scene 5");
    capture(&mut rec_sim, 4);
    say(&mut rec_sim, "act");
    capture(&mut rec_sim, 30);

    let table = rec
        .shader_table(|text| shader_key(text).expect("shader key"))
        .expect("shader table");
    let mut ledger = Vec::new();
    for (text, layouts) in &modules {
        for vertices in layouts {
            ledger.push(ShaderRequest {
                source_sha256: sha256(text.as_bytes()),
                wgsl: text,
                vertices,
            });
        }
    }
    let game_ledger: GameShaderLedger<'_> = [("spectacle", ledger)].into();
    let manifest = bake_game(
        &game_ledger,
        "spectacle",
        &GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast),
    )
    .expect("bake Metal manifest");
    let mut bundle = table.encode();
    bundle.extend_from_slice(&manifest);

    // 2. Boot real exact-gpu-metal MetalDevice (no runtime WGSL translator!)
    let (decoded_keys, decoded_manifest) = ShaderKeys::decode(&bundle).expect("decode bundle");
    let metal_entries = decode_metal_manifest(decoded_manifest).expect("decode metal manifest");
    let mut metal = MetalDevice::new(Capabilities::BASE_INSTANCE).expect("MetalDevice");
    metal
        .register_shaders(metal_entries)
        .expect("register Metal shaders");

    let mut renderer = Renderer::new(Capabilities::default(), metal.generation(), IDENTITY.logic);
    renderer.record_selections().expect("record_selections");
    producers(&mut renderer);
    renderer
        .install_shader_keys(decoded_keys)
        .expect("install shader keys");

    let tex = Handle::new(0, metal.generation());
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
    let mut sub_id = 1u64;
    metal.submit(SubmissionId(sub_id), &init);
    for reply in metal.poll() {
        match reply.body {
            ReplyBody::Fault { reason, .. } => panic!("Metal init fault: {reason}"),
            ReplyBody::Refused(r) => panic!("Metal init refused: {r:?}"),
            _ => {}
        }
    }

    let mut render_metal = |sim: &Sim, view: &View, renderer: &mut Renderer| -> Vec<u8> {
        sub_id += 1;
        let mut frame = renderer.frame(sim, view, 0.5, PresentTarget::SharedTexture(tex));
        frame.commands.insert(
            frame.commands.len().saturating_sub(1),
            Command::ReadTexture {
                texture: tex,
                into: 1,
            },
        );
        metal.submit(SubmissionId(sub_id), &frame);
        let watchdog = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            for reply in metal.poll() {
                match reply.body {
                    ReplyBody::Readback { bytes, .. } => return bytes,
                    ReplyBody::Fault { reason, .. } => panic!("Metal GPU fault: {reason}"),
                    ReplyBody::Refused(r) => panic!("Metal GPU refused: {r:?}"),
                    _ => {}
                }
            }
            assert!(
                std::time::Instant::now() < watchdog,
                "Metal readback timeout"
            );
            std::thread::yield_now();
        }
    };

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

    // Render all 6 scenes + GI toggle + Detonation + Kindle + Gust on real Direct Metal!
    renderer.advance(&mut sim, &mut [&mut view], 8, &settings);
    let px0 = render_metal(&sim, &view, &mut renderer);
    let (m0, _, lit0) = image_stats(&px0);
    assert!(
        m0 > 0.08 && lit0 > (WIDTH * HEIGHT / 2) as usize,
        "Metal Scene 0 dark: {m0}"
    );

    say(&mut sim, "toggle_gi");
    renderer.advance(&mut sim, &mut [&mut view], 2, &settings);
    let px0_nogi = render_metal(&sim, &view, &mut renderer);
    assert!(
        mean_abs_diff(&px0, &px0_nogi) > 0.5,
        "Metal GI toggle must visibly differ"
    );

    say(&mut sim, "scene 1");
    renderer.advance(&mut sim, &mut [&mut view], 35, &settings);
    let px1 = render_metal(&sim, &view, &mut renderer);
    let (m1, _, lit1) = image_stats(&px1);
    assert!(
        m1 > 0.10 && lit1 > (WIDTH * HEIGHT / 2) as usize,
        "Metal Scene 1 dark: {m1}"
    );

    say(&mut sim, "scene 2");
    renderer.advance(&mut sim, &mut [&mut view], 2, &settings);
    let _ = render_metal(&sim, &view, &mut renderer);
    say(&mut sim, "act");
    renderer.advance(&mut sim, &mut [&mut view], 16, &settings);
    let px2 = render_metal(&sim, &view, &mut renderer);
    let (m2, _, lit2) = image_stats(&px2);
    assert!(
        m2 > 0.10 && lit2 > (WIDTH * HEIGHT / 2) as usize,
        "Metal Scene 2 dark: {m2}"
    );

    say(&mut sim, "scene 3");
    renderer.advance(&mut sim, &mut [&mut view], 42, &settings);
    let px3 = render_metal(&sim, &view, &mut renderer);
    let (m3, _, lit3) = image_stats(&px3);
    assert!(
        m3 > 0.10 && lit3 > (WIDTH * HEIGHT / 2) as usize,
        "Metal Scene 3 dark: {m3}"
    );

    say(&mut sim, "scene 4");
    renderer.advance(&mut sim, &mut [&mut view], 18, &settings);
    say(&mut sim, "act");
    renderer.advance(&mut sim, &mut [&mut view], 10, &settings);
    let px4 = render_metal(&sim, &view, &mut renderer);
    let (m4, _, lit4) = image_stats(&px4);
    assert!(
        m4 > 0.08 && lit4 > (WIDTH * HEIGHT / 2) as usize,
        "Metal Scene 4 (Cliff Citadel) dark: {m4}"
    );
    assert!(
        mean_abs_diff(&px3, &px4) > 12.0,
        "Metal Scene 4 must render visually distinct from Scene 3"
    );

    say(&mut sim, "scene 5");
    renderer.advance(&mut sim, &mut [&mut view], 30, &settings);
    say(&mut sim, "act");
    renderer.advance(&mut sim, &mut [&mut view], 30, &settings);
    let px5 = render_metal(&sim, &view, &mut renderer);
    dump_ppm("metal_scene5_woods", WIDTH, HEIGHT, &px5);
    let (m5, _, lit5) = image_stats(&px5);
    assert!(
        m5 > 0.10 && lit5 > (WIDTH * HEIGHT / 2) as usize,
        "Metal Scene 5 (Beechwood) dark: {m5}"
    );
    assert!(
        mean_abs_diff(&px4, &px5) > 12.0,
        "Metal Scene 5 must render visually distinct from Scene 4"
    );

    // 3. Also verify the exact native Apple HostedWorld lifecycle end to end
    //    (HostedWorld::open -> shaders -> view -> frame -> MetalDevice + record + postMessage).
    use exact_game_hosted::{FrameClock, HostTime, HostedWorld, Input, Made, ViewFacts, WallTime};
    let mut hosted_metal =
        MetalDevice::new(Capabilities::BASE_INSTANCE).expect("HostedWorld MetalDevice");
    let spec = exact_game_spectacle::hosted_spec()
        .with_shader_bundle(&bundle)
        .expect("attach baked shader bundle");
    let Made::Ready { mut world, .. } =
        HostedWorld::open(spec, "{}", None, WallTime(1_000_000)).expect("HostedWorld::open")
    else {
        panic!("expected Made::Ready");
    };
    world
        .shaders(
            TARGET_FORMAT,
            hosted_metal.generation(),
            &mut |manifest_bytes| {
                let variants = decode_metal_manifest(manifest_bytes)?;
                hosted_metal.register_shaders(variants)
            },
        )
        .expect("HostedWorld::shaders");
    let px = world
        .view(ViewFacts {
            points: [WIDTH as f32, HEIGHT as f32],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .expect("HostedWorld::view");
    assert_eq!(px, [WIDTH, HEIGHT]);

    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let clock = FrameClock {
        began: HostTime(16_666_667),
        target: HostTime(33_333_334),
        period: 16_666_667,
    };
    let ans = world.frame(clock, &mut frame).expect("HostedWorld frame 0");
    assert!(
        ans.picture.is_some(),
        "HostedWorld must produce a picture handle"
    );
    hosted_metal.submit(SubmissionId(1), &frame);
    for reply in hosted_metal.poll() {
        match reply.body {
            ReplyBody::Fault { reason, .. } => panic!("HostedWorld Metal fault: {reason}"),
            ReplyBody::Refused(r) => panic!("HostedWorld Metal refused: {r:?}"),
            _ => {}
        }
    }
    let mut hud = String::new();
    world.record(&mut hud).expect("HostedWorld record 0");
    assert!(
        hud.contains("Lantern Dusk Valley"),
        "expected Scene 0 title in HostedWorld HUD JSON, got: {hud}"
    );

    // Post scene switch ("scene 2") and confirm HUD + Metal frame execute with zero refusals.
    world
        .admit(Input::Post {
            at: HostTime(20_000_000),
            text: "scene 2",
        })
        .expect("admit scene 2 post");
    let mut frame2 = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let clock2 = FrameClock {
        began: HostTime(33_333_334),
        target: HostTime(50_000_000),
        period: 16_666_667,
    };
    let ans2 = world
        .frame(clock2, &mut frame2)
        .expect("HostedWorld frame 1");
    assert!(ans2.picture.is_some());
    hosted_metal.submit(SubmissionId(2), &frame2);
    for reply in hosted_metal.poll() {
        match reply.body {
            ReplyBody::Fault { reason, .. } => panic!("HostedWorld Metal fault 2: {reason}"),
            ReplyBody::Refused(r) => panic!("HostedWorld Metal refused 2: {r:?}"),
            _ => {}
        }
    }
    hud.clear();
    world.record(&mut hud).expect("HostedWorld record 1");
    assert!(
        hud.contains("Demolition Yard"),
        "expected Scene 2 title after postMessage, got: {hud}"
    );

    // Also switch to Scene 4 (Cliff Citadel) through HostedWorld and verify HUD + Metal frame.
    world
        .admit(Input::Post {
            at: HostTime(36_000_000),
            text: "scene 4",
        })
        .expect("admit scene 4 post");
    let mut frame3 = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let clock3 = FrameClock {
        began: HostTime(50_000_000),
        target: HostTime(66_666_667),
        period: 16_666_667,
    };
    let ans3 = world
        .frame(clock3, &mut frame3)
        .expect("HostedWorld frame 2");
    assert!(ans3.picture.is_some());
    hosted_metal.submit(SubmissionId(3), &frame3);
    for reply in hosted_metal.poll() {
        match reply.body {
            ReplyBody::Fault { reason, .. } => panic!("HostedWorld Metal fault 3: {reason}"),
            ReplyBody::Refused(r) => panic!("HostedWorld Metal refused 3: {r:?}"),
            _ => {}
        }
    }
    hud.clear();
    world.record(&mut hud).expect("HostedWorld record 2");
    assert!(
        hud.contains("Cliff Citadel"),
        "expected Scene 4 title after postMessage, got: {hud}"
    );
}
