//! Deterministic rigid-body buoyancy, damping, and W1 seeded tests for `exact-game-water-physics`.

use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_physics_3d::{
    initialize, register, step, BodyDef, BodyMass, BodyShape, Motion, Shape, Velocity3D,
};
use exact_game_water::WaterSurface;
use exact_game_water_physics::{list as buoyancy_list, step_buoyancy, Buoyant};

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct SimArgs {
    calm: bool,
    zero_drag_seed: bool,
    include_stone: bool,
    include_raft: bool,
}

impl Default for SimArgs {
    fn default() -> Self {
        Self {
            calm: true,
            zero_drag_seed: false,
            include_stone: false,
            include_raft: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct OceanState {
    time_s: f32,
    calm: bool,
}

components! {
    resources: [SimArgs, OceanState],
}

const DT: f32 = 1.0 / 60.0;

fn surface_from(calm: bool) -> WaterSurface {
    if calm {
        WaterSurface {
            base_height: 0.0,
            sea_state: 0.0,
            ..WaterSurface::calm_cove()
        }
    } else {
        WaterSurface::storm_sea()
    }
}

struct BuoyancyGame;

impl Game for BuoyancyGame {
    type Args = SimArgs;

    fn registration() -> Registration {
        let reg = Registration::new()
            .hz(60)
            .list(list())
            .list(buoyancy_list());
        register(reg)
    }

    fn setup(w: &mut World, args: &SimArgs) {
        initialize(w, Some(exact_game_physics_3d::Limits::sized(16, 16, 0)));
        w.insert_resource(*args);
        w.insert_resource(OceanState {
            time_s: 0.0,
            calm: args.calm,
        });

        let half = Vec3::splat(0.5);
        let mut crate_def = BodyDef::new(
            Motion::Dynamic,
            Pose {
                translation: Vec3::new(0.0, 2.0, 0.0),
                ..Pose::IDENTITY
            },
        );
        crate_def.mass = BodyMass::Density(0.45);
        let crate_id = spawn_body(w, crate_def, &[BodyShape::new(Shape::Box { half })]).unwrap();
        let mut crate_buoyant = Buoyant::box_probes(half, 0.45);
        if args.zero_drag_seed {
            crate_buoyant.linear_drag = 0.0;
            crate_buoyant.angular_drag = 0.0;
        }
        w.insert(crate_id, crate_buoyant);

        if args.include_stone {
            let mut stone_def = BodyDef::new(
                Motion::Dynamic,
                Pose {
                    translation: Vec3::new(3.0, 1.0, 0.0),
                    ..Pose::IDENTITY
                },
            );
            stone_def.mass = BodyMass::Density(2.2);
            let stone_id =
                spawn_body(w, stone_def, &[BodyShape::new(Shape::Box { half })]).unwrap();
            w.insert(stone_id, Buoyant::box_probes(half, 2.2));
        }

        if args.include_raft {
            let raft_half = Vec3::new(1.6, 0.16, 1.0);
            let mut raft_def = BodyDef::new(
                Motion::Dynamic,
                Pose {
                    translation: Vec3::new(-4.0, 0.8, 1.0),
                    ..Pose::IDENTITY
                },
            );
            raft_def.mass = BodyMass::Density(0.42);
            let raft_id = spawn_body(
                w,
                raft_def,
                &[BodyShape::new(Shape::Box { half: raft_half })],
            )
            .unwrap();
            w.insert(raft_id, Buoyant::raft_probes(raft_half, 0.42));
        }
    }

    fn tick(w: &mut World, _: &Input, _: &SimArgs) {
        let mut ocean = *w.resource::<OceanState>();
        let surface = surface_from(ocean.calm);
        step_buoyancy(w, &surface, ocean.time_s, DT);
        step(w).unwrap();
        ocean.time_s += DT;
        w.insert_resource(ocean);
    }
}

use exact_game_physics_3d::spawn_body;

fn run_crate_drop(zero_drag_seed: bool) -> (f32, f32, f32) {
    let mut sim = Sim::new::<BuoyancyGame>(
        SimArgs {
            calm: true,
            zero_drag_seed,
            include_stone: false,
            include_raft: false,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    sim.step(420);
    let mut y_min = f32::INFINITY;
    let mut y_max = f32::NEG_INFINITY;
    let mut last_y = 0.0;
    let mut last_vy = 0.0;
    for _ in 0..60 {
        sim.step(1);
        let w = sim.world();
        let mut q = w.query::<(&Buoyant, &Transform)>();
        let (e, (_, tr)) = q.iter().next().unwrap();
        let y = tr.0.translation.y;
        let vy = w.require::<Velocity3D>(e).linear[1];
        y_min = y_min.min(y);
        y_max = y_max.max(y);
        last_y = y;
        last_vy = vy;
    }
    (last_y, y_max - y_min, last_vy)
}

#[test]
fn wooden_crate_settles_at_expected_waterline_and_damps_oscillation() {
    let (y_final, swing, vy_final) = run_crate_drop(false);
    // Expected equilibrium center y for density 0.45 box with probe_radius = 0.375 at +/-0.375:
    // bottom probes at y - 0.375 submerge 0.90 -> 0.375 - y = 0.3375 -> y_eq = +0.0375 m.
    assert!(
        (y_final - 0.0375).abs() < 0.01,
        "crate settled at y={y_final}, expected ~0.0375m"
    );
    assert!(
        swing < 0.01,
        "crate oscillation did not damp sufficiently: swing={swing}"
    );
    assert!(
        vy_final.abs() < 0.05,
        "crate vertical speed too high: {vy_final}"
    );
}

#[test]
fn seeded_zero_drag_oscillates_past_bound_and_is_refused() {
    let (_, swing, _) = run_crate_drop(true);
    assert!(
        swing > 0.15,
        "seeded zero-drag crate must oscillate past damping bound, got swing={swing}"
    );
}

#[test]
fn heavy_stone_sinks_cleanly_below_waterline() {
    let mut sim = Sim::new::<BuoyancyGame>(
        SimArgs {
            calm: true,
            zero_drag_seed: false,
            include_stone: true,
            include_raft: false,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    sim.step(180);
    let w = sim.world();
    let mut bodies: Vec<_> = w
        .query::<(&Buoyant, &Transform)>()
        .iter()
        .map(|(e, (b, t))| (e, b.density, t.0.translation.y))
        .collect();
    bodies.sort_by_key(|(e, _, _)| e.index);
    assert_eq!(bodies.len(), 2);
    let crate_y = bodies[0].2;
    let stone_e = bodies[1].0;
    let stone_y = bodies[1].2;
    let stone_vy = w.require::<Velocity3D>(stone_e).linear[1];
    assert!(crate_y > -0.5, "wooden crate should stay afloat: {crate_y}");
    assert!(
        stone_y < -4.0 && stone_vy < -1.0,
        "heavy stone (density=2.2) must sink cleanly: y={stone_y}, vy={stone_vy}"
    );
}

#[test]
fn storm_waves_tilt_and_heave_crate_and_raft_stably() {
    let mut sim = Sim::new::<BuoyancyGame>(
        SimArgs {
            calm: false,
            zero_drag_seed: false,
            include_stone: false,
            include_raft: true,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    let mut max_tilt = 0.0f32;
    for _ in 0..300 {
        sim.step(1);
        let w = sim.world();
        for (_, (_, tr)) in w.query::<(&Buoyant, &Transform)>().iter() {
            let p = tr.0.translation;
            assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
            assert!(p.y > -3.0 && p.y < 4.0, "storm body blew up: {p:?}");
            let up = tr.0.rotation.rotate(Vec3::Y);
            max_tilt = max_tilt.max(1.0 - up.y);
        }
    }
    assert!(
        max_tilt > 0.005,
        "expected storm waves to noticeably rock floating bodies, max_tilt={max_tilt}"
    );
}

#[test]
fn save_load_and_checkpoint_rollback_preserve_bit_exact_hash() {
    let mut sim = Sim::new::<BuoyancyGame>(
        SimArgs {
            calm: false,
            zero_drag_seed: false,
            include_stone: true,
            include_raft: true,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    sim.step(90);
    let snap_hash = sim.hash();
    let saved = sim.save();
    let checkpoint = sim.checkpoint();

    sim.step(120);
    let expected_hash = sim.hash();

    let mut loaded = Sim::load::<BuoyancyGame>(&saved).unwrap();
    assert_eq!(loaded.hash(), snap_hash);
    loaded.step(120);
    assert_eq!(
        loaded.hash(),
        expected_hash,
        "save/load diverged after 120 buoyancy steps"
    );

    let mut rolled_back = checkpoint.open();
    assert_eq!(rolled_back.hash(), snap_hash);
    rolled_back.step(120);
    assert_eq!(
        rolled_back.hash(),
        expected_hash,
        "checkpoint rollback diverged after 120 buoyancy steps"
    );
}
