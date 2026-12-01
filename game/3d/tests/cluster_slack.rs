//! What the exact lists can lose: the processor law of the light grid's depth slices.
//!
//! A fragment reads a cell that does not list a light only when its interpolated depth
//! is within the device's error `ε` of a depth end of the light's range (the device law
//! is `cluster_slices`), so the fragment is at least `R − ε` from the light. There the
//! window `max(1 − (s/R)^4, 0)^2 / max(s^2, 1e-4)` is of second order: as a fraction of
//! the light's peak (`1e4`, approached at the light), a fragment at `s ≥ R − ε` receives
//! at most `[1 − (1 − η)^4]^2 · min(1e-4 / (R − ε)^2, 1) < 16 η^2`, with `η = ε / R`. A
//! spot multiplies that by a smoothstep, at most one; nothing clamps a range, local
//! lights are unshadowed and `lit_local` is the only production read of a cell list.
//!
//! The window has no single definition: the shader's is `clusters.wgsl`'s text, and the
//! processor's ranking keeps its own. So this pins the lines the frame submits and
//! evaluates a mirror of them in f32, operation for operation, against the bound with
//! the evaluation's own rounding (`ROUNDING`).
//!
//! Not covered: where `ε ≥ R` the statement is empty. With `ε` the slice test's
//! tolerance, `2^-16 · (|eye|₁ + |light|₁ + R)`, a millimetre-range light with the
//! camera at `x = 1000` has `ε` over fifteen times its range.
mod grid_scene;
#[path = "grid_scene/slices.rs"]
mod slices;
use exact_game_core::math::{sqrt, Vec3};
use exact_gpu_device::Command;
use grid_scene::*;
use slices::*;
/// The local lights' window and its use, as the shader text holds them.
const SHADER: &str = "\
let delta = l.position.xyz - in.world;
let d2 = dot(delta, delta);
if (d2 == 0.0) { continue; }
let toward = delta * inverseSqrt(d2);
let ratio = d2 / (l.position.w * l.position.w);
let window = max(1.0 - ratio * ratio, 0.0);
var weight = window * window / max(d2, 0.0001);
if (l.direction.w >= 0.0) {
weight *= smoothstep(l.direction.w, l.cone.x, dot(l.direction.xyz, -toward));
}
c += lit_direct(n, v, toward, l.colour.rgb * l.colour.w * weight, base, metallic, alpha);
";
/// f32's unit roundoff.
const U: f64 = 1.0 / 16777216.0;
/// The f32 evaluation's error in the window, in units of `U`: `delta` (one rounding a
/// component), `d2` (three products and two sums), `r * r` and the division put
/// `ratio` within `8U` of its value relative, `ratio * ratio` within `17U`, and the
/// subtraction adds one more; `24U` covers those absolutely, with `ratio ≤ 1`.
const ROUNDING: f64 = 24.0;
/// The shader's window, as a fraction of peak, at `world` for a light at `p` of range
/// `r`, in the shader's order of operations.
fn shader(p: Vec3, r: f32, world: Vec3) -> f32 {
    let delta = p - world;
    let d2 = delta.x * delta.x + delta.y * delta.y + delta.z * delta.z;
    let ratio = d2 / (r * r);
    let window = (1.0 - ratio * ratio).max(0.0);
    window * window / d2.max(0.0001) * 0.0001
}
/// The bound in real arithmetic at `η = ε / R`, the evaluation's rounding added to the
/// window when `rounded`.
fn bound(eta: f64, range: f64, rounded: bool) -> f64 {
    let slack = if rounded { ROUNDING * U } else { 0.0 };
    let window = (1.0 - (1.0 - eta).powi(4)).max(0.0) + slack;
    let near = (range * (1.0 - eta)).powi(2) * (1.0 - slack);
    window * window * (1e-4 / near).min(1.0) * (1.0 + slack)
}
/// Fragments at `R − ε`, `R − ε/2` and `R` from the light, along the axes and two
/// diagonals: the largest fraction any receives, each held to the bound with rounding
/// at its own distance (placing it in f32 moves it by the rounding of its coordinates).
fn largest(window: fn(Vec3, f32, Vec3) -> f32, p: Vec3, r: f32, e: f32) -> Result<f64, String> {
    let d = 1.0 / sqrt(3.0);
    let ways = [
        Vec3::X,
        -Vec3::X,
        Vec3::Y,
        Vec3::Z,
        -Vec3::Z,
        Vec3::new(d, d, d),
        Vec3::new(-d, d, -d),
    ];
    let mut most = 0.0f64;
    for way in ways {
        for s in [r - e, r - e * 0.5, r] {
            let world = p + way * s;
            let gap = [p.x - world.x, p.y - world.y, p.z - world.z].map(|a| a as f64);
            let at = (gap[0] * gap[0] + gap[1] * gap[1] + gap[2] * gap[2]).sqrt();
            let lost = window(p, r, world) as f64;
            let most_here = bound(1.0 - at / r as f64, r as f64, true);
            if lost > most_here {
                return Err(format!(
                    "light at {p:?}, range {r}, fragment at {at}: lost {lost:e} \
                     against {most_here:e}"
                ));
            }
            most = most.max(lost);
        }
    }
    Ok(most)
}
/// One light: its loss at `ε` held to the bound with rounding and the closed form,
/// and the readings at `ε` and at `ulp`.
fn holds(
    window: fn(Vec3, f32, Vec3) -> f32,
    eye: Vec3,
    p: Vec3,
    r: f32,
    ulp: f32,
) -> Result<(f64, f64, f64), String> {
    let e = tolerance(eye, p, r);
    let eta = e as f64 / r as f64;
    if eta >= 1.0 {
        return Err(format!(
            "ε {e} is not under the range {r}: the law is empty"
        ));
    }
    let real = bound(eta, r as f64, false);
    if real >= 16.0 * eta * eta {
        return Err(format!("range {r}: {real:e} is not under 16η² at η {eta}"));
    }
    let lost = largest(window, p, r, e)?;
    Ok((
        lost,
        bound(eta, r as f64, true),
        bound(ulp as f64 / r as f64, r as f64, false),
    ))
}
/// The device fixtures' worst loss at `ε` must stay under a millionth of peak; each
/// family's worst bound with rounding at `ε` and in real arithmetic at one unit in the
/// last place of the wall's depth.
fn fixtures(window: fn(Vec3, f32, Vec3) -> f32) -> Result<Vec<(f64, f64)>, String> {
    let mut rows = Vec::new();
    for (ortho, near) in VIEWS {
        let (mut at_tolerance, mut at_ulp) = (0.0f64, 0.0f64);
        for k in 1..24 {
            for end in [End::Near, End::Far] {
                let (c, r, wall) = light(ortho, near, k, end);
                let p = Vec3::new(0.0, 0.0, -c);
                let ulp = wall.abs().next_up() - wall.abs();
                let (lost, rounded, one) = holds(window, Vec3::ZERO, p, r, ulp)?;
                if lost >= 1e-6 || rounded >= 1e-6 {
                    return Err(format!(
                        "ortho={ortho} near={near} boundary={k} {end:?}: \
                         {lost:e} or {rounded:e} is not under 1e-6"
                    ));
                }
                at_tolerance = at_tolerance.max(rounded);
                at_ulp = at_ulp.max(one);
            }
        }
        eprintln!("ortho={ortho} near={near}: at ε {at_tolerance:e}, at one ulp {at_ulp:e}");
        rows.push((at_tolerance, at_ulp));
    }
    Ok(rows)
}
/// The envelope: a light of range `R ≥ 0.05` whose eye and position have
/// `|eye|₁ + |light|₁ ≤ 640 R`. Its worst loss at `ε` is under a ten-thousandth of peak.
fn envelope(window: fn(Vec3, f32, Vec3) -> f32) -> Result<f64, String> {
    let mut most = 0.0f64;
    for r in [0.05f32, 0.07, 0.1, 0.3, 1.0, 3.0, 10.0, 100.0, 1000.0] {
        for part in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            // Half the size each, spread unevenly over the components.
            let m = 640.0 * r * part * 0.5;
            let eye = Vec3::new(-m * 0.5, m * 0.25, -m * 0.25);
            let p = Vec3::new(m * 0.25, -m * 0.5, m * 0.25);
            let (lost, rounded, _) = holds(window, eye, p, r, 0.0)?;
            if rounded >= 1e-4 {
                return Err(format!("range {r}, size {m}: {lost:e}, {rounded:e}"));
            }
            most = most.max(rounded);
        }
    }
    eprintln!("envelope: worst bound with rounding {most:e}");
    Ok(most)
}
/// The submitted shader text of a lit frame.
fn submitted() -> String {
    let (sim, v, mut r) = prepare(State::default(), [32, 18]);
    let f = draw(&sim, &v, &mut r, [32, 18], true);
    f.commands
        .iter()
        .find_map(|c| match c {
            Command::CreateShaderModule(_, source, _) => {
                let s = std::str::from_utf8(
                    &f.bytes[source.offset as usize..(source.offset + source.length) as usize],
                )
                .unwrap();
                s.contains("fn lit_local(").then(|| s.to_string())
            }
            _ => None,
        })
        .expect("a lit frame carries the local lights' shader")
}
#[test]
fn a_fragment_within_the_tolerance_of_a_range_end_loses_a_second_order_fraction() {
    assert!(
        submitted().contains(SHADER),
        "the shader's window is not the one this law evaluates"
    );
    fixtures(shader).unwrap();
    envelope(shader).unwrap();
}
#[test]
fn the_law_is_empty_where_the_tolerance_passes_the_range() {
    let eye = Vec3::new(1000.0, 0.0, 0.0);
    let p = Vec3::new(1000.0, 0.0, -1.0);
    assert!(holds(shader, eye, p, 0.001, 0.0).is_err());
}
/// A window short of zero at the range: a hundredth of its peak there.
fn short(p: Vec3, r: f32, world: Vec3) -> f32 {
    let delta = p - world;
    let d2 = delta.x * delta.x + delta.y * delta.y + delta.z * delta.z;
    let ratio = d2 / (r * r);
    let window = (1.0 - 0.99 * ratio * ratio).max(0.0);
    window * window / d2.max(0.0001) * 0.0001
}
#[test]
fn seeded_window_short_of_zero_at_the_range_is_refused() {
    let refusal = fixtures(short).unwrap_err();
    eprintln!("{refusal}");
    assert!(refusal.contains("lost"));
}
