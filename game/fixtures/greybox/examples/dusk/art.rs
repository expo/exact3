//! The road, traveller and distant skyline are built once at producer registration.
use exact_game_3d::{Material, MaterialId, Shape, ShapeId, Solid, Solids, SurfacePattern};
use exact_game_core::math::{sin_cos, Quat, Vec3 as V};
use exact_game_mesh_gen::MeshBuilder;

pub const UNLIT: [f32; 3] = [160.0, 1500.0, 2800.0];

#[derive(Clone, Copy)]
pub enum Part {
    Moor,
    Road,
    Grass,
    Skyline,
    Traveller,
    Cargo,
    Shrine,
    Crystal,
    Halo,
    Boot,
}

impl Part {
    pub fn solid(self) -> Solid {
        Solid::new(ShapeId(self as u32), MaterialId(self as u32))
    }
}

pub fn register(solids: &mut Solids) {
    use Part::*;
    let mut add = |part: Part, shape, material| {
        assert_eq!(solids.shape(shape), ShapeId(part as u32));
        assert_eq!(solids.material(material), MaterialId(part as u32));
    };
    let stone =
        Material::new([0.45, 0.44, 0.43])
            .roughness(0.82)
            .pattern(SurfacePattern::Stone, 1.1, 0.64);
    add(
        Moor,
        Shape::plane(96.0, 96.0),
        Material::new([0.28, 0.16, 0.04])
            .roughness(1.0)
            .pattern(SurfacePattern::Grass, 0.9, 0.9),
    );
    add(Road, path(), stone);
    add(
        Grass,
        meadow(),
        Material::new([1.0; 3])
            .double_sided(true)
            .sway(0.6)
            .roughness(0.85)
            .translucency(0.58),
    );
    add(
        Skyline,
        ruins(),
        Material::new([0.085, 0.12, 0.21]).roughness(0.96),
    );
    add(
        Traveller,
        pilgrim(),
        Material::new([1.0; 3]).roughness(0.82).rim(0.72),
    );
    add(
        Cargo,
        Shape::beveled_cuboid(V::splat(0.5), 0.065),
        Material::new([0.32, 0.13, 0.032]).pattern(SurfacePattern::Planks, 0.3, 1.0),
    );
    add(
        Shrine,
        shrine(),
        Material::new([0.54, 0.33, 0.18]).metallic(0.7),
    );
    add(
        Crystal,
        Shape::lathe(&[[0.0, -0.42], [0.26, -0.10], [0.26, 0.08], [0.0, 0.47]], 6),
        Material::new([0.1, 0.45, 0.9]).emissive(UNLIT),
    );
    add(
        Halo,
        Shape::torus(0.57, 0.012, 48, 6),
        Material::new([1.0, 0.56, 0.14]).emissive([8000.0, 3200.0, 400.0]),
    );
    let mut boot = MeshBuilder::new();
    boot.add_shape(
        &Shape::cylinder(0.096, 0.26, 10),
        V::new(0.0, 0.31, 0.0),
        Quat::IDENTITY,
        [95, 72, 86, 255],
    );
    boot.add_shape(
        &Shape::beveled_cuboid(V::new(0.108, 0.084, 0.16), 0.041),
        V::new(0.0, 0.084, -0.046),
        Quat::IDENTITY,
        [134, 74, 47, 255],
    );
    add(
        Boot,
        boot.finish().unwrap(),
        Material::new([0.26, 0.19, 0.25]),
    );
}

fn path() -> Shape {
    let mut road = MeshBuilder::new();
    let slab = Shape::beveled_cuboid(V::new(0.47, 0.06, 0.35), 0.032);
    for row in 0..34 {
        let z = 5.0 - row as f32 * 0.74;
        for col in -1i32..=1 {
            let n = (row * 17 + col * 39).rem_euclid(51);
            let x = col as f32 * 0.965 + sin_cos(row as f32 * 0.53).0 * 0.06;
            let shade = 155 + n as u8;
            road.add_shape(
                &slab,
                V::new(x, -0.05, z),
                Quat::IDENTITY,
                [shade, shade, shade, 255],
            );
        }
    }
    road.finish().unwrap()
}

fn meadow() -> Shape {
    let mut field = MeshBuilder::new();
    let tuft = Shape::grass_tuft(8, 0.29, 0.34);
    let head = Shape::sphere(0.04, 6);
    for i in 0..2200 {
        let (s, c) = sin_cos(2.399963 * i as f32);
        let x = (1.33 + 0.0028 * i as f32 + s * 0.18) * if i % 2 == 0 { 1.0 } else { -1.0 };
        let z = 11.5 * c - 7.0 + 0.24 * sin_cos(i as f32 * 13.7).0;
        field.add_shape(
            &tuft,
            V::new(x, 0.0, z),
            Quat::from_axis_angle(V::Y, s * 3.0),
            [254, (143.0 + 66.0 * s) as u8, 18, 255],
        );
        if i % 5 == 1 {
            field.add_shape(
                &head,
                V::new(x, 0.33 + 0.07 * s, z),
                Quat::IDENTITY,
                [255, 215, 93, 255],
            );
        }
    }
    // A second bank of grasses fills the verge beyond the path on the west.
    for i in 0..700 {
        let (s, c) = sin_cos(i as f32 * 7.013);
        field.add_shape(
            &tuft,
            V::new(-7.1 - 0.012 * i as f32, 0.0, 6.2 * s - 6.0),
            Quat::from_axis_angle(V::Y, c),
            [207, 114, 30, 255],
        );
    }
    field.finish().unwrap()
}

fn ruins() -> Shape {
    let mut skyline = MeshBuilder::new();
    let arch = Shape::arch(5.6, 6.5, 0.55, 1.4, 24);
    for i in -7..=5 {
        let x = i as f32 * 6.7;
        let z = -28.0 + 0.24 * x;
        if i != -2 && i != 1 {
            skyline.add_shape(
                &arch,
                V::new(x, -2.0, z),
                Quat::from_axis_angle(V::Y, -0.24),
                [165, 153, 155, 255],
            );
        }
        if i % 3 == 0 {
            skyline.add_box(
                V::new(x - 3.24, 1.5, z - 0.8),
                V::new(1.1, 3.8, 1.3),
                [130, 140, 160, 255],
            );
            skyline.add_shape(
                &Shape::cone(1.85, 1.9, 6),
                V::new(x - 3.24, 7.2, z - 0.8),
                Quat::IDENTITY,
                [75, 80, 115, 255],
            );
        }
    }
    for i in 0..45 {
        let (s, c) = sin_cos(i as f32 * 19.61);
        let x = i as f32 * 5.2 - 114.0;
        let valley = ((x + 26.0).abs() / 34.0).min(1.0);
        let h = 8.0 + (16.0 + 11.0 * s) * valley;
        let center = V::new(x, -5.0, -60.0 + 18.0 * c);
        skyline.add_tapered_cylinder(
            center,
            center + V::new(5.0 * c, h, 0.0),
            18.0,
            0.5 + s * 0.45,
            6,
            true,
            [82, 86, 144, 255],
        );
    }
    for i in 0..54 {
        let (s, c) = sin_cos(i as f32 * 2.407);
        let x = -23.0 - 2.1 * s;
        let z = -23.0 + 0.73 * i as f32;
        let half = 1.8 + 1.2 * c;
        skyline.add_shape(
            &Shape::cone(half * 0.65, half, 7),
            V::new(x, half - 0.1, z),
            Quat::IDENTITY,
            [22, 49, 49, 255],
        );
    }
    for i in 0..124 {
        let (s, c) = sin_cos(i as f32 * 2.28);
        let x = i as f32 * 0.65 - 63.0;
        let z = -22.0 - 1.45 * c;
        let h = (1.8 + 1.28 * s) * if x < -22.0 { 2.0 } else { 1.0 };
        for j in 0..3 {
            let y = h * j as f32 * 0.22;
            let half = h * (0.42 - j as f32 * 0.04);
            skyline.add_shape(
                &Shape::cone(half * 0.69, half, 7),
                V::new(x, y + half - 0.13, z),
                Quat::IDENTITY,
                [30, 54, 65, 255],
            );
        }
    }
    skyline.finish().unwrap()
}

fn pilgrim() -> Shape {
    let mut body = MeshBuilder::new();
    let cloth = [238, 19, 9, 255];
    let leather = [18, 13, 25, 255];
    let gold = [255, 149, 26, 255];
    let mut layer = |profile: &[[f32; 2]], colour| {
        body.add_shape(&Shape::lathe(profile, 16), V::ZERO, Quat::IDENTITY, colour);
    };
    layer(
        &[[0.46, -0.48], [0.31, 0.18], [0.23, 0.39], [0.0, 0.43]],
        cloth,
    );
    layer(&[[0.465, -0.49], [0.463, -0.45]], gold);
    layer(
        &[[0.32, 0.15], [0.38, 0.18], [0.25, 0.38], [0.0, 0.4]],
        [248, 45, 8, 255],
    );
    layer(&[[0.21, 0.30], [0.22, 0.58], [0.10, 0.71]], leather);
    layer(
        &[[0.48, 0.55], [0.42, 0.61], [0.09, 0.87], [0.0, 0.9]],
        [240, 122, 32, 255],
    );
    layer(&[[0.49, 0.535], [0.488, 0.552]], leather);
    layer(&[[0.445, 0.603], [0.403, 0.641]], gold);
    layer(&[[0.106, 0.86], [0.105, 0.88], [0.02, 0.92]], gold);
    layer(&[[0.452, -0.41], [0.45, -0.398]], gold);
    layer(&[[0.35, 0.16], [0.39, 0.18]], gold);
    for side in [-1.0, 1.0] {
        body.add_shape(
            &Shape::sphere(0.027, 8),
            V::new(side * 0.084, 0.463, -0.202),
            Quat::IDENTITY,
            gold,
        );
    }
    body.add_shape(
        &Shape::torus(0.11, 0.018, 18, 6),
        V::new(0.0, -0.07, 0.385),
        Quat::from_axis_angle(V::X, 1.35),
        gold,
    );
    body.add_shape(
        &Shape::sphere(0.044, 8),
        V::new(0.0, -0.07, 0.39),
        Quat::IDENTITY,
        gold,
    );
    body.finish().unwrap()
}

fn shrine() -> Shape {
    let mut base = MeshBuilder::new();
    base.add_shape(
        &Shape::lathe(
            &[
                [0.56, -0.75],
                [0.56, -0.66],
                [0.42, -0.62],
                [0.29, -0.46],
                [0.36, -0.43],
                [0.36, -0.40],
            ],
            12,
        ),
        V::ZERO,
        Quat::IDENTITY,
        [255; 4],
    );
    for i in 0..6 {
        let (s, c) = sin_cos(i as f32 * std::f32::consts::FRAC_PI_3);
        let p = V::new(s * 0.34, -0.58, c * 0.34);
        base.add_tapered_cylinder(
            p,
            p + V::new(s * 0.11, 0.52, c * 0.11),
            0.085,
            0.01,
            5,
            true,
            [255; 4],
        );
    }
    base.finish().unwrap()
}
