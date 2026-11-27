//! Exercises sealed terrain, convex geometry and bilateral sweep through an exported tick.
#[path = "../tests/common/mod.rs"]
mod common;
use common::*;

#[no_mangle]
pub extern "C" fn run(ticks: u32) -> u64 {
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
