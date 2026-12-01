//! The device law of the light grid's depth slices, read through the real lookup.
//!
//! The processor lists a light in exactly the slices its depth range reaches. A
//! fragment finds its slice from its interpolated position, and neither WGSL (13.3.1.4)
//! nor WebGPU (2.2.2) gives interpolation an accuracy: the software device here reads a
//! wall whose vertices all hold one depth one unit in the last place nearer. So the law
//! a device is held to is: with no capacity overflow and the fragment well inside its x
//! and y tile, a fragment more than `ε` inside both depth ends of a light's range reads
//! that light; within `ε` of either end it may or may not. `ε = 2^-16 · (|eye|₁ +
//! |light|₁ + R)` is this test's tolerance, not a bound on devices.
//!
//! At every inner boundary, in three views, a light's range ends on the boundary, so
//! the slice across it does not list the light (the test reads the processor's lists
//! to hold that), and a wall stands `2ε` inside that end: one light behind the wall
//! (its near end), one in front (its far end). Each view's cases are one sequence of
//! frames on one device.
#![cfg(not(target_arch = "wasm32"))]
#[path = "grid_scene/buffers.rs"]
mod buffers;
mod device;
mod grid_scene;
#[path = "grid_scene/record.rs"]
mod record;
use exact_game_core::math::Vec3;
use grid_scene::*;
const SIZE: [u32; 2] = [33, 33];
#[path = "grid_scene/shader.rs"]
mod edit;
#[path = "grid_scene/slices.rs"]
mod slices;
use slices::*;
/// One boundary case: the scene, the slice the wall's fragments read and the slice
/// across the boundary.
fn case(ortho: bool, near: f32, k: usize, end: End) -> (State, usize, usize) {
    let (c, r, wall) = light(ortho, near, k, end);
    let mut s = State {
        near,
        ortho,
        wall: -wall,
        ..State::default()
    };
    s.lights[0].pose.translation = Vec3::new(0.0, 0.0, -c);
    s.lights[0].range = r;
    match end {
        End::Near => (s, k, k - 1),
        End::Far => (s, k - 1, k),
    }
}
/// Whether the fragment at the screen's centre reads the light, for each case drawn in
/// order on one device; `seed` forces every lookup to that slice.
fn reads(name: &str, cases: &[(bool, f32, usize, End)], seed: Option<usize>) -> Vec<bool> {
    let scenes: Vec<_> = cases.iter().map(|c| case(c.0, c.1, c.2, c.3)).collect();
    let (mut sim, mut v, mut renderer) = prepare(scenes[0].0, SIZE);
    let mut storage = buffers::Storage::default();
    let mut frames = Vec::new();
    for (n, ((s, inside, across), c)) in scenes.iter().zip(cases).enumerate() {
        if n > 0 {
            sync(&mut sim, &mut v, &mut renderer, s);
        }
        let mut f = draw(&sim, &v, &mut renderer, SIZE, n == 0);
        storage.apply(&f);
        let grid = storage.get(10);
        let lists = |z: usize| {
            let cell = 160 + ((z * 9 + 4) * 16 + 8) * 16;
            grid[cell + 1..=cell + grid[cell] as usize].contains(&0)
        };
        assert!(
            lists(*inside) && !lists(*across),
            "{c:?}: the lists must end at the boundary"
        );
        edit::shader(&mut f, |text| {
            // At its range a light has zero attenuation. Read its cell membership
            // through the actual fragment lookup so that a missing cell stays visible.
            let mut text = text.replace(
                "return lit_shade(in, front, 1.0);",
                "return vec4f(lit_local(in, vec3f(0.0), vec3f(0.0), vec3f(0.0), 0.0, 0.0), 1.0);",
            );
            let start = text.find("var c = vec3f(0.0);\nfor (var i = 1u;").unwrap();
            let end = start + text[start..].find("return c;\n}").unwrap() + "return c;\n}".len();
            text.replace_range(start..end, "return vec3f(f32(cell.x & 255u));\n}");
            if let Some(z) = seed {
                let start = text
                    .find("let depth = dot(in.world - lit_grid.eye.xyz")
                    .unwrap();
                let end = start + text[start..].find("let cell =").unwrap();
                text.replace_range(
                    start..end,
                    &format!(
                        "let depth = dot(in.world - lit_grid.eye.xyz, lit_grid.forward.xyz);\n\
                         let z = {z}u;\n"
                    ),
                );
            }
            text
        });
        frames.push(f);
    }
    let pictures = device::draw(
        &mut device::device().expect("slice check needs an adapter"),
        &frames,
    );
    if seed.is_none() {
        record::record(name, &frames, &pictures);
    }
    let centre = ((SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) * 4) as usize;
    cases
        .iter()
        .zip(&pictures)
        .map(|(c, picture)| {
            eprintln!("{c:?}: pixel {}", picture[centre]);
            picture[centre] > 100
        })
        .collect()
}
#[test]
fn a_fragment_inside_both_ends_reads_the_light_at_every_inner_boundary() {
    let mut missed = Vec::new();
    for (ortho, near) in VIEWS {
        let cases: Vec<_> = (1..24)
            .flat_map(|k| [End::Near, End::Far].map(|end| (ortho, near, k, end)))
            .collect();
        let name = format!("slices-{ortho}-{}", near.to_bits());
        for (c, read) in cases.iter().zip(reads(&name, &cases, None)) {
            if !read {
                missed.push(*c);
            }
        }
    }
    assert!(missed.is_empty(), "missing cells: {missed:?}");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_previous_slice_is_refused() {
    assert_eq!(
        reads("", &[(false, 10.0, 12, End::Near)], Some(11)),
        [false]
    );
}
#[cfg(debug_assertions)]
#[test]
fn seeded_next_slice_is_refused() {
    assert_eq!(reads("", &[(false, 10.0, 12, End::Far)], Some(12)), [false]);
}
