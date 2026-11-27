mod common;
use common::*;
fn mass_ratio(ratio: f32, g: f32, depth: f32, inverted: bool) {
    let mut sim = scene();
    let bodies = sim.edit(|w| {
        w.insert_resource(Gravity3D {
            acceleration: [0., -g, 0.],
        });
        let (_, b) = stack(w, 1, 10, false);
        set(
            w,
            b[if inverted { 0 } else { 9 }],
            MassProps3D {
                inv_mass: 1. / ratio,
                inv_inertia: [6. / ratio, 6. / ratio, 6. / ratio, 0., 0., 0.],
                ..Default::default()
            },
        );
        b
    });
    sim.step(1200);
    let mut surface = 0.;
    let settled: Vec<_> = bodies
        .iter()
        .map(|&e| sim.world().get::<Transform>(e).unwrap().0)
        .collect();
    for &e in &bodies {
        let pose = sim.world().get::<Transform>(e).unwrap().0;
        let lo = pose.translation.y
            - 0.5
                * (pose.rotation.rotate(Vec3::X).y.abs()
                    + pose.rotation.rotate(Vec3::Y).y.abs()
                    + pose.rotation.rotate(Vec3::Z).y.abs());
        assert!(
            (surface - lo) <= depth && lo - surface < 0.001,
            "mass {ratio} inverted {inverted} surface {surface} bottom {lo}"
        );
        surface = 2. * pose.translation.y - lo;
        assert_eq!(
            sim.world().get::<Velocity3D>(e).unwrap().flags,
            FLAG_ASLEEP,
            "mass {ratio} inverted {inverted}"
        );
    }
    sim.step(600);
    for (&e, pose) in bodies.iter().zip(settled) {
        assert_eq!(sim.world().get::<Transform>(e).unwrap().0, pose);
    }
}
#[test]
fn ordinary_mass_ratios_keep_support() {
    for inverted in [false, true] {
        mass_ratio(1., 3.5, 0.01, inverted);
        mass_ratio(10., 3.5, 0.01, inverted);
    }
}
#[test]
fn heavy_mass_ratio_keeps_support() {
    mass_ratio(100., 9., 0.08, false);
}
#[test]
fn heavy_base_keeps_support() {
    mass_ratio(100., 9., 0.08, true);
}
