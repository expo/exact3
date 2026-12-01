//! Canvas geometry the painter does not define: caps of zero-length
//! subpaths and dashes, and the aliased rectangle `clearRect` erases.
use exact_gpu_painter::{
    Allowance, Contour, Exhausted, LineCap, Path, Point, StrokeStyle, Transform,
};

/// The cap drawn at `o` by a zero-length subpath or dash, aligned with the
/// user-space axes as the browser draws it: a circle for round caps, a
/// square for square caps, nothing for butt caps. In device space.
pub fn dot(
    [x, y]: Point,
    style: StrokeStyle,
    t: Transform,
    left: &mut Allowance,
) -> Result<Option<Contour>, Exhausted> {
    let h = style.width * 0.5;
    let d = 2. * h;
    let path = match style.cap {
        _ if !h.is_finite() || h <= 0. => return Ok(None),
        LineCap::Butt => return Ok(None),
        LineCap::Square => Path::rect(x - h, y - h, d, d),
        LineCap::Round => Path::round_rect(x - h, y - h, d, d, [h; 4]),
    };
    Ok(path.flatten_within(t, left)?.pop())
}

/// Split the zero-length subpaths (with a segment, or closed) out of
/// user-space centerlines, as the points where they draw their caps.
pub(crate) fn zero_length(contours: Vec<Contour>) -> (Vec<Contour>, Vec<Point>) {
    let (mut rest, mut dots) = (vec![], vec![]);
    for c in contours {
        let same = c.points.iter().all(|p| *p == c.points[0]);
        match c.points.first() {
            Some(&p) if same && (c.closed || c.points.len() > 1) => dots.push(p),
            _ => rest.push(c),
        }
    }
    (rest, dots)
}

/// A path's contours as a path of line segments.
pub(crate) fn polyline(contours: &[Contour]) -> Path {
    let mut p = Path::new();
    for c in contours {
        let mut points = c.points.iter();
        if let Some(&[x, y]) = points.next() {
            p.move_to(x, y);
            for &[x, y] in points {
                p.line_to(x, y);
            }
            if c.closed {
                p.close();
            }
        }
    }
    p
}

/// The pixels an aliased clear of rectangle `r` under `t` selects, as the
/// browser's aliased fill selects them: vertices rounded to 1/64 pixel, each
/// edge stepped in 16.16 fixed point from its first row centre, and a span
/// from the rounded left crossing to the rounded right one. One integer
/// rectangle a row, so the painter covers each pixel wholly or not at all.
pub(crate) fn aliased(
    r: [f32; 4],
    t: Transform,
    [w, h]: [u32; 2],
    left: &mut Allowance,
) -> Result<Path, Exhausted> {
    let mut rows = Path::new();
    let contours = Path::rect(r[0], r[1], r[2], r[3]).flatten_within(t, left)?;
    let Some(rect) = contours.first() else {
        return Ok(rows);
    };
    let fdot6 = |v: f32| (f64::from(v) * 64. + 0.5).floor() as i64;
    let points: Vec<[i64; 2]> = rect.points.iter().map(|p| p.map(fdot6)).collect();
    // Each edge: first row, the row past its last, x there, slope.
    let mut edges = vec![];
    for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
        let ([x0, y0], [x1, y1]) = if a[1] <= b[1] { (a, b) } else { (b, a) };
        let (top, bottom) = ((y0 + 32) >> 6, (y1 + 32) >> 6);
        if top != bottom {
            let slope = ((x1 - x0) << 16) / (y1 - y0);
            let dy = (top << 6) + 32 - y0;
            edges.push([top, bottom, (x0 + ((slope * dy) >> 16)) << 10, slope]);
        }
    }
    let first = edges.iter().map(|e| e[0]).min().unwrap_or(0).max(0);
    let last = edges.iter().map(|e| e[1]).max().unwrap_or(0).min(h.into());
    for y in first..last {
        let crossings = edges
            .iter()
            .filter(|e| (e[0]..e[1]).contains(&y))
            .map(|&[top, _, x, slope]| x + (y - top) * slope);
        let (a, b) = crossings.fold((i64::MAX, i64::MIN), |(a, b), x| (a.min(x), b.max(x)));
        let column = |x: i64| ((x.saturating_add(0x8000)) >> 16).clamp(0, w.into()) as f32;
        if column(a) < column(b) {
            left.take(4)?;
            let (top, bottom) = (y as f32, y as f32 + 1.);
            rows.move_to(column(a), top)
                .line_to(column(b), top)
                .line_to(column(b), bottom)
                .line_to(column(a), bottom)
                .close();
        }
    }
    Ok(rows)
}
