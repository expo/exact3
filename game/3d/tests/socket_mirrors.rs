use crate::animation_scene;
use crate::device;
use exact_game_3d::{AtJoint, ModelLook, Shape};
use exact_game_asset::{animation, model, Model};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Scales {
    now: Vec3,
    socket: bool,
}
components! { resources: [Scales] }
struct Scene;
fn entity(index: u32) -> Entity {
    Entity {
        index,
        generation: 0,
    }
}
impl Game for Scene {
    type Args = Scales;
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::socket_list())
    }
    fn setup(w: &mut World, a: &Scales) {
        w.insert_resource(*a);
        w.spawn(Transform(Pose {
            rotation: Quat::from_axis_angle(Vec3::Y, 0.6) * Quat::from_axis_angle(Vec3::X, 0.4),
            ..Pose::IDENTITY
        }));
        w.spawn(Transform::default());
    }
    fn tick(w: &mut World, _: &Input, _: &Scales) {
        let scale = w.resource::<Scales>().now;
        w.require_mut::<Transform>(entity(0)).0.scale = scale;
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let socket = w.resource::<Scales>().socket;
        p.each::<Transform>(w, |e, _, out| {
            let visible = socket == (e.index == 1);
            out.look(
                ModelLook::of(Model(u64::from(e.index) + 1))
                    .base([1.0, 0.0, 0.0, f32::from(u8::from(visible))])
                    .emissive([4.0, 0.0, 0.0]),
            );
            if e.index == 1 {
                out.look(AtJoint::new(entity(0), "joint"));
            }
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 0.0, 5.0),
                ..Pose::IDENTITY
            },
            Lens::orthographic(4.0),
        ));
    }
}
fn models() -> Vec<(u64, Vec<u8>)> {
    let shape = Shape::cuboid(Vec3::new(0.3, 0.2, 0.15));
    let mut vertices = Vec::new();
    for v in &shape.vertices {
        for f in [
            v.position.x,
            v.position.y,
            v.position.z,
            v.normal.x,
            v.normal.y,
            v.normal.z,
        ] {
            vertices.extend(f.to_le_bytes());
        }
        vertices.extend([255; 4]);
        vertices.extend([0; 8]);
    }
    let geometry = |nodes: &[model::Node]| {
        model::write(
            &vertices,
            &shape.indices,
            &[model::Part {
                vertices: [0, shape.vertices.len() as u32],
                indices: [0, shape.indices.len() as u32],
                material: 0,
                bounds: [[-0.3, -0.2, -0.15], [0.3, 0.2, 0.15]],
            }],
            &[model::Material {
                base: [1.0; 4],
                emissive: [4.0, 0.0, 0.0],
                metallic: 0.0,
                roughness: 0.5,
                cutoff: 0.5,
                flags: 5,
                normal_scale: 1.0,
                occlusion_strength: 1.0,
                pictures: [[model::NONE, 0]; 5],
            }],
            nodes,
            &[],
        )
        .unwrap()
    };
    let host = animation::write(
        &geometry(&[model::Node {
            name: 0,
            parent: model::NONE,
            mesh: 0,
            matrix: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
        }]),
        animation::Motion {
            nodes: &[animation::RigNode {
                parent: model::NONE,
                source: 0,
                name: "joint",
                rest: Pose {
                    translation: Vec3::new(0.55, 0.3, 0.2),
                    ..Pose::IDENTITY
                },
            }],
            joints: &[],
            clips: &[],
            bindings: &[animation::Binding {
                node: 0,
                weights: model::NONE,
            }],
            weights: &[],
        },
    )
    .unwrap();
    vec![(1, host), (2, geometry(&[]))]
}
fn agreement(pairs: impl IntoIterator<Item = (Vec3, Vec3)>) {
    let (mut r, _, refusal) = animation_scene::renderer_options::<false, true>(
        animation_scene::Args::default(),
        models(),
        true,
        2,
        4,
    );
    assert!(refusal.is_none());
    let mut sim = Sim::new::<Scene>(
        Scales {
            now: Vec3::ONE,
            socket: false,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 96.0,
            height: 64.0,
        },
        1.0,
    )
    .lit();
    let mut gpu = device::device().expect("adapter");
    let mut visible = 0;
    let mut checked = 0;
    for (n, (before, now)) in pairs.into_iter().enumerate() {
        sim.edit(|w| {
            w.require_mut::<Transform>(entity(0)).0.scale = before;
            *w.resource_mut::<Scales>() = Scales { now, socket: false };
        });
        r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        let host = animation_scene::frame(&sim, &view, &mut r, 0.25, n == 0);
        sim.edit(|w| w.resource_mut::<Scales>().socket = true);
        r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        let socket = animation_scene::frame(&sim, &view, &mut r, 0.25, false);
        let images = device::draw(&mut gpu, &[host, socket]);
        let mask = |image: &[u8]| {
            image
                .chunks_exact(4)
                .map(|p| p[0] > 100 && p[1] < 10)
                .collect::<Vec<_>>()
        };
        let (host, socket) = (mask(&images[0]), mask(&images[1]));
        visible += usize::from(host.iter().any(|p| *p));
        checked += 1;
        let difference = host.iter().zip(&socket).filter(|(a, b)| a != b).count();
        assert!(
            difference <= 2,
            "before={before:?}, now={now:?}: {difference} pixels differ"
        );
    }
    assert!(visible > 0, "host pixels must be visible");
    println!("{checked} scale pairs agree; {visible} have visible host pixels");
}
#[test]
fn host_and_socket_mirror_one_axis() {
    agreement([(Vec3::ONE, Vec3::new(1.0, -1.0, 1.0))]);
}
#[test]
#[ignore = "all mirror axes draw hourly"]
fn host_and_socket_mirror_each_axis() {
    agreement(
        [
            Vec3::new(-1.0, 1.0, 1.0),
            Vec3::new(1.0, -1.0, 1.0),
            Vec3::new(1.0, 1.0, -1.0),
        ]
        .map(|s| (Vec3::ONE, s)),
    );
}
#[test]
#[ignore = "all scale sign pairs draw hourly"]
fn host_and_socket_mirror_all_scale_signs() {
    let values = [1.0, -1.0, 0.0, -0.0];
    let scales: Vec<_> = values
        .into_iter()
        .flat_map(|x| {
            values
                .into_iter()
                .flat_map(move |y| values.map(|z| Vec3::new(x, y, z)))
        })
        .collect();
    agreement(
        scales
            .iter()
            .flat_map(|a| scales.iter().map(move |b| (*a, *b))),
    );
}
