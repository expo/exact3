#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout::*;

pub(crate) type U = LayoutUnit;
pub(crate) const Z: U = U::ZERO;
#[inline]
pub fn sides(
    values: [LengthValue; 4],
    basis: Option<U>,
    calc: &CalcTable,
) -> Result<LayoutSides, UnitDiagnostic> {
    let [top, right, bottom, left] = resolve_signed_edges(&values, basis, calc)?;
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
                | Display::GridLanes
                | Display::InlineGridLanes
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
        Display::Grid | Display::InlineGrid | Display::GridLanes | Display::InlineGridLanes => {
            Solver::Grid
        }
        Display::Table => Solver::Table,
        _ => Solver::Block,
    }
}
pub fn is_inline(s: &BoxStyle) -> bool {
    !positioned(s)
        && s.float == FloatSide::None
        && matches!(
            s.display,
            Display::Inline
                | Display::InlineBlock
                | Display::InlineGrid
                | Display::InlineGridLanes
                | Display::InlineFlex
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
    #[cold]
    #[inline(never)]
    fn apply_aspect_ratio(
        s: &BoxStyle,
        sp: &ConstraintSpace,
        edges: [U; 2],
        min: &mut [U; 2],
        max: &mut [U; 2],
        size: &mut [Option<U>; 2],
        definite: &mut [bool; 2],
        grows: &mut [bool; 2],
    ) -> Result<(), UnitDiagnostic> {
        let Some(r) = AspectRatio::preferred(s.aspect_ratio)? else {
            return Ok(());
        };
        let raw = |value: U, to: usize| {
            let e = if s.ratio_box_sizing() == BoxSizing::ContentBox {
                [0, 1].map(|a| edges[a] - s.gutter_extent(a))
            } else {
                [Z; 2]
            };
            r.transfer(value - e[1 - to], to == 0) + e[to]
        };
        let content_min = |a: usize| s.min_size[a] == LengthValue::Auto && !s.is_scroll_container();
        if let (None, Some(h), false) = (size[0], size[1], sp.ignore_own_size[0]) {
            size[0] = Some(raw(h, 0).min(max[0]).max(min[0]));
            definite[0] = definite[1];
            grows[0] = content_min(0);
        }
        if size[0].is_none() && size[1].is_none() {
            if !sp.ignore_own_bounds[0] && s.min_size[1] != LengthValue::Auto {
                min[0] = min[0].max(raw(min[1], 0).min(max[0]));
            }
            if !sp.ignore_own_bounds[0] && max[1] != U::MAX {
                max[0] = max[0].min(raw(max[1], 0).max(min[0]));
            }
        }
        if size[0].is_none() {
            if let Available::Definite(w) = sp.available[0] {
                size[0] = Some(w.min(max[0]).max(min[0]));
                definite[0] = true;
            }
        }
        if let (Some(w), None) = (size[0], size[1]) {
            size[1] = Some(raw(w, 1).min(max[1]).max(min[1]));
            definite[1] = definite[0];
            grows[1] = content_min(1);
        }
        Ok(())
    }

    #[inline(never)]
    pub fn new(
        s: &BoxStyle,
        sp: &ConstraintSpace,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let padding = sides(s.padding, sp.percent_basis[0], calc)?;
        let border = s.padding_edge_inset();
        let start = point(padding.left + border.left, padding.top + border.top);
        let edges = [
            start.x + padding.right + border.right,
            start.y + padding.bottom + border.bottom,
        ];
        let mut min = edges;
        let mut max = [U::MAX; 2];
        let mut size = [None; 2];
        for a in 0..2 {
            if !sp.ignore_own_bounds[a] {
                if s.min_size[a] != LengthValue::Auto && !s.min_size[a].is_zero_px() {
                    min[a] = resolve_length(s.min_size[a], sp.percent_basis[a], calc)?
                        .map_or(edges[a], |v| s.specified_border_size(v, a, edges[a]));
                }
                if s.max_size[a] != LengthValue::Auto {
                    max[a] = resolve_length(s.max_size[a], sp.percent_basis[a], calc)?
                        .map_or(U::MAX, |v| s.specified_border_size(v, a, edges[a]));
                }
            }
            size[a] = if let Some((fixed, _)) = sp.fixed[a] {
                Some(fixed)
            } else if sp.ignore_own_size[a] || s.size[a] == LengthValue::Auto {
                None
            } else {
                resolve_length(s.size[a], sp.percent_basis[a], calc)?.map(|v| {
                    s.specified_border_size(v, a, edges[a])
                        .min(max[a])
                        .max(min[a])
                })
            };
        }
        let mut definite = [0, 1].map(|a| size[a].is_some() && sp.fixed[a].is_none_or(|p| p.1 .0));
        let mut grows = [false; 2];
        if s.aspect_ratio.is_some() {
            Self::apply_aspect_ratio(
                s,
                sp,
                edges,
                &mut min,
                &mut max,
                &mut size,
                &mut definite,
                &mut grows,
            )?;
        } else if size[0].is_none() {
            if let Available::Definite(w) = sp.available[0] {
                size[0] = Some(w.min(max[0]).max(min[0]));
                definite[0] = true;
            }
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

impl crate::MeasuredBlockFrame {
    pub(crate) fn clear_float_run(&mut self, clear: ClearSide, dir: Direction) {
        let clear_left = clears(clear, true, dir);
        let clear_right = clears(clear, false, dir);
        if (clear_left && self.float_run[0] > Z) || (clear_right && self.float_run[1] > Z) {
            let sum = self.float_run[0] + self.float_run[1];
            self.intrinsics.max_content = self.intrinsics.max_content.max(sum);
            if clear_left {
                self.float_run[0] = Z;
            }
            if clear_right {
                self.float_run[1] = Z;
            }
            self.float_run_peak = if self.float_run == [Z; 2] && clear_left && clear_right {
                Z
            } else {
                self.float_run_peak.max(sum)
            };
        }
    }

    pub(crate) fn record_intrinsic_float(
        &mut self,
        ctx: &StepContext<'_>,
        n: NodeKey,
        v: MinMaxSizes,
    ) -> Result<U, UnitDiagnostic> {
        let (contribution, margins) = self.intrinsic_child_contribution(ctx, n, v)?;
        let style = ctx.tree.style(n);
        let min_outer = contribution.min_content + margins;
        let max_outer = contribution.max_content + margins;
        self.intrinsics.min_content = self.intrinsics.min_content.max(min_outer);
        let dir = ctx.tree.style(ctx.node).writing.direction;
        self.clear_float_run(style.clear, dir);
        let side = usize::from(!left(style.float, dir));
        self.float_run[side] = self.float_run[side] + max_outer;
        let sum = self.float_run[0] + self.float_run[1];
        self.intrinsics.max_content = self.intrinsics.max_content.max(sum);
        self.float_run_peak = self.float_run_peak.max(sum);
        Ok(self.float_run_peak)
    }

    pub(crate) fn intrinsic_child_contribution(
        &self,
        ctx: &StepContext<'_>,
        n: NodeKey,
        v: MinMaxSizes,
    ) -> Result<(MinMaxSizes, U), UnitDiagnostic> {
        let style = ctx.tree.style(n);
        let calc = ctx.tree.calc_table();
        let m = sides(style.margin, self.metrics.inner(0), calc)?;
        // A replaced leaf's answer already includes its CSS sizing.
        // Resolving the preferred width again loses the cyclic
        // maximum used in its min-content contribution.
        let contribution = if style.leaf_sizing.is_replaced() {
            v
        } else {
            let mut space = self.child_space(ctx, n);
            space.available = [Available::MaxContent; 2];
            let metrics = Metrics::new(style, &space, calc)?;
            metrics.inline_contribution(MinMaxSizes {
                min_content: v.min_content - metrics.edges[0],
                max_content: v.max_content - metrics.edges[0],
            })
        };
        Ok((contribution, m.left + m.right))
    }

    pub(crate) fn record_intrinsic_child(
        &mut self,
        ctx: &StepContext<'_>,
        n: NodeKey,
        v: MinMaxSizes,
    ) -> Result<(), UnitDiagnostic> {
        let style = ctx.tree.style(n);
        if style.float != FloatSide::None {
            let _ = self.record_intrinsic_float(ctx, n, v)?;
            return Ok(());
        }
        let (contribution, margins) = self.intrinsic_child_contribution(ctx, n, v)?;
        let min_outer = contribution.min_content + margins;
        let max_outer = contribution.max_content + margins;
        self.intrinsics.min_content = self.intrinsics.min_content.max(min_outer);
        let dir = ctx.tree.style(ctx.node).writing.direction;
        if separate(style) {
            self.clear_float_run(style.clear, dir);
            self.intrinsics.max_content = self
                .intrinsics
                .max_content
                .max(self.float_run[0] + self.float_run[1] + max_outer);
        } else {
            self.intrinsics.max_content = self
                .intrinsics
                .max_content
                .max(self.float_run[0] + self.float_run[1])
                .max(max_outer);
        }
        self.float_run = [Z; 2];
        self.float_run_peak = Z;
        Ok(())
    }
}

pub(crate) fn try_answer_empty_block(
    kind: &QuestionKind,
    ctx: &StepContext<'_>,
    budget: &mut Budget,
) -> Option<Result<FrameAnswer, LayoutRefusal>> {
    let (QuestionKind::Layout(sp) | QuestionKind::Measure(sp)) = kind else {
        return None;
    };
    if !sp.new_formatting_context
        || sp.fragmentainer.is_some()
        || sp.incoming_break.is_some()
        || sp.writing.mode != WritingMode::HorizontalTb
    {
        return None;
    }
    let s = ctx.tree.style(ctx.node);
    if s.display != Display::Block
        || s.aspect_ratio.is_some()
        || s.columns.is_some()
        || s.is_scroll_container()
        || !ctx.tree.children(ctx.node).is_empty()
        || !ctx.tree.text(ctx.node).is_empty()
    {
        return None;
    }
    budget.charge(1);
    let calc = ctx.tree.calc_table();
    let metrics = match Metrics::new(s, sp, calc) {
        Ok(m) => m,
        Err(e) => return Some(Err(e.into())),
    };
    let width = metrics.used(0, Z);
    let height = metrics.used(1, Z);
    let size = LayoutSize { width, height };
    let proof = if metrics.size[1].is_some_and(|h| h == height) && metrics.definite[1] {
        HeightProof::Definite
    } else {
        HeightProof::Measured
    };
    let id = ctx.arena.insert(Fragment {
        node: ctx.node,
        key: ctx.key.unwrap(),
        size,
        padding: metrics.padding,
        border: s.border,
        overflow: LayoutRect {
            width,
            height,
            ..Default::default()
        },
        bfc_block_offset: Some(
            sp.bfc_offset
                .map_or(sp.margin_strut.positive + sp.margin_strut.negative, |p| p.y),
        ),
        proof,
        provisional: ctx.provisional,
        ..Default::default()
    });
    Some(Ok(FrameAnswer::Layout(id)))
}
