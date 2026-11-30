//! A view without post effects retains its encoded first and steady frames.
mod common;
use common::*;
use exact_game_render_core::{PassTarget, ScheduledPass};

fn frames(offscreen: bool) -> Vec<exact_gpu_device::Frame> {
    let (mut sim, mut view, mut renderer) = (stage(8), view(32, 32), renderer(None));
    advance(&mut renderer, &mut sim, &mut [&mut view], 2);
    let mut frames = Vec::new();
    for _ in 0..2 {
        let frame = if offscreen {
            renderer.frame_scheduled(
                &sim,
                &view,
                1.0,
                target(0, 1),
                &[
                    ScheduledPass::color().target(PassTarget::Color("unused", [32, 32])),
                    ScheduledPass::color(),
                ],
            )
        } else {
            renderer.frame(&sim, &view, 1.0, target(0, 1))
        };
        frames.push(frame);
    }
    frames
}

/// The kept frames, stored as hexadecimal text so the tree holds no binary file.
fn kept() -> Vec<u8> {
    let text = include_str!("post_baseline.hex");
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    digits.chunks(2).map(byte).collect()
}

fn unchanged(offscreen: bool) -> Check {
    ensure!(
        frames(offscreen)
            .iter()
            .flat_map(exact_gpu_device::encode)
            .eq(kept()),
        "encoded frames changed for a view without effects"
    );
    Ok(())
}

#[test]
fn no_effect_retains_encoded_frames() {
    unchanged(false).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_pinned_no_effect_frames_both_clear_the_target() {
    let Some(mut gpu) = device::open("no-effect baseline") else {
        return;
    };
    device::attach(&mut gpu, 0, [32, 32]).unwrap();
    for frame in frames(false) {
        let pixels = device::draw(&mut gpu, frame, 0).unwrap();
        assert_eq!(pixels.len(), 32 * 32);
        assert!(pixels.iter().all(|p| *p == device::BLACK));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_unused_offscreen_target_changes_the_frame() {
    refused(unchanged(true), "encoded frames changed");
}
