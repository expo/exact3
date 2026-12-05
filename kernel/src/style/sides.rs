//! CSS's one-to-four-value box shorthands: `padding`, `margin`, `inset`,
//! `border-width`, `border-style`, `border-color`, `scroll-padding`,
//! `scroll-margin` (CSS Box 4 §6, CSS Backgrounds 3 §4, CSS Position 3 §3.1,
//! CSS Scroll Snap 1 §6), `border-radius` (CSS Backgrounds 3 §5.1) and
//! Exact's `-exact-hit-slop`, spelled as `padding` is. The
//! compiler splits a literal, or a template at its text's white space, into
//! its four rows, as the browser expands the shorthand, and refuses another
//! computed list (LLP 1001 §1): no row splits one.

use super::{Dimension, StyleProps};
use crate::generated::StyleId;

pub use exact_style_api::css::sides::{elliptical, pick, values, FAMILIES};

impl StyleProps {
    /// The used top, right, bottom and left inset rows in horizontal writing.
    /// The source row accompanies each value for callers resolving font-relative lengths.
    pub fn inset_rows(
        &self,
        direction: impl FnOnce() -> super::Direction,
    ) -> [(StyleId, &Dimension); 4] {
        use StyleId::*;
        let mut rows = [
            (Top, &self.top),
            (Right, &self.right),
            (Bottom, &self.bottom),
            (Left, &self.left),
        ];
        let set = self.mask.union(self.written);
        if ![
            InsetBlockStart,
            InsetBlockEnd,
            InsetInlineStart,
            InsetInlineEnd,
        ]
        .into_iter()
        .any(|id| set.has(id))
        {
            return rows;
        }
        let mut logical = |side: usize, id, value| {
            if self.written.has(id) || (self.mask.has(id) && !self.written.has(rows[side].0)) {
                rows[side] = (id, value);
            }
        };
        logical(0, InsetBlockStart, &self.rare.inset_block_start);
        logical(2, InsetBlockEnd, &self.rare.inset_block_end);
        if set.has(InsetInlineStart) || set.has(InsetInlineEnd) {
            let (start, end) = if direction() == super::Direction::Rtl {
                (1, 3)
            } else {
                (3, 1)
            };
            logical(start, InsetInlineStart, &self.rare.inset_inline_start);
            logical(end, InsetInlineEnd, &self.rare.inset_inline_end);
        }
        rows
    }

    pub(super) fn taffy_insets(
        &self,
        direction: super::Direction,
        env: &super::Env,
    ) -> taffy::geometry::Rect<taffy::style::LengthPercentageAuto> {
        let [top, right, bottom, left] = self.inset_rows(|| direction).map(|(_, v)| v.to_lpa(env));
        taffy::geometry::Rect {
            top,
            right,
            bottom,
            left,
        }
    }

    /// How far past each side of its border box, in top, right, bottom,
    /// left order, the node takes a pointer (`-exact-hit-slop`): none on a box that clips its overflow, which clips its
    /// own slop as the browser clips the pseudo-element the web draws it
    /// with. A negative length a binding gave is none.
    pub fn hit_slop(&self, env: &super::Env) -> [f32; 4] {
        let r = &self.rare;
        let sides = [
            r.hit_slop_top.clone(),
            r.hit_slop_right.clone(),
            r.hit_slop_bottom.clone(),
            r.hit_slop_left.clone(),
        ];
        if self.overflow_x != super::Overflow::Visible
            || self.overflow_y != super::Overflow::Visible
        {
            return [0.0; 4];
        }
        sides.map(|d| d.at_basis(env, 0.0).max(0.0))
    }
}

/// Right to left, a box's padding and margin sides that only the platform's
/// sheet set mirror, as UIKit's own layouts do (a grouped row's inset past
/// its leading symbol is on its right), where its author wrote neither side
/// of the pair: Contract writes physical sides, and what an author wrote
/// stays where it was written. A side that names an edge (a safe area's, a
/// layout region's) stays on it. The web writes the same sides as CSS's
/// logical properties (`exact_web::css`).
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

impl Dimension {
    /// Whether it means the same on either side: not an edge's inset (a
    /// safe area's, a layout region's, a viewport segment's), nor a math
    /// tree, which can hold one.
    pub fn directionless(&self) -> bool {
        !matches!(
            self,
            Self::Env(..) | Self::Region(..) | Self::Segment(..) | Self::Compare(..)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_split_at_css_white_space_outside_parentheses() {
        assert_eq!(values(" 1px  2px\t3px "), ["1px", "2px", "3px"]);
        assert_eq!(values("8px calc(50% - 4px)"), ["8px", "calc(50% - 4px)"]);
        // CSS white space only: U+0085 and a no-break space are in a value.
        assert_eq!(values("1px\u{85}2px\u{a0}3px").len(), 1);
        assert_eq!(values("1px\r\n\u{c}2px"), ["1px", "2px"]);
        assert_eq!([0, 1, 2, 3].map(|i| pick(3, i)), [0, 1, 2, 1]);
        assert!(elliptical("10px / 20px") && elliptical("10px/20px"));
        assert!(!elliptical("calc(20px / 2) 0"));
    }
}
