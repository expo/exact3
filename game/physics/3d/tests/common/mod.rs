#![allow(dead_code)]
pub use exact_game_collide::{Collider, Shape};
pub use exact_game_core::{Entity, Game, Identity, Input, Sim, Transform, World};
pub use exact_game_math::{Pose, Vec3};
pub use exact_game_physics_3d::*;

pub struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        register(Registration::new())
    }
    fn setup(w: &mut World, _: &()) {
        initialize(w, Some(limits()));
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        step(w).unwrap();
    }
}
pub fn limits() -> Limits {
    Limits {
        max_bodies: 16000,
        max_colliders: 16000,
        max_active_pairs: 64000,
        max_manifolds: 64000,
        max_touching_pairs: 64000,
        max_joints: 16000,
        max_constraint_rows: 256000,
        max_impacts: 256,
        max_scratch_bytes: 64 << 20,
        max_entity_slots: 1 << 20,
        max_map_row_slots: 64000,
        ..Default::default()
    }
}
pub fn scene() -> Sim {
    Sim::new::<Scene>((), 0, Identity::default()).unwrap()
}
pub fn body(w: &mut World, x: f32, y: f32, kind: u8, shape: Shape) -> Entity {
    let e = w.spawn((
        Transform(Pose {
            translation: Vec3::new(x, y, 0.),
            ..Pose::IDENTITY
        }),
        Collider::new(shape),
        Material {
            friction: 0.5,
            restitution: 0.,
        },
    ));
    set(
        w,
        e,
        RigidBody3D {
            motion_kind: kind,
            ..Default::default()
        },
    );
    set(
        w,
        e,
        MassProps3D {
            inv_mass: 1.,
            inv_inertia: [6., 6., 6., 0., 0., 0.],
            ..Default::default()
        },
    );
    set(w, e, Velocity3D::default());
    e
}
pub fn block(x: f32, y: f32) -> Shape {
    Shape::Box {
        half: Vec3::new(x, y, 0.5),
    }
}
pub fn floor(w: &mut World) -> Entity {
    body(
        w,
        0.,
        -0.5,
        0,
        Shape::Box {
            half: Vec3::new(100., 0.5, 100.),
        },
    )
}
pub fn stack(w: &mut World, width: usize, height: usize, pile: bool) -> (Entity, Vec<Entity>) {
    let floor = body(
        w,
        0.,
        -0.5,
        if pile { 1 } else { 0 },
        Shape::Box {
            half: Vec3::new(200., 0.5, 200.),
        },
    );
    let mut boxes = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let x = if pile {
                (x as f32 + (y % 2) as f32 * 0.5) * 1.04
            } else {
                x as f32 * 2.0
            };
            for z in 0..if pile { 10 } else { 1 } {
                let e = body(w, x, y as f32 + 0.5, 2, block(0.5, 0.5));
                let mut pose = w.require::<Transform>(e).0;
                pose.translation.z = z as f32 * 1.04 + (y / 2 % 2) as f32 * 0.52;
                if pile {
                    w.insert(e, Transform(pose));
                }
                boxes.push(e);
            }
        }
    }
    (floor, boxes)
}
pub fn no_gravity(w: &mut World) {
    w.insert_resource(Gravity3D::default());
}
pub fn velocity(w: &mut World, e: Entity, x: f32, y: f32) {
    set(
        w,
        e,
        Velocity3D {
            linear: [x, y, 0.],
            ..Default::default()
        },
    );
}
pub fn circle(r: f32) -> Shape {
    Shape::Sphere { radius: r }
}
pub fn resting(w: &mut World, n: usize) -> Vec<Entity> {
    (0..n)
        .map(|i| {
            let e = body(
                w,
                (i % 100) as f32 * 2.,
                (i / 100) as f32 * 2.,
                2,
                block(0.5, 0.5),
            );
            set(
                w,
                e,
                Velocity3D {
                    flags: FLAG_ASLEEP,
                    quiet_ticks: 30,
                    ..Default::default()
                },
            );
            e
        })
        .collect()
}
/// The measured diagonal pile: 2,000 boxes over a kinematic floor, never asleep,
/// alternate layers offset in depth.
pub fn measured_pile(w: &mut World) -> (Entity, Vec<Entity>) {
    w.resource_mut::<PhysicsConfig>().quiet_ticks = u16::MAX.into();
    let (floor, boxes) = stack(w, 20, 10, true);
    for (layer, rows) in boxes.chunks_exact(200).enumerate() {
        for (index, &e) in rows.iter().enumerate() {
            let mut t = *w.require::<Transform>(e);
            t.0.translation.z = (index % 10) as f32 * 1.04 + (layer % 2) as f32 * 0.52;
            w.insert(e, t);
        }
    }
    (floor, boxes)
}
/// The pile's floor target before tick `tick`: a sixty-tick sway along x.
pub fn pile_floor(w: &mut World, floor: Entity, tick: usize) {
    let mut pose = w.require::<Transform>(floor).0;
    let phase = (tick + 1) % 60;
    pose.translation.x = (1. - (phase as f32 - 30.).abs() / 15.) / 1024.;
    w.insert(floor, KinematicTarget { active: 1, pose });
}

pub fn select_sweep(w: &mut World, e: Entity, swept: bool) {
    if swept {
        let mut row = *w.require::<RigidBody3D>(e);
        row.ccd_mode = CcdMode::SWEPT;
        set(w, e, row);
    }
}

/// The terrain fixture registers only the stores it supplies.
pub fn ground_registration<const TILES: bool, const FIELD: bool>() -> Registration {
    let reg = Registration::new();
    match (TILES, FIELD) {
        (true, true) => sources::register_kind::<sources::Receipt>(reg),
        (false, true) => sources::register_kind::<sources::rigid::HeightReceipt>(reg),
        _ => sources::register_tiles(reg),
    }
}
