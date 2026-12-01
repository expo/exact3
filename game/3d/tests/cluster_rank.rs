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
/// The lamp positions the frame uploads, with 256 visible lamps behind one that ends
/// in front of the near plane by `gap`.
fn past_the_near_plane(gap: f32) -> (Vec<[f32; 3]>, [f32; 3], [f32; 3]) {
    let mut s = State {
        count: 257,
        ..State::default()
    };
    // Radius one, ending `gap` before the near plane at depth 0.1.
    s.lights[0].range = 1.0;
    s.lights[0].pose.translation = Vec3::new(0.0, 0.0, 0.9 + gap);
    for i in 1..257 {
        let l = &mut s.lights[i];
        l.range = 0.5;
        l.pose.translation = Vec3::new(0.0, 0.0, -3.0 - i as f32 * 0.1);
    }
    let at = |v: Vec3| [v.x, v.y, v.z];
    let hidden = at(s.lights[0].pose.translation);
    let farthest = at(s.lights[256].pose.translation);
    let (sim, v, mut r) = prepare(s, SIZE);
    let mut storage = buffers::Storage::default();
    storage.apply(&draw(&sim, &v, &mut r, SIZE, true));
    let float = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
    let uploaded = storage
        .get(11)
        .chunks(64)
        .map(|l| [float(&l[0..4]), float(&l[4..8]), float(&l[8..12])])
        .collect();
    (uploaded, hidden, farthest)
}
/// A lamp wholly in front of the near plane lights no fragment, so it takes no place
/// among the 256: the farthest visible lamp keeps its contribution. Its gap, `1e-5`,
/// is under any widening of a depth range by a part in `2^16` of its size.
#[test]
fn a_lamp_before_the_near_plane_displaces_no_visible_lamp() {
    let (uploaded, hidden, farthest) = past_the_near_plane(0.00001);
    assert!(
        uploaded.contains(&farthest),
        "the farthest visible lamp is dropped"
    );
    assert!(
        !uploaded.contains(&hidden),
        "a lamp before the near plane is uploaded"
    );
}
