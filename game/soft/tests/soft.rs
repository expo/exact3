#![cfg(not(target_arch = "wasm32"))]

use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{
    ao_list, grade_list, tone_map_list, AmbientOcclusion, Grade, Post, ToneCurve, ToneMap, ViewPost,
};
use exact_game_render_core::{Renderer, SampleCount, TARGET_FORMAT};
use exact_game_soft::{
    step, step_world, BannerSpec, JellySpec, RopeSpec, SoftBodyId, SoftKind, SoftLighting,
    SoftRenderer, SoftSceneLook, SoftSeed, SoftWorld, QUIET_TICKS_TO_SLEEP,
};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, ReplyBody, SubmissionId,
    TextureDesc, TextureUsage,
};

const DT: f32 = 1.0 / 60.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct TestArgs {
    base_wind: f32,
    spawn_banner: bool,
    spawn_rope: bool,
    spawn_jelly: bool,
    quiet_sleepers: u32,
}

components! { resources: [TestArgs], }

struct SoftTestGame;

impl Game for SoftTestGame {
    type Args = TestArgs;

    fn registration() -> Registration {
        exact_game_soft::register(
            Registration::new()
                .list(list())
                .list(exact_game_render_core::list())
                .list(exact_game_post::list())
                .list(ao_list())
                .list(grade_list())
                .list(tone_map_list()),
        )
    }

    fn setup(w: &mut World, args: &TestArgs) {
        w.insert_resource(*args);
        let mut soft = SoftWorld::new();
        soft.set_floor_y(0.0);
        soft.set_wind(Vec3::new(1.0, 0.08, 0.25), args.base_wind);
        if args.spawn_banner {
            soft.spawn_banner(&BannerSpec {
                top_left: Vec3::new(-1.3, 2.7, -0.3),
                top_right: Vec3::new(-0.2, 2.7, -0.3),
                height: 1.9,
                ..BannerSpec::default()
            });
        }
        if args.spawn_rope {
            soft.spawn_rope(&RopeSpec {
                start: Vec3::new(-0.9, 2.4, 0.35),
                end: Vec3::new(0.9, 2.4, 0.35),
                segments: 14,
                ..RopeSpec::default()
            });
        }
        if args.spawn_jelly {
            soft.add_box(Vec3::new(0.45, 0.0, -0.45), Vec3::new(1.45, 0.45, 0.45));
            soft.spawn_jelly(&JellySpec {
                center: Vec3::new(0.95, 1.55, 0.0),
                half_extent: 0.36,
                ..JellySpec::default()
            });
        }
        for i in 0..args.quiet_sleepers {
            let x = -4.0 + (i as f32) * 0.9;
            let z = 3.0 + ((i % 4) as f32) * 0.9;
            soft.spawn_jelly(&JellySpec {
                center: Vec3::new(x, 0.39, z),
                half_extent: 0.36,
                ..JellySpec::default()
            });
        }
        w.insert_resource(soft);
    }

    fn tick(w: &mut World, input: &Input, _args: &TestArgs) {
        for ev in input.messages() {
            match ev.topic.as_str() {
                "gust" => {
                    w.resource_mut::<SoftWorld>()
                        .trigger_gust(Vec3::new(1.0, 0.12, 0.3), 6.5, 45);
                }
                "pluck" => {
                    let first_id = w.resource::<SoftWorld>().body_ids().first().copied();
                    if let Some(id) = first_id {
                        let mid = w
                            .resource::<SoftWorld>()
                            .rope_midpoint(id)
                            .unwrap_or(Vec3::new(0.0, 1.5, 0.0));
                        w.resource_mut::<SoftWorld>().pluck(
                            id,
                            mid,
                            Vec3::new(0.0, 0.5, 2.5),
                            0.75,
                        );
                    }
                }
                "drop" => {
                    w.resource_mut::<SoftWorld>().drop_jelly(
                        Vec3::new(0.95, 2.1, 0.0),
                        [0.98, 0.35, 0.25, 1.0],
                        4,
                    );
                }
                _ => {}
            }
        }
        step(w, DT);
    }

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let soft = out.resource::<SoftWorld>(w);
            out.instance("soft_scene")
                .look(SoftSceneLook::from_world(&soft))
                .look(SoftLighting::day());
        });
    }

    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 1.85, 4.35),
                rotation: Quat::from_axis_angle(Vec3::X, -0.18),
                ..Pose::IDENTITY
            },
            Lens::perspective(0.85, 0.1),
        ));
        v.post(AmbientOcclusion::medium());
        v.post(Grade {
            exposure: -13.0,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
    }
}

#[test]
fn cut_constructors_invariants_and_drop_jelly_eviction() {
    let mut soft = SoftWorld::new();
    let banner = soft.spawn_banner(&BannerSpec::default());
    let rope = soft.spawn_rope(&RopeSpec::default());
    let jelly = soft.spawn_jelly(&JellySpec::default());

    assert_eq!(soft.body_kind(banner), Some(SoftKind::Cloth));
    assert_eq!(soft.particle_count(banner), Some(96));
    assert_eq!(soft.body_kind(rope), Some(SoftKind::Rope));
    assert_eq!(soft.particle_count(rope), Some(15));
    assert!(soft.rope_midpoint(rope).is_some());
    assert_eq!(soft.body_kind(jelly), Some(SoftKind::Jelly));
    assert_eq!(soft.particle_count(jelly), Some(27));

    // Every tet must have strictly positive rest volume and start matching rest volume.
    let topo = soft.topology(jelly).unwrap();
    assert_eq!(topo.tets.len(), 40);
    assert_eq!(topo.edges.len(), 158);
    assert_eq!(topo.triangles.len(), 48);
    for tet in &topo.tets {
        assert!(tet.rest_vol > 0.0);
    }
    let rest_v = soft.body_rest_volume(jelly).unwrap();
    let cur_v = soft.body_volume(jelly).unwrap();
    assert!((cur_v - rest_v).abs() < 1.0e-5, "{cur_v} vs {rest_v}");
    assert!(soft.min_tet_volume(jelly).unwrap() > 0.0);

    // Every spawned particle snaps prev_tick_pos = pos.
    for id in [banner, rope, jelly] {
        let count = soft.particle_count(id).unwrap();
        for i in 0..count {
            assert_eq!(soft.particle_pos(id, i), soft.particle_prev_tick_pos(id, i));
        }
    }

    // Swallowtail banner bottom center should sit higher than outer bottom corners.
    let b_left = soft.particle_pos(banner, 11 * 8).unwrap().y;
    let b_mid = soft.particle_pos(banner, 11 * 8 + 4).unwrap().y;
    assert!(
        b_mid > b_left + 0.25,
        "swallowtail V-notch missing: mid={b_mid}, left={b_left}"
    );

    // drop_jelly enforces cap by evicting oldest jelly and reusing slab pages.
    let mut jellies = vec![jelly];
    for i in 0..8 {
        let id = soft.drop_jelly(Vec3::new(0.2 * i as f32, 2.0, 0.0), [0.2, 0.8, 0.9, 1.0], 6);
        jellies.push(id);
    }
    let active_jellies: Vec<SoftBodyId> = soft
        .body_ids()
        .into_iter()
        .filter(|id| soft.body_kind(*id) == Some(SoftKind::Jelly))
        .collect();
    assert_eq!(active_jellies.len(), 6);
    assert!(!active_jellies.contains(&jelly));
    assert_eq!(active_jellies, jellies[jellies.len() - 6..]);
}

#[test]
fn bit_exact_determinism_across_save_load_fork_and_rollback() {
    let args = TestArgs {
        base_wind: 1.8,
        spawn_banner: true,
        spawn_rope: true,
        spawn_jelly: true,
        quiet_sleepers: 0,
    };
    let mut sim = Sim::new::<SoftTestGame>(args, 42, Identity::default()).unwrap();
    sim.hold_confirmation();

    sim.step(10);
    assert_eq!(sim.hash(), sim.hash_uncached());
    let cp = sim.checkpoint();

    sim.send("gust", ()).unwrap();
    sim.step(5);
    sim.send("pluck", ()).unwrap();
    sim.step(5);
    sim.send("drop", ()).unwrap();
    sim.step(15);

    assert_eq!(sim.hash(), sim.hash_uncached());
    let hash_35 = sim.hash();
    let save_35 = sim.save();

    // Load mid-flight and advance both identically -> bit-exact hash & save.
    let mut loaded = Sim::load::<SoftTestGame>(&save_35).unwrap();
    assert_eq!(loaded.hash(), hash_35);
    assert_eq!(loaded.hash(), loaded.hash_uncached());
    sim.step(20);
    loaded.step(20);
    assert_eq!(sim.hash(), loaded.hash());
    assert_eq!(sim.save(), loaded.save());

    // Fork from checkpoint, diverge, then restore and replay original inputs identically.
    let mut fork = cp.open();
    fork.send("pluck", ()).unwrap();
    fork.step(15);
    assert_ne!(fork.hash(), hash_35);

    sim.restore(&cp).unwrap();
    sim.send("gust", ()).unwrap();
    sim.step(5);
    sim.send("pluck", ()).unwrap();
    sim.step(5);
    sim.send("drop", ()).unwrap();
    sim.step(15);
    assert_eq!(sim.hash(), hash_35);
    assert_eq!(sim.save(), save_35);

    #[cfg(debug_assertions)]
    assert!(
        sim.warnings()
            .iter()
            .all(|w| w.kind != WarningKind::ResourceWhole),
        "SoftWorld must be treated as paged resource without whole-resource warnings"
    );
}

fn jelly_drop_volume_check(seed: SoftSeed) -> Result<(), &'static str> {
    let mut soft = SoftWorld::new();
    soft.set_floor_y(0.0);
    #[cfg(debug_assertions)]
    soft.inject_seed(seed);
    let _ = seed;

    let id = soft.spawn_jelly(&JellySpec {
        center: Vec3::new(0.0, 2.8, 0.0),
        half_extent: 0.36,
        ..JellySpec::default()
    });
    let rest_v = soft.body_rest_volume(id).unwrap();

    let mut min_v_ratio = f32::MAX;
    let mut min_tet_v = f32::MAX;
    let mut final_ratio = 1.0f32;
    let mut min_y_center = f32::MAX;

    for tick in 0..160u64 {
        step_world(&mut soft, tick, DT);
        let cur_v = soft.body_volume(id).unwrap();
        let tet_min = soft.min_tet_volume(id).unwrap();
        let center_y = soft.particle_pos(id, 13).unwrap().y;
        min_v_ratio = min_v_ratio.min(cur_v / rest_v);
        min_tet_v = min_tet_v.min(tet_min);
        min_y_center = min_y_center.min(center_y);
        if tick == 159 {
            final_ratio = cur_v / rest_v;
        }
    }

    if min_tet_v <= 0.0 {
        return Err("inverted tetrahedron");
    }
    if min_y_center > 0.45 {
        return Err("did not impact floor");
    }
    if min_v_ratio < 0.90 || (final_ratio - 1.0).abs() > 0.03 {
        return Err("volume failed to rebound within 3%");
    }
    Ok(())
}

#[test]
fn jelly_volume_preservation_rebounds_within_three_percent() {
    assert_eq!(jelly_drop_volume_check(SoftSeed::None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_zero_volume_constraint_collapses_and_is_refused() {
    assert!(
        jelly_drop_volume_check(SoftSeed::ZeroVolumeConstraint).is_err(),
        "ZeroVolumeConstraint seed must fail volume preservation check"
    );
}

#[cfg(debug_assertions)]
fn sleep_law_check(seed: SoftSeed) -> Result<(), &'static str> {
    let args = TestArgs {
        base_wind: 0.0,
        spawn_banner: false,
        spawn_rope: false,
        spawn_jelly: false,
        quiet_sleepers: 32,
    };
    let mut sim = Sim::new::<SoftTestGame>(args, 1, Identity::default()).unwrap();

    // Advance until all 32 pre-seated jellies settle & pass 30 quiet ticks.
    sim.step(160);
    let world = sim.world().resource::<SoftWorld>();
    for id in world.body_ids() {
        if world.is_asleep(id) != Some(true) {
            return Err("bodies did not sleep after settling");
        }
        let n = world.particle_count(id).unwrap();
        for i in 0..n {
            if world.particle_pos(id, i) != world.particle_prev_tick_pos(id, i) {
                return Err("sleeping prev_tick_pos not snapped to pos");
            }
            if world.particle_vel(id, i) != Some(Vec3::ZERO) {
                return Err("sleeping velocity not zeroed");
            }
        }
    }
    drop(world);

    // Wake body #1 alone via pluck, keep the other 31 sleeping, hash, checkpoint, and step.
    sim.edit(|w| {
        let mut soft = w.resource_mut::<SoftWorld>();
        soft.inject_seed(seed);
        let target = soft.body_ids()[0];
        let p = soft.particle_pos(target, 13).unwrap();
        assert!(soft.pluck(target, p, Vec3::new(0.0, 2.2, 0.0), 1.0));
    });

    // Wait a few ticks cleanly; verify SkipSleepSnap if active fails snap invariant at sleep!
    if seed == SoftSeed::SkipSleepSnap {
        sim.step(120);
        let soft = sim.world().resource::<SoftWorld>();
        for id in soft.body_ids() {
            let n = soft.particle_count(id).unwrap();
            for i in 0..n {
                if soft.particle_pos(id, i) != soft.particle_prev_tick_pos(id, i) {
                    return Err("skip sleep snap refused");
                }
            }
        }
        return Ok(());
    }

    let _ = sim.hash();
    sim.edit(|w| w.resource_mut::<SoftWorld>().reset_work());
    let _cp = sim.checkpoint();

    sim.step(1);

    let (work, counters) = {
        let soft = sim.world().resource::<SoftWorld>();
        (soft.work(), soft.slab_counters())
    };
    if work.awake_bodies_stepped != 1 || work.sleeping_bodies_skipped != 31 {
        return Err("wrong awake or skipped body count");
    }
    if counters.pages_copied() != 1 {
        return Err("copied sleeping pages on step");
    }

    let _ = sim.hash();
    let hashes_after = sim
        .world()
        .resource::<SoftWorld>()
        .slab_counters()
        .paged_hashes();
    if hashes_after != 1 {
        return Err("rehashed sleeping pages after step");
    }

    // Settle the plucked body cleanly and confirm zero work when all sleep.
    sim.step(200);
    assert!(
        !sim.world().resource::<SoftWorld>().any_awake(),
        "plucked jelly should be asleep after 200 ticks"
    );
    sim.edit(|w| w.resource_mut::<SoftWorld>().reset_work());
    let _cp2 = sim.checkpoint();
    sim.step(5);

    let (w2, c2) = {
        let soft = sim.world().resource::<SoftWorld>();
        (soft.work(), soft.slab_counters())
    };
    if w2.awake_bodies_stepped != 0
        || w2.distance_solves != 0
        || w2.volume_solves != 0
        || w2.sleeping_bodies_skipped != 32 * 5
        || c2.pages_copied() != 0
        || c2.paged_hashes() != 0
    {
        return Err("sleeping bodies incurred work or copies");
    }
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
fn sleep_law_and_cow_isolation_hold_and_refuse_seeded_faults() {
    assert_eq!(sleep_law_check(SoftSeed::None), Ok(()));
    assert!(
        sleep_law_check(SoftSeed::WakeAlways).is_err(),
        "WakeAlways seed must fail sleep isolation check"
    );
    assert!(
        sleep_law_check(SoftSeed::SkipSleepSnap).is_err(),
        "SkipSleepSnap seed must fail sleep snap check"
    );
}

#[test]
fn exact_30_quiet_ticks_rule_and_wake_triggers() {
    let mut soft = SoftWorld::new();
    soft.set_floor_y(0.0);
    // Spawn jelly already resting gently on the floor so quiet ticks begin immediately.
    let id = soft.spawn_jelly(&JellySpec {
        center: Vec3::new(0.0, 0.39, 0.0),
        half_extent: 0.36,
        ..JellySpec::default()
    });

    let mut sleep_tick = None;
    for t in 0..160u64 {
        step_world(&mut soft, t, DT);
        if soft.is_asleep(id) == Some(true) {
            sleep_tick = Some(t);
            break;
        }
    }
    let st = sleep_tick.expect("resting body enters sleep");
    assert!(
        st + 1 >= u64::from(QUIET_TICKS_TO_SLEEP),
        "must not sleep before 30 quiet ticks (slept at {st})"
    );

    // Pin motion & gust wake tests on cloth + rope.
    let banner = soft.spawn_banner(&BannerSpec {
        wind_wake_threshold: 0.6,
        ..BannerSpec::default()
    });
    for t in 80..260u64 {
        step_world(&mut soft, t, DT);
    }
    assert_eq!(
        soft.is_asleep(banner),
        Some(true),
        "calm banner should sleep"
    );

    // Moving a pin wakes the banner immediately on next step.
    let p0 = soft.particle_pos(banner, 0).unwrap();
    assert!(soft.set_pin(banner, 0, p0 + Vec3::new(0.15, 0.0, 0.0)));
    step_world(&mut soft, 260, DT);
    assert_eq!(soft.is_asleep(banner), Some(false));

    // Settle again, then wake via wind gust above threshold.
    for t in 261..450u64 {
        step_world(&mut soft, t, DT);
    }
    assert_eq!(soft.is_asleep(banner), Some(true));
    soft.trigger_gust(Vec3::new(0.85, 0.05, 0.65), 6.0, 35);
    let before_pos = soft.particle_pos(banner, 11 * 8).unwrap();
    for t in 450..480u64 {
        step_world(&mut soft, t, DT);
    }
    assert_eq!(soft.is_asleep(banner), Some(false));
    let after_pos = soft.particle_pos(banner, 11 * 8).unwrap();
    let moved = (after_pos - before_pos).length();
    assert!(
        moved > 0.25,
        "wind gust must blow cloth downwind: before={before_pos:?}, after={after_pos:?}, moved={moved}"
    );
}

#[test]
fn renderer_120hz_interpolation_and_settle_contract() {
    let args = TestArgs {
        base_wind: 0.0,
        spawn_banner: true,
        spawn_rope: true,
        spawn_jelly: true,
        quiet_sleepers: 0,
    };
    let mut sim = Sim::new::<SoftTestGame>(args, 7, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 64.0,
            height: 64.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(SoftRenderer::new());
    renderer.add(
        Post::new()
            .lit()
            .effect::<AmbientOcclusion>()
            .effect::<Grade>(),
    );
    renderer.light(ViewId(0));

    let prove = Settings {
        #[cfg(debug_assertions)]
        prove_present: true,
        ..Settings::default()
    };

    // Active ticks must mark moving, interpolate at intermediate phases, and want frames.
    renderer.advance(&mut sim, &mut [&mut view], 8, &prove);
    let f0 = renderer.frame(
        &sim,
        &view,
        0.25,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    let f1 = renderer.frame(
        &sim,
        &view,
        0.75,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    assert_ne!(
        f0.bytes, f1.bytes,
        "120 Hz phases 0.25 and 0.75 must upload distinct interpolated buffers"
    );
    assert!(renderer.wants_frame(&sim, &view));

    // Advance until all bodies fall asleep in calm air (~180 ticks).
    renderer.advance(&mut sim, &mut [&mut view], 220, &Settings::default());
    assert!(!sim.world().resource::<SoftWorld>().any_awake());

    // One frame at phase 1.0 uploads final snapped pose and settles the view.
    let _settled_frame = renderer.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    assert!(
        !renderer.wants_frame(&sim, &view),
        "settled soft scene must stop requesting frames"
    );
}

fn run_gpu_frames(gpu: &mut exact_gpu_wgpu::WgpuDevice, frames: &[Frame]) -> Vec<Vec<u8>> {
    let mut read = Vec::new();
    for (n, frame) in frames.iter().enumerate() {
        gpu.submit(SubmissionId(n as u64 + 1), frame);
        let watchdog = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut got = Vec::new();
        let wanted = frame
            .commands
            .iter()
            .filter(|c| matches!(c, Command::ReadTexture { .. }))
            .count();
        while got.len() < wanted {
            for reply in gpu.poll() {
                match reply.body {
                    ReplyBody::Readback { id, bytes, .. } => got.push((id, bytes)),
                    ReplyBody::Fault { reason, .. } => panic!("GPU fault: {reason}"),
                    ReplyBody::Refused(r) => panic!("GPU refused: {r:?}"),
                    _ => {}
                }
            }
            assert!(std::time::Instant::now() < watchdog, "GPU watchdog");
            std::thread::yield_now();
        }
        got.sort_by_key(|(id, _)| *id);
        read.extend(got.into_iter().map(|(_, bytes)| bytes));
    }
    read
}

#[test]
fn headless_gpu_renders_cloth_rope_and_jelly_with_lit_post() {
    let Ok(mut gpu) = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
    else {
        return;
    };

    const W: u32 = 96;
    const H: u32 = 96;

    let args = TestArgs {
        base_wind: 3.4,
        spawn_banner: true,
        spawn_rope: true,
        spawn_jelly: true,
        quiet_sleepers: 0,
    };
    let mut sim = Sim::new::<SoftTestGame>(args, 99, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: W as f32,
            height: H as f32,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(SoftRenderer::new());
    renderer.add(
        Post::new()
            .lit()
            .effect::<AmbientOcclusion>()
            .effect::<Grade>(),
    );
    renderer.light(ViewId(0));

    renderer.advance(&mut sim, &mut [&mut view], 18, &Settings::default());

    let tex = Handle::new(0, 1);
    let init = Frame {
        commands: vec![Command::CreateTexture(
            tex,
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: W,
                    height: H,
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
    let mut frame_a = renderer.frame(&sim, &view, 0.25, PresentTarget::SharedTexture(tex));
    frame_a.commands.insert(
        frame_a.commands.len() - 1,
        Command::ReadTexture {
            texture: tex,
            into: 1,
        },
    );
    let mut frame_b = renderer.frame(&sim, &view, 0.90, PresentTarget::SharedTexture(tex));
    frame_b.commands.insert(
        frame_b.commands.len() - 1,
        Command::ReadTexture {
            texture: tex,
            into: 2,
        },
    );

    let outputs = run_gpu_frames(&mut gpu, &[init, frame_a, frame_b]);
    let pixels_a: Vec<[u8; 4]> = outputs[0]
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect();
    let pixels_b: Vec<[u8; 4]> = outputs[1]
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect();

    let bg = pixels_a[0];
    let lit_pixels = pixels_a.iter().filter(|p| **p != bg).count();
    let reddish = pixels_a
        .iter()
        .filter(|p| p[0] > p[2].saturating_add(15))
        .count();
    let cyanish = pixels_a
        .iter()
        .filter(|p| p[2] > p[0].saturating_add(15) && p[1] > p[0].saturating_add(15))
        .count();
    let phase_changed = pixels_a
        .iter()
        .zip(&pixels_b)
        .filter(|(a, b)| a != b)
        .count();

    assert!(
        lit_pixels >= 250,
        "expected substantial shaded soft geometry pixels, got {lit_pixels}"
    );
    assert!(
        reddish >= 40,
        "expected crimson silk banner pixels visible, got {reddish}"
    );
    assert!(
        cyanish >= 20,
        "expected cyan translucent jelly cushion pixels visible, got {cyanish}"
    );
    assert!(
        phase_changed >= 15,
        "expected 120 Hz interpolation across phases 0.25 and 0.90, got {phase_changed}"
    );
}

#[test]
fn static_box_pedestal_sphere_collider_and_rope_midpoint() {
    let mut soft = SoftWorld::new();
    soft.set_floor_y(0.0);
    soft.add_box(Vec3::new(-0.7, 0.0, -0.7), Vec3::new(0.7, 0.9, 0.7));
    soft.add_sphere(Vec3::new(2.2, 0.55, 0.0), 0.55);

    let on_box = soft.spawn_jelly(&JellySpec {
        center: Vec3::new(0.0, 2.0, 0.0),
        half_extent: 0.32,
        ..JellySpec::default()
    });
    let on_sphere = soft.spawn_jelly(&JellySpec {
        center: Vec3::new(2.45, 2.0, 0.0),
        half_extent: 0.30,
        ..JellySpec::default()
    });
    let rope = soft.spawn_rope(&RopeSpec {
        start: Vec3::new(-1.5, 3.0, -1.0),
        end: Vec3::new(1.5, 3.0, -1.0),
        segments: 14,
        ..RopeSpec::default()
    });

    let init_mid = soft.rope_midpoint(rope).unwrap();
    for t in 0..140u64 {
        step_world(&mut soft, t, DT);
    }

    let box_center_y = soft.particle_pos(on_box, 13).unwrap().y;
    assert!(
        box_center_y > 1.05,
        "jelly dropped on 0.9m pedestal must stay elevated above it (y={box_center_y})"
    );
    assert!(soft.min_tet_volume(on_box).unwrap() > 0.0);

    let sphere_center_x = soft.particle_pos(on_sphere, 13).unwrap().x;
    assert!(
        sphere_center_x > 2.55,
        "off-center jelly dropped onto sphere must deflect outward (x={sphere_center_x})"
    );
    assert!(soft.min_tet_volume(on_sphere).unwrap() > 0.0);

    let settled_mid = soft.rope_midpoint(rope).unwrap();
    assert!(
        settled_mid.y < init_mid.y + 0.05 && settled_mid.y > 2.0,
        "rope midpoint settled at realistic catenary sag (y={})",
        settled_mid.y
    );

    // Overlapping box added later wakes sleeping jelly on that pedestal.
    for t in 140..220u64 {
        step_world(&mut soft, t, DT);
    }
    if soft.is_asleep(on_box) == Some(true) {
        soft.add_box(Vec3::new(-0.3, 0.85, -0.3), Vec3::new(0.3, 1.35, 0.3));
        step_world(&mut soft, 220, DT);
        assert_eq!(soft.is_asleep(on_box), Some(false));
    }
}

#[test]
fn paged_difference_covers_scalars_and_slabs() {
    let args = TestArgs {
        base_wind: 0.0,
        spawn_banner: true,
        spawn_rope: false,
        spawn_jelly: true,
        quiet_sleepers: 0,
    };
    let mut sim_a = Sim::new::<SoftTestGame>(args, 5, Identity::default()).unwrap();
    sim_a.step(3);
    let save_base = sim_a.save();

    let mut sim_floor = Sim::load::<SoftTestGame>(&save_base).unwrap();
    sim_floor.edit(|w| w.resource_mut::<SoftWorld>().set_floor_y(-0.5));
    let d_floor = first_difference(&save_base, &sim_floor.save())
        .unwrap()
        .unwrap();
    assert_eq!(d_floor.field, vec![1]);

    let mut sim_wind = Sim::load::<SoftTestGame>(&save_base).unwrap();
    sim_wind.edit(|w| {
        w.resource_mut::<SoftWorld>().set_wind(Vec3::X, 4.2);
    });
    let d_wind = first_difference(&save_base, &sim_wind.save())
        .unwrap()
        .unwrap();
    assert!(
        d_wind.field.starts_with(&[2]),
        "expected wind diff tag 2, got {:?}",
        d_wind.field
    );
    let d_wind_sim = sim_a.first_difference(&sim_wind).unwrap().unwrap();
    assert_eq!(d_wind_sim.field, vec![2]);

    let mut sim_step = Sim::load::<SoftTestGame>(&save_base).unwrap();
    sim_step.edit(|w| {
        let mut soft = w.resource_mut::<SoftWorld>();
        let id = soft.body_ids()[0];
        let p = soft.particle_pos(id, 20).unwrap();
        assert!(soft.pluck(id, p, Vec3::new(0.4, 0.2, 0.5), 1.0));
    });
    let d_slab = sim_a.first_difference(&sim_step).unwrap().unwrap();
    assert!(
        d_slab.field.starts_with(&[3]),
        "expected slab diff tag 3, got {:?}",
        d_slab.field
    );
}

#[test]
fn sun_shadow_depth_pass_renders_without_gpu_errors() {
    let Ok(mut gpu) = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
    else {
        return;
    };
    let args = TestArgs {
        base_wind: 2.0,
        spawn_banner: true,
        spawn_rope: true,
        spawn_jelly: true,
        quiet_sleepers: 0,
    };
    let mut sim = Sim::new::<SoftTestGame>(args, 11, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 64.0,
            height: 64.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(SoftRenderer::new());
    renderer.add(
        Post::new()
            .lit()
            .effect::<AmbientOcclusion>()
            .effect::<Grade>(),
    );
    renderer.light(ViewId(0));
    renderer.advance(&mut sim, &mut [&mut view], 4, &Settings::default());

    let tex = Handle::new(0, 1);
    let init = Frame {
        commands: vec![Command::CreateTexture(
            tex,
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: 64,
                    height: 64,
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
    let schedule = vec![
        exact_game_render_core::ScheduledPass::depth_only()
            .named("sun.0")
            .target(exact_game_render_core::PassTarget::Depth("sun.0", [64, 64])),
        exact_game_render_core::ScheduledPass::depth_only()
            .named("post.depth")
            .target(exact_game_render_core::PassTarget::Depth(
                "post.depth",
                [64, 64],
            )),
        exact_game_render_core::ScheduledPass::color().target(
            exact_game_render_core::PassTarget::Linear("post.scene", [64, 64]),
        ),
        exact_game_render_core::ScheduledPass::color(),
    ];
    let mut frame = renderer.frame_scheduled(
        &sim,
        &view,
        0.5,
        PresentTarget::SharedTexture(tex),
        &schedule,
    );
    frame.commands.insert(
        frame.commands.len() - 1,
        Command::ReadTexture {
            texture: tex,
            into: 1,
        },
    );
    let out = run_gpu_frames(&mut gpu, &[init, frame]).pop().unwrap();
    assert_eq!(out.len(), 64 * 64 * 4);
}

#[test]
fn ambient_wind_wakes_sleeping_cloth_and_jellies_share_interned_cut() {
    let mut sim = Sim::new::<SoftTestGame>(
        TestArgs {
            base_wind: 0.0,
            spawn_banner: true,
            spawn_rope: false,
            spawn_jelly: false,
            quiet_sleepers: 0,
        },
        71,
        Identity::default(),
    )
    .unwrap();
    let banner = sim.world().resource::<SoftWorld>().body_ids()[0];
    // Step with calm wind until banner sleeps.
    for _ in 0..500 {
        sim.step(1);
        if sim.world().resource::<SoftWorld>().is_asleep(banner) == Some(true) {
            break;
        }
    }
    assert_eq!(
        sim.world().resource::<SoftWorld>().is_asleep(banner),
        Some(true)
    );
    assert!(!sim.world().resource::<SoftWorld>().any_awake());

    // Raising ambient wind (without calling trigger_gust) must wake sleeping cloth.
    sim.edit(|w| {
        w.resource_mut::<SoftWorld>()
            .set_wind(Vec3::new(1.0, 0.0, 0.25), 6.0);
    });
    assert!(
        sim.world().resource::<SoftWorld>().any_awake(),
        "ambient wind above wind_wake_threshold must wake sleeping cloth"
    );
    sim.step(1);
    assert_eq!(
        sim.world().resource::<SoftWorld>().is_asleep(banner),
        Some(false)
    );

    // Repeated drop_jelly calls at distinct origins must share a single interned topology cut.
    let mut jelly_sim = Sim::new::<SoftTestGame>(
        TestArgs {
            base_wind: 0.0,
            spawn_banner: false,
            spawn_rope: false,
            spawn_jelly: false,
            quiet_sleepers: 0,
        },
        72,
        Identity::default(),
    )
    .unwrap();
    let baseline = jelly_sim.save().len();
    jelly_sim.edit(|w| {
        let mut soft = w.resource_mut::<SoftWorld>();
        for i in 0..12 {
            soft.drop_jelly(
                Vec3::new(
                    i as f32 * 0.7 - 3.5,
                    2.5 + (i % 3) as f32 * 0.4,
                    0.2 * i as f32,
                ),
                [0.2, 0.85, 0.9, 1.0],
                3,
            );
        }
    });
    let after_12 = jelly_sim.save().len();
    jelly_sim.edit(|w| {
        let mut soft = w.resource_mut::<SoftWorld>();
        for i in 12..36 {
            soft.drop_jelly(
                Vec3::new(i as f32 * 0.5 - 8.0, 2.8, -0.3 * i as f32),
                [0.95, 0.4, 0.25, 1.0],
                3,
            );
        }
    });
    let after_36 = jelly_sim.save().len();
    assert!(after_12 > baseline);
    assert!(
        after_36 <= after_12 + 128,
        "repeated jelly drops at distinct positions must share 1 interned cut (after_12={after_12}, after_36={after_36})"
    );
}
