#[path = "../common/mod.rs"]
mod common;
use common::*;
type Metas = ManifoldMetas2D;
type Velocity = Velocity2D;
type Mass = MassProps2D;
type Joint = Joint2D;
type Tier = Physics2D;
const PLANAR: bool = true;

fn mass_centre(w: &mut World, e: Entity, v: Vec3) {
    let mut m = *w.require::<MassProps2D>(e);
    m.local_centre = [v.x, v.y];
    set(w, e, m);
}
fn motion(w: &mut World, e: Entity, v: Vec3, spin: Vec3) {
    set(
        w,
        e,
        Velocity2D {
            linear: [v.x, v.y],
            angular: spin.z,
            ..Default::default()
        },
    );
}
fn terrain(_: &mut World, _: Entity, _: f32, _: f32, _: bool) {
    unreachable!()
}
#[path = "../../../core/tests/shared/sweep_families.rs"]
mod generated;

#[path = "../../../core/tests/shared/compound_hold.rs"]
mod compound_hold;

fn hull_table(w: &mut World, h: Vec3) {
    use exact_game_math::Vec2;
    let triangle = vec![
        Vec2::new(-h.x, -h.y),
        Vec2::new(h.x, -h.y),
        Vec2::new(0., h.y),
    ];
    w.insert_resource(Shapes2D::seal(vec![triangle], vec![]).unwrap());
}

fn install_hull(w: &mut World, e: Entity, h: Vec3) {
    hull_table(w, h);
    w.insert(
        e,
        ShapeRef {
            table_kind: 1,
            ordinal: 0,
        },
    );
}

fn spin_value(v: &Velocity) -> f32 {
    v.angular
}
fn vertical_segment(w: &mut World, e: Entity) {
    let points = [0.01, 0.05, 2., 2.5].map(|y| exact_game_math::Vec2::new(0., y));
    w.insert_resource(Shapes2D::seal(vec![], vec![points.to_vec()]).unwrap());
    w.insert(
        e,
        ShapeRef {
            table_kind: 2,
            ordinal: 0,
        },
    );
}
fn chain(w: &mut World, e: Entity, width: f32) {
    let vertices = [-2., -1., 0., 1., 2.].map(|x| exact_game_math::Vec2::new(x * width, 0.));
    w.insert_resource(Shapes2D::seal(vec![], vec![vertices.to_vec()]).unwrap());
    w.insert(
        e,
        ShapeRef {
            table_kind: 2,
            ordinal: 0,
        },
    );
}
#[test]
#[ignore = "run by the sweep replay"]
fn chain_regions() {
    generated::chain_cases()
}

#[path = "../../../core/tests/shared/clamp_law.rs"]
mod clamp_law;

fn vector(v: crate::V) -> [f64; 3] {
    [v.x.into(), v.y.into(), 0.]
}

#[test]
fn clamp_law_planar_spin() {
    let mut successive = [0; 4];
    for (kind, count) in successive.iter_mut().enumerate() {
        for spin in [-20., 3., 14.] {
            let mut sim = scene();
            let e = sim.edit(|w| {
                clamp_law::setup(w);
                let (shape, height) = match kind {
                    0 => (circle(0.125), 0.125),
                    1 => (block(1., 0.04), 0.04),
                    2 => (
                        Shape::Capsule {
                            radius: 0.1,
                            half_height: 0.4,
                        },
                        0.5,
                    ),
                    _ => (circle(0.15), 0.15),
                };
                let mut def = BodyDef::new(
                    Motion::Dynamic,
                    Pose {
                        translation: Vec3::Y * (height + 0.006),
                        ..Pose::IDENTITY
                    },
                );
                def.mass = BodyMass::Density(1.);
                def.swept = true;
                def.material = Material {
                    friction: 0.,
                    restitution: 0.,
                };
                let mut shapes = vec![BodyShape::new(shape)];
                if kind == 3 {
                    shapes[0].pose.translation.x = 0.4;
                    shapes.push(shapes[0]);
                    shapes[1].pose.translation.x = -0.4;
                }
                let e = spawn_body(w, def, &shapes).unwrap();
                floor(w);
                let side = [0.125, 1., 0.1, 0.55][kind] + 0.08 + 0.015;
                let other = body(
                    w,
                    side,
                    height + 0.006,
                    if spin < 0. { 2 } else { 0 },
                    circle(0.08),
                );
                w.insert(
                    other,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
                if spin < 0. {
                    motion(w, other, -Vec3::X * 0.5, Vec3::ZERO);
                }
                motion(w, e, Vec3::new(2., -5., 0.), Vec3::Z * spin);
                e
            });
            sim.step(1);
            let (_, energy, change, planes) = clamp_law::measure(&mut sim);
            assert!(
                energy <= 1. && change <= 1.,
                "shape {kind} energy {energy} velocity {change}"
            );
            *count += usize::from(planes >= 2.);
            let rows = clamp_law::samples(&mut sim);
            assert!(!rows.is_empty(), "shape {kind}");
            for (_, before, after) in rows {
                let Some(i) = before
                    .iter()
                    .position(|b| b.id.index == e.index && b.dynamic())
                else {
                    continue;
                };
                let w = if kind == 0 { before[i].spin } else { 0. };
                assert_eq!(after[i].spin, w);
            }
        }
    }
    assert!(successive.into_iter().all(|v| v > 0), "{successive:?}");
}

/// The bar touches beneath the ball. At the first point of contact its linear
/// velocity opens the gap; spin swings the face back into the ball during drift.
#[test]
fn a_separating_touch_cannot_certify_the_remaining_turn() {
    let h = 1. / 60.;
    let y = 32768.;
    let mut sim = scene();
    let (bar, ball) = sim.edit(|w| {
        no_gravity(w);
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.substeps = 1;
        c.contact_hertz = 12.;
        drop(c);
        let bar = body(w, 0., y, 2, block(0.5, 0.03125));
        let ball = body(w, 0., y + 0.09375, 0, circle(0.0625));
        select_sweep(w, bar, true);
        set(
            w,
            bar,
            Velocity2D {
                linear: [0., -0.25],
                angular: 26.75,
                ..Default::default()
            },
        );
        (bar, ball)
    });
    let gap = |p: Pose| {
        let q = p.rotation;
        let (w, z) = (f64::from(q.w), f64::from(q.z));
        let cos = (w * w - z * z) / (w * w + z * z);
        let sin = 2. * w * z / (w * w + z * z);
        let d = f64::from(y + 0.09375) - f64::from(p.translation.y);
        assert!((d * sin).abs() < 0.5);
        (d * cos).abs() - 0.03125 - 0.0625
    };
    sim.edit(|w| {
        let key = w.capability::<Physics2D>().key;
        let mut d = crate::Derived::default();
        d.refresh(w, &key, &mut Vec::new(), false).unwrap();
        let bodies = [bar, ball].map(|e| d.get(e.index).unwrap().body);
        let mut free = bodies[0];
        free.drift(h).unwrap();
        assert!(gap(free.pose) < -0.0055);
        let t = crate::ccd::certify_on(
            &d,
            bodies,
            (bar, ball),
            h,
            false,
            crate::ccd::Support::Manifold,
        )
        .unwrap()
        .map_or(h, |c| c.0);
        assert!(
            t < h,
            "certified the whole turn, final gap {}",
            gap(free.pose)
        );
    });
    sim.step(1);
    assert!(gap(sim.world().require::<Transform>(bar).0) >= -f64::from(0.005f32));
}

#[test]
fn clamp_law_three_planar_supports_in_one_substep() {
    use exact_game_math::Quat;
    for angle in [0.55f32, 0.7, 0.85] {
        let mut sim = scene();
        sim.edit(|w| {
            clamp_law::setup(w);
            let ball = body(w, 0., 0., 2, circle(0.125));
            select_sweep(w, ball, true);
            motion(w, ball, Vec3::new(4., 4., 0.), Vec3::ZERO);
            for (theta, gap) in [(0., 0.006), (angle, 0.014), (std::f32::consts::PI, 0.006)] {
                let q = Quat::from_axis_angle(Vec3::Z, theta);
                let centre = q.rotate(Vec3::X) * (0.175 + gap);
                let wall = body(w, centre.x, centre.y, 0, block(0.05, 1.));
                w.insert(
                    wall,
                    Transform(Pose {
                        translation: centre,
                        rotation: q,
                        ..Pose::IDENTITY
                    }),
                );
                w.insert(
                    wall,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
            }
        });
        sim.step(1);
        let (count, energy, change, planes) = clamp_law::measure(&mut sim);
        assert!(
            count >= 3 && planes >= 3. && energy <= 1. && change <= 1.,
            "angle {angle}: {count} {planes} {energy} {change}"
        );
    }
}
