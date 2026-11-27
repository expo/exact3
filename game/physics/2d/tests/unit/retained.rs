use super::*;
#[path = "../common/mod.rs"]
mod common;

#[test]
fn refusal_invalidates_partial_refresh_before_retry() {
    let mut sim = common::scene();
    let body = sim.edit(|w| common::body(w, 0., 0., 2, common::circle(0.5)));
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
        assert!(w.capability::<Physics2D>().state.0.since.is_none());
        w.insert(
            body,
            Material {
                friction: 0.5,
                restitution: 0.,
            },
        );
    });
    let mut clean = common::Sim::load::<common::Scene>(&save).unwrap();
    sim.step(1);
    clean.step(1);
    assert_eq!(sim.save(), clean.save());
    sim.restore(&checkpoint).unwrap();
    sim.edit(|w| {
        let b = &w.capability::<Physics2D>().state.1;
        assert_eq!(b.epoch, 0);
        assert!(b.awake.iter().chain(&b.visiting).all(|&stamp| stamp == 0));
    });
    sim.step(1);
    assert_eq!(sim.save(), clean.save());
}

#[test]
fn sleeping_bound_has_no_swept_padding() {
    let mut sim = common::scene();
    let body = sim.edit(|w| {
        common::no_gravity(w);
        let body = common::body(w, 0., 0., 2, common::circle(0.5));
        common::velocity(w, body, 0.5, 0.);
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.linear_sleep_speed = 1.;
        c.quiet_ticks = 1;
        body
    });
    sim.step(1);
    sim.edit(|w| {
        let d = &w.capability::<Physics2D>().state.0;
        let p = d.get(body.index).unwrap();
        assert_eq!(p.body.saved.flags, FLAG_ASLEEP);
        assert_eq!(p.bound, p.placed.bounds(d.settings.unwrap().0.slop));
    });
}

#[test]
fn paged_state_ignores_poisoned_scratch_on_epoch_wrap() {
    let mut sim = common::scene();
    sim.edit(|w| common::stack(w, 2, 10, false));
    sim.step(9);
    let mut clean = common::Sim::load::<common::Scene>(&sim.save()).unwrap();
    sim.edit(|w| {
        let (_, b, s) = &mut w.capability_mut::<Physics2D>().state;
        b.epoch = u32::MAX;
        b.awake.fill(1);
        b.visiting.fill(1);
        b.slot.fill(usize::MAX);
        b.frontier.push(u32::MAX);
        b.newly.push(u32::MAX);
        b.required.push(u32::MAX);
        b.extra.push(Pair::default());
        b.incident.push(Pair::default());
        b.tested.push(Pair::default());
        s.rows.push(Row {
            ids: [usize::MAX; 2],
            ..Default::default()
        });
        s.bodies.push(Body::default());
        s.previous.push(ManifoldKey::default());
        s.inserted = u64::MAX;
        s.ccd.discovered.push(Pair::default());
        s.ccd.clamped = u64::MAX;
    });
    for _ in 0..12 {
        sim.step(1);
        clean.step(1);
        assert_eq!(sim.save(), clean.save());
    }
}
