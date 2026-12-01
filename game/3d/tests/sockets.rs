use crate::device;
use crate::socket_scene;
use exact_game_core::math::Vec3;
use exact_game_core::*;
use socket_scene::{animation_scene, entity, Args};
fn setup() -> (
    Sim,
    View,
    exact_game_render_core::Renderer,
    exact_game_3d::AnimationState,
) {
    socket_scene::setup(Args::default())
}

#[test]
fn the_socket_report_is_at_the_interpolated_wrist() {
    let (sim, v, r, state) = setup();
    let joint = state
        .node(None, &Owner::Entity(entity(0)), (sim.tick(), 0.5), 1)
        .unwrap();
    assert!((joint.point(Vec3::ZERO).length() - 1.0).abs() < 1e-5);
    let report = r.report(&sim, &v, 0.5);
    assert!(report.rejected.is_empty(), "{:?}", report.rejected);
    let sword = report
        .seen
        .iter()
        .find(|s| s.owner == Owner::Entity(entity(1)))
        .unwrap();
    let rect = sword.placed.rect;
    let centre = [(rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5];
    for (a, b) in centre.into_iter().zip(socket_scene::centre(0.5)) {
        assert!((a - b).abs() < 1e-4, "socket centre {centre:?}");
    }
}

#[test]
fn a_socket_offset_is_part_of_its_reported_world_row() {
    let (sim, view, r, _) = socket_scene::setup(Args {
        offset: 0.75,
        ..Args::default()
    });
    let report = r.report(&sim, &view, 0.5);
    let sword = report
        .seen
        .iter()
        .find(|s| s.owner == Owner::Entity(entity(1)))
        .unwrap();
    let expected = exact_game_render_core::ViewMath::of(&socket_scene::camera(), [96, 64])
        .project(Vec3::new(0.0, 0.0, 0.75))
        .unwrap()[2];
    assert!((sword.placed.depth - expected).abs() < 1e-6);
}

#[test]
#[ignore = "socket pixels run hourly"]
fn the_socket_draws_at_the_reported_wrist() {
    let (sim, view, mut r, _) = setup();
    let frames: Vec<_> = [0.25, 0.5, 1.0]
        .into_iter()
        .enumerate()
        .map(|(i, phase)| animation_scene::frame(&sim, &view, &mut r, phase, i == 0))
        .collect();
    let images = device::draw(&mut device::device().expect("adapter"), &frames);
    for (image, phase) in images.iter().zip([0.25, 0.5, 1.0]) {
        let report = r.report(&sim, &view, phase);
        let rect = report
            .seen
            .iter()
            .find(|s| s.owner == Owner::Entity(entity(1)))
            .unwrap()
            .placed
            .rect;
        let lit = image
            .chunks_exact(4)
            .enumerate()
            .filter(|(i, p)| {
                let x = (i % 96) as f32 + 0.5;
                let y = (i / 96) as f32 + 0.5;
                p[0] > 100
                    && p[1] < 10
                    && x >= rect[0]
                    && x <= rect[2]
                    && y >= rect[1]
                    && y <= rect[3]
            })
            .count();
        assert!(lit >= 3, "phase {phase}: {lit} socket pixels in {rect:?}");
        let red: Vec<_> = image
            .chunks_exact(4)
            .enumerate()
            .filter(|(_, p)| p[0] > 100 && p[1] < 10)
            .map(|(i, _)| [(i % 96) as f32 + 0.5, (i / 96) as f32 + 0.5])
            .collect();
        assert!(!red.is_empty());
        let centre = [0, 1].map(|axis| red.iter().map(|p| p[axis]).sum::<f32>() / red.len() as f32);
        for (a, b) in centre.into_iter().zip(socket_scene::centre(phase)) {
            assert!(
                (a - b).abs() <= 0.7,
                "phase {phase}: pixel centre {centre:?}"
            );
        }
    }
}

#[test]
fn socket_faults_hide_the_attachment_and_name_the_fix() {
    for (args, code) in [
        (
            Args {
                offset: f32::NAN,
                ..Args::default()
            },
            "A-socket-offset",
        ),
        (
            Args {
                absent_name: true,
                ..Args::default()
            },
            "A-socket-name",
        ),
        (
            Args {
                model: 2,
                ..Args::default()
            },
            "A-socket-motion",
        ),
        (
            Args {
                chain: 1,
                ..Args::default()
            },
            "A-socket-chain",
        ),
        (
            Args {
                chain: 2,
                ..Args::default()
            },
            "A-socket-cycle",
        ),
        (
            Args {
                wrong_scope: true,
                ..Args::default()
            },
            "A-socket-scope",
        ),
    ] {
        let (sim, view, r, _) = socket_scene::setup(args);
        let report = r.report(&sim, &view, 0.5);
        assert!(
            report
                .rejected
                .iter()
                .any(|r| r.owner == Owner::Entity(entity(1)) && r.reason == code),
            "{code}: {:?}",
            report.rejected
        );
        assert!(
            !report
                .seen
                .iter()
                .any(|s| s.owner == Owner::Entity(entity(1))),
            "{code} still drawn"
        );
    }
}

#[test]
fn a_replaced_or_despawned_host_never_leaves_a_stale_socket() {
    let (mut sim, mut view, mut r, _) = setup();
    assert!(r.report(&sim, &view, 0.5).rejected.is_empty());
    for model in [2, 1] {
        sim.edit(|w| w.resource_mut::<Args>().model = model);
        r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        let report = r.report(&sim, &view, 0.5);
        assert_eq!(
            report
                .seen
                .iter()
                .any(|s| s.owner == Owner::Entity(entity(1))),
            model == 1
        );
    }
    sim.edit(|w| w.despawn(entity(0)));
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    let report = r.report(&sim, &view, 0.5);
    assert!(report.rejected.iter().any(|r| r.reason == "A-socket-host"));
    assert!(!report
        .seen
        .iter()
        .any(|s| s.owner == Owner::Entity(entity(1))));
}

#[test]
fn a_view_socket_can_follow_a_world_host() {
    let (sim, view, r, _) = socket_scene::setup(Args {
        overlay: true,
        ..Args::default()
    });
    let report = r.report(&sim, &view, 0.5);
    assert!(report.rejected.is_empty());
    let sword = report.seen.iter().find(|s| s.overlay).unwrap();
    let rect = sword.placed.rect;
    for (a, b) in [(rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5]
        .into_iter()
        .zip(socket_scene::centre(0.5))
    {
        assert!((a - b).abs() < 1e-4);
    }
}

#[test]
#[cfg(debug_assertions)]
#[ignore = "socket work laws run hourly"]
fn socket_work_follows_moving_hosts_and_views_share_the_row() {
    for count in [8, 64] {
        let (mut sim, mut view, mut r, state) = socket_scene::setup(Args {
            count,
            playing: count / 2,
            ..Args::default()
        });
        let mut other = View::new(
            ViewId(1),
            Size {
                width: 96.0,
                height: 64.0,
            },
            1.0,
        )
        .lit();
        r.advance(
            &mut sim,
            &mut [&mut view, &mut other],
            0,
            &Settings::default(),
        );
        animation_scene::frame(&sim, &view, &mut r, 0.0, true);
        animation_scene::frame(&sim, &other, &mut r, 0.0, false);
        state.clear_work();
        animation_scene::frame(&sim, &view, &mut r, 0.5, false);
        let first = state.work();
        assert_eq!(first.socket_composed, u64::from(count / 2));
        assert_eq!(first.socket_written, u64::from(count / 2));
        assert_eq!(first.socket_resolved, 0);
        assert!(first.socket_visited <= u64::from(count));
        assert_eq!(first.composed, u64::from(count));
        animation_scene::frame(&sim, &other, &mut r, 0.5, false);
        assert_eq!(state.work().socket_composed, first.socket_composed);
        assert_eq!(state.work().composed, first.composed);
        assert_eq!(state.work().socket_written, u64::from(count));
        println!("{count} hosts: {first:?}");
    }
}

#[test]
#[cfg(debug_assertions)]
#[ignore = "socket steady work laws run hourly"]
fn resting_socket_crowds_compose_and_write_nothing() {
    for count in [1000, 8000] {
        let (sim, view, mut r, state) = socket_scene::setup(Args {
            count,
            playing: 0,
            ..Args::default()
        });
        animation_scene::frame(&sim, &view, &mut r, 1.0, true);
        animation_scene::frame(&sim, &view, &mut r, 1.0, false);
        assert!(!r.wants_frame(&sim, &view));
        state.clear_work();
        animation_scene::frame(&sim, &view, &mut r, 0.5, false);
        assert_eq!(state.work(), Default::default());
        println!("{count} resting hosts and sockets: {:?}", state.work());
    }
}

#[test]
#[ignore = "carried light pixels run hourly"]
fn the_carried_light_is_clustered_and_lights_pixels_under_the_hand() {
    use exact_gpu_device::{BindingResource, Command};
    let frames = socket_scene::light_frames();
    let mut buffer = None;
    let mut positions = Vec::new();
    let mut uploads = Vec::new();
    for (frame, phase) in frames.iter().zip([0.25, 0.5, 1.0]) {
        for command in &frame.commands {
            if let Command::CreateBindGroup(_, _, bindings) = command {
                for b in bindings {
                    if b.binding == 11 {
                        if let BindingResource::Buffer(handle, _, _) = b.resource {
                            buffer = Some(handle);
                        }
                    }
                }
            }
        }
        let mut found = false;
        for command in &frame.commands {
            if let Command::WriteBuffer {
                buffer: b,
                offset: 0,
                bytes,
            } = command
            {
                if Some(*b) == buffer {
                    let start = bytes.offset as usize;
                    let f = |i| {
                        f32::from_le_bytes(
                            frame.bytes[start + i..start + i + 4].try_into().unwrap(),
                        )
                    };
                    let point =
                        exact_game_render_core::ViewMath::of(&socket_scene::camera(), [96, 64])
                            .project(Vec3::new(f(0), f(4), f(8)))
                            .unwrap();
                    positions.push((phase, point));
                    found = true;
                }
            }
        }
        uploads.push((phase, found));
    }
    let images = device::draw(&mut device::device().expect("adapter"), &frames);
    if let Ok(path) = std::env::var("SOCKET_LAMPS_RECORD") {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let rows: Vec<_> = frames
            .iter()
            .zip(&images)
            .map(|(frame, image)| {
                format!(
                    "{{\"frame\":\"{}\",\"picture\":\"{}\"}}",
                    hex(&exact_gpu_device::encode(frame)),
                    hex(image)
                )
            })
            .collect();
        std::fs::write(path, format!("[{}]", rows.join(","))).unwrap();
    }
    for (image, phase) in images.iter().zip([0.25, 0.5, 1.0]) {
        let centre = socket_scene::centre(phase);
        let lit = image
            .chunks_exact(4)
            .enumerate()
            .filter(|(i, p)| {
                let x = (i % 96) as f32 + 0.5;
                let y = (i / 96) as f32 + 0.5;
                (x - centre[0]).abs() < 7.0
                    && (y - centre[1]).abs() < 7.0
                    && p[1] > 30
                    && p[1] > p[0] + 10
            })
            .count();
        assert!(
            lit > 10,
            "phase {phase}: {lit} green pixels under {centre:?}"
        );
    }
    for (phase, found) in uploads {
        assert!(found, "light upload at {phase}");
    }
    for (phase, point) in positions {
        for (a, b) in point[..2].iter().zip(socket_scene::centre(phase)) {
            assert!((*a - b).abs() < 1e-4, "phase {phase}: light {point:?}");
        }
    }
}

#[test]
#[ignore = "skinned attachment pixels run hourly"]
fn a_socketed_model_can_play_its_own_skin() {
    let (sim, view, mut r, _) = socket_scene::setup(Args {
        skinned: true,
        ..Args::default()
    });
    let frames = [0.25, 0.5]
        .into_iter()
        .enumerate()
        .map(|(i, p)| animation_scene::frame(&sim, &view, &mut r, p, i == 0))
        .collect::<Vec<_>>();
    let images = device::draw(&mut device::device().expect("adapter"), &frames);
    for (image, phase) in images.iter().zip([0.25, 0.5]) {
        let mut actual = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (i, _) in image
            .chunks_exact(4)
            .enumerate()
            .filter(|(_, p)| p[0] > 100 && p[1] < 10)
        {
            let x = (i % 96) as f32 + 0.5;
            let y = (i / 96) as f32 + 0.5;
            actual = [
                actual[0].min(x),
                actual[1].min(y),
                actual[2].max(x),
                actual[3].max(y),
            ];
        }
        let report = r.report(&sim, &view, phase);
        let mut expected = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for seen in report
            .seen
            .iter()
            .filter(|s| s.owner == Owner::Entity(entity(1)))
        {
            let rect = seen.placed.rect;
            expected = [
                expected[0].min(rect[0]),
                expected[1].min(rect[1]),
                expected[2].max(rect[2]),
                expected[3].max(rect[3]),
            ];
        }
        for (a, b) in actual.into_iter().zip(expected) {
            assert!(
                (a - b).abs() < 2.0,
                "phase {phase}: skin pixels {actual:?}, report {expected:?}"
            );
        }
    }
    assert!(
        images[0]
            .chunks_exact(4)
            .zip(images[1].chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count()
            > 10
    );
}

#[test]
fn an_arriving_host_hides_its_socket_until_the_named_node_is_ready() {
    use exact_game_3d::{ModelAssets, Solids};
    use exact_game_asset::{catalogue, Shelf};
    use exact_game_render_core::Renderer;
    let arm = animation_scene::record();
    let sword = socket_scene::sword();
    let mut host = animation_scene::entry(1, &arm);
    host.group = data::fnv1a(b"hand");
    let attached = animation_scene::entry(2, &sword);
    let assets = ModelAssets::new(
        Shelf::default(),
        &catalogue::write(256, [0; 2], &[host, attached], &[]),
    )
    .unwrap();
    let (producer, state) = Solids::new().socket_models(assets, 2, 8).unwrap();
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(producer);
    r.add(exact_game_post::Post::builtins().lit());
    let mut start = state.assets().group("start", 65536).unwrap();
    start.record(attached.digest, sword).unwrap();
    while !start.step(&mut r).unwrap() {}
    let mut sim = Sim::new::<socket_scene::Scene>(Args::default(), 1, Identity::default()).unwrap();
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
    let report = r.report(&sim, &view, 0.5);
    assert!(!report
        .seen
        .iter()
        .any(|s| s.owner == Owner::Entity(entity(1))));
    assert!(report.rejected.is_empty());
    let mut arrival = state.assets().group("hand", 65536).unwrap();
    arrival.record(host.digest, arm).unwrap();
    while !arrival.step(&mut r).unwrap() {}
    r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let report = r.report(&sim, &view, 0.5);
    assert!(report.rejected.is_empty());
    assert!(report
        .seen
        .iter()
        .any(|s| s.owner == Owner::Entity(entity(1))));
}

#[test]
fn the_host_pose_is_interpolated_and_removing_the_look_releases_the_row() {
    let (mut sim, mut view, mut r, _) = setup();
    sim.edit(|w| w.require_mut::<Transform>(entity(0)).0.translation.x = 2.0);
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    let report = r.report(&sim, &view, 0.5);
    let sword = report
        .seen
        .iter()
        .find(|s| s.owner == Owner::Entity(entity(1)))
        .unwrap();
    let x = (sword.placed.rect[0] + sword.placed.rect[2]) * 0.5;
    assert!(
        (x - socket_scene::centre(0.5)[0] - 16.0).abs() < 1e-4,
        "host interpolation {x}"
    );
    sim.edit(|w| w.resource_mut::<Args>().attached = false);
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    animation_scene::frame(&sim, &view, &mut r, 0.5, true);
    let report = r.report(&sim, &view, 0.5);
    let sword = report
        .seen
        .iter()
        .find(|s| s.owner == Owner::Entity(entity(1)))
        .unwrap();
    assert!(sword.placed.rect[0] > 1000.0);
}

#[test]
fn turning_parented_socket_uses_admitted_endpoints() {
    use exact_game_asset::skeleton::Matrix;
    use exact_game_core::math::{Lerp, Pose, Quat};
    use exact_gpu_device::{BindingResource, Command};
    let (mut sim, mut view, mut r, state) = setup();
    let first = animation_scene::frame(&sim, &view, &mut r, 1.0, true);
    let binding = first
        .commands
        .iter()
        .find_map(|c| match c {
            Command::CreateBindGroup(_, _, rows) => rows.iter().find_map(|b| match b.resource {
                BindingResource::Buffer(h, _, _) if b.binding == 14 => Some(h),
                _ => None,
            }),
            _ => None,
        })
        .unwrap();
    let initial = Pose {
        rotation: Quat {
            w: 1.000004,
            ..Quat::IDENTITY
        },
        ..Pose::IDENTITY
    };
    sim.edit(|w| {
        let parent = w.spawn(Transform(initial));
        w.set_parent(entity(0), Some(parent)).unwrap();
        w.require_mut::<Transform>(entity(0)).0 = initial;
    });
    r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let before = sim.world().require::<WorldPose>(entity(0)).0;
    assert_ne!(before.rotation, before.rotation.unit());
    sim.edit(|w| {
        w.require_mut::<Transform>(entity(0)).0.rotation = Quat::from_axis_angle(Vec3::Z, 1.8)
    });
    r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let now = sim.world().require::<WorldPose>(entity(0)).0;
    let frame = animation_scene::frame(&sim, &view, &mut r, 0.5, false);
    let offset = frame
        .commands
        .iter()
        .find_map(|c| match c {
            Command::WriteBuffer { buffer, bytes, .. }
                if *buffer == binding
                    && frame.bytes[bytes.offset as usize + 48..bytes.offset as usize + 52]
                        == 1.0f32.to_le_bytes() =>
            {
                Some(bytes.offset as usize)
            }
            _ => None,
        })
        .expect("attachment matrix");
    let wrist = state
        .node(None, &Owner::Entity(entity(0)), (sim.tick(), 0.5), 1)
        .unwrap();
    let expected = Matrix::of(before.admitted().lerp(now.admitted(), 0.5)).times(wrist);
    let actual: Vec<_> = frame.bytes[offset..offset + 48]
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    assert_eq!(actual, expected.0.as_flattened());
}
