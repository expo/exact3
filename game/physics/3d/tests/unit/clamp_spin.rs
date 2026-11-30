//! Angular momentum and energy in the authored body's principal frame.
use super::*;
use exact_game_math::Quat;

fn run(kind: usize, tilt: f32, spin: Vec3, gap: f32) -> (f64, f64, f64, usize) {
    run_with_partner(kind, tilt, spin, gap, None)
}
fn run_with_partner(
    kind: usize,
    tilt: f32,
    spin: Vec3,
    gap: f32,
    partner: Option<(f32, bool)>,
) -> (f64, f64, f64, usize) {
    observation(kind, tilt, spin, gap, partner, false)
}

fn observation(
    kind: usize,
    tilt: f32,
    spin: Vec3,
    gap: f32,
    partner: Option<(f32, bool)>,
    retain_rate: bool,
) -> (f64, f64, f64, usize) {
    let mut sim = scene();
    let q = Quat::from_axis_angle(Vec3::Z, tilt);
    let offset = if kind == 4 {
        Vec3::new(0.35, 0.25, 0.2)
    } else {
        Vec3::X * 0.5
    };
    let (shape, extent) = match kind {
        0 => (circle(0.25), 0.25),
        1 => (
            Shape::Box {
                half: Vec3::new(2., 0.25, 0.25),
            },
            2. * q.rotate(Vec3::X).y.abs() + 0.25 * q.rotate(Vec3::Y).y.abs(),
        ),
        2 => (
            Shape::Capsule {
                radius: 0.04,
                half_height: 0.8,
            },
            0.04 + 0.8 * q.rotate(Vec3::Y).y.abs(),
        ),
        _ => (circle(0.2), 0.2 + q.rotate(offset).y.abs()),
    };
    let e = sim.edit(|w| {
        clamp_law::setup(w);
        let floor = floor(w);
        w.insert(
            floor,
            Material {
                friction: 0.,
                restitution: 0.,
            },
        );
        let mut def = BodyDef::new(
            Motion::Dynamic,
            Pose {
                rotation: q,
                translation: Vec3::Y * (extent + gap),
                ..Pose::IDENTITY
            },
        );
        def.mass = BodyMass::Density(1.);
        let part = BodyShape::new(shape);
        def.material = Material {
            friction: 0.,
            restitution: 0.,
        };
        let mut parts = vec![part];
        if kind >= 3 {
            parts[0].pose.translation = offset;
            parts.push(parts[0]);
            parts[1].pose.translation = -offset;
        }
        let e = spawn_body(w, def, &parts).unwrap();
        select_sweep(w, e, true);
        let velocity = if let Some((theta, mobile)) = partner {
            let n = Quat::from_axis_angle(Vec3::Z, theta).rotate(Vec3::X);
            let signed = |v: Vec3| v * v.dot(n).signum();
            let support = match kind {
                0 => n * 0.25,
                1 => signed(q.rotate(Vec3::X)) * 2. + signed(q.rotate(Vec3::Y)) * 0.25,
                2 => signed(q.rotate(Vec3::Y)) * 0.8 + n * 0.04,
                _ => signed(q.rotate(offset)) + n * 0.2,
            };
            let at = Vec3::Y * (extent + gap) + support + n * 0.095;
            let other = body(w, at.x, at.y, if mobile { 2 } else { 0 }, circle(0.08));
            w.insert(
                other,
                Transform(Pose {
                    translation: at,
                    ..Pose::IDENTITY
                }),
            );
            w.insert(
                other,
                Material {
                    friction: 0.,
                    restitution: 0.,
                },
            );
            if mobile {
                motion(w, other, -n * 0.5, Vec3::ZERO);
            }
            Vec3::new(3., -3., 0.)
        } else {
            Vec3::new(
                0.2,
                match kind {
                    0 => -5.,
                    2 => -1.,
                    _ => -0.4,
                },
                0.,
            )
        };
        motion(w, e, velocity, spin);
        e
    });
    sim.step(1);
    let measured = clamp_law::measure(&mut sim);
    assert!(
        measured.1 <= 1. && measured.2 <= 1.,
        "shape {kind} linear projection {measured:?}"
    );
    let mut result = (0., 0., 0., 0);
    for (n, initial, end) in clamp_law::samples(&mut sim) {
        let Some(i) = initial
            .iter()
            .position(|b| b.id.index == e.index && b.dynamic())
        else {
            continue;
        };
        let b = initial[i];
        let q = b.rot;
        // Convert world directions with the normalized binary64 quaternion matrix.
        let [w, x, y, z] = [q.w, q.x, q.y, q.z].map(f64::from);
        let t = 2. / (w * w + x * x + y * y + z * z);
        let local = |v: Vec3| {
            let [a, b, c] = vector(v);
            [
                a + t * ((-y * y - z * z) * a + (x * y + w * z) * b + (x * z - w * y) * c),
                b + t * ((x * y - w * z) * a + (-x * x - z * z) * b + (y * z + w * x) * c),
                c + t * ((x * z + w * y) * a + (y * z - w * x) * b + (-x * x - y * y) * c),
            ]
        };
        let dot = |u: [f64; 3], v: [f64; 3]| u.into_iter().zip(v).map(|(a, b)| a * b).sum::<f64>();
        let [ix, iy, iz, xy, xz, yz] = b.mass.inv_inertia;
        let inverse = [[ix, xy, xz], [xy, iy, yz], [xz, yz, iz]].map(|r| r.map(f64::from).to_vec());
        if kind == 4 {
            assert!(xy != 0. && xz != 0. && yz != 0.);
        }
        let inertia = |v: [f64; 3]| -> [f64; 3] {
            clamp_law::solve(inverse.to_vec(), v.to_vec())
                .unwrap()
                .try_into()
                .unwrap()
        };
        let (before, after, n) = (local(b.spin), local(end[i].spin), local(n));
        let after = if retain_rate {
            n.map(|v| v * dot(before, n) / dot(n, n))
        } else {
            after
        };
        let axial_momentum = dot(inertia(before), n);
        let axial_inertia = dot(inertia(n), n);
        let target = if kind == 0 {
            before
        } else {
            n.map(|v| v * axial_momentum / axial_inertia)
        };
        let energy = |v| dot(v, inertia(v)) / 2.;
        let incoming = energy(before);
        let reference = energy(target);
        let retained = energy(after);
        let energy_bound = 3e-5 * (incoming + 1e-10);
        let momentum_bound = 3e-5 * (2. * incoming * axial_inertia).sqrt() + 1e-15;
        let residual = std::array::from_fn(|k| after[k] - target[k]);
        result = (incoming, reference, retained, result.3 + 1);
        assert!(
            retained <= reference + energy_bound
                && retained <= incoming + energy_bound
                && energy(residual) <= energy_bound
                && (dot(inertia(after), n) - axial_momentum).abs() <= momentum_bound,
            "shape {kind}, tilt {tilt}, spin {spin:?}, rotational energies {result:?}"
        );
    }
    result
}

#[test]
fn clamp_law_long_box() {
    let energies = run(1, std::f32::consts::FRAC_PI_4, Vec3::new(1., 1., 0.), 0.006);
    println!("long box (incoming, reference, retained, clamps) {energies:?}");
    assert!(energies.3 > 0);
}
#[test]
fn clamp_law_tilted_capsule() {
    let a = -std::f32::consts::FRAC_PI_4;
    let spin = Quat::from_axis_angle(Vec3::Z, a).rotate(Vec3::Y) * 20.;
    run(2, a, spin, 0.);
    let energies = run(2, a, spin, 0.006);
    println!("tilted capsule (incoming, reference, retained, clamps) {energies:?}");
    assert!(energies.3 > 0);
}
#[test]
fn clamp_law_angular_axes() {
    let mut counts = [0; 5];
    for (kind, count) in counts.iter_mut().enumerate() {
        for tilt in [-1.1, -0.7, 0., 0.32, 0.8] {
            for axis in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::new(-0.3, 0.8, 1.2)] {
                *count += run(kind, tilt, axis * 3., 0.006).3;
            }
        }
    }
    assert!(counts.into_iter().all(|n| n > 0), "{counts:?}");
}

#[test]
fn clamp_law_spinning_shapes_on_successive_normals() {
    let mut reached = [0; 5];
    for (kind, count) in reached.iter_mut().enumerate() {
        for angle in [-0.25, 0.06, 0.38] {
            for mobile in [false, true] {
                for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                    let r = run_with_partner(kind, 0.45, axis * 0.5, 0.006, Some((angle, mobile)));
                    *count += usize::from(r.3 >= 2);
                }
            }
        }
    }
    assert!(reached.into_iter().all(|v| v > 0), "{reached:?}");
}

#[test]
#[should_panic(expected = "rotational energies")]
fn clamp_law_oracle_refuses_retaining_angular_velocity() {
    observation(
        1,
        std::f32::consts::FRAC_PI_4,
        Vec3::new(1., 1., 0.),
        0.006,
        None,
        true,
    );
}
