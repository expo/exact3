//! A hand with an attachment, shared by native and page checks.
#![allow(dead_code)]
use exact_game_3d::{Animate, AnimationState, AtJoint, ModelLook};
use exact_game_asset::{animation::AnimatedModel, model, Model};
use exact_game_clips::{Clip, ClipId, FrameClips, Library, Mode, Playback, Playing};
use exact_game_core::math::{Lerp, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_render_core::{Renderer, ViewMath};
#[path = "../animation_scene/mod.rs"]
pub mod animation_scene;

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Args {
    pub count: u32,
    pub playing: u32,
    pub shared_host: bool,
    pub model: u64,
    pub absent_name: bool,
    pub chain: u8,
    pub wrong_scope: bool,
    pub overlay: bool,
    pub skinned: bool,
    pub light: bool,
    pub shadows: bool,
    pub attached: bool,
    pub offset: f32,
    pub crowd: bool,
    pub stand: bool,
    pub missing: bool,
    pub unrelated: u32,
    pub solids: bool,
    pub blended: bool,
}
impl Default for Args {
    fn default() -> Self {
        Self {
            count: 1,
            playing: 1,
            shared_host: false,
            model: 1,
            absent_name: false,
            chain: 0,
            wrong_scope: false,
            overlay: false,
            skinned: false,
            light: false,
            shadows: false,
            attached: true,
            offset: 0.0,
            crowd: false,
            stand: false,
            missing: false,
            unrelated: 0,
            solids: false,
            blended: false,
        }
    }
}
components! { resources: [Args] }
pub struct Scene;
pub fn entity(index: u32) -> Entity {
    Entity {
        index,
        generation: 0,
    }
}
pub fn wrist() -> String {
    AnimatedModel::read(&animation_scene::record())
        .unwrap()
        .node(1)
        .unwrap()
        .name
        .into()
}
fn attachment(a: Args, host: u32) -> AtJoint {
    let host = if a.shared_host { 0 } else { host };
    let joint = AtJoint::new(
        entity(if a.chain == 2 { a.count + host } else { host }),
        if a.absent_name {
            "absent".into()
        } else if a.crowd {
            "joint".into()
        } else {
            wrist()
        },
    );
    let joint = joint.offset(Pose {
        translation: Vec3::new(0.0, 0.0, a.offset),
        ..Pose::IDENTITY
    });
    if a.wrong_scope {
        joint.in_view(ViewId(0))
    } else {
        joint
    }
}
impl Game for Scene {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_clips::list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::animation_list())
            .list(exact_game_3d::socket_list())
            .list(exact_game_3d::lamp_list())
    }
    fn setup(w: &mut World, a: &Args) {
        w.insert_resource(*a);
        w.insert_resource(
            Library::new(vec![Clip::build("turn", 1).finish().unwrap()], vec![]).unwrap(),
        );
        for i in 0..a.count {
            let host = w.spawn(Transform::default());
            let mut playing = Playing::new(ClipId::of("turn"), Mode::Once);
            if i >= a.playing {
                playing.set_rate(0);
            }
            w.insert(host, playing);
        }
        for _ in 0..a.count {
            let e = w.spawn(Transform(Pose {
                translation: Vec3::new(1000.0, 0.0, 0.0),
                ..Pose::IDENTITY
            }));
            if a.skinned {
                w.insert(e, Playing::new(ClipId::of("turn"), Mode::Once));
            }
        }
        for _ in 0..a.unrelated {
            let e = w.spawn(Transform(Pose::IDENTITY));
            if !a.solids {
                w.insert(e, Playing::new(ClipId::of("turn"), Mode::Once));
            }
        }
    }
    fn tick(w: &mut World, _: &Input, _: &Args) {
        exact_game_clips::advance_into(w, &mut Vec::new());
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let a = *w.resource::<Args>();
        let library = w.resource::<Library>();
        p.global(|out| {
            out.instance("sun").look(
                exact_game_3d::Sun::new(
                    Vec3::new(-0.7, -0.3, -1.0),
                    if a.shadows || a.missing { 1000.0 } else { 0.0 },
                )
                .shadows(a.shadows),
            );
            if a.shadows || a.light {
                out.instance("receiver").look(exact_game_3d::Solid::new(
                    exact_game_3d::ShapeId(0),
                    exact_game_3d::MaterialId(0),
                ));
            }
        });
        p.each::<Transform>(w, |e, _, out| {
            if e.index < a.count || e.index >= a.count * 2 && !a.solids {
                out.look(ModelLook::of(Model(a.model)));
                if let Some(playing) = w.get::<Playing>(e) {
                    out.look(Animate(FrameClips::read(
                        &library,
                        Playback::Playing(&playing),
                    )));
                }
                if a.chain == 1 {
                    out.look(AtJoint::new(entity(a.count + e.index), wrist()));
                }
            } else if e.index >= a.count * 2 {
                out.look(exact_game_3d::Solid::new(
                    exact_game_3d::ShapeId(0),
                    exact_game_3d::MaterialId(0),
                ));
            } else if !a.overlay {
                let look = ModelLook::of(Model(if a.skinned { 1 } else { 2 })).emissive(
                    if a.blended && e.index % 2 == 1 {
                        [0.0, 0.0, 4.0]
                    } else if a.light {
                        [0.0; 3]
                    } else {
                        [4.0, 0.0, 0.0]
                    },
                );
                let look = if a.missing {
                    look.base([1.0, 0.0, 0.0, 1.0])
                } else {
                    look
                };
                out.look(if a.stand {
                    look.stand_in(exact_game_3d::Solid::new(
                        exact_game_3d::ShapeId(1),
                        exact_game_3d::MaterialId(1),
                    ))
                } else {
                    look
                });
                if a.attached {
                    out.look(attachment(a, e.index - a.count));
                }
                if a.skinned {
                    out.look(Animate(FrameClips::read(
                        &library,
                        Playback::Playing(&w.require::<Playing>(e)),
                    )));
                }
                if a.light {
                    out.look(exact_game_3d::Lamp::new([0.0, 1.0, 0.0], 10.0, 0.65));
                }
            }
        });
    }
    fn view(w: &Read, v: &mut ViewTick) {
        v.camera(camera());
        let a = *w.resource::<Args>();
        if a.shadows || a.missing {
            use exact_game_post::ViewPost;
            v.post(exact_game_post::Grade {
                exposure: -8.0,
                ..Default::default()
            });
        }
        if a.overlay {
            v.instance("sword")
                .look(ModelLook::of(Model(2)).emissive([4.0, 0.0, 0.0]))
                .look(attachment(a, 0));
        }
    }
}
pub fn camera() -> Camera {
    Camera::new(
        Pose {
            translation: Vec3::new(0.0, 0.0, 5.0),
            ..Pose::IDENTITY
        },
        Lens::orthographic(4.0),
    )
}
pub fn sword() -> Vec<u8> {
    sword_alpha(false)
}
pub fn sword_alpha(blended: bool) -> Vec<u8> {
    let mut vertices = Vec::new();
    for (x, y) in [
        (-0.12f32, -0.12f32),
        (0.12, -0.12),
        (0.12, 0.12),
        (-0.12, 0.12),
    ] {
        for f in [x, y, 0.0, 0.0, 0.0, 1.0] {
            vertices.extend(f.to_le_bytes());
        }
        vertices.extend([255; 4]);
        vertices.extend([0; 8]);
    }
    model::write(
        &vertices,
        &[0, 1, 2, 0, 2, 3],
        &[model::Part {
            vertices: [0, 4],
            indices: [0, 6],
            material: 0,
            bounds: [[-0.12, -0.12, 0.0], [0.12, 0.12, 0.0]],
        }],
        &[model::Material {
            base: [1.0, 1.0, 1.0, if blended { 0.5 } else { 1.0 }],
            emissive: [0.0; 3],
            metallic: 0.0,
            roughness: 0.5,
            cutoff: 0.0,
            flags: if blended { 6 } else { 4 },
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            pictures: [[model::NONE, 0]; 5],
        }],
        &[],
        &[],
    )
    .unwrap()
}
pub fn setup(a: Args) -> (Sim, View, Renderer, AnimationState) {
    setup_record(a, animation_scene::record())
}
pub fn setup_record(a: Args, arm: Vec<u8>) -> (Sim, View, Renderer, AnimationState) {
    if a.light {
        setup_record_lamps::<true>(a, arm)
    } else {
        setup_record_lamps::<false>(a, arm)
    }
}
fn setup_record_lamps<const LAMPS: bool>(
    a: Args,
    arm: Vec<u8>,
) -> (Sim, View, Renderer, AnimationState) {
    let (mut r, state, refused) = animation_scene::renderer_options::<LAMPS, true>(
        animation_scene::Args {
            count: a.count * 2,
            playing: a.playing,
            shadows: a.shadows || a.light || a.solids,
        },
        vec![(1, arm), (2, sword())],
        true,
        a.count * 2 + a.unrelated + 1,
        128,
    );
    assert!(refused.is_none());
    let mut sim = Sim::new::<Scene>(a, 1, Identity::default()).unwrap();
    let mut v = View::new(
        ViewId(0),
        Size {
            width: 96.0,
            height: 64.0,
        },
        1.0,
    )
    .lit();
    r.advance(&mut sim, &mut [&mut v], 0, &Settings::default());
    r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
    (sim, v, r, state.unwrap())
}
pub fn centre(phase: f32) -> [f32; 2] {
    let a = Quat::IDENTITY.lerp(
        Quat::from_axis_angle(Vec3::Z, core::f32::consts::FRAC_PI_2),
        phase,
    );
    let p = ViewMath::of(&camera(), [96, 64])
        .project(a.rotate(Vec3::X))
        .unwrap();
    [p[0], p[1]]
}
pub fn light_frames() -> Vec<exact_gpu_device::Frame> {
    let (sim, view, mut r, _) = setup_record_lamps::<true>(
        Args {
            light: true,
            ..Args::default()
        },
        animation_scene::record(),
    );
    [0.25, 0.5, 1.0]
        .into_iter()
        .enumerate()
        .map(|(i, phase)| animation_scene::frame(&sim, &view, &mut r, phase, i == 0))
        .collect()
}
pub fn frames() -> Vec<exact_gpu_device::Frame> {
    let (sim, view, mut r, _) = setup_record_lamps::<false>(
        Args {
            shadows: true,
            ..Args::default()
        },
        animation_scene::record(),
    );
    [0.0, 0.5]
        .into_iter()
        .enumerate()
        .map(|(i, phase)| animation_scene::frame(&sim, &view, &mut r, phase, i == 0))
        .collect()
}

/// Full frames of 64 playing characters, each with 64 palette entries and a socket.
pub fn benchmark(loops: u32) -> u32 {
    let (sim, view, mut r, _) = setup_record_lamps::<false>(
        Args {
            count: 64,
            playing: 64,
            crowd: true,
            ..Args::default()
        },
        animation_scene::unhex(include_str!("../crowd.hex")),
    );
    animation_scene::frame(&sim, &view, &mut r, 0.0, true);
    let mut bytes = 0u32;
    for n in 0..loops {
        bytes = bytes.wrapping_add(
            std::hint::black_box(animation_scene::frame(
                &sim,
                &view,
                &mut r,
                (n % 100) as f32 / 100.0,
                false,
            ))
            .bytes
            .len() as u32,
        );
    }
    bytes
}
