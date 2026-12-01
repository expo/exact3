//! Exercises sealed terrain, convex geometry and bilateral sweep through an exported tick.
#[path = "../tests/common/mod.rs"]
mod common;
use common::*;
#[cfg(physics_sources_fixture)]
#[allow(dead_code)]
#[path = "../../sources/tests/terrain/continuation.rs"]
mod obstacle_fixture;

#[no_mangle]
pub extern "C" fn run(ticks: u32) -> u64 {
    #[cfg(physics_sources_fixture)]
    let mut sim = obstacle_fixture::scene_with_sources::<true, false>();
    #[cfg(not(physics_sources_fixture))]
    let mut sim = scene();
    sim.edit(|w| {
        let p = exact_game_math::Vec2::new;
        let shapes = Shapes2D::seal(
            vec![vec![p(-0.2, 0.), p(0.2, 0.), p(0., 0.5)]],
            vec![vec![p(-3., 0.), p(-2., 0.), p(2., 0.), p(3., 0.)]],
        )
        .unwrap();
        w.insert_resource(shapes);
        let floor = body(w, 0., 0., 0, circle(1.));
        w.insert(
            floor,
            ShapeRef {
                table_kind: 2,
                ordinal: 0,
            },
        );
        let convex = body(w, 0., 0.3, 2, circle(1.));
        w.insert(
            convex,
            ShapeRef {
                table_kind: 1,
                ordinal: 0,
            },
        );
        let ball = body(w, -1., 0.4, 2, circle(0.1));
        let mut r = *w.require::<RigidBody2D>(ball);
        r.ccd_mode = CcdMode::SWEPT;
        set(w, ball, r);
        velocity(w, ball, 90., 0.);
    });
    sim.step(u64::from(ticks));
    sim.hash()
}

#[cfg(physics_collision_fixture)]
#[path = "../../core/tests/shared/collision_fixture.rs"]
mod collision_fixture;

#[cfg(physics_surface_fixture)]
#[path = "../../core/tests/shared/surface_bytes.rs"]
mod surface_fixture;

#[cfg(physics_added_symbol)]
#[path = "../../core/tests/shared/added_symbol.rs"]
mod added_symbol;
