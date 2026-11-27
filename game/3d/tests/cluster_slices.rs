//! Device slice reads at the CPU's inner boundaries, independent of attenuation.
#![cfg(not(target_arch = "wasm32"))]
mod device;
mod grid_scene;
#[path = "grid_scene/record.rs"]
mod record;
use exact_game_core::math::{powf, Vec3};
use grid_scene::*;
const SIZE: [u32; 2] = [33, 33];

#[path = "grid_scene/shader.rs"]
mod edit;
fn boundary(ortho: bool, near: f32, k: usize, seed: bool) -> bool {
    let d = if ortho {
        -1000.0 + 2000.0 * k as f32 / 24.0
    } else {
        near * powf(1000.0f32.max(near * 2.0) / near, k as f32 / 24.0)
    };
    let r = if ortho { 1.0 } else { d };
    let mut s = State {
        near,
        ortho,
        wall: -d,
        ..State::default()
    };
    s.lights[0].pose.translation = Vec3::new(0.0, 0.0, -(d + r));
    s.lights[0].range = r;
    let (sim, v, mut renderer) = prepare(s, SIZE);
    let mut f = draw(&sim, &v, &mut renderer, SIZE, true);
    edit::shader(&mut f, |text| {
        // A tangent light has zero physical attenuation. Read its cell membership
        // through the actual fragment lookup so that a missing cell stays visible.
        let mut text = text.replace(
            "return lit_shade(in, front, 1.0);",
            "return vec4f(lit_local(in, vec3f(0.0), vec3f(0.0), vec3f(0.0), 0.0, 0.0), 1.0);",
        );
        let start = text.find("var c = vec3f(0.0);\nfor (var i = 1u;").unwrap();
        let end = start + text[start..].find("return c;\n}").unwrap() + "return c;\n}".len();
        text.replace_range(start..end, "return vec3f(f32(cell.x & 255u));\n}");
        if seed {
            let start = text
                .find("let depth = dot(in.world - lit_grid.eye.xyz")
                .unwrap();
            let end = start + text[start..].find("let cell =").unwrap();
            text.replace_range(start..end, &format!("let depth = dot(in.world - lit_grid.eye.xyz, lit_grid.forward.xyz);\nlet z = {}u;\n",k-1));
        }
        text
    });
    let frames = [f];
    let pictures = device::draw(
        &mut device::device().expect("slice check needs an adapter"),
        &frames,
    );
    if !seed {
        record::record(
            &format!("slice-{ortho}-{}-{k}", near.to_bits()),
            &frames,
            &pictures,
        );
    }
    let picture = &pictures[0];
    let pixel = picture[((SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) * 4) as usize];
    eprintln!("ortho={ortho} near={near} boundary={k} depth={d} membership_pixel={pixel}");
    pixel > 100
}
#[test]
fn every_inner_boundary_reads_the_filled_cell() {
    let mut missed = Vec::new();
    for (ortho, near) in [(false, 0.00001), (false, 10.0), (true, 0.1)] {
        for k in 1..24 {
            if !boundary(ortho, near, k, false) {
                missed.push((ortho, near, k));
            }
        }
    }
    assert!(missed.is_empty(), "missing cells: {missed:?}");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_previous_slice_is_refused() {
    assert!(!boundary(false, 10.0, 12, true));
}
