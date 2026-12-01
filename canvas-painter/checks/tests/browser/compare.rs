//! What a rasteriser may legitimately differ on, and nothing more.
//!
//! A pixel whose browser coverage is 0 or 255 and that touches no partial
//! pixel is decided exactly by the geometry, so it must match exactly. A
//! partial pixel or its direct neighbour depends on how each rasteriser
//! integrates area: the browser samples coverage on four sub-scanlines, so
//! it may be off by half a sub-scanline's area (32 steps) plus the rounding
//! of its horizontal extents to a sixteenth of a pixel (16 steps). The
//! painter's own coverage is within 16 steps of the exact area (LLP 1187 D5),
//! and on average much closer, so the browser's error dominates the band.
//!
//! Each draw's isolated opaque coverage, with its clip, is held to the same
//! rule. Rasterisation error shrinks with resolution and a wrong geometry does
//! not, so each draw's shape alone is also compared with the browser's drawn
//! at four times the scale and averaged down, whose error is a quarter as
//! large: within the painter's curve tolerance, 16 steps, per pixel, and by
//! signed area, the mean displacement over the browser's edge length (the sum
//! of its coverage gradient) is at most one sixteenth of a pixel, over the
//! whole draw and over each tile of it. Being opaque, translucency cannot
//! hide a geometry error.
use std::fmt;

/// A partial pixel or its neighbour: the browser's sub-scanline error.
pub const EDGE_DELTA: u8 = 48;
/// Half a sub-scanline's area: the most a sliver the browser's four
/// sub-scanlines miss or fill can cover. Names a note, never a match.
pub const SLIVER: u8 = 32;
/// The same against the finer browser coverage: the painter's curve tolerance.
const GEOMETRY_DELTA: u8 = 16;
/// Mean edge displacement, in coverage steps (sixteenths of a pixel).
const MEAN_DISPLACEMENT: f64 = 16.;
/// Side of the tiles over which the mean is also bounded.
const TILE: usize = 16;
/// Differences larger than rounding are counted, for the ledger's reader.
const ROUNDING: u8 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Band {
    /// Pixels over the band's rounding allowance, and the largest delta.
    pub over: usize,
    pub max: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixel {
    pub xy: [usize; 2],
    pub actual: [u8; 4],
    pub expected: [u8; 4],
    pub allowance: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comparison {
    pub first_pixel: Option<Pixel>,
    pub interior: Band,
    pub edge: Band,
    /// Signed coverage difference and its allowance, for isolated draws.
    pub area: Option<[i64; 2]>,
    pub worst: [usize; 3],
    pub digest: u64,
    pub matched: bool,
}

/// Pixel classes: 0 decided by the geometry, 1 partial or next to partial.
pub fn classes(partial: &[u8], size: usize) -> Vec<u8> {
    (0..partial.len())
        .map(|i| {
            let (x, y) = (i % size, i / size);
            let near = [
                Some(i),
                (x > 0).then(|| i - 1),
                (x + 1 < size).then(|| i + 1),
                (y > 0).then(|| i - size),
                (y + 1 < size).then(|| i + size),
            ];
            u8::from(near.into_iter().flatten().any(|q| partial[q] != 0))
        })
        .collect()
}

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash = (*hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
}

/// Compare premultiplied pixels, `actual` and `expected`, both RGBA order.
pub fn compare_premultiplied(
    actual: &[[u8; 4]],
    expected: &[[u8; 4]],
    class: &[u8],
    size: usize,
) -> Comparison {
    compare_pixels(actual, expected, class, size, EDGE_DELTA)
}

fn compare_pixels(
    actual: &[[u8; 4]],
    expected: &[[u8; 4]],
    class: &[u8],
    size: usize,
    edge_delta: u8,
) -> Comparison {
    assert_eq!(size * size, class.len());
    assert_eq!(actual.len(), class.len());
    assert_eq!(expected.len(), class.len());
    let mut out = Comparison {
        digest: 0xcbf2_9ce4_8422_2325,
        ..Comparison::default()
    };
    for (i, ((a, e), &c)) in actual.iter().zip(expected).zip(class).enumerate() {
        let delta = a.iter().zip(e).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        if delta == 0 {
            continue;
        }
        fnv(&mut out.digest, &(i as u32).to_le_bytes());
        fnv(&mut out.digest, &[c]);
        for (a, e) in a.iter().zip(e) {
            fnv(
                &mut out.digest,
                &(i16::from(*a) - i16::from(*e)).to_le_bytes(),
            );
        }
        let band = match c {
            0 => &mut out.interior,
            1 => &mut out.edge,
            _ => panic!("invalid pixel class"),
        };
        band.over += usize::from(delta > ROUNDING);
        band.max = band.max.max(delta);
        let allowance = if c == 0 { 0 } else { edge_delta };
        if delta > allowance && out.first_pixel.is_none() {
            out.first_pixel = Some(Pixel {
                xy: [i % size, i / size],
                actual: *a,
                expected: *e,
                allowance,
            });
        }
        if usize::from(delta) > out.worst[2] {
            out.worst = [i % size, i / size, delta.into()];
        }
    }
    out.matched = out.interior.max == 0 && out.edge.max <= edge_delta;
    out
}

/// The painter's BGRA readback against the browser's unpremultiplied RGBA.
pub fn compare(bgra: &[u8], rgba: &[u8], class: &[u8], size: usize) -> Comparison {
    let actual: Vec<_> = bgra
        .chunks_exact(4)
        .map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    let expected: Vec<_> = rgba
        .chunks_exact(4)
        .map(|p| {
            let a = u32::from(p[3]);
            let premul = |v: u8| ((u32::from(v) * a + 127) / 255) as u8;
            [premul(p[0]), premul(p[1]), premul(p[2]), p[3]]
        })
        .collect();
    compare_premultiplied(&actual, &expected, class, size)
}

/// The painter's coverage, from an opaque black draw, against the browser's
/// at the bitmap's scale.
pub fn compare_alpha(bgra: &[u8], alpha: &[u8], size: usize) -> Comparison {
    let (actual, expected, class) = coverage(bgra, alpha, size);
    compare_premultiplied(&actual, &expected, &class, size)
}

type Coverage = (Vec<[u8; 4]>, Vec<[u8; 4]>, Vec<u8>);

fn coverage(bgra: &[u8], alpha: &[u8], size: usize) -> Coverage {
    let partial: Vec<u8> = alpha.iter().map(|&a| u8::from(a > 0 && a < 255)).collect();
    let actual: Vec<_> = bgra.chunks_exact(4).map(|p| [0, 0, 0, p[3]]).collect();
    let expected: Vec<_> = alpha.iter().map(|&a| [0, 0, 0, a]).collect();
    (actual, expected, classes(&partial, size))
}

/// The painter's pixels' alpha against the browser's, every pixel exactly:
/// a put's, whose alpha no rasteriser makes.
pub fn compare_exact(bgra: &[u8], alpha: &[u8], size: usize) -> Comparison {
    let (actual, expected, class) = coverage(bgra, alpha, size);
    let mut out = compare_premultiplied(&actual, &expected, &vec![0; class.len()], size);
    out.matched = out.interior.max == 0;
    out
}

/// The painter's shape coverage against the browser's finer one, by pixel
/// and by signed area.
pub fn compare_fine(bgra: &[u8], alpha: &[u8], size: usize) -> Comparison {
    let (actual, expected, class) = coverage(bgra, alpha, size);
    let mut out = compare_pixels(&actual, &expected, &class, size, GEOMETRY_DELTA);
    let at = |x: usize, y: usize| f64::from(alpha[y * size + x]);
    let tiles = size.div_ceil(TILE);
    // Per tile and, last, for the whole draw: signed steps and edge length.
    let mut sums = vec![[0f64; 2]; tiles * tiles + 1];
    for y in 0..size {
        for x in 0..size {
            let (l, r) = (x.saturating_sub(1), (x + 1).min(size - 1));
            let (u, d) = (y.saturating_sub(1), (y + 1).min(size - 1));
            let gx = (at(r, y) - at(l, y)) / (r - l) as f64;
            let gy = (at(x, d) - at(x, u)) / (d - u) as f64;
            let i = y * size + x;
            let cell = [
                f64::from(actual[i][3]) - f64::from(expected[i][3]),
                gx.hypot(gy) / 255.,
            ];
            for t in [(y / TILE) * tiles + x / TILE, tiles * tiles] {
                sums[t][0] += cell[0];
                sums[t][1] += cell[1];
            }
        }
    }
    // The worst ratio of signed area to its allowance is reported.
    let worst = sums
        .iter()
        .map(|&[signed, length]| [signed, MEAN_DISPLACEMENT * length])
        .max_by(|a, b| (a[0].abs() - a[1]).total_cmp(&(b[0].abs() - b[1])))
        .expect("one sum");
    out.area = Some(worst.map(|v| v.round() as i64));
    out.matched &= worst[0].abs() <= worst[1];
    out
}

/// The most a blurred shadow's coverage may differ from the browser's: the
/// painter's blur is within 3% of the Gaussian edge (its unit test), 8 steps.
pub const SHADOW_DELTA: u8 = 8;

/// A shadowed draw alone, opaque black with an opaque black shadow, against
/// the browser's, where `shape` is the browser's coverage of the shape
/// alone. Pixels the shape decides must match exactly and its partial
/// pixels and their neighbours are in the edge band. Elsewhere the pixel is
/// the shadow's coverage: unblurred, its geometry is held to the same rule;
/// blurred, every pixel is within [`SHADOW_DELTA`].
pub fn compare_shadow(
    bgra: &[u8],
    alpha: &[u8],
    shape: &[u8],
    blurred: bool,
    size: usize,
) -> Comparison {
    let partial = |a: &[u8]| -> Vec<u8> { a.iter().map(|&a| u8::from(a > 0 && a < 255)).collect() };
    let near_shape = classes(&partial(shape), size);
    let near_shadow = classes(&partial(alpha), size);
    let (actual, expected, _) = coverage(bgra, alpha, size);
    let mut out = compare_premultiplied(&actual, &expected, &near_shape, size);
    let (mut exact, mut band, mut shadow) = (0u8, 0u8, 0u8);
    for i in 0..size * size {
        let delta = actual[i][3].abs_diff(expected[i][3]);
        if near_shape[i] == 1 || (!blurred && near_shadow[i] == 1) {
            band = band.max(delta);
        } else if blurred && shape[i] == 0 {
            shadow = shadow.max(delta);
        } else {
            exact = exact.max(delta);
        }
    }
    out.matched = exact == 0 && band <= EDGE_DELTA && shadow <= SHADOW_DELTA;
    out
}

impl Comparison {
    /// Only the interior fails, by one step, with edges in the band: a
    /// rounding or quantisation reading, still `differs`, which the ledger
    /// says.
    pub fn one_step(&self) -> bool {
        !self.matched
            && self.area.is_none()
            && self.interior.max == 1
            && self.edge.max <= EDGE_DELTA
    }
}

impl fmt::Display for Comparison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = if self.matched { "matched" } else { "differs" };
        let [x, y, delta] = self.worst;
        let band = |b: Band| format!("{}/{}", b.over, b.max);
        let area = self.area.map_or("-".into(), |[s, a]| format!("{s}/{a}"));
        write!(
            f,
            "{status}\t{}\t{}\t{area}\t{x},{y}/{delta}\t{:016x}",
            band(self.interior),
            band(self.edge),
            self.digest
        )
    }
}

#[test]
fn seeded_a_moved_error_with_the_same_statistics_changes_the_digest() {
    let size = 8;
    let mut partial = vec![0; size * size];
    partial[9..15].fill(1);
    let class = classes(&partial, size);
    let expected = vec![[100, 100, 100, 255]; size * size];
    let mut a = expected.clone();
    a[10] = [110, 100, 100, 255]; // the worst error
    a[12] = [105, 100, 100, 255];
    let mut b = a.clone();
    b[12] = expected[12];
    b[13] = [105, 100, 100, 255];
    let (ca, cb) = (
        compare_premultiplied(&a, &expected, &class, size),
        compare_premultiplied(&b, &expected, &class, size),
    );
    let readable = |c: &Comparison| (c.interior, c.edge, c.worst, c.matched);
    assert_eq!(readable(&ca), readable(&cb));
    assert_ne!(ca.digest, cb.digest);
}

#[test]
fn seeded_classes_admit_the_browser_error_beside_an_edge_and_nothing_inside() {
    let size = 8;
    let mut partial = vec![0; size * size];
    partial[3 * size + 3] = 1;
    let class = classes(&partial, size);
    let expected = vec![[0, 0, 0, 255]; size * size];
    let differ = |at: usize, by: u8| {
        let mut a = expected.clone();
        a[at] = [0, 0, 0, 255 - by];
        compare_premultiplied(&a, &expected, &class, size).matched
    };
    assert!(differ(3 * size + 3, 48));
    assert!(!differ(3 * size + 3, 49));
    assert!(differ(3 * size + 4, 48));
    assert!(!differ(3 * size + 5, 1));
}

#[test]
fn seeded_a_consistent_displacement_fails_the_area_rule() {
    let size = 8;
    let mut alpha = vec![0u8; size * size];
    let mut ours = vec![0u8; size * size * 4];
    for y in 0..size {
        alpha[y * size + 3] = 128;
        // Each edge pixel 15 steps fuller: within the band, over the mean.
        for (x, a) in [(3, 128 + 15), (2, 0)] {
            ours[(y * size + x) * 4 + 3] = a;
        }
    }
    assert!(!compare_fine(&ours, &alpha, size).matched);
    for y in 0..size {
        ours[(y * size + 3) * 4 + 3] = if y % 2 == 0 { 128 + 15 } else { 128 - 15 };
    }
    assert!(compare_fine(&ours, &alpha, size).matched);
}

#[test]
fn the_first_pixel_outside_the_band_keeps_both_values() {
    let class = [1, 0, 1, 1];
    let actual = [[0, 0, 0, 48], [0, 0, 0, 5], [0, 0, 0, 250], [0; 4]];
    let expected = [[0; 4], [0, 0, 0, 4], [0; 4], [0; 4]];
    let coarse = compare_premultiplied(&actual, &expected, &class, 2);
    assert_eq!(coarse.worst, [0, 1, 250]);
    let first = coarse.first_pixel.unwrap();
    assert_eq!(
        (
            first.xy,
            first.actual[3],
            first.expected[3],
            first.allowance
        ),
        ([1, 0], 5, 4, 0)
    );
    let fine = compare_pixels(&actual, &expected, &class, 2, GEOMETRY_DELTA);
    assert_eq!(fine.first_pixel.unwrap().xy, [0, 0]);
}
