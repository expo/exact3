#![allow(dead_code)]
pub use exact_game_collide::{Collider, Shape};
pub use exact_game_core::{Entity, Game, Identity, Input, Sim, Transform, World};
pub use exact_game_math::{Pose, Vec3};
pub use exact_game_physics_2d::*;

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
        RigidBody2D {
            motion_kind: kind,
            ..Default::default()
        },
    );
    set(
        w,
        e,
        MassProps2D {
            inv_mass: 1.,
            inv_inertia: 6.,
            ..Default::default()
        },
    );
    set(w, e, Velocity2D::default());
    e
}
pub fn block(x: f32, y: f32) -> Shape {
    Shape::Box {
        half: Vec3::new(x, y, 0.5),
    }
}
pub fn floor(w: &mut World) -> Entity {
    body(w, 0., -0.5, 0, block(100., 0.5))
}
pub fn stack(w: &mut World, width: usize, height: usize, pile: bool) -> (Entity, Vec<Entity>) {
    let floor = body(w, 0., -0.5, if pile { 1 } else { 0 }, block(200., 0.5));
    let mut boxes = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let x = if pile {
                (x as f32 + (y % 2) as f32 * 0.5) * 1.04
            } else {
                x as f32 * 2.0
            };
            boxes.push(body(w, x, y as f32 + 0.5, 2, block(0.5, 0.5)));
        }
    }
    (floor, boxes)
}
pub fn no_gravity(w: &mut World) {
    w.insert_resource(Gravity2D::default());
}
pub fn velocity(w: &mut World, e: Entity, x: f32, y: f32) {
    set(
        w,
        e,
        Velocity2D {
            linear: [x, y],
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
                Velocity2D {
                    flags: FLAG_ASLEEP,
                    quiet_ticks: 30,
                    ..Default::default()
                },
            );
            e
        })
        .collect()
}
