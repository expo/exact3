use super::*;
use math::Quat;

pub const SOLID: u32 = 1;
pub const SPAWNS: [[f32; 2]; 10] = [
    [0., 18.],
    [0., -18.],
    [-18., 0.],
    [18., 0.],
    [-18., 18.],
    [18., -18.],
    [18., 18.],
    [-18., -18.],
    [-8., 18.],
    [8., -18.],
];

/// Box centres and full extents in metres. Only the ramp turns about X.
pub struct Block {
    pub centre: Vec3,
    pub size: Vec3,
    pub tilt: f32,
}
const fn block(x: f32, y: f32, z: f32, width: f32, height: f32, depth: f32) -> Block {
    Block {
        centre: Vec3::new(x, y, z),
        size: Vec3::new(width, height, depth),
        tilt: 0.,
    }
}
pub const BLOCKS: &[Block] = &[
    block(0., -0.5, 0., 46., 1., 46.),
    block(0., 2.5, -22.5, 46., 5., 1.),
    block(0., 2.5, 22.5, 46., 5., 1.),
    block(-22.5, 2.5, 0., 1., 5., 44.),
    block(22.5, 2.5, 0., 1., 5., 44.),
    block(0., 1.3, 0., 5., 2.6, 5.),
    Block {
        tilt: 0.40,
        ..block(0., 1.3, 5.6, 3., 0.4, 6.8)
    },
    block(-9., 1.4, -4., 1., 2.8, 5.),
    block(9., 1.4, 4., 1., 2.8, 5.),
    block(-5., 1.4, 11., 5., 2.8, 1.),
    block(5., 1.4, -11., 5., 2.8, 1.),
    block(-3.5, 0.5, 14., 1.6, 1., 1.6),
    block(3.5, 0.5, -14., 1.6, 1., 1.6),
    block(-14., 0.5, 3., 1.6, 1., 1.6),
    block(14., 0.5, -3., 1.6, 1., 1.6),
    block(-14., 0.9, -14., 2.4, 1.8, 2.4),
    block(14., 0.9, 14., 2.4, 1.8, 2.4),
    block(13., 0.5, 15.8, 1.2, 1., 1.2),
    block(-13., 0.5, -15.8, 1.2, 1., 1.2),
    block(0., 0.6, 9.5, 4., 1.2, 0.6),
    block(0., 0.6, -9.5, 4., 1.2, 0.6),
    block(-17., 0.6, 9., 0.6, 1.2, 4.),
    block(17., 0.6, -9., 0.6, 1.2, 4.),
];

pub(crate) fn build(w: &mut World) {
    for b in BLOCKS {
        let pose = Pose {
            rotation: Quat::from_axis_angle(Vec3::X, b.tilt),
            ..at(b.centre)
        };
        let mut shape = physics::BodyShape::new(physics::Shape::Box { half: b.size * 0.5 });
        shape.layers = SOLID;
        physics::spawn_body(
            w,
            physics::BodyDef::new(physics::Motion::Static, pose),
            &[shape],
        )
        .expect("arena block");
    }
}

pub(crate) fn cover_points() -> Vec<Vec3> {
    let mut points = Vec::new();
    for block in &BLOCKS[5..] {
        if block.tilt != 0. || block.size.y < 1. {
            continue;
        }
        let x = block.size.x * 0.5 + 0.8;
        let z = block.size.z * 0.5 + 0.8;
        for (dx, dz) in [(x, 0.), (-x, 0.), (0., z), (0., -z)] {
            let p = Vec3::new(block.centre.x + dx, 0.9, block.centre.z + dz);
            if p.x.abs() < 21. && p.z.abs() < 21. {
                points.push(p);
            }
        }
    }
    points
}
