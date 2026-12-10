//! Sizing and placement of an absolutely positioned box within the padding
//! box of its containing block (CSS Position 3 §4). Block and flex step it;
//! it is solver support, not part of the layout interface.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout::*;

type U = LayoutUnit;
const Z: U = U::ZERO;
const SIDES: [[usize; 2]; 2] = [[3, 1], [0, 2]];

enum Stage {
    Start,
    Shrink,
    Place,
}

pub struct PositionedBox {
    entry: OutOfFlow,
    solver: Solver,
    space: ConstraintSpace,
    insets: [Option<U>; 4],
    margin: LayoutSides,
    containing: PositioningContainer,
    inline: usize,
    stage: Stage,
    /// A development seed: the static position is resolved as its exporter
    /// would have to, knowing no containing block.
    #[cfg(debug_assertions)]
    exporter_resolves: bool,
}

pub enum PositionedStep {
    Ask(Question),
    Place(FragmentId, LayoutPoint),
}

impl PositionedBox {
    pub fn new(
        entry: OutOfFlow,
        solver: Solver,
        containing: PositioningContainer,
        env: EnvRevision,
        tree: &dyn LayoutTree,
    ) -> Result<Self, UnitDiagnostic> {
        Self::new_with_clearance(entry, solver, containing, LayoutSides::default(), env, tree)
    }

    pub fn new_with_clearance(
        entry: OutOfFlow,
        solver: Solver,
        containing: PositioningContainer,
        clearance: LayoutSides,
        env: EnvRevision,
        tree: &dyn LayoutTree,
    ) -> Result<Self, UnitDiagnostic> {
        let containing = entry.containing_block.unwrap_or(containing);
        let rect = containing.padding_box;
        let bounds = [rect.width, rect.height];
        let s = tree.style(entry.node);
        let inline = usize::from(s.writing.mode != WritingMode::HorizontalTb);
        let basis = [bounds[inline], bounds[1 - inline]];
        let calc = tree.calc_table();
        let mut insets = resolve_lengths(
            s.inset,
            [
                Some(rect.height),
                Some(rect.width),
                Some(rect.height),
                Some(rect.width),
            ],
            calc,
        )?;
        let credit = s.inset_credit;
        if credit != 0 {
            let cl = [
                clearance.top,
                clearance.right,
                clearance.bottom,
                clearance.left,
            ];
            for i in 0..4 {
                if (credit & (1 << i)) != 0 && cl[i] > Z {
                    if let Some(v) = insets[i].as_mut() {
                        *v = (*v - cl[i]).max(Z);
                    }
                }
            }
        }
        let margin = physical_sides(
            resolve_lengths(s.margin, [Some(basis[0]); 4], calc)?.map(Option::unwrap_or_default),
        );
        let mut space = ConstraintSpace {
            available: basis.map(Available::Definite),
            percent_basis: basis.map(Some),
            new_formatting_context: true,
            env,
            writing: s.writing,
            ..Default::default()
        };
        let m = [margin.top, margin.right, margin.bottom, margin.left];
        for axis in 0..2 {
            let physical = axis ^ inline;
            let [lo, hi] = SIDES[physical];
            if let (LengthValue::Auto, Some(start), Some(end)) =
                (s.size[axis], insets[lo], insets[hi])
            {
                let fill = (bounds[physical] - start - end - m[lo] - m[hi]).max(Z);
                space.available[axis] = Available::Definite(fill);
                // A replaced box's automatic size is its natural size; only a
                // non-replaced box stretches between the insets (CSS Position 3 §5.1).
                if axis == 1 && !s.leaf_sizing.is_replaced() {
                    let padding = resolve_lengths(s.padding, [Some(basis[0]); 4], calc)?;
                    let b = s.padding_edge_inset();
                    let border = [b.top, b.right, b.bottom, b.left];
                    let edges = padding[lo].unwrap_or_default()
                        + padding[hi].unwrap_or_default()
                        + border[lo]
                        + border[hi];
                    let limit = |length| {
                        resolve_length(length, Some(basis[axis]), calc).map(|limit| {
                            limit.map(|length| s.specified_border_size(length, axis, edges))
                        })
                    };
                    let min = limit(s.min_size[axis])?.unwrap_or(edges);
                    let max = limit(s.max_size[axis])?.unwrap_or(U::MAX);
                    space.fixed[axis] = Some((fill.min(max).max(min), Definite(true)));
                }
            }
        }
        Ok(Self {
            entry,
            solver,
            space,
            insets,
            margin,
            containing,
            inline,
            stage: Stage::Start,
            #[cfg(debug_assertions)]
            exporter_resolves: false,
        })
    }

    /// Resolves the static position without this containing block (a seed):
    /// in an unbounded space that runs the exporter's way, which is all an
    /// exporter can assume.
    #[cfg(debug_assertions)]
    pub(crate) fn resolving_in_the_exporter(mut self) -> Self {
        self.exporter_resolves = true;
        self
    }

    /// The box a static position is resolved in: the containing block.
    #[inline(always)]
    fn static_container(&self) -> PositioningContainer {
        #[cfg(debug_assertions)]
        if self.exporter_resolves {
            let far = U::from_raw(1 << 28);
            let at = self.entry.static_position;
            let size = self.entry.static_rect.map(|r| r.size).unwrap_or_default();
            return PositioningContainer {
                padding_box: LayoutRect {
                    x: at.x - far,
                    y: at.y - far,
                    width: far + far + size.width,
                    height: far + far + size.height,
                },
                writing: self.entry.static_writing,
            };
        }
        self.containing
    }

    fn offset(&self, axis: usize, extent: U, style: &BoxStyle) -> U {
        let r = self.containing.padding_box;
        let m = self.margin;
        let (origin, bound, ms, me) = if axis == 0 {
            (r.x, r.width, m.left, m.right)
        } else {
            (r.y, r.height, m.top, m.bottom)
        };
        let [start, end] = SIDES[axis];
        match (self.insets[start], self.insets[end]) {
            (Some(lo), Some(hi)) => {
                let spare = bound - lo - hi - extent - ms - me;
                let reverse = self.containing.writing.reversed_physical_axes()[axis];
                let block =
                    axis == usize::from(self.containing.writing.mode == WritingMode::HorizontalTb);
                let shift = match (style.margin[start], style.margin[end]) {
                    (LengthValue::Auto, LengthValue::Auto) if block || spare >= Z => {
                        U::from_raw(spare.raw() / 2)
                    }
                    (LengthValue::Auto, LengthValue::Auto) if !reverse => Z,
                    (LengthValue::Auto, _) => spare,
                    (_, LengthValue::Auto) => Z,
                    _ if reverse => spare,
                    _ => Z,
                };
                origin + lo + ms + shift
            }
            (Some(lo), None) => origin + lo + ms,
            (None, Some(hi)) => origin + bound - hi - extent - me,
            (None, None) => self
                .entry
                .static_offset(axis, extent, m, self.static_container()),
        }
    }

    fn inline_offer(&self) -> U {
        let [lo, hi] = SIDES[self.inline];
        let r = self.containing.padding_box;
        let origin = [r.x, r.y][self.inline];
        let bound = [r.width, r.height][self.inline];
        let m = self.margin;
        let margins = [m.left + m.right, m.top + m.bottom][self.inline];
        (match (self.insets[lo], self.insets[hi]) {
            (None, None) => self.entry.static_offer(self.inline, origin, bound),
            (lo, hi) => bound - lo.unwrap_or(Z) - hi.unwrap_or(Z),
        }) - margins
    }

    pub fn step(&mut self, ctx: &StepContext<'_>) -> PositionedStep {
        let node = self.entry.node;
        let style = ctx.tree.style(node);
        let [lo, hi] = SIDES[self.inline];
        let question = match self.stage {
            Stage::Start
                if style.size[0] == LengthValue::Auto
                    && !style.leaf_sizing.is_replaced()
                    && (self.insets[lo].is_none() || self.insets[hi].is_none()) =>
            {
                self.stage = Stage::Shrink;
                QuestionKind::Intrinsic(IntrinsicInput {
                    writing: self.space.writing,
                    epoch: ctx.tree.epoch(node),
                    env: self.space.env,
                    percent_basis: self
                        .space
                        .normalize_for(ctx.tree.deps(node), ctx.tree.hints(node))
                        .percent_basis,
                    definite_block: self.space.fixed[1].filter(|v| v.1 .0).map(|v| v.0),
                    ..Default::default()
                })
            }
            Stage::Shrink => {
                let FrameAnswer::Intrinsic(v) = ctx.child.unwrap().unwrap() else {
                    unreachable!("positioned intrinsic question returns inline sizes")
                };
                let offer = self.inline_offer();
                self.space.available[0] =
                    Available::Definite(v.max_content.min(offer).max(v.min_content));
                self.stage = Stage::Place;
                QuestionKind::Layout(self.space.clone())
            }
            Stage::Start => {
                if style.leaf_sizing.is_replaced() && style.size[0] == LengthValue::Auto {
                    // The leaf uses its natural dimensions when present and
                    // this offer when only a ratio supplies its size.
                    self.space.available[0] = Available::Definite(self.inline_offer().max(Z));
                }
                self.stage = Stage::Place;
                QuestionKind::Layout(self.space.clone())
            }
            Stage::Place => {
                let FrameAnswer::Layout(id) = ctx.child.unwrap().unwrap() else {
                    unreachable!("positioned layout returns a fragment")
                };
                let size = ctx.arena.with(id, |f| f.size);
                return PositionedStep::Place(
                    id,
                    LayoutPoint {
                        x: self.offset(0, size.width, style),
                        y: self.offset(1, size.height, style),
                    },
                );
            }
        };
        PositionedStep::Ask(Question {
            node,
            solver: self.solver,
            kind: question,
        })
    }
}

fn physical_sides([top, right, bottom, left]: [U; 4]) -> LayoutSides {
    LayoutSides {
        top,
        right,
        bottom,
        left,
    }
}

#[cfg(debug_assertions)]
impl super::MeasuredBlockFrame {
    /// The static position this development frame resolves with a rule of
    /// its resolution left out (a seed): a safe start read as the
    /// rectangle's start edge, the rectangle read from the physical left,
    /// as a left-to-right exporter states it, or a safely centred box whose
    /// static midpoint lies outside the containing block moved past the
    /// midpoint by its distance from the nearer edge, as a space measured
    /// through that edge places it.
    pub(crate) fn seeded_static_entry(
        &self,
        mut e: OutOfFlow,
        cb: PositioningContainer,
    ) -> OutOfFlow {
        use StaticAlignment::{Far, Near, SafeSpaceCenter, SafeSpaceStart};
        let reversed = e.static_writing.reversed_physical_axes();
        if !self.applies(super::BlockRule::CentredSpaceInContainingBlock) {
            let (origin, bound) = (cb.padding_box.x, cb.padding_box.width);
            if let Some(r) = e.static_rect.filter(|r| r.align[0] == SafeSpaceCenter) {
                let half = U::from_raw(r.size.width.raw() / 2);
                let from_start = if reversed[0] {
                    r.size.width - half
                } else {
                    half
                };
                let point = e.static_position.x + from_start;
                let reach = (point - origin).min(origin + bound - point);
                if reach < Z {
                    e.static_position.x = if cb.writing.reversed_physical_axes()[0] {
                        e.static_position.x + reach
                    } else {
                        e.static_position.x - reach
                    };
                }
            }
        }
        let Some(rect) = &mut e.static_rect else {
            return e;
        };
        if !self.applies(super::BlockRule::SafeStartHeld) {
            for axis in 0..2 {
                if rect.align[axis] == SafeSpaceStart {
                    rect.align[axis] = if reversed[axis] { Far } else { Near };
                }
            }
        }
        if !self.applies(super::BlockRule::StaticRectangleFromItsStart)
            && e.static_writing.direction == Direction::Rtl
        {
            e.static_writing.direction = Direction::Ltr;
            if rect.align[0] == Far {
                rect.align[0] = Near;
            }
        }
        e
    }
}
