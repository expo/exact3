//! Camera rigs at their numeric boundaries: finite directions too long or too short
//! to square, half-lives too long for a power to see, targets near `f32::MAX`, and
//! step blends whose counts an `f32` cannot tell apart.

#[macro_use]
mod common;

use common::script::{Aim, Focus, Wall};
use common::*;
use exact_game_camera::*;
use exact_game_core::math::{Quat, Vec2, Vec3};
use exact_game_core::*;

const SIZE: Size = Size {
    width: 800.0,
    height: 600.0,
};

fn finite(v: Vec3) -> bool {
    v.x.is_finite() && v.y.is_finite() && v.z.is_finite()
}

// ---- Directions a square cannot hold ----

#[test]
fn a_finite_direction_of_any_length_is_looked_along() {
    let unit = look_rotation(Vec3::new(0.0, 0.0, -1.0), Vec3::Y);
    for scale in [1e20f32, f32::MAX, 1e-20, 1e-30, f32::MIN_POSITIVE, 1e-45] {
        let q = look_rotation(Vec3::new(0.0, 0.0, -scale), Vec3::Y);
        assert!(same_quat_bits(q, unit), "length {scale}: {q:?}");
        let q = look_rotation(Vec3::new(0.0, 0.0, -1.0), Vec3::Y * scale);
        assert!(same_quat_bits(q, unit), "up of length {scale}: {q:?}");
    }
    let slant = look_rotation(Vec3::new(1.0, -2.0, -3.0), Vec3::Y);
    let far = look_rotation(Vec3::new(1e30, -2e30, -3e30), Vec3::Y);
    assert!(
        (far.dot(slant).abs() - 1.0).abs() < 1e-6,
        "{far:?} {slant:?}"
    );
}

#[test]
fn a_follow_looking_from_far_away_is_aimed() {
    let (mut sim, hero) = new_stage();
    sim.step(1);
    let near = Follow::new(hero, Lens::perspective(1.0, 0.1))
        .look_from(Vec3::new(0.0, 0.0, 10.0), Vec3::Y);
    let far = Follow::new(hero, Lens::perspective(1.0, 0.1))
        .look_from(Vec3::new(0.0, 0.0, 1e20), Vec3::Y);
    let (mut near, mut far) = (near, far);
    let (a, b) = (
        near.step(&sim.world(), &full_tick(0, SIZE)).camera,
        far.step(&sim.world(), &full_tick(0, SIZE)).camera,
    );
    assert!(
        same_quat_bits(a.pose.rotation, b.pose.rotation),
        "{a:?} {b:?}"
    );
}

/// A rotation whose length a square cannot hold is its direction, not the identity
/// or a refusal.
#[test]
fn a_rotation_of_any_length_is_its_direction() {
    let half = Quat::from_axis_angle(Vec3::X, core::f32::consts::PI);
    let (mut sim, hero) = new_stage();
    sim.step(1);
    for scale in [1e20f32, 1e-25] {
        let q = Quat {
            x: half.x * scale,
            y: half.y * scale,
            z: half.z * scale,
            w: half.w * scale,
        };
        let mut rig = Follow::new(hero, Lens::orthographic(10.0)).rotation(q);
        let cam = rig.step(&sim.world(), &full_tick(0, SIZE)).camera;
        assert!(
            cam.pose.rotation.dot(half).abs() > 1.0 - 1e-6,
            "{scale}: {cam:?}"
        );
        let mut rig = Frame::new::<Focus>(Lens::orthographic(10.0)).rotation(q);
        let cam = rig.step(&sim.world(), &full_tick(0, SIZE)).camera;
        assert!(
            cam.pose.rotation.dot(half).abs() > 1.0 - 1e-6,
            "{scale}: {cam:?}"
        );
    }
}

// ---- Half-lives a power cannot see ----

/// The weight a tick moves at half-life `h`: `1 - 0.5^(1/h)`.
fn weight(h: f64) -> f64 {
    -(-core::f64::consts::LN_2 / h).exp_m1()
}

/// Whether `got` moved `want` of the way, to a thousandth of it.
fn near_weight(got: f32, want: f64) -> bool {
    (f64::from(got) / want - 1.0).abs() < 1e-3
}

#[test]
fn a_follow_with_a_long_half_life_moves_slowly() {
    for h in [1e3f32, 1e5, 1e8, 1e12] {
        let (mut sim, hero) = new_stage();
        sim.step(1);
        let mut rig = Follow::new(hero, Lens::orthographic(20.0)).half_life(h);
        let s0 = rig.step(&sim.world(), &full_tick(0, SIZE));
        assert_eq!(s0.camera.pose.translation.x, 0.0);
        move_hero(&mut sim, hero, Vec3::new(1.0, 0.0, 0.0));
        sim.step(1);
        let s1 = rig.step(&sim.world(), &full_tick(1, SIZE));
        let x = s1.camera.pose.translation.x;
        assert!(
            s1.moving && near_weight(x, weight(h.into())),
            "half-life {h}: x {x}"
        );
    }
}

#[test]
fn an_orbit_with_long_half_lives_turns_and_recovers_slowly() {
    let h = 1e8f32;
    let (mut sim, hero) = new_stage();
    sim.edit(|w| w.resource_mut::<Wall>().fraction = 0.0);
    sim.step(1);
    let mut rig = Orbit::new::<Aim>(hero, Lens::perspective(1.0, 0.1), |a| (a.yaw, a.pitch))
        .distance(10.0)
        .aim_half_life(h)
        .distance_half_lives(h, h)
        .clearance(|w: &Read, _: Vec3, _: Vec3| w.resource::<Wall>().fraction);
    let s0 = rig.step(&sim.world(), &full_tick(0, SIZE)).camera;
    assert_eq!(
        s0.pose.translation,
        Vec3::ZERO,
        "no room: the arm is folded"
    );
    sim.edit(|w| {
        *w.require_mut::<Aim>(hero) = Aim {
            yaw: 1.0,
            pitch: 0.0,
        };
        w.resource_mut::<Wall>().fraction = 1.0;
    });
    sim.step(1);
    let s1 = rig.step(&sim.world(), &full_tick(1, SIZE));
    assert!(s1.moving, "{s1:?}");
    let yaw = 2.0 * s1.camera.pose.rotation.y.atan2(s1.camera.pose.rotation.w);
    assert!(near_weight(yaw, weight(h.into())), "yaw {yaw}");
    let arm = s1.camera.pose.translation.length();
    assert!(near_weight(arm / 10.0, weight(h.into())), "arm {arm}");
}

#[test]
fn a_frame_with_a_long_half_life_moves_slowly() {
    let h = 1e8f32;
    let (mut sim, hero) = new_stage();
    sim.step(1);
    let mut rig = Frame::new::<Focus>(Lens::orthographic(10.0)).half_life(h);
    let s0 = rig.step(&sim.world(), &full_tick(0, SIZE)).camera;
    assert_eq!(s0.pose.translation.x, 0.0);
    move_hero(&mut sim, hero, Vec3::new(1.0, 0.0, 0.0));
    sim.step(1);
    let s1 = rig.step(&sim.world(), &full_tick(1, SIZE));
    let x = s1.camera.pose.translation.x;
    assert!(s1.moving && near_weight(x, weight(h.into())), "x {x}");
}

/// Below the long half-lives the weight is the one every pinned digest was made
/// with, to the bit: a camera at half-life 4 moves `1 - powf(0.5, 1/4)`.
#[test]
fn a_short_half_life_moves_by_its_pinned_weight() {
    for h in [0.5f32, 4.0, 5.5, 16.0, 63.0] {
        let (mut sim, hero) = new_stage();
        sim.step(1);
        let mut rig = Follow::new(hero, Lens::orthographic(20.0)).half_life(h);
        rig.step(&sim.world(), &full_tick(0, SIZE));
        move_hero(&mut sim, hero, Vec3::new(1.0, 0.0, 0.0));
        sim.step(1);
        let x = rig
            .step(&sim.world(), &full_tick(1, SIZE))
            .camera
            .pose
            .translation
            .x;
        let pinned = 1.0 - exact_game_core::math::powf(0.5, 1.0 / h);
        assert_eq!(x.to_bits(), pinned.to_bits(), "half-life {h}");
    }
}

// ---- Targets near the largest finite number ----

/// A frame of the stage's one target, its hero, at `at`.
fn framed(lens: Lens, at: Vec3) -> Camera {
    let (mut sim, hero) = new_stage();
    move_hero(&mut sim, hero, at);
    sim.step(1);
    let mut rig = Frame::new::<Focus>(lens);
    rig.step(&sim.world(), &full_tick(0, SIZE)).camera
}

#[test]
fn framing_one_far_target_centres_on_it() {
    for at in [
        Vec3::new(2e38, 0.0, 0.0),
        Vec3::new(-3e38, 3e38, 0.0),
        Vec3::new(0.0, 0.0, -3e38),
    ] {
        let cam = framed(Lens::orthographic(1.0), at);
        assert!(finite(cam.pose.translation), "{at:?}: {cam:?}");
        assert!(same_vec3_bits(cam.pose.translation, at), "{at:?}: {cam:?}");
    }
    let at = Vec3::new(2e38, 0.0, 0.0);
    let cam = framed(Lens::perspective(1.0, 0.1), at);
    let t = cam.pose.translation;
    assert!(finite(t) && t.x == at.x && t.y == 0.0, "{cam:?}");
    // Its depth's middle (`b_mid`) is the far point's own.
    let at = Vec3::new(0.0, 0.0, -3e38);
    let t = framed(Lens::perspective(1.0, 0.1), at).pose.translation;
    assert!(
        finite(t) && t.x == 0.0 && t.y == 0.0 && t.z == at.z,
        "{t:?}"
    );
}

#[test]
fn a_follow_held_in_far_bounds_is_centred_in_them() {
    let (mut sim, hero) = new_stage();
    let at = Vec3::new(3e38, -3e38, 0.0);
    move_hero(&mut sim, hero, at);
    sim.step(1);
    let corner = Vec2::new(at.x, at.y);
    let mut rig = Follow::new(hero, Lens::orthographic(10.0)).bounds(Bounds::new(corner, corner));
    let t = rig
        .step(&sim.world(), &full_tick(0, SIZE))
        .camera
        .pose
        .translation;
    assert!(t.x == at.x && t.y == at.y && t.z.is_finite(), "{t:?}");
}

// ---- Step blends whose counts round together ----

/// Reached by a development hook beside the end, not by stepping 2^24 times.
#[cfg(debug_assertions)]
mod long_blends {
    use super::*;
    use exact_game_core::math::Pose;
    use std::sync::Arc as Rc;

    fn probe(x: f32) -> ProbeRig {
        let pose = Pose {
            translation: Vec3::new(x, 0.0, 0.0),
            ..Pose::IDENTITY
        };
        let camera = Camera::new(pose, Lens::orthographic(10.0));
        ProbeRig::new(camera, Rc::new(Shared::new(0)), Rc::new(Shared::new(false)))
    }

    /// 2^24 + 1 ticks: its last tick but one, 2^24, rounds to it as an `f32`.
    const LONG: u32 = (1 << 24) + 1;

    /// A blend's last three ticks from its count set beside them: the two before its
    /// end hold the first rig, and its end is the second.
    fn ends_on_its_last_tick(mut step: impl FnMut() -> Shot) {
        for n in [LONG - 2, LONG - 1] {
            let shot = step();
            let x = shot.camera.pose.translation.x;
            assert!(x == 0.0 && shot.moving, "tick {n}: {shot:?}");
        }
        assert_eq!(step().camera.pose.translation.x, 1.0);
    }

    #[test]
    fn a_long_step_blend_holds_its_first_rig_until_its_last_tick() {
        let (sim, _) = new_stage();
        let world = sim.world();
        let mut blend = Blend::between(probe(0.0), probe(1.0), LONG, Curve::Step);
        let tick = full_tick(0, SIZE);
        let first = blend.step(&world, &tick);
        assert!(first.camera.pose.translation.x == 0.0 && first.moving);
        blend.elapse_to(LONG - 3);
        ends_on_its_last_tick(|| blend.step(&world, &tick));
        assert!(!blend.is_blending());
    }

    #[test]
    fn a_director_with_a_long_step_blend_holds_its_first_rig_until_its_last_tick() {
        let (mut sim, _) = new_stage();
        let rigs: Vec<Box<dyn Rig>> = vec![Box::new(probe(0.0)), Box::new(probe(1.0))];
        let choose = |w: &Read| w.resource::<Wall>().fraction as usize;
        let mut director = Director::new(rigs, choose).blend(LONG, Curve::Step);
        let tick = full_tick(0, SIZE);
        sim.edit(|w| w.resource_mut::<Wall>().fraction = 0.0);
        director.step(&sim.world(), &tick);
        sim.edit(|w| w.resource_mut::<Wall>().fraction = 1.0);
        let held = sim.world();
        let first = director.step(&held, &tick);
        assert!(first.camera.pose.translation.x == 0.0 && director.is_blending());
        director.elapse_to(LONG - 3);
        ends_on_its_last_tick(|| director.step(&held, &tick));
        assert!(!director.is_blending());
    }
}

/// Two of the smallest subnormals have the middle `0.5 * (a + b)` gives, not the
/// zero their halves round to.
#[test]
fn framing_one_subnormal_target_centres_on_it() {
    let tiny = f32::from_bits(1);
    let at = Vec3::new(tiny, -tiny, 0.0);
    let cam = framed(Lens::orthographic(1.0), at);
    assert!(same_vec3_bits(cam.pose.translation, at), "{cam:?}");
}

/// A perspective frame of a point whose fit overflows a float is refused, by name,
/// before a nonfinite camera leaves the rig.
#[test]
fn a_perspective_frame_too_far_out_for_a_float_is_refused() {
    let at = Vec3::new(-3e38, 3e38, -1e38);
    let refused = std::panic::catch_unwind(|| framed(Lens::perspective(1.0, 0.1), at));
    let why = refused.expect_err("a nonfinite frame is refused");
    let why = why.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        why.contains("the camera framing these points") && why.contains("must be finite"),
        "{why}"
    );
}

fn target_frames(rotation: Quat, child: bool, raw: bool) -> ([u32; 3], u32, u64) {
    use std::sync::{Arc, Mutex};
    let (mut sim, e) = new_stage();
    #[cfg(debug_assertions)]
    if raw {
        sim.inject_hier(HierFault::CopyAsGiven);
    }
    let _ = raw;
    sim.edit(|w| {
        let p = w.spawn(Transform(exact_game_core::math::Pose::IDENTITY));
        if child {
            w.set_parent(e, Some(p)).unwrap();
        }
        let mut t = w.require_mut::<Transform>(e);
        t.0.translation.x = -0.0;
        t.0.rotation = rotation;
    });
    let offset = Vec3::splat(-0.0);
    let at = full_tick(0, SIZE);
    let lens = Lens::orthographic(10.0);
    let follow = Follow::new(e, lens).offset(offset).step(&sim.world(), &at);
    let pivot = Arc::new(Mutex::new(None));
    let kept = pivot.clone();
    let orbit = Orbit::new::<Aim>(e, lens, |a| (a.yaw, a.pitch))
        .pivot_offset(offset)
        .clearance(move |_: &Read, p: Vec3, _: Vec3| {
            *kept.lock().unwrap() = Some(p.x.to_bits());
            1.0
        })
        .step(&sim.world(), &at);
    let frame = Frame::new::<Focus>(lens).step(&sim.world(), &at);
    let x = [follow, orbit, frame].map(|s| s.camera.pose.translation.x.to_bits());
    let pivot = pivot.lock().unwrap().unwrap();
    sim.edit(|w| w.set_parent(e, None).unwrap());
    (x, pivot, sim.hash())
}

#[test]
fn camera_targets_use_the_admitted_world_position() {
    for q in [
        Quat::default(),
        Quat {
            z: 1.0,
            w: 1.75,
            ..Quat::default()
        },
        Quat::IDENTITY,
    ] {
        assert_eq!(
            target_frames(q, false, false),
            target_frames(q, true, false)
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_raw_camera_targets_keep_the_negative_zero() {
    let raw = target_frames(Quat::IDENTITY, false, true);
    let expected = target_frames(Quat::IDENTITY, true, false);
    // The follow camera adds its offset when constructing the shot. The orbit
    // callback receives the retained pivot before the camera projects it.
    assert_ne!(raw.1, expected.1);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_raw_follow_keeps_a_finite_axis_of_a_nonfinite_target() {
    let x = |raw| {
        let (mut sim, e) = new_stage();
        if raw {
            sim.inject_hier(HierFault::CopyAsGiven);
        }
        move_hero(&mut sim, e, Vec3::new(2.0, f32::INFINITY, 0.0));
        Follow::new(e, Lens::orthographic(10.0))
            .step(&sim.world(), &full_tick(0, SIZE))
            .camera
            .pose
            .translation
            .x
    };
    assert!(x(false).is_nan());
    assert_eq!(x(true), 2.0);
}
