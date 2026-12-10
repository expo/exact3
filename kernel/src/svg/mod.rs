//! SVG 2 shapes: pure value types re-exported from `exact-kernel-style` plus
//! kernel scene resolution and shape geometry.

pub use exact_kernel_style::svg::{
    length, parse_d, parse_d_motion, parse_d_whole, parse_points, path, transform, Affine,
    DashArray, Length, MarkerRef, Paint, PaintFallback, PaintOrder, Path, Seg, TransformList,
    TransformOrigin, Viewport,
};

/// SVG filter values and resolved filter chains (`exact-svg-filter`).
pub mod filter {
    pub use exact_kernel_style::svg::filter::*;
    pub use exact_svg_filter::{
        CompositeOp, Convolve, Filter, Input, Light, Lighting, Op, Primitive, Transfer,
        BLEND_MODES, MAX_PRIMITIVES,
    };
}

use crate::generated::NodeType;

pub mod refs;
pub mod scene;
pub mod server;
mod shape;

pub use scene::{Item, Kind, Scene, Shape, Transform};
pub use shape::{circle, dash_scale, ellipse, geometry, view_box, view_box_transform, ViewBox};

/// An `svg` box's natural aspect ratio, width over height, from a view box
/// with area (LLP 1055.000 D4); `None` for any other node.
pub(crate) fn natural_ratio(arena: &crate::arena::NodeArena, slot: u32) -> Option<f32> {
    if arena.node_type(slot) != NodeType::Svg {
        return None;
    }
    let vb = view_box(arena.props(slot))?;
    (vb.width > 0.0 && vb.height > 0.0).then(|| vb.width / vb.height)
}

#[cfg(test)]
mod tests;
