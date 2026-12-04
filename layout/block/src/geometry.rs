#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout::*;

pub(crate) type U = LayoutUnit;
pub(crate) const Z: U = U::ZERO;
pub fn sides(
    values: [LengthValue; 4],
    basis: Option<U>,
    calc: &CalcTable,
) -> Result<LayoutSides, UnitDiagnostic> {
    let [top, right, bottom, left] =
        resolve_lengths(values, [basis; 4], calc)?.map(|v| v.unwrap_or(Z));
    Ok(LayoutSides {
        top,
        right,
        bottom,
        left,
    })
}
pub(crate) fn join(a: MarginStrut, b: MarginStrut) -> MarginStrut {
    MarginStrut {
        positive: a.positive.max(b.positive),
        negative: a.negative.min(b.negative),
    }
}
pub(crate) fn margin(a: MarginStrut, b: U) -> MarginStrut {
    join(
        a,
        MarginStrut {
            positive: b.max(Z),
            negative: b.min(Z),
        },
    )
}
pub(crate) fn sum(s: MarginStrut) -> U {
    s.positive + s.negative
}
pub fn positioned(s: &BoxStyle) -> bool {
    matches!(s.position, Position::Absolute | Position::Fixed)
}
pub(crate) fn separate(s: &BoxStyle) -> bool {
    positioned(s)
        || s.float != FloatSide::None
        // CSS Box Alignment 3 §5.1: a block container with content
        // alignment establishes an independent formatting context.
        || s.align_content != AlignContent::Normal
        || matches!(
            s.display,
            Display::Flex
                | Display::InlineFlex
                | Display::Grid
                | Display::InlineGrid
                | Display::InlineBlock
                | Display::Table
                | Display::TableCell
        )
        || s.is_scroll_container()
        || s.establishes_columns()
}
pub fn solver(s: &BoxStyle) -> Solver {
    match s.display {
        Display::Flex | Display::InlineFlex => Solver::Flex,
        Display::Grid | Display::InlineGrid => Solver::Grid,
        Display::Table => Solver::Table,
        _ => Solver::Block,
    }
}
pub fn is_inline(s: &BoxStyle) -> bool {
    !positioned(s)
        && s.float == FloatSide::None
        && matches!(
            s.display,
            Display::Inline | Display::InlineBlock | Display::InlineGrid | Display::InlineFlex
        )
}
pub(crate) fn point(x: U, y: U) -> LayoutPoint {
    LayoutPoint { x, y }
}
pub(crate) fn translate(p: LayoutPoint, d: LayoutPoint) -> LayoutPoint {
    point(p.x + d.x, p.y + d.y)
}
pub(crate) fn left(side: FloatSide, dir: Direction) -> bool {
    matches!(
        (side, dir),
        (FloatSide::Left, _)
            | (FloatSide::InlineStart, Direction::Ltr)
            | (FloatSide::InlineEnd, Direction::Rtl)
    )
}
pub(crate) fn clears(clear: ClearSide, on_left: bool, dir: Direction) -> bool {
    match clear {
        ClearSide::None => false,
        ClearSide::Both => true,
        ClearSide::Left => on_left,
        ClearSide::Right => !on_left,
        ClearSide::InlineStart => on_left == (dir == Direction::Ltr),
        ClearSide::InlineEnd => on_left == (dir == Direction::Rtl),
    }
}
#[derive(Default)]
pub struct Metrics {
    pub padding: LayoutSides,
    pub start: LayoutPoint,
    pub edges: [U; 2],
    pub size: [Option<U>; 2],
    pub definite: [bool; 2],
    pub min: [U; 2],
    max: [U; 2],
    /// An axis whose size the ratio derived and whose automatic minimum is
    /// the content (css-sizing-4 §5.2): it grows to taller or wider content.
    pub grows: [bool; 2],
}
impl Metrics {
    /// The border-box block bounds resolved in this layout offer.
    pub(crate) fn block_bounds(&self) -> [U; 2] {
        [self.min[1], self.max[1]]
    }
    pub(crate) fn column_content(width: U) -> Self {
        Self {
            size: [Some(width), None],
            definite: [true, false],
            max: [U::MAX; 2],
            ..Self::default()
        }
    }
    pub fn new(
        s: &BoxStyle,
        sp: &ConstraintSpace,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let ratio = AspectRatio::preferred(s.aspect_ratio)?;
        let padding = sides(s.padding, sp.percent_basis[0], calc)?;
        let border = s.padding_edge_inset();
        let start = point(padding.left + border.left, padding.top + border.top);
        let edges = [
            start.x + padding.right + border.right,
            start.y + padding.bottom + border.bottom,
        ];
        let border_box = |v, axis: usize| {
            Ok(resolve_length(v, sp.percent_basis[axis], calc)?
                .map(|v| s.specified_border_size(v, axis, edges[axis])))
        };
        let mut min = [Z; 2];
        let mut max = [U::MAX; 2];
        let mut size = [None; 2];
        for a in 0..2 {
            min[a] = edges[a];
            if !sp.ignore_own_bounds[a] {
                min[a] = border_box(s.min_size[a], a)?.unwrap_or(edges[a]);
                max[a] = border_box(s.max_size[a], a)?.unwrap_or(U::MAX);
            }
            size[a] = if let Some((fixed, _)) = sp.fixed[a] {
                Some(fixed)
            } else if sp.ignore_own_size[a] {
                None
            } else {
                border_box(s.size[a], a)?.map(|v| v.min(max[a]).max(min[a]))
            };
        }
        let raw = |value: U, to: usize, ratio: AspectRatio| {
            let e = if s.ratio_box_sizing() == BoxSizing::ContentBox {
                [0, 1].map(|a| edges[a] - s.gutter_extent(a))
            } else {
                [Z; 2]
            };
            ratio.transfer(value - e[1 - to], to == 0) + e[to]
        };
        let content_min = |a: usize| s.min_size[a] == LengthValue::Auto && !s.is_scroll_container();
        let mut definite = [0, 1].map(|a| size[a].is_some() && sp.fixed[a].is_none_or(|p| p.1 .0));
        let mut grows = [false; 2];
        if let (None, Some(h), Some(r), false) = (size[0], size[1], ratio, sp.ignore_own_size[0]) {
            size[0] = Some(raw(h, 0, r).min(max[0]).max(min[0]));
            definite[0] = definite[1];
            grows[0] = content_min(0);
        }
        if let (None, None, Some(r)) = (size[0], size[1], ratio) {
            // Transferred limits (css-sizing-4 §5.3): the block axis's limits,
            // through the ratio, bound a width that the ratio turns into height.
            if !sp.ignore_own_bounds[0] && s.min_size[1] != LengthValue::Auto {
                min[0] = min[0].max(raw(min[1], 0, r).min(max[0]));
            }
            if !sp.ignore_own_bounds[0] && max[1] != U::MAX {
                max[0] = max[0].min(raw(max[1], 0, r).max(min[0]));
            }
        }
        if size[0].is_none() {
            if let Available::Definite(w) = sp.available[0] {
                size[0] = Some(w.min(max[0]).max(min[0]));
                definite[0] = true;
            }
        }
        if let (Some(w), None, Some(r)) = (size[0], size[1], ratio) {
            size[1] = Some(raw(w, 1, r).min(max[1]).max(min[1]));
            definite[1] = definite[0];
            grows[1] = content_min(1);
        }
        Ok(Self {
            padding,
            start,
            edges,
            size,
            definite,
            min,
            max,
            grows,
        })
    }
    pub fn clamp(&self, axis: usize, border: U) -> U {
        border.min(self.max[axis]).max(self.min[axis])
    }
    fn natural(&self, axis: usize, content: U) -> U {
        (content + self.edges[axis])
            .min(self.max[axis])
            .max(self.min[axis])
    }
    pub fn used(&self, axis: usize, content: U) -> U {
        let natural = self.natural(axis, content);
        match self.size[axis] {
            Some(size) if self.grows[axis] => size.max(natural),
            Some(size) => size,
            None => natural,
        }
    }
    pub fn inline_contribution(&self, content: MinMaxSizes) -> MinMaxSizes {
        let min_content = self.used(0, content.min_content);
        let max_content = if self.size[0].is_some() {
            min_content
        } else {
            self.used(0, content.max_content)
        };
        MinMaxSizes {
            min_content,
            max_content,
        }
    }
    pub fn inner(&self, axis: usize) -> Option<U> {
        self.size[axis].map(|n| (n - self.edges[axis]).max(Z))
    }
    pub fn can_collapse_end(&self) -> bool {
        self.edges[1] == self.start.y && self.size[1].is_none()
    }
    pub fn empty(&self) -> bool {
        self.edges[1] == Z && self.used(1, Z) == Z
    }
}
