use crate::animation_reference as reference;
use crate::device;
use crate::socket_scene;
use exact_game_asset::{animation::*, model};
use socket_scene::{animation_scene, Args};

fn outside_arm() -> Vec<u8> {
    let bytes = animation_scene::record();
    let m = AnimatedModel::read(&bytes).unwrap();
    let nodes: Vec<_> = (0..m.node_count()).map(|i| m.node(i).unwrap()).collect();
    let joints: Vec<_> = (0..m.joint_count()).map(|i| m.joint(i).unwrap()).collect();
    let bindings: Vec<_> = (0..m.geometry.counts()[2])
        .map(|i| m.binding(i).unwrap())
        .collect();
    let weights: Vec<_> = (0..m.geometry.counts()[0])
        .filter_map(|i| m.weights(i))
        .collect();
    let clip = m.clip(0).unwrap();
    let mut curves: Vec<Vec<_>> = (0..m.node_count())
        .flat_map(|n| {
            (0..3).map(move |c| {
                let curve = clip.curve(n, c).unwrap();
                (0..curve.len()).map(|k| curve.key(k).unwrap()).collect()
            })
        })
        .collect();
    curves[0] = vec![
        CurveKey {
            tick: 0,
            interpolation: 1,
            value: [0.0; 4],
            into: [0.0; 4],
            out: [0.0; 4],
        },
        CurveKey {
            tick: 1,
            interpolation: 1,
            value: [0.0, -8.0, 0.0, 0.0],
            into: [0.0; 4],
            out: [0.0; 4],
        },
    ];
    let mut geometry = reference::geometry(&bytes);
    for v in 0..m.geometry.counts()[0] as usize {
        let at = model::HEADER + v * model::VERTEX;
        let x = f32::from_le_bytes(geometry[at..at + 4].try_into().unwrap()) + 8.0;
        geometry[at..at + 4].copy_from_slice(&x.to_le_bytes());
    }
    let parts = model::HEADER
        + m.geometry.counts()[0] as usize * model::VERTEX
        + m.geometry.counts()[1] as usize * 4;
    for i in 0..m.geometry.counts()[2] as usize {
        for offset in [24, 36] {
            let at = parts + i * model::PART + offset;
            let x = f32::from_le_bytes(geometry[at..at + 4].try_into().unwrap()) + 8.0;
            geometry[at..at + 4].copy_from_slice(&x.to_le_bytes());
        }
    }
    write(
        &geometry,
        Motion {
            nodes: &nodes,
            joints: &joints,
            bindings: &bindings,
            weights: &weights,
            clips: &[Animation {
                name: "turn",
                length: 1,
                curves: &curves,
            }],
        },
    )
    .unwrap()
}
fn picture(bytes: Vec<u8>, phase: f32) -> Vec<u8> {
    let (sim, view, mut r, _) = socket_scene::setup_record(
        Args {
            shadows: true,
            attached: false,
            ..Args::default()
        },
        bytes,
    );
    let frame = animation_scene::frame(&sim, &view, &mut r, phase, true);
    device::draw(&mut device::device().expect("adapter"), &[frame]).remove(0)
}
#[test]
#[ignore = "animated bound pixels run hourly"]
fn an_arm_outside_at_rest_draws_inside_in_colour_and_sun_depth() {
    let arm = outside_arm();
    let actual = picture(arm.clone(), 1.0);
    let expected = picture(reference::frozen(&arm, 1.0, false), 1.0);
    let rest = picture(arm, 0.0);
    assert!(actual
        .iter()
        .zip(&expected)
        .all(|(a, b)| a.abs_diff(*b) <= 2));
    assert!(
        actual
            .iter()
            .zip(&rest)
            .filter(|(a, b)| a.abs_diff(**b) > 2)
            .count()
            > 10
    );
}
#[test]
#[cfg(debug_assertions)]
#[ignore = "socket depth seeds run hourly"]
fn the_socket_casts_from_its_frame_row_in_the_suns_depth_pass() {
    use exact_gpu_device::{ByteRange, Command};
    let (sim, view, mut r, _) = socket_scene::setup(Args {
        shadows: true,
        offset: 0.8,
        ..Args::default()
    });
    let mut frame = animation_scene::frame(&sim, &view, &mut r, 0.5, true);
    let expected =
        device::draw(&mut device::device().expect("adapter"), &[frame.clone()]).remove(0);
    let replacement = ByteRange {
        offset: frame.bytes.len() as u32,
        length: 12,
    };
    frame.bytes.extend(b"model_vertex");
    let mut changed = 0;
    for command in &mut frame.commands {
        if let Command::CreateRenderPipeline(_, p) = command {
            let entry = p.vertex_entry;
            if p.targets.is_empty()
                && &frame.bytes[entry.offset as usize..(entry.offset + entry.length) as usize]
                    == b"socket_vertex"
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
        "tick-pose depth escaped"
    );
}
