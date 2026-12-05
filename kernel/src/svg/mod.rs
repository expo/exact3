//! SVG 2 shapes: the paint and dash values, and the one geometry every host
//! paints.
//!
//! @ref LLP 1055 D1 (the subset), D2 (presentation properties as rows), D3
//! (geometry parsed once, in Rust)
//!
//! Every host is Rust at its boundary, so path data, points, basic shapes and
//! the `viewBox` transform are computed here and nowhere else: no host parses
//! SVG, and no two hosts can disagree about an arc.

use crate::generated::NodeType;
use crate::gradient::ColorText;
use crate::style::{Color, ColorValue};

pub mod filter;
pub mod length;
mod path;
pub mod refs;
pub mod scene;
pub mod server;
mod shape;
pub mod transform;

pub use length::{Length, Viewport};
pub use path::{parse_d, parse_d_motion, parse_d_whole, parse_points, Path, Seg};
pub use scene::{Item, Kind, Scene, Shape, Transform};
pub use shape::{circle, dash_scale, ellipse, geometry, view_box, view_box_transform, ViewBox};
pub use transform::{Affine, TransformList, TransformOrigin};

/// An `svg` box's natural aspect ratio, width over height, from a view box
/// with area (LLP 1055.000 D4); `None` for any other node.
pub(crate) fn natural_ratio(arena: &crate::arena::NodeArena, slot: u32) -> Option<f32> {
    if arena.node_type(slot) != NodeType::Svg {
        return None;
    }
    let vb = view_box(arena.props(slot))?;
    (vb.width > 0.0 && vb.height > 0.0).then(|| vb.width / vb.height)
}

pub use exact_style_api::css::svg::{DashArray, MarkerRef, Paint, PaintFallback, PaintOrder};
