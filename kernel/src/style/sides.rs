use super::{Dimension, DimensionTaffyExt, StyleProps};
use crate::generated::StyleId;
pub use exact_style_api::css::sides::{elliptical, pick, values, FAMILIES};

pub(super) fn taffy_insets(
    style: &StyleProps,
    direction: super::Direction,
    env: &super::Env,
) -> taffy::geometry::Rect<taffy::style::LengthPercentageAuto> {
    let [top, right, bottom, left] = style.inset_rows(|| direction).map(|(_, v)| v.to_lpa(env));
    taffy::geometry::Rect {
        top,
        right,
        bottom,
        left,
    }
}

pub(crate) fn mirror_unsaid(style: &StyleProps, s: &mut taffy::style::Style) {
    let mirrors = |left: StyleId, right: StyleId, sides: [&Dimension; 2]| {
        !style.written.has(left)
            && !style.written.has(right)
            && sides.iter().all(|d| d.directionless())
    };
    if mirrors(
        StyleId::PaddingLeft,
        StyleId::PaddingRight,
        [&style.padding_left, &style.padding_right],
    ) {
        std::mem::swap(&mut s.padding.left, &mut s.padding.right);
    }
    if mirrors(
        StyleId::MarginLeft,
        StyleId::MarginRight,
        [&style.margin_left, &style.margin_right],
    ) {
        std::mem::swap(&mut s.margin.left, &mut s.margin.right);
    }
}
