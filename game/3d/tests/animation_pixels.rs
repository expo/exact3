use crate::animation_reference as reference;
use crate::animation_scene;
use crate::device;

fn picture(bytes: Vec<u8>, phase: f32, animate: bool) -> Vec<u8> {
    let (sim, view, mut r, _) = animation_scene::setup(
        animation_scene::Args {
            count: 1,
            playing: 1,
            shadows: false,
        },
        bytes,
        animate,
    );
    let frame = animation_scene::frame(&sim, &view, &mut r, phase, true);
    device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0)
}
fn band(a: &[u8], b: &[u8]) -> u8 {
    a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

#[test]
#[ignore = "animation pixels run hourly"]
fn skinning_and_hinges_match_rigid_reference_pixels() {
    let arm = animation_scene::record();
    for (change, phase) in [
        ("", 0.0),
        ("", 0.5),
        ("scale", 0.5),
        ("weighted", 0.5),
        ("hinge", 0.5),
        ("step", 0.5),
        ("cubic", 0.25),
    ] {
        let bytes = reference::changed(&arm, change);
        let expected = picture(reference::frozen(&bytes, phase, false), phase, false);
        let actual = picture(bytes, phase, true);
        let difference = band(&actual, &expected);
        assert!(difference <= 2, "{change} at {phase}: {difference}");
    }
}

#[test]
#[cfg(debug_assertions)]
#[ignore = "animation pixel seeds run hourly"]
fn omitted_inverse_bind_and_composed_interpolation_are_refused() {
    let arm = animation_scene::record();
    let rest = picture(reference::frozen(&arm, 0.0, false), 0.0, false);
    let seeded = picture(reference::changed(&arm, "inverse-bind"), 0.0, true);
    assert!(band(&rest, &seeded) > 2, "missing inverse bind escaped");
    let half = picture(arm.clone(), 0.5, true);
    let seeded = picture(reference::frozen(&arm, 0.5, true), 0.5, false);
    assert!(band(&half, &seeded) > 2, "composed interpolation escaped");
}

#[test]
fn absent_motion_and_unpaired_clips_report_codes() {
    let arm = animation_scene::record();
    for (change, code) in [
        ("v1", "A-animate-motion"),
        ("no-motion", "A-animate-motion"),
        ("id", "A-animate-clip"),
        ("length", "A-animate-length"),
    ] {
        let bytes = if change == "v1" {
            reference::geometry(&arm)
        } else {
            reference::changed(&arm, change)
        };
        let (sim, view, r, _) = animation_scene::setup(
            animation_scene::Args {
                count: 1,
                playing: 1,
                shadows: false,
            },
            bytes,
            true,
        );
        let report = r.report(&sim, &view, 0.5);
        assert!(
            report.rejected.iter().any(|r| r.reason == code),
            "{change}: {:?}",
            report.rejected
        );
    }
}

#[test]
#[cfg(debug_assertions)]
#[ignore = "animated shadow pixels run hourly"]
fn a_rest_pose_depth_pass_is_refused() {
    use exact_gpu_device::{ByteRange, Command};
    let (sim, view, mut r, _) = animation_scene::setup(
        animation_scene::Args {
            count: 1,
            playing: 1,
            shadows: true,
        },
        animation_scene::record(),
        true,
    );
    let mut frame = animation_scene::frame(&sim, &view, &mut r, 0.5, true);
    let expected =
        device::draw(&mut device::device().expect("adapter"), &[frame.clone()]).remove(0);
    let replacement = ByteRange {
        offset: frame.bytes.len() as u32,
        length: 12,
    };
    frame.bytes.extend(b"model_vertex");
    let mut replaced = 0;
    for command in &mut frame.commands {
        if let Command::CreateRenderPipeline(_, p) = command {
            let range = p.vertex_entry;
            let entry = &frame.bytes[range.offset as usize..(range.offset + range.length) as usize];
            if p.targets.is_empty() && entry == b"animated_vertex" {
                p.vertex_entry = replacement;
                replaced += 1;
            }
        }
    }
    assert!(replaced > 0);
    let seeded = device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0);
    assert!(band(&expected, &seeded) > 2, "rest-pose shadow escaped");
}

#[test]
fn the_crowd_fixture_has_sixty_four_entries() {
    let bytes = reference::crowd();
    assert_eq!(
        exact_game_asset::animation::AnimatedModel::read(&bytes)
            .unwrap()
            .joint_count(),
        64
    );
    if let Ok(path) = std::env::var("ANIMATED_CROWD") {
        let text = bytes
            .chunks(32)
            .map(|row| row.iter().map(|b| format!("{b:02x}")).collect::<String>() + "\n")
            .collect::<String>();
        std::fs::write(path, text).unwrap();
    }
}

#[test]
#[cfg(debug_assertions)]
#[ignore = "hostile animated pixels run hourly"]
fn a_refused_version_two_record_keeps_the_stand_in() {
    let mut bytes = animation_scene::record();
    let geometry = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let nodes = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let joint = 40 + geometry + nodes * 56;
    bytes[joint..joint + 4].copy_from_slice(&(nodes as u32).to_le_bytes());
    let (sim, view, mut r, _, refusal) = animation_scene::setup_refused(
        animation_scene::Args {
            count: 1,
            playing: 1,
            shadows: false,
        },
        bytes,
        true,
    );
    assert_eq!(refusal, Some((exact_game_asset::Refused::Order, 1)));
    assert!(!r.report(&sim, &view, 0.5).seen.is_empty());
    let frame = animation_scene::frame(&sim, &view, &mut r, 0.5, true);
    let pixels = device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0);
    assert!(
        pixels
            .chunks_exact(4)
            .any(|p| p[0] > 20 && p[2] > 20 && p[1] < p[0] / 2),
        "magenta stand-in absent"
    );
}

#[test]
#[ignore = "mirrored binding device checks run hourly"]
fn mirrored_binding_faces_and_shadows_match_the_hostless_evaluator() {
    let bytes = reference::changed(&animation_scene::record(), "mirror");
    for shadows in [false, true] {
        let draw = |bytes, animate| {
            let (sim, view, mut r, _) = animation_scene::setup(
                animation_scene::Args {
                    count: 1,
                    playing: 1,
                    shadows,
                },
                bytes,
                animate,
            );
            let frame = animation_scene::frame(&sim, &view, &mut r, 0.5, true);
            device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0)
        };
        let expected = draw(reference::frozen(&bytes, 0.5, false), false);
        let actual = draw(bytes.clone(), true);
        assert!(
            band(&actual, &expected) <= 2,
            "mirrored binding, shadows {shadows}: {}",
            band(&actual, &expected)
        );
    }
}

#[test]
#[ignore = "mixed joint facing pixels run hourly"]
fn mixed_joint_facing_uses_rasterized_winding_in_colour_and_depth() {
    for shadows in [false, true] {
        let draw = |bytes, animate| {
            let (sim, view, mut r, _) = animation_scene::setup(
                animation_scene::Args {
                    count: 1,
                    playing: 1,
                    shadows,
                },
                bytes,
                animate,
            );
            let frame = animation_scene::frame(&sim, &view, &mut r, 0.5, true);
            device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0)
        };
        let mut first: Option<Vec<u8>> = None;
        for index in 0..3 {
            let bytes = reference::mixed_mirror(index);
            let expected = draw(reference::frozen(&bytes, 0.5, false), false);
            let actual = draw(bytes, true);
            assert!(
                band(&actual, &expected) <= 2,
                "index {index}, shadows {shadows}: {}",
                band(&actual, &expected)
            );
            if let Some(first) = &first {
                assert!(band(&actual, first) <= 2, "index order changed visibility");
            } else {
                first = Some(actual);
            }
        }
    }
}
