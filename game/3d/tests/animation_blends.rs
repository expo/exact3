use crate::animation_reference as reference;
use crate::animation_scene;
use crate::device;
use exact_game_3d::{Animate, ModelLook, Sun};
use exact_game_asset::animation::{write, AnimatedModel, Animation, Motion};
use exact_game_asset::Model;
use exact_game_clips::{
    Blending, Clip, ClipId, Fading, FrameClips, Library, Mode, Playback, Playing, Space, SpaceId,
};
use exact_game_core::math::Vec3;
use exact_game_core::*;

fn library() -> Library {
    Library::new(
        ["turn", "rest", "lean"]
            .map(|n| Clip::build(n, 1).finish().unwrap())
            .to_vec(),
        vec![Space::plane(
            "mix",
            &[
                ([0.0, 0.0], ClipId::of("turn")),
                ([1.0, 0.0], ClipId::of("rest")),
                ([0.0, 1.0], ClipId::of("lean")),
            ],
            &[[0, 1, 2]],
        )],
    )
    .unwrap()
}
fn playback() -> (Playing, Fading, Blending) {
    let mut playing = Playing::new(ClipId::of("turn"), Mode::Loop);
    playing.seek(16384);
    let mut from = Playing::new(ClipId::of("rest"), Mode::Loop);
    from.seek(16384);
    (
        playing,
        Fading {
            from,
            elapsed: 0,
            ticks: 1,
            ease: Curve::EaseInOut,
        },
        Blending::new(SpaceId::of("mix"), [0.25, 0.25]),
    )
}
struct Scene;
impl Game for Scene {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_clips::list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::animation_list())
    }
    fn setup(w: &mut World, args: &u32) {
        w.insert_resource(library());
        let e = w.spawn(Transform::default());
        let (playing, fade, blend) = playback();
        w.insert(e, playing);
        if *args == 0 {
            w.insert(e, fade);
        } else {
            w.insert(e, blend);
        }
    }
    fn tick(w: &mut World, _: &Input, _: &u32) {
        exact_game_clips::advance_into(w, &mut Vec::new());
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let library = w.resource::<Library>();
        p.global(|out| {
            out.instance("sun")
                .look(Sun::new(Vec3::new(-0.7, -0.3, -1.0), 1000.0));
        });
        p.each::<Playing>(w, |e, playing, out| {
            let clocks = if let Some(fade) = w.get::<Fading>(e) {
                FrameClips::read(&library, Playback::Fading(playing, &fade))
            } else {
                FrameClips::read(&library, Playback::Blending(&w.get::<Blending>(e).unwrap()))
            };
            out.look(ModelLook::of(Model(1))).look(Animate(clocks));
        });
    }
    fn view(w: &Read, v: &mut ViewTick) {
        animation_scene::Scene::view(w, v);
    }
}
fn record() -> Vec<u8> {
    let arm = animation_scene::record();
    let m = AnimatedModel::read(&arm).unwrap();
    let curves: Vec<Vec<_>> = (0..m.node_count())
        .flat_map(|n| {
            (0..3).map(move |t| {
                let curve = m.clip(0).unwrap().curve(n, t).unwrap();
                (0..curve.len()).map(|i| curve.key(i).unwrap()).collect()
            })
        })
        .collect();
    let mut rest = curves.clone();
    let mut lean = curves.clone();
    for n in 0..m.node_count() as usize {
        for key in &mut rest[n * 3 + 1] {
            key.value = [0.0, 0.0, 0.0, 1.0];
        }
        for key in &mut lean[n * 3 + 1] {
            key.value.swap(0, 2);
        }
    }
    write(
        &reference::geometry(&arm),
        Motion {
            nodes: &(0..m.node_count())
                .map(|i| m.node(i).unwrap())
                .collect::<Vec<_>>(),
            joints: &(0..m.joint_count())
                .map(|i| m.joint(i).unwrap())
                .collect::<Vec<_>>(),
            clips: &[
                Animation {
                    name: "turn",
                    length: 1,
                    curves: &curves,
                },
                Animation {
                    name: "rest",
                    length: 1,
                    curves: &rest,
                },
                Animation {
                    name: "lean",
                    length: 1,
                    curves: &lean,
                },
            ],
            bindings: &(0..m.geometry.counts()[2])
                .map(|i| m.binding(i).unwrap())
                .collect::<Vec<_>>(),
            weights: &(0..m.geometry.counts()[0])
                .filter_map(|i| m.weights(i))
                .collect::<Vec<_>>(),
        },
    )
    .unwrap()
}
fn picture(bytes: Vec<u8>, mode: u32, animated: bool) -> Vec<u8> {
    let (mut r, _, refusal) = animation_scene::renderer(
        animation_scene::Args {
            count: 1,
            playing: 1,
            shadows: false,
        },
        bytes,
        animated,
        1,
        8,
    );
    assert!(refusal.is_none());
    let mut sim = Sim::new::<Scene>(mode, 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 96.0,
            height: 64.0,
        },
        1.0,
    )
    .lit();
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let frame = animation_scene::frame(&sim, &view, &mut r, 0.5, true);
    device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0)
}
#[test]
#[ignore = "fading and blending device frames run hourly"]
fn fades_and_blends_match_the_named_sampler_on_a_device() {
    let bytes = record();
    let library = library();
    let (playing, fade, blend) = playback();
    for (mode, sampled) in [
        fade.sample(&library, &playing, 0.5),
        blend.sample(&library, 0.5),
    ]
    .into_iter()
    .enumerate()
    {
        let expected = picture(
            reference::frozen_sampled(&bytes, sampled),
            mode as u32,
            false,
        );
        let actual = picture(bytes.clone(), mode as u32, true);
        let difference = expected
            .iter()
            .zip(&actual)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(
            difference <= 2,
            "mode {mode}: channel difference {difference}"
        );
        println!("mode {mode}: maximum channel difference {difference}");
    }
}
