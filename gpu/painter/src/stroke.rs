use crate::path::{add, arc, cross, dot, sub, times};
use crate::*;

fn normal([x, y]: Point) -> Point {
    [-y, x]
}
fn unit(v: Point) -> Point {
    times(v, 1. / dot(v, v).sqrt())
}

pub(crate) fn outline(path: &Path, style: StrokeStyle, t: Transform) -> Vec<Contour> {
    let half = style.width * 0.5;
    let mut contours = vec![];
    if !half.is_finite() || half <= 0. {
        return contours;
    }
    // All patches wind in the same direction; their nonzero union is the stroke.
    let mut patch = |mut pts: Vec<Point>| {
        let origin = pts[0];
        let area: f32 = pts
            .windows(2)
            .map(|p| cross(sub(p[0], origin), sub(p[1], origin)))
            .sum();
        if area < 0. {
            pts.reverse()
        }
        contours.push(Contour {
            points: pts.into_iter().map(|p| t.device(p)).collect(),
            closed: true,
        })
    };
    for mut c in path.user_contours(t) {
        c.points.dedup();
        if c.closed && c.points.first() == c.points.last() {
            c.points.pop();
        }
        let n = c.points.len();
        if n < 2 {
            continue;
        }
        let segments = if c.closed { n } else { n - 1 };
        let mut dirs = Vec::with_capacity(segments);
        for i in 0..segments {
            let mut a = c.points[i];
            let mut b = c.points[(i + 1) % n];
            let dir = unit(sub(b, a));
            dirs.push(dir);
            let v = times(normal(dir), half);
            if !c.closed && style.cap == LineCap::Square {
                if i == 0 {
                    a = sub(a, times(dir, half))
                }
                if i + 1 == segments {
                    b = add(b, times(dir, half))
                }
            }
            patch(vec![add(a, v), add(b, v), sub(b, v), sub(a, v)]);
            if !c.closed && style.cap == LineCap::Round {
                for (end, tip) in [(i == 0, (a, -half)), (i + 1 == segments, (b, half))] {
                    if end {
                        let (o, h) = tip;
                        let ahead = times(dir, h);
                        let mut ps = vec![o, add(o, v)];
                        arc(&mut ps, o, v, ahead, t, 0);
                        arc(&mut ps, o, ahead, times(v, -1.), t, 0);
                        patch(ps)
                    }
                }
            }
        }
        for i in (if c.closed { 0 } else { 1 })..segments {
            let (before, after) = (dirs[(i + segments - 1) % segments], dirs[i]);
            let turn = cross(before, after);
            if turn == 0. && dot(before, after) > 0. {
                continue;
            }
            let o = c.points[i];
            let side = if turn > 0. { -half } else { half };
            let (a, b) = (times(normal(before), side), times(normal(after), side));
            let mut ps = vec![o, add(o, a)];
            match style.join {
                LineJoin::Round if dot(add(a, b), add(a, b)) > 0. => arc(&mut ps, o, a, b, t, 0),
                LineJoin::Round => {
                    let tip = times(before, half);
                    arc(&mut ps, o, a, tip, t, 0);
                    arc(&mut ps, o, tip, b, t, 0)
                }
                LineJoin::Miter => {
                    let sum = add(a, b);
                    let denom = dot(sum, sum);
                    if denom > 0. {
                        let m = times(sum, 2. * half * half / denom);
                        if dot(m, m) <= (half * style.miter_limit).powi(2) {
                            ps.push(add(o, m))
                        }
                    }
                    ps.push(add(o, b))
                }
                LineJoin::Bevel => ps.push(add(o, b)),
            }
            patch(ps)
        }
    }
    contours
}
