//! Logical exclusion-band geometry (LLP 1186 E4, §5.5).
#![forbid(unsafe_code)]
#![cfg_attr(not(feature = "std"), no_std)]
extern crate alloc;
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
mod geometry;
mod polygon;

use exact_layout_unit::{LayoutPoint, LayoutRect, LayoutSize, LayoutUnit, SCALE};
use geometry::{ellipse_chord, inset, raw, rectangle, Band, Span};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShapeOutside {
    Inset {
        rect: LayoutRect,
        /// Top-left, top-right, bottom-right, bottom-left.
        radii: [LayoutSize; 4],
    },
    Circle {
        cx: LayoutUnit,
        cy: LayoutUnit,
        r: LayoutUnit,
    },
    Ellipse {
        cx: LayoutUnit,
        cy: LayoutUnit,
        rx: LayoutUnit,
        ry: LayoutUnit,
    },
    Polygon {
        points: Vec<LayoutPoint>,
        even_odd: bool,
    },
    AlphaMask {
        width: usize,
        height: usize,
        /// Samples strictly above this alpha value contribute to the shape.
        threshold: u8,
        /// Row-major alpha samples, with one CSS pixel per sample.
        data: Vec<u8>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WrapFlow {
    #[default]
    Both,
    Start,
    End,
    Clear,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedShape {
    pub shape: ShapeOutside,
    /// Logical inline and block origin in the container's exclusion space.
    pub origin: LayoutPoint,
    pub shape_margin: LayoutUnit,
    pub wrap_flow: WrapFlow,
}

impl PlacedShape {
    pub fn new(shape: ShapeOutside) -> Self {
        Self {
            shape,
            origin: LayoutPoint::default(),
            shape_margin: LayoutUnit::ZERO,
            wrap_flow: WrapFlow::Both,
        }
    }

    fn project(&self, band: Band, mut emit: impl FnMut(Span)) {
        let margin = raw(self.shape_margin).max(0.);
        let origin = raw(self.origin.y);
        let band = Band {
            top: band.top - origin,
            bottom: band.bottom - origin,
        };
        match &self.shape {
            ShapeOutside::Inset { rect, radii } => {
                if let Some(span) = inset(*rect, *radii, band, margin) {
                    emit(span);
                }
            }
            ShapeOutside::Circle { cx, cy, r } => {
                let r = raw(*r);
                let nearest = band.distance(raw(*cy));
                if r > 0. && nearest < r + margin {
                    let radius = (r + margin) as u128;
                    let chord = geometry::integer_ellipse_chord(radius, radius, nearest as u128);
                    emit((raw(*cx) - chord, raw(*cx) + chord));
                }
            }
            ShapeOutside::Ellipse { cx, cy, rx, ry } => {
                if let Some(chord) =
                    ellipse_chord(raw(*rx), raw(*ry), band.distance(raw(*cy)), margin)
                {
                    emit((raw(*cx) - chord, raw(*cx) + chord));
                }
            }
            ShapeOutside::Polygon { points, even_odd } => {
                polygon::project(points, *even_odd, band, margin, emit);
            }
            ShapeOutside::AlphaMask {
                width,
                height,
                threshold,
                data,
            } => {
                if *width == 0 {
                    return;
                }
                let pixel = f64::from(SCALE);
                let first = exact_layout_unit::f64_floor((band.top - margin) / pixel) as usize;
                let end = (exact_layout_unit::f64_ceil((band.bottom + margin) / pixel) as usize)
                    .min(*height)
                    .min(data.len().div_ceil(*width));
                for row in first..end {
                    let top = row as f64 * pixel;
                    let row = alpha_row(*width, data, row);
                    let mut x = 0;
                    while x < row.len() {
                        if row[x] <= *threshold {
                            x += 1;
                            continue;
                        }
                        let first = x;
                        while x < row.len() && row[x] > *threshold {
                            x += 1;
                        }
                        if let Some(span) = rectangle(
                            (first as f64 * pixel, x as f64 * pixel),
                            (top, top + pixel),
                            band,
                            margin,
                        ) {
                            emit(span);
                        }
                    }
                }
            }
        }
    }

    fn block_edges(&self, mut emit: impl FnMut(f64)) {
        let origin = raw(self.origin.y);
        let margin = raw(self.shape_margin).max(0.);
        let mut range = |top: f64, bottom: f64| {
            emit(origin + top - margin);
            emit(origin + bottom + margin);
        };
        match &self.shape {
            ShapeOutside::Inset { rect, radii }
                if rect.width > LayoutUnit::ZERO && rect.height > LayoutUnit::ZERO =>
            {
                let top = raw(rect.y);
                let bottom = top + raw(rect.height);
                range(top, bottom);
                let corners = geometry::normalized_radii(*rect, *radii);
                for corner in [
                    top + corners[0][1],
                    top + corners[1][1],
                    bottom - corners[2][1],
                    bottom - corners[3][1],
                ] {
                    emit(origin + corner);
                }
            }
            ShapeOutside::Circle { cy, r, .. } if *r > LayoutUnit::ZERO => {
                range(raw(*cy) - raw(*r), raw(*cy) + raw(*r));
            }
            ShapeOutside::Ellipse { cy, rx, ry, .. }
                if *rx > LayoutUnit::ZERO && *ry > LayoutUnit::ZERO =>
            {
                range(raw(*cy) - raw(*ry), raw(*cy) + raw(*ry));
            }
            ShapeOutside::Polygon { points, .. } if points.len() >= 3 => {
                for point in points {
                    range(raw(point.y), raw(point.y));
                }
            }
            ShapeOutside::AlphaMask {
                width,
                height,
                threshold,
                data,
            } if *width != 0 => {
                let pixel = f64::from(SCALE);
                for (row, pixels) in data.chunks(*width).take(*height).enumerate() {
                    if pixels.iter().any(|alpha| alpha > threshold) {
                        range(row as f64 * pixel, (row + 1) as f64 * pixel);
                    }
                }
            }
            _ => {}
        }
    }
}

fn alpha_row(width: usize, data: &[u8], row: usize) -> &[u8] {
    let start = row.saturating_mul(width).min(data.len());
    let end = start.saturating_add(width).min(data.len());
    &data[start..end]
}

/// Subtract the union of shape projections over the half-open block band.
/// Exclusion edges round outward to the 1/64 px lattice.
pub fn free_inline_segments(
    container_inline: LayoutUnit,
    band_top: LayoutUnit,
    band_bottom: LayoutUnit,
    shapes: &[PlacedShape],
) -> Vec<(LayoutUnit, LayoutUnit)> {
    if container_inline <= LayoutUnit::ZERO || band_bottom <= band_top {
        return Vec::new();
    }
    let width = raw(container_inline);
    let band = Band {
        top: raw(band_top),
        bottom: raw(band_bottom),
    };
    let mut excluded = Vec::new();
    for shape in shapes {
        let origin = raw(shape.origin.x);
        shape.project(band, |(left, right)| {
            let left = (left + origin).max(0.);
            let right = (right + origin).min(width);
            if left >= right {
                return;
            }
            let (left, right) = match shape.wrap_flow {
                WrapFlow::Both => (left, right),
                WrapFlow::Start => (left, width),
                WrapFlow::End => (0., right),
                WrapFlow::Clear => (0., width),
            };
            excluded.push((
                exact_layout_unit::f64_floor(left) as i32,
                exact_layout_unit::f64_ceil(right) as i32,
            ));
        });
    }
    excluded.sort_unstable();
    let mut free = Vec::new();
    let mut cursor = 0;
    let mut add = |left, right| {
        if left < right {
            free.push((LayoutUnit::from_raw(left), LayoutUnit::from_raw(right)));
        }
    };
    for (left, right) in excluded {
        add(cursor, left);
        cursor = cursor.max(right);
    }
    add(cursor, container_inline.raw());
    free
}

/// Return the next exclusion edge strictly after `y`, if one is representable.
pub fn next_band_y(y: LayoutUnit, shapes: &[PlacedShape]) -> Option<LayoutUnit> {
    let mut next = None;
    for shape in shapes {
        shape.block_edges(|edge| {
            let edge = LayoutUnit::from_raw(exact_layout_unit::f64_ceil(edge) as i32);
            if edge > y && next.is_none_or(|previous| edge < previous) {
                next = Some(edge);
            }
        });
    }
    next
}
