//! Physical light: stated numbers for a stated shading model, read from the
//! float scene before any effect.
#![cfg(not(target_arch = "wasm32"))]
use crate::device;
mod probe;

use exact_game_3d::{Material, SolidsFault};
use probe::{at, draw, Camera3, Light};

/// A white, rough dielectric facing a sun of 100,000 lux, seen along its normal.
fn sunlit(lux: f32, faults: &[SolidsFault]) -> Option<(Vec<u8>, Vec<f32>)> {
    let light = Light {
        lux,
        ..Light::default()
    };
    draw(light, Material::new([1.0; 3]).roughness(1.0), faults)
}

/// The shading model's number for that plane. Its glossy lobe is glTF 2.0's
/// metallic-roughness model's (its appendix B); its diffuse term base / pi is
/// weighed by what a dielectric lets in on the way in and on the way out,
/// (1 - F(n.l)) (1 - F(n.v)). At roughness one and normal incidence the
/// distribution is 1 / pi, the height-correlated visibility 1/4 and Fresnel
/// 0.04, so 100,000 (0.96 0.96 / pi + 0.01 / pi) = 29,654.8 candela a square
/// metre.
const SUNLIT: f32 = 100_000.0 * (0.96 * 0.96 + 0.01) / std::f32::consts::PI;

/// Within a twentieth of a percent: half precision holds 30,876 to within 8.
fn reads_sunlit(float: &[f32]) -> bool {
    let [r, g, b] = at(float, 8, 8);
    [r, g, b]
        .iter()
        .all(|v| (v - SUNLIT).abs() <= SUNLIT * 0.0005)
}

#[test]
fn a_white_rough_plane_under_100000_lux_reads_the_model() {
    let Some((_, float)) = sunlit(100_000.0, &[]) else {
        return eprintln!("not run: no adapter");
    };
    eprintln!("the plane reads {:?}", at(&float, 8, 8));
    assert!(
        reads_sunlit(&float),
        "{:?}, the model gives {SUNLIT}",
        at(&float, 8, 8)
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_diffuse_without_pi_is_refused() {
    let Some((_, float)) = sunlit(100_000.0, &[SolidsFault::DiffuseWithoutPi]) else {
        return;
    };
    eprintln!("seeded: the plane reads {:?}", at(&float, 8, 8));
    assert!(!reads_sunlit(&float));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_diffuse_unattenuated_by_fresnel_is_refused() {
    let Some((_, float)) = sunlit(100_000.0, &[SolidsFault::DiffuseUnattenuated]) else {
        return;
    };
    eprintln!("seeded: the plane reads {:?}", at(&float, 8, 8));
    assert!(!reads_sunlit(&float));
}

/// The same plane under a sky of 1,000 candela everywhere and no sun: the
/// hemisphere's diffuse light, weighted by one minus the dielectric's
/// integrated reflectance E, and the glossy light, weighted by E, sum to the
/// sky's 1,000, within two steps of half precision (0.5 each).
fn ambient(faults: &[SolidsFault]) -> Option<f32> {
    let light = Light {
        sky: [[1000.0; 3]; 3],
        ambient: 1.0,
        ..Light::default()
    };
    let (_, float) = draw(light, Material::new([1.0; 3]).roughness(1.0), faults)?;
    let read = at(&float, 8, 8);
    eprintln!("under a uniform sky the plane reads {read:?}");
    Some(read[1])
}

#[test]
fn a_white_rough_plane_under_a_uniform_sky_returns_the_sky() {
    let Some(read) = ambient(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!((read - 1000.0).abs() <= 1.0, "{read}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_ambient_unattenuated_is_refused() {
    let Some(read) = ambient(&[SolidsFault::DiffuseUnattenuated]) else {
        return;
    };
    assert!((read - 1000.0).abs() > 1.0, "{read}");
}

/// A smooth metal under a sky of 1,000 candela everywhere, seen along its normal.
/// At the least roughness (0.045) and `n·v = 1` the glossy pair (`glossy.rs`)
/// gives F0 + 0, its whole held at one, and F0 is the base colour: the stated
/// triple is (900, 600, 300), read within four steps of half precision at each.
const METAL: [f32; 3] = [0.9, 0.6, 0.3];

fn metal(faults: &[SolidsFault]) -> Option<[f32; 3]> {
    let light = Light {
        sky: [[1000.0; 3]; 3],
        ambient: 1.0,
        ..Light::default()
    };
    let material = Material::new(METAL).metallic(1.0).roughness(0.0);
    let (_, float) = draw(light, material, faults)?;
    let read = at(&float, 8, 8);
    eprintln!("metal reads {read:?}");
    Some(read)
}

/// The stated triple, and whether `read` is within four half-precision steps of
/// it in every channel.
fn reads_metal(read: [f32; 3]) -> bool {
    (0..3).all(|c| {
        let stated = 1000.0 * METAL[c];
        let step = 2f32.powi(stated.log2().floor() as i32 - 10);
        (read[c] - stated).abs() <= 4.0 * step
    })
}

/// What a metal check read; a host with an adapter that read nothing fails.
fn metal_read(faults: &[SolidsFault]) -> Option<[f32; 3]> {
    let read = metal(faults);
    if read.is_none() {
        assert!(
            device::device().is_none(),
            "an adapter, and no picture read"
        );
        eprintln!("not run: no adapter");
    }
    read
}

#[test]
fn a_metal_reads_its_base_colour_at_normal_incidence() {
    if let Some(read) = metal_read(&[]) {
        assert!(reads_metal(read), "{read:?}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_metal_as_dielectric_is_refused() {
    if let Some(read) = metal_read(&[SolidsFault::MetalAsDielectric]) {
        assert!(!reads_metal(read), "{read:?}");
    }
}

/// Twice the illuminance reads twice the linear value, to within a part in a
/// thousand.
fn linear(faults: &[SolidsFault]) -> Option<bool> {
    let (_, once) = sunlit(30_000.0, faults)?;
    let (_, twice) = sunlit(60_000.0, faults)?;
    let ratio = at(&twice, 8, 8)[1] / at(&once, 8, 8)[1];
    eprintln!("twice the light reads {ratio} times");
    Some((ratio - 2.0).abs() < 0.002)
}

#[test]
fn twice_the_illuminance_reads_twice_the_value() {
    assert!(linear(&[]).unwrap_or(true));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_colour_after_encoding_is_refused() {
    assert!(!linear(&[SolidsFault::ColourAfterEncoding]).unwrap_or(false));
}

/// Word 0 of a solid's record is free: what it holds changes nothing drawn.
#[cfg(debug_assertions)]
#[test]
fn a_solid_s_word_0_is_read_by_nothing() {
    let Some((_, float)) = sunlit(100_000.0, &[SolidsFault::WordZeroScribbled]) else {
        return;
    };
    eprintln!("word 0 scribbled: the plane reads {:?}", at(&float, 8, 8));
    assert!(reads_sunlit(&float), "{:?}", at(&float, 8, 8));
}

/// The sRGB transfer of a linear value, as a byte.
fn encode(x: f32) -> u8 {
    let x = x.clamp(0.0, 1.0);
    let e = match x <= 0.0031308 {
        true => 12.92 * x,
        false => 1.055 * x.powf(1.0 / 2.4) - 0.055,
    };
    (e * 255.0).round() as u8
}

#[test]
fn a_lit_view_with_no_effect_shows_the_encoded_scene() {
    // A tenth of a lux: the plane reads 0.0321, under one.
    let Some((shown, float)) = sunlit(0.1, &[]) else {
        return;
    };
    let value = at(&float, 8, 8);
    let pixel = &shown[(8 * 16 + 8) * 4..(8 * 16 + 8) * 4 + 3];
    for c in 0..3 {
        assert!(
            encode(value[c]).abs_diff(pixel[c]) <= 1,
            "{value:?} shows {pixel:?}"
        );
    }
}

/// A single-sided plane seen from behind is not drawn; a double-sided one is, lit
/// from its own side.
fn back(double: bool, faults: &[SolidsFault]) -> Option<f32> {
    let light = Light {
        camera: Camera3::Below,
        lux: 100_000.0,
        up: true,
        ..Light::default()
    };
    let material = Material::new([1.0; 3]).roughness(1.0).double_sided(double);
    let (_, float) = draw(light, material, faults)?;
    Some(at(&float, 8, 8)[0])
}

#[test]
fn back_faces_are_culled_unless_a_material_is_double_sided() {
    let (Some(single), Some(double)) = (back(false, &[]), back(true, &[])) else {
        return;
    };
    eprintln!("from behind: single-sided {single}, double-sided {double}");
    assert_eq!(single, 0.0, "a single-sided plane from behind");
    assert!((double - SUNLIT).abs() <= SUNLIT * 0.0005, "{double}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_double_sided_culled_is_refused() {
    let double = back(true, &[SolidsFault::CullAlways]);
    eprintln!("seeded: the double-sided plane from behind reads {double:?}");
    assert!(double.is_none_or(|double| (double - SUNLIT).abs() > SUNLIT * 0.0005));
}

/// A plane whose owner is mirrored by the scale (-1, 1, 1) keeps its front: lit
/// from above and seen from above, single- and double-sided read the model's
/// number; seen from below, the single-sided one is culled and the
/// double-sided one is lit from its own side.
fn mirrored(double: bool, below: bool, faults: &[SolidsFault]) -> Option<f32> {
    let light = Light {
        camera: [Camera3::Above, Camera3::Below][below as usize],
        lux: 100_000.0,
        up: below,
        mirror: true,
        ..Light::default()
    };
    let material = Material::new([1.0; 3]).roughness(1.0).double_sided(double);
    let (_, float) = draw(light, material, faults)?;
    Some(at(&float, 8, 8)[0])
}

/// What is wrong with the four mirrored cases, one line each.
fn mirrored_wrong(faults: &[SolidsFault]) -> Option<Vec<String>> {
    let mut wrong = Vec::new();
    for (double, below) in [(false, false), (true, false), (false, true), (true, true)] {
        let read = mirrored(double, below, faults)?;
        let model = match !double && below {
            true => 0.0,
            false => SUNLIT,
        };
        eprintln!("mirrored, double-sided {double}, from below {below}: {read}");
        if (read - model).abs() > SUNLIT * 0.0005 {
            wrong.push(format!(
                "double {double}, below {below}: {read}, not {model}"
            ));
        }
    }
    Some(wrong)
}

#[test]
fn a_mirrored_solid_keeps_its_front() {
    let wrong = mirrored_wrong(&[]).unwrap_or_default();
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_handedness_ignored_is_refused() {
    let wrong = mirrored_wrong(&[SolidsFault::HandednessIgnored]);
    eprintln!("seeded: {wrong:?}");
    assert!(wrong.is_none_or(|wrong| !wrong.is_empty()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_fog_ignoring_height_is_refused() {
    let Some((read, model)) = fogged(0.5, &[SolidsFault::FogIgnoresHeight]) else {
        return;
    };
    eprintln!("seeded: the wall reads {read} against {model}");
    assert!(
        (read - model).abs() > model * 0.005,
        "{read} against {model}"
    );
}

/// The direction through the centre of a pixel of the level camera, whose
/// vertical field of view is one radian: how far it rises, and how far it
/// travels to the wall five metres ahead.
fn ray(x: u32, y: u32) -> (f32, f32) {
    let tan = 0.5f32.tan();
    let ndc = |p: u32| ((p as f32 + 0.5) / 8.0 - 1.0) * tan;
    let (across, up) = (ndc(x), -ndc(y));
    let length = (1.0 + across * across + up * up).sqrt();
    (up / length, 5.0 * length)
}

/// Looking level: the sky above the horizon is the horizon's colour turning to
/// the zenith's by the square root of the height of the direction, and below it
/// turning to the ground's.
fn sky(faults: &[SolidsFault]) -> Option<Vec<String>> {
    let light = Light {
        camera: Camera3::Level,
        sky: [[1000.0, 0.0, 0.0], [0.0, 2000.0, 0.0], [0.0, 0.0, 3000.0]],
        ..Light::default()
    };
    let (_, float) = draw(light, Material::new([1.0; 3]), faults)?;
    let mut wrong = Vec::new();
    for y in [0, 4, 7, 8, 12, 15] {
        let (rise, _) = ray(8, y);
        let t = rise.abs().sqrt();
        let model = match rise > 0.0 {
            true => [1000.0 * t, 2000.0 * (1.0 - t), 0.0],
            false => [0.0, 2000.0 * (1.0 - t), 3000.0 * t],
        };
        let read = at(&float, 8, y);
        if (0..3).any(|c| (read[c] - model[c]).abs() > 2.0 + model[c] * 0.005) {
            wrong.push(format!("row {y}: {read:?} against {model:?}"));
        }
    }
    Some(wrong)
}

#[test]
fn the_sky_turns_from_the_horizon_by_height() {
    let wrong = sky(&[]).unwrap_or_default();
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_linear_sky_is_refused() {
    let wrong = sky(&[SolidsFault::SkyLinear]);
    eprintln!("seeded: {wrong:?}");
    assert!(wrong.is_none_or(|wrong| !wrong.is_empty()));
}

/// A black wall five metres ahead, through fog of density 0.1 a metre, reads the
/// horizon times 1 - exp(-optical depth): by distance, the density times the
/// ray's length; with a falloff, the density at the camera's height (two metres
/// above the fog's base) times the length times the mean of exp(-falloff * rise)
/// along the ray.
fn fogged(falloff: f32, faults: &[SolidsFault]) -> Option<(f32, f32)> {
    let light = Light {
        camera: Camera3::Level,
        wall: true,
        height: 2.0,
        sky: [[0.0; 3], [0.0, 1000.0, 0.0], [0.0; 3]],
        fog: [0.1, falloff, 0.0],
        ..Light::default()
    };
    let (_, float) = draw(light, Material::new([0.0; 3]), faults)?;
    let read = at(&float, 8, 8)[1];
    let (rise, length) = ray(8, 8);
    let k = falloff * rise * length;
    let spread = if k == 0.0 {
        1.0
    } else {
        (1.0 - (-k).exp()) / k
    };
    let optical = 0.1 * (-falloff * 2.0f32).exp() * length * spread;
    Some((read, 1000.0 * (1.0 - (-optical).exp())))
}

#[test]
fn fog_thickens_with_distance_and_thins_with_height() {
    for falloff in [0.0, 0.5] {
        let Some((read, model)) = fogged(falloff, &[]) else {
            return;
        };
        eprintln!("falloff {falloff}: the wall reads {read} against {model}");
        assert!(
            (read - model).abs() <= model * 0.005,
            "falloff {falloff}: {read} against {model}"
        );
    }
}

/// Looking straight down through an orthographic lens from five metres above a
/// black plane, through fog of density 0.1 a metre at the plane's height: each
/// ray starts on the camera's plane and travels five metres. By distance it
/// reads 1,000 (1 - exp(-0.5)) = 393.47; falling by 0.5 a metre, the optical
/// depth is the integral of 0.1 exp(-0.5 y) over 0..5, 0.2 (1 - exp(-2.5)), and
/// it reads 167.72.
fn fogged_from_above(falloff: f32, faults: &[SolidsFault]) -> Option<(f32, f32)> {
    let light = Light {
        sky: [[0.0; 3], [0.0, 1000.0, 0.0], [0.0; 3]],
        fog: [0.1, falloff, 0.0],
        ..Light::default()
    };
    let (_, float) = draw(light, Material::new([0.0; 3]), faults)?;
    let model = [393.47, 167.72][(falloff > 0.0) as usize];
    Some((at(&float, 8, 8)[1], model))
}

#[test]
fn fog_holds_in_an_orthographic_view() {
    for falloff in [0.0, 0.5] {
        let Some((read, model)) = fogged_from_above(falloff, &[]) else {
            return;
        };
        eprintln!("orthographic, falloff {falloff}: the plane reads {read} against {model}");
        assert!(
            (read - model).abs() <= model * 0.005,
            "falloff {falloff}: {read} against {model}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_fog_skipped_in_an_orthographic_view_is_refused() {
    let Some((read, model)) = fogged_from_above(0.0, &[SolidsFault::FogPerspectiveOnly]) else {
        return;
    };
    eprintln!("seeded: the plane reads {read} against {model}");
    assert!((read - model).abs() > model * 0.005);
}

/// A sun that changes rewrites the lights' payload once, writes no record, and
/// wakes a view that had settled: a light's look changed, which the core reads.
fn relit(faults: &[SolidsFault]) -> Result<(), String> {
    let light = Light {
        lux: 1000.0,
        ..Light::default()
    };
    let material = Material::new([1.0; 3]);
    let (mut sim, mut view, mut renderer) = probe::prepare(light, material, faults);
    let target =
        exact_gpu_device::PresentTarget::SharedTexture(exact_gpu_device::Handle::new(0, 1));
    renderer.frame(&sim, &view, 1.0, target);
    if renderer.wants_frame(&sim, &view) {
        return Err("a still view did not settle".into());
    }
    let was = renderer.counters();
    sim.edit(|w| w.resource_mut::<Light>().lux = 2000.0);
    let settings = exact_game_core::Settings::default();
    renderer.advance(&mut sim, &mut [&mut view], 0, &settings);
    let now = renderer.counters();
    let wrote = (
        now.payloads_written - was.payloads_written,
        now.records_written - was.records_written,
    );
    if wrote != (1, 0) {
        return Err(format!("wrote {wrote:?} payloads and records"));
    }
    match renderer.wants_frame(&sim, &view) {
        true => Ok(()),
        false => Err("a changed sun woke no view".into()),
    }
}

#[test]
fn a_changed_sun_wakes_the_view() {
    relit(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_lights_left_unwritten_are_refused() {
    let refused = relit(&[SolidsFault::LightsUnwritten]).unwrap_err();
    eprintln!("seeded: {refused}");
    assert!(refused.contains("wrote (0, 0)"), "{refused}");
}
