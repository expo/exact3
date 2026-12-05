//! Pure SVG path, transform, shape, and paint descriptors (LLP 1210.000 D1).
//! Opt-in link unit; zero bytes in `hello` (P9).

pub mod path;
pub mod shape;
pub mod transform;

pub use shape::{circle, dash_scale, ellipse, geometry, parse_view_box, rect, view_box, view_box_transform, ViewBox};
pub use transform::{invert, mul, Affine, TransformList, TransformOrigin, IDENTITY};

use exact_style_api::{AuthoredColor, COLOR_ROLES};

/// Pure authored SVG paint descriptor (zero kernel/theme state).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaintValue {
    None,
    CurrentColor,
    Color(AuthoredColor),
    Url(String),
    /// A colour role, platform colour, or wide-gamut colour outside sRGB lowering.
    UnsupportedColor,
}

impl PaintValue {
    /// Parse an SVG paint attribute (`none`, `currentColor`, `url(#id)`, or colour).
    pub fn parse(text: &str) -> Option<Self> {
        let s = text.trim();
        if s.eq_ignore_ascii_case("none") {
            return Some(Self::None);
        }
        if s.eq_ignore_ascii_case("currentcolor") {
            return Some(Self::CurrentColor);
        }
        if let Some(id) = parse_url_ref(s) {
            return Some(Self::Url(id.to_owned()));
        }
        Self::parse_color(s)
    }

    /// Parse a CSS colour for SVG lowering: fixed sRGB, `light-dark()`, or unsupported role/wide.
    pub fn parse_color(text: &str) -> Option<Self> {
        let s = text.trim();
        if let Some(c) = AuthoredColor::parse(s) {
            return Some(Self::Color(c));
        }
        if is_role_or_wide_color(s) {
            return Some(Self::UnsupportedColor);
        }
        None
    }
}

fn parse_url_ref(s: &str) -> Option<&str> {
    let rest = s.strip_prefix("url(").or_else(|| s.strip_prefix("URL("))?;
    let end = rest.find(')')?;
    let inner = rest[..end].trim();
    let unquoted = inner
        .strip_prefix('"')
        .and_then(|u| u.strip_suffix('"'))
        .or_else(|| inner.strip_prefix('\'').and_then(|u| u.strip_suffix('\'')))
        .unwrap_or(inner);
    unquoted.strip_prefix('#').filter(|id| !id.is_empty())
}

fn is_role_or_wide_color(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("-exact-platform-color(")
        || lower.starts_with("color(")
        || lower.starts_with("oklch(")
        || lower.starts_with("oklab(")
        || lower.starts_with("lab(")
        || lower.starts_with("lch(")
        || lower.starts_with("light-dark(")
    {
        return true;
    }
    COLOR_ROLES.iter().any(|r| {
        s.eq_ignore_ascii_case(r.name)
            || (!r.alias.is_empty() && s.eq_ignore_ascii_case(r.alias))
            || s.strip_prefix("-exact-").is_some_and(|rest| rest.eq_ignore_ascii_case(r.name))
    })
}

pub use exact_style_api::css::svg::{filter, length, DashArray, MarkerRef, Paint, PaintFallback, PaintOrder};
pub use length::{Length, Viewport};
pub use path::{parse_d, parse_d_motion, parse_d_whole, parse_points, Path, Seg};

pub mod refs;
pub mod scene;
pub mod server;
pub mod tree;

pub use scene::{Item, Kind, Scene, Shape, Transform};
pub use tree::{SvgArena, SvgNode, SvgOp, SvgTree};
