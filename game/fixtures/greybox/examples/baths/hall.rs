#[path = "guests.rs"]
mod guests;
use super::*;
use exact_game_3d::SurfacePattern;
use exact_game_3d::{Material, MaterialId, Shape, ShapeId, Solid};
use exact_game_mesh_gen::MeshBuilder;
use math::{atan2, sin_cos, Quat};
type C = [u8; 4];
const IRON: C = [18, 24, 25, 255];
const BONE: C = [195, 177, 129, 255];
const WOOD: C = [97, 47, 18, 255];
const BRASS: C = [184, 112, 42, 255];

const SCENE: [&str; 11] = [
    "iron",
    "planks",
    "stucco",
    "lamps",
    "slide",
    "guests",
    "slide-frame",
    "slide.brass",
    "guests.skin",
    "planks.bridge",
    "iron.brass",
];

pub const PART_COUNT: usize = SCENE.len() + guests::PARTS.len();

pub fn parts() -> impl Iterator<Item = &'static str> {
    SCENE.into_iter().chain(guests::PARTS)
}

// The colour and identification passes consume the same placements and meshes.
pub fn instances(shot: Shot, tick: u64, mut emit: impl FnMut(&'static str, usize, Pose)) {
    for (i, name) in SCENE.into_iter().enumerate() {
        if name.starts_with("guests") && !shot.visitors {
            continue;
        }
        let mut pose = Pose::IDENTITY;
        if name.starts_with("slide") {
            pose.translation.x = shot.slide_x;
        }
        emit(name, i, pose);
    }
    if shot.visitors {
        guests::walk(tick, shot.walker_x, emit);
    }
}

const GALLERIES: [(f32, f32); 2] = [(-16.7, 1.), (23., -1.)];

fn balcony_post(x: f32, d: f32, level: i32, bay: i32) -> V {
    V::new(x + d * 1.39, 0.5 + level as f32 * 3.45, bay as f32 * 2.56)
}

fn bulb(post: V, d: f32) -> V {
    post - V::X * d * 0.81 + V::Y * 2.81
}

// Horizontal Lambertian reflectors in the central bay. Use the same
// incident light as the visible surfaces, before exposure and tone mapping.
pub fn bounce(light: &Lighting, shot: &Shot) -> exact_game_3d::DiffuseBounce {
    use exact_game_3d::{BouncePatch, DiffuseBounce};
    let e = &light.environment;
    let patch = |centre, half_size, albedo: [f32; 3]| BouncePatch {
        centre,
        half_size,
        radiance: std::array::from_fn(|i| {
            let sun =
                light.sun.colour[i] * light.sun.illuminance * (-light.sun.direction.y).max(0.);
            let fill =
                light.fill.colour[i] * light.fill.illuminance * (-light.fill.direction.y).max(0.);
            let sky = (e.horizon[i] + e.zenith[i]) * 0.5 * e.ambient;
            shot.bounce * albedo[i] * ((sun + fill) / std::f32::consts::PI + sky)
        }),
    };
    let wood = |part| {
        let over = shot.material(part);
        let tint = over.base.unwrap_or([1.; 4]);
        std::array::from_fn(|i| {
            [0.46, 0.21, 0.08][i] * tint[i] * (1. - over.metallic.unwrap_or(0.))
        })
    };
    let deck = |z| patch(V::new(3., 0.515, z), [20., 1.04], wood("planks"));
    DiffuseBounce {
        patches: [
            patch(V::new(0., 0., 2.04), [4.83, 5.], [0.045, 0.39, 0.36]),
            deck(trip::DECKS[0]),
            deck(trip::DECKS[1]),
            patch(
                V::new(trip::BRIDGES[1], 0.515, 2.04),
                [0.75, 5.],
                wood("planks.bridge"),
            ),
        ],
    }
}

pub fn place(out: &mut GlobalOut, shot: Shot, tick: u64) {
    for (side, (x, d)) in GALLERIES.into_iter().enumerate() {
        for level in 0..3 {
            // Light every third bay to limit overlap in the clustered light grid.
            for bay in [-3, 0, 3] {
                let at = bulb(balcony_post(x, d, level, bay), d);
                out.instance(&format!("bulb.{side}.{level}.{bay}"))
                    .look(Place(Pose {
                        translation: at,
                        ..Pose::IDENTITY
                    }))
                    .look(exact_game_3d::Lamp::new(
                        [1., 0.41, 0.105],
                        shot.balcony_cd,
                        4.1,
                    ));
            }
        }
    }
    instances(shot, tick, |name, i, pose| {
        let mut s = Solid::new(ShapeId(i as u32), MaterialId(i as u32));
        s.over = shot.material(name);
        out.instance(name).look(Place(pose)).look(s.clone());
        if shot.reflections {
            let mut image = pose;
            image.translation.y *= -1.;
            image.scale = mirror().scale;
            image.rotation.x *= -1.;
            image.rotation.z *= -1.;
            out.instance(format!("{name}-water").as_str())
                .look(Place(image))
                .look(s);
        }
    });
}

pub fn register(solids: &mut Solids) {
    for (shape, material) in meshes() {
        solids.shape(shape);
        solids.material(material);
    }
}

pub fn meshes() -> Vec<(Shape, Material)> {
    let mut metal = MeshBuilder::new();
    let mut timber = MeshBuilder::new();
    let mut gallery = MeshBuilder::new();
    let mut lamps = MeshBuilder::new();
    for z in [-14., 14.] {
        frame(&mut metal, z);
    }
    let mut fittings = MeshBuilder::new();
    let mut bridge = MeshBuilder::new();
    rafters(&mut metal, &mut gallery, &mut lamps, &mut fittings);
    boardwalk(
        &mut timber,
        &mut metal,
        &mut gallery,
        &mut bridge,
        &mut fittings,
    );
    let mut flume = MeshBuilder::new();
    let mut supports = MeshBuilder::new();
    let mut rails = MeshBuilder::new();
    chute(&mut flume, &mut supports, &mut rails);
    balconies(&mut gallery, &mut metal, &mut lamps);
    details(&mut metal, &mut gallery, &mut bridge);
    let (coats, faces) = guests::visitors();
    let fixed = [
        metal, timber, gallery, lamps, flume, coats, supports, rails, faces, bridge, fittings,
    ];
    fixed
        .into_iter()
        .map(|mesh| mesh.finish().unwrap())
        .chain(guests::parts())
        .zip(materials())
        .collect()
}

// Shape order matches SCENE followed by the seven shared walker shapes.
// Inspecting a library does not need to build the hall's geometry.
pub fn materials() -> [Material; SCENE.len() + 7] {
    let mat = Material::new([1.; 3]);
    let cloth = mat.roughness(0.84);
    let skin = mat.roughness(0.58).translucency(0.07);
    let brass = mat.metallic(0.96).roughness(0.25).clearcoat(0.15);
    let board = mat.roughness(0.48).clearcoat(0.10);
    [
        mat.metallic(0.21).roughness(0.38),
        board.pattern(SurfacePattern::TimberZ, 1., 0.87),
        mat.roughness(0.82)
            .pattern(SurfacePattern::Stucco, 1.7, 0.32),
        mat.emissive([24500., 16700., 8400.]),
        mat.roughness(0.29)
            .clearcoat(0.55)
            .pattern(SurfacePattern::TimberZ, 1., 0.74),
        cloth,
        board.pattern(SurfacePattern::TimberY, 1.25, 0.79),
        brass,
        skin,
        board.pattern(SurfacePattern::TimberX, 1., 0.92),
        brass,
        cloth,
        cloth,
        cloth,
        cloth,
        cloth,
        skin,
        skin,
    ]
}

fn frame(m: &mut MeshBuilder, z: f32) {
    for i in -36..=78 {
        let x = i as f32 * 0.62;
        let t = if i % 6 == 0 { 0.082 } else { 0.029 };
        m.add_box(V::new(x, 5.45, z), V::new(t, 4.35, 2. * t), IRON);
    }
    for j in 0..=10 {
        let y = 1.3 + j as f32 * 0.8;
        let t = if j % 3 == 0 { 0.052 } else { 0.019 };
        m.add_box(V::new(13.02, y, z), V::new(35.34, t, 0.055), IRON);
    }
}

fn rod(m: &mut MeshBuilder, a: V, b: V, r: f32, c: C) {
    m.add_tapered_cylinder(a, b, r, r, 8, true, c);
}

fn rafters(m: &mut MeshBuilder, g: &mut MeshBuilder, l: &mut MeshBuilder, brass: &mut MeshBuilder) {
    // The iron band overlaps the dado's top: stand it 1 cm proud so their
    // faces are never coplanar.
    for (y, h, depth, c) in [
        (0.66, 0.66, 0.23, BONE),
        (1.28, 0.09, 0.24, IRON),
        (1.44, 0.07, 0.23, WOOD),
        (9.59, 0.16, 0.23, IRON),
    ] {
        for z in [-14., 14.] {
            g.add_box(V::new(13.02, y, z), V::new(35.34, h, depth), c);
        }
    }
    for j in -5..=11 {
        let x = j as f32 * 3.72;
        for y in [1.05, 8.9] {
            m.add_box(V::new(x, y, -13.85), V::new(0.16, 0.49, 0.15), IRON);
        }
        for d in [-1., 1.] {
            let a = V::new(x, 9.58, 14. * d);
            let b = V::new(x, 13.1, 0.);
            let v = b - a;
            m.add_oriented_box(
                (a + b) * 0.5,
                V::new(0.083, 0.132, v.length() * 0.5),
                0.,
                atan2(3.52, 14.) * d,
                0.,
                IRON,
            );
            rod(m, a, b - V::Y * 1.55, 0.053, IRON);
            for k in 1..=7 {
                let u = k as f32 / 8.;
                let foot = a + v * u - V::Y * (1.55 * u);
                rod(m, a + v * u, foot, 0.032, IRON);
                rod(m, foot, a + v * (u + 0.125), 0.029, IRON);
            }
            for k in 1..=5 {
                let dx = V::X * k as f32 * 0.62;
                rod(m, a + dx, b + dx, 0.027, IRON);
            }
        }
    }
    for i in -18..=18 {
        let z = i as f32 * 0.78;
        m.add_box(
            V::new(12., 13.12 - z.abs() * 0.251, z),
            V::new(34., 0.05, 0.042),
            IRON,
        );
    }
    for j in -1..=3 {
        let x = 5.58 + j as f32 * 11.16;
        for z in [-4., 13.6] {
            rod(m, V::new(x, 0., z), V::new(x, 11.55, z), 0.167, IRON);
            rod(g, V::new(x, 0., z), V::new(x, 1.75, z), 0.18, BONE);
            rod(brass, V::new(x, 1.73, z), V::new(x, 1.82, z), 0.215, BRASS);
            for (y, r, h, c) in [
                (0.64, 0.28, 0.30, IRON),
                (8.55, 0.23, 0.12, IRON),
                (10.8, 0.32, 0.31, IRON),
            ] {
                rod(m, V::new(x, y, z), V::new(x, y + h, z), r, c);
            }
            for d in [-1., 1.] {
                rod(
                    m,
                    V::new(x, 8.6, z),
                    V::new(x + 2.7 * d, 10.95, z),
                    0.112,
                    IRON,
                );
                rod(
                    m,
                    V::new(x, 8.9, z),
                    V::new(x, 10.9, z + 2.4 * d),
                    0.10,
                    IRON,
                );
            }
            m.add_box(V::new(x, 11., z), V::new(5.58, 0.16, 0.135), IRON);
        }
        for z in [-8., 0., 6.] {
            let at = V::new(x - 3.1, 8.3, z);
            rod(m, at, at + V::Y * 3.8, 0.017, IRON);
            m.add_shape(
                &Shape::cone(0.37, 0.25, 16),
                at + V::Y * 0.12,
                Quat::IDENTITY,
                IRON,
            );
            l.add_shape(
                &Shape::sphere(0.155, 14),
                at - V::Y * 0.04,
                Quat::IDENTITY,
                BONE,
            );
        }
    }
}

fn fence(m: &mut MeshBuilder, brass: &mut MeshBuilder, a: V, b: V, n: usize) {
    let crown = Shape::lathe(
        &[
            [0.034, -0.078],
            [0.048, -0.068],
            [0.048, -0.060],
            [0.039, -0.054],
            [0.054, -0.035],
            [0.054, 0.030],
            [0.060, 0.035],
            [0.060, 0.044],
            [0.041, 0.048],
            [0.035, 0.058],
            [0.015, 0.067],
            [0., 0.069],
        ],
        16,
    );
    let shoe = Shape::lathe(
        &[
            [0.083, 0.006],
            [0.083, 0.018],
            [0.066, 0.025],
            [0.060, 0.040],
            [0.055, 0.043],
        ],
        12,
    );
    let p = a + V::Y * 0.51;
    for i in 0..=n {
        let base = p + (b - a) * (i as f32 / n as f32);
        rod(m, base, base + V::Y * 0.95, 0.031, BONE);
        rod(m, base, base + V::Y * 0.1, 0.055, IRON);
        let top = base + V::Y * 0.94;
        brass.add_shape(&crown, top, Quat::IDENTITY, BRASS);
        brass.add_shape(&shoe, base, Quat::IDENTITY, BRASS);
        let across = V::Y.cross(b - a).normalize_or_zero();
        brass.add_tapered_cylinder(
            top - across * 0.059,
            top + across * 0.059,
            0.014,
            0.014,
            6,
            true,
            [236, 165, 72, 255],
        );
        for h in [0.10, 0.32, 0.64] {
            rod(
                brass,
                base + V::Y * (h - 0.034),
                base + V::Y * (h + 0.034),
                0.045,
                BRASS,
            );
        }
    }
    brass.add_tapered_cylinder(
        p + V::Y * 0.94,
        b + V::Y * 1.45,
        0.036,
        0.036,
        24,
        true,
        BRASS,
    );
    for h in [0.32, 0.64] {
        rod(m, p + V::Y * h, b + V::Y * (0.51 + h), 0.023, BONE);
    }
}

fn boardwalk(
    w: &mut MeshBuilder,
    m: &mut MeshBuilder,
    g: &mut MeshBuilder,
    bridge: &mut MeshBuilder,
    brass: &mut MeshBuilder,
) {
    for z in trip::DECKS {
        w.add_box(
            V::new(3., 0.21, z),
            V::new(20., 0.21, 1.0),
            [42, 20, 10, 255],
        );
        for i in 0..178 {
            let c = 85 + (i * 47 % 49) as u8;
            w.add_box(
                V::new(-16.89 + i as f32 * 0.225, 0.46, z),
                V::new(0.110, 0.055, 1.04),
                [c, c / 2, c / 5, 255],
            );
        }
        for d in [-1., 1.] {
            g.add_box(
                V::new(3., 0.36, z + d * 1.04),
                V::new(20., 0.047, 0.045),
                BONE,
            );
        }
        if z < 0. {
            for x in [-15., 6.7, 17.85] {
                fence(
                    m,
                    brass,
                    V::new(x, 0., z + 0.95),
                    V::new(x + 5.4, 0., z + 0.95),
                    4,
                );
            }
        }
    }
    let plank = Shape::beveled_cuboid(V::new(0.75, 0.055, 0.098), 0.004);
    for x in trip::BRIDGES {
        bridge.add_box(V::new(x, 0.2, 2.04), V::new(0.72, 0.20, 5.05), WOOD);
        for j in 0..50 {
            let c = 86 + (j * 37 % 49) as u8;
            for dx in [-0.56, 0.56] {
                let at = V::new(x + dx, 0.515, -2.9 + 0.202 * j as f32);
                rod(m, at, at + V::Y * 0.001, 0.018, IRON);
                rod(brass, at, at + V::Y * 0.002, 0.012, BRASS);
            }
            bridge.add_shape(
                &plank,
                V::new(x, 0.46, -2.9 + 0.202 * j as f32),
                Quat::IDENTITY,
                [c, c / 2, c / 4, 255],
            );
        }
        for d in [-1., 1.] {
            let edge = x + 0.712 * d;
            fence(m, brass, V::new(edge, 0., -2.94), V::new(edge, 0., 7.04), 7);
            g.add_box(
                V::new(x + 0.73 * d, 0.35, 2.05),
                V::new(0.047, 0.06, 5.05),
                BONE,
            );
        }
    }
}

fn chute(flume: &mut MeshBuilder, w: &mut MeshBuilder, m: &mut MeshBuilder) {
    let crest = trip::PLATFORM;
    w.add_box(
        crest + V::new(0., -0.12, -0.84),
        V::new(1.01, 0.12, 0.86),
        WOOD,
    );
    for d in [-1., 1.] {
        let top = crest + V::X * (d * 0.81);
        for z in [-1.54, 0.] {
            let post = top + V::Z * z;
            let post_height = post.y + 1.16 - 0.52;
            w.add_box(
                post - V::Y * 1.98,
                V::new(0.097, post_height * 0.5, 0.097),
                WOOD,
            );
            m.add_shape(
                &Shape::sphere(0.11, 10),
                post + V::Y * 1.19,
                Quat::IDENTITY,
                BRASS,
            );
        }
        for h in [0.36, 0.73, 1.06] {
            rod(
                m,
                top + V::Y * h,
                top + V::Y * h - V::Z * 1.54,
                0.041,
                BRASS,
            );
        }
        let foot = V::new(d * 0.76, 0., 0.12);
        rod(w, foot, top, 0.135, WOOD);
        rod(w, foot, foot - V::Z * 3.3 + V::Y * 2.0, 0.085, WOOD);
        let joint = foot + (top - foot) * 0.26;
        let brace = top - V::Y * 2.5;
        rod(w, brace, joint, 0.097, WOOD);
        for end in [joint, brace] {
            let axis = V::X * d;
            rod(m, end - axis * 0.11, end + axis * 0.14, 0.066, BRASS);
            rod(m, end + axis * 0.14, end + axis * 0.16, 0.039, IRON);
        }
    }
    for i in 0..17 {
        let at = crest - V::Z * 1.55 - V::Y * (i as f32 * 0.29);
        rod(m, at - V::X * 0.8, at + V::X * 0.8, 0.048, BRASS);
    }
    // A straight timber flume with a circular run-out at the waterline.
    use trip::{curve, SLOPE};
    let mut a = crest;
    let up = |angle| Quat::from_axis_angle(V::X, angle).rotate(V::Y);
    let mut previous = up(SLOPE);
    for i in 0..=32 {
        let angle = SLOPE * (1. - i as f32 / 32.);
        let b = curve(angle);
        let v = b - a;
        let pitch = atan2(-v.y, v.z);
        for (x, y, width, height, c) in [
            (0., 0., 0.66, 0.073, [114, 84, 51, 255]),
            (-0.705, 0.11, 0.073, 0.22, WOOD),
            (0.705, 0.11, 0.073, 0.22, WOOD),
        ] {
            let mid =
                (a + b) * 0.5 + V::X * x + Quat::from_axis_angle(V::X, pitch).rotate(V::Y * y);
            flume.add_oriented_box(
                mid,
                V::new(width, height, v.length() * 0.5 + 0.02),
                0.,
                pitch,
                0.,
                c,
            );
        }
        for d in [-1., 1.] {
            for (x, y, r) in [(0.71, 0.352, 0.047), (0.575, 0.085, 0.019)] {
                let offset = V::X * (x * d);
                rod(
                    m,
                    a + offset + previous * y,
                    b + offset + up(angle) * y,
                    r,
                    BRASS,
                );
            }
        }
        previous = up(angle);
        a = b;
    }
}

fn balconies(g: &mut MeshBuilder, m: &mut MeshBuilder, l: &mut MeshBuilder) {
    for (x, d) in GALLERIES {
        g.add_box(
            V::new(x - 1.8 * d, 5.25, 0.),
            V::new(0.3, 5.25, 14.),
            [84, 61, 44, 255],
        );
        for j in 0..3 {
            let y = 0.5 + j as f32 * 3.45;
            g.add_box(V::new(x, y - 0.19, 0.), V::new(1.6, 0.19, 14.), BONE);
            for i in -5..=5 {
                let a = balcony_post(x, d, j, i);
                rod(g, a, a + V::Y * 3.44, 0.088, BONE);
                g.add_box(
                    a - V::X * d * 2.82 + V::Y * 1.11,
                    V::new(0.065, 1.1, 0.59),
                    IRON,
                );
                let door = a - V::X * d * 2.71;
                for side in [-1., 1.] {
                    g.add_box(
                        door + V::Y * 1.19 + V::Z * side * 0.64,
                        V::new(0.07, 1.19, 0.065),
                        BONE,
                    );
                }
                for height in [2.1, 2.4] {
                    g.add_box(door + V::Y * height, V::new(0.07, 0.06, 0.71), BONE);
                }
                let bracket = a + V::Y * 2.68;
                for side in [-1., 1.] {
                    rod(
                        g,
                        bracket,
                        bracket + V::new(0., 0.54, side * 0.51),
                        0.058,
                        BONE,
                    );
                }
                g.add_box(a + V::Y * 3.17, V::new(0.16, 0.067, 1.3), WOOD);
                g.add_box(a + V::Y * 3.35, V::new(0.24, 0.058, 1.3), BONE);
                rod(
                    m,
                    a + V::Y * 0.18,
                    a + V::Y * 0.18 + V::Z * 2.56,
                    0.036,
                    BONE,
                );
                rod(
                    m,
                    a + V::Y * 2.94 - V::X * d * 0.81,
                    a + V::Y * 3.24 - V::X * d * 0.81,
                    0.012,
                    IRON,
                );
                for k in 0..12 {
                    let foot = a + V::Z * k as f32 * 0.21;
                    rod(m, foot, foot + V::Y * 0.98, 0.029, BONE);
                }
                rod(
                    m,
                    a + V::Y * 0.97,
                    a + V::Y * 0.97 + V::Z * 2.57,
                    0.061,
                    WOOD,
                );
                l.add_shape(&Shape::sphere(0.12, 10), bulb(a, d), Quat::IDENTITY, BONE);
            }
        }
    }
}

fn details(m: &mut MeshBuilder, g: &mut MeshBuilder, w: &mut MeshBuilder) {
    for i in -8..=11 {
        let x = 1.86 * i as f32;
        g.add_box(
            V::new(x, 0.61, -13.74),
            V::new(0.89, 0.49, 0.05),
            [95, 81, 57, 255],
        );
        g.add_box(
            V::new(x, 0.61, -13.67),
            V::new(0.83, 0.43, 0.048),
            [126, 117, 91, 255],
        );
    }
    for x in trip::BRIDGES {
        // A ring and a folded towel on opposite rails of each pool.
        let hook = V::new(x - 0.8, 1.07, 2.45);
        for i in 0..32 {
            let point = |k: i32| {
                let (s, c) = sin_cos(k as f32 * std::f32::consts::TAU / 32.);
                hook + V::new(0., s * 0.30, c * 0.30)
            };
            let stripe = if (i + 1) % 8 < 3 {
                BONE
            } else {
                [218, 29, 9, 255]
            };
            rod(m, point(i), point(i + 1), 0.075, stripe);
        }
        let a = V::new(x + 0.716, 1.15, -0.9);
        g.add_box(a, V::new(0.047, 0.36, 0.26), [225, 221, 185, 255]);
        for offset in [0.23, 0.29] {
            g.add_box(
                a - V::Y * offset,
                V::new(0.049, 0.019, 0.261),
                [21, 60, 78, 255],
            );
        }
    }
    for x in [-7.9, 3.34, 9.2] {
        for d in [-1., 1.] {
            let p = V::new(x + d * 0.335, 0., -2.73);
            rod(m, p, p + V::Y * 0.88, 0.031, BONE);
            for i in 0..10 {
                let handle = |k: i32| {
                    let (s, c) = sin_cos(k as f32 * std::f32::consts::PI / 10.);
                    p + V::new(0., 0.88 + s * 0.29, c * 0.29 - 0.29)
                };
                rod(m, handle(i), handle(i + 1), 0.034, BONE);
            }
            rod(
                m,
                p + V::new(0., 0.51, -0.58),
                p + V::new(0., 0.88, -0.58),
                0.031,
                BONE,
            );
        }
        for y in [0.06, 0.31] {
            w.add_box(V::new(x, y, -2.73), V::new(0.35, 0.03, 0.085), WOOD);
        }
    }
}
