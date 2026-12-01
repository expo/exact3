//! The direct term against its integral. `integral::direct` is the shader's
//! direct term (`lit_direct` in `lit.wgsl`) written again in Rust; a check on
//! this machine's adapter holds the two equal at stated points, at the easy
//! angles and where the term returns most, so the integral is of the shader's
//! own lobe. Then: the light the direct term returns over the hemisphere, for a
//! white dielectric and a white metal, within a stated bound at every
//! roughness and view angle, with the integral seen to converge.
#![cfg(not(target_arch = "wasm32"))]
use crate::integral;
use crate::stage;

use exact_game_3d::SolidsFault;
use integral::{albedo, dielectric, direct, dot, terms, view};
use stage::*;
use std::f64::consts::PI;

/// A plane tilted about x by `turn` has the normal (0, cos, sin) seen from
/// straight above: in its own frame, the view and a light are turned back.
fn turned(d: [f64; 3], turn: f64) -> [f64; 3] {
    let (s, c) = turn.sin_cos();
    [d[0], d[1] * c + d[2] * s, d[2] * c - d[1] * s]
}

/// The inverse: a direction of the plane's own frame, in the world.
fn unturned(d: [f64; 3], turn: f64) -> [f64; 3] {
    turned(d, -turn)
}

/// The direct term of the shader and of `direct` for a plane seen at `nv`, at
/// four roughnesses, a metal and a dielectric, under each light given in the
/// plane's own frame: the largest difference as a share of the larger.
fn agreement_at(
    nv: f64,
    roughness: [f32; 4],
    lights: &[[f64; 3]],
    lux: f64,
    faults: &[SolidsFault],
) -> Option<f64> {
    let turn = nv.acos();
    // Seen at a grazing angle a plane is long enough to show eight pixels.
    let long = (2.0 / nv).max(12.0) as f32;
    let mut worst = 0.0f64;
    for metallic in [0.0, 1.0] {
        let own = roughness.map(|r| [1.0, metallic, r]);
        for light in lights {
            let length = dot(*light, *light).sqrt();
            let l = light.map(|c| c / length);
            let sun = unturned(l, turn).map(|c| -c as f32);
            let stage = Stage {
                sun,
                lux: lux as f32,
                own,
                ..Stage::default()
            };
            let read = planes(stage, turn as f32, long, faults)?;
            let v = turned([0.0, 1.0, 0.0], turn);
            for (r, read) in roughness.iter().zip(read) {
                let model = lux * direct(l, v, 1.0, metallic as f64, *r as f64);
                let off = (read as f64 - model).abs() / model.max(read as f64).max(1.0);
                worst = worst.max(off);
            }
        }
    }
    Some(worst)
}

/// The easy angles: four roughnesses from 0.3, three tilts to n·v 0.45, two
/// suns.
fn agreement(faults: &[SolidsFault]) -> Option<f64> {
    let mut worst = 0.0f64;
    for turn in [0.0f64, 0.5, 1.1] {
        let lights = [[0.3, -1.0, 0.2], [-0.5, -0.6, 0.4]].map(|sun| {
            let l = turned(sun.map(|c: f64| -c), turn);
            l.map(|c| c / dot(l, l).sqrt())
        });
        let read = agreement_at(turn.cos(), [0.3, 0.5, 0.75, 1.0], &lights, 1000.0, faults)?;
        worst = worst.max(read);
    }
    eprintln!("at the easy angles the shader and `direct` differ by at most {worst}");
    Some(worst)
}

/// Half precision holds a part in 2,048; the rest is the device's arithmetic.
const AGREE: f64 = 0.002;

#[test]
fn the_rust_lobe_is_the_shader_s() {
    let Some(worst) = agreement(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(worst <= AGREE, "{worst}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_lobe_changed_in_the_shader_is_refused() {
    if let Some(worst) = agreement(&[SolidsFault::MetalAsDielectric]) {
        assert!(worst > AGREE, "{worst}");
    }
}

/// The roughnesses and view angles the bound holds over.
const ROUGHNESS: [f64; 8] = [0.045, 0.1, 0.2, 0.3, 0.5, 0.7, 0.85, 1.0];
const VIEWS: [f64; 9] = [1.0, 0.8, 0.6, 0.4, 0.2, 0.1, 0.05, 0.03, 0.02];

/// Over the grid, the most a white surface of `metallic` returns of the light
/// arriving, at `samples` points an integral, with its roughness and view; and
/// the largest difference from the same at `samples / 4`.
fn most_returned(
    lobe: &dyn Fn([f64; 3], [f64; 3], f64, f64) -> f64,
    metallic: f64,
    samples: u32,
) -> ((f64, f64, f64), f64) {
    let (mut most, mut drift) = ((0.0f64, 0.0, 0.0), 0.0f64);
    for rough in ROUGHNESS {
        for nv in VIEWS {
            let at = |n| albedo(&|l, v| lobe(l, v, metallic, rough), rough, nv, n);
            let (fine, coarse) = (at(samples), at(samples / 4));
            drift = drift.max((fine - coarse).abs());
            if fine > most.0 {
                most = (fine, rough, nv);
            }
        }
    }
    (most, drift)
}

const SAMPLES: u32 = 1 << 16;

/// The model weighs diffuse light by what a dielectric lets in on the way in
/// and on the way out, so the term keeps energy: a white dielectric returns at
/// most 1.02 of the light arriving, a white metal 1.01 (its lobe loses what
/// single scattering does), over every roughness from 0.045 to one and every
/// view to n·v 0.02. Two sample counts, a fourfold apart, agree to 0.002.
const DIELECTRIC: f64 = 1.02;
const METAL: f64 = 1.01;
const CONVERGED: f64 = 0.002;

fn keeps_energy(lobe: &dyn Fn([f64; 3], [f64; 3], f64, f64) -> f64) -> Result<String, String> {
    let mut said = String::new();
    for (metallic, bound) in [(0.0, DIELECTRIC), (1.0, METAL)] {
        let ((most, rough, nv), drift) = most_returned(lobe, metallic, SAMPLES);
        let line = format!(
            "metallic {metallic}: at most {most:.4} (roughness {rough}, n.v {nv}); \
             the integral moves {drift:.5} at a quarter of the samples"
        );
        eprintln!("{line}");
        if most > bound || drift > CONVERGED {
            return Err(line);
        }
        said += &line;
    }
    Ok(said)
}

fn shader_lobe(l: [f64; 3], v: [f64; 3], metallic: f64, rough: f64) -> f64 {
    direct(l, v, 1.0, metallic, rough)
}

#[test]
fn the_direct_term_keeps_energy() {
    keeps_energy(&shader_lobe).unwrap();
}

/// The coupling the cited standard gives in its simple form: diffuse weighed
/// by one minus the Fresnel term at each light's half vector. At a grazing
/// view a smooth dielectric returns its mirror reflection and nearly all its
/// diffuse light as well.
#[test]
fn seeded_one_angle_coupling_is_refused() {
    let one_angle = |l: [f64; 3], v: [f64; 3], metallic: f64, rough: f64| {
        let (specular, _) = terms(l, v, 1.0, metallic, rough);
        let h = [l[0] + v[0], l[1] + v[1], l[2] + v[2]];
        let vh = dot(v, h) / dot(h, h).sqrt();
        let diffuse = (1.0 - metallic) * (1.0 - dielectric(vh.max(0.0))) / PI;
        specular + diffuse * l[1].max(0.0)
    };
    let refused = keeps_energy(&one_angle).unwrap_err();
    eprintln!("refused: {refused}");
}

/// Where a white surface of `metallic` returns most over the grid (at a
/// sixteenth of the samples), the shader against `direct` at that roughness
/// and view, and three others, under three lights: two whose half vector lies
/// three and ten degrees from the normal toward the view, and one from aside.
fn agreement_where_most(faults: &[SolidsFault]) -> Option<f64> {
    let mut worst = 0.0f64;
    for metallic in [0.0, 1.0] {
        let ((_, rough, nv), _) = most_returned(&shader_lobe, metallic, SAMPLES / 16);
        let v = view(nv);
        // The view is (sin, cos, 0) here and (0, cos, -sin) in the plane's own
        // frame: a half vector leans from the normal toward it.
        let v = [0.0, v[1], -v[0]];
        let lean = |degrees: f64| {
            let (s, c) = degrees.to_radians().sin_cos();
            let h = [0.0, c, -s];
            let vh = dot(v, h);
            [0, 1, 2].map(|n| 2.0 * vh * h[n] - v[n])
        };
        let lights = [lean(3.0), lean(10.0), [0.5, 0.8, 0.3]];
        let roughness = [rough as f32, 0.1, 0.3, 1.0];
        // Dim enough that a mirror's reflection stays under the scene's cap.
        let read = agreement_at(nv, roughness, &lights, 200.0, faults)?;
        eprintln!(
            "metallic {metallic}: most at roughness {rough}, n.v {nv}; the shader and \
             `direct` differ there by at most {read}"
        );
        worst = worst.max(read);
    }
    Some(worst)
}

#[test]
fn the_rust_lobe_is_the_shader_s_where_it_returns_most() {
    let Some(worst) = agreement_where_most(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(worst <= AGREE, "{worst}");
}

/// A change to the shader alone that shows only at a grazing view: the view's
/// cosine held at 0.1 or more.
#[cfg(debug_assertions)]
#[test]
fn seeded_grazing_view_floored_in_the_shader_is_refused() {
    if let Some(worst) = agreement_where_most(&[SolidsFault::GrazingFloor]) {
        assert!(worst > AGREE, "{worst}");
    }
    if let Some(worst) = agreement(&[SolidsFault::GrazingFloor]) {
        eprintln!("at the easy angles the seed differs by {worst}");
    }
}
