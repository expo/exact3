use crate::device;
use crate::socket_scene;
use exact_game_3d::{Material, ModelAssets, Shape, Solids};
use exact_game_asset::{catalogue, Shelf};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_render_core::Renderer;
use socket_scene::{animation_scene, entity, Args};

fn setup(
    stand: bool,
    invalid: bool,
    capacity: u32,
    arrived: bool,
    shadows: bool,
    blended: bool,
) -> (Sim, View, Renderer) {
    let arm = animation_scene::record();
    let sword = socket_scene::sword();
    let host = animation_scene::entry(1, &arm);
    let mut attached = animation_scene::entry(2, &sword);
    attached.group = data::fnv1a(b"sword");
    let assets = ModelAssets::new(
        Shelf::default(),
        &catalogue::write(256, [0; 2], &[host, attached], &[]),
    )
    .unwrap();
    let mut solids = Solids::new();
    solids.shape(Shape {
        vertices: [(-2.0, -1.4), (2.0, -1.4), (2.0, 1.4), (-2.0, 1.4)]
            .map(|(x, y)| exact_game_3d::Vertex::new(Vec3::new(x, y, -0.5), Vec3::Z))
            .to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
    });
    solids.material(Material::new([0.5; 3]));
    solids.shape(Shape::cuboid(Vec3::splat(0.12)));
    let mut red = Material::new([1.0, 0.0, 0.0]);
    red.emissive = [4.0, 0.0, 0.0];
    if blended {
        red.alpha = exact_game_3d::AlphaMode::Blended;
        red.base[3] = 0.5;
        solids.panes();
    }
    solids.material(red);
    if shadows {
        solids.shadows(
            exact_game_3d::Shadows::new()
                .size(64)
                .cascades(1)
                .distance(10.0),
        );
    }
    let (solids, state) = solids.socket_models(assets, capacity, 128).unwrap();
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(solids);
    r.add(exact_game_post::Post::builtins().lit());
    let mut start = state.assets().group("start", 65536).unwrap();
    start.record(host.digest, arm).unwrap();
    while !start.step(&mut r).unwrap() {}
    if arrived {
        let mut arrival = state.assets().group("sword", 65536).unwrap();
        arrival.record(attached.digest, sword).unwrap();
        while !arrival.step(&mut r).unwrap() {}
    }
    let mut sim = Sim::new::<socket_scene::Scene>(
        Args {
            stand,
            missing: true,
            absent_name: invalid,
            shadows,
            offset: if shadows { 0.8 } else { 0.0 },
            ..Args::default()
        },
        1,
        Identity::default(),
    )
    .unwrap();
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
    // A visible ordinary pose makes an invalid or overflowing row detectable.
    sim.edit(|w| {
        w.require_mut::<Transform>(entity(1)).0 = Pose {
            translation: Vec3::new(-1.0, -0.6, 0.0),
            ..Pose::IDENTITY
        };
        w.teleport(entity(1));
    });
    r.advance(&mut sim, &mut [&mut v], 0, &Settings::default());
    (sim, v, r)
}
fn coloured(image: &[u8]) -> Vec<[f32; 2]> {
    image
        .chunks_exact(4)
        .enumerate()
        .filter(|(_, p)| p[0] > 40 && u16::from(p[0]) > u16::from(p[1]) * 2 + 10)
        .map(|(i, _)| [(i % 96) as f32 + 0.5, (i / 96) as f32 + 0.5])
        .collect()
}
#[test]
#[ignore = "socket fallback pixels run hourly"]
fn placeholders_and_stand_ins_follow_or_hide_with_the_socket() {
    for stand in [false, true] {
        for invalid in [false, true] {
            let (sim, v, mut r) = setup(stand, invalid, 2, false, false, false);
            let frame = animation_scene::frame(&sim, &v, &mut r, 0.5, true);
            let image = device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0);
            let points = coloured(&image);
            let report = r.report(&sim, &v, 0.5);
            let seen = report
                .seen
                .iter()
                .find(|s| s.owner == Owner::Entity(entity(1)));
            assert_eq!(seen.is_some(), !invalid);
            if let Some(seen) = seen {
                let rect = seen.placed.rect;
                let expected = socket_scene::centre(0.5);
                assert!([(rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5]
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() < 1e-4));
            }

            if invalid {
                assert!(
                    points.is_empty(),
                    "invalid fallback draws {} pixels",
                    points.len()
                );
            } else {
                assert!(points.len() >= 3, "fallback must draw");
                let centre =
                    [0, 1].map(|a| points.iter().map(|p| p[a]).sum::<f32>() / points.len() as f32);
                let expected = socket_scene::centre(0.5);
                assert!(
                    centre
                        .into_iter()
                        .zip(expected)
                        .all(|(a, b)| (a - b).abs() < 0.8),
                    "fallback {stand}: {centre:?}, expected {expected:?}"
                );
            }
        }
    }
}
#[test]
#[ignore = "socket capacity pixels run hourly"]
fn a_socket_over_capacity_is_hidden_and_names_the_reservation_fix() {
    let (sim, v, mut r) = setup(false, false, 1, true, false, false);
    let frame = animation_scene::frame(&sim, &v, &mut r, 0.5, true);
    let image = device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0);
    assert!(
        coloured(&image).is_empty(),
        "overflow socket draws at its ordinary pose"
    );
    check_waiting_socket(&sim, &v, &r);
}

#[test]
fn a_waiting_socket_reports_only_the_socket_capacity_fix() {
    let (sim, v, r) = setup(false, false, 1, true, false, false);
    check_waiting_socket(&sim, &v, &r);
}

fn check_waiting_socket(sim: &Sim, v: &View, r: &Renderer) {
    let report = r.report(sim, v, 0.5);
    let owner = Owner::Entity(entity(1));
    let reasons: Vec<_> = report
        .rejected
        .iter()
        .filter(|r| r.owner == owner)
        .map(|r| r.reason)
        .collect();
    assert_eq!(reasons, ["A-socket-capacity-increase-instances"]);
    assert!(!report.seen.iter().any(|s| s.owner == owner));
}

#[test]
#[cfg(debug_assertions)]
#[ignore = "socket fallback depth seeds run hourly"]
fn fallback_shadows_read_the_same_socket_row() {
    use exact_gpu_device::{ByteRange, Command};
    for stand in [false, true] {
        let (sim, v, mut r) = setup(stand, false, 2, false, true, false);
        let mut frame = animation_scene::frame(&sim, &v, &mut r, 0.5, true);
        let expected =
            device::draw(&mut device::device().expect("adapter"), &[frame.clone()]).remove(0);
        let from = if stand {
            "socket_stand_vertex"
        } else {
            "socket_missing_vertex"
        };
        let to = if stand {
            "lit_vertex"
        } else {
            "model_missing_vertex"
        };
        let replacement = ByteRange {
            offset: frame.bytes.len() as u32,
            length: to.len() as u32,
        };
        frame.bytes.extend(to.as_bytes());
        let mut changed = 0;
        for c in &mut frame.commands {
            if let Command::CreateRenderPipeline(_, p) = c {
                let e = p.vertex_entry;
                if p.targets.is_empty()
                    && &frame.bytes[e.offset as usize..(e.offset + e.length) as usize]
                        == from.as_bytes()
                {
                    p.vertex_entry = replacement;
                    changed += 1;
                }
            }
        }
        assert!(changed > 0);
        let seeded = device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0);
        assert!(
            expected
                .iter()
                .zip(&seeded)
                .filter(|(a, b)| a.abs_diff(**b) > 2)
                .count()
                > 2,
            "ordinary fallback depth escaped"
        );
    }
}

#[test]
#[ignore = "blended fallback refusal runs hourly"]
fn a_blended_stand_in_is_hidden_and_refused() {
    let (sim, v, mut r) = setup(true, false, 2, false, false, true);
    let frame = animation_scene::frame(&sim, &v, &mut r, 0.5, true);
    let image = device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0);
    assert!(
        coloured(&image).is_empty(),
        "blended fallback draws with an ordinary depth key"
    );
    assert!(r
        .report(&sim, &v, 0.5)
        .rejected
        .iter()
        .any(|r| r.reason == "A-socket-blended-use-opaque-or-cutout"));
}
