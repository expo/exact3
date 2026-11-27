mod common;
mod lantern_frames;
use common::*;
use exact_gpu_device::{Command, Handle};

#[test]
fn bell_frames_are_pinned_with_sparks_in_the_air() {
    let frames = lantern_frames::frames(0);
    let pins: Vec<_> = frames
        .iter()
        .map(|f| digest(&exact_gpu_device::encode(f)))
        .collect();
    eprintln!("bell frame pins: {pins:?}");
    // The first pin includes the preserved kept-atlas sampling anchor in the compact shader.
    assert_eq!(
        pins,
        [
            5379549744588505056,
            17828836084953377937,
            8962439444910462418,
            1453650103102046083,
            3108440404899460801,
            12444131008632275522
        ]
    );
}

#[test]
fn bell_pixels_are_read_from_the_native_device() {
    let mut device = gpu::open("bell sparks").expect("a device for sparks");
    gpu::attach(&mut device, 0, [640, 360]).unwrap();
    let mut control = gpu::open("bell without particle draws").expect("a device for the control");
    gpu::attach(&mut control, 0, [640, 360]).unwrap();
    let frames = lantern_frames::frames(0);
    for (i, mut frame) in frames.into_iter().enumerate() {
        frame.commands.pop();
        frame.commands.push(Command::ReadTexture {
            texture: Handle::new(0, 1),
            into: 1,
        });
        let pixels = gpu::submit(&mut device, &frame).unwrap().unwrap();
        frame
            .commands
            .retain(|c| !matches!(c, Command::Draw(v, _) if v.end - v.start == 144));
        let without = gpu::submit(&mut control, &frame).unwrap().unwrap();
        let mask: Vec<u8> = pixels
            .chunks_exact(4)
            .zip(without.chunks_exact(4))
            .map(|(a, b)| u8::from((0..3).any(|c| a[c].abs_diff(b[c]) > 3)))
            .collect();
        if i == 3 {
            assert!(
                mask.iter().any(|v| *v != 0),
                "spark comparison has no particle pixels"
            );
        }
        if let Ok(dir) = std::env::var("PARTICLE_RECORD") {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(format!("{dir}/lantern-{i}.rgba"), pixels).unwrap();
            std::fs::write(format!("{dir}/lantern-{i}.mask"), mask).unwrap();
        }
    }
    if let Ok(dir) = std::env::var("PARTICLE_RECORD") {
        std::fs::write(
            format!("{dir}/lantern-target.bin"),
            exact_gpu_device::encode(&make_target(0, 1, [640, 360])),
        )
        .unwrap();
        std::fs::write(
            format!("{dir}/lantern-frames.bin"),
            lantern_frames::encoded(),
        )
        .unwrap();
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_missing_spark_draw_changes_the_pin() {
    let mut frame = lantern_frames::frames(0).remove(3);
    let before = digest(&exact_gpu_device::encode(&frame));
    frame
        .commands
        .retain(|c| !matches!(c, Command::Draw(v, _) if v.end - v.start == 144));
    assert_ne!(digest(&exact_gpu_device::encode(&frame)), before);
}

#[test]
#[ignore = "records warm frame CPU cost"]
fn native_bell_frame_readings() {
    for tick in [50, 80] {
        let mut reading = lantern_frames::prepare(tick);
        let started = std::time::Instant::now();
        lantern_frames::measure(&mut reading, 10_000);
        eprintln!(
            "bell tick={tick} frame CPU={:?}",
            started.elapsed() / 10_000
        );
    }
}
