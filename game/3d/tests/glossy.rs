//! The glossy pair the sky's light is weighed by (`lit_env` in `lit.wgsl`),
//! against the integral of the shader's own lobe (`integral::split`).
//!
//! The pair is this crate's fit: `fit_the_glossy_pair`, run with `--ignored
//! --nocapture`, integrates the lobe over a grid of roughness and view angle,
//! fits the two terms by least squares refined toward their largest error, and
//! prints the coefficients `lit.wgsl` and `integral::pair` hold. The checks: the
//! Rust pair is within a stated bound of the integral over a grid denser than
//! the fit's, from n·v at the shader's floor to one, and neither term is
//! negative nor their sum over one there; the shader's pair, read on this
//! machine's adapter, is the Rust pair, and a dielectric seen at grazing views
//! down to the floor under a sky lit at its zenith alone reads no negative
//! light.
#![cfg(not(target_arch = "wasm32"))]
use crate::integral;
use crate::stage;

use exact_game_3d::SolidsFault;
use integral::{pair, split, GLOSSY_B, GLOSSY_E};
use stage::*;
use std::sync::LazyLock;

/// The least n·v the shader evaluates the pair at (`lit_shade`'s floor).
const FLOOR: f64 = 0.0001;

/// The n·v of a grid of `views` steps from the floor to one: each step's
/// power of the floor, a fixed ratio apart, and its square from the floor, so
/// the steps are closest together toward grazing and stay within a few
/// hundredths near one.
fn views(views: u32) -> Vec<f64> {
    let mut nv: Vec<f64> = (0..=views)
        .flat_map(|j| {
            let s = j as f64 / views as f64;
            [FLOOR.powf(1.0 - s), FLOOR + (1.0 - FLOOR) * s * s]
        })
        .collect();
    nv.sort_by(f64::total_cmp);
    nv.dedup();
    nv
}

/// The fit's grid: roughness from 0.045 to one in `rough` steps, and n·v over
/// `views`. Each point is the roughness, n·v and the integral's two terms at
/// `samples` points.
fn grid(rough: u32, views: &[f64], samples: u32) -> Vec<[f64; 4]> {
    let mut points = Vec::new();
    for i in 0..=rough {
        let r = 0.045 + 0.955 * i as f64 / rough as f64;
        for &nv in views {
            let (a, b) = split(r, nv, samples);
            points.push([r, nv, a, b]);
        }
    }
    points
}

/// The terms of the pair's polynomials at a point: `r^i t^j`, row by row, with
/// `t = n·v / (n·v + r²)`; times `(1 - n·v)^5` for `B`'s.
fn basis(r: f64, nv: f64, fresnel: bool) -> [f64; 16] {
    let t = nv / (nv + r * r);
    let k5 = if fresnel { (1.0 - nv).powi(5) } else { 1.0 };
    let mut row = [0.0; 16];
    for (n, value) in row.iter_mut().enumerate() {
        *value = k5 * r.powi(n as i32 / 4) * t.powi(n as i32 % 4);
    }
    row
}

/// The weighted least-squares solution of `rows x = y`, by the normal equations
/// and elimination with partial pivoting.
fn least_squares(rows: &[[f64; 16]], y: &[f64], weights: &[f64]) -> [f64; 16] {
    let mut m = [[0.0f64; 17]; 16];
    for ((row, y), w) in rows.iter().zip(y).zip(weights) {
        for i in 0..16 {
            for j in 0..16 {
                m[i][j] += w * row[i] * row[j];
            }
            m[i][16] += w * row[i] * y;
        }
    }
    for c in 0..16 {
        let pivot = (c..16)
            .max_by(|a, b| m[*a][c].abs().total_cmp(&m[*b][c].abs()))
            .unwrap();
        m.swap(c, pivot);
        let top = m[c];
        for row in m.iter_mut().skip(c + 1) {
            let f = row[c] / top[c];
            for (value, top) in row.iter_mut().zip(&top).skip(c) {
                *value -= f * top;
            }
        }
    }
    let mut x = [0.0; 16];
    for c in (0..16).rev() {
        let rest: f64 = (c + 1..16).map(|k| m[c][k] * x[k]).sum();
        x[c] = (m[c][16] - rest) / m[c][c];
    }
    x
}

/// The coefficients fitting `y` at `rows`: least squares, then twenty rounds of
/// weights moved toward the points that miss most; the round that misses least.
fn fit_to(rows: &[[f64; 16]], y: &[f64]) -> [f64; 16] {
    let mut weights = vec![1.0; y.len()];
    let mut best = ([0.0; 16], f64::MAX);
    for _ in 0..20 {
        let x = least_squares(rows, y, &weights);
        let miss: Vec<f64> = rows
            .iter()
            .zip(y)
            .map(|(row, y)| (row.iter().zip(&x).map(|(a, b)| a * b).sum::<f64>() - y).abs())
            .collect();
        let worst = miss.iter().copied().fold(0.0, f64::max);
        if worst < best.1 {
            best = (x, worst);
        }
        let total: f64 = weights.iter().zip(&miss).map(|(w, m)| w * m).sum();
        for (w, m) in weights.iter_mut().zip(&miss) {
            *w = (*w * m / total * y.len() as f64).max(1e-12);
        }
    }
    best.0
}

/// The pair's coefficients: `B` fitted to the integral's, then the whole `E`
/// fitted to the integral's `A` plus the fitted `B`, so `A = E - B` misses by
/// `E`'s error alone.
fn fit() -> ([[f64; 4]; 4], [[f64; 4]; 4]) {
    let points = grid(24, &views(32), 1 << 12);
    let rows: Vec<_> = points.iter().map(|p| basis(p[0], p[1], true)).collect();
    let b = fit_to(&rows, &points.iter().map(|p| p[3]).collect::<Vec<_>>());
    let fitted_b = |row: &[f64; 16]| row.iter().zip(&b).map(|(a, b)| a * b).sum::<f64>();
    let whole: Vec<f64> = points
        .iter()
        .zip(&rows)
        .map(|(p, row)| p[2] + fitted_b(row))
        .collect();
    let rows: Vec<_> = points.iter().map(|p| basis(p[0], p[1], false)).collect();
    let e = fit_to(&rows, &whole);
    let square = |c: [f64; 16]| [0, 1, 2, 3].map(|i| [0, 1, 2, 3].map(|j| c[i * 4 + j]));
    (square(e), square(b))
}

#[test]
#[ignore]
fn fit_the_glossy_pair() {
    let (e, b) = fit();
    let rounded = |c: f64| (c * 1e5).round() / 1e5;
    for (name, c, held) in [("E", e, GLOSSY_E), ("B", b, GLOSSY_B)] {
        // A matrix's columns are the powers of t; the rows of a column, of r.
        let columns = (0..4).flat_map(|j| (0..4).map(move |i| format!("{:.5}", c[i][j])));
        println!(
            "const LIT_{name} = mat4x4f({});",
            columns.collect::<Vec<_>>().join(", ")
        );
        let rows = c.map(|row| format!("[{}]", row.map(|c| format!("{c:.5}")).join(", ")));
        println!(
            "pub const GLOSSY_{name}: [[f64; 4]; 4] = [{}];",
            rows.join(", ")
        );
        let same = (0..16).all(|n| rounded(c[n / 4][n % 4]) == held[n / 4][n % 4]);
        println!("the tree holds these: {same}");
    }
}

/// The bound each term is held to over the dense grid.
const FIT: f64 = 0.02;
/// How far the integral may move at a quarter of its samples.
const CONVERGED: f64 = 0.002;

/// What the law reads of a pair over the check's grid.
struct Reading {
    /// The largest error of either term from the integral, and its roughness
    /// and n·v.
    miss: (f64, f64, f64),
    /// The least term.
    least: f64,
    /// The most a white metal reflects, `A + B`: at most one, so `F0·A + B`
    /// is at most one for every F0 a material has, from zero to one.
    most: f64,
    /// The most a dielectric reflects, `0.04·A + B`: its diffuse light is the
    /// rest.
    dielectric: f64,
    /// How far the integral moves at a quarter of its points.
    drift: f64,
}

/// The check's grid of 41 roughnesses and n·v from the floor to one, denser
/// than the fit's: the integral at 2^17 points, and how far it moves at a
/// quarter of them. Made once for every check of the binary.
static CHECKED: LazyLock<(Vec<[f64; 4]>, f64)> = LazyLock::new(|| {
    let points = grid(40, &views(60), 1 << 17);
    let drift = points.iter().fold(0.0f64, |drift, &[r, nv, a, b]| {
        let (coarse_a, coarse_b) = split(r, nv, 1 << 15);
        drift.max((a - coarse_a).abs()).max((b - coarse_b).abs())
    });
    (points, drift)
});

/// The pair against the integral over the check's grid; and the pair's terms
/// at the floor and below it, where the shader takes the floor.
fn worst(pair: &dyn Fn(f64, f64) -> (f64, f64)) -> Reading {
    let (points, drift) = &*CHECKED;
    let mut read = Reading {
        miss: (0.0, 0.0, 0.0),
        least: f64::MAX,
        most: 0.0,
        dielectric: 0.0,
        drift: *drift,
    };
    let mut terms = |(a, b): (f64, f64)| {
        read.least = read.least.min(a).min(b);
        read.most = read.most.max(a + b);
        read.dielectric = read.dielectric.max(0.04 * a + b);
    };
    for &[r, nv, a, b] in points {
        let (fa, fb) = pair(r, nv);
        terms((fa, fb));
        terms(pair(r, FLOOR));
        terms(pair(r, 0.0));
        let miss = (fa - a).abs().max((fb - b).abs());
        if miss > read.miss.0 {
            read.miss = (miss, r, nv);
        }
    }
    let Reading {
        miss,
        least,
        most,
        dielectric,
        drift,
    } = read;
    eprintln!(
        "each term within {:.4} of the integral (worst at roughness {:.3}, n.v {:.4}); \
         the least term {least:.4}; A + B at most {most:.4}; 0.04 A + B at most \
         {dielectric:.4}; the integral moves {drift:.5} at a quarter of its points",
        miss.0, miss.1, miss.2
    );
    read
}

/// Whether a pair meets its law: each term within its bound of the integral,
/// neither negative, and no material reflecting more than it receives.
fn lawful(read: &Reading) -> bool {
    read.miss.0 <= FIT && read.least >= 0.0 && read.most <= 1.0 && read.drift <= CONVERGED
}

#[test]
fn the_glossy_pair_is_within_its_bound_of_the_lobe_s_integral() {
    let read = worst(&pair);
    assert!(lawful(&read) && read.dielectric <= 1.0);
}

/// The published pair this crate used before its own fit: its two terms as
/// they reach the shader.
fn published(rough: f64, nv: f64) -> (f64, f64) {
    let rough = rough.clamp(0.045, 1.0);
    let r = [
        1.0 - rough,
        0.0425 - 0.0275 * rough,
        1.04 - 0.572 * rough,
        -0.04 + 0.022 * rough,
    ];
    let a = (r[0] * r[0]).min(2f64.powf(-9.28 * nv)) * r[0] + r[1];
    (-1.04 * a + r[2], 1.04 * a + r[3])
}

#[test]
fn seeded_published_pair_is_refused() {
    assert!(worst(&published).miss.0 > FIT);
}

/// The pair's polynomials at a point: the whole and the added term.
fn polynomials(e: &[[f64; 4]; 4], b: &[[f64; 4]; 4], rough: f64, nv: f64) -> (f64, f64) {
    let nv = nv.max(FLOOR);
    let row = |fresnel| basis(rough, nv, fresnel);
    let sum = |row: [f64; 16], c: &[[f64; 4]; 4]| (0..16).map(|n| row[n] * c[n / 4][n % 4]).sum();
    (sum(row(false), e), sum(row(true), b))
}

/// The pair as it was fitted to n·v 0.02 alone, each term held at zero.
fn old_edge(rough: f64, nv: f64) -> (f64, f64) {
    const E: [[f64; 4]; 4] = [
        [1.46717, -3.38518, 5.48483, -2.53396],
        [-1.93106, 12.88923, -20.65887, 9.03558],
        [2.69265, -17.44724, 23.68640, -5.40193],
        [-1.28295, 5.78917, -5.97623, -2.75730],
    ];
    const B: [[f64; 4]; 4] = [
        [1.31251, -1.58067, 2.37555, -1.12609],
        [-4.31749, 9.95377, -13.27417, 8.07251],
        [5.13868, -16.00008, 13.89978, -1.85354],
        [-2.09535, 7.59229, -2.92677, -1.19942],
    ];
    let (e, b) = polynomials(&E, &B, rough, nv);
    ((e - b.max(0.0)).max(0.0), b.max(0.0))
}

/// The fitted pair with each term held at zero alone.
fn apart(rough: f64, nv: f64) -> (f64, f64) {
    let (e, b) = polynomials(&GLOSSY_E, &GLOSSY_B, rough, nv);
    ((e - b.max(0.0)).max(0.0), b.max(0.0))
}

#[test]
fn seeded_pair_fitted_to_the_old_edge_is_refused() {
    let read = worst(&old_edge);
    assert!(!lawful(&read) && read.dielectric > 1.0);
}

#[test]
fn seeded_pair_clamped_term_by_term_is_refused() {
    assert!(!lawful(&worst(&apart)));
}

/// The pair as the shader uses it: a metal of white and of black base under a
/// sky of 1,000 everywhere returns 1,000 (A + B) and 1,000 B.
fn fitted(rough: [f32; 4], nv: f64, faults: &[SolidsFault]) -> Option<[(f64, f64); 4]> {
    let long = (2.0 / nv).max(12.0) as f32;
    let read = |grey: f32| {
        let stage = Stage {
            sky: 1000.0,
            own: rough.map(|r| [grey, 1.0, r]),
            ..Stage::default()
        };
        planes(stage, nv.acos() as f32, long, faults)
    };
    let (white, black) = (read(1.0)?, read(0.0)?);
    Some([0, 1, 2, 3].map(|n| {
        let b = black[n] as f64 / 1000.0;
        (white[n] as f64 / 1000.0 - b, b)
    }))
}

/// At eight roughnesses and six views to n·v 0.05: the largest difference of
/// the shader's terms from the Rust pair's, and from the integral's.
fn table(faults: &[SolidsFault]) -> Option<(f64, f64)> {
    let (mut from_pair, mut from_integral) = (0.0f64, 0.0f64);
    eprintln!("rough  n.v   shader A, B    pair A, B      lobe A, B");
    for rough in [[0.045, 0.25, 0.5, 0.75], [0.1, 0.35, 0.6, 1.0]] {
        for nv in [1.0, 0.75, 0.5, 0.25, 0.1, 0.05] {
            let read = fitted(rough, nv, faults)?;
            for (r, (a, b)) in rough.iter().zip(read) {
                let r = *r as f64;
                let ((pa, pb), (la, lb)) = (pair(r, nv), split(r, nv, 1 << 14));
                eprintln!(
                    "{r:5.3}  {nv:4.2}  {a:.3}, {b:.3}   {pa:.3}, {pb:.3}   {la:.3}, {lb:.3}"
                );
                from_pair = from_pair.max((a - pa).abs()).max((b - pb).abs());
                from_integral = from_integral.max((a - la).abs()).max((b - lb).abs());
            }
        }
    }
    eprintln!(
        "the shader's pair is within {from_pair} of the Rust one, {from_integral} of the integral"
    );
    Some((from_pair, from_integral))
}

/// Half precision holds 1,000 to a half: the terms to 0.0005 each, and a part
/// in 2,048 of the rest is the device's arithmetic.
const AGREE: f64 = 0.002;

#[test]
fn the_shader_s_glossy_pair_is_the_rust_one() {
    let Some((from_pair, from_integral)) = table(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(
        from_pair <= AGREE && from_integral <= FIT + AGREE,
        "{from_pair} {from_integral}"
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_glossy_without_the_pair_is_refused() {
    if let Some((from_pair, _)) = table(&[SolidsFault::GlossyUnfitted]) {
        assert!(from_pair > AGREE, "{from_pair}");
    }
}

/// The roughnesses of the grazed planes.
const GRAZED: [f32; 4] = [0.045, 0.1, 0.3, 1.0];

/// Four white dielectric planes of the `GRAZED` roughnesses side by side, each
/// turned until n·v is `nv`, seen from straight above under a sky of 1,000 at
/// its zenith over a black horizon and ground, with no other light. The least
/// channel anywhere in the float scene, and the largest difference of a
/// plane's diffuse weight, its middle over the light its normal receives, from
/// the Rust pair's `1 - (0.04 A + B)`.
fn grazing(nv: f64, faults: &[SolidsFault]) -> Option<(f32, f64)> {
    let mut stage = Stage {
        sky: 1000.0,
        zenith_alone: true,
        own: GRAZED.map(|r| [1.0, 0.0, r]),
        metres: 0.16,
        height: 10.0,
        ..Stage::default()
    };
    for (n, item) in stage.items.iter_mut().enumerate() {
        *item = Item::new(PANE, OWN + n as u32, [-0.06 + 0.04 * n as f32, 0.0, 0.0]);
        (item.turn, item.scale) = (nv.acos() as f32, [0.02, 1.0, 5000.0]);
    }
    stage.count = 4;
    let scene = scenes(stage, faults, &[], 0, &[1.0])?.remove(0);
    let least = scene
        .iter()
        .flatten()
        .fold(f32::MAX, |least, c| least.min(*c));
    // The hemisphere's light at the normal: half of the zenith's, and a part
    // of it more for each part of n·v the normal leans up.
    let received = 250.0 * (1.0 + nv);
    let side = SIDE as usize;
    let mut worst = 0.0f64;
    for (n, rough) in GRAZED.iter().enumerate() {
        let read = scene[side / 2 * side + 8 + 16 * n][0] as f64 / received;
        let (a, b) = pair(*rough as f64, nv);
        eprintln!(
            "n.v {nv}, roughness {rough}: diffuse weight {read:.4}, the Rust pair's {:.4}",
            1.0 - (0.04 * a + b)
        );
        worst = worst.max((read - (1.0 - (0.04 * a + b))).abs());
    }
    eprintln!("n.v {nv}: the least channel in the scene {least}");
    Some((least, worst))
}

/// From below the floor, where the shader takes the floor, to n·v 0.003: the
/// least channel and the largest weight difference.
fn grazed(faults: &[SolidsFault]) -> Option<(f32, f64)> {
    let mut read = (f32::MAX, 0.0f64);
    for nv in [0.00005, 0.0001, 0.0003, 0.001, 0.003] {
        let (least, worst) = grazing(nv, faults)?;
        read = (read.0.min(least), read.1.max(worst));
    }
    Some(read)
}

#[test]
fn the_ambient_light_at_a_grazing_view_is_never_negative_and_is_the_rust_pair_s() {
    let Some((least, worst)) = grazed(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(least >= 0.0 && worst <= AGREE, "{least} {worst}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_pair_fitted_to_the_old_edge_is_refused_in_the_shader() {
    if let Some((least, worst)) = grazed(&[SolidsFault::PairToOldEdge]) {
        assert!(least < 0.0 && worst > AGREE, "{least} {worst}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_pair_clamped_term_by_term_is_refused_in_the_shader() {
    if let Some((from_pair, _)) = table(&[SolidsFault::PairClampedApart]) {
        assert!(from_pair > AGREE, "{from_pair}");
    }
}
