//! SVG 2 shapes: pure value types re-exported from `exact-kernel-style` plus
//! kernel scene resolution and shape geometry.

pub use exact_kernel_style::svg::{
    length, parse_d, parse_d_motion, parse_d_whole, parse_points, path, transform, Affine,
    DashArray, Length, MarkerRef, Paint, PaintFallback, PaintOrder, Path, Seg, TransformList,
    TransformOrigin, Viewport,
};

mod filter_chain;

/// SVG filter values and resolved filter chains.
pub mod filter {
    pub use super::filter_chain::{
        CompositeOp, Convolve, Filter, Input, Light, Lighting, Op, Primitive, Transfer,
        BLEND_MODES, MAX_PRIMITIVES,
    };
    pub use exact_kernel_style::svg::filter::*;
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
