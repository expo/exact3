use crate::device;
use crate::socket_scene;
use exact_game_clips::{ClipId, Mode, Playing};
use exact_game_core::math::Vec3;
use exact_game_core::*;
use socket_scene::{animation_scene, entity, Args};

fn red_centre(image: &[u8]) -> [f32; 2] {
    let red: Vec<_> = image
        .chunks_exact(4)
        .enumerate()
        .filter(|(_, p)| p[0] > 100 && p[1] < 10)
        .map(|(i, _)| [(i % 96) as f32 + 0.5, (i / 96) as f32 + 0.5])
        .collect();
    assert!(
        red.len() >= 3,
        "attachment must draw: {} red pixels",
        red.len()
    );
    [0, 1].map(|axis| red.iter().map(|p| p[axis]).sum::<f32>() / red.len() as f32)
}
fn near(actual: [f32; 2], expected: [f32; 2]) {
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 0.8),
        "socket pixels {actual:?}, expected {expected:?}"
    );
}

#[test]
#[ignore = "socket playback pixels run hourly"]
fn playback_changes_refresh_the_socket_before_any_report() {
    let mut readings = Vec::new();
    for change in 0..3 {
        let mut gpu = device::device().expect("adapter");
        let (mut sim, mut view, mut r, _) = socket_scene::setup(Args::default());
        let first = animation_scene::frame(&sim, &view, &mut r, 1.0, true);
        // Retire the playing interval before replacing its look.
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        let settled = animation_scene::frame(&sim, &view, &mut r, 1.0, false);
        sim.edit(|w| match change {
            0 => {
                w.remove::<Playing>(entity(0));
            }
            1 => {
                let mut playing = Playing::new(ClipId::of("turn"), Mode::Once);
                playing.set_rate(0);
                w.insert(entity(0), playing);
            }
            _ => {
                let mut playing = w.require_mut::<Playing>(entity(0));
                playing.seek(32768);
                playing.set_rate(0);
            }
        });
        r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        let changed = animation_scene::frame(&sim, &view, &mut r, 1.0, false);
        let images = device::draw(&mut gpu, &[first, settled, changed]);
        readings.push((
            red_centre(&images[2]),
            socket_scene::centre(if change == 2 { 0.5 } else { 0.0 }),
        ));
    }
    let accepted: Vec<_> = readings
        .iter()
        .map(|(actual, expected)| {
            actual
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 0.8)
        })
        .collect();
    assert_eq!(
        accepted, [true; 3],
        "removal, replacement, stop: {readings:?}"
    );
}

#[test]
#[ignore = "socket mirrored pixels run hourly"]
fn a_mirrored_host_keeps_pixels_report_and_light_at_its_wrist() {
    use exact_gpu_device::{BindingResource, Command};
    for light in [false, true] {
        let (mut sim, mut view, mut r, _) = socket_scene::setup(Args {
            light,
            ..Args::default()
        });
        let first = animation_scene::frame(&sim, &view, &mut r, 0.0, true);
        sim.edit(|w| w.require_mut::<Transform>(entity(0)).0.scale.x = -1.0);
        r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        let mut frames = vec![first];
        for phase in [0.25, 0.5, 0.75] {
            frames.push(animation_scene::frame(&sim, &view, &mut r, phase, false));
        }
        let images = device::draw(&mut device::device().expect("adapter"), &frames);
        let buffer = frames[0].commands.iter().find_map(|c| match c {
            Command::CreateBindGroup(_, _, bindings) => {
                bindings.iter().find_map(|b| match b.resource {
                    BindingResource::Buffer(handle, _, _) if b.binding == 11 => Some(handle),
                    _ => None,
                })
            }
            _ => None,
        });
        for (i, phase) in [0.25, 0.5, 0.75].into_iter().enumerate() {
            let mut expected = socket_scene::centre(phase);
            expected[0] = 96.0 - expected[0];
            if light {
                let green = images[i + 1]
                    .chunks_exact(4)
                    .enumerate()
                    .filter(|(n, p)| {
                        ((*n % 96) as f32 + 0.5 - expected[0]).abs() < 7.0
                            && ((*n / 96) as f32 + 0.5 - expected[1]).abs() < 7.0
                            && p[1] > 30
                            && p[1] > p[0] + 10
                    })
                    .count();
                assert!(
                    green > 10,
                    "mirrored light: {green} pixels under {expected:?}"
                );
                let at = frames[i + 1]
                    .commands
                    .iter()
                    .find_map(|c| match c {
                        Command::WriteBuffer {
                            buffer: b,
                            offset: 0,
                            bytes,
                        } if Some(*b) == buffer => Some(bytes.offset as usize),
                        _ => None,
                    })
                    .expect("light upload");
                let f = |n| {
                    f32::from_le_bytes(frames[i + 1].bytes[at + n..at + n + 4].try_into().unwrap())
                };
                let projected =
                    exact_game_render_core::ViewMath::of(&socket_scene::camera(), [96, 64])
                        .project(Vec3::new(f(0), f(4), f(8)))
                        .unwrap();
                near([projected[0], projected[1]], expected);
            } else {
                near(red_centre(&images[i + 1]), expected);
            }
            let report = r.report(&sim, &view, phase);
            let rect = report
                .seen
                .iter()
                .find(|s| s.owner == Owner::Entity(entity(1)))
                .unwrap()
                .placed
                .rect;
            near(
                [(rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5],
                expected,
            );
        }
    }
}
