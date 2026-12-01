//! An unwrapped column with an independently determined width and natural
//! height offers the same space to each item wherever it appears in the list.
use crate::geometry::*;
use exact_layout::*;

pub(crate) fn column(c: &Container, s: &BoxStyle) -> bool {
    s.writing.mode == WritingMode::HorizontalTb
        && s.flex_direction == FlexDirection::Column
        && s.flex_wrap == FlexWrap::Nowrap
        && c.definite[0]
        && c.inner[1].is_none()
        && c.metrics.max[1].is_none()
        && c.metrics.min[1] == c.metrics.edges[1]
        && c.ratio_axis.is_none()
        && !c.reverse[0]
        && !c.reverse[1]
        && !s.is_scroll_container()
        && matches!(
            s.justify_content,
            JustifyContent::Normal | JustifyContent::Start | JustifyContent::FlexStart
        )
}

pub(crate) fn item(s: &BoxStyle, parent: &BoxStyle) -> bool {
    matches!(s.display, Display::Block | Display::Flex | Display::Grid)
        && s.position == Position::Static
        && s.order == 0
        && s.flex_grow == 0.
        && s.writing == parent.writing
        && s.margin == [LengthValue::Px(0.); 4]
        && align(parent, s) != AlignItems::Baseline
}

/// With each child's visual overflow inside its own vertical band and the
/// column's inline extent, the border box is also the column's overflow.
pub(crate) fn contained(f: &Fragment, s: &BoxStyle, x: U, c: &Container) -> bool {
    let r = f.overflow_for_parent(s);
    let left = c.metrics.padding.left + c.metrics.border.left;
    f.out_of_flow.is_empty()
        && f.provisional.is_none()
        && f.proof != HeightProof::Unproved
        && r.y >= ZERO
        && i64::from(r.y.raw()) + i64::from(r.height.raw()) <= i64::from(f.size.height.raw())
        && i64::from(x.raw()) + i64::from(r.x.raw()) >= i64::from(left.raw())
        && i64::from(x.raw()) + i64::from(r.x.raw()) + i64::from(r.width.raw())
            <= i64::from(left.raw()) + i64::from(c.inner[0].unwrap().raw())
}

pub(crate) struct Resume {
    old: ChildList,
    first: usize,
    end: usize,
    /// Within the edited range, an existing fragment or a newly solved item.
    rows: Vec<Option<PlacedChild>>,
    placed: Vec<PlacedChild>,
    solved_index: usize,
    cursor: i64,
}

impl Resume {
    pub fn new(ctx: ChildResume<'_>, space: &ConstraintSpace) -> Option<Self> {
        let parent = ctx.tree.style(ctx.node);
        let c = Container::new(parent, space, ctx.tree.calc_table()).ok()?;
        if !column(&c, parent) || rendered_text(ctx.tree, ctx.node) {
            return None;
        }
        let old = ctx.children;
        let children = ctx.tree.children(ctx.node);
        if ctx.first > old.len() {
            return None;
        }
        let end = if children.len() == old.len() {
            ctx.end
        } else {
            children.len()
        };
        let top = c.metrics.padding.top + c.metrics.border.top;
        let cursor = ctx.first.checked_sub(1).map_or(i64::from(top.raw()), |i| {
            let p = old.get(i).unwrap();
            let f = ctx.arena.get(p.fragment);
            i64::from(p.offset.y.raw()) + i64::from(f.size.height.raw()) + i64::from(c.gap[1].raw())
        });
        Some(Self {
            old,
            first: ctx.first,
            end,
            rows: Vec::new(),
            placed: Vec::new(),
            solved_index: 0,
            cursor,
        })
    }

    /// Check one edited slot. Only a row whose observed inputs changed enters
    /// the ordinary flex sizing pass.
    pub fn check(
        &mut self,
        ctx: &StepContext<'_>,
        c: &Container,
        solve: &mut std::collections::VecDeque<NodeKey>,
    ) -> Option<bool> {
        let i = self.first + self.rows.len();
        if i == self.end {
            return Some(true);
        }
        let key = ctx.tree.children(ctx.node)[i];
        let s = ctx.tree.style(key);
        let parent = ctx.tree.style(ctx.node);
        if !item(s, parent) {
            return None;
        }
        let mut kept = None;
        if let Some(fragment) = ctx.previous_child(key) {
            let f = ctx.arena.get(fragment);
            let free = i64::from(c.inner[0]?.raw()) - i64::from(f.size.width.raw());
            let x = unit(
                i64::from(c.metrics.padding.left.raw())
                    + i64::from(c.metrics.border.left.raw())
                    + crate::alignment::cross_offset(align(parent, s), false, free),
            );
            if !contained(&f, s, x, c) {
                return None;
            }
            kept = Some(PlacedChild {
                offset: LayoutPoint { x, y: ZERO },
                fragment,
            });
        } else {
            solve.push_back(key);
        }
        self.rows.push(kept);
        Some(false)
    }

    /// Place one row, stopping at the first untouched tail whose offset stands.
    pub fn place(
        &mut self,
        ctx: &StepContext<'_>,
        c: &Container,
        solved: &[PlacedChild],
    ) -> Option<bool> {
        let i = self.first + self.placed.len();
        if i == ctx.tree.children(ctx.node).len() {
            return Some(true);
        }
        let kept = if i >= self.end {
            let p = self.old.get(i)?;
            if self.cursor == i64::from(p.offset.y.raw()) {
                return Some(true);
            }
            *p
        } else if let Some(p) = self.rows[i - self.first] {
            p
        } else {
            let p = *solved.get(self.solved_index)?;
            self.solved_index += 1;
            p
        };
        let f = ctx.arena.get(kept.fragment);
        let offset = LayoutPoint {
            y: U::from_raw(i32::try_from(self.cursor).ok()?),
            ..kept.offset
        };
        self.placed.push(PlacedChild { offset, ..kept });
        self.cursor += i64::from(f.size.height.raw()) + i64::from(c.gap[1].raw());
        Some(false)
    }

    pub fn finish(self, ctx: &StepContext<'_>, c: &Container) -> Option<(ChildList, U, Baselines)> {
        let top = c.metrics.padding.top + c.metrics.border.top;
        let old = &self.old;
        let len = ctx.tree.children(ctx.node).len();
        let children = if old.len() == len {
            old.with_updates((self.first..).zip(self.placed))
        } else {
            old.with_suffix(self.first, self.placed)
        };
        let mut baselines = Baselines::default();
        let mut height = ZERO;
        if let Some(first) = children.get(0) {
            let f = ctx.arena.get(first.fragment);
            baselines.first = Some(first.offset.y + f.baselines.first.unwrap_or(f.size.height));
            let last = children.get(len - 1)?;
            let f = ctx.arena.get(last.fragment);
            baselines.last = Some(last.offset.y + f.baselines.last.unwrap_or(f.size.height));
            let bottom = i64::from(last.offset.y.raw()) + i64::from(f.size.height.raw());
            // At saturation, line distribution and overflow need the full sum.
            i32::try_from(bottom + i64::from(c.metrics.edges[1].raw())).ok()?;
            height = U::from_raw(i32::try_from(bottom - i64::from(top.raw())).ok()?);
        }
        Some((children, height, baselines))
    }
}
