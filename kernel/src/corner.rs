//! CSS `corner-shape` (CSS Borders 4) and `-exact-continuous` (LLP 1077 D1,
//! spelled `-exact-` by LLP 1081 D2).
//!
//! Each corner is a superellipse parameter K, as CSS defines the keywords:
//! `round` 1, `squircle` 2, `bevel` 0, `scoop` -1, `square` ∞, `notch` -∞.
//! `-exact-continuous` is Apple's continuous corner curve, the one shape every
//! host draws for that name: iOS natively (`cornerCurve = .continuous`), the
//! others from [`outline`]. The outline is geometry every native host draws
//! the same way; the web draws CSS's keywords itself and approximates
//! Apple's curve with [`APPLE_ON_THE_WEB`].

use crate::svg::{Path, Seg};

pub use exact_style_api::css::corner::{
    link, Corner, CornerShape, APPLE_EXTENT, APPLE_ON_THE_WEB, KEYWORDS,
};

/// A box's outline with shaped corners, in the box's coordinates: the
/// rectangle `(x, y, w, h)` and each corner's used radii `(rx, ry)` (already
/// clamped as CSS clamps them), top-left first, clockwise from the top edge.
pub fn outline(rect: (f32, f32, f32, f32), radii: [(f32, f32); 4], shape: &CornerShape) -> Path {
    let (x, y, w, h) = rect;
    let mut path = Path(Vec::with_capacity(64));
    let limit = apple_radius_limit(w, h);
    // Each corner in a local frame from its corner point: `along` runs into
    // the edge that follows it clockwise, `down` into the edge before it.
    let corners = [
        ((x, y), (1.0, 0.0), (0.0, 1.0)),
        ((x + w, y), (0.0, 1.0), (-1.0, 0.0)),
        ((x + w, y + h), (-1.0, 0.0), (0.0, -1.0)),
        ((x, y + h), (0.0, -1.0), (1.0, 0.0)),
    ];
    for (i, ((cx, cy), along, down)) in corners.into_iter().enumerate() {
        let (mut rx, mut ry) = radii[i];
        if shape.0[i] == Corner::AppleContinuous {
            (rx, ry) = (rx.min(limit), ry.min(limit));
        }
        // The radius along the following edge, then along the one before:
        // a horizontal edge follows the top-left and bottom-right corners.
        let (ra, rd) = if i % 2 == 0 { (rx, ry) } else { (ry, rx) };
        let at = |a: f32, d: f32| (cx + along.0 * a + down.0 * d, cy + along.1 * a + down.1 * d);
        let mut points = Vec::new();
        corner_points(shape.0[i], ra, rd, &mut points);
        for (n, (a, d)) in points.into_iter().enumerate() {
            let (px, py) = at(a, d);
            path.0.push(if i == 0 && n == 0 {
                Seg::Move(px, py)
            } else {
                Seg::Line(px, py)
            });
        }
    }
    path.0.push(Seg::Close);
    path
}

/// The border's inner edge: the outline of the padding box, its radii the
/// outer radii less the border widths (CSS's rule for round corners, kept for
/// every shape), `widths` top, right, bottom, left.
pub fn inner_outline(
    rect: (f32, f32, f32, f32),
    radii: [(f32, f32); 4],
    widths: [f32; 4],
    shape: &CornerShape,
) -> Path {
    let (x, y, w, h) = rect;
    let [t, r, b, l] = widths;
    let inner = |(rx, ry): (f32, f32), side_x: f32, side_y: f32| {
        ((rx - side_x).max(0.0), (ry - side_y).max(0.0))
    };
    outline(
        (x + l, y + t, (w - l - r).max(0.0), (h - t - b).max(0.0)),
        [
            inner(radii[0], l, t),
            inner(radii[1], r, t),
            inner(radii[2], r, b),
            inner(radii[3], l, b),
        ],
        shape,
    )
}

/// One corner's points, `(a, d)`: `a` inward along the following edge, `d`
/// inward along the preceding one; from `(0, rd)` to `(ra, 0)`.
fn corner_points(corner: Corner, ra: f32, rd: f32, out: &mut Vec<(f32, f32)>) {
    if ra <= 0.0 || rd <= 0.0 {
        out.push((0.0, 0.0));
        return;
    }
    match corner {
        Corner::AppleContinuous => apple_points(ra, rd, out),
        Corner::Superellipse(k) if k == f32::INFINITY => {
            out.extend([(0.0, rd), (0.0, 0.0), (ra, 0.0)])
        }
        Corner::Superellipse(k) if k == f32::NEG_INFINITY => {
            out.extend([(0.0, rd), (ra, rd), (ra, 0.0)])
        }
        Corner::Superellipse(k) => {
            // X^p + Y^p = 1 about the corner box's inner point, p = 2^K, as
            // the point (ra - ra X, rd - rd Y). One half is sampled, small X
            // up to the diagonal, spaced so X^p is even when p < 1 (where
            // the curve meets the edges steeply); the other is its mirror.
            let p = 2f32.powf(k);
            let n = ((ra.max(rd) * 0.5).ceil() as usize).clamp(6, 48);
            let diagonal = 0.5f32.powf(1.0 / p);
            let q = if p < 1.0 { 1.0 / p } else { 1.0 };
            let half: Vec<(f32, f32)> = (0..=n)
                .map(|i| {
                    let x = diagonal * (i as f32 / n as f32).powf(q);
                    let y = (1.0 - x.powf(p)).max(0.0).powf(1.0 / p);
                    (x, y)
                })
                .collect();
            // From the edge before (X = 1) to the diagonal: the mirror.
            for &(x, y) in half.iter() {
                out.push((ra - ra * y, rd - rd * x));
            }
            // From the diagonal to the edge after (X = 0).
            for &(x, y) in half.iter().rev().skip(1) {
                out.push((ra - ra * x, rd - rd * y));
            }
        }
    }
}

/// Apple's continuous corner, three cubics, flattened. The curve reaches
/// [`APPLE_EXTENT`] radii along each side; a box too small for that takes a
/// smaller radius, whereas UIKit bends the curve toward a circular arc.
fn apple_points(ra: f32, rd: f32, out: &mut Vec<(f32, f32)>) {
    // Control points in radii, `(a, d)`, from the edge before to the edge
    // after: the elements of UIKit's `UIBezierPath(roundedRect:cornerRadius:)`
    // (iOS 27.1) for a radius within [`apple_radius_limit`], which SwiftUI's
    // continuous `RoundedRectangle` shares.
    const C: [[(f32, f32); 4]; 3] = [
        [
            (0.0, APPLE_EXTENT),
            (0.0, 1.088_493),
            (0.0, 0.868_407),
            (0.074_911, 0.631_494),
        ],
        [
            (0.074_911, 0.631_494),
            (0.169_060, 0.372_824),
            (0.372_824, 0.169_060),
            (0.631_494, 0.074_911),
        ],
        [
            (0.631_494, 0.074_911),
            (0.868_407, 0.0),
            (1.088_493, 0.0),
            (APPLE_EXTENT, 0.0),
        ],
    ];
    let steps = ((ra.max(rd) * 0.4).ceil() as usize).clamp(4, 24);
    out.push((0.0, rd * APPLE_EXTENT));
    for [p0, p1, p2, p3] in C {
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            let a = b0 * p0.0 + b1 * p1.0 + b2 * p2.0 + b3 * p3.0;
            let d = b0 * p0.1 + b1 * p1.1 + b2 * p2.1 + b3 * p3.1;
            out.push((a * ra, d * rd));
        }
    }
}

/// The largest radius `-exact-continuous` draws in a box of this size:
/// Apple's curve needs [`APPLE_EXTENT`] radii on each side.
pub fn apple_radius_limit(width: f32, height: f32) -> f32 {
    width.min(height) / 2.0 / APPLE_EXTENT
}

#[cfg(test)]
mod tests;
