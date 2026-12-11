//! `Path2D` (LLP 1056 D9, §3 stage 2): a path built in its own coordinates,
//! painted under the matrix current at the paint.
//!
//! A `Path2D` lives in the recorder. At `fill(path)`, `stroke(path)` or
//! `clip(path)` its segments are transformed by the current matrix and cross
//! as the list's path-segment records, followed by the paint; the context's
//! own current path is untouched. So a replayer holds no live path objects:
//! a declared difference from D3's ids, with the same result (a path's later
//! mutations never reach an earlier paint).
//!
//! `new Path2D(d)` reads SVG path data: every command, relative and
//! absolute, with the reflections of `S` and `T` and arcs by the SVG
//! endpoint rules. Parsing stops at the first error and keeps what came
//! before it, as SVG and Chrome do. The parser is this crate's own, in f64
//! (the kernel's is f32; this crate depends on nothing).

use crate::context::{throw, CanvasWindingRule, Context2d, DomException};
use crate::geom::{self, Matrix, Radius, Seg};
use crate::list::Op;
use crate::outline::Outline;
use std::sync::Mutex;

/// One segment, in the path's coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PathSeg {
    Move(f64, f64),
    Line(f64, f64),
    Quad(f64, f64, f64, f64),
    Cubic(f64, f64, f64, f64, f64, f64),
    Close,
}

#[derive(Debug, Clone, Default)]
struct PathData {
    segs: Vec<PathSeg>,
    #[cfg(test)]
    copied_segments: usize,
    /// The current subpath's start and last point.
    subpath: Option<((f64, f64), (f64, f64))>,
    /// The path as its author wrote it, for a dashed stroke's one question.
    outline: Outline,
}

impl PathData {
    fn move_to(&mut self, x: f64, y: f64) {
        self.segs.push(PathSeg::Move(x, y));
        self.subpath = Some(((x, y), (x, y)));
        self.outline.move_to(x, y);
    }

    fn line_to(&mut self, x: f64, y: f64) {
        match self.subpath.as_mut() {
            Some(sp) => {
                sp.1 = (x, y);
                self.segs.push(PathSeg::Line(x, y));
                self.outline.line_to(x, y);
            }
            None => self.move_to(x, y),
        }
    }

    fn ensure(&mut self, x: f64, y: f64) {
        if self.subpath.is_none() {
            self.move_to(x, y);
        }
    }

    fn last(&mut self, p: (f64, f64)) {
        if let Some(sp) = self.subpath.as_mut() {
            sp.1 = p;
        }
    }

    fn segments(&mut self, segs: &[Seg]) {
        for s in segs {
            match *s {
                Seg::Line(x, y) => self.line_to(x, y),
                Seg::Cubic(a, b, c, d, x, y) => {
                    self.segs.push(PathSeg::Cubic(a, b, c, d, x, y));
                    self.outline.other();
                    self.last((x, y));
                }
            }
        }
    }

    fn close(&mut self) {
        if let Some((start, _)) = self.subpath {
            self.subpath = Some((start, start));
            self.segs.push(PathSeg::Close);
            self.outline.close();
        }
    }

    fn quad(&mut self, cx: f64, cy: f64, x: f64, y: f64) {
        self.ensure(cx, cy);
        self.segs.push(PathSeg::Quad(cx, cy, x, y));
        self.outline.other();
        self.last((x, y));
    }

    fn cubic(&mut self, a: f64, b: f64, c: f64, d: f64, x: f64, y: f64) {
        self.ensure(a, b);
        self.segs.push(PathSeg::Cubic(a, b, c, d, x, y));
        self.outline.other();
        self.last((x, y));
    }

    #[allow(clippy::too_many_arguments)]
    fn ellipse(&mut self, x: f64, y: f64, rx: f64, ry: f64, rot: f64, s: f64, e: f64, ac: bool) {
        let (first, segs) = geom::ellipse(x, y, rx, ry, rot, s, e, ac);
        self.line_to(first.0, first.1);
        self.segments(&segs);
    }
}

/// `Path2D`.
#[derive(Debug, Default)]
pub struct Path2d {
    data: Mutex<PathData>,
}

impl Clone for Path2d {
    fn clone(&self) -> Self {
        Path2d {
            data: Mutex::new(self.d().clone()),
        }
    }
}

macro_rules! finite {
    ($($v:expr),*) => { if !($($v.is_finite())&&*) { return Ok(()); } };
}

impl Path2d {
    fn d(&self) -> std::sync::MutexGuard<'_, PathData> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `new Path2D()`.
    pub fn new() -> Path2d {
        Path2d::default()
    }

    /// `new Path2D(path)`: a copy.
    pub fn new_with_path_2d(other: &Path2d) -> Path2d {
        other.clone()
    }

    /// `new Path2D(d)`: SVG path data, up to its first error.
    pub fn new_with_path_string(d: &str) -> Path2d {
        let p = Path2d::new();
        svg(d, &mut p.d());
        p
    }

    pub(crate) fn segs(&self) -> Vec<PathSeg> {
        let segments = self.d().segs.clone();
        #[cfg(test)]
        {
            self.d().copied_segments += segments.len();
        }
        segments
    }

    /// `addPath(path)`.
    pub fn add_path(&self, path: &Path2d) {
        let _ = self.add_path_with_transformation(path, &Matrix::IDENTITY);
    }

    /// `addPath(path, transform)`: its segments through `transform`; a
    /// non-finite matrix is a `TypeError`, as the dictionary's conversion is.
    pub fn add_path_with_transformation(
        &self,
        path: &Path2d,
        m: &Matrix,
    ) -> Result<(), DomException> {
        if !m.operands().iter().all(|v| v.is_finite()) {
            return throw("TypeError", "The matrix has non-finite entries.");
        }
        let (segs, mut added) = (path.segs(), path.d().outline);
        let mut d = self.d();
        // An empty path takes the added one's points through the matrix,
        // in single precision as the browser maps them.
        added.through(*m);
        let outline = match d.outline {
            Outline::Empty => added,
            _ => Outline::Other,
        };
        for s in segs {
            let t = transform(s, *m);
            match t {
                PathSeg::Move(x, y) => d.move_to(x, y),
                PathSeg::Close => d.close(),
                PathSeg::Line(x, y) => {
                    d.segs.push(t);
                    d.last((x, y))
                }
                PathSeg::Quad(_, _, x, y) | PathSeg::Cubic(_, _, _, _, x, y) => {
                    d.segs.push(t);
                    d.last((x, y))
                }
            }
        }
        d.outline = outline;
        Ok(())
    }

    /// `moveTo(x, y)`.
    pub fn move_to(&self, x: f64, y: f64) {
        if x.is_finite() && y.is_finite() {
            self.d().move_to(x, y)
        }
    }

    /// `lineTo(x, y)`.
    pub fn line_to(&self, x: f64, y: f64) {
        if x.is_finite() && y.is_finite() {
            self.d().line_to(x, y)
        }
    }

    /// `quadraticCurveTo(cpx, cpy, x, y)`.
    pub fn quadratic_curve_to(&self, cpx: f64, cpy: f64, x: f64, y: f64) {
        if [cpx, cpy, x, y].iter().all(|v| v.is_finite()) {
            self.d().quad(cpx, cpy, x, y)
        }
    }

    /// `bezierCurveTo(cp1x, cp1y, cp2x, cp2y, x, y)`.
    pub fn bezier_curve_to(&self, a: f64, b: f64, c: f64, d: f64, x: f64, y: f64) {
        if [a, b, c, d, x, y].iter().all(|v| v.is_finite()) {
            self.d().cubic(a, b, c, d, x, y)
        }
    }

    /// `closePath()`.
    pub fn close_path(&self) {
        self.d().close()
    }

    /// `rect(x, y, w, h)`.
    pub fn rect(&self, x: f64, y: f64, w: f64, h: f64) {
        if ![x, y, w, h].iter().all(|v| v.is_finite()) {
            return;
        }
        let mut d = self.d();
        let before = d.outline;
        d.move_to(x, y);
        d.line_to(x + w, y);
        d.line_to(x + w, y + h);
        d.line_to(x, y + h);
        d.close();
        d.move_to(x, y);
        d.outline = before.rect(x, y, w, h);
    }

    /// `roundRect(x, y, w, h, radii)`, with the context's rules.
    pub fn round_rect_with_radii(
        &self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        radii: &[Radius],
    ) -> Result<(), DomException> {
        finite!(x, y, w, h);
        if radii.is_empty() || radii.len() > 4 {
            return throw(
                "RangeError",
                format!(
                    "{} radii provided. Between one and four radii are necessary.",
                    radii.len()
                ),
            );
        }
        for r in radii {
            finite!(r.x, r.y);
            if r.x < 0.0 || r.y < 0.0 {
                let v = if r.x < 0.0 { r.x } else { r.y };
                return throw("RangeError", format!("Radius value {v} is negative."));
            }
        }
        let (start, segs) = geom::round_rect(x, y, w, h, radii);
        let mut d = self.d();
        d.move_to(start.0, start.1);
        d.segments(&segs);
        d.close();
        d.move_to(x, y);
        Ok(())
    }

    /// `arc(x, y, radius, startAngle, endAngle, anticlockwise)`.
    pub fn arc_with_anticlockwise(
        &self,
        x: f64,
        y: f64,
        r: f64,
        start: f64,
        end: f64,
        anticlockwise: bool,
    ) -> Result<(), DomException> {
        finite!(x, y, r, start, end);
        if r < 0.0 {
            return throw(
                "IndexSizeError",
                format!("The radius provided ({r}) is negative."),
            );
        }
        self.d().ellipse(x, y, r, r, 0.0, start, end, anticlockwise);
        Ok(())
    }

    /// `arc(x, y, radius, startAngle, endAngle)`.
    pub fn arc(&self, x: f64, y: f64, r: f64, start: f64, end: f64) -> Result<(), DomException> {
        self.arc_with_anticlockwise(x, y, r, start, end, false)
    }

    /// `ellipse(x, y, rx, ry, rotation, startAngle, endAngle, anticlockwise)`.
    #[allow(clippy::too_many_arguments)]
    pub fn ellipse_with_anticlockwise(
        &self,
        x: f64,
        y: f64,
        rx: f64,
        ry: f64,
        rotation: f64,
        start: f64,
        end: f64,
        anticlockwise: bool,
    ) -> Result<(), DomException> {
        finite!(x, y, rx, ry, rotation, start, end);
        if rx < 0.0 || ry < 0.0 {
            let r = if rx < 0.0 { rx } else { ry };
            return throw(
                "IndexSizeError",
                format!("The radius provided ({r}) is negative."),
            );
        }
        self.d()
            .ellipse(x, y, rx, ry, rotation, start, end, anticlockwise);
        Ok(())
    }

    /// `arcTo(x1, y1, x2, y2, radius)`.
    pub fn arc_to(&self, x1: f64, y1: f64, x2: f64, y2: f64, r: f64) -> Result<(), DomException> {
        finite!(x1, y1, x2, y2, r);
        let mut d = self.d();
        d.ensure(x1, y1);
        if r < 0.0 {
            return throw(
                "IndexSizeError",
                format!("The radius provided ({r}) is negative."),
            );
        }
        let p0 = d.subpath.map(|s| s.1).unwrap_or((0.0, 0.0));
        match geom::arc_to(p0, (x1, y1), (x2, y2), r) {
            None => d.line_to(x1, y1),
            Some((t1, segs)) => {
                d.line_to(t1.0, t1.1);
                d.segments(&segs);
            }
        }
        Ok(())
    }
}

fn transform(s: PathSeg, m: Matrix) -> PathSeg {
    let p = |x, y| m.apply(x, y);
    match s {
        PathSeg::Move(x, y) => {
            let a = p(x, y);
            PathSeg::Move(a.0, a.1)
        }
        PathSeg::Line(x, y) => {
            let a = p(x, y);
            PathSeg::Line(a.0, a.1)
        }
        PathSeg::Quad(cx, cy, x, y) => {
            let (c, a) = (p(cx, cy), p(x, y));
            PathSeg::Quad(c.0, c.1, a.0, a.1)
        }
        PathSeg::Cubic(c1x, c1y, c2x, c2y, x, y) => {
            let (c1, c2, a) = (p(c1x, c1y), p(c2x, c2y), p(x, y));
            PathSeg::Cubic(c1.0, c1.1, c2.0, c2.1, a.0, a.1)
        }
        PathSeg::Close => PathSeg::Close,
    }
}

impl Context2d {
    fn paint_path(&self, path: &Path2d, op: Op, operands: &[f64]) {
        let mut g = self.g();
        if !g.paints() {
            return;
        }
        let m = g.state.transform;
        let data = path.d();
        for &s in &data.segs {
            match transform(s, m) {
                PathSeg::Move(x, y) => g.op(Op::PathMoveTo, &[x, y]),
                PathSeg::Line(x, y) => g.op(Op::PathLineTo, &[x, y]),
                PathSeg::Quad(a, b, x, y) => g.op(Op::PathQuadTo, &[a, b, x, y]),
                PathSeg::Cubic(a, b, c, d, x, y) => g.op(Op::PathCubicTo, &[a, b, c, d, x, y]),
                PathSeg::Close => g.op(Op::PathClose, &[]),
            }
        }
        if matches!(op, Op::StrokePath) && !g.state.dash.is_empty() && data.outline.rectangle() {
            g.op(Op::AxisRectangle, &[1.0]);
        }
        g.op(op, operands);
    }

    /// `fill(path)`.
    pub fn fill_with_path_2d(&self, path: &Path2d) {
        self.fill_with_path_2d_and_winding(path, CanvasWindingRule::Nonzero)
    }

    /// `fill(path, rule)`.
    pub fn fill_with_path_2d_and_winding(&self, path: &Path2d, rule: CanvasWindingRule) {
        self.paint_path(path, Op::FillPath, &[rule.code()])
    }

    /// `stroke(path)`.
    pub fn stroke_with_path(&self, path: &Path2d) {
        self.paint_path(path, Op::StrokePath, &[])
    }

    /// `clip(path)`.
    pub fn clip_with_path_2d(&self, path: &Path2d) {
        self.clip_with_path_2d_and_winding(path, CanvasWindingRule::Nonzero)
    }

    /// `clip(path, rule)`.
    pub fn clip_with_path_2d_and_winding(&self, path: &Path2d, rule: CanvasWindingRule) {
        self.paint_path(path, Op::ClipPath, &[rule.code()])
    }
}

// --- SVG path data ---------------------------------------------------------

struct Scan<'a> {
    s: &'a [u8],
    at: usize,
}

impl Scan<'_> {
    fn skip(&mut self, comma: bool) {
        let mut seen = false;
        while let Some(&c) = self.s.get(self.at) {
            if c.is_ascii_whitespace() || (comma && c == b',' && !seen) {
                seen |= c == b',';
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn number(&mut self) -> Option<f64> {
        self.skip(true);
        let start = self.at;
        let mut i = self.at;
        let s = self.s;
        if matches!(s.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let digits = |i: &mut usize| {
            let from = *i;
            while s.get(*i).is_some_and(u8::is_ascii_digit) {
                *i += 1;
            }
            *i > from
        };
        let int = digits(&mut i);
        let mut frac = false;
        if s.get(i) == Some(&b'.') {
            i += 1;
            frac = digits(&mut i);
        }
        if !int && !frac {
            return None;
        }
        if matches!(s.get(i), Some(b'e' | b'E')) {
            let mut j = i + 1;
            if matches!(s.get(j), Some(b'+' | b'-')) {
                j += 1;
            }
            if digits(&mut j) {
                i = j;
            }
        }
        let v = exact_num::parse_f64(std::str::from_utf8(&s[start..i]).ok()?).ok()?;
        self.at = i;
        v.is_finite().then_some(v)
    }

    fn flag(&mut self) -> Option<bool> {
        self.skip(true);
        let c = *self.s.get(self.at)?;
        self.at += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }

    fn more_numbers(&mut self) -> bool {
        self.skip(true);
        matches!(self.s.get(self.at), Some(c) if c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'+'))
    }
}

fn seg_finite(seg: &geom::Seg) -> bool {
    match *seg {
        geom::Seg::Line(x, y) => x.is_finite() && y.is_finite(),
        geom::Seg::Cubic(a, b, c, d, x, y) => {
            a.is_finite()
                && b.is_finite()
                && c.is_finite()
                && d.is_finite()
                && x.is_finite()
                && y.is_finite()
        }
    }
}

/// SVG's elliptical arc from `p0` to `p` (SVG 2 §B.2.4, endpoint to centre).
/// Returns `false` if intermediate geometry becomes non-finite, leaving `d` unchanged.
#[allow(clippy::too_many_arguments)]
fn svg_arc(
    d: &mut PathData,
    p0: (f64, f64),
    rx: f64,
    ry: f64,
    phi_deg: f64,
    large: bool,
    sweep: bool,
    p: (f64, f64),
) -> bool {
    if p0 == p {
        return true;
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 {
        d.ensure(p0.0, p0.1);
        d.line_to(p.0, p.1);
        return true;
    }
    let phi = phi_deg.to_radians();
    let (sin, cos) = phi.sin_cos();
    let (hx, hy) = (p0.0 / 2.0 - p.0 / 2.0, p0.1 / 2.0 - p.1 / 2.0);
    let x1 = cos * hx + sin * hy;
    let y1 = -sin * hx + cos * hy;
    if !x1.is_finite() || !y1.is_finite() {
        return false;
    }
    let (ux_ratio, uy_ratio) = (x1 / rx, y1 / ry);
    let lambda = ux_ratio * ux_ratio + uy_ratio * uy_ratio;
    if !lambda.is_finite() {
        return false;
    }
    if lambda > 1.0 {
        let k = lambda.sqrt();
        rx *= k;
        ry *= k;
        if !rx.is_finite() || !ry.is_finite() {
            return false;
        }
    }
    let (rx_u, ry_u) = (x1 / rx, y1 / ry);
    let den = rx_u * rx_u + ry_u * ry_u;
    if den == 0.0 || !den.is_finite() {
        d.ensure(p0.0, p0.1);
        d.line_to(p.0, p.1);
        return true;
    }
    let mut co = ((1.0 - den).max(0.0) / den).sqrt();
    if !co.is_finite() {
        d.ensure(p0.0, p0.1);
        d.line_to(p.0, p.1);
        return true;
    }
    if large == sweep {
        co = -co;
    }
    let (cx1, cy1) = (co * (rx * ry_u), -co * (ry * rx_u));
    let cx = cos * cx1 - sin * cy1 + (p0.0 / 2.0 + p.0 / 2.0);
    let cy = sin * cx1 + cos * cy1 + (p0.1 / 2.0 + p.1 / 2.0);
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let (vx1, vy1) = (rx_u - cx1 / rx, ry_u - cy1 / ry);
    let (vx2, vy2) = (-rx_u - cx1 / rx, -ry_u - cy1 / ry);
    if !cx.is_finite()
        || !cy.is_finite()
        || !vx1.is_finite()
        || !vy1.is_finite()
        || !vx2.is_finite()
        || !vy2.is_finite()
    {
        return false;
    }
    let t1 = angle(1.0, 0.0, vx1, vy1);
    let mut dt = angle(vx1, vy1, vx2, vy2);
    if !sweep && dt > 0.0 {
        dt -= std::f64::consts::TAU;
    } else if sweep && dt < 0.0 {
        dt += std::f64::consts::TAU;
    }
    let (_, segs) = geom::ellipse(cx, cy, rx, ry, phi, t1, t1 + dt, dt < 0.0);
    if !segs.iter().all(seg_finite) {
        return false;
    }
    d.ensure(p0.0, p0.1);
    if segs.is_empty() {
        d.line_to(p.0, p.1);
        return true;
    }
    d.segments(&segs);
    // End exactly at the endpoint.
    if let Some(PathSeg::Cubic(.., x, y)) = d.segs.last_mut() {
        (*x, *y) = p;
    }
    d.last(p);
    true
}

fn svg(text: &str, d: &mut PathData) {
    let mut s = Scan {
        s: text.as_bytes(),
        at: 0,
    };
    let mut cmd = 0u8;
    let mut cur = (0.0, 0.0);
    let mut start = (0.0, 0.0);
    // The last control point, for S and T.
    let mut last_cubic: Option<(f64, f64)> = None;
    let mut last_quad: Option<(f64, f64)> = None;
    let mut first = true;
    let finite_pt = |(x, y): (f64, f64)| (x.is_finite() && y.is_finite()).then_some((x, y));
    let reflect = |c: (f64, f64), cur: (f64, f64)| -> Option<(f64, f64)> {
        finite_pt((cur.0 + (cur.0 - c.0), cur.1 + (cur.1 - c.1)))
    };
    loop {
        s.skip(false);
        let Some(&c) = s.s.get(s.at) else { return };
        if c.is_ascii_alphabetic() {
            cmd = c;
            s.at += 1;
        } else if cmd == 0 || matches!(cmd, b'Z' | b'z') || !s.more_numbers() {
            // `Z` takes no numbers, so one after it is the path's first
            // error (SVG 2 §9.3.4, §9.5.4); repeating `Z` would never end.
            return;
        }
        if first && !matches!(cmd, b'M' | b'm') {
            return;
        }
        first = false;
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { cur } else { (0.0, 0.0) };
        let pt = |s: &mut Scan<'_>| -> Option<(f64, f64)> {
            let x = s.number()?;
            let y = s.number()?;
            finite_pt((base.0 + x, base.1 + y))
        };
        let (mut cubic, mut quad) = (None, None);
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let Some(p) = pt(&mut s) else { return };
                d.move_to(p.0, p.1);
                cur = p;
                start = p;
                // Further pairs are lines.
                cmd = if rel { b'l' } else { b'L' };
            }
            b'L' => {
                let Some(p) = pt(&mut s) else { return };
                d.line_to(p.0, p.1);
                cur = p;
            }
            b'H' => {
                let Some(x) = s.number() else { return };
                let nx = if rel { cur.0 + x } else { x };
                if !nx.is_finite() {
                    return;
                }
                cur = (nx, cur.1);
                d.line_to(cur.0, cur.1);
            }
            b'V' => {
                let Some(y) = s.number() else { return };
                let ny = if rel { cur.1 + y } else { y };
                if !ny.is_finite() {
                    return;
                }
                cur = (cur.0, ny);
                d.line_to(cur.0, cur.1);
            }
            b'C' => {
                let (Some(c1), Some(c2), Some(p)) = (pt(&mut s), pt(&mut s), pt(&mut s)) else {
                    return;
                };
                d.cubic(c1.0, c1.1, c2.0, c2.1, p.0, p.1);
                cubic = Some(c2);
                cur = p;
            }
            b'S' => {
                let (Some(c2), Some(p)) = (pt(&mut s), pt(&mut s)) else {
                    return;
                };
                let Some(c1) = last_cubic.map_or(Some(cur), |c| reflect(c, cur)) else {
                    return;
                };
                d.cubic(c1.0, c1.1, c2.0, c2.1, p.0, p.1);
                cubic = Some(c2);
                cur = p;
            }
            b'Q' => {
                let (Some(c), Some(p)) = (pt(&mut s), pt(&mut s)) else {
                    return;
                };
                d.quad(c.0, c.1, p.0, p.1);
                quad = Some(c);
                cur = p;
            }
            b'T' => {
                let Some(p) = pt(&mut s) else { return };
                let Some(c) = last_quad.map_or(Some(cur), |c| reflect(c, cur)) else {
                    return;
                };
                d.quad(c.0, c.1, p.0, p.1);
                quad = Some(c);
                cur = p;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep)) =
                    (s.number(), s.number(), s.number(), s.flag(), s.flag())
                else {
                    return;
                };
                let Some(p) = pt(&mut s) else { return };
                if !svg_arc(d, cur, rx, ry, rot, large, sweep, p) {
                    return;
                }
                cur = p;
            }
            b'Z' => {
                d.close();
                cur = start;
                // A command after Z starts at the subpath's start.
                d.subpath = Some((start, start));
            }
            _ => return,
        }
        last_cubic = cubic;
        last_quad = quad;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_draws_borrow_the_recorded_segments() {
        let path = Path2d::new_with_path_string("M1 2 L3 4 Q3 5 6 8 Z");
        let ctx = Context2d::new();
        ctx.fill_with_path_2d(&path);
        ctx.stroke_with_path(&path);
        ctx.clip_with_path_2d(&path);
        assert_eq!(path.d().copied_segments, 0);
    }

    #[test]
    fn svg_data_reads_every_command_and_stops_at_an_error() {
        let p = Path2d::new_with_path_string("M10 10 h 5 v5 H0 V0 l1,1 z m 2 2 C1 1 2 2 3 3 S 4 4 5 5 Q 6 6 7 7 T 8 8 A 5 5 0 0 1 20 20 L x 9");
        let segs = p.segs();
        assert_eq!(segs[0], PathSeg::Move(10.0, 10.0));
        assert_eq!(segs[1], PathSeg::Line(15.0, 10.0));
        assert_eq!(segs[2], PathSeg::Line(15.0, 15.0));
        assert!(segs.contains(&PathSeg::Close));
        assert_eq!(segs[7], PathSeg::Move(12.0, 12.0));
        // S reflects C's second control point (2,2) about (3,3).
        assert_eq!(segs[9], PathSeg::Cubic(4.0, 4.0, 4.0, 4.0, 5.0, 5.0));
        // The arc ends at (20,20); `L x` stops the parse.
        assert!(matches!(segs.last(), Some(PathSeg::Cubic(.., 20.0, 20.0))));
        assert!(Path2d::new_with_path_string("L 1 1").segs().is_empty());
    }

    /// `Z` takes no numbers: one after it ends the path there, as Chrome
    /// does, instead of repeating `Z` for ever.
    #[test]
    fn a_number_after_z_ends_the_path() {
        for d in ["M0 0 L10 0 Z 5", "M0 0 L10 0 z5 5"] {
            let p = Path2d::new_with_path_string(d);
            assert_eq!(
                p.segs().iter().filter(|s| **s == PathSeg::Close).count(),
                1,
                "{d}"
            );
            assert_eq!(p.segs().last(), Some(&PathSeg::Close), "{d}");
        }
    }

    #[test]
    fn svg_data_large_radii_and_overflowing_arithmetic_never_emit_non_finite() {
        let cases = [
            "M0 0 A 1e160 1e160 0 0 1 10 0",
            "M0 0 A 1e308 1e308 0 0 1 10 0",
            "M 1e308 0 l 1e308 0",
            "M 1e308 0 h 1e308",
            "M 0 1e308 v 1e308",
            "M 0 0 C 0 0 -1e308 0 1e308 0 S 0 0 10 0",
            "M 0 0 Q -1e308 0 1e308 0 T 10 0",
            "M -1e308 0 A 1 1 0 0 1 1e308 0",
        ];
        for d in cases {
            let p = Path2d::new_with_path_string(d);
            let ctx = Context2d::new();
            ctx.stroke_with_path(&p);
            let lists = ctx.take_lists();
            let mut ids = Vec::new();
            for list in &lists {
                crate::list::check(list, &mut ids)
                    .unwrap_or_else(|e| panic!("{d:?} produced malformed list: {e}"));
            }
        }
        // Large finite arc radii (`1e160` and `1e100`) stay finite and end at `(10, 0)`.
        for d in [
            "M0 0 A 1e160 1e160 0 0 1 10 0",
            "M0 0 A 1e100 1e100 0 0 1 10 0",
        ] {
            let arc = Path2d::new_with_path_string(d);
            assert!(
                matches!(
                    arc.segs().last(),
                    Some(PathSeg::Line(x, y) | PathSeg::Cubic(.., x, y))
                        if (*x - 10.0).abs() < 1e-6 && y.abs() < 1e-6
                ),
                "{d}: expected valid finite segment ending at (10, 0), got {:?}",
                arc.segs()
            );
        }
    }
}
