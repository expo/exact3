//! Basic shapes to paths, `pathLength`, and the `viewBox` transform.
//!
//! @ref LLP 1055 D1; SVG 2 §10 (basic shapes and the paths they are
//! equivalent to), §9.5.1 (`pathLength`), §8.2 (the viewBox equations)

use super::length::{self, Viewport};
use super::path::{parse_d, parse_points, Path, Seg};
use crate::generated::{NodeType, PropId};
use crate::props::PropList;
use crate::StyleProps;
pub use exact_vector::svg::shape::{circle, ellipse, rect, view_box_transform, ViewBox};

/// A shape node's path in user units, or `None` when it renders nothing
/// (`r` ≤ 0, a rect with no area, fewer than two points). Lengths resolve
/// against the nearest viewport (`vp`, SVG 2 §8.9).
pub fn geometry(
    node_type: NodeType,
    props: &PropList,
    style: &StyleProps,
    vp: Viewport,
) -> Option<Path> {
    let prop = |id: PropId, basis: f32| length::prop(props.str(id), basis);
    match node_type {
        NodeType::SvgPath => {
            let path = parse_d(props.str(PropId::D)?);
            (!path.0.is_empty()).then_some(path)
        }
        NodeType::SvgPolyline | NodeType::SvgPolygon => {
            let points = parse_points(props.str(PropId::Points)?);
            (points.len() >= 2 || (points.len() == 1 && node_type == NodeType::SvgPolygon))
                .then(|| Path::polyline(&points, node_type == NodeType::SvgPolygon))
        }
        NodeType::SvgLine => Some(Path(vec![
            Seg::Move(prop(PropId::X1, vp.width), prop(PropId::Y1, vp.height)),
            Seg::Line(prop(PropId::X2, vp.width), prop(PropId::Y2, vp.height)),
        ])),
        NodeType::SvgCircle => circle(
            vp.x(style.cx.clone()),
            vp.y(style.cy.clone()),
            vp.d(style.r.clone()),
        ),
        NodeType::SvgEllipse => {
            let (rx, ry) = radii(style, vp);
            ellipse(vp.x(style.cx.clone()), vp.y(style.cy.clone()), rx, ry)
        }
        NodeType::SvgRect => {
            let (rx, ry) = radii(style, vp);
            rect(
                vp.x(style.x.clone()),
                vp.y(style.y.clone()),
                vp.x(style.width.clone()),
                vp.y(style.height.clone()),
                rx,
                ry,
            )
        }
        _ => None,
    }
}

/// Negative literals are invalid; calculations clamp to the nonnegative
/// range at used-value time (CSS Values 4 §10.12).
fn radii(style: &StyleProps, vp: Viewport) -> (Option<f32>, Option<f32>) {
    use crate::Dimension::*;
    let r = |d, basis| {
        let d = match d {
            Compare(c) => c.substituted(vp.env)?,
            d => d,
        };
        let v = vp.resolve(d.clone(), basis)?;
        match d {
            Calc(..) | Compare(..) | Env(..) | Segment(..) => Some(v.max(0.0)),
            _ => (v >= 0.0).then_some(v),
        }
    };
    (
        r(style.rx.clone(), vp.width),
        r(style.ry.clone(), vp.height),
    )
}

/// How much a user unit of dash or offset is along the path: the path's
/// length over its `pathLength`, or 1 without one (SVG 2 §9.5.1).
pub fn dash_scale(path: &Path, props: &PropList) -> f32 {
    match props.get(PropId::PathLength).and_then(|v| v.as_float()) {
        Some(authored) if authored > 0.0 && authored.is_finite() => {
            (path.length() / authored) as f32
        }
        _ => 1.0,
    }
}

/// An `svg`'s `viewBox`: four numbers separated by whitespace and/or a
/// comma. A negative width or height invalidates it (`None`, as if absent).
pub fn view_box(props: &PropList) -> Option<ViewBox> {
    exact_vector::svg::parse_view_box(props.str(PropId::ViewBox)?)
}
