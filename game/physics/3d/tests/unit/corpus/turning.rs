//! Generated turning pairs in space: touching and near-touching pairs of a
//! box, a thin box, a capsule and a sphere turning about a distant centre,
//! spinning about Z or a tilted axis from a twentieth of a turn to four turns
//! a substep, lever arms from none to long, in both senses. The time the sweep
//! certifies is sampled densely against the authored geometry: no sample may
//! overlap. A pair whose motion first separates it must be certified some turn.
use super::witness::{solid_separation, Part};
use super::*;

const SAMPLES: usize = 8_192;
/// Overlap tolerated at a sample beyond the starting gap.
const TOLERANCE: f32 = 1e-4;

#[derive(Clone, Copy, Debug)]
enum Shaped {
    Box,
    Thin,
    Capsule,
    Sphere,
}
const SHAPED: [Shaped; 4] = [Shaped::Box, Shaped::Thin, Shaped::Capsule, Shaped::Sphere];

impl Shaped {
    fn shape(self) -> Shape {
        match self {
            Shaped::Box => Shape::Box {
                half: Vec3::new(0.4, 0.15, 0.2),
            },
            Shaped::Thin => Shape::Box {
                half: Vec3::new(0.5, 0.02, 0.3),
            },
            Shaped::Capsule => Shape::Capsule {
                radius: 0.1,
                half_height: 0.3,
            },
            Shaped::Sphere => Shape::Sphere { radius: 0.125 },
        }
    }
    fn part(self) -> Part {
        match self {
            Shaped::Box => Part::cuboid(Vec3::new(0.4, 0.15, 0.2), Pose::IDENTITY),
            Shaped::Thin => Part::cuboid(Vec3::new(0.5, 0.02, 0.3), Pose::IDENTITY),
            Shaped::Capsule => Part::rounded(vec![Vec3::Y * -0.3, Vec3::Y * 0.3], 0.1),
            Shaped::Sphere => Part::rounded(vec![Vec3::ZERO], 0.125),
        }
    }
}

fn spawn(w: &mut World, s: Shaped, lever: Vec3, turn: f32) -> Entity {
    let e = body(w, 0., 0., MotionKind::DYNAMIC, s.shape());
    let mut pose = w.require::<Transform>(e).0;
    pose.rotation = rotation_about_axis(Vec3::new(0.6, 0.0, 0.8), turn);
    w.insert(e, Transform(pose));
    set(
        w,
        e,
        MassProps3D {
            local_centre: [lever.x, lever.y, lever.z],
            inv_mass: 1.,
            inv_inertia: [2., 2., 2., 0., 0., 0.],
        },
    );
    e
}

fn place(w: &mut World, e: Entity, at: Vec3) {
    let mut pose = w.require::<Transform>(e).0;
    pose.translation = at;
    w.insert(e, Transform(pose));
}

#[derive(Clone, Copy, Debug)]
struct Case {
    turning: Shaped,
    other: Shaped,
    lever: f32,
    turns: f32,
    tilted: bool,
    gap: f32,
    direction: f32,
    both: bool,
}

struct Outcome {
    compared: bool,
    overlap: Option<(f32, f32)>,
    separating: bool,
    certified: f32,
}

fn run(case: Case) -> Outcome {
    let h = 1. / 240.;
    let mut sim = scene();
    let refused = Outcome {
        compared: false,
        overlap: None,
        separating: false,
        certified: 0.,
    };
    sim.edit(|w| {
        no_gravity(w);
        let lever = Vec3::new(-case.lever, 0.25 * case.lever, 0.);
        let a = spawn(w, case.turning, lever, 0.3);
        let other = if (case.direction as u32).is_multiple_of(3) {
            lever
        } else {
            Vec3::ZERO
        };
        let b = spawn(w, case.other, other, 1.1);
        let pose = |e: Entity, w: &World| w.require::<Transform>(e).0;
        let parts = |e: Entity, s: Shaped, w: &World| vec![s.part().placed(pose(e, w))];
        let u = Vec3::new(case.direction.cos(), case.direction.sin(), 0.);
        let (mut near, mut far) = (0f32, 6f32);
        for _ in 0..60 {
            let mid = 0.5 * (near + far);
            place(w, b, u * mid);
            let gap =
                solid_separation(&parts(a, case.turning, w), &parts(b, case.other, w), false).0;
            if gap < case.gap {
                near = mid;
            } else {
                far = mid;
            }
        }
        place(w, b, u * far);
        let start = [pose(a, w), pose(b, w)];
        let gap0 = solid_separation(&parts(a, case.turning, w), &parts(b, case.other, w), false).0;
        let key = w.capability::<Physics3D>().key;
        let mut d = Derived::default();
        if d.refresh(w, &key, &mut Vec::new(), false).is_err() {
            return refused;
        }
        let (Some(pa), Some(pb)) = (d.get(a.index), d.get(b.index)) else {
            return refused;
        };
        let omega = case.turns * std::f32::consts::TAU / h;
        let axis = match case.tilted {
            true => Vec3::new(0.3, 0.4, 0.866).normalize_or_zero(),
            false => Vec3::Z,
        };
        let mut bodies = [pa.body, pb.body];
        bodies[0].spin = axis * omega;
        if case.both {
            bodies[1].spin = Vec3::Z * (-0.5 * omega);
        }
        let (certified, impact) = match crate::ccd::certify(&d, bodies, (a, b), h) {
            Ok(t) => t.unwrap_or((h, false)),
            Err(_) => return refused,
        };
        let at = |s: f32| {
            let mut poses = start;
            for (i, body) in bodies.iter().enumerate() {
                let mut moved = *body;
                moved.drift(s).unwrap();
                poses[i].rotation = moved.pose.rotation;
                poses[i].translation = moved.pose.translation;
            }
            solid_separation(
                &[case.turning.part().placed(poses[0])],
                &[case.other.part().placed(poses[1])],
                false,
            )
            .0
        };
        let floor = gap0.min(0.) - TOLERANCE;
        let overlap = (0..=SAMPLES)
            .map(|k| certified * k as f32 / SAMPLES as f32)
            .map(|s| (s, at(s)))
            .find(|&(_, g)| g < floor);
        let separating = !impact
            && (1..=64).all(|k| at(h * k as f32 / 1024.) >= gap0)
            && at(h / 16.) >= gap0 + 1e-3;
        Outcome {
            compared: true,
            overlap,
            separating,
            certified,
        }
    })
}

fn cases() -> Vec<Case> {
    let mut all = Vec::new();
    let mut k = 0u32;
    for turning in SHAPED {
        for other in SHAPED {
            for lever in [0., 0.3, 1., 2.] {
                for turns in [0.05, 0.3, 1. + 0.1 / std::f32::consts::TAU, 2.5, 4.] {
                    for sense in [1., -1.] {
                        for gap in [0., 0.01] {
                            k += 1;
                            all.push(Case {
                                turning,
                                other,
                                lever,
                                turns: turns * sense,
                                tilted: k.is_multiple_of(2),
                                gap,
                                direction: (k % 7) as f32 * 0.9 + (k % 3) as f32,
                                both: k.is_multiple_of(5),
                            });
                        }
                    }
                }
            }
        }
    }
    all
}

#[test]
#[ignore = "the generated turning check runs hourly"]
fn no_certified_time_overlaps_and_separating_pairs_turn() {
    let cases = cases();
    let (mut found, mut held) = (Vec::new(), Vec::new());
    let (mut compared, mut separating) = (0, 0);
    for &case in &cases {
        let o = run(case);
        if !o.compared {
            continue;
        }
        compared += 1;
        if let Some((s, g)) = o.overlap {
            found.push(format!(
                "{case:?}: overlap {g} at {s} inside certified {}",
                o.certified
            ));
        }
        if o.separating {
            separating += 1;
            if o.certified == 0. {
                held.push(format!("{case:?}: separating pair certified no turn"));
            }
        }
    }
    for f in found.iter().chain(&held) {
        println!("{f}");
    }
    println!(
        "{} cases, {compared} compared, {separating} separating, {} overlap, {} held",
        cases.len(),
        found.len(),
        held.len()
    );
    assert!(held.is_empty(), "{} separating pairs were held", held.len());
    assert!(
        compared * 10 >= cases.len() * 9,
        "only {compared} cases were compared"
    );
    assert!(separating >= 200, "only {separating} separating cases");
    assert!(found.is_empty(), "{} cases fail", found.len());
}

fn full_turn() -> Outcome {
    let h = 1. / 240.;
    let mut sim = scene();
    sim.edit(|w| {
        no_gravity(w);
        let a = spawn(w, Shaped::Sphere, Vec3::new(-1., 0., 0.), 0.);
        let b = spawn(w, Shaped::Sphere, Vec3::new(-1., 0.25, 0.), 0.);
        for e in [a, b] {
            let mut pose = w.require::<Transform>(e).0;
            pose.rotation = Quat::IDENTITY;
            w.insert(e, Transform(pose));
        }
        place(w, b, Vec3::new(0., -0.25, 0.));
        let key = w.capability::<Physics3D>().key;
        let mut d = Derived::default();
        d.refresh(w, &key, &mut Vec::new(), false).unwrap();
        let mut bodies = [d.get(a.index).unwrap().body, d.get(b.index).unwrap().body];
        bodies[0].spin = Vec3::Z * ((std::f32::consts::TAU + 0.1) / h);
        let certified = crate::ccd::certify(&d, bodies, (a, b), h);
        let certified = certified.unwrap().map_or(h, |c| c.0);
        let rest = bodies[1].pose;
        let overlap = (0..=SAMPLES)
            .map(|k| certified * k as f32 / SAMPLES as f32)
            .map(|s| {
                let mut moved = bodies[0];
                moved.drift(s).unwrap();
                let pa = Shaped::Sphere.part().placed(moved.pose);
                let pb = Shaped::Sphere.part().placed(rest);
                (s, solid_separation(&[pa], &[pb], false).0)
            })
            .find(|&(_, g)| g < -TOLERANCE);
        Outcome {
            compared: true,
            overlap,
            separating: false,
            certified,
        }
    })
}

/// The reading's case: two spheres of radius one eighth on coincident pivots,
/// offset (1, 0, 0) and (1, -1/4, 0), the first turning 2π + 0.1 in a substep.
#[test]
#[ignore = "the generated turning check runs hourly"]
fn a_full_turn_does_not_pass_through_a_stationary_core() {
    let o = full_turn();
    assert!(
        o.overlap.is_none(),
        "overlap {:?} inside {}",
        o.overlap,
        o.certified
    );
}

#[test]
fn separated_fast_rotors_keep_their_whole_flight() {
    let h = 1. / 240.;
    let mut sim = scene();
    sim.edit(|w| {
        no_gravity(w);
        let a = spawn(w, Shaped::Box, Vec3::ZERO, 0.);
        let b = spawn(w, Shaped::Thin, Vec3::new(0.2, 0., 0.), 0.);
        place(w, b, Vec3::new(0., 4., 0.));
        let key = w.capability::<Physics3D>().key;
        let mut d = Derived::default();
        d.refresh(w, &key, &mut Vec::new(), false).unwrap();
        let mut bodies = [d.get(a.index).unwrap().body, d.get(b.index).unwrap().body];
        bodies[0].spin = Vec3::new(18_000., 32_000., -2_000.);
        bodies[1].spin = Vec3::new(-8_000., 5_000., 10_000.);
        bodies[1].v = Vec3::new(900., 1_200., -300.);
        // Their centres separate on Y from four units apart. Even opposite
        // extremities of the rotating boxes cannot close that gap.
        let constrained = crate::ccd::certify(&d, bodies, (a, b), h).unwrap();
        assert!(constrained.is_none(), "{constrained:?}");
    });
}
