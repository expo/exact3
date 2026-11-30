//! Run a scene through the interface a game uses and judge what each step
//! published, by laws stated from LLP 1188 D4 and the guide's physics
//! chapter alone. The geometry is `solid.rs`; nothing here reads the tiers'
//! own oracle.
use super::scene::{Body, Kind, Scene, Solid, LEAST_RADIUS, MOST_COORDINATE, MOST_RATE};
use super::solid::{add, cut, dot, gap, len, mul, project, sub, wide, Form, Frame, Piece, V};
use crate::tier;
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::{components, Data, Entity, Game, Identity, Input, Registration, Sim};
use exact_game_core::{Transform, World};
use std::cell::RefCell;
use std::collections::BTreeSet;

/// The contact slop of the default configuration, as the step reads it.
pub const SLOP: f64 = 0.005_f32 as f64;
/// D4's ceiling on a support operand: a mass centre or a collider's reach.
const MOST_SUPPORT: f64 = 134_217_728.;
const DT: f32 = 1. / 60.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Mover {
    body: Option<Entity>,
    from: [f32; 3],
    step: [f32; 3],
    axis: [f32; 3],
    turn: f32,
    turn_step: f32,
}

/// The game's saved record: its prescribed bodies and what the last step answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Script {
    movers: [Mover; 4],
    accepted: u32,
    refusal: [u32; 5],
    /// The pairs the accepted step left uncertified when its advance budget ended.
    uncertified: u32,
}

components! { resources: [Script] }

fn target(m: &Mover, k: f32) -> Pose {
    Pose {
        translation: Vec3::new(
            m.from[0] + m.step[0] * k,
            m.from[1] + m.step[1] * k,
            m.from[2] + m.step[2] * k,
        ),
        rotation: Quat::from_axis_angle(
            Vec3::new(m.axis[0], m.axis[1], m.axis[2]),
            m.turn + m.turn_step * k,
        ),
        ..Pose::IDENTITY
    }
}

pub struct Drawn;

impl Game for Drawn {
    type Args = ();
    fn registration() -> Registration {
        tier::register(Registration::new().list(list()))
    }
    fn setup(w: &mut World, _: &()) {
        tier::initialize(w, Some(tier::Limits::sized(16, 16, 8)));
        w.insert_resource(Script::default());
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        let mut script = *w.resource::<Script>();
        for m in script.movers {
            if let Some(body) = m.body {
                let pose = target(&m, (script.accepted + 1) as f32);
                tier::move_kinematic(w, body, tier::KinematicMotion::Pose(pose)).unwrap();
            }
        }
        script.uncertified = 0;
        script.refusal = match tier::step(w) {
            Ok(report) => {
                script.accepted += 1;
                script.uncertified = report.uncertified_prescribed as u32;
                [0; 5]
            }
            Err(tier::StepError::IncompatiblePrescribedPaths(p)) => {
                [1, p.low.index, p.high.index, 0, 0]
            }
            Err(tier::StepError::PrescribedSqueeze { contact, sources }) => [
                2,
                contact.low.index,
                contact.high.index,
                sources[0].index,
                sources[1].index,
            ],
            Err(tier::StepError::Capacity { .. }) => [3, 0, 0, 0, 0],
            Err(tier::StepError::Invalid(_)) => [4, 0, 0, 0, 0],
            Err(tier::StepError::SweepDomain {
                body,
                bound,
                value_bits,
            }) => [
                5,
                body.index,
                bound as u32,
                (value_bits >> 32) as u32,
                value_bits as u32,
            ],
            Err(_) => [6, 0, 0, 0, 0],
        };
        *w.resource_mut::<Script>() = script;
    }
}

fn vec3(a: [f32; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

pub fn first_pose(scene: &Scene, b: &Body) -> Pose {
    Pose {
        translation: vec3(scene.place(b)),
        rotation: Quat::from_axis_angle(vec3(b.axis()), b.turn),
        ..Pose::IDENTITY
    }
}

/// Build the scene in a new simulation; the bodies in the scene's order.
pub fn build(scene: &Scene) -> Result<(Sim, Vec<Entity>), String> {
    let mut sim = Sim::new::<Drawn>((), 0, Identity::default()).map_err(|e| format!("{e:?}"))?;
    let ids = sim.edit(|w| -> Result<Vec<Entity>, tier::StepError> {
        tier::still(w);
        {
            let mut config = w.resource_mut::<tier::PhysicsConfig>();
            config.substeps = scene.substeps;
            if scene.substeps == 1 {
                config.contact_hertz = 12.;
            }
        }
        w.resource_mut::<tier::Limits>().max_ccd_advances = scene.advances;
        let tables: Vec<Vec<[f32; 3]>> = scene
            .bodies
            .iter()
            .filter_map(|b| match &b.solid {
                Solid::Terrain(p) => Some(p.clone()),
                _ => None,
            })
            .collect();
        if !tables.is_empty() {
            tier::seal(w, &tables)?;
        }
        let mut script = Script::default();
        let (mut ids, mut table, mut movers) = (Vec::new(), 0, 0);
        for b in &scene.bodies {
            let pose = first_pose(scene, b);
            let a = b.axis();
            let (motion, v, spin) = match b.kind {
                Kind::Fixed => (tier::Motion::Static, [0.; 3], 0.),
                Kind::Prescribed => (tier::Motion::Kinematic, [0.; 3], 0.),
                Kind::Dynamic => (tier::Motion::Dynamic, b.v, b.spin),
            };
            let mut def = tier::define(motion, pose, v, [a[0] * spin, a[1] * spin, a[2] * spin]);
            def.swept = b.swept;
            def.material.friction = scene.friction;
            let shapes: Vec<tier::BodyShape> = match &b.solid {
                Solid::Terrain(_) => {
                    table += 1;
                    vec![tier::BodyShape::new(tier::ShapeSource::terrain(table - 1))]
                }
                solid => solid
                    .parts()
                    .into_iter()
                    .map(|(form, at)| {
                        let mut shape = tier::BodyShape::new(match form {
                            Ok((radius, 0.)) => tier::Shape::Sphere { radius },
                            Ok((radius, half_height)) => tier::Shape::Capsule {
                                radius,
                                half_height,
                            },
                            Err(h) => tier::Shape::Box { half: vec3(h) },
                        });
                        shape.pose.translation = vec3(at);
                        shape
                    })
                    .collect(),
            };
            let e = tier::spawn_body(w, def, &shapes)?;
            if b.kind == Kind::Prescribed {
                script.movers[movers] = Mover {
                    body: Some(e),
                    from: scene.place(b),
                    step: [b.v[0] * DT, b.v[1] * DT, b.v[2] * DT],
                    axis: a,
                    turn: b.turn,
                    turn_step: b.spin * DT,
                };
                movers += 1;
            }
            ids.push(e);
        }
        *w.resource_mut::<Script>() = script;
        Ok(ids)
    });
    Ok((sim, ids.map_err(|e| format!("{e:?}"))?))
}

/// The scene of a seed: the draw, less each solid that would begin deeper
/// than the slop in one placed before it.
pub fn drawn(spatial: bool, seed: u64) -> Scene {
    let mut scene = super::scene::draw(spatial, seed);
    let mut i = 1;
    while i < scene.bodies.len() {
        let kept: Vec<Frame> = scene.bodies[..=i]
            .iter()
            .map(|b| frame(&first_pose(&scene, b)))
            .collect();
        let at = pieces(&scene, &kept);
        if scene.bodies.len() > 2
            && (0..i).any(|j| stand(&at[i], &at[j], [0.; 3], !spatial).1 > SLOP)
        {
            scene.bodies.remove(i);
        } else {
            i += 1;
        }
    }
    scene
}

/// What one published step left.
#[derive(Clone, Debug)]
pub struct Shot {
    pub poses: Vec<Pose>,
    pub frames: Vec<Frame>,
    /// Linear and angular velocity of each body.
    pub rates: Vec<(V, V)>,
    pub refusal: [u32; 5],
    pub clamps: u64,
    /// Pairs the step reported uncertified at an exhausted advance budget.
    pub uncertified: u32,
    accepted: u32,
}

pub struct Trace {
    pub ids: Vec<u32>,
    /// Mass and central inertia `xx, yy, zz, xy, xz, yz` of each body.
    pub masses: Vec<(f64, [f64; 6])>,
    pub shots: Vec<Shot>,
    pub reloads: bool,
    pub continues: bool,
    pub reruns: bool,
}

fn shot(sim: &Sim, ids: &[Entity]) -> Shot {
    let w = sim.world();
    let poses: Vec<Pose> = ids
        .iter()
        .map(|e| w.get::<Transform>(*e).unwrap().0)
        .collect();
    let script = *w.resource::<Script>();
    Shot {
        frames: poses.iter().map(frame).collect(),
        poses,
        rates: ids
            .iter()
            .map(|e| {
                let (v, s) = tier::rates(sim, *e);
                (wide(v), wide(s))
            })
            .collect(),
        refusal: script.refusal,
        clamps: w.resource::<tier::SolverDiagnostics>().clamped_ccd,
        uncertified: script.uncertified,
        accepted: script.accepted,
    }
}

pub fn frame(p: &Pose) -> Frame {
    let (t, q) = (p.translation, p.rotation);
    Frame::of([t.x, t.y, t.z], [q.x, q.y, q.z, q.w])
}

/// Step the scene, save and load it after the first tick, and run it again.
pub fn run(scene: &Scene) -> Result<Trace, String> {
    let (mut sim, ids) = build(scene)?;
    let masses = sim.edit(|w| {
        ids.iter()
            .map(|e| {
                let (m, i) = tier::mass(w, *e);
                (m as f64, i.map(|x| x as f64))
            })
            .collect()
    });
    let mut shots = vec![shot(&sim, &ids)];
    let (mut twin, mut reloads) = (None, true);
    for tick in 0..scene.ticks {
        sim.step(1);
        shots.push(shot(&sim, &ids));
        if tick == 0 {
            let bytes = sim.save();
            let loaded = Sim::load::<Drawn>(&bytes).map_err(|e| format!("load: {e:?}"))?;
            reloads = loaded.save() == bytes;
            twin = Some(loaded);
        }
    }
    let end = sim.save();
    let mut twin = twin.unwrap();
    twin.step(scene.ticks as u64 - 1);
    let (mut again, _) = build(scene)?;
    again.step(scene.ticks as u64);
    Ok(Trace {
        ids: ids.iter().map(|e| e.index).collect(),
        masses,
        shots,
        reloads,
        continues: twin.save() == end,
        reruns: again.save() == end,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Law {
    Depth,
    Through,
    Energy,
    RefusedWithin,
    AcceptedThrough,
    Squeezed,
    Held,
    Reload,
    Rerun,
    Sound,
    Domain,
    ThinOrSlop,
    DeepStart,
    Slow,
    Cap,
}

impl Law {
    pub const ALL: [Law; 15] = [
        Law::Depth,
        Law::Through,
        Law::Energy,
        Law::RefusedWithin,
        Law::AcceptedThrough,
        Law::Squeezed,
        Law::Held,
        Law::Reload,
        Law::Rerun,
        Law::Sound,
        Law::Domain,
        Law::ThinOrSlop,
        Law::DeepStart,
        Law::Cap,
        Law::Slow,
    ];
    /// The law as stated, and whether a break is a question the design
    /// leaves open instead of a failure.
    pub fn states(self) -> (&'static str, bool) {
        match self {
            Law::Depth => ("a pair with a swept body is no deeper than the larger of the contact slop and one spacing of its coordinates (or than it began, until it first comes within that) at a published step (D4: coarse coordinates)", false),
            Law::Through => ("between two published steps no piece's centre passes through a fixed or prescribed solid it sweeps against, or through the front of a chain or mesh face", false),
            Law::Energy => ("with no prescribed body moving, no gravity and no pair deeper than its resting depth, a step that clamps does not raise the kinetic energy by more than 3e-5 (1 + 2 E)", false),
            Law::RefusedWithin => ("a prescribed path that keeps a swept pair within its resting depth (D4: the lesser of the slop and the larger of the two inscribed radii, a terrain face's being zero), by one spacing of the coordinates where that exceeds the slop, is accepted", false),
            Law::AcceptedThrough => ("a prescribed path that drives a swept pair deeper than the slop and one coordinate spacing, and deeper than it began, is refused, unless the advance budget ended first and the step reports the pair uncertified (D4: an exhausted advance budget)", false),
            Law::Squeezed => ("a dynamic body refused as squeezed meets a prescribed body in the step that, carrying it, takes it onto another fixed or prescribed surface (D4: a clamp on a moving prescription attaches the body for the rest of the substep)", false),
            Law::Held => ("a swept body whose flight, less its closing motion on the fixed surfaces it touches, stays clear of every other solid travels that flight and keeps that velocity, unless one substep's travel rounds by more than the resting depth of a surface it touches (D4: extreme speed)", false),
            Law::Reload => ("a save taken after a step loads to the same bytes and continues to the same bytes", false),
            Law::Rerun => ("the same scene run again ends in the same bytes", false),
            Law::Sound => ("a step neither panics nor refuses for capacity, an invalid row or a reason D2 and D4 do not name", false),
            Law::Domain => ("a step refused for the swept domain names a body of the scene and a bound, and a value beyond it (D4: outside the inclusive domain return `SweepDomain`); a scene drawn outside the domain answers to this law, `Sound`, `Reload` and `Rerun` alone", false),
            Law::ThinOrSlop => ("question: a prescribed path deeper than the larger inscribed radius of two thin solids but within the slop is refused (D4 limits the depth to that radius; the guide says within contact slop)", true),
            Law::Slow => ("question: a step of at most four bodies takes more than a second (D4 bounds a substep's event loop in iterations and states no time)", true),
            Law::Cap => ("question: a swept body with clear space ahead is held or slowed when its advance budget ends, and travels with a budget of 256 (D4: `max_ccd_advances` clamps; it names no budget a clear path needs)", true),
            Law::DeepStart => ("question: a prescribed pair that begins deeper than the slop and goes no deeper is refused (D4 states no rule for a pair that begins too deep)", true),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub law: Law,
    pub tick: u32,
    /// The two bodies, by their place in the scene.
    pub pair: (usize, usize),
    pub value: f64,
    pub bound: f64,
    pub note: String,
}

fn pieces(scene: &Scene, frames: &[Frame]) -> Vec<Vec<Piece>> {
    scene
        .bodies
        .iter()
        .zip(frames)
        .map(|(b, f)| b.solid.pieces(f, scene.spatial))
        .collect()
}

/// Depth of a convex piece behind the front of a face it stands before: of
/// its material over the face and no further than the face's end, and of the
/// face's corners within it. Never more than the least move that parts them.
fn face_depth(p: &Piece, face: &Piece, planar: bool) -> f64 {
    if face.height(p.centre()) <= 0. {
        return f64::NEG_INFINITY;
    }
    match &p.form {
        Form::Round(..) => -gap(p, face, [0.; 3], planar).0,
        Form::Box(h) => {
            let mut deep = f64::NEG_INFINITY;
            for x in face.corners() {
                let within = -p.distance(x);
                if within > 0. {
                    deep = deep.max(within);
                }
            }
            for i in -1..=1 {
                for j in -1..=1 {
                    for k in if planar { 0..=0 } else { -1..=1 } {
                        let q =
                            p.at.place([i as f64 * h[0], j as f64 * h[1], k as f64 * h[2]]);
                        let under = -face.height(q);
                        if under <= 0. {
                            deep = deep.max(under);
                        } else if face.crossed(p.centre(), q) {
                            deep = deep.max(under.min(face.over(q)));
                        }
                    }
                }
            }
            deep
        }
        Form::Face(..) => f64::NEG_INFINITY,
    }
}

/// The depth of two bodies' material in each other, with `a` moved by
/// `flight`: as met from the front of a face, and as cut from either side.
fn stand(a: &[Piece], b: &[Piece], flight: V, planar: bool) -> (f64, f64) {
    let mut deep = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let moved = |p: &Piece| Piece {
        form: p.form.clone(),
        at: Frame {
            c: add(p.at.c, flight),
            r: p.at.r,
        },
    };
    for p in a {
        for q in b {
            let (front, either) = match (p.face(), q.face()) {
                (false, false) => {
                    let d = -gap(p, q, flight, planar).0;
                    (d, d)
                }
                (false, true) => (
                    face_depth(p, q, planar).max(face_depth(&moved(p), q, planar)),
                    -cut(p, q, flight),
                ),
                (true, false) => (
                    face_depth(q, p, planar).max(face_depth(q, &moved(p), planar)),
                    -cut(q, p, mul(flight, -1.)),
                ),
                _ => continue,
            };
            deep = (deep.0.max(front), deep.1.max(either));
        }
    }
    deep
}

/// Whether a piece of `a` went through `b` between two placements of each.
/// `straight` says the relative path of its centre is known to be straight;
/// otherwise only a centre that begins before a face and over it, and ends
/// behind it and over it, is taken to have gone through. A centre that
/// passes wholly through a solid, or wholly past a face with its inscribed
/// ball, and ends clear of it by more than the coordinates' spacing
/// `coarse`, has gone through at any resting depth.
fn through(
    (a0, a1): (&[Piece], &[Piece]),
    (b0, b1): (&[Piece], &[Piece]),
    straight: bool,
    (band, coarse): (f64, f64),
) -> Option<f64> {
    let mut worst = None;
    for (p0, p1) in a0.iter().zip(a1) {
        if p0.face() {
            continue;
        }
        for (q0, q1) in b0.iter().zip(b1) {
            if q0.at.r != q1.at.r {
                continue;
            }
            let moved = sub(q1.at.c, q0.at.c);
            let end = sub(p1.centre(), moved);
            let (c0, c1) = (p0.centre(), end);
            let inside = if q0.face() {
                let over = straight || (q0.over(c0) >= 0. && q0.over(c1) >= 0.);
                (over && q0.crossed(c0, c1)).then(|| {
                    let behind = -q0.height(c1);
                    (p0.inradius() + behind, behind > p0.inradius() + coarse)
                })
            } else if straight && q0.distance(c0) > 0. && q0.distance(c1) > 0. {
                let mut least = f64::INFINITY;
                // The distance to a convex piece is convex along the chord.
                let (mut lo, mut hi) = (0., 1.);
                for _ in 0..60 {
                    let (x, y) = (lo + (hi - lo) / 3., hi - (hi - lo) / 3.);
                    let at = |s: f64| q0.distance(add(c0, mul(sub(c1, c0), s)));
                    let (fx, fy) = (at(x), at(y));
                    least = least.min(fx).min(fy);
                    if fx < fy {
                        hi = y
                    } else {
                        lo = x
                    }
                }
                let whole = least < -0.5 * q0.inradius() && q0.distance(c1) > coarse;
                (least < -1e-7).then(|| (p0.inradius() - least, whole))
            } else {
                None
            };
            if let Some((d, _)) = inside.filter(|(d, whole)| *whole || *d > band + 1e-6) {
                worst = Some(d.max(worst.unwrap_or(0.)));
            }
        }
    }
    worst
}

/// The depth a pair may rest at: the least of the slop and each solid's
/// inscribed radius, and zero on a planar chain.
fn resting(a: &[Piece], b: &[Piece], spatial: bool) -> f64 {
    a.iter().chain(b).fold(SLOP, |m, p| {
        if p.face() && spatial {
            m
        } else {
            m.min(p.inradius())
        }
    })
}

/// The depth two required trajectories may meet at (D4, incompatible
/// prescribed paths): the lesser of the slop and the larger of the two
/// solids' inscribed radii, a terrain face's being zero.
fn required_resting(a: &[Piece], b: &[Piece]) -> f64 {
    let radius = |s: &[Piece]| {
        s.iter().fold(f64::MAX, |m, p| {
            m.min(if p.face() { 0. } else { p.inradius() })
        })
    };
    SLOP.min(radius(a).max(radius(b)))
}

/// Whether some pair of the scene stands deeper than the slop in these frames.
pub fn deep(scene: &Scene, frames: &[Frame]) -> bool {
    let at = pieces(scene, frames);
    let n = at.len();
    (0..n)
        .any(|i| (i + 1..n).any(|j| stand(&at[i], &at[j], [0.; 3], !scene.spatial).1 > SLOP + 1e-7))
}

fn energy(scene: &Scene, trace: &Trace, shot: &Shot) -> f64 {
    let mut total = 0.;
    for (i, b) in scene.bodies.iter().enumerate() {
        if b.kind != Kind::Dynamic {
            continue;
        }
        let (m, inertia) = trace.masses[i];
        let (v, w) = shot.rates[i];
        let r = shot.frames[i].r;
        let l = [dot(r[0], w), dot(r[1], w), dot(r[2], w)];
        let [xx, yy, zz, xy, xz, yz] = inertia;
        let turning = xx * l[0] * l[0]
            + yy * l[1] * l[1]
            + zz * l[2] * l[2]
            + 2. * (xy * l[0] * l[1] + xz * l[0] * l[2] + yz * l[1] * l[2]);
        total += 0.5 * (m * dot(v, v) + turning);
    }
    total
}

/// The pose a prescribed body is given for the step after `shot`.
fn aim(scene: &Scene, i: usize, shot: &Shot) -> Pose {
    let b = &scene.bodies[i];
    if b.kind != Kind::Prescribed {
        return shot.poses[i];
    }
    let mover = Mover {
        body: None,
        from: scene.place(b),
        step: [b.v[0] * DT, b.v[1] * DT, b.v[2] * DT],
        axis: b.axis(),
        turn: b.turn,
        turn_step: b.spin * DT,
    };
    target(&mover, (shot.accepted + 1) as f32)
}

/// The frame part of the way from one pose to its target: the translation
/// and the rotation each taken in proportion.
fn between(from: &Pose, to: &Pose, part: f64) -> Frame {
    let (f, t) = (frame(from), frame(to));
    let c = add(f.c, mul(sub(t.c, f.c), part));
    if f.r == t.r {
        return Frame { c, r: f.r };
    }
    let (q0, q1) = (from.rotation, to.rotation);
    // A quaternion and its negation are one rotation: take the near one.
    let near = if q0.x * q1.x + q0.y * q1.y + q0.z * q1.z + q0.w * q1.w < 0. {
        -1.
    } else {
        1.
    };
    let mix = |a: f32, b: f32| (a as f64 + ((near * b) as f64 - a as f64) * part) as f32;
    let q = [
        mix(q0.x, q1.x),
        mix(q0.y, q1.y),
        mix(q0.z, q1.z),
        mix(q0.w, q1.w),
    ];
    Frame {
        c,
        r: Frame::of([0.; 3], q).r,
    }
}

/// The binary32 spacing of the coordinates bodies are placed at in a step.
/// Where it exceeds the slop the laws' depths are relative to it (D4: coarse
/// coordinates). It reads the placed coordinates alone: one world written
/// about two origins is placed alike and judged alike.
fn spacing(at: impl IntoIterator<Item = Vec3>) -> f64 {
    let far = at
        .into_iter()
        .fold(1f32, |m, t| m.max(t.x.abs()).max(t.y.abs()).max(t.z.abs()));
    (f32::from_bits(far.to_bits() + 1) - far) as f64
}

/// The spacing of these bodies' coordinates at either end of the step that
/// published shot `s`.
fn spacing_of(trace: &Trace, s: usize, bodies: &[usize]) -> f64 {
    let shots = &trace.shots[s.saturating_sub(1)..=s];
    spacing(
        shots
            .iter()
            .flat_map(|x| bodies.iter().map(|&i| x.poses[i].translation)),
    )
}

/// The prescribed pairs of each step, by the place of the shot it published.
type Pairs = Vec<BTreeSet<(usize, usize)>>;

/// Spend each step's report on the prescribed pairs that step asks it to
/// excuse, in pair order, as many as it counts and no others. At a budget
/// of zero a pair once excused stays so while it overlaps: no later step
/// can certify it.
fn excuse(scene: &Scene, trace: &Trace, asked: &Pairs) -> Pairs {
    let mut out = vec![BTreeSet::new(); asked.len()];
    let mut kept = BTreeSet::new();
    for s in 1..asked.len() {
        let at = pieces(scene, &trace.shots[s - 1].frames);
        kept.retain(|&(i, j): &(usize, usize)| {
            scene.advances == 0 && stand(&at[i], &at[j], [0.; 3], !scene.spatial).1 > 0.
        });
        let count = trace.shots[s].uncertified as usize;
        let fresh: Vec<_> = asked[s].difference(&kept).take(count).copied().collect();
        out[s] = asked[s].intersection(&kept).copied().chain(fresh).collect();
        kept.extend(out[s].iter().copied());
    }
    out
}

/// How far the certificate rounds one substep `h` of a body's travel along a
/// unit normal (D4: extreme speed): over the axes it moves along, `2^-22` of
/// its coordinate and `2^-20` of its travel.
fn rounding(p: Vec3, v: V, n: V, h: f64) -> f64 {
    let p = [p.x, p.y, p.z];
    (0..3)
        .filter(|&i| v[i] != 0.)
        .map(|i| n[i].abs() * (p[i].abs() as f64 / 4_194_304. + v[i].abs() * h / 1_048_576.))
        .sum()
}

/// Judge a trace: at most one finding a law, the worst. A step's report of
/// uncertified pairs excuses as many of that step's prescribed pairs as it
/// counts (D4: an exhausted advance budget).
pub fn judge(scene: &Scene, trace: &Trace) -> Vec<Finding> {
    let asked = judged(scene, trace, None).1;
    judged(scene, trace, Some(&excuse(scene, trace, &asked))).0
}

/// The findings, with the prescribed pairs each step asked a report to
/// excuse; with no pairs excused the first time.
fn judged(scene: &Scene, trace: &Trace, excused: Option<&Pairs>) -> (Vec<Finding>, Pairs) {
    let planar = !scene.spatial;
    let n = scene.bodies.len();
    let mut out: Vec<Finding> = Vec::new();
    let mut find =
        |law: Law, tick: usize, pair: (usize, usize), value: f64, bound: f64, note: &str| {
            let f = Finding {
                law,
                tick: tick as u32,
                pair,
                value,
                bound,
                note: note.into(),
            };
            match out.iter_mut().find(|o| o.law == law) {
                Some(old) if (old.value - old.bound).abs() >= (value - bound).abs() => {}
                Some(old) => *old = f,
                None => out.push(f),
            }
        };
    if !trace.reloads {
        find(
            Law::Reload,
            1,
            (0, 0),
            1.,
            0.,
            "a loaded save saves other bytes",
        );
    }
    if !trace.continues {
        find(
            Law::Reload,
            1,
            (0, 0),
            2.,
            0.,
            "a loaded save continues to other bytes",
        );
    }
    if !trace.reruns {
        find(Law::Rerun, 0, (0, 0), 1., 0., "");
    }
    let placed: Vec<Vec<Vec<Piece>>> = trace
        .shots
        .iter()
        .map(|s| pieces(scene, &s.frames))
        .collect();
    let swept = |i: usize, j: usize| scene.bodies[i].swept || scene.bodies[j].swept;
    // A prescribed pair the step's report excuses: lawful at a budget of
    // zero, and at a larger budget asked again by `shrink::check`.
    let asked = RefCell::new(vec![BTreeSet::new(); trace.shots.len()]);
    let uncertified = |s: usize, i: usize, j: usize| {
        let kinds = [i, j].map(|x| scene.bodies[x].kind);
        if kinds.contains(&Kind::Dynamic) || !kinds.contains(&Kind::Prescribed) {
            return None;
        }
        let pair = (i.min(j), i.max(j));
        asked.borrow_mut()[s].insert(pair);
        let excused = excused.is_some_and(|e| e[s].contains(&pair));
        excused.then_some(scene.advances == 0)
    };
    let mut allowed = vec![SLOP; n * n];
    let mut last = vec![0f64; n * n];
    let mut deepest = vec![0f64; trace.shots.len()];
    for (s, at) in placed.iter().enumerate() {
        for i in 0..n {
            for j in i + 1..n {
                let coarse = spacing_of(trace, s, &[i, j]);
                let band = SLOP.max(coarse);
                let (d, either) = stand(&at[i], &at[j], [0.; 3], planar);
                // A pair deeper than the slop is pushed out, at any spacing.
                deepest[s] = deepest[s].max(either - resting(&at[i], &at[j], scene.spatial));
                if !swept(i, j) {
                    continue;
                }
                let limit = &mut allowed[i * n + j];
                if s == 0 {
                    *limit = d.max(band);
                } else if d > *limit + 1e-7 {
                    match uncertified(s, i, j) {
                        Some(true) => *limit = d,
                        Some(false) => find(Law::Depth, s, (i, j), d, *limit, "uncertified"),
                        None => find(Law::Depth, s, (i, j), d, *limit, ""),
                    }
                }
                if d <= band {
                    *limit = band;
                }
                if s > 0 && last[i * n + j] <= band + 1e-7 {
                    for (a, b) in [(i, j), (j, i)] {
                        if scene.bodies[b].kind == Kind::Dynamic {
                            // Its path within the step is not known to be straight.
                            continue;
                        }
                        // A body that travelled its free flight went straight.
                        let (from, to) = (&trace.shots[s - 1], &trace.shots[s]);
                        let free = mul(from.rates[a].0, DT as f64);
                        let off = len(sub(sub(to.frames[a].c, from.frames[a].c), free));
                        let straight = scene.bodies[a].kind != Kind::Dynamic
                            || off <= 1e-3 * len(free) + 1e-6 + 2. * spacing_of(trace, s, &[a]);
                        let ends = |x: usize| (&placed[s - 1][x][..], &at[x][..]);
                        let bands = (band, coarse);
                        if let Some(d) = through(ends(a), ends(b), straight, bands) {
                            match uncertified(s, a, b) {
                                Some(true) => {}
                                Some(false) => {
                                    find(Law::Through, s, (a, b), d, band, "uncertified")
                                }
                                None => find(Law::Through, s, (a, b), d, band, ""),
                            }
                        }
                    }
                }
                last[i * n + j] = either;
            }
        }
    }
    for k in 0..trace.shots.len() - 1 {
        let (before, after) = (&trace.shots[k], &trace.shots[k + 1]);
        let code = after.refusal;
        if code[0] >= 3 && code[0] != 5 {
            find(
                Law::Sound,
                k + 1,
                (0, 0),
                code[0] as f64,
                0.,
                "refused for capacity or an invalid row",
            );
        }
        if code[0] == 5 {
            let value = f64::from_bits(((code[3] as u64) << 32) | code[4] as u64);
            let beyond = match code[2] {
                0 => value > MOST_RATE,
                1 => value > MOST_COORDINATE,
                2 => value > MOST_SUPPORT,
                3 => value < LEAST_RADIUS,
                _ => false,
            };
            let body = trace.ids.iter().position(|id| *id == code[1]);
            if !beyond || body.is_none() {
                let at = body.unwrap_or(n);
                let note = if body.is_none() {
                    "names no body of the scene"
                } else {
                    "names a value within its bound"
                };
                find(Law::Domain, k + 1, (at, at), value, code[2] as f64, note);
            }
        }
        let prescribed_moves = scene
            .bodies
            .iter()
            .any(|b| b.kind == Kind::Prescribed && b.moving());
        if code[0] == 0 && after.clamps > before.clamps && !prescribed_moves && deepest[k] <= 1e-7 {
            let (e0, e1) = (energy(scene, trace, before), energy(scene, trace, after));
            if e1 > e0 + 3e-5 * (1. + 2. * e0) {
                find(Law::Energy, k + 1, (0, 0), e1, e0, "");
            }
        }
        let aims: Vec<Pose> = (0..n).map(|i| aim(scene, i, before)).collect();
        // The spacing of bodies' coordinates over the step and their aims.
        let coarse_of = |of: &[usize]| {
            let aimed = spacing(of.iter().map(|&i| aims[i].translation));
            spacing_of(trace, k + 1, of).max(aimed)
        };
        let flight = |i: usize| sub(frame(&aims[i]).c, before.frames[i].c);
        let turns = |i: usize| frame(&aims[i]).r != before.frames[i].r;
        let named = |i: usize, j: usize| {
            let (a, b) = (trace.ids[i], trace.ids[j]);
            (code[1], code[2]) == (a.min(b), a.max(b))
        };
        // Prescribed paths, sampled along the step.
        for i in 0..n {
            for j in i + 1..n {
                let (a, b) = (&scene.bodies[i], &scene.bodies[j]);
                let coarse = coarse_of(&[i, j]);
                let band = SLOP.max(coarse);
                let moves = len(flight(i)) > 0. || len(flight(j)) > 0. || turns(i) || turns(j);
                if a.kind == Kind::Dynamic || b.kind == Kind::Dynamic || !swept(i, j) || !moves {
                    continue;
                }
                let part = |u: f64| {
                    let pa = a
                        .solid
                        .pieces(&between(&before.poses[i], &aims[i], u), scene.spatial);
                    let pb = b
                        .solid
                        .pieces(&between(&before.poses[j], &aims[j], u), scene.spatial);
                    (pa, pb)
                };
                let (pa, pb) = part(0.);
                let relative = sub(flight(i), flight(j));
                let first = stand(&pa, &pb, [0.; 3], planar);
                let mut most = first;
                let mut worse = |d: (f64, f64)| most = (most.0.max(d.0), most.1.max(d.1));
                if turns(i) || turns(j) {
                    if len(relative) > 0.5 {
                        // Too far a step to sample a turning pair.
                        continue;
                    }
                    let mut last = part(0.);
                    for u in 1..=32 {
                        let next = part(u as f64 / 32.);
                        worse(stand(&next.0, &next.1, [0.; 3], planar));
                        for (x0, x1, y0, y1) in [
                            (&last.0, &next.0, &last.1, &next.1),
                            (&last.1, &next.1, &last.0, &next.0),
                        ] {
                            let d = through((x0, x1), (y0, y1), true, (band, coarse));
                            let d = d.unwrap_or(f64::NEG_INFINITY);
                            worse((d, d));
                        }
                        last = next;
                    }
                } else {
                    worse(stand(&pa, &pb, relative, planar));
                    let (ea, eb) = part(1.);
                    for (x0, x1, y0, y1) in [(&pa, &ea, &pb, &eb), (&pb, &eb, &pa, &ea)] {
                        let d = through((x0, x1), (y0, y1), true, (band, coarse));
                        worse((
                            d.unwrap_or(f64::NEG_INFINITY),
                            d.unwrap_or(f64::NEG_INFINITY),
                        ));
                    }
                }
                let thin = required_resting(&pa, &pb);
                if code[0] == 1 && named(i, j) {
                    // A path that goes deeper and ends at a bound within
                    // rounding is neither kept nor broken by it.
                    let no_deeper = most.1 <= first.1 + 1e-7;
                    let under = |bound: f64| {
                        if no_deeper {
                            most.1 <= bound + 1e-7
                        } else {
                            most.1 <= bound * 0.999 - 1e-6
                        }
                    };
                    // Within one coarse spacing of the resting depth the
                    // coordinates cannot tell (D4: coarse coordinates).
                    let margin = if coarse > SLOP { coarse } else { 0. };
                    if under(thin - margin) {
                        let note = if most.1 < -1e-4 {
                            "the path stays apart"
                        } else if no_deeper {
                            "the path touches and goes no deeper"
                        } else {
                            "the path closes within the resting depth"
                        };
                        find(Law::RefusedWithin, k + 1, (i, j), most.1, thin, note);
                    } else if most.1 <= thin.max(margin) + 1e-7 {
                        // At the resting depth within rounding.
                    } else if under(band) {
                        find(Law::ThinOrSlop, k + 1, (i, j), most.1, thin, "");
                    } else if no_deeper {
                        find(Law::DeepStart, k + 1, (i, j), most.1, band, "");
                    }
                } else if code[0] == 0 && most.0 > first.0.max(band) + 1e-4 {
                    let note = match uncertified(k + 1, i, j) {
                        Some(true) => continue,
                        Some(false) => "uncertified",
                        None => "",
                    };
                    let bound = first.0.max(band);
                    find(Law::AcceptedThrough, k + 1, (i, j), most.0, bound, note);
                }
            }
        }
        // A squeeze (D4): a prescribed body the dynamic one meets attaches it
        // for the rest of the substep, and carried so it meets another
        // fixed or prescribed surface.
        if code[0] == 2 {
            for x in 0..n {
                let named = [code[1], code[2]].contains(&trace.ids[x]);
                if scene.bodies[x].kind != Kind::Dynamic || !named {
                    continue;
                }
                // Whether the body, first moved by `from`, comes within the
                // band of `j` moving by `by` relative to it.
                let meets_from = |j: usize, from: V, by: V| {
                    placed[k][x].iter().any(|p| {
                        let p = Piece {
                            form: p.form.clone(),
                            at: Frame {
                                c: add(p.at.c, from),
                                r: p.at.r,
                            },
                        };
                        let band = SLOP.max(coarse_of(&[x, j]));
                        placed[k][j]
                            .iter()
                            .any(|q| gap(&p, q, by, planar).0 <= band + 1e-4)
                    })
                };
                let meets = |j: usize, by: V| meets_from(j, [0.; 3], by);
                // A turning prescribed body, which can carry it by its turn
                // alone, a mobile neighbour, or a pair that begins deeper
                // than the slop is outside the law.
                let turning = (0..n).any(|j| scene.bodies[j].kind == Kind::Prescribed && turns(j));
                let plain = !turning
                    && (0..n).filter(|j| *j != x).all(|j| {
                        let near = meets(j, mul(flight(j), -1.));
                        let still = scene.bodies[j].kind != Kind::Dynamic && !turns(j);
                        let shallow = placed[k][x].iter().all(|p| {
                            placed[k][j]
                                .iter()
                                .all(|q| gap(p, q, [0.; 3], planar).0 >= -SLOP - 1e-7)
                        });
                        !near || still && shallow
                    });
                // Its own flight takes it toward a carrier, or a surface stops
                // it and the carrier reaches it; carried, either path may
                // reach a surface.
                let own = mul(before.rates[x].0, DT as f64);
                let pressed = |c: usize| {
                    let reach = [sub(own, flight(c)), mul(flight(c), -1.)];
                    scene.bodies[c].kind == Kind::Prescribed && reach.iter().any(|by| meets(c, *by))
                };
                // The part of the step after which its own flight first
                // meets a carrier: from there the carrier takes it.
                let land = |c: usize| {
                    let by = sub(own, flight(c));
                    meets(c, by).then(|| {
                        let (mut lo, mut hi) = (0., 1.);
                        for _ in 0..30 {
                            let mid = 0.5 * (lo + hi);
                            if meets(c, mul(by, mid)) {
                                hi = mid
                            } else {
                                lo = mid
                            }
                        }
                        hi
                    })
                };
                let onto = |c: usize, j: usize| {
                    let carried = [flight(c), add(own, flight(c))];
                    let ridden = |s: f64| {
                        let from = sub(mul(own, s), mul(flight(j), s));
                        meets_from(j, from, mul(sub(flight(c), flight(j)), 1. - s))
                    };
                    j != c
                        && scene.bodies[j].kind != Kind::Dynamic
                        && (carried.iter().any(|by| meets(j, sub(*by, flight(j))))
                            || land(c).is_some_and(ridden))
                };
                let carried = (0..n)
                    .filter(|c| *c != x && pressed(*c))
                    .any(|c| (0..n).filter(|j| *j != x).any(|j| onto(c, j)));
                if plain && !carried {
                    let other =
                        (0..n).find(|j| *j != x && [code[1], code[2]].contains(&trace.ids[*j]));
                    let note = "carried onto no surface";
                    find(Law::Squeezed, k + 1, (x, other.unwrap_or(x)), 1., 0., note);
                }
            }
        }
        if code[0] != 0 {
            continue;
        }
        // Clear space ahead.
        let quiet = |j: usize| before.rates[j] == ([0.; 3], [0.; 3]);
        'body: for a in 0..n {
            let body = &scene.bodies[a];
            let ball = matches!(body.solid, Solid::Round(_));
            let spins = if body.kind == Kind::Dynamic {
                len(before.rates[a].1) > 0.
            } else {
                turns(a)
            };
            if !body.swept || body.kind == Kind::Fixed || (spins && !ball) {
                continue;
            }
            let v = if body.kind == Kind::Dynamic {
                before.rates[a].0
            } else {
                mul(flight(a), 60.)
            };
            let mut planes = Vec::new();
            let mut touching = Vec::new();
            let coarse = coarse_of(&[a]);
            for j in (0..n).filter(|j| *j != a) {
                let band = SLOP.max(coarse_of(&[a, j]));
                let other = &scene.bodies[j];
                if (other.kind == Kind::Dynamic && !quiet(j)) || turns(j) {
                    continue 'body;
                }
                for (pi, p) in placed[k][a].iter().enumerate() {
                    for (qi, q) in placed[k][j].iter().enumerate() {
                        let (g, normal) = gap(p, q, [0.; 3], planar);
                        if g >= 2. * band {
                            continue;
                        }
                        if g < -SLOP - 1e-7 || (q.face() && cut(p, q, [0.; 3]) < -SLOP - 1e-7) {
                            // It begins deeper than the slop: outside the law.
                            continue 'body;
                        }
                        let rests = other.kind == Kind::Fixed || len(flight(j)) == 0.;
                        if g > band + 1e-4 || !rests || other.kind == Kind::Dynamic {
                            continue 'body;
                        }
                        planes.push((normal, 0.));
                        touching.push((j, pi, qi, g));
                    }
                }
            }
            // Where one substep's travel rounds by more than the resting depth
            // of a surface it touches, a hold is lawful (D4: extreme speed).
            let h = DT as f64 / scene.substeps as f64;
            let at = before.poses[a].translation;
            if touching.iter().zip(&planes).any(|(t, (m, _))| {
                let rest = resting(&placed[k][a], &placed[k][t.0], scene.spatial);
                let rest = rest.max(coarse_of(&[a, t.0]));
                rounding(at, v, *m, h) > rest
            }) {
                continue;
            }
            let u = if body.kind == Kind::Dynamic {
                match project(v, &planes, 0.) {
                    Some(u) => u,
                    None => continue,
                }
            } else if planes.iter().all(|(m, _)| dot(v, *m) >= -1e-9 * len(v)) {
                v
            } else {
                continue;
            };
            let way = mul(u, DT as f64);
            if len(way) < 1e-3 || len(way) < 4. * coarse || len(u) < 1e-5 * len(v) {
                // Nothing to travel, or a flight a rounded normal alone leaves.
                continue;
            }
            for j in (0..n).filter(|j| *j != a) {
                let band = SLOP.max(coarse_of(&[a, j]));
                let relative = sub(way, flight(j));
                for (pi, p) in placed[k][a].iter().enumerate() {
                    for (qi, q) in placed[k][j].iter().enumerate() {
                        let least = gap(p, q, relative, planar).0;
                        let start = touching.iter().find(|t| (t.0, t.1, t.2) == (j, pi, qi));
                        let clear = match start {
                            Some(t) => least >= t.3 - 1e-4,
                            None => least >= 2. * band,
                        };
                        if !clear {
                            continue 'body;
                        }
                    }
                }
            }
            let went = sub(after.frames[a].c, before.frames[a].c);
            let rub = scene.friction as f64 * 2. * len(sub(v, u));
            let short = len(sub(went, way));
            let room = 0.01 + 0.02 * len(way) + 2. * coarse + (rub + len(sub(v, u))) * DT as f64;
            let lost = len(sub(after.rates[a].0, u));
            // A body resting on a surface answers to the soft solve as well:
            // there only the loss of half its speed counts.
            let part = if planes.is_empty() { 0.02 } else { 0.5 };
            let slowed = body.kind == Kind::Dynamic && lost > 0.02 + part * len(u) + rub;
            let note = match (planes.len(), short > room) {
                (0, true) => "short of a free flight",
                (0, false) => "slowed in a free flight",
                (1, true) => "short along one surface",
                (1, false) => "slowed along one surface",
                (_, true) => "short along several surfaces",
                (_, false) => "slowed along several surfaces",
            };
            if short > room {
                find(Law::Held, k + 1, (a, a), len(went), len(way), note);
            } else if slowed {
                find(
                    Law::Held,
                    k + 1,
                    (a, a),
                    len(after.rates[a].0),
                    len(u),
                    note,
                );
            }
        }
    }
    if scene.outside {
        out.retain(|f| matches!(f.law, Law::Sound | Law::Domain | Law::Reload | Law::Rerun));
    }
    (out, asked.into_inner())
}
