//! The seams between the sun's cascades (LLP 1183.007 L3): three cascades of
//! the default size seen as the example sees, a ground that crosses each seam
//! and a shadow's edge along it. At a seam the texel and the receiver's move
//! along its normal both step; whether that shows is read by moving the seams
//! and comparing the pictures. Drawn on this machine's adapter.
#![cfg(not(target_arch = "wasm32"))]
use crate::stage;

use exact_game_3d::SolidsFault;
use stage::*;

/// The ground, and a wall two metres high and sixty long beside the view,
/// from 1.5 metres before the camera's feet to sixty past, under a sun
/// travelling along x and down: its shadow's edge runs from near the camera
/// to past the last cascade. Three cascades of 2,048 texels reaching fifty
/// metres. The float scene's red.
fn picture(faults: &[SolidsFault]) -> Option<Vec<f32>> {
    let mut wall = Item::new(CUBE, GREY, [-1.5, 1.0, -25.0]);
    wall.scale = [0.2, 2.0, 60.0];
    let stage = Stage {
        items: [
            Item::new(GROUND, WHITE, [0.0; 3]),
            wall,
            Item::default(),
            Item::default(),
        ],
        count: 2,
        height: 3.2,
        sun: [1.0, -1.0, 0.0],
        lux: 1000.0,
        cascades: 3,
        size: 2048,
        distance: 50.0,
        perspective: true,
        ..Stage::default()
    };
    let scene = scenes(stage, faults, &[], 0, &[1.0])?.remove(0);
    Some(scene.iter().map(|p| p[0]).collect())
}

/// Each seam's depth along the view, the texel either side and the pixel
/// there, in metres: the fit's slices and spheres for this view, its boxes
/// widened by five texels (the fit's room, rounded up to a sixteenth of a
/// metre, is left out: it moves each texel by under a hundredth).
fn seams() -> Vec<(f32, f32, f32, f32)> {
    let (near, far, n) = (0.1f32, 50.0f32, 3);
    let y = (0.9f32 * 0.5).tan();
    let ends: Vec<f32> = (0..=n)
        .map(|i| match i == n {
            true => far,
            false => {
                let t = i as f32 / n as f32;
                0.7 * near * (far / near).powf(t) + 0.3 * (near + (far - near) * t)
            }
        })
        .collect();
    let texel = |i: usize| {
        let (a, b) = (ends[i], ends[i + 1]);
        let radius = ((y * b).powi(2) * 2.0 + ((b - a) * 0.5).powi(2)).sqrt();
        2.0 * radius / (1.0 - 10.0 / 2048.0) / 2048.0
    };
    (1..n as usize)
        .map(|i| {
            (
                ends[i],
                texel(i - 1),
                texel(i),
                2.0 * ends[i] * y / SIDE as f32,
            )
        })
        .collect()
}

/// The fixture read from the cascades after the finest, against it as drawn:
/// the pixels that change, and whether each is on a shadow's edge in the
/// picture as drawn (within two pixels of it, some ground is in shadow and
/// some in light).
fn stepped() -> Option<Vec<(usize, f32, bool)>> {
    let (drawn, coarser) = (picture(&[])?, picture(&[SolidsFault::FinestSkipped])?);
    let lit = drawn.iter().copied().fold(0.0, f32::max);
    let side = SIDE as usize;
    // Within two pixels, some ground in shadow and some in light.
    let on_edge = |n: usize| {
        let (x, y) = ((n % side) as i32, (n / side) as i32);
        let near = (-2..=2).flat_map(|dy| (-2..=2).map(move |dx| (x + dx, y + dy)));
        let near =
            near.filter(|(x, y)| (0..side as i32).contains(x) && (0..side as i32).contains(y));
        let light: Vec<f32> = near
            .map(|(x, y)| drawn[y as usize * side + x as usize] / lit)
            .collect();
        light.iter().any(|l| *l < 0.5) && light.iter().any(|l| *l > 0.5)
    };
    let changed = drawn.iter().zip(&coarser).enumerate();
    let changed = changed.filter(|(_, (a, b))| (*a - *b).abs() >= 0.01 * lit);
    let read: Vec<_> = changed
        .map(|(n, (a, b))| (n, (a - b).abs() / lit, on_edge(n)))
        .collect();
    for (depth, before, after, pixel) in seams() {
        eprintln!(
            "the seam at {depth:.2} m: texel {before:.4} m, then {after:.4} m; the receiver's \
             move steps by up to {:.4} m; a pixel there is {pixel:.3} m",
            2.5 * (after - before)
        );
    }
    let most = read.iter().map(|r| r.1).fold(0.0, f32::max);
    eprintln!(
        "read from the next cascades, {} pixels change, by at most {most} of the light",
        read.len()
    );
    Some(read)
}

/// What a seam steps to: read from the next cascade, a pixel changes only on a
/// shadow's edge; and at each seam the texel and the receiver's move step by
/// less than a pixel there. At this size a seam shows only where it meets an
/// edge, as a step in that edge's shading of one pixel.
#[test]
fn a_seam_steps_on_a_shadow_s_edge_alone() {
    for (_, before, after, pixel) in seams() {
        assert!(after < pixel && 2.5 * (after - before) < pixel);
    }
    let Some(read) = stepped() else {
        return eprintln!("not run: no adapter");
    };
    assert!(read.iter().all(|(_, _, edge)| *edge), "{read:?}");
}
