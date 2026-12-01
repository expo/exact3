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
    let mut sim = obstacle_fixture::scene_with_sources::<
        { !cfg!(physics_heights_only) },
        { !cfg!(physics_tiles_only) },
    >();
    #[cfg(not(physics_sources_fixture))]
    let mut sim = scene();
    sim.edit(|w| {
        let hull = ConvexHull3D::seal(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z],
            vec![vec![0, 2, 1], vec![0, 1, 3], vec![0, 3, 2], vec![1, 2, 3]],
        )
        .unwrap();
        let mesh = TriMesh3D::seal(
            vec![
                Vec3::new(-3., 0., -3.),
                Vec3::new(0., 0., 3.),
                Vec3::new(3., 0., -3.),
            ],
            vec![[0, 1, 2]],
        )
        .unwrap();
        let shapes = Shapes3D::seal(vec![hull], vec![mesh]).unwrap();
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
        let mut r = *w.require::<RigidBody3D>(ball);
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

// A build selecting an added hull seals it in place of the tetrahedron above.
// It sits below the shared text, so the step-only build's lines are main's.
#[cfg(any(physics_prism_fixture, physics_point_hull_fixture))]
use added_hull::ConvexHull3D;

#[cfg(any(physics_prism_fixture, physics_point_hull_fixture))]
#[path = "../../hulls/src/hulls.rs"]
mod added_hulls;

#[cfg(any(physics_prism_fixture, physics_point_hull_fixture))]
mod added_hull {
    use super::added_hulls::AddedHulls;
    use super::common::{StepError, Vec3};
    type Hull = exact_game_physics_3d::ConvexHull3D;

    pub struct ConvexHull3D;
    impl ConvexHull3D {
        pub fn seal(_: Vec<Vec3>, _: Vec<Vec<u32>>) -> Result<Hull, StepError> {
            #[cfg(physics_prism_fixture)]
            return Hull::prism(0.35, 0.5);
            #[cfg(physics_point_hull_fixture)]
            return Hull::from_points(vec![
                Vec3::ZERO,
                Vec3::X,
                Vec3::Y,
                Vec3::Z,
                Vec3::splat(0.125),
            ]);
        }
    }
}

#[cfg(physics_added_symbol)]
#[path = "../../core/tests/shared/added_symbol.rs"]
mod added_symbol;

#[cfg(physics_heightfield_fixture)]
use field_fixture::{scene, TriMesh3D};

#[cfg(physics_heightfield_fixture)]
mod field_fixture {
    use super::common::*;
    use exact_game_physics_heightfields::{self as terrain, Heightfield};

    struct FieldGame;
    impl Game for FieldGame {
        type Args = ();
        fn registration() -> Registration {
            terrain::register(Registration::new())
        }
        fn setup(w: &mut World, _: &()) {
            initialize(w, Some(limits()));
        }
        fn tick(w: &mut World, _: &Input, _: &()) {
            step(w).unwrap();
        }
    }

    pub fn scene() -> Sim {
        Sim::new::<FieldGame>((), 0, Identity::default()).unwrap()
    }
    pub struct TriMesh3D;
    impl TriMesh3D {
        pub fn seal(_: Vec<Vec3>, _: Vec<[u32; 3]>) -> Result<super::common::TriMesh3D, StepError> {
            super::common::TriMesh3D::heightfield(
                [2, 1],
                [-3.; 2],
                [3., 6.],
                &[0., 0., 0.5, 0., 0., 0.5],
            )
        }
    }
}
