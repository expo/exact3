//! Brute-force binary64 slab, finite-cylinder and hemisphere intersections.
mod support;
use exact_game_arena_shooter::{arena, weapons, Fighter, Mode};
use exact_game_core::{math::Vec3, Entity, Transform, World};
use exact_game_physics_3d::{MotionKind, RigidBody3D};
use support::*;

type V = [f64; 3];
fn wide(v: Vec3) -> V {
    [v.x, v.y, v.z].map(f64::from)
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: V, b: V) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn slab(p: V, d: V, b: &arena::Block) -> Option<f64> {
    let (s, c) = f64::from(b.tilt).sin_cos();
    let local = |[x, y, z]: V| [x, y * c + z * s, z * c - y * s];
    let p = local(sub(p, wide(b.centre)));
    let d = local(d);
    let half = wide(b.size).map(|x| x / 2.);
    let (mut enter, mut exit) = (0f64, f64::INFINITY);
    for i in 0..3 {
        if d[i] == 0. {
            if p[i].abs() > half[i] {
                return None;
            }
            continue;
        }
        let a = (-half[i] - p[i]) / d[i];
        let b = (half[i] - p[i]) / d[i];
        enter = enter.max(a.min(b));
        exit = exit.min(a.max(b));
    }
    (enter <= exit).then_some(enter)
}
fn roots(a: f64, b: f64, c: f64) -> impl Iterator<Item = f64> {
    let disc = b * b - a * c;
    let valid = a > 0. && disc >= 0.;
    let root = disc.sqrt();
    [(-b - root) / a, (-b + root) / a]
        .into_iter()
        .filter(move |&v| valid && v >= 0.)
}
fn capsule(p: V, d: V, centre: V) -> Option<f64> {
    let p = sub(p, centre);
    let r = f64::from(0.35f32);
    let h = f64::from(0.55f32);
    let nearest = [p[0], p[1] - p[1].clamp(-h, h), p[2]];
    if dot(nearest, nearest) <= r * r {
        return Some(0.);
    }
    let mut best = roots(
        d[0] * d[0] + d[2] * d[2],
        p[0] * d[0] + p[2] * d[2],
        p[0] * p[0] + p[2] * p[2] - r * r,
    )
    .filter(|&t| (p[1] + d[1] * t).abs() <= h)
    .reduce(f64::min);
    for end in [-h, h] {
        let m = [p[0], p[1] - end, p[2]];
        for t in roots(dot(d, d), dot(d, m), dot(m, m) - r * r) {
            if (p[1] + t * d[1] - end) * end >= 0. {
                best = Some(best.map_or(t, |v| v.min(t)));
            }
        }
    }
    best
}
fn reference(w: &World, p: Vec3, d: Vec3, range: f32) -> Option<(Entity, f64, bool)> {
    let p = wide(p);
    let d = wide(d);
    let len = dot(d, d).sqrt();
    let d = d.map(|v| v / len);
    let mut hits = Vec::new();
    let blocks: Vec<_> = w
        .query::<&RigidBody3D>()
        .iter()
        .filter(|(_, b)| b.motion_kind == MotionKind::STATIC)
        .map(|(e, _)| e)
        .collect();
    assert_eq!(blocks.len(), arena::BLOCKS.len());
    for (&id, b) in blocks.iter().zip(arena::BLOCKS) {
        if let Some(t) = slab(p, d, b) {
            hits.push((id, t, false));
        }
    }
    for (e, (f, pose)) in w.query::<(&Fighter, &Transform)>().iter() {
        if f.slot == 1 {
            continue;
        }
        let c = wide(pose.0.translation);
        if let Some(t) = capsule(p, d, c) {
            hits.push((e, t, p[1] + t * d[1] >= c[1] + 0.5));
        }
    }
    hits.into_iter()
        .filter(|h| h.1 <= f64::from(range))
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
}
#[derive(Clone, Copy)]
enum Seed {
    None,
    Shift,
    LowHead,
    OldPose,
}
fn compare(w: &World, p: Vec3, d: Vec3, range: f32, seed: Seed) -> Option<(Entity, bool)> {
    let expected = reference(w, p, d, range);
    let start = if matches!(seed, Seed::Shift) {
        p + Vec3::X * 0.08
    } else {
        p
    };
    let actual = weapons::hitscan(w, start, d, range, 1);
    assert_eq!(
        actual.map(|h| h.body),
        expected.map(|h| h.0),
        "first body at {p:?} along {d:?}"
    );
    if let (Some(h), Some((e, t, head))) = (actual, expected) {
        assert!(
            (f64::from(h.distance) - t).abs() < 0.0002,
            "ray distance at {p:?}: {} vs {t}",
            h.distance
        );
        let classification = if matches!(seed, Seed::LowHead) && w.has::<Fighter>(e) {
            h.point.y > w.require::<Transform>(e).0.translation.y + 0.4
        } else {
            h.head
        };
        assert_eq!(classification, head, "head line");
        return Some((e, head));
    }
    None
}
#[test]
fn box_faces_interiors_edges_and_corners() {
    let mut sim = game(Mode::Range);
    sim.step(1);
    sim.edit(|w| {
        for b in arena::BLOCKS {
            let rotate = |p: Vec3| {
                let (s, c) = exact_game_core::math::sin_cos(b.tilt);
                Vec3::new(p.x, c * p.y - s * p.z, s * p.y + c * p.z)
            };
            let axes = [Vec3::X, Vec3::Y, Vec3::Z];
            for axis in 0..3 {
                for sign in [-1., 1.] {
                    let next = (axis + 1) % 3;
                    let last = (axis + 2) % 3;
                    let outward = rotate(axes[axis] * sign);
                    for (u, v) in [(0.23, -0.46), (-0.71, 0.18), (1., 0.25), (1., 1.)] {
                        let face = axes[axis] * sign + axes[next] * u + axes[last] * v;
                        let on = b.centre + rotate(face * b.size * 0.5);
                        // Rounding the ramp's rotation can put an exact edge on either side.
                        if u < 1. || b.tilt == 0. {
                            compare(w, on + outward * 0.4, -outward, 8., Seed::None);
                        }
                        if u < 1. {
                            let oblique = outward + rotate(axes[next] * 0.4 + axes[last] * 0.2);
                            compare(w, on + oblique * 0.4, -oblique, 8., Seed::None);
                        }
                    }
                }
            }
        }
    });
}
#[test]
fn nearer_capsule_answers_from_either_end_of_the_line() {
    let mut sim = game(Mode::Range);
    let pair = sim.edit(|w| {
        [(2, 8.), (3, 12.)].map(|(slot, z)| {
            let e = w
                .query::<&Fighter>()
                .iter()
                .find(|(_, f)| f.slot == slot)
                .unwrap()
                .0;
            w.require_mut::<Transform>(e).0.translation = Vec3::new(-19., 1., z);
            w.teleport(e);
            e
        })
    });
    sim.step(1);
    sim.edit(|w| {
        for (z, direction, near) in [(4., Vec3::Z, pair[0]), (16., -Vec3::Z, pair[1])] {
            let p = Vec3::new(-19., 1., z);
            assert_eq!(
                compare(w, p, direction, 12., Seed::None),
                Some((near, false))
            );
        }
    });
}
fn rim(seed: Seed) {
    let mut sim = game(Mode::Range);
    let e = sim.edit(|w| {
        let e = w
            .query::<&Fighter>()
            .iter()
            .find(|(_, f)| f.slot == 3)
            .unwrap()
            .0;
        // Keep the centre and head line in the same binary32 exponent bin.
        w.require_mut::<Transform>(e).0.translation.y = 3.;
        w.teleport(e);
        e
    });
    sim.step(1);
    sim.edit(|w| {
        let c = w.require::<Transform>(e).0.translation;
        for (x, y, result) in [
            (0.349, 0., Some(false)),
            (0., 0.5, Some(true)),
            (0.35, 0., Some(false)),
            (0.351, 0., None),
            (0., 0.495, Some(false)),
            (0., 0.505, Some(true)),
            (0., 0.82, Some(true)),
        ] {
            let p = c + Vec3::new(x, y, 3.);
            assert_eq!(compare(w, p, -Vec3::Z, 4., seed), result.map(|v| (e, v)));
        }
    });
}
#[test]
fn grazing_capsule_miss_and_head_line() {
    rim(Seed::None);
}
#[test]
fn standing_head_line_rounds_down_to_a_body_hit() {
    let mut sim = game(Mode::Range);
    sim.step(4);
    sim.edit(|w| {
        let mut fighters = w.query::<(&Fighter, &Transform)>();
        let (e, (_, pose)) = fighters.iter().find(|(_, (f, _))| f.slot == 3).unwrap();
        let c = pose.0.translation;
        // The level ray is just below the exact half-metre line at this height.
        let p = c + Vec3::new(0., 0.5, 3.);
        assert!(p.y - c.y < 0.5);
        assert_eq!(compare(w, p, -Vec3::Z, 4., Seed::None), Some((e, false)));
    });
}
#[test]
#[should_panic(expected = "first body")]
fn seeded_ray_shift_loses_grazing_hit() {
    rim(Seed::Shift);
}
#[test]
#[should_panic(expected = "head line")]
fn seeded_lowered_head_line_calls_a_body_hit_a_headshot() {
    rim(Seed::LowHead);
}
fn strafe(seed: Seed) {
    let mut sim = game(Mode::Range);
    let mut heads = 0;
    let victim = sim
        .world()
        .query::<&Fighter>()
        .iter()
        .find(|(_, f)| f.slot == 3)
        .unwrap()
        .0;
    // Cast from ahead of the shooter to the victim so only its leaf is in range.
    let eye = Vec3::new(0., 1.62, 17.);
    for i in 0..240 {
        let x = 2. * exact_game_core::math::sin(i as f32 * 0.1);
        sim.edit(|w| {
            let current = Vec3::new(x, 0.92, 13.);
            w.require_mut::<Transform>(victim).0.translation = current;
            w.teleport(victim);
        });
        sim.step(1);
        sim.edit(|w| {
            let current = w.require::<Transform>(victim).0.translation;
            let dir = current + Vec3::Y * if i % 2 == 0 { 0.7 } else { 0. } - eye;
            let range = dir.length();
            let expected = reference(w, eye, dir, range).unwrap();
            if matches!(seed, Seed::OldPose) {
                w.require_mut::<Transform>(victim).0.translation.x -= 1.;
            }
            let hit = weapons::hitscan(w, eye, dir, range, 1);
            assert_eq!(hit.map(|h| h.body), Some(expected.0), "current strafe pose");
            let hit = hit.unwrap();
            assert_eq!(hit.body, victim);
            assert!((f64::from(hit.distance) - expected.1).abs() < 0.0002);
            assert_eq!(hit.head, expected.2);
            heads += usize::from(hit.head);
        });
    }
    assert_eq!(heads, 120);
}
#[test]
fn ray_tracks_all_240_strafe_positions() {
    strafe(Seed::None);
}
#[test]
#[should_panic(expected = "current strafe pose")]
fn seeded_old_capsule_pose_loses_the_tracking_ray() {
    strafe(Seed::OldPose);
}
