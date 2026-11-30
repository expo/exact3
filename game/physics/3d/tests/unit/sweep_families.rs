#[path = "../common/mod.rs"]
mod common;
#[path = "../common/field.rs"]
mod field;
use common::*;
type Metas = ManifoldMetas3D;
type Velocity = Velocity3D;
type Mass = MassProps3D;
type Joint = Joint3D;
type Tier = Physics3D;
const PLANAR: bool = false;

fn mass_centre(w: &mut World, e: Entity, v: Vec3) {
    let mut m = *w.require::<MassProps3D>(e);
    m.local_centre = [v.x, v.y, v.z];
    set(w, e, m);
}
fn motion(w: &mut World, e: Entity, v: Vec3, spin: Vec3) {
    set(
        w,
        e,
        Velocity3D {
            linear: [v.x, v.y, v.z],
            angular: [spin.x, spin.y, spin.z],
            ..Default::default()
        },
    );
}
fn terrain(w: &mut World, e: Entity, length: f32, width: f32, split: bool) {
    let mut vertices = vec![
        Vec3::new(0., 0., -width),
        Vec3::new(-length, 0., 0.),
        Vec3::new(0., 0., width),
    ];
    let triangles = if split {
        vertices.push(Vec3::ZERO);
        vec![[0, 1, 3], [3, 1, 2]]
    } else {
        vec![[0, 1, 2]]
    };
    let mesh = TriMesh3D::seal(vertices, triangles).unwrap();
    w.insert_resource(Shapes3D::seal(vec![], vec![mesh]).unwrap());
    w.insert(
        e,
        ShapeRef {
            table_kind: 2,
            ordinal: 0,
        },
    );
}
#[path = "../../../core/tests/shared/sweep_families.rs"]
mod generated;

#[path = "../../../core/tests/shared/compound_hold.rs"]
mod compound_hold;

fn hull_table(w: &mut World, h: Vec3) {
    let mut points = vec![];
    for z in [-h.z, h.z] {
        points.extend([
            Vec3::new(-h.x, -h.y, z),
            Vec3::new(h.x, -h.y, z),
            Vec3::new(0., h.y, z),
        ]);
    }
    let faces = vec![
        vec![2, 1, 0],
        vec![3, 4, 5],
        vec![0, 1, 4, 3],
        vec![1, 2, 5, 4],
        vec![2, 0, 3, 5],
    ];
    let hull = ConvexHull3D::seal(points, faces).unwrap();
    w.insert_resource(Shapes3D::seal(vec![hull], vec![]).unwrap());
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
    v.angular[2]
}
fn vertical_segment(_: &mut World, _: Entity) {
    unreachable!()
}
fn chain(_: &mut World, _: Entity, _: f32) {
    unreachable!()
}
#[test]
#[ignore = "run by the sweep replay"]
fn mesh_regions() {
    generated::mesh_cases()
}

/// These consecutive integer pairs span exactly one square unit in doubled
/// area. As the triangle grows, a rounded cross can lose all of that area.
#[test]
#[ignore = "run by the sweep replay"]
fn oblique_slivers() {
    let mut numbers = [0u32; 33];
    numbers[1] = 1;
    for i in 2..numbers.len() {
        numbers[i] = numbers[i - 1] + numbers[i - 2];
    }
    for (k, n) in [12, 15, 18, 21, 24, 27, 30].into_iter().enumerate() {
        let [u, v, w] = [numbers[n], numbers[n + 1], numbers[n + 2]];
        assert_eq!(
            (i64::from(u) * i64::from(w) - i64::from(v) * i64::from(v)).abs(),
            1
        );
        let mut verts = [
            Vec3::ZERO,
            Vec3::new(u as f32, 0., v as f32),
            Vec3::new(v as f32, 0., w as f32),
        ];
        if i64::from(v) * i64::from(v) < i64::from(u) * i64::from(w) {
            verts.swap(1, 2);
        }
        for (j, offset) in [-0.08, 0., 0.08].into_iter().enumerate() {
            if !crate::capture::selected(3 * k + j) {
                continue;
            }
            let mesh =
                TriMesh3D::seal(verts.to_vec(), vec![[0, 1, 2]]).expect("nonzero determinant");
            for divisions in generated::divisions() {
                let mut sim = scene();
                let ball = sim.edit(|world| {
                    no_gravity(world);
                    let mut config = world.resource_mut::<PhysicsConfig>();
                    config.substeps = 1;
                    config.dt = (1. / 60.) / divisions as f32;
                    config.contact_hertz = 12.;
                    drop(config);
                    world.insert_resource(Shapes3D::seal(vec![], vec![mesh.clone()]).unwrap());
                    let a = body(world, 0., 0., 0, circle(0.1));
                    world.insert(
                        a,
                        ShapeRef {
                            table_kind: 2,
                            ordinal: 0,
                        },
                    );
                    let x = (u + v) as f32 / 3. + offset;
                    let z = (v + w) as f32 / 3.;
                    let b = body(world, x, 1., 2, circle(0.25));
                    world.insert(
                        b,
                        Transform(exact_game_math::Pose {
                            translation: Vec3::new(x, 1., z),
                            ..exact_game_math::Pose::IDENTITY
                        }),
                    );
                    motion(world, b, Vec3::Y * (-180.), Vec3::ZERO);
                    select_sweep(world, b, true);
                    generated::sliver_rec(
                        world,
                        3 * k + j,
                        divisions,
                        [a, b],
                        verts,
                        Vec3::new(x, 1., z),
                    );
                    b
                });
                for _ in 0..2 * divisions {
                    sim.step(1);
                    let p = sim.world().require::<Transform>(ball).0;
                    sim.edit(|w| generated::end(w, &[exact_game_math::Pose::IDENTITY, p]));
                }
            }
        }
    }
}

/// The floor is met first. The nearby wall is reached partway through the
/// drift, or is already touching when the sphere starts along the crease.
#[test]
fn a_floor_and_wall_keep_crease_motion() {
    for (start, v, wall_x) in [
        (Vec3::new(0., 0.125, 0.), Vec3::new(6., -12., 3.), 0.25),
        (Vec3::new(0.5, 0.5, 0.), Vec3::new(0., -2., 6.), -0.1),
    ] {
        let mut sim = scene();
        let ball = sim.edit(|w| {
            no_gravity(w);
            w.resource_mut::<Limits>().max_ccd_advances = 0;
            w.resource_mut::<PhysicsConfig>().substeps = 1;
            w.resource_mut::<PhysicsConfig>().contact_hertz = 12.;
            let floor = body(
                w,
                0.,
                -0.25,
                0,
                Shape::Box {
                    half: Vec3::new(3., 0.25, 3.),
                },
            );
            let wall = body(
                w,
                wall_x,
                0.,
                0,
                Shape::Box {
                    half: Vec3::new(0.1, 3., 3.),
                },
            );
            let ball = body(w, start.x, start.y, 2, circle(start.y));
            for e in [floor, wall, ball] {
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
            }
            select_sweep(w, ball, true);
            motion(w, ball, v, Vec3::ZERO);
            ball
        });
        sim.step(1);
        let speed = sim.world().require::<Velocity3D>(ball).linear;
        let p = sim.world().require::<Transform>(ball).0.translation;
        assert!(
            (speed[2] - v.z).abs() < 1e-5 && (p.z - v.z / 60.).abs() < 1e-5,
            "{start:?}: {speed:?} {p:?}"
        );
        if v.x > 0. {
            assert!(
                p.x >= 0.024 && p.x < 0.031 && speed[0].abs() < 1e-4,
                "{speed:?} {p:?}"
            );
        }
    }
}

#[test]
fn a_clamp_keeps_spin_about_the_support_normal() {
    for (height, spin) in [(0.26, Vec3::Y * 3.), (0.25, Vec3::new(1., 3., -2.))] {
        let mut sim = scene();
        let slider = sim.edit(|w| {
            no_gravity(w);
            w.resource_mut::<Limits>().max_ccd_advances = 0;
            w.resource_mut::<PhysicsConfig>().substeps = 1;
            w.resource_mut::<PhysicsConfig>().contact_hertz = 12.;
            let floor = body(
                w,
                0.,
                -0.25,
                0,
                Shape::Box {
                    half: Vec3::new(3., 0.25, 3.),
                },
            );
            let slider = body(
                w,
                0.,
                height,
                2,
                Shape::Box {
                    half: Vec3::splat(0.25),
                },
            );
            for e in [floor, slider] {
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
            }
            select_sweep(w, slider, true);
            motion(w, slider, Vec3::new(2., -12., 0.), spin);
            slider
        });
        sim.step(1);
        let [x, y, z] = sim.world().require::<Velocity3D>(slider).angular;
        assert_eq!(y, 3.);
        if spin == Vec3::Y * 3. {
            assert_eq!([x, z], [0., 0.]);
        } else {
            assert!(x.abs().max(z.abs()) <= 2. * f32::EPSILON * y);
        }
    }
}

#[path = "../../../core/tests/shared/clamp_law.rs"]
mod clamp_law;

fn vector(v: crate::V) -> [f64; 3] {
    [v.x.into(), v.y.into(), v.z.into()]
}
#[path = "clamp_spin.rs"]
mod clamp_spin;

#[test]
fn exhausted_spin_along_a_triangle_stays_above_it() {
    for redirected in [true, false] {
        let (x, height, down, spin) = (
            -2.,
            if redirected { 0.8 } else { 0.03 },
            if redirected { 0. } else { -120. },
            40.,
        );
        let mut sim = scene();
        let id = sim.edit(|w| {
            no_gravity(w);
            w.resource_mut::<Limits>().max_ccd_advances = 0;
            let mut c = w.resource_mut::<PhysicsConfig>();
            c.substeps = 1;
            c.contact_hertz = 12.;
            drop(c);
            let mesh = TriMesh3D::seal(
                vec![
                    Vec3::new(0., 0., -4.),
                    Vec3::new(-8., 0., 0.),
                    Vec3::new(0., 0., 4.),
                ],
                vec![[0, 1, 2]],
            )
            .unwrap();
            w.insert_resource(Shapes3D::seal(vec![], vec![mesh]).unwrap());
            let ground = body(w, 0., 0., 0, circle(0.1));
            w.insert(
                ground,
                ShapeRef {
                    table_kind: 2,
                    ordinal: 0,
                },
            );
            let e = body(
                w,
                x,
                height,
                2,
                Shape::Box {
                    half: Vec3::new(0.2, 0.03, 0.22),
                },
            );
            for e in [ground, e] {
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
            }
            select_sweep(w, ground, true);
            if redirected {
                w.resource_mut::<PhysicsConfig>().max_push_out_speed = 240.;
                let anchor = body(w, x, -3., 0, circle(0.05));
                let joint = w.spawn(());
                set(
                    w,
                    joint,
                    Joint {
                        endpoints: [anchor, e].map(EntityKey::from_entity),
                        rest_length: 1.,
                        hertz: 0.,
                        damping_ratio: 1.,
                        ..Default::default()
                    },
                );
            } else {
                select_sweep(w, e, true);
            }
            set(
                w,
                e,
                Velocity3D {
                    linear: [-3., down, 0.],
                    angular: [0., spin, 0.],
                    ..Default::default()
                },
            );
            e
        });
        sim.step(1);
        let p = sim.world().require::<Transform>(id).0;
        let low = p.translation.y - 0.03;
        assert!(low >= -0.005, "box crossed the triangle: {low}");
        if !redirected {
            assert!(
                (p.translation.x - (x - 3. / 60.)).abs() < 1e-5 && p.rotation.y > 0.29,
                "tangent flight stopped at x={}, rotation {}",
                p.translation.x,
                p.rotation.y
            );
        }
    }
}

#[test]
fn clamp_law_three_supports_in_one_substep() {
    let mut sim = scene();
    sim.edit(|w| {
        clamp_law::setup(w);
        let ball = body(w, 0., 0., 2, circle(0.125));
        select_sweep(w, ball, true);
        motion(w, ball, Vec3::splat(3.), Vec3::ZERO);
        for (i, n) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
            let e = body(
                w,
                0.,
                0.,
                0,
                Shape::Box {
                    half: Vec3::splat(1.) - n * 0.95,
                },
            );
            let at = n * (0.175 + (i + 1) as f32 * 0.007);
            w.insert(
                e,
                Transform(Pose {
                    translation: at,
                    ..Pose::IDENTITY
                }),
            );
            w.insert(
                e,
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
        "{count} {planes} {energy} {change}"
    );
}

#[path = "solid_flights.rs"]
mod solid_flights;
