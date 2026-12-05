//! CSS viewport lengths (re-exported from `exact-style-api`; LLP 1210.000 D1).
use super::Dimension;

pub use exact_style_api::css::viewport::ViewportUnit;

pub(super) fn parse(text: &str) -> Option<Dimension> {
    exact_style_api::css::viewport::parse_unit(text).map(|(unit, n)| Dimension::Viewport(unit, n))
}
