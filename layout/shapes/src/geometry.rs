#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use exact_layout_unit::{LayoutRect, LayoutSize, LayoutUnit};

pub(crate) type Span = (f64, f64);

#[derive(Clone, Copy)]
pub(crate) struct Band {
    pub top: f64,
    pub bottom: f64,
}

impl Band {
    pub fn distance(self, y: f64) -> f64 {
        (self.top - y).max(y - self.bottom).max(0.)
    }

    fn intersects(self, low: f64, high: f64) -> bool {
        self.top < high && self.bottom > low
    }
}

pub(crate) fn raw(v: LayoutUnit) -> f64 {
    f64::from(v.raw())
}

pub(crate) fn chord(radius: f64, distance: f64) -> f64 {
    exact_layout_unit::f64_sqrt(((radius - distance) * (radius + distance)).max(0.))
}

/// The projected half-width rounded outward on the raw-unit lattice.
pub(crate) fn integer_ellipse_chord(rx: u128, ry: u128, distance: u128) -> f64 {
    let square = ry * ry;
    let numerator = rx * rx * (square - distance * distance);
    let floor = (numerator / square).isqrt();
    (floor + u128::from(floor * floor * square < numerator)) as f64
}

pub(crate) fn rectangle(
    (left, right): Span,
    (top, bottom): Span,
    band: Band,
    margin: f64,
) -> Option<Span> {
    if !band.intersects(top - margin, bottom + margin) || left >= right || top >= bottom {
        return None;
    }
    let distance = (band.top - bottom).max(top - band.bottom).max(0.);
    let spread = chord(margin, distance);
    Some((left - spread, right + spread))
}

pub(crate) fn ellipse_chord(rx: f64, ry: f64, distance: f64, margin: f64) -> Option<f64> {
    if rx <= 0. || ry <= 0. || distance >= ry + margin {
        return None;
    }
    if distance == 0. {
        return Some(rx + margin);
    }
    if margin == 0. {
        return Some(integer_ellipse_chord(
            rx as u128,
            ry as u128,
            distance as u128,
        ));
    }
    let band = Band {
        top: distance,
        bottom: distance,
    };
    arc_chord(rx, ry, band, margin)
}

// The outward offset is the union of margin disks about the arc. The
// projected reach is concave in y, including where the closest band edge changes.
fn arc_chord(rx: f64, ry: f64, band: Band, margin: f64) -> Option<f64> {
    let mut low = (band.top - margin).max(0.);
    let mut high = (band.bottom + margin).min(ry);
    if low > high {
        return None;
    }
    let evaluate = |y| rx * (chord(ry, y) / ry) + chord(margin, band.distance(y));
    let mut best = evaluate(low).max(evaluate(high));
    if margin == 0. {
        return Some(best);
    }
    for _ in 0..64 {
        let delta = (high - low) / 3.;
        let left = low + delta;
        let right = high - delta;
        let a = evaluate(left);
        let b = evaluate(right);
        best = best.max(a).max(b);
        if left >= right || left == low || right == high {
            break;
        }
        if a < b {
            low = left;
        } else {
            high = right;
        }
    }
    Some(best)
}

pub(crate) fn normalized_radii(rect: LayoutRect, radii: [LayoutSize; 4]) -> [[f64; 2]; 4] {
    let mut radii = radii.map(|r| [raw(r.width).max(0.), raw(r.height).max(0.)]);
    for r in &mut radii {
        if r[0] == 0. || r[1] == 0. {
            *r = [0.; 2];
        }
    }
    let mut scale: f64 = 1.;
    for (a, b, axis, available) in [
        (0, 1, 0, raw(rect.width)),
        (3, 2, 0, raw(rect.width)),
        (0, 3, 1, raw(rect.height)),
        (1, 2, 1, raw(rect.height)),
    ] {
        let total = radii[a][axis] + radii[b][axis];
        if total > 0. {
            scale = scale.min(available / total);
        }
    }
    for r in &mut radii {
        r[0] *= scale;
        r[1] *= scale;
    }
    radii
}

pub(crate) fn inset(
    rect: LayoutRect,
    radii: [LayoutSize; 4],
    band: Band,
    margin: f64,
) -> Option<Span> {
    let left = raw(rect.x);
    let right = left + raw(rect.width);
    let top = raw(rect.y);
    let bottom = top + raw(rect.height);
    if left >= right || top >= bottom || !band.intersects(top - margin, bottom + margin) {
        return None;
    }
    let [tl, tr, br, bl] = normalized_radii(rect, radii);
    let reach = |[top_x, top_y]: [f64; 2], [bottom_x, bottom_y]: [f64; 2]| {
        let middle_start = top + top_y;
        let middle_end = bottom - bottom_y;
        let mut extent = f64::NEG_INFINITY;
        if band.intersects(middle_start - margin, middle_end + margin) {
            extent = chord(
                margin,
                (band.top - middle_end)
                    .max(middle_start - band.bottom)
                    .max(0.),
            );
        }
        if top_y > 0. {
            let reflected = Band {
                top: middle_start - band.bottom,
                bottom: middle_start - band.top,
            };
            if let Some(x) = arc_chord(top_x, top_y, reflected, margin) {
                extent = extent.max(x - top_x);
            }
        }
        if bottom_y > 0. {
            let translated = Band {
                top: band.top - middle_end,
                bottom: band.bottom - middle_end,
            };
            if let Some(x) = arc_chord(bottom_x, bottom_y, translated, margin) {
                extent = extent.max(x - bottom_x);
            }
        }
        extent
    };
    Some((left - reach(tl, bl), right + reach(tr, br)))
}
