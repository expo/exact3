use crate::geometry::{chord, raw, Band, Span};
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use exact_layout_unit::LayoutPoint;

#[derive(Clone, Copy)]
struct Edge {
    low: [f64; 2],
    high: [f64; 2],
    winding: i32,
}

impl Edge {
    fn new(a: LayoutPoint, b: LayoutPoint) -> Option<Self> {
        let p = [raw(a.x), raw(a.y)];
        let q = [raw(b.x), raw(b.y)];
        if p[1] == q[1] {
            return None;
        }
        let (low, high, winding) = if p[1] < q[1] { (p, q, 1) } else { (q, p, -1) };
        Some(Self { low, high, winding })
    }

    fn dx(self) -> f64 {
        self.high[0] - self.low[0]
    }

    fn dy(self) -> f64 {
        self.high[1] - self.low[1]
    }

    fn x(self, y: f64) -> f64 {
        self.low[0] + self.dx() * ((y - self.low[1]) / self.dy())
    }

    fn crossing(self, other: Self) -> Option<f64> {
        // Endpoints are raw integers. The cross products fit in i128.
        let dx = self.dx() as i128;
        let dy = self.dy() as i128;
        let ex = other.dx() as i128;
        let ey = other.dy() as i128;
        let denominator = dx * ey - dy * ex;
        if denominator == 0 {
            return None;
        }
        let relative_x = (other.low[0] - self.low[0]) as i128;
        let relative_y = (other.low[1] - self.low[1]) as i128;
        let t = (relative_x * ey - relative_y * ex) as f64 / denominator as f64;
        let y = self.low[1] + self.dy() * t;
        (y > self.low[1].max(other.low[1]) && y < self.high[1].min(other.high[1])).then_some(y)
    }

    fn reach(self, slab: Span, band: Band, margin: f64, direction: f64) -> f64 {
        let (low, high) = slab;
        let evaluate = |y| direction * self.x(y) + chord(margin, band.distance(y));
        let slope = direction * self.dx() / self.dy();
        // Each extremum is at a slab endpoint, a band edge, or a
        // tangent to a margin disk on one side of the band.
        let tangent = margin * (slope / exact_layout_unit::f64_hypot(slope, 1.));
        let candidates = [
            low,
            high,
            band.top.clamp(low, high),
            band.bottom.clamp(low, high),
            (band.top + tangent.min(0.)).clamp(low, high),
            (band.bottom + tangent.max(0.)).clamp(low, high),
        ];
        candidates
            .into_iter()
            .map(evaluate)
            .fold(f64::NEG_INFINITY, f64::max)
    }
}

pub(crate) fn project(
    points: &[LayoutPoint],
    even_odd: bool,
    band: Band,
    margin: f64,
    mut emit: impl FnMut(Span),
) {
    if points.len() < 3 {
        return;
    }
    let lower = band.top - margin;
    let upper = band.bottom + margin;
    let edges: Vec<_> = points
        .iter()
        .copied()
        .zip(points.iter().copied().cycle().skip(1))
        .filter_map(|(a, b)| Edge::new(a, b))
        .filter(|edge| edge.low[1] < upper && edge.high[1] > lower)
        .collect();
    let mut breaks = vec![lower, upper];
    for (i, edge) in edges.iter().enumerate() {
        for y in [edge.low[1], edge.high[1]] {
            if lower < y && y < upper {
                breaks.push(y);
            }
        }
        for other in &edges[..i] {
            if let Some(y) = edge.crossing(*other) {
                if lower < y && y < upper {
                    breaks.push(y);
                }
            }
        }
    }
    breaks.sort_unstable_by(f64::total_cmp);
    breaks.dedup();
    let mut crossings = Vec::new();
    for slab in breaks.windows(2) {
        let (low, high) = (slab[0], slab[1]);
        let mid = low + (high - low) / 2.;
        crossings.clear();
        crossings.extend(
            edges
                .iter()
                .copied()
                .filter(|edge| edge.low[1] <= mid && mid < edge.high[1])
                .map(|edge| (edge.x(mid), edge)),
        );
        crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut winding: i32 = 0;
        let mut left = None;
        let mut iter = crossings.iter().peekable();
        while let Some(&(x, edge)) = iter.next() {
            let mut delta = edge.winding;
            while iter.peek().is_some_and(|next| next.0 == x) {
                delta += iter.next().unwrap().1.winding;
            }
            let outside = |w: i32| {
                if even_odd {
                    w.rem_euclid(2) == 0
                } else {
                    w == 0
                }
            };
            let before = outside(winding);
            winding += delta;
            match (before, outside(winding)) {
                (true, false) => left = Some(edge),
                (false, true) => {
                    if let Some(left) = left.take() {
                        let start = -left.reach((low, high), band, margin, -1.);
                        let end = edge.reach((low, high), band, margin, 1.);
                        emit((start, end));
                    }
                }
                _ => {}
            }
        }
    }
}
