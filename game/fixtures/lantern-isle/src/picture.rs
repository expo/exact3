use super::{island, level, Piece, RADIUS};
use exact_game_asset::model::{ModelRecord, VERTEX};
use exact_game_core::{
    math::{atan2, sin_cos, Pose, Quat, Vec3},
    Camera, Lens, Present, Read, ViewTick,
};
use exact_game_mesh::{Mesh, Meshes, Model, ModelId, Part, Vertex};
use exact_game_physics_3d::TriMesh3D;
use exact_game_physics_heightfields::Heightfield;
use exact_game_render_core::Renderer;

fn model(vertices: Vec<Vertex>, indices: Vec<u32>) -> Model {
    let part = Part {
        indices: 0..indices.len() as u32,
        pose: Pose::IDENTITY,
        tint: [255; 4],
    };
    Model {
        vertices,
        indices,
        parts: vec![part],
    }
}

fn surface(mesh: TriMesh3D, colour: impl Fn(Vec3) -> [u8; 4]) -> Model {
    let (v, t) = mesh.topology();
    let vertices = v
        .iter()
        .map(|&position| Vertex {
            position,
            colour: colour(position),
        })
        .collect();
    model(vertices, t.iter().flatten().copied().collect())
}

/// The glTF bake flattens the crate into one indexed, vertex-coloured part.
fn cargo() -> Model {
    let record = ModelRecord::read(include_bytes!(concat!(env!("OUT_DIR"), "/crate.model")))
        .expect("baked crate");
    let vertices = record
        .vertices()
        .chunks_exact(VERTEX)
        .map(|row| {
            let f = |offset| f32::from_le_bytes(row[offset..offset + 4].try_into().unwrap());
            Vertex {
                position: Vec3::new(f(0), f(4), f(8)),
                colour: row[24..28].try_into().unwrap(),
            }
        })
        .collect();
    let indices = record
        .indices()
        .chunks_exact(4)
        .map(|i| u32::from_le_bytes(i.try_into().unwrap()))
        .collect();
    model(vertices, indices)
}

fn lantern() -> Model {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for row in 0..=8 {
        let (y, ring) = sin_cos((row as f32 / 8. - 0.5) * std::f32::consts::PI);
        for col in 0..12 {
            let (x, z) = sin_cos(col as f32 / 12. * std::f32::consts::TAU);
            let n = Vec3::new(ring * x, y, ring * z);
            vertices.push(Vertex {
                position: n * RADIUS,
                colour: [255, (180. + y * 24.) as u8, 31, 255],
            });
            if row < 8 {
                let a = row * 12 + col;
                let b = row * 12 + (col + 1) % 12;
                indices.extend([a, b, a + 12, b, b + 12, a + 12]);
            }
        }
    }
    model(vertices, indices)
}

pub fn producers(r: &mut Renderer) {
    let mut meshes = Meshes::new();
    meshes.model(surface(island(level().seed), |p| {
        if p.y < 1. {
            [31, 102, 20, 255]
        } else {
            [153, 115, 51, 255]
        }
    }));
    meshes.model(cargo());
    let rock = TriMesh3D::heightfield(
        [2; 2],
        [-0.45, -0.4],
        [0.45, 0.4],
        &[0., 0.2, 0., 0.2, 0.65, 0.2, 0., 0.2, 0.],
    )
    .expect("rock surface");
    meshes.model(surface(rock, |p| {
        let c = (68. + p.y * 42.) as u8;
        [c, c + 5, c + 20, 255]
    }));
    meshes.model(lantern());
    let water = [[-512., -512.], [-512., 512.], [512., 512.], [512., -512.]].map(|[x, z]| Vertex {
        position: Vec3::new(x, -1., z),
        colour: [38, 56, 77, 255],
    });
    meshes.model(model(water.to_vec(), vec![0, 1, 2, 0, 2, 3]));
    r.add(meshes);
}

pub fn present(w: &Read, p: &mut Present) {
    p.global(|out| {
        out.instance("water").look(Mesh {
            model: ModelId(4),
            tint: [255; 4],
        });
    });
    p.each::<Piece>(w, |_, piece, out| {
        let id = match piece {
            Piece::Ground => 0,
            Piece::Crate => 1,
            Piece::Rock => 2,
            Piece::Lantern(_) => 3,
        };
        out.look(Mesh {
            model: ModelId(id),
            tint: [255; 4],
        });
    });
}

pub fn view(v: &mut ViewTick) {
    let camera = Pose {
        translation: Vec3::new(-9., 9., 12.),
        rotation: Quat::from_axis_angle(Vec3::Y, atan2(-9., 12.))
            * Quat::from_axis_angle(Vec3::X, -atan2(8.4, 15.)),
        ..Pose::IDENTITY
    };
    v.camera(Camera::new(camera, Lens::perspective(0.95, 0.1)));
}
