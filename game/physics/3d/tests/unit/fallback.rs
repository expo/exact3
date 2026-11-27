#[path = "../common/mod.rs"]
pub(crate) mod common;
use common::*;
#[test]
fn refusal_invalidates_partial_refresh_before_retry() {
    let mut sim = scene();
    let body = sim.edit(|w| body(w, 0., 0., 2, circle(0.5)));
    sim.hold_confirmation();
    sim.step(1);
    let checkpoint = sim.checkpoint();
    let save = sim.save();
    sim.edit(|w| {
        w.insert(
            body,
            Material {
                friction: f32::NAN,
                restitution: 0.,
            },
        );
        assert_eq!(step(w).unwrap_err(), StepError::Invalid("nonfinite scalar"));
        assert!(w.capability::<Physics3D>().state.0.since.is_none());
        w.insert(
            body,
            Material {
                friction: 0.5,
                restitution: 0.,
            },
        );
    });
    let mut clean = Sim::load::<Scene>(&save).unwrap();
    sim.step(1);
    clean.step(1);
    assert_eq!(sim.save(), clean.save());
    sim.restore(&checkpoint).unwrap();
    sim.step(1);
    assert_eq!(sim.save(), clean.save());
}

#[test]
fn sleeping_bound_has_no_swept_padding() {
    let mut sim = scene();
    let body = sim.edit(|w| {
        no_gravity(w);
        let body = body(w, 0., 0., 2, circle(0.5));
        velocity(w, body, 0.5, 0.);
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.linear_sleep_speed = 1.;
        c.quiet_ticks = 1;
        body
    });
    sim.step(1);
    sim.edit(|w| {
        let d = &w.capability::<Physics3D>().state.0;
        let p = d.get(body.index).unwrap();
        assert_eq!(p.body.saved.flags, FLAG_ASLEEP);
        assert_eq!(p.bound, p.placed.bounds(d.settings.unwrap().0.slop));
    });
}

#[test]
fn seeded_gjk_cap_accepts_tick_and_counts_fallback() {
    let mut sim = scene();
    let sphere = sim.edit(|w| {
        let hull = ConvexHull3D::seal(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z],
            vec![vec![0, 2, 1], vec![0, 1, 3], vec![0, 3, 2], vec![1, 2, 3]],
        )
        .unwrap();
        w.insert_resource(Shapes3D::seal(vec![hull], vec![]).unwrap());
        let e = body(w, 0., 0., 0, circle(1.));
        w.insert(
            e,
            ShapeRef {
                table_kind: 1,
                ordinal: 0,
            },
        );
        let sphere = body(w, -0.05, 0.2, 2, circle(0.1));
        w.capability_mut::<Physics3D>()
            .state
            .2
            .geometry
            .iteration_limit = Some(0);
        sphere
    });
    sim.step(1);
    assert!(
        sim.world()
            .resource::<SolverDiagnostics>()
            .degraded_narrowphase
            > 0
    );
    let pose = *sim.world().get::<Transform>(sphere).unwrap();
    sim.step(1);
    assert_ne!(pose, *sim.world().get::<Transform>(sphere).unwrap());
}
