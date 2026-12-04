//! Comprehensive verification & W1 seeded tests for `exact-game-destruction` (LLP 1208.007).
#![forbid(unsafe_code)]

use exact_game_3d::{Environment, Fill, Material as Mat3D, Shape as Shape3D, Solid, Solids, Sun};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_destruction::{
    blast_falloff, blast_flash_light, blast_impulse_magnitude, camera_trauma, detonate,
    entity_fuse_progress, fuse_progress, initialize, list as destruction_list, step_destruction,
    try_detonate, ActiveBlast, BlastPlume, BlastPlumeRenderer, DebrisShard, Destructible,
    DestructionState, FractureTable, PendingBlast, PlumeLighting, ScorchDecal, ScorchDecalRenderer,
    ScorchMark, ShockwaveDistort, MASS_CONSERVATION_EPS, MAX_SCORCH, RECIPE_ARCH_KEYSTONE,
    RECIPE_EXPLOSIVE_BARREL, RECIPE_MASONRY_BLOCK, RECIPE_TOWER_PILLAR, RECIPE_WOODEN_CRATE,
};
use exact_game_physics_3d::{
    initialize as init_physics, mass_properties_of, register as register_physics, spawn_body,
    step as step_physics, BodyDef, BodyMass, BodyShape, Limits, Motion, Shape, Velocity3D,
};
use exact_game_post::{grade_list, tone_map_list, Grade, Post, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::{Place, Renderer, SampleCount, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, ReplyBody, SubmissionId,
    TextureDesc, TextureUsage,
};

fn spawn_box(w: &mut World, motion: Motion, pos: Vec3, half: Vec3, density: f32) -> Entity {
    let mut def = BodyDef::new(
        motion,
        Pose {
            translation: pos,
            ..Pose::IDENTITY
        },
    );
    def.mass = BodyMass::Density(density);
    spawn_body(w, def, &[BodyShape::new(Shape::Box { half })]).expect("spawn box")
}

// ---------------------------------------------------------------------------
// 1. Determinism, multi-barrel chain detonation, save/load & rollback equality
// ---------------------------------------------------------------------------

struct ChainYard;

impl Game for ChainYard {
    type Args = ();

    fn registration() -> Registration {
        register_physics(Registration::new().list(destruction_list()))
    }

    fn setup(w: &mut World, _: &()) {
        init_physics(w, Some(Limits::sized(256, 32, 8)));
        initialize(w, Some(96));

        // Static quarry floor.
        spawn_box(
            w,
            Motion::Static,
            Vec3::new(0.0, -0.5, 0.0),
            Vec3::new(20.0, 0.5, 20.0),
            1.0,
        );

        // Masonry block, tower pillar, arch keystone, wooden crate.
        let b1 = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(0.0, 0.6, 0.0),
            Vec3::new(0.5, 0.45, 0.5),
            2.4,
        );
        w.insert(b1, Destructible::structure(RECIPE_MASONRY_BLOCK, 10.0, 1));

        let b2 = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(1.2, 1.1, 0.0),
            Vec3::new(0.35, 1.0, 0.35),
            2.4,
        );
        w.insert(b2, Destructible::structure(RECIPE_TOWER_PILLAR, 12.0, 1));

        let b3 = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(-1.3, 0.6, 0.4),
            Vec3::new(0.45, 0.4, 0.45),
            2.2,
        );
        w.insert(b3, Destructible::structure(RECIPE_ARCH_KEYSTONE, 10.0, 2));

        let b4 = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(2.2, 0.5, -0.5),
            Vec3::new(0.4, 0.4, 0.4),
            0.8,
        );
        w.insert(b4, Destructible::structure(RECIPE_WOODEN_CRATE, 8.0, 3));

        // 3 explosive barrels arranged in a cascading chain.
        let barrel1 = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(1.5, 0.5, 0.5),
            Vec3::new(0.32, 0.45, 0.32),
            1.5,
        );
        w.insert(barrel1, Destructible::barrel(8.0, 5.5, 120.0, 4));

        let barrel2 = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(4.2, 0.5, 0.5),
            Vec3::new(0.32, 0.45, 0.32),
            1.5,
        );
        w.insert(barrel2, Destructible::barrel(8.0, 5.5, 120.0, 4));

        let barrel3 = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(6.8, 0.5, 0.5),
            Vec3::new(0.32, 0.45, 0.32),
            1.5,
        );
        w.insert(barrel3, Destructible::barrel(8.0, 5.5, 120.0, 4));
    }

    fn tick(w: &mut World, _: &Input, _: &()) {
        let tick = w.tick().0;
        let recipes = FractureTable::builtin();
        if tick == 2 {
            detonate(
                w,
                &recipes,
                Vec3::new(0.2, 0.5, 0.1),
                4.5,
                140.0,
                tick,
                0xC0FF_EE01,
            );
        }
        step_destruction(w, &recipes, tick);
        step_physics(w).expect("physics step");
    }
}

#[test]
fn determinism_and_save_load_rollback_chain_detonation() {
    let mut sim_a = Sim::new::<ChainYard>((), 7, Identity::default()).unwrap();
    let mut sim_b = Sim::new::<ChainYard>((), 7, Identity::default()).unwrap();
    sim_a.hold_confirmation();

    let mut hashes_a = Vec::new();
    let mut mid_save = None;
    let mut mid_checkpoint = None;
    let mut saw_pending_fuse = false;

    for t in 0..42 {
        sim_a.step(1);
        sim_b.step(1);
        assert_eq!(
            sim_a.hash(),
            sim_b.hash(),
            "fresh runs diverged at tick {t}"
        );
        hashes_a.push(sim_a.hash());

        if t == 4 {
            let world = sim_a.world();
            let state = world.resource::<DestructionState>();
            if let Some(pending) = state.pending_blasts.first() {
                saw_pending_fuse = true;
                let delay = pending.trigger_tick - pending.queued_tick;
                assert!(
                    (4..=8).contains(&delay),
                    "barrel chain delay must be in 4..=8 ticks, got {delay}"
                );
                let prog0 = fuse_progress(pending, pending.queued_tick, 0.0);
                let prog_mid = fuse_progress(pending, pending.queued_tick + delay / 2, 0.5);
                let prog_end = fuse_progress(pending, pending.trigger_tick, 0.0);
                assert!(prog0 < prog_mid && prog_mid < prog_end);
                assert_eq!(prog_end, 1.0);
                if let Some(src) = pending.source {
                    assert!(entity_fuse_progress(&state, src, t + 1, 0.5).is_some());
                }
            }
        }
        if t == 5 {
            mid_checkpoint = Some(sim_a.checkpoint());
            mid_save = Some(sim_a.save());
        }
    }

    assert!(
        saw_pending_fuse,
        "expected at least one barrel fuse to be primed"
    );

    // Verify multiple cascading chain detonations occurred and produced debris shards.
    {
        let w = sim_a.world();
        let state = w.resource::<DestructionState>();
        assert!(
            state.scorch_marks.len() >= 3,
            "expected >= 3 blasts from chain barrels, got {}",
            state.scorch_marks.len()
        );
        let shard_count = w.query::<&DebrisShard>().iter().count();
        assert!(
            shard_count >= 15,
            "expected fractured debris shards, got {shard_count}"
        );
    }

    // Save/load from mid-chain tick 5 must match continuous run bit-for-bit at tick 42.
    let mut loaded = Sim::load::<ChainYard>(mid_save.as_ref().unwrap()).unwrap();
    assert_eq!(loaded.hash(), hashes_a[5]);
    loaded.step(36);
    assert_eq!(
        loaded.hash(),
        *hashes_a.last().unwrap(),
        "save/load mid-chain diverged from continuous run"
    );

    // Checkpoint rollback to tick 5 and re-simulation must match bit-for-bit at tick 42.
    let cp = mid_checkpoint.unwrap();
    sim_a.restore(&cp).expect("restore checkpoint");
    assert_eq!(sim_a.hash(), hashes_a[5]);
    sim_a.step(36);
    assert_eq!(
        sim_a.hash(),
        *hashes_a.last().unwrap(),
        "checkpoint rollback diverged from continuous run"
    );
}

// ---------------------------------------------------------------------------
// 2. Mass conservation and W1 seeded missing-shard refusal
// ---------------------------------------------------------------------------

struct SingleRecipeBench;

impl Game for SingleRecipeBench {
    type Args = ();

    fn registration() -> Registration {
        register_physics(Registration::new().list(destruction_list()))
    }

    fn setup(w: &mut World, _: &()) {
        init_physics(w, Some(Limits::sized(128, 16, 4)));
        initialize(w, Some(96));
    }

    fn tick(_: &mut World, _: &Input, _: &()) {}
}

#[test]
fn mass_conservation_and_seeded_missing_shard_refusal() {
    let recipes = FractureTable::builtin();
    recipes.validate().expect("built-in fracture table valid");

    for recipe_id in [
        RECIPE_MASONRY_BLOCK,
        RECIPE_TOWER_PILLAR,
        RECIPE_ARCH_KEYSTONE,
        RECIPE_WOODEN_CRATE,
        RECIPE_EXPLOSIVE_BARREL,
    ] {
        let recipe = recipes.get(recipe_id).expect("built-in recipe");
        assert!(
            (recipe.mass_share_sum() - 1.0).abs() <= MASS_CONSERVATION_EPS,
            "recipe {recipe_id} mass_share sum must equal 1.0"
        );

        let mut sim = Sim::new::<SingleRecipeBench>((), 11, Identity::default()).unwrap();
        let (intact_mass, shard_mass_sum, spawned) = sim.edit(|w| {
            let e = spawn_box(
                w,
                Motion::Dynamic,
                Vec3::new(0.0, 2.0, 0.0),
                Vec3::new(0.5, 0.5, 0.5),
                3.5,
            );
            let intact_mass = mass_properties_of(w, e).unwrap().mass;
            // Attach non-explosive destructible using this recipe so it fractures immediately.
            w.insert(e, Destructible::structure(recipe_id, 5.0, 7));

            let out = detonate(w, &recipes, Vec3::new(0.0, 1.5, 0.0), 5.0, 80.0, 0, 99);
            assert_eq!(out.fractured_count, 1);
            assert!(
                !w.alive(e),
                "intact body must be removed before shards spawn"
            );

            let mut sum = 0.0f32;
            let mut count = 0u32;
            for (se, shard) in w.query::<&DebrisShard>().iter() {
                assert_eq!(shard.material_id, 7);
                sum += mass_properties_of(w, se).unwrap().mass;
                count += 1;
            }
            (intact_mass, sum, count)
        });

        assert_eq!(spawned as usize, recipe.shards.len());
        assert!(
            (shard_mass_sum - intact_mass).abs() <= MASS_CONSERVATION_EPS * intact_mass.max(1.0),
            "recipe {recipe_id}: shard sum {shard_mass_sum} != intact {intact_mass}"
        );
    }

    // W1 seeded mutation: drop one shard from a recipe -> sum < 1.0 MUST be refused!
    let mut broken_recipe = recipes.get(RECIPE_MASONRY_BLOCK).unwrap().clone();
    broken_recipe.shards.pop();
    assert!(
        broken_recipe.validate().is_err(),
        "seeded missing-shard recipe must be refused by validate()"
    );
    let mut broken_table = FractureTable::empty();
    let bad_id = broken_table.push(broken_recipe);
    assert!(broken_table.validate().is_err());

    let mut sim = Sim::new::<SingleRecipeBench>((), 13, Identity::default()).unwrap();
    let res = sim.edit(|w| {
        let e = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::new(0.5, 0.5, 0.5),
            2.0,
        );
        w.insert(e, Destructible::structure(bad_id, 5.0, 1));
        try_detonate(w, &broken_table, Vec3::new(0.0, 1.5, 0.0), 5.0, 80.0, 0, 7)
    });
    assert!(
        res.is_err(),
        "seeded missing-shard mutation must be refused by try_detonate"
    );

    // Verify static Destructible (e.g. fixed stone arch) also fractures cleanly into dynamic shards.
    let mut static_sim = Sim::new::<SingleRecipeBench>((), 19, Identity::default()).unwrap();
    let static_shards = static_sim.edit(|w| {
        let arch = spawn_box(
            w,
            Motion::Static,
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::new(0.6, 0.4, 0.5),
            2.4,
        );
        w.insert(arch, Destructible::structure(RECIPE_ARCH_KEYSTONE, 10.0, 2));
        let out = detonate(w, &recipes, Vec3::new(0.0, 1.5, 0.0), 4.0, 90.0, 0, 55);
        assert_eq!(out.fractured_count, 1);
        assert!(!w.alive(arch));
        step_physics(w).expect("static fracture shards step cleanly");
        w.query::<&DebrisShard>().iter().count()
    });
    assert_eq!(
        static_shards,
        recipes.get(RECIPE_ARCH_KEYSTONE).unwrap().shards.len()
    );
}

// ---------------------------------------------------------------------------
// 3. Monotonic quadratic falloff, zero beyond radius & seeded inverse refusal
// ---------------------------------------------------------------------------

fn verify_falloff_law(falloff_fn: fn(f32, f32) -> f32) -> Result<(), &'static str> {
    let r = 6.0f32;
    let mut prev = falloff_fn(0.0, r);
    if (prev - 1.0).abs() > 1e-5 {
        return Err("falloff at d=0 must equal 1.0");
    }
    for step in 1..=24 {
        let d = r * (step as f32 / 24.0);
        let cur = falloff_fn(d, r);
        if !(0.0..=1.0).contains(&cur) || cur > prev {
            return Err("falloff must be monotonically non-increasing in [0, 1]");
        }
        if step < 24 && cur >= prev {
            return Err("falloff must strictly decrease inside radius");
        }
        prev = cur;
    }
    if falloff_fn(r, r) != 0.0 || falloff_fn(r + 0.01, r) != 0.0 || falloff_fn(r * 2.0, r) != 0.0 {
        return Err("falloff must be strictly zero at and beyond radius");
    }
    Ok(())
}

#[test]
fn quadratic_falloff_monotonic_zero_outside_and_seeded_inverse_refusal() {
    verify_falloff_law(blast_falloff).expect("production blast_falloff satisfies law");
    assert!((blast_falloff(3.0, 6.0) - 0.25).abs() < 1e-6);
    assert_eq!(blast_impulse_magnitude(6.0, 6.0, 100.0), 0.0);
    assert_eq!(blast_impulse_magnitude(8.0, 6.0, 100.0), 0.0);

    // W1 seeded mutation: inverted falloff increases with distance -> MUST be refused!
    fn seeded_inverse_falloff(d: f32, r: f32) -> f32 {
        if d < r {
            1.0 - blast_falloff(d, r)
        } else {
            0.0
        }
    }
    assert!(
        verify_falloff_law(seeded_inverse_falloff).is_err(),
        "seeded inverse-falloff mutation must be refused"
    );

    // Verify real physics impulses follow monotonicity, zero outside radius, and apply spin.
    let recipes = FractureTable::builtin();
    let mut sim = Sim::new::<SingleRecipeBench>((), 17, Identity::default()).unwrap();
    let (v_near, w_near, v_mid, v_far) = sim.edit(|w| {
        let near = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(1.5, 1.0, 0.0),
            Vec3::splat(0.35),
            2.0,
        );
        let mid = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(3.5, 1.0, 0.0),
            Vec3::splat(0.35),
            2.0,
        );
        let far = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(6.5, 1.0, 0.0),
            Vec3::splat(0.35),
            2.0,
        );
        detonate(w, &recipes, Vec3::new(0.0, 1.0, 0.0), 5.0, 90.0, 0, 42);
        let speed = |e| {
            let v = w.require::<Velocity3D>(e).linear;
            Vec3::new(v[0], v[1], v[2]).length()
        };
        let spin = |e| {
            let a = w.require::<Velocity3D>(e).angular;
            Vec3::new(a[0], a[1], a[2]).length()
        };
        (speed(near), spin(near), speed(mid), speed(far))
    });
    assert!(v_near > v_mid && v_mid > 0.0, "near={v_near}, mid={v_mid}");
    assert_eq!(v_far, 0.0, "body outside radius must receive zero impulse");
    assert!(
        w_near > 0.01,
        "off-center blast must induce tumble spin, got {w_near}"
    );
}

// ---------------------------------------------------------------------------
// 4. FIFO debris ring cap stays strictly inside physics_3d::Limits
// ---------------------------------------------------------------------------

struct TightLimitsYard;

impl Game for TightLimitsYard {
    type Args = ();

    fn registration() -> Registration {
        register_physics(Registration::new().list(destruction_list()))
    }

    fn setup(w: &mut World, _: &()) {
        // Tight cap: only 28 bodies max! Without FIFO eviction, 6 fractured blocks (36 shards)
        // would overflow Limits::max_bodies!
        init_physics(w, Some(Limits::sized(28, 16, 4)));
        initialize(w, Some(12));
        spawn_box(
            w,
            Motion::Static,
            Vec3::new(0.0, -0.5, 0.0),
            Vec3::new(20.0, 0.5, 20.0),
            1.0,
        );
    }

    fn tick(_: &mut World, _: &Input, _: &()) {}
}

#[test]
fn fifo_debris_ring_cap_stays_inside_limits_and_scorch_ring_bounds() {
    let recipes = FractureTable::builtin();
    let mut sim = Sim::new::<TightLimitsYard>((), 23, Identity::default()).unwrap();

    sim.edit(|w| {
        let mut total_evicted = 0u32;
        for wave in 0..6u64 {
            let x = (wave as f32 - 2.5) * 2.5;
            let block = spawn_box(
                w,
                Motion::Dynamic,
                Vec3::new(x, 0.8, 0.0),
                Vec3::new(0.45, 0.45, 0.45),
                2.0,
            );
            w.insert(block, Destructible::structure(RECIPE_MASONRY_BLOCK, 5.0, 1));
            let outcome = detonate(
                w,
                &recipes,
                Vec3::new(x, 0.5, 0.0),
                3.0,
                70.0,
                wave + 1,
                100 + wave as u32,
            );
            total_evicted += outcome.evicted_debris;
            step_physics(w).expect("physics step must never exceed tight Limits");

            let live_shards = w.query::<&DebrisShard>().iter().count();
            assert!(
                live_shards <= 12,
                "live debris {live_shards} exceeded max_debris=12 at wave {wave}"
            );
        }
        assert!(
            total_evicted >= 24,
            "expected FIFO eviction >= 24, got {total_evicted}"
        );

        // Verify FIFO order: surviving shards must belong to the newest waves (5 and 6).
        for (_, shard) in w.query::<&DebrisShard>().iter() {
            assert!(
                shard.spawn_tick >= 5,
                "expected oldest shards evicted FIFO, found spawn_tick={}",
                shard.spawn_tick
            );
        }

        // Verify scorch ring buffer stays capped at MAX_SCORCH (64) after 80 blasts.
        for i in 0..80u64 {
            detonate(
                w,
                &recipes,
                Vec3::new(i as f32 * 0.1, 0.0, 5.0),
                1.5,
                20.0,
                100 + i,
                i as u32,
            );
        }
        assert_eq!(
            w.resource::<DestructionState>().scorch_marks.len(),
            MAX_SCORCH
        );
    });
}

// ---------------------------------------------------------------------------
// 5. Presentation helpers, ShockwaveDistort identity fade, and deadline settle
// ---------------------------------------------------------------------------

#[test]
fn presentation_helpers_and_shockwave_pack_and_expire() {
    let mut state = DestructionState::default();
    assert_eq!(camera_trauma(&state, 10, 0.0), 0.0);
    assert!(!ShockwaveDistort::from_blasts(&state, 10, 0.0).is_active());

    let blast0 = ActiveBlast {
        origin: Vec3::new(1.0, 0.5, -2.0),
        radius: 4.0,
        power: 120.0,
        start_tick: 10,
        duration_ticks: 120,
        seed: 1,
    };
    let blast1 = ActiveBlast {
        origin: Vec3::new(-2.0, 1.0, 1.0),
        radius: 5.0,
        power: 140.0,
        start_tick: 15,
        duration_ticks: 120,
        seed: 2,
    };
    state.push_active_blast(blast0);
    state.push_active_blast(blast1);

    let trauma_peak = camera_trauma(&state, 15, 0.0);
    let trauma_later = camera_trauma(&state, 60, 0.0);
    assert!(trauma_peak > 0.8 && trauma_later < trauma_peak * 0.3);

    let (_, flash_cd, flash_range) = blast_flash_light(&blast0, 10, 0.0, 60.0).unwrap();
    assert!(flash_cd >= 75_000.0 && flash_range >= 10.0);
    assert!(blast_flash_light(&blast0, 50, 0.0, 60.0).is_none());

    // Both shockwaves active simultaneously at tick 16.
    let sw = ShockwaveDistort::from_blasts(&state, 16, 0.5);
    assert!(sw.is_active());
    assert!(sw.wave0_params[0] * sw.wave0_params[3] > 0.0);
    assert!(sw.wave1_params[0] * sw.wave1_params[3] > 0.0);

    // Past 0.45 s (> 27 ticks after tick 15), shockwave decays to exact identity.
    let sw_expired = ShockwaveDistort::from_blasts(&state, 50, 0.0);
    assert_eq!(sw_expired, ShockwaveDistort::default());
    assert!(!sw_expired.is_active());
}

// ---------------------------------------------------------------------------
// 6. Real exact-gpu-wgpu headless render test (fireball + scorch + shockwave)
// ---------------------------------------------------------------------------

const SIZE: [u32; 2] = [96, 96];

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct RenderCase {
    show_scorch: bool,
    show_plume: bool,
    show_shockwave: bool,
    shockwave_behind_camera: bool,
    show_occluder_wall: bool,
    msaa: bool,
    scorch_start_tick: u64,
}

components! { resources: [RenderCase], }

struct RenderScene;

impl Game for RenderScene {
    type Args = RenderCase;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_render_core::list())
            .list(exact_game_3d::list())
            .list(destruction_list())
            .list(exact_game_post::list())
            .list(grade_list())
            .list(tone_map_list())
    }

    fn setup(w: &mut World, args: &RenderCase) {
        w.insert_resource(*args);
    }

    fn tick(_: &mut World, _: &Input, _: &RenderCase) {}

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let args = *out.resource::<RenderCase>(w);
            out.instance("sun")
                .look(Sun::new(Vec3::new(-0.35, -0.85, -0.35), 60_000.0))
                .look(Fill::new(Vec3::new(0.4, -0.5, 0.4), 10_000.0))
                .look(Environment::day());
            out.instance("floor")
                .look(Place(Pose::IDENTITY))
                .look(Solid::new(
                    exact_game_3d::ShapeId(0),
                    exact_game_3d::MaterialId(0),
                ));
            // Textured background pillars so shockwave refraction produces a crisp visible shift.
            out.instance("pillar_l")
                .look(Place(Pose {
                    translation: Vec3::new(-1.8, 1.0, -0.6),
                    ..Pose::IDENTITY
                }))
                .look(Solid::new(
                    exact_game_3d::ShapeId(1),
                    exact_game_3d::MaterialId(1),
                ));
            out.instance("pillar_r")
                .look(Place(Pose {
                    translation: Vec3::new(1.8, 1.0, -0.6),
                    ..Pose::IDENTITY
                }))
                .look(Solid::new(
                    exact_game_3d::ShapeId(1),
                    exact_game_3d::MaterialId(1),
                ));
            if args.show_occluder_wall {
                out.instance("occluder")
                    .look(Place(Pose {
                        translation: Vec3::new(0.0, 1.8, 3.0),
                        ..Pose::IDENTITY
                    }))
                    .look(Solid::new(
                        exact_game_3d::ShapeId(2),
                        exact_game_3d::MaterialId(1),
                    ));
            }
            out.instance("plume_light").look(PlumeLighting::default());

            if args.show_scorch {
                let mark = ScorchMark {
                    center: Vec3::new(0.0, 0.0, 0.0),
                    radius: 2.8,
                    start_tick: args.scorch_start_tick,
                    seed: 77,
                };
                out.instance("scorch_0")
                    .look(ScorchDecal::from_mark(&mark, 60.0));
            }

            if args.show_plume {
                let blast = ActiveBlast {
                    origin: Vec3::new(0.0, 0.55, 0.0),
                    radius: 2.2,
                    power: 150.0,
                    start_tick: 0,
                    duration_ticks: 120,
                    seed: 1234,
                };
                out.instance("plume_0")
                    .look(BlastPlume::from_blast(&blast, 60.0));
            }
        });
    }

    fn view(w: &Read, v: &mut ViewTick) {
        let args = *w.resource::<RenderCase>();
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 3.4, 5.2),
                rotation: Quat::from_axis_angle(Vec3::X, -0.54),
                ..Pose::IDENTITY
            },
            Lens::perspective(0.85, 0.1),
        ));
        if args.show_shockwave {
            let center = if args.shockwave_behind_camera {
                Vec3::new(0.0, 3.4, 14.0)
            } else {
                Vec3::new(0.0, 0.55, 0.0)
            };
            v.post(ShockwaveDistort {
                wave0_geom: [center.x, center.y, center.z, 1.6],
                wave0_params: [0.055, 0.10, 0.45, 1.0],
                wave1_geom: [0.0; 4],
                wave1_params: [0.0; 4],
            });
        }
        v.post(Grade {
            exposure: -13.0,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
    }
}

fn gpu_device() -> Option<exact_gpu_wgpu::WgpuDevice> {
    pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default())).ok()
}

fn submit_and_read(gpu: &mut exact_gpu_wgpu::WgpuDevice, frames: &[Frame]) -> Vec<Vec<u8>> {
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

fn render_case(args: RenderCase, ticks: u64) -> Option<(Vec<[u8; 4]>, bool)> {
    let mut gpu = gpu_device()?;
    let mut sim = Sim::new::<RenderScene>(args, 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: SIZE[0] as f32,
            height: SIZE[1] as f32,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    if args.msaa {
        renderer.msaa(SampleCount::Four);
    }
    let mut solids = Solids::new();
    solids.shape(Shape3D::plane(14.0, 14.0));
    solids.shape(Shape3D::cuboid(Vec3::new(0.45, 1.0, 0.45)));
    solids.shape(Shape3D::cuboid(Vec3::new(4.0, 2.5, 0.25)));
    solids.material(Mat3D::new([0.55, 0.50, 0.44]).roughness(0.85));
    solids.material(Mat3D::new([0.25, 0.55, 0.78]).roughness(0.4));
    renderer.add(solids);
    renderer.add(ScorchDecalRenderer::new());
    renderer.add(BlastPlumeRenderer::new());
    renderer.add(
        Post::new()
            .lit()
            .effect::<ShockwaveDistort>()
            .effect::<Grade>(),
    );
    renderer.light(ViewId(0));
    renderer.advance(&mut sim, &mut [&mut view], ticks, &Settings::default());

    let tex = Handle::new(0, 1);
    let init = Frame {
        commands: vec![Command::CreateTexture(
            tex,
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: SIZE[0],
                    height: SIZE[1],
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
    let target = PresentTarget::SharedTexture(tex);
    let mut frame = renderer.frame(&sim, &view, 1.0, target);
    let wants_after = renderer.wants_frame(&sim, &view);
    frame.commands.insert(
        frame.commands.len() - 1,
        Command::ReadTexture {
            texture: tex,
            into: 1,
        },
    );
    let raw = submit_and_read(&mut gpu, &[init, frame]).pop().unwrap();
    let pixels = raw
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect();
    Some((pixels, wants_after))
}

fn center_luma(pixels: &[[u8; 4]]) -> f32 {
    let mut sum = 0.0f32;
    let mut n = 0u32;
    for y in (SIZE[1] / 3)..(2 * SIZE[1] / 3) {
        for x in (SIZE[0] / 3)..(2 * SIZE[0] / 3) {
            let p = pixels[(y * SIZE[0] + x) as usize];
            sum += 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
            n += 1;
        }
    }
    sum / n.max(1) as f32
}

#[test]
fn headless_wgpu_renders_fireball_scorch_shockwave_and_settles() {
    // 1. Baseline lit floor (no blast FX) -> view settles cleanly after phase=1.0 frame.
    let Some((base, base_wants)) = render_case(RenderCase::default(), 5) else {
        return;
    };
    assert!(!base_wants, "idle view with no active blasts must settle");
    let base_luma = center_luma(&base);
    assert!(
        base_luma > 40.0,
        "expected visible lit floor, base_luma={base_luma}"
    );

    // 2. Cooled scorch decal (240 ticks = 4 s > 3 s ember decay) -> dark ground soot char,
    //    and fresh scorch decal (tick 2 = 0.03 s) -> glowing cooling ember cracks.
    let (scorch, scorch_wants) = render_case(
        RenderCase {
            show_scorch: true,
            scorch_start_tick: 0,
            ..RenderCase::default()
        },
        240,
    )
    .unwrap();
    assert!(!scorch_wants, "cooled scorch decal must settle");
    let scorch_luma = center_luma(&scorch);
    assert!(
        scorch_luma < base_luma - 12.0,
        "expected visible dark ground scorch: scorch_luma={scorch_luma}, base_luma={base_luma}"
    );
    let (fresh_scorch, fresh_wants) = render_case(
        RenderCase {
            show_scorch: true,
            scorch_start_tick: 0,
            ..RenderCase::default()
        },
        2,
    )
    .unwrap();
    assert!(
        fresh_wants,
        "fresh cooling scorch embers should keep requesting frames"
    );
    let ember_diff = fresh_scorch
        .iter()
        .zip(&scorch)
        .filter(|(a, b)| a[0] > b[0].saturating_add(15))
        .count();
    assert!(
        ember_diff >= 10,
        "expected visible hot orange ember cracks in fresh scorch vs cooled, diff={ember_diff}"
    );

    // 3. Active fireball plume at peak (~5 ticks = 0.08 s) -> bright incandescent core + moving.
    let (plume, plume_wants) = render_case(
        RenderCase {
            show_plume: true,
            ..RenderCase::default()
        },
        5,
    )
    .unwrap();
    assert!(
        plume_wants,
        "active blast plume must keep requesting frames"
    );
    let bright_fire_pixels = plume
        .iter()
        .filter(|p| p[0] >= 215 && p[1] >= 130 && p[0] >= p[2])
        .count();
    assert!(
        bright_fire_pixels >= 40,
        "expected visible bright incandescent fireball core pixels, got {bright_fire_pixels}"
    );

    // 4. Expired plume (tick 140 > duration 120) -> settles cleanly to idle!
    let (_expired_plume, expired_wants) = render_case(
        RenderCase {
            show_plume: true,
            ..RenderCase::default()
        },
        140,
    )
    .unwrap();
    assert!(!expired_wants, "expired blast plume must settle to idle");

    // 5. Full combined stack (4x MSAA + scorch + plume + ShockwaveDistort) -> zero GPU errors
    //    and visible refraction delta against no-shockwave render.
    let (full_no_sw, _) = render_case(
        RenderCase {
            show_scorch: true,
            show_plume: true,
            show_shockwave: false,
            msaa: true,
            scorch_start_tick: 0,
            ..RenderCase::default()
        },
        5,
    )
    .unwrap();
    let (full_with_sw, _) = render_case(
        RenderCase {
            show_scorch: true,
            show_plume: true,
            show_shockwave: true,
            msaa: true,
            scorch_start_tick: 0,
            ..RenderCase::default()
        },
        5,
    )
    .unwrap();
    let sw_diff = full_no_sw
        .iter()
        .zip(&full_with_sw)
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        sw_diff >= 60,
        "expected ShockwaveDistort ring to visibly refract pixels, diff={sw_diff}"
    );

    // 6. Behind-camera shockwave must be guarded (clip.w <= 0.05) -> bit-exact identity!
    let (behind_sw, _) = render_case(
        RenderCase {
            show_shockwave: true,
            shockwave_behind_camera: true,
            ..RenderCase::default()
        },
        5,
    )
    .unwrap();
    assert_eq!(
        behind_sw, base,
        "behind-camera shockwave must produce exact identity with no inversion"
    );

    // 7. Soft depth occlusion: opaque wall between camera and fireball occludes the plume.
    let (wall_only, _) = render_case(
        RenderCase {
            show_occluder_wall: true,
            ..RenderCase::default()
        },
        5,
    )
    .unwrap();
    let (wall_with_plume, _) = render_case(
        RenderCase {
            show_occluder_wall: true,
            show_plume: true,
            ..RenderCase::default()
        },
        5,
    )
    .unwrap();
    let occluded_bright = wall_with_plume
        .iter()
        .filter(|p| p[0] >= 215 && p[1] >= 130 && p[0] >= p[2])
        .count();
    assert!(
        occluded_bright < bright_fire_pixels / 4,
        "expected opaque foreground wall to depth-occlude fireball (occluded={occluded_bright}, open={bright_fire_pixels})"
    );
    let _ = wall_only;
}

#[test]
fn same_tick_chain_barrels_do_not_double_detonate() {
    let recipes = FractureTable::builtin();
    let mut sim = Sim::new::<SingleRecipeBench>((), 41, Identity::default()).unwrap();
    sim.edit(|w| {
        let b1 = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(-0.8, 0.5, 0.0),
            Vec3::new(0.35, 0.5, 0.35),
            1.2,
        );
        let b2 = spawn_box(
            w,
            Motion::Dynamic,
            Vec3::new(0.8, 0.5, 0.0),
            Vec3::new(0.35, 0.5, 0.35),
            1.2,
        );
        w.insert(b1, Destructible::barrel(5.0, 5.0, 120.0, 3));
        w.insert(b2, Destructible::barrel(5.0, 5.0, 120.0, 3));

        {
            let mut st = w.resource_mut::<DestructionState>();
            st.push_pending_blast(PendingBlast {
                origin: Vec3::new(-0.8, 0.5, 0.0),
                radius: 5.0,
                power: 120.0,
                queued_tick: 1,
                trigger_tick: 10,
                seed: 101,
                source: Some(b1),
            });
            st.push_pending_blast(PendingBlast {
                origin: Vec3::new(0.8, 0.5, 0.0),
                radius: 5.0,
                power: 120.0,
                queued_tick: 1,
                trigger_tick: 10,
                seed: 202,
                source: Some(b2),
            });
        }

        let out = step_destruction(w, &recipes, 10);
        assert_eq!(
            out.fractured_count, 2,
            "both barrels detonate once on tick 10"
        );
        assert_eq!(
            out.barrels_primed, 0,
            "same-tick due barrel must not be re-queued as a phantom second blast"
        );
        assert!(
            w.resource::<DestructionState>().pending_blasts.is_empty(),
            "no phantom pending blasts may remain after both barrels detonate"
        );
        assert!(!w.alive(b1) && !w.alive(b2));
    });
}
