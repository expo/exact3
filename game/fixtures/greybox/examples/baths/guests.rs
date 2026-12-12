//! Small groups in period coats and long bathing tunics, posed in metres.
use super::*;

const NAVY: C = [10, 19, 31, 255];
const CLARET: C = [83, 17, 14, 255];
const MOSS: C = [28, 56, 45, 255];
const DARK: C = [15, 9, 6, 255];

fn oval(m: &mut MeshBuilder, center: V, size: V, colour: C) {
    let mut ball = Shape::sphere(1.0, if size.y > 0.1 { 24 } else { 10 });
    for v in &mut ball.vertices {
        let p = v.position;
        v.position = V::new(p.x * size.x, p.y * size.y, p.z * size.z);
        v.normal = V::new(p.x / size.x, p.y / size.y, p.z / size.z).normalize_or_zero();
    }
    m.add_shape(&ball, center, Quat::IDENTITY, colour);
}

fn guest(id: usize, torso: bool) -> (Shape, Shape) {
    let mut face = MeshBuilder::new();
    let mut m = MeshBuilder::new();
    let coat = [NAVY, CLARET, [165, 137, 95, 255], MOSS, [47, 28, 15, 255]][id % 5];
    let skin = [[142, 77, 43, 255], [188, 110, 68, 255], [94, 47, 23, 255]][id % 3];
    let hair = [DARK, WOOD, [59, 26, 12, 255]][id % 3];
    let skirt = id % 2 == 1;
    let stride = [0.04, 0.085, 0.25, 0.13][id % 4];
    for d in [-1., 1.].into_iter().filter(|_| !torso) {
        let ankle = V::new(d * 0.114, 0.095, stride * d);
        let knee = V::new(d * 0.09, 0.49, stride * d * 0.57 + 0.042);
        let hip = V::new(d * 0.09, 0.93, 0.);
        oval(
            &mut m,
            ankle + V::new(0., -0.04, 0.048),
            V::new(0.065, 0.061, 0.14),
            DARK,
        );
        m.add_tapered_cylinder(ankle, knee, 0.041, 0.077, 9, true, NAVY);
        m.add_tapered_cylinder(knee, hip, 0.09, 0.105, 9, true, coat);
        let shoulder = V::new(d * 0.179, 1.39, 0.);
        let elbow = V::new(d * 0.252, 1.1, -0.015 - d * stride * 0.46);
        let hand = if id.is_multiple_of(3) && d > 0. {
            V::new(0.17, 1.29, 0.22)
        } else if skirt {
            V::new(d * 0.078, 1.02, 0.23)
        } else {
            V::new(d * 0.218, 0.843, 0.055 - stride * d)
        };
        oval(&mut m, shoulder, V::new(0.081, 0.095, 0.09), coat);
        m.add_tapered_cylinder(shoulder, elbow, 0.083, 0.058, 10, true, coat);
        m.add_tapered_cylinder(elbow, hand, 0.059, 0.038, 10, true, coat);
        oval(&mut face, hand, V::new(0.042, 0.074, 0.044), skin);
    }
    let hem = if skirt { 0.51 } else { 0.82 };
    let mut tunic = Shape::lathe(
        &[
            [0., hem],
            [if skirt { 0.305 } else { 0.219 }, hem],
            [0.195, 0.97],
            [0.15, 1.12],
            [0.217, 1.37],
            [0.20, 1.43],
            [0.088, 1.49],
            [0., 1.49],
        ],
        14,
    );
    for v in &mut tunic.vertices {
        v.position.z *= 0.71;
        v.normal.z /= 0.71;
        v.normal = v.normal.normalize_or_zero();
    }
    m.add_shape(&tunic, V::ZERO, Quat::IDENTITY, coat);
    oval(&mut m, V::Y * 1.108, V::new(0.174, 0.051, 0.124), DARK);
    rod(&mut face, V::Y * 1.46, V::Y * 1.58, 0.066, skin);
    oval(&mut m, V::Y * 1.467, V::new(0.161, 0.042, 0.118), BONE);
    for i in 0..4 {
        let y = 1.185 + i as f32 * 0.061;
        oval(
            &mut m,
            V::new(0., y, 0.117 + 0.011 * i as f32),
            V::new(0.010, 0.010, 0.008),
            BRASS,
        );
    }
    for d in [-1., 1.] {
        rod(
            &mut m,
            V::new(d * 0.10, 1.483, 0.067),
            V::new(d * 0.016, 1.411, 0.142),
            0.024,
            BONE,
        );
    }
    oval(
        &mut m,
        V::new(0., 1.43, 0.144),
        V::new(0.025, 0.021, 0.017),
        CLARET,
    );
    oval(
        &mut face,
        V::new(0., 1.637, 0.027),
        V::new(0.104, 0.141, 0.11),
        skin,
    );
    oval(
        &mut m,
        V::new(0., 1.689, -0.013),
        V::new(0.113, 0.117, 0.121),
        hair,
    );
    features(&mut m, &mut face, skin, hair, id);
    if skirt {
        oval(
            &mut m,
            V::new(0., 1.672, -0.122),
            V::new(0.081, 0.078, 0.077),
            hair,
        );
    } else {
        rod(&mut m, V::Y * 1.728, V::Y * 1.746, 0.178, BONE);
        rod(&mut m, V::Y * 1.749, V::Y * 1.837, 0.116, BONE);
        rod(&mut m, V::Y * 1.747, V::Y * 1.77, 0.119, NAVY);
    }
    (m.finish().unwrap(), face.finish().unwrap())
}

fn features(m: &mut MeshBuilder, face: &mut MeshBuilder, skin: C, hair: C, id: usize) {
    let line = [45, 12, 9, 255];
    let smile = 0.005 + 0.003 * (id % 3) as f32;
    for d in [-1., 1.] {
        let p = |x: f32, y, z| V::new(x * d, y, z);
        oval(
            face,
            p(0.102, 1.624, 0.016),
            V::new(0.018, 0.031, 0.021),
            skin,
        );
        oval(m, p(0.094, 1.672, 0.036), V::new(0.014, 0.045, 0.037), hair);
        oval(m, p(0.039, 1.646, 0.127), V::new(0.011, 0.015, 0.008), DARK);
        oval(m, p(0.036, 1.652, 0.134), V::new(0.003, 0.003, 0.003), BONE);
        let arch = p(0.042, 1.678, 0.124);
        rod(m, p(0.021, 1.675, 0.131), arch, 0.004, hair);
        rod(m, arch, p(0.062, 1.671, 0.113), 0.0035, hair);
        rod(m, p(0., 1.58, 0.127), p(0.019, 1.581, 0.125), 0.0035, line);
        rod(
            m,
            p(0.019, 1.581, 0.125),
            p(0.033, 1.58 + smile, 0.12),
            0.003,
            line,
        );
        if id.is_multiple_of(4) {
            oval(m, p(0.018, 1.595, 0.13), V::new(0.021, 0.008, 0.009), hair);
        }
    }
    oval(
        face,
        V::new(0., 1.618, 0.132),
        V::new(0.016, 0.022, 0.019),
        skin,
    );
}

pub(super) fn visitors() -> (MeshBuilder, MeshBuilder) {
    let mut m = MeshBuilder::new();
    let mut faces = MeshBuilder::new();
    let guests: Vec<_> = (0..10).map(|id| guest(id, false)).collect();
    let mut place = |i: usize, x, y, z, yaw| {
        let (coat, skin) = &guests[i % 10];
        let at = V::new(x, y, z);
        let rot = Quat::from_axis_angle(V::Y, yaw);
        m.add_shape(coat, at, rot, [255; 4]);
        faces.add_shape(skin, at, rot, [255; 4]);
    };
    for (i, x, z, yaw) in [
        (0, -7.7, -4.0, 1.04),
        (1, -6.95, -3.75, -1.95),
        (2, -4.35, -4.2, 1.57),
        (6, 2.9, -4.62, -1.57),
        (3, 4.11, -4.58, -1.07),
        (4, 8.8, -3.78, -1.43),
        (7, -5.76, 0.43, 1.16),
        (8, -5.41, 1.2, 2.82),
        (5, -5.49, 5.46, 3.06),
        (1, 16.4, 0.2, -1.19),
        (4, -12.6, -3.54, 0.5),
    ] {
        place(i, x, 0.515, z, yaw);
    }
    for j in 0..3 {
        for i in 0..9 {
            let z = (i * 7 + j * 5) % 11;
            place(
                i + j,
                -16.25 + 0.19 * (i % 3) as f32,
                0.5 + j as f32 * 3.45,
                2.2 * z as f32 - 11.2,
                1.36 + 0.48 * sin_cos(i as f32 * 6.77).0,
            );
        }
    }
    (m, faces)
}

const STEP: f32 = 0.64;
const LIMB: f32 = 0.45;

// Stance cancels root travel. Swing carries the shoe back over the boards.
fn stride(phase: f32) -> (f32, f32) {
    if phase <= 0.5 {
        return (STEP * (0.5 - 2. * phase), 0.);
    }
    let (s, c) = sin_cos((phase - 0.5) * std::f32::consts::TAU);
    (-STEP * 0.5 * c, 0.094 * s)
}

pub(super) fn parts() -> [Shape; 7] {
    let mut thigh = MeshBuilder::new();
    let khaki = [165, 137, 95, 255];
    thigh.add_tapered_cylinder(V::ZERO, -V::Y * LIMB, 0.102, 0.079, 10, true, khaki);
    let mut shin = MeshBuilder::new();
    shin.add_tapered_cylinder(V::ZERO, -V::Y * LIMB, 0.082, 0.043, 10, true, NAVY);
    let mut shoe = MeshBuilder::new();
    oval(
        &mut shoe,
        V::new(0., -0.035, 0.046),
        V::new(0.061, 0.061, 0.141),
        DARK,
    );
    let mut arm = MeshBuilder::new();
    oval(&mut arm, V::ZERO, V::new(0.08, 0.094, 0.09), khaki);
    let elbow = V::new(0., -0.322, -0.045);
    let hand = V::new(0., -0.562, 0.068);
    arm.add_tapered_cylinder(V::ZERO, elbow, 0.083, 0.06, 10, true, khaki);
    arm.add_tapered_cylinder(elbow, hand, 0.06, 0.039, 10, true, khaki);
    let mut palm = MeshBuilder::new();
    oval(
        &mut palm,
        hand,
        V::new(0.042, 0.074, 0.045),
        [94, 47, 23, 255],
    );
    let [thigh, shin, shoe, arm] = [thigh, shin, shoe, arm].map(|p| p.finish().unwrap());
    let (body, face) = guest(2, true);
    [body, thigh, shin, shoe, arm, face, palm.finish().unwrap()]
}

pub(super) const PARTS: [&str; 12] = [
    "walker",
    "walker.thigh.l",
    "walker.shin.l",
    "walker.shoe.l",
    "walker.arm.l",
    "walker.thigh.r",
    "walker.shin.r",
    "walker.shoe.r",
    "walker.arm.r",
    "walker.skin",
    "walker.hand.l",
    "walker.hand.r",
];

pub(super) fn walk(tick: u64, x: f32, mut emit: impl FnMut(&'static str, usize, Pose)) {
    use std::f32::consts::PI;
    let time = (tick % 960) as f32 / 60.;
    let back = time >= 8.;
    let elapsed = if back { time - 8. } else { time };
    let distance = STEP * 2. * elapsed.min(7.);
    let z = if back {
        -2.27 + distance
    } else {
        6.69 - distance
    };
    let turn = (elapsed - 7.).max(0.);
    let yaw = Quat::from_axis_angle(V::Y, PI * (if back { 0. } else { 1. } + turn));
    let weight = (1. - turn).min(elapsed * 3.5);
    let sway = sin_cos(time * 2. * PI).0;
    let root = V::new(x, 0.515, z) + yaw.rotate(V::new(0.024 * sway, 0.018 * sway * sway, 0.));
    let mut place = |key: u32, shape: u32, point: V, angle: f32| {
        let translation = root + yaw.rotate(point);
        let rotation = yaw * Quat::from_axis_angle(V::X, angle);
        let pose = Pose {
            translation,
            rotation,
            ..Pose::IDENTITY
        };
        let name = PARTS[key as usize];
        emit(name, SCENE.len() + shape as usize, pose);
        match key {
            0 => emit(PARTS[9], SCENE.len() + 5, pose),
            4 => emit(PARTS[10], SCENE.len() + 6, pose),
            8 => emit(PARTS[11], SCENE.len() + 6, pose),
            _ => {}
        }
    };
    place(0, 0, V::ZERO, 0.);
    for (i, d) in [(1, 1.), (5, -1.)] {
        let phase = ((tick + if d < 0. { 30 } else { 0 }) % 60) as f32 / 60.;
        let (advance, lift) = stride(phase);
        let hip = V::new(0.101 * d, 0.925, 0.);
        let shoe = V::new(hip.x, 0.611 - root.y + weight * lift, advance * weight);
        let delta = shoe - hip;
        let half = delta.length() * 0.5;
        let bend = atan2(math::sqrt((LIMB * LIMB - half * half).max(0.)), half);
        let line = atan2(-delta.z, -delta.y);
        let knee = hip + Quat::from_axis_angle(V::X, line - bend).rotate(-V::Y * LIMB);
        place(i, 1, hip, line - bend);
        place(i + 1, 2, knee, line + bend);
        place(i + 2, 3, shoe, 0.);
        place(
            i + 3,
            4,
            V::new(d * 0.213, 1.39, 0.),
            advance * weight * 1.25,
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planted_foot_stays_in_place_and_the_returning_foot_lifts() {
        let planted = |t: f32, slip: f32| t * 1.28 + stride(t).0 + slip * t;
        let holds = |slip| (planted(0.1, slip) - planted(0.4, slip)).abs() < 0.0001;
        assert!(!holds(0.01));
        assert!(holds(0.0));
        assert_eq!(stride(0.25).1, 0.0);
        assert!(stride(0.75).1 > 0.06);
    }
}
