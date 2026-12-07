//! SVG `viewBox` parsing and viewport mapping (SVG 2 §8.2; P11, LLP 1221.000 D2.1).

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

/// Parse an `svg`'s `viewBox` string: four numbers separated by whitespace
/// and/or a comma. A negative width or height invalidates it (`None`).
pub fn parse_view_box(text: &str) -> Option<ViewBox> {
    let n: Vec<f32> = text
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|p| !p.is_empty())
        .map(|p| {
            exact_num::parse_f64(p)
                .ok()
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
        })
        .collect::<Option<_>>()?;
    match n.as_slice() {
        [x, y, w, h] if *w >= 0.0 && *h >= 0.0 => Some(ViewBox {
            x: *x,
            y: *y,
            width: *w,
            height: *h,
        }),
        _ => None,
    }
}

/// The affine `[a, b, c, d, e, f]` from user units to the content box of a
/// `width` × `height` viewport (SVG 2 §8.2), under `preserveAspectRatio`
/// (default `xMidYMid meet`). `None` when the view box has no area: SVG
/// then renders nothing.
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
