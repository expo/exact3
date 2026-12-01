#![allow(dead_code)]

use exact_game_asset::animation::{self, Animation, Binding, CurveKey, Joint, Motion, RigNode};
use exact_game_asset::model::{self, Material, Node, Part, NONE};
use exact_game_asset::skeleton::Matrix;
use exact_game_clips::{Clip, Interp, Key, Kind, Value};
use exact_game_core::math::{Pose, Quat, Vec3};

pub fn keys(node: usize, track: usize, clip: usize, interpolation: u32) -> Vec<CurveKey> {
    [0, 2, 5, 9]
        .into_iter()
        .enumerate()
        .map(|(i, tick)| {
            let a = (i + node + clip) as f32 * 0.07;
            let value = if track == 1 {
                Quat::from_axis_angle(Vec3::Z, a).pack()
            } else {
                [a + 1.0, a * 0.5 + 1.0, 1.0, 0.0]
            };
            let tangent = if interpolation == 2 {
                [0.01, -0.02, 0.01, 0.0]
            } else {
                [0.0; 4]
            };
            CurveKey {
                tick,
                interpolation,
                value,
                out: tangent,
                into: tangent,
            }
        })
        .collect()
}
pub fn named(k: CurveKey) -> Key {
    Key {
        tick: k.tick,
        value: k.value,
        interp: match k.interpolation {
            0 => Interp::Step,
            1 => Interp::Linear,
            _ => Interp::Cubic {
                out: k.out,
                into: k.into,
            },
        },
    }
}

pub fn make(count: usize, interpolation: u32) -> (Vec<u8>, Vec<Clip>) {
    make_with_joints(count, interpolation, &(0..count as u32).collect::<Vec<_>>())
}

pub fn make_with_joints(
    count: usize,
    interpolation: u32,
    joint_nodes: &[u32],
) -> (Vec<u8>, Vec<Clip>) {
    let nodes: Vec<_> = (0..count)
        .map(|n| RigNode {
            parent: NONE,
            source: n as u32,
            name: "joint",
            rest: Pose::IDENTITY,
        })
        .collect();
    let geometry_nodes: Vec<_> = (0..count)
        .map(|_| Node {
            name: 0,
            parent: NONE,
            mesh: NONE,
            matrix: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
        })
        .collect();
    let vertex: Vec<u8> = [0.0f32, 0.0, 0.0, 0.0, 0.0, 1.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .chain([255; 4])
        .chain([0; 8])
        .collect();
    let part = Part {
        vertices: [0, 1],
        indices: [0, 3],
        material: 0,
        bounds: [[0.0; 3]; 2],
    };
    let material = Material {
        base: [1.0; 4],
        emissive: [0.0; 3],
        metallic: 0.0,
        roughness: 1.0,
        cutoff: 0.5,
        flags: 0,
        normal_scale: 1.0,
        occlusion_strength: 1.0,
        pictures: [[NONE, 0]; 5],
    };
    let geometry =
        model::write(&vertex, &[0; 3], &[part], &[material], &geometry_nodes, &[]).unwrap();
    let joints: Vec<_> = joint_nodes
        .iter()
        .enumerate()
        .map(|(i, &node)| Joint {
            node,
            parent: NONE,
            inverse_bind: if joint_nodes[..i].contains(&node) {
                Matrix::of(Pose {
                    translation: Vec3::X * i as f32,
                    ..Pose::IDENTITY
                })
            } else {
                Matrix::IDENTITY
            },
        })
        .collect();
    let mut clips = Vec::new();
    let mut all_curves = Vec::new();
    for (clip, name) in ["one", "two", "three"].into_iter().enumerate() {
        let curves: Vec<Vec<CurveKey>> = (0..count)
            .flat_map(|node| (0..3).map(move |track| keys(node, track, clip, interpolation)))
            .collect();
        let mut draft = Clip::build(name, 12);
        for node in 0..count {
            for track in 0..3 {
                draft = draft.channel(
                    &format!("n{node}t{track}"),
                    if track == 1 {
                        Kind::Rotation
                    } else {
                        Kind::Vec3
                    },
                    curves[node * 3 + track]
                        .iter()
                        .copied()
                        .map(named)
                        .collect(),
                );
            }
        }
        clips.push(draft.finish().unwrap());
        all_curves.push(curves);
    }
    let animations: Vec<_> = clips
        .iter()
        .zip(&all_curves)
        .map(|(c, curves)| Animation {
            name: c.name(),
            length: c.length(),
            curves,
        })
        .collect();
    let bytes = animation::write(
        &geometry,
        Motion {
            nodes: &nodes,
            joints: &joints,
            clips: &animations,
            bindings: &[Binding {
                node: 0,
                weights: NONE,
            }],
            weights: &[],
        },
    )
    .unwrap();
    (bytes, clips)
}

pub fn small_record() -> Vec<u8> {
    use exact_game_asset::animation::AnimatedModel;
    let (bytes, _) = make(64, 1);
    let model = AnimatedModel::read(&bytes).unwrap();
    let nodes: Vec<_> = (0..64).map(|i| model.node(i).unwrap()).collect();
    let joints: Vec<_> = (0..64).map(|i| model.joint(i).unwrap()).collect();
    let clip = model.clip(0).unwrap();
    let curves: Vec<Vec<_>> = (0..64)
        .flat_map(|n| {
            (0..3).map(move |t| {
                (0..2)
                    .map(|k| clip.curve(n, t).unwrap().key(k).unwrap())
                    .collect()
            })
        })
        .collect();
    let n = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    animation::write(
        &bytes[40..40 + n],
        Motion {
            nodes: &nodes,
            joints: &joints,
            clips: &[Animation {
                name: clip.name,
                length: clip.length,
                curves: &curves,
            }],
            bindings: &[model.binding(0).unwrap()],
            weights: &[],
        },
    )
    .unwrap()
}
