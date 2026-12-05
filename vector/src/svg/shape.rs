//! Pure SVG basic shape paths and `viewBox` geometry (LLP 1210.000 D1).

use super::path::{Path, Seg};

/// The cubic control distance of a quarter circle.
const KAPPA: f32 = 0.552_284_8;

/// An ellipse as SVG 2 §10.4 draws it; an `auto` radius takes the other's.
pub fn ellipse(cx: f32, cy: f32, rx: Option<f32>, ry: Option<f32>) -> Option<Path> {
    let (rx, ry) = match (rx, ry) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) | (None, Some(a)) => (a, a),
        (None, None) => return None,
    };
    if rx.is_nan() || ry.is_nan() || rx <= 0.0 || ry <= 0.0 {
        return None;
    }
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    Some(Path(vec![
        Seg::Move(cx + rx, cy),
        Seg::Cubic(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry),
        Seg::Cubic(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy),
        Seg::Cubic(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry),
        Seg::Cubic(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy),
        Seg::Close,
    ]))
}

/// A circle as SVG 2 §10.3 draws it: from (cx + r, cy), toward positive y.
pub fn circle(cx: f32, cy: f32, r: f32) -> Option<Path> {
    if r.is_nan() || r <= 0.0 {
        return None;
    }
    let k = r * KAPPA;
    Some(Path(vec![
        Seg::Move(cx + r, cy),
        Seg::Cubic(cx + r, cy + k, cx + k, cy + r, cx, cy + r),
        Seg::Cubic(cx - k, cy + r, cx - r, cy + k, cx - r, cy),
        Seg::Cubic(cx - r, cy - k, cx - k, cy - r, cx, cy - r),
        Seg::Cubic(cx + k, cy - r, cx + r, cy - k, cx + r, cy),
        Seg::Close,
    ]))
}

/// A rect as SVG 2 §10.2 draws it, `auto` radii taking the other's value and
/// each clamped to half its side.
pub fn rect(x: f32, y: f32, w: f32, h: f32, rx: Option<f32>, ry: Option<f32>) -> Option<Path> {
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let (rx, ry) = match (rx.filter(|v| *v >= 0.0), ry.filter(|v| *v >= 0.0)) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, a),
        (None, Some(b)) => (b, b),
        (None, None) => (0.0, 0.0),
    };
    let (rx, ry) = (rx.min(w / 2.0), ry.min(h / 2.0));
    if rx <= 0.0 || ry <= 0.0 {
        return Some(Path(vec![
            Seg::Move(x, y),
            Seg::Line(x + w, y),
            Seg::Line(x + w, y + h),
            Seg::Line(x, y + h),
            Seg::Close,
        ]));
    }
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    let (r, b) = (x + w, y + h);
    Some(Path(vec![
        Seg::Move(x + rx, y),
        Seg::Line(r - rx, y),
        Seg::Cubic(r - rx + kx, y, r, y + ry - ky, r, y + ry),
        Seg::Line(r, b - ry),
        Seg::Cubic(r, b - ry + ky, r - rx + kx, b, r - rx, b),
        Seg::Line(x + rx, b),
        Seg::Cubic(x + rx - kx, b, x, b - ry + ky, x, b - ry),
        Seg::Line(x, y + ry),
        Seg::Cubic(x, y + ry - ky, x + rx - kx, y, x + rx, y),
        Seg::Close,
    ]))
}

/// A parsed `viewBox`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewBox {
    /// min-x.
    pub x: f32,
    /// min-y.
    pub y: f32,
    /// width.
    pub width: f32,
    /// height.
    pub height: f32,
}

/// Parse a `viewBox` string: four numbers separated by whitespace and/or a comma.
pub fn parse_view_box(text: &str) -> Option<ViewBox> {
    let n: Vec<f32> = text
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|p| !p.is_empty())
        .map(|p| exact_num::parse_f64(p).ok().map(|v| v as f32).filter(|v| v.is_finite()))
        .collect::<Option<_>>()?;
    match n.as_slice() {
        [x, y, w, h] if *w >= 0.0 && *h >= 0.0 => Some(ViewBox { x: *x, y: *y, width: *w, height: *h }),
        _ => None,
    }
}

/// The affine `[a, b, c, d, e, f]` from user units to the content box of a
/// `width` × `height` viewport (SVG 2 §8.2), under `preserveAspectRatio`.
pub fn view_box_transform(
    view_box: Option<ViewBox>,
    preserve: Option<&str>,
    width: f32,
    height: f32,
) -> Option<[f32; 6]> {
    let Some(vb) = view_box else {
        return Some([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    };
    if vb.width <= 0.0 || vb.height <= 0.0 {
        return None;
    }
    let mut words = preserve.unwrap_or("xMidYMid meet").split_whitespace();
    let align = words.next().unwrap_or("xMidYMid");
    let slice = words.next() == Some("slice");
    let (mut sx, mut sy) = (width / vb.width, height / vb.height);
    if align != "none" {
        let s = if slice { sx.max(sy) } else { sx.min(sy) };
        (sx, sy) = (s, s);
    }
    let mut tx = -vb.x * sx;
    let mut ty = -vb.y * sy;
    let (free_x, free_y) = (width - vb.width * sx, height - vb.height * sy);
    if align.contains("xMid") {
        tx += free_x / 2.0;
    } else if align.contains("xMax") {
        tx += free_x;
    }
    if align.contains("YMid") {
        ty += free_y / 2.0;
    } else if align.contains("YMax") {
        ty += free_y;
    }
    Some([sx, 0.0, 0.0, sy, tx, ty])
}
