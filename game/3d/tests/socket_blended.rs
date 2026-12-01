use crate::device;
use crate::socket_scene;
use exact_game_core::math::Vec3;
use exact_game_core::*;
use socket_scene::{animation_scene, entity, Args};

#[test]
#[ignore = "blended socket refusal pixels run hourly"]
fn crossing_blended_sockets_are_refused_until_frame_depth_order_is_supported() {
    let (mut r, _, refused) = animation_scene::renderer_options::<false, true>(
        animation_scene::Args {
            count: 4,
            playing: 2,
            shadows: false,
        },
        vec![
            (1, animation_scene::record()),
            (2, socket_scene::sword_alpha(true)),
        ],
        true,
        4,
        128,
    );
    assert!(refused.is_none());
    let mut sim = Sim::new::<socket_scene::Scene>(
        Args {
            count: 2,
            playing: 2,
            blended: true,
            ..Args::default()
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
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    sim.edit(|w| {
        for (n, z) in [(0, -1.0), (1, 1.0), (2, 1.0), (3, -1.0)] {
            w.require_mut::<Transform>(entity(n)).0.translation = Vec3::new(0.0, 0.0, z);
            w.teleport(entity(n));
        }
    });
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    let mut frames = vec![animation_scene::frame(&sim, &view, &mut r, 1.0, true)];
    r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    sim.edit(|w| {
        for (n, z) in [(0, 1.0), (1, -1.0)] {
            w.require_mut::<Transform>(entity(n)).0.translation.z = z;
        }
    });
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    for phase in [0.25, 0.75] {
        frames.push(animation_scene::frame(&sim, &view, &mut r, phase, false));
    }
    let images = device::draw(&mut device::device().expect("adapter"), &frames);
    for image in images {
        assert!(
            !image.chunks_exact(4).any(|p| p[0].abs_diff(p[2]) > 20),
            "blended sockets draw with unsupported ordinary-pose ordering"
        );
    }
    for phase in [0.25, 0.75] {
        let report = r.report(&sim, &view, phase);
        for n in [2, 3] {
            assert!(report
                .rejected
                .iter()
                .any(|r| r.owner == Owner::Entity(entity(n))
                    && r.reason == "A-socket-blended-use-opaque-or-cutout"));
            assert!(!report
                .seen
                .iter()
                .any(|s| s.owner == Owner::Entity(entity(n))));
        }
    }
}
