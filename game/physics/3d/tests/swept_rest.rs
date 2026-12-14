//! Swept bodies on convex ground, judged against closed forms in binary64
//! that share no code with the solver.
//!
//! Four generated families:
//! - sliding, resting and stopping: bodies of every convex kind on a slab, a
//!   ramp and a hull, from rest to 240 units a second, with and without
//!   spin, frictionless (travel at the starting velocity plus gravity along
//!   the surface) or under friction (the dry-friction deceleration, or
//!   rolling for a sphere);
//! - friction tick by tick: a body at rest on a slope below its friction
//!   angle must not creep; above it, it slides at `g (sin - mu cos)`;
//! - rediscovery: a push or a joint sends a swept body at rest toward a
//!   convex body its first bounds did not hold; it must not sink into it or
//!   cross it;
//! - landing: a capsule laid level on a slope pivots onto its lower end on a
//!   box, a hull, one triangle and a concave crease of a mesh; the end must
//!   land within the slop.
//!
//! Every failing run is named with its cause, measure and tick. The swept
//! runs are judged; the unswept ones are the same runs as a control, and
//! the control must pass the same judge.
#[path = "../../core/tests/shared/swept_chord.rs"]
mod chord;
mod common;
use common::*;
use exact_game_math::Quat;

pub const G: f64 = 10.;
pub const MU: f64 = 0.5;
pub const SLOP: f64 = 0.005;
const SPEEDS: [f32; 8] = [0., 0.5, 2., 6., 15., 40., 120., 240.];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Sphere,
    Capsule,
    Box,
    Hull,
}
const KINDS: [Kind; 4] = [Kind::Sphere, Kind::Capsule, Kind::Box, Kind::Hull];
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Sphere => "sphere",
            Kind::Capsule => "capsule",
            Kind::Box => "box",
            Kind::Hull => "hull",
        }
    }
}

/// Convex ground: a box, a sealed hull or a mesh, its top a plane through
/// the origin turned about Z by `slope`. A crease is a mesh whose part at
/// positive X is steeper by 0.15 radians, a concave fold at X = 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ground {
    Box,
    Hull,
    Mesh,
    Crease,
}

/// Binary64 vectors for the judges.
#[derive(Clone, Copy, Debug)]
pub struct D3(f64, f64, f64);
impl D3 {
    fn of(v: Vec3) -> Self {
        D3(v.x.into(), v.y.into(), v.z.into())
    }
    fn dot(self, o: D3) -> f64 {
        self.0 * o.0 + self.1 * o.1 + self.2 * o.2
    }
    fn sub(self, o: D3) -> D3 {
        D3(self.0 - o.0, self.1 - o.1, self.2 - o.2)
    }
    fn add(self, o: D3) -> D3 {
        D3(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
    fn scale(self, s: f64) -> D3 {
        D3(self.0 * s, self.1 * s, self.2 * s)
    }
    fn length(self) -> f64 {
        self.dot(self).sqrt()
    }
}

/// The plane's unit normal and its rising direction for a slope about Z.
pub fn plane(slope: f64) -> (D3, D3) {
    (
        D3(-slope.sin(), slope.cos(), 0.),
        D3(slope.cos(), slope.sin(), 0.),
    )
}

fn box_hull(half: Vec3) -> ConvexHull3D {
    let v = (0..8)
        .map(|i| {
            let s = |b: u32, h: f32| if i & b == 0 { -h } else { h };
            Vec3::new(s(1, half.x), s(2, half.y), s(4, half.z))
        })
        .collect();
    let faces = vec![
        vec![0, 4, 6, 2],
        vec![1, 3, 7, 5],
        vec![0, 1, 5, 4],
        vec![2, 6, 7, 3],
        vec![0, 2, 3, 1],
        vec![4, 5, 7, 6],
    ];
    ConvexHull3D::seal(v, faces).unwrap()
}

fn hex_prism() -> ConvexHull3D {
    let mut v = Vec::new();
    for y in [-0.25f32, 0.25] {
        for k in 0..6 {
            let a = k as f32 * std::f32::consts::FRAC_PI_3;
            v.push(Vec3::new(0.35 * a.cos(), y, 0.35 * a.sin()));
        }
    }
    let mut faces = vec![(0..6).collect::<Vec<u32>>(), (6..12).rev().collect()];
    for k in 0..6 {
        let j = (k + 1) % 6;
        faces.push(vec![k, k + 6, j + 6, j]);
    }
    ConvexHull3D::seal(v, faces).unwrap()
}

/// A mesh over the plane through the origin; for a crease, two planes.
fn ground_mesh(crease: Option<(f64, f64)>) -> TriMesh3D {
    let far = 200f32;
    match crease {
        None => TriMesh3D::seal(
            vec![
                Vec3::new(-far, 0., -far),
                Vec3::new(-far, 0., far),
                Vec3::new(far, 0., -far),
                Vec3::new(far, 0., far),
            ],
            vec![[0, 1, 2], [2, 1, 3]],
        )
        .unwrap(),
        Some((low, high)) => {
            let x = 40f64;
            let y = |s: f64, x: f64| (x * s.tan()) as f32;
            let v = vec![
                Vec3::new(-x as f32, y(low, -x), -far),
                Vec3::new(-x as f32, y(low, -x), far),
                Vec3::new(0., 0., -far),
                Vec3::new(0., 0., far),
                Vec3::new(x as f32, y(high, x), -far),
                Vec3::new(x as f32, y(high, x), far),
            ];
            TriMesh3D::seal(v, vec![[0, 1, 2], [2, 1, 3], [2, 3, 4], [4, 3, 5]]).unwrap()
        }
    }
}

/// The body's rest height above a level surface.
fn rest(kind: Kind) -> f32 {
    match kind {
        Kind::Sphere => 0.25,
        Kind::Capsule => 0.2,
        Kind::Box | Kind::Hull => 0.25,
    }
}

/// The points of a body's core placed at `pose`, and its rounding.
pub fn core(kind: Kind, pose: Pose) -> (Vec<D3>, f64) {
    let place = |v: Vec3| D3::of(pose.transform(v));
    match kind {
        Kind::Sphere => (vec![place(Vec3::ZERO)], 0.25),
        Kind::Capsule => (
            (0..=32)
                .map(|i| place(Vec3::new(0., -0.4 + 0.8 * i as f32 / 32., 0.)))
                .collect(),
            0.2,
        ),
        Kind::Box => {
            // Corners, edges and faces on a fine grid, so that a curved
            // obstacle meets the sample nearest it.
            let mut p = Vec::new();
            let n = 12;
            for i in 0..=n {
                for j in 0..=n {
                    let (u, w) = (i as f32 / n as f32 * 2. - 1., j as f32 / n as f32 * 2. - 1.);
                    for s in [-1., 1.] {
                        p.push(place(Vec3::new(0.4 * s, 0.25 * u, 0.3 * w)));
                        p.push(place(Vec3::new(0.4 * u, 0.25 * s, 0.3 * w)));
                        p.push(place(Vec3::new(0.4 * u, 0.25 * w, 0.3 * s)));
                    }
                }
            }
            (p, 0.)
        }
        Kind::Hull => {
            let corner = |k: u32, y: f32| {
                let a = (k % 6) as f32 * std::f32::consts::FRAC_PI_3;
                Vec3::new(0.35 * a.cos(), y, 0.35 * a.sin())
            };
            let mut p = Vec::new();
            let n = 12;
            for k in 0..6 {
                let (a, b) = (corner(k, 0.), corner(k + 1, 0.));
                for i in 0..=n {
                    for j in 0..=n {
                        let (s, t) = (i as f32 / n as f32, j as f32 / n as f32);
                        let side = a * (1. - s) + b * s;
                        p.push(place(side + Vec3::new(0., -0.25 + 0.5 * t, 0.)));
                        // The caps, fanned from the centre.
                        for y in [-0.25, 0.25] {
                            p.push(place(side * t + Vec3::new(0., y, 0.)));
                        }
                    }
                }
            }
            (p, 0.)
        }
    }
}

/// The least signed distance of a body's core from planes through the
/// origin less its rounding; for a concave crease the least over its two
/// planes is the distance to the fold's surface.
pub fn separation(kind: Kind, pose: Pose, normals: &[D3]) -> f64 {
    let (points, r) = core(kind, pose);
    points
        .iter()
        .flat_map(|p| normals.iter().map(move |n| p.dot(*n)))
        .fold(f64::INFINITY, f64::min)
        - r
}

pub struct World3 {
    pub sim: Sim,
    pub body: Entity,
    pub other: Entity,
    pub kind: Kind,
}
impl World3 {
    pub fn pose(&self) -> Pose {
        self.sim.world().require::<Transform>(self.body).0
    }
    pub fn velocity(&self) -> (D3, D3) {
        let v = *self.sim.world().require::<Velocity3D>(self.body);
        (
            D3(v.linear[0].into(), v.linear[1].into(), v.linear[2].into()),
            D3(
                v.angular[0].into(),
                v.angular[1].into(),
                v.angular[2].into(),
            ),
        )
    }
}

/// A body of `kind` placed at local `at` in a frame turned by `turn`, with
/// its own turn `own`, swept or not, with mass and the sphere's inertia.
#[allow(clippy::too_many_arguments)]
fn place_body(
    w: &mut World,
    kind: Kind,
    frame: Quat,
    at: Vec3,
    own: Quat,
    swept: bool,
    friction: f32,
    (linear, angular): (Vec3, Vec3),
) -> Entity {
    let shape = match kind {
        Kind::Sphere => circle(0.25),
        Kind::Capsule => Shape::Capsule {
            radius: 0.2,
            half_height: 0.4,
        },
        Kind::Box => Shape::Box {
            half: Vec3::new(0.4, 0.25, 0.3),
        },
        Kind::Hull => circle(1.),
    };
    let e = body(w, 0., 0., MotionKind::DYNAMIC, shape);
    let pose = Pose {
        translation: frame.rotate(at),
        rotation: (frame * own).normalize(),
        ..Pose::IDENTITY
    };
    w.insert(e, Transform(pose));
    if kind == Kind::Hull {
        w.insert(
            e,
            ShapeRef {
                table_kind: 1,
                ordinal: 0,
            },
        );
    }
    w.insert(
        e,
        Material {
            friction,
            restitution: 0.,
        },
    );
    let inertia = if kind == Kind::Sphere { 40. } else { 6. };
    set(
        w,
        e,
        MassProps3D {
            inv_mass: 1.,
            inv_inertia: [inertia, inertia, inertia, 0., 0., 0.],
            ..Default::default()
        },
    );
    let mut r = *w.require::<RigidBody3D>(e);
    if swept {
        r.ccd_mode = CcdMode::SWEPT;
    }
    set(w, e, r);
    let (v, s) = (frame.rotate(linear), frame.rotate(angular));
    set(
        w,
        e,
        Velocity3D {
            linear: [v.x, v.y, v.z],
            angular: [s.x, s.y, s.z],
            ..Default::default()
        },
    );
    e
}

/// The shape table every scene seals: the body hull, a hull box for the
/// ground and one for an obstacle, and the ground mesh.
fn shapes(w: &mut World, mesh: TriMesh3D) {
    w.insert_resource(
        Shapes3D::seal(
            vec![
                hex_prism(),
                box_hull(Vec3::new(200., 0.5, 200.)),
                box_hull(Vec3::new(0.1, 3., 3.)),
            ],
            vec![mesh],
        )
        .unwrap(),
    );
}

/// The ground turned by `slope` about Z, its top through the origin.
fn ground(w: &mut World, ground: Ground, slope: f32, friction: f32) -> Entity {
    let turn = Quat::from_axis_angle(Vec3::Z, slope);
    let (shape, table, centre) = match ground {
        Ground::Box => (
            Shape::Box {
                half: Vec3::new(200., 0.5, 200.),
            },
            None,
            Vec3::new(0., -0.5, 0.),
        ),
        Ground::Hull => (circle(1.), Some((1, 1)), Vec3::new(0., -0.5, 0.)),
        Ground::Mesh | Ground::Crease => (circle(1.), Some((2, 0)), Vec3::ZERO),
    };
    let e = body(w, 0., 0., MotionKind::STATIC, shape);
    let rotation = if ground == Ground::Crease {
        Quat::IDENTITY
    } else {
        turn
    };
    w.insert(
        e,
        Transform(Pose {
            translation: rotation.rotate(centre),
            rotation,
            ..Pose::IDENTITY
        }),
    );
    if let Some((table_kind, ordinal)) = table {
        w.insert(
            e,
            ShapeRef {
                table_kind,
                ordinal,
            },
        );
    }
    w.insert(
        e,
        Material {
            friction,
            restitution: 0.,
        },
    );
    e
}

fn gravity(w: &mut World, on: bool) {
    w.insert_resource(Gravity3D {
        acceleration: [0., if on { -G as f32 } else { 0. }, 0.],
    });
}

/// One failure: the family, the run, the cause, how far past its tolerance
/// the run went (a ratio above one) and the tick it was worst.
#[derive(Clone, Debug)]
pub struct Failure {
    pub family: &'static str,
    pub index: usize,
    pub run: String,
    pub cause: &'static str,
    pub measure: f64,
    pub tick: usize,
}
#[derive(Default)]
pub struct Failures(pub Vec<Failure>);
impl Failures {
    fn add(
        &mut self,
        family: &'static str,
        index: usize,
        run: &str,
        cause: &'static str,
        w: Worst,
    ) {
        if w.0 > 1. {
            self.0.push(Failure {
                family,
                index,
                run: run.into(),
                cause,
                measure: w.0,
                tick: w.1,
            });
        }
    }
    pub fn report(&self, compared: usize) -> String {
        let mut by = std::collections::BTreeMap::<String, usize>::new();
        for f in &self.0 {
            let kind = f
                .run
                .split_whitespace()
                .take(3)
                .collect::<Vec<_>>()
                .join(" ");
            *by.entry(format!("{} {kind} {}", f.family, f.cause))
                .or_default() += 1;
        }
        let mut out = format!("{compared} runs compared, {} failures\n", self.0.len());
        for (key, n) in by {
            out += &format!("  {key}: {n}\n");
        }
        for f in &self.0 {
            out += &format!(
                "  ({}, {}, {}, {:.3}) tick {} {}\n",
                f.family, f.index, f.cause, f.measure, f.tick, f.run
            );
        }
        out
    }
    pub fn causes(&self) -> Vec<&'static str> {
        self.0.iter().map(|f| f.cause).collect()
    }
}

/// The worst ratio of error to tolerance over a run, and its tick.
#[derive(Default, Clone, Copy)]
pub struct Worst(pub f64, pub usize);
impl Worst {
    fn see(&mut self, ratio: f64, tick: usize) {
        if ratio > self.0 {
            *self = Worst(ratio, tick);
        }
    }
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    fn unit(&mut self) -> f32 {
        self.next() as f32 / (1u64 << 31) as f32
    }
}

/// Changes to the public scene observed by the same family judges.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seeds {
    pub hold: bool,
    pub stall_tick: Option<usize>,
    pub slip: bool,
    pub remove_friction: bool,
    pub spin: bool,
    pub sink: f32,
    pub frozen: bool,
    pub skip_sweep: bool,
    pub launch: bool,
}
impl World3 {
    fn step(&mut self, tick: usize, seeds: Seeds) {
        let e = self.body;
        if seeds.slip && (58..=59).contains(&tick) || seeds.remove_friction && tick == 10 {
            let friction = if tick != 59 { 0. } else { MU as f32 };
            self.sim.edit(|w| {
                w.insert(
                    e,
                    Material {
                        friction,
                        restitution: 0.,
                    },
                )
            });
        }
        if seeds.frozen && tick == 0 || seeds.hold && tick == 10 {
            self.sim
                .edit(|w| set_motion(w, e, Motion::Kinematic).unwrap());
        }
        if seeds.sink != 0. && tick == 10 {
            self.sim.edit(|w| {
                let mut collider = *w.require::<Collider>(e);
                collider.sensor = true;
                w.insert(e, collider);
            });
        }
        if seeds.stall_tick == Some(tick) || (seeds.spin || seeds.launch) && tick == 20 {
            self.sim.edit(|w| {
                let mut v = *w.require::<Velocity3D>(e);
                if seeds.stall_tick == Some(tick) {
                    v.linear = v.linear.map(|x| 0.75 * x);
                }
                if seeds.spin {
                    v.angular[1] += 0.1;
                }
                if seeds.launch {
                    v.linear[1] += 12.;
                }
                set(w, e, v);
            });
        }
        self.sim.step(1);
    }
}

include!("swept_rest/families.rs");
#[path = "swept_rest/cases.rs"]
mod cases;

/// The seated control on flat slopes: a capsule crossing a crease pivots
/// onto its lower end there, which is the landing family's subject.
fn seated(swept: bool) -> Vec<Landing> {
    let mut runs = landings(swept, true);
    runs.retain(|l| l.ground != Ground::Crease);
    runs
}

fn check(name: &str, failures: Failures, compared: usize) {
    let report = failures.report(compared);
    println!("{name}: {report}");
    assert!(failures.0.is_empty(), "{report}");
}

#[test]
fn the_slide_judge_refuses_a_stalled_unswept_control() {
    let mut failures = Failures::default();
    let run = slides(false)[270];
    judge_slides(
        &[run],
        Seeds {
            stall_tick: Some(55),
            ..Default::default()
        },
        &mut failures,
    );
    assert_eq!(failures.0.len(), 1);
    assert_eq!(failures.0[0].cause, "lag");
    assert_eq!(failures.0[0].run, run.name());
}

/// The unswept runs of each family pass the judge the swept runs answer to.
#[test]
#[ignore = "hourly: the swept rest families"]
fn unswept_controls_pass_every_judge() {
    let mut f = Failures::default();
    let n = judge_slides(&slides(false), Seeds::default(), &mut f)
        + judge_rests(&rests(false), Seeds::default(), &mut f)
        + judge_landings(&seated(false), Seeds::default(), &mut f)
        + judge_landings(&seated(true), Seeds::default(), &mut f);
    assert_eq!(n, 516);
    check("controls", f, n);
}

#[test]
#[ignore = "hourly: the swept rest families"]
fn swept_bodies_slide_rest_and_stop_on_convex_ground() {
    let mut f = Failures::default();
    let n = judge_slides(&slides(true), Seeds::default(), &mut f);
    assert_eq!(n, 384);
    check("slide", f, n);
}

#[test]
#[ignore = "hourly: the swept rest families"]
fn swept_bodies_rest_with_friction_tick_by_tick() {
    let mut f = Failures::default();
    let n = judge_rests(&rests(true), Seeds::default(), &mut f);
    assert_eq!(n, 60);
    check("rest", f, n);
}

#[test]
#[ignore = "hourly: the swept rest families"]
fn swept_bodies_sent_past_their_bounds_meet_convex_bodies() {
    let mut f = Failures::default();
    let n = judge_reaches(&reaches(), Seeds::default(), &mut f);
    assert_eq!(n, 128);
    check("reach", f, n);
}

#[test]
#[ignore = "hourly: the swept rest families"]
fn pivoting_capsules_land_within_the_slop() {
    let mut f = Failures::default();
    let runs: Vec<Landing> = landings(false, false)
        .into_iter()
        .chain(landings(true, false))
        .collect();
    let n = judge_landings(&runs, Seeds::default(), &mut f);
    assert_eq!(n, 96);
    check("landing", f, n);
}

/// A held box loses travel, a lowered box sinks, and a missing friction
/// tick changes the speed increment on a slope.
#[test]
fn the_judges_refuse_a_held_a_sunk_and_a_slipping_body() {
    let slide = Slide {
        kind: Kind::Box,
        ground: Ground::Box,
        slope: 0.,
        speed: 6.,
        fall: 0.3,
        yaw: 0.2,
        spin: 0.,
        friction: false,
        swept: false,
    };
    for (seed, cause) in [
        (
            Seeds {
                launch: true,
                ..Default::default()
            },
            "lift",
        ),
        (
            Seeds {
                spin: true,
                ..Default::default()
            },
            "spin",
        ),
    ] {
        let mut f = Failures::default();
        judge_slides(&[slide], seed, &mut f);
        assert!(f.causes().contains(&cause), "{}", f.report(1));
    }
    for (slope, cause) in [(0.25, "creep"), (0.7, "accel")] {
        let mut f = Failures::default();
        let rest = Rest {
            kind: Kind::Box,
            ground: Ground::Box,
            swept: false,
            slope,
        };
        judge_rests(
            &[rest],
            Seeds {
                remove_friction: true,
                ..Default::default()
            },
            &mut f,
        );
        assert!(f.causes().contains(&cause), "{}", f.report(1));
    }
    let mut f = Failures::default();
    judge_slides(&[slide], Seeds::default(), &mut f);
    assert!(f.0.is_empty(), "the unseeded slide fails: {}", f.report(1));
    let hold = Seeds {
        hold: true,
        ..Seeds::default()
    };
    judge_slides(&[slide], hold, &mut f);
    assert!(f.causes().contains(&"lag"), "{}", f.report(1));
    let mut f = Failures::default();
    let sink = Seeds {
        sink: 0.02,
        ..Seeds::default()
    };
    judge_slides(&[slide], sink, &mut f);
    assert!(f.causes().contains(&"sink"), "{}", f.report(1));
    let rest = Rest {
        kind: Kind::Capsule,
        ground: Ground::Box,
        slope: 0.7,
        swept: false,
    };
    let mut f = Failures::default();
    judge_rests(&[rest], Seeds::default(), &mut f);
    assert!(f.0.is_empty(), "the unseeded rest fails: {}", f.report(1));
    let slip = Seeds {
        slip: true,
        ..Seeds::default()
    };
    judge_rests(&[rest], slip, &mut f);
    let reasons: Vec<_> = f.0.iter().map(|r| (r.cause, r.tick)).collect();
    assert_eq!(reasons, [("increment", 58)], "{}", f.report(1));
    println!("missing friction: {}", f.report(1));
}

/// A skipped sweep crosses the obstacle, a held body never meets it, and a
/// capsule displaced vertically leaves its landing band.
#[test]
fn the_judges_refuse_a_crossed_and_a_deep_body() {
    let run = Reach {
        kind: Kind::Sphere,
        obstacle: Obstacle::Wall,
        joint: false,
        speed: 120.,
    };
    for joint in [false, true] {
        let run = Reach {
            joint,
            speed: 240.,
            ..run
        };
        let mut f = Failures::default();
        judge_reaches(
            &[run],
            Seeds {
                skip_sweep: true,
                ..Default::default()
            },
            &mut f,
        );
        println!("skipped sweep: {}", f.report(1));
        assert!(f.causes().contains(&"crossed"), "{}", f.report(1));
        assert!(f.causes().contains(&"sink"), "{}", f.report(1));
        let mut f = Failures::default();
        judge_reaches(
            &[run],
            Seeds {
                frozen: true,
                ..Default::default()
            },
            &mut f,
        );
        assert!(f.causes().contains(&"missed"), "{}", f.report(1));
    }
    let landing = Landing {
        ground: Ground::Box,
        slope: 0.2,
        speed: 2.,
        swept: false,
        seated: true,
    };
    for (seed, cause) in [
        (
            Seeds {
                frozen: true,
                ..Default::default()
            },
            "missed",
        ),
        (
            Seeds {
                launch: true,
                ..Default::default()
            },
            "lift",
        ),
    ] {
        let run = Landing {
            slope: 30f32.to_radians(),
            seated: false,
            ..landing
        };
        let mut f = Failures::default();
        judge_landings(&[run], seed, &mut f);
        assert!(f.causes().contains(&cause), "{}", f.report(1));
    }
    let mut f = Failures::default();
    judge_landings(&[landing], Seeds::default(), &mut f);
    assert!(f.0.is_empty(), "the seated capsule fails: {}", f.report(1));
    let sink = Seeds {
        sink: 0.01,
        ..Seeds::default()
    };
    judge_landings(&[landing], sink, &mut f);
    assert!(f.causes().contains(&"deep"), "{}", f.report(1));
}
