//! CSS one-to-four-value box shorthands (pure authoring helpers; LLP 1210.000 D1).

use crate::StyleId;

/// The shorthands' rows, in top, right, bottom, left order, and
/// `border-radius`'s corners in top-left, top-right, bottom-right,
/// bottom-left order, which CSS fills from fewer values the same way.
pub const FAMILIES: [[StyleId; 4]; 10] = [
    [
        StyleId::PaddingTop,
        StyleId::PaddingRight,
        StyleId::PaddingBottom,
        StyleId::PaddingLeft,
    ],
    [
        StyleId::MarginTop,
        StyleId::MarginRight,
        StyleId::MarginBottom,
        StyleId::MarginLeft,
    ],
    [
        StyleId::BorderWidthTop,
        StyleId::BorderWidthRight,
        StyleId::BorderWidthBottom,
        StyleId::BorderWidthLeft,
    ],
    [
        StyleId::BorderStyleTop,
        StyleId::BorderStyleRight,
        StyleId::BorderStyleBottom,
        StyleId::BorderStyleLeft,
    ],
    [
        StyleId::BorderColorTop,
        StyleId::BorderColorRight,
        StyleId::BorderColorBottom,
        StyleId::BorderColorLeft,
    ],
    [StyleId::Top, StyleId::Right, StyleId::Bottom, StyleId::Left],
    [
        StyleId::ScrollPaddingTop,
        StyleId::ScrollPaddingRight,
        StyleId::ScrollPaddingBottom,
        StyleId::ScrollPaddingLeft,
    ],
    [
        StyleId::ScrollMarginTop,
        StyleId::ScrollMarginRight,
        StyleId::ScrollMarginBottom,
        StyleId::ScrollMarginLeft,
    ],
    [
        StyleId::BorderRadiusTopLeft,
        StyleId::BorderRadiusTopRight,
        StyleId::BorderRadiusBottomRight,
        StyleId::BorderRadiusBottomLeft,
    ],
    [
        StyleId::HitSlopTop,
        StyleId::HitSlopRight,
        StyleId::HitSlopBottom,
        StyleId::HitSlopLeft,
    ],
];

/// Split a shorthand value into its white-space-separated items (CSS
/// Syntax 3 §4.2: space, tab and the three newlines, never U+0085 or a
/// no-break space) outside parentheses, so `light-dark(#fff, #000)` and
/// `calc(50% - 4px)` are one value.
pub fn values(text: &str) -> Vec<&str> {
    let (mut values, mut depth, mut start) = (Vec::new(), 0usize, None);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ' ' | '\t' | '\n' | '\r' | '\u{c}' if depth == 0 => {
                if let Some(s) = start.take() {
                    values.push(&text[s..i]);
                }
                continue;
            }
            _ => {}
        }
        start.get_or_insert(i);
    }
    if let Some(s) = start {
        values.push(&text[s..]);
    }
    values
}

/// Which of `count` values (one to four) row `index` takes. CSS: top;
/// right = top; bottom = top; left = right.
pub fn pick(count: usize, index: usize) -> usize {
    match (count, index) {
        (0 | 1, _) => 0,
        (2, i) => i % 2,
        (3, 3) => 1,
        (_, i) => i,
    }
}

/// Whether `text` has a `/` outside parentheses: `border-radius`'s
/// elliptical form (`10px / 20px`, `10px/20px`), which no row holds. One
/// inside a function (`calc(10px / 2)`) is the function's.
pub fn elliptical(text: &str) -> bool {
    let mut depth = 0usize;
    text.chars().any(|c| {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        c == '/' && depth == 0
    })
}

use super::{Dimension, StyleProps};

impl StyleProps {
    /// The used top, right, bottom and left inset rows in horizontal writing.
    /// The source row accompanies each value for callers resolving font-relative lengths.
    pub fn inset_rows(
        &self,
        direction: impl FnOnce() -> crate::Direction,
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
            let (start, end) = if direction() == crate::Direction::Rtl {
                (1, 3)
            } else {
                (3, 1)
            };
            logical(start, InsetInlineStart, &self.rare.inset_inline_start);
            logical(end, InsetInlineEnd, &self.rare.inset_inline_end);
        }
        rows
    }
}

impl StyleProps {
    pub fn hit_slop(&self, env: &super::Env) -> [f32; 4] {
        let r = &self.rare;
        let sides = [
            r.hit_slop_top.clone(),
            r.hit_slop_right.clone(),
            r.hit_slop_bottom.clone(),
            r.hit_slop_left.clone(),
        ];
        if self.overflow_x != crate::Overflow::Visible
            || self.overflow_y != crate::Overflow::Visible
        {
            return [0.0; 4];
        }
        sides.map(|d| d.at_basis(env, 0.0).max(0.0))
    }
}

impl Dimension {
    pub fn directionless(&self) -> bool {
        !matches!(
            self,
            Self::Env(..) | Self::Region(..) | Self::Segment(..) | Self::Compare(..)
        )
    }
}
