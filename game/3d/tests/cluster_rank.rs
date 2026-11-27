//! Overflow keeps reaching lights; an away-facing spot cannot evict one.
#[path = "grid_scene/buffers.rs"]
mod buffers;
mod grid_scene;
use exact_game_core::math::{Quat, Vec3};
#[cfg(debug_assertions)]
use exact_gpu_device::Command;
use exact_gpu_device::Frame;
use grid_scene::*;
const SIZE: [u32; 2] = [32, 32];
fn scene() -> (Frame, usize) {
    let mut s = State {
        count: 16,
        ..State::default()
    };
    let l = &mut s.lights[15];
    l.spot = true;
    l.intensity = 1000.0;
    l.pose.rotation = Quat::from_axis_angle(Vec3::Y, core::f32::consts::PI);
    let (sim, v, mut r) = prepare(s, SIZE);
    (
        draw(&sim, &v, &mut r, SIZE, true),
        160 + ((9 * 9 + 4) * 16 + 8) * 16,
    )
}
fn accepts(f: &Frame, at: usize) -> bool {
    let mut storage = buffers::Storage::default();
    storage.apply(f);
    let cell = &storage.get(10)[at..at + 16];
    cell[0] == 15 && cell[1..] == (0u8..15).collect::<Vec<_>>()
}
#[test]
fn cone_aware_overflow_preserves_lower_index_ties() {
    let (f, at) = scene();
    assert!(accepts(&f, at));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_cone_blind_rank_is_refused() {
    let (mut f, at) = scene();
    let mut storage = buffers::Storage::default();
    storage.apply(&f);
    let grid = storage.bound.iter().find(|b| b.0 == 10).unwrap().1;
    for c in &f.commands {
        if let Command::WriteBuffer {
            buffer,
            offset,
            bytes,
        } = c
        {
            if *buffer == grid
                && *offset <= at as u64
                && at + 16 <= *offset as usize + bytes.length as usize
            {
                let start = bytes.offset as usize + at - *offset as usize;
                f.bytes[start + 1] = 15;
            }
        }
    }
    assert!(!accepts(&f, at));
}
