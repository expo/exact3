use exact_gpu_painter::*;

pub fn polygon(ps: &[[f32; 2]]) -> Path {
    let mut p = Path::new();
    p.move_to(ps[0][0], ps[0][1]);
    for &[x, y] in &ps[1..] {
        p.line_to(x, y);
    }
    p.close();
    p
}
pub fn star(size: f32) -> Path {
    let points: Vec<_> = (0..5)
        .map(|i| {
            let angle = (2 * i) as f32 * std::f32::consts::TAU / 5. - std::f32::consts::FRAC_PI_2;
            [
                size * (0.5 + 0.47 * angle.cos()),
                size * (0.5 + 0.47 * angle.sin()),
            ]
        })
        .collect();
    polygon(&points)
}
type P = [f64; 2];
#[derive(Clone, Copy)]
struct Line {
    a: P,
    b: P,
}
impl Line {
    fn y(self, x: f64) -> f64 {
        self.a[1] + (x - self.a[0]) * (self.b[1] - self.a[1]) / (self.b[0] - self.a[0])
    }
    fn covers(self, x: f64) -> bool {
        x >= self.a[0].min(self.b[0]) && x <= self.a[0].max(self.b[0])
    }
}
// Vertical decomposition of a single pixel, evaluated at the midpoint of each
// x interval where all boundary ordinates are linear and keep their ordering.
fn pixel(edges: &[Line], px: u32, py: u32, rule: FillRule) -> (u8, usize) {
    let (l, t) = (f64::from(px), f64::from(py));
    let (r, b) = (l + 1., t + 1.);
    let mut xs = vec![l, r];
    let mut crossings = 0;
    let mut relevant = vec![];
    for &e in edges {
        let lo = l.max(e.a[0].min(e.b[0]));
        let hi = r.min(e.a[0].max(e.b[0]));
        if lo >= hi {
            continue;
        }
        let (y0, y1) = (e.y(lo), e.y(hi));
        if y0.min(y1) >= b {
            continue;
        }
        relevant.push(e);
        xs.extend([lo, hi]);
        if y0.max(y1) > t {
            crossings += 1
        }
        for y in [t, b] {
            if y > y0.min(y1) && y < y0.max(y1) {
                xs.push(lo + (hi - lo) * (y - y0) / (y1 - y0))
            }
        }
    }
    for (i, e) in relevant.iter().enumerate() {
        for f in &relevant[..i] {
            let (v0, v1) = (e.y(l) - f.y(l), e.y(r) - f.y(r));
            if v0 * v1 < 0. {
                let x = l + v0 / (v0 - v1);
                if e.covers(x) && f.covers(x) {
                    xs.push(x)
                }
            }
        }
    }
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    let mut area = 0.;
    for pair in xs.windows(2) {
        let x = (pair[0] + pair[1]) * 0.5;
        let mut hits: Vec<_> = relevant
            .iter()
            .filter(|e| e.covers(x))
            .map(|e| (e.y(x).clamp(t, b), if e.a[0] < e.b[0] { 1 } else { -1 }))
            .collect();
        hits.sort_by(|e, f| e.0.total_cmp(&f.0));
        let mut winding: i32 = 0;
        let mut prev = t;
        let mut height = 0.;
        hits.push((b, 0));
        for (y, delta) in hits {
            if match rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => winding % 2 != 0,
            } {
                height += y - prev
            }
            winding += delta;
            prev = y
        }
        area += (pair[1] - pair[0]) * height
    }
    ((area * 255.).round() as u8, crossings)
}
pub fn check(
    path: &Path,
    t: Transform,
    rule: FillRule,
    mask: &SparseStripMask,
    side: u32,
) -> Result<(u8, u8), String> {
    let cs = path.flatten(t);
    let mut edges = vec![];
    for c in cs {
        for (a, b) in c.points.iter().zip(c.points.iter().cycle().skip(1)) {
            edges.push(Line {
                a: a.map(f64::from),
                b: b.map(f64::from),
            })
        }
    }
    let mut max = [0u8; 2];
    for y in 0..side {
        for x in 0..side {
            let (expected, n) = pixel(&edges, x, y, rule);
            let actual = mask.coverage(x, y);
            let diff = actual.abs_diff(expected);
            let bin = usize::from(n > 1);
            max[bin] = max[bin].max(diff);
            if diff > 1 + bin as u8 {
                return Err(format!(
                    "({x},{y}): area {expected}, painter {actual}, crossings {n}"
                ));
            }
        }
    }
    Ok((max[0], max[1]))
}
pub fn cost_law(s: &SparseStripMask, l: &SparseStripMask, rectangle: bool) -> bool {
    fn output(mask: &SparseStripMask) -> (u64, u64) {
        (
            mask.spans.iter().map(|s| s.bytes.len() as u64).sum(),
            mask.spans.iter().filter(|s| s.bytes.is_empty()).count() as u64,
        )
    }
    let (small_bytes, small_solid) = output(s);
    let (large_bytes, large_solid) = output(l);
    (!rectangle || (large_bytes == 0 && large_solid > 0))
        && [
            (s.stats.edge_tiles_visited, l.stats.edge_tiles_visited),
            (small_bytes, large_bytes),
            (small_solid, large_solid),
        ]
        .iter()
        .all(|&(a, b)| b <= 12 * a + 4)
}
