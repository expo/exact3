//! The planar tier's kinds, rows and readings for the generated geometry corpus.
use crate::step::retained::common::*;
use exact_game_math::{Quat, Vec2};

type PhysicsTier = Physics2D;
const PLANAR: bool = true;
/// The quarter turn of a wrong tilted end pose.
/// A point of the surface outside the central strip.
const OFF_CENTRE: Vec3 = Vec3::new(1.2, 0., 0.);
const TILT: Vec3 = Vec3::Z;

#[path = "corpus/harness.rs"]
mod harness;
#[allow(dead_code)]
#[path = "corpus/matrix.rs"]
mod matrix;
#[path = "corpus/rest.rs"]
mod rest;
#[path = "corpus/scenes.rs"]
mod scenes;
#[path = "corpus/turning.rs"]
mod turning;
#[allow(dead_code)]
#[path = "corpus/witness.rs"]
mod witness;
use harness::Hit;
use matrix::{configure, Launch};
pub(crate) use scenes::assert_clamp_iterations;
use witness::{Free, Part, Solid};

#[derive(Clone, Copy, Debug)]
enum Kind {
    Circle,
    Capsule,
    Box,
    Polygon,
    Thin,
    Chain,
    Compound,
}
const KINDS: [Kind; 7] = [
    Kind::Circle,
    Kind::Capsule,
    Kind::Box,
    Kind::Polygon,
    Kind::Thin,
    Kind::Chain,
    Kind::Compound,
];
const BALL: Kind = Kind::Circle;
const SURFACE: Kind = Kind::Chain;

impl Kind {
    fn child(self) -> bool {
        matches!(self, Self::Compound)
    }
    fn surface(self) -> bool {
        matches!(self, Self::Chain)
    }
    fn half(self, size: f32) -> Vec3 {
        match self {
            Self::Box | Self::Polygon => Vec3::new(0.27, 0.16, 0.5) * size,
            Self::Thin => Vec3::new(0.3 * size, 0.02, 0.5),
            _ => unreachable!(),
        }
    }
    fn solid(self, size: f32) -> Solid {
        if self.child() {
            let parts = compound_parts(size).map(|(pose, half)| {
                Part::planar(
                    [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)]
                        .map(|(x, y)| pose.transform(Vec3::new(x * half.x, y * half.y, 0.)))
                        .into(),
                )
            });
            return Solid {
                parts: parts.into(),
                surface: false,
            };
        }
        let part = match self {
            Self::Circle => Part::rounded(vec![Vec3::ZERO], 0.19 * size),
            Self::Capsule => Part::rounded(
                vec![Vec3::Y * (-0.2 * size), Vec3::Y * (0.2 * size)],
                0.11 * size,
            ),
            Self::Box | Self::Polygon | Self::Thin => {
                let h = self.half(size);
                Part::planar(
                    [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)]
                        .map(|(x, y)| Vec3::new(x * h.x, y * h.y, 0.))
                        .to_vec(),
                )
            }
            Self::Chain => Part::planar(vec![Vec3::X * -1.5, Vec3::X * 1.5]),
            Self::Compound => unreachable!(),
        };
        Solid {
            parts: vec![part],
            surface: self.surface(),
        }
    }
    fn down(self, pose: Pose, size: f32) -> f32 {
        let x = pose.rotation.rotate(Vec3::X).y.abs();
        let y = pose.rotation.rotate(Vec3::Y).y.abs();
        match self {
            Self::Circle => 0.19 * size,
            Self::Capsule => (0.11 + 0.20 * y) * size,
            Self::Box | Self::Polygon | Self::Thin => {
                let h = self.half(size);
                h.x * x + h.y * y
            }
            Self::Chain => 0.,
            Self::Compound => self
                .solid(size)
                .placed(pose)
                .iter()
                .flat_map(|p| p.points.iter().map(|v| -v.y))
                .fold(0., f32::max),
        }
    }
    /// Half the extent along X, unrotated.
    fn side(self, size: f32) -> f32 {
        match self {
            Self::Circle => 0.19 * size,
            Self::Capsule => 0.11 * size,
            Self::Box | Self::Polygon | Self::Thin => self.half(size).x,
            Self::Chain => 1.5,
            Self::Compound => 0.26 * size,
        }
    }
}

fn compound_parts(size: f32) -> [(Pose, Vec2); 2] {
    [-0.13, 0.13].map(|x| {
        (
            Pose {
                translation: Vec3::X * (x * size),
                ..Pose::IDENTITY
            },
            Vec2::new(0.13, 0.12) * size,
        )
    })
}

fn install_shapes(w: &mut World, size: f32) {
    let h = Kind::Polygon.half(size);
    let polygon =
        [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| Vec2::new(x * h.x, y * h.y));
    let chain = [-3., -1.5, 1.5, 3.].map(|x| Vec2::new(x, 0.));
    w.insert_resource(Shapes2D::seal(vec![polygon.into()], vec![chain.into()]).unwrap());
}

fn populate(w: &mut World, e: Entity, spec: Launch) {
    let Launch {
        kind,
        size,
        at,
        linear,
        angular,
        offset,
        active,
        swept,
        children,
        asleep,
    } = spec;
    let shape = match kind {
        Kind::Capsule => Shape::Capsule {
            radius: 0.11 * size,
            half_height: 0.20 * size,
        },
        Kind::Box | Kind::Thin => {
            let h = kind.half(size);
            block(h.x, h.y)
        }
        _ => circle(0.19 * size),
    };
    w.insert(
        e,
        Transform(Pose {
            translation: Vec3::new(at.x, at.y, 0.),
            ..Pose::IDENTITY
        }),
    );
    if let Some(children) = children {
        for (child, (pose, half)) in children.into_iter().zip(compound_parts(size)) {
            w.insert(child, Transform(pose));
            w.insert(child, Collider::new(block(half.x, half.y)));
            w.set_parent(child, Some(e)).unwrap();
        }
    } else {
        w.insert(e, Collider::new(shape));
    }
    if let Some(table_kind) = match kind {
        Kind::Polygon => Some(1),
        Kind::Chain => Some(2),
        _ => None,
    } {
        w.insert(
            e,
            ShapeRef {
                table_kind,
                ordinal: 0,
            },
        );
    }
    set(
        w,
        e,
        RigidBody2D {
            motion_kind: if active || asleep {
                MotionKind::DYNAMIC
            } else {
                MotionKind::STATIC
            },
            ccd_mode: if swept && active {
                CcdMode::SWEPT
            } else {
                CcdMode::SPECULATIVE
            },
            ..Default::default()
        },
    );
    set(
        w,
        e,
        MassProps2D {
            inv_mass: 1.,
            inv_inertia: 6.,
            local_centre: [offset, -offset],
        },
    );
    set(
        w,
        e,
        Velocity2D {
            linear: [linear.x, linear.y],
            angular,
            flags: if asleep { FLAG_ASLEEP } else { 0 },
            quiet_ticks: if asleep { 30 } else { 0 },
        },
    );
}

fn free_of(sim: &Sim, e: Entity) -> Free {
    let w = sim.world();
    let pose = w.get::<Transform>(e).unwrap().0;
    let v = w.get::<Velocity2D>(e).unwrap();
    let m = w.get::<MassProps2D>(e).unwrap();
    let target = w
        .get::<KinematicTarget>(e)
        .filter(|t| t.active != 0)
        .map(|t| t.pose);
    Free {
        pose,
        centre: Vec3::new(m.local_centre[0], m.local_centre[1], 0.),
        linear: Vec3::new(v.linear[0], v.linear[1], 0.),
        angular: Vec3::new(0., 0., v.angular),
        target,
    }
}

fn end_pose(sim: &Sim, e: Entity) -> Pose {
    sim.world().get::<Transform>(e).unwrap().0
}

/// Every swept response of the last step, published or not: the corpus asks
/// whether the sweep answered a meeting, and a resting pair's response is a
/// contact, not a published impact (LLP 1188 D7).
fn hits_of(sim: &mut Sim) -> Vec<Hit> {
    let (responses, redirects) = sim.edit(|w| {
        let drift = &w.capability::<Physics2D>().state.2.ccd;
        (drift.responses.clone(), drift.audit.redirections.clone())
    });
    let w = sim.world();
    let root = |mut e| {
        while !w.has::<RigidBody2D>(e) {
            let Some(parent) = w.parent(e) else { break };
            e = parent;
        }
        e
    };
    responses
        .iter()
        .map(|i| Hit {
            low: root(i.low.to_entity()),
            high: root(i.high.to_entity()),
            toi: f32::from_bits(i.toi_bits),
            redirected: false,
        })
        .chain(redirects.iter().map(|(key, toi)| Hit {
            low: root(key.low.to_entity()),
            high: root(key.high.to_entity()),
            toi: *toi,
            redirected: true,
        }))
        .collect()
}

fn clamps_of(sim: &Sim) -> u64 {
    sim.world().resource::<SolverDiagnostics>().clamped_ccd
}

/// The bytes of a body's saved pose and velocity rows, sleep state included.
fn rows_of(sim: &Sim, e: Entity) -> Vec<u8> {
    let w = sim.world();
    let mut bytes = exact_game_data::encode(&w.get::<Transform>(e).unwrap().0);
    bytes.extend(exact_game_data::encode(&*w.get::<Velocity2D>(e).unwrap()));
    bytes
}

fn bump_quiet(w: &mut World, e: Entity) {
    let mut v = *w.require::<Velocity2D>(e);
    v.quiet_ticks = v.quiet_ticks.wrapping_add(1);
    set(w, e, v);
}

/// Seeds a step that reads bodies in the world's delivery order.
fn order_dependent_step(w: &mut World) {
    w.capability_mut::<PhysicsTier>().state.2.ccd.delivery_seed = true;
}

fn mark_asleep(w: &mut World, e: Entity) {
    set(
        w,
        e,
        Velocity2D {
            flags: FLAG_ASLEEP,
            quiet_ticks: 30,
            ..Default::default()
        },
    );
}

fn set_spin(w: &mut World, e: Entity, linear: Vec3, angular: f32) {
    set(
        w,
        e,
        Velocity2D {
            linear: [linear.x, linear.y],
            angular,
            ..Default::default()
        },
    );
}

fn spin_of(sim: &Sim, e: Entity) -> f32 {
    sim.world().get::<Velocity2D>(e).unwrap().angular
}

fn enable_sweep(w: &mut World, e: Entity) {
    let mut rigid = *w.require::<RigidBody2D>(e);
    rigid.ccd_mode = CcdMode::SWEPT;
    set(w, e, rigid);
}

fn rounded(r: f32) -> (Shape, Solid) {
    (
        circle(r),
        Solid {
            parts: vec![Part::rounded(vec![Vec3::ZERO], r)],
            surface: false,
        },
    )
}

fn cuboid(half: Vec3) -> (Shape, Solid) {
    (
        block(half.x, half.y),
        Solid {
            parts: vec![Part::planar(
                [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)]
                    .map(|(x, y)| Vec3::new(x * half.x, y * half.y, 0.))
                    .to_vec(),
            )],
            surface: false,
        },
    )
}

/// A one-sided chain of `n` segments of length 0.5 along X, ghosts beyond
/// both ends, and one swept ball crossing a few of them fast.
fn long_chain(w: &mut World, n: usize) -> Entity {
    configure(w);
    let points: Vec<Vec2> = (0..n + 3)
        .map(|i| Vec2::new(i as f32 * 0.5 - 0.5, 0.))
        .collect();
    w.insert_resource(Shapes2D::seal(vec![], vec![points]).unwrap());
    let chain = body(w, 0., 0., MotionKind::STATIC, circle(0.1));
    w.insert(
        chain,
        ShapeRef {
            table_kind: 2,
            ordinal: 0,
        },
    );
    let ball = body(w, 1., 0.3, MotionKind::DYNAMIC, circle(0.1));
    enable_sweep(w, ball);
    set_spin(w, ball, Vec3::new(60., -60., 0.), 0.);
    ball
}

fn chain_work(n: usize, whole: bool) -> [u64; 3] {
    let mut sim = scene();
    sim.edit(|w| {
        long_chain(w, n);
        w.capability_mut::<PhysicsTier>()
            .state
            .2
            .ccd
            .work
            .whole_chain_seed = whole;
    });
    sim.step(1);
    sim.edit(|w| w.capability::<PhysicsTier>().state.2.ccd.work.counts)
}

/// Per search, at most `cap + 1` distance evaluations; per evaluation, the
/// segment, its two ghosts and the ball's one vertex are placed: five.
fn assert_chain_law(whole: bool) {
    for n in [16, 128] {
        let [searches, distances, vertices] = chain_work(n, whole);
        println!(
            "chain segments={n} searches={searches} distances={distances} vertices={vertices}"
        );
        assert!(searches > 0 && distances > 0, "the ball searched nothing");
        assert!(distances <= searches * (u64::from(matrix::ADVANCES) + 1));
        assert!(
            vertices <= 5 * distances,
            "{n} segments placed {vertices} vertices over {distances} distance evaluations"
        );
    }
}

#[test]
#[ignore = "the chain search work law runs hourly"]
fn chain_search_places_one_segment() {
    assert_chain_law(false);
}

#[test]
#[ignore = "negative controls for the hourly corpus"]
#[should_panic(expected = "segments placed")]
fn seeded_whole_chain_placement_exceeds_the_law() {
    assert_chain_law(true);
}

/// Sweeps scheduled against every segment of a long chain are charged to the
/// scratch limit: one pair and two bodies fit, 128 sweeps do not.
#[test]
#[ignore = "the sweep scratch charge runs hourly"]
fn scheduled_sweeps_are_charged_to_scratch() {
    for (limit, admitted) in [(4096, false), (64 << 20, true)] {
        let mut sim = scene();
        sim.edit(|w| {
            long_chain(w, 128);
            w.resource_mut::<Limits>().max_scratch_bytes = limit;
        });
        let before = sim.hash();
        let result = sim.edit(step);
        assert_eq!(result.is_ok(), admitted, "limit {limit}: {result:?}");
        if !admitted {
            assert_eq!(sim.hash(), before, "a refused step wrote saved state");
        }
    }
}

fn turn(angle: f32) -> Quat {
    Quat::from_axis_angle(Vec3::Z, angle)
}

#[test]
#[ignore = "the prescribed contact velocity witness runs hourly"]
fn planar_offset_centre_preserves_point_velocity() {
    let run = |centre| {
        let mut sim = scene();
        let ball = sim.edit(|w| {
            no_gravity(w);
            let mut c = w.resource_mut::<PhysicsConfig>();
            c.substeps = 1;
            c.contact_hertz = 12.;
            drop(c);
            let bar = body(w, 0., 0., MotionKind::KINEMATIC, block(1., 0.1));
            set(
                w,
                bar,
                MassProps2D {
                    local_centre: centre,
                    ..Default::default()
                },
            );
            w.insert(
                bar,
                KinematicTarget {
                    active: 1,
                    pose: Pose {
                        rotation: turn(0.13),
                        ..Pose::IDENTITY
                    },
                },
            );
            body(w, 0.52, 0.18, MotionKind::DYNAMIC, circle(0.1))
        });
        sim.step(1);
        free_of(&sim, ball).linear
    };
    let centred = run([0., 0.]);
    let offset = run([0.4, -0.3]);
    assert!(centred.y > 1.);
    assert!(
        (centred - offset).length() < 1e-4,
        "same prescribed root gives {centred:?} and {offset:?}"
    );
}

fn restore_gravity(w: &mut World) {
    w.insert_resource(Gravity2D {
        acceleration: [0., -9.81],
    });
}

fn set_centre(w: &mut World, e: Entity, centre: Vec3) {
    let mut m = *w.require::<MassProps2D>(e);
    m.local_centre = [centre.x, centre.y];
    set(w, e, m);
}

/// A swept ball beside a chain's end, its sideways gap larger than its gap to
/// the plane, falling fast: every advance is certified on a fixed axis, it
/// passes the end without meeting the front face, and behind the one-sided
/// chain nothing holds it. A slower fall that reaches the face first is the
/// corpus's corner motion.
#[test]
#[ignore = "the corner witness runs hourly"]
fn a_fast_fall_beside_a_chain_end_meets_no_face() {
    let mut s = scenes::Stage::new(|w| {
        let (chain, solid) = {
            let points = [-3., -1.5, 1.5, 3.].map(|x| Vec2::new(x, 0.)).to_vec();
            w.insert_resource(Shapes2D::seal(vec![], vec![points]).unwrap());
            let e = body(w, 0., 0., MotionKind::STATIC, circle(0.1));
            w.insert(
                e,
                ShapeRef {
                    table_kind: 2,
                    ordinal: 0,
                },
            );
            let part = Part::planar(vec![Vec3::X * -1.5, Vec3::X * 1.5]);
            (
                e,
                Solid {
                    parts: vec![part],
                    surface: true,
                },
            )
        };
        let ball = scenes::track(
            w,
            Vec3::new(-1.9, 0.18, 0.),
            rounded(0.1),
            MotionKind::DYNAMIC,
        );
        set_spin(w, ball.entity, Vec3::new(60., -300., 0.), 0.);
        vec![harness::Tracked::new(chain, solid, false), ball]
    });
    let verdict = s.tick();
    scenes::clean(&verdict, "fall beside a chain end");
    assert_eq!(verdict.known, 0, "the fall meets the front face");
    let end = end_pose(&s.sim, s.tracked[1].entity).translation;
    assert!(end.y < -1., "the ball was held beside the end at {end:?}");
}
