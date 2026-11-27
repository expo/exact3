//! Presented local light, phase and linear-light checks on the native adapter.
#![cfg(not(target_arch = "wasm32"))]
mod device;
mod room;
#[cfg(debug_assertions)]
use exact_game_3d::ClusterFault;
use exact_gpu_device::{Command, Format};
use room::*;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
#[test]
fn room_picture() {
    let frames = frames();
    let Some(mut gpu) = device::device() else {
        eprintln!("not run: no adapter");
        return;
    };
    let pictures = device::draw(&mut gpu, &frames);
    assert!(pictures[0].chunks_exact(4).any(|p| p[0] > 40 && p[1] > 10));
    let kept = include_str!("room.hex");
    if std::env::var_os("CLUSTER_KEEP").is_some() {
        std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/room.hex"),
            hex(&pictures[0]),
        )
        .unwrap();
    } else {
        let reference: Vec<_> = kept
            .trim()
            .as_bytes()
            .chunks_exact(2)
            .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
            .collect();
        assert_eq!(reference.len(), pictures[0].len());
        assert!(reference
            .iter()
            .zip(&pictures[0])
            .all(|(a, b)| a.abs_diff(*b) <= 2));
    }
    if let Ok(path) = std::env::var("CLUSTER_RECORD") {
        let rows: Vec<_> = frames
            .iter()
            .zip(&pictures)
            .map(|(f, p)| {
                format!(
                    "{{\"frame\":\"{}\",\"picture\":\"{}\"}}",
                    hex(&exact_gpu_device::encode(f)),
                    hex(p)
                )
            })
            .collect();
        std::fs::write(path, format!("[{}]", rows.join(","))).unwrap();
    }
    if let Ok(path) = std::env::var("CLUSTER_PICTURE") {
        let mut ppm = format!("P6\n{} {}\n255\n", SIZE[0], SIZE[1]).into_bytes();
        ppm.extend(
            pictures[0]
                .chunks_exact(4)
                .flat_map(|p| p[..3].iter())
                .copied(),
        );
        std::fs::write(path, ppm).unwrap();
    }
}
fn linear(intensity: f32, distance: f32, mut solids: exact_game_3d::Solids) -> Option<f32> {
    let _ = &mut solids;
    let (sim, v, mut r) = prepare(
        Args {
            instances: 0,
            lamps: 1,
            intensity,
            distance,
            ..Args::default()
        },
        solids,
    );
    let mut f = draw(&sim, &v, &mut r, 1.0, true);
    let texture = f
        .commands
        .iter()
        .find_map(|c| match c {
            Command::CreateTexture(t, d) if d.format == Format::Rgba16Float => Some(*t),
            _ => None,
        })
        .unwrap();
    for c in &mut f.commands {
        if let Command::CreateTexture(t, d) = c {
            if *t == texture {
                d.usage = d.usage | exact_gpu_device::TextureUsage::COPY_SRC;
            }
        }
    }
    f.commands.push(Command::ReadTexture { texture, into: 2 });
    let read = device::draw(&mut device::device()?, &[f]);
    let at = (SIZE[0] * SIZE[1] / 2 + SIZE[0] / 2) as usize * 8;
    Some(device::half(u16::from_le_bytes([
        read[1][at],
        read[1][at + 1],
    ])))
}
#[test]
fn intensity_and_distance_are_linear_before_tone_mapping() {
    let Some(a) = linear(12.0, 2.0, solids()) else {
        return;
    };
    let b = linear(24.0, 2.0, solids()).unwrap();
    let c = linear(12.0, 4.0, solids()).unwrap();
    eprintln!(
        "linear {a}, twice intensity {b}, twice distance {c}; ratios {}, {}",
        b / a,
        c / a
    );
    assert!(a > 0.0 && (b / a - 2.0).abs() < 0.01 && (c / a - 0.25).abs() < 0.003);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_missing_falloff_is_refused() {
    let wrong = || {
        let mut s = solids();
        s.cluster_seed(ClusterFault::NoFalloff);
        s
    };
    let Some(a) = linear(12.0, 2.0, wrong()) else {
        return;
    };
    let b = linear(12.0, 4.0, wrong()).unwrap();
    assert!((b / a - 0.25).abs() > 0.1);
}
fn carried(s: exact_game_3d::Solids) -> Option<bool> {
    let (sim, v, mut r) = prepare(
        Args {
            instances: 0,
            lamps: 1,
            moving: 1,
            ..Args::default()
        },
        s,
    );
    let mut frames = Vec::new();
    let mut centres = Vec::new();
    for phase in [0.0, 0.5, 1.0] {
        frames.push(draw(&sim, &v, &mut r, phase, frames.is_empty()));
        let report = r.report(&sim, &v, phase);
        let light = report
            .seen
            .iter()
            .find(|s| s.record.sort >> 56 == 127)
            .unwrap();
        centres.push((light.placed.rect[0] + light.placed.rect[2]) * 0.5);
    }
    let pictures = device::draw(&mut device::device()?, &frames);
    let reports = centres[0] < centres[1]
        && centres[1] < centres[2]
        && (centres[1] * 2.0 - centres[0] - centres[2]).abs() < 0.01;
    let pixels = pictures[0] != pictures[1] && pictures[1] != pictures[2];
    eprintln!("carried report {centres:?}; phase pixels distinct {pixels}");
    Some(reports && pixels)
}
#[test]
fn carried_light_moves_in_reports_and_pixels() {
    if let Some(ok) = carried(solids()) {
        assert!(ok);
    }
}
#[cfg(debug_assertions)]
#[test]
fn seeded_tick_pose_is_refused() {
    let mut s = solids();
    s.cluster_seed(ClusterFault::TickPose);
    if let Some(ok) = carried(s) {
        assert!(!ok);
    }
}
#[cfg(debug_assertions)]
#[test]
fn spot_cone_changes_pixels() {
    let Some(mut gpu) = device::device() else {
        return;
    };
    let picture = |s| {
        let (sim, v, mut r) = prepare(Args::default(), s);
        draw(&sim, &v, &mut r, 1.0, true)
    };
    let a = device::draw(&mut gpu, &[picture(solids())]).remove(0);
    let mut s = solids();
    s.cluster_seed(ClusterFault::NoCone);
    let b = device::draw(&mut device::device().unwrap(), &[picture(s)]).remove(0);
    assert!(a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > 2));
}

#[test]
fn enabled_clusters_without_lamps_preserve_the_picture() {
    #[path = "scene/mod.rs"]
    mod scene;
    let Some(mut gpu) = device::device() else {
        return;
    };
    let mut solids = scene::solids();
    solids.lamps();
    let with = device::draw(&mut gpu, &scene::frames_with(solids));
    let plain = device::draw(
        &mut device::device().unwrap(),
        &scene::frames_with(scene::solids()),
    );
    assert_eq!(with, plain);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_squared_intensity_is_refused() {
    let wrong = || {
        let mut s = solids();
        s.cluster_seed(ClusterFault::IntensitySquared);
        s
    };
    let Some(a) = linear(12.0, 2.0, wrong()) else {
        return;
    };
    let b = linear(24.0, 2.0, wrong()).unwrap();
    assert!((b / a - 2.0).abs() > 1.0);
}
