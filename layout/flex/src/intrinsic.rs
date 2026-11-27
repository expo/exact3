//! Intrinsic inline contributions are separate resumable questions (§9.9).
use crate::fast_path::{in_flow, Children};
use crate::geometry::*;
use crate::item::{child_answer, intrinsic_input, Item};
use exact_layout::*;

pub(crate) struct Intrinsic {
    input: IntrinsicInput,
    c: Container,
    children: Children,
    pending: Option<Item>,
    sums: [LayoutSum; 2],
    count: usize,
    measuring_columns: bool,
}

impl Intrinsic {
    pub fn new(
        node: NodeKey,
        input: IntrinsicInput,
        ctx: &StepContext<'_>,
    ) -> Result<Self, UnitDiagnostic> {
        let mut space = ConstraintSpace {
            percent_basis: input.percent_basis,
            writing: input.writing,
            env: input.env,
            ignore_own_size: [true, false],
            ..Default::default()
        };
        space.fixed[1] = input.definite_block.map(|v| (v, Definite(true)));
        Ok(Self {
            input,
            c: Container::new(ctx.tree.style(node), &space, ctx.tree.calc_table())?,
            children: Children::new(node),
            pending: None,
            sums: [LayoutSum::ZERO; 2],
            count: 0,
            measuring_columns: false,
        })
    }
    fn accumulate(
        &mut self,
        mut item: Item,
        s: &BoxStyle,
        parent: &BoxStyle,
        sizes: MinMaxSizes,
        replaced: bool,
    ) {
        let c = self.c;
        let a = item.swap;
        let basis = item.base.map(|v| v + item.metrics.edges[a]);
        if c.main == 0 {
            item.supply_content(s, sizes.min_content, sizes.max_content, replaced);
        }
        for (i, contribution) in [sizes.min_content, sizes.max_content]
            .into_iter()
            .enumerate()
        {
            let mut value = contribution.max(item.metrics.size[a].unwrap_or(ZERO));
            if c.main == 0 {
                if let Some(base) = basis {
                    if s.flex_grow == 0. && (i == 1 || parent.flex_wrap == FlexWrap::Nowrap) {
                        value = value.min(base);
                    }
                    if s.flex_shrink == 0. {
                        value = value.max(base);
                    }
                }
            } else if let Some(v) = item.metrics.size[a] {
                value = v;
            }
            let mut border = item.metrics.clamp(a, value);
            if c.main == 0 {
                border = border.max(item.minimum.unwrap_or(ZERO) + item.metrics.edges[a]);
            }
            let outer = i64::from(border.raw()) + item.margin_sum(c, 0);
            let sum = c.main == 0 && (i == 1 || parent.flex_wrap == FlexWrap::Nowrap);
            self.sums[i] = LayoutSum::from_raw(if sum {
                self.sums[i].raw()
                    + outer
                    + if self.count > 0 {
                        i64::from(c.gap[0].raw())
                    } else {
                        0
                    }
            } else {
                self.sums[i].raw().max(outer)
            });
        }
        self.count += 1;
    }
    pub fn step(&mut self, ctx: &StepContext<'_>, classify: crate::ReplacedItem) -> FrameStep {
        let parent = ctx.tree.style(ctx.node);
        if let Some(item) = self.pending.take() {
            let s = ctx.tree.style(item.node);
            let sizes = match child_answer(ctx) {
                FrameAnswer::Intrinsic(v) => v,
                FrameAnswer::Layout(id) => {
                    let n = dimensions(ctx.arena.get(id).size, self.c.writing)[0];
                    MinMaxSizes {
                        min_content: n,
                        max_content: n,
                    }
                }
            };
            let replaced = classify(ctx.tree, item.node);
            self.accumulate(item, s, parent, sizes, replaced);
            return FrameStep::Continue;
        }
        if let Some(key) = self.children.step(ctx.tree) {
            if let Some(node) = key {
                let s = ctx.tree.style(node);
                if in_flow(s) {
                    let item = match Item::new(node, parent, s, self.c, ctx.tree.calc_table()) {
                        Ok(item) => item,
                        Err(error) => return error.into(),
                    };
                    let question = if self.c.main == 0 && item.swap == 0 && item.minimum.is_none() {
                        item.content_question(s, self.c, ctx, self.input.env)
                    } else {
                        let space = item.base_space(s, self.c, self.input.env);
                        Question {
                            node,
                            solver: solver(s),
                            kind: if item.swap == 0 {
                                QuestionKind::Intrinsic(intrinsic_input(ctx.tree, node, &space))
                            } else {
                                QuestionKind::Measure(space)
                            },
                        }
                    };
                    self.pending = Some(item);
                    return FrameStep::Ask(question);
                }
            }
            return FrameStep::Continue;
        }
        let edges = self.c.metrics.edges[0];
        let transferred = self.c.inner[1]
            .and_then(|v| self.c.metrics.ratio(parent, 0, v + self.c.metrics.edges[1]))
            .unwrap_or(edges);
        let min = (self.sums[0].saturate_to_unit().max(ZERO) + edges).max(transferred);
        let mut max = self.sums[1].saturate_to_unit().max(ZERO) + edges;
        if self.c.main == 1
            && parent.flex_wrap != FlexWrap::Nowrap
            && self.count > 1
            && self.c.inner[1].is_some()
        {
            if !self.measuring_columns {
                let mut space = ConstraintSpace {
                    writing: self.input.writing,
                    env: self.input.env,
                    percent_basis: self.input.percent_basis,
                    ignore_own_size: [true, false],
                    ..Default::default()
                };
                space.fixed[1] = self.input.definite_block.map(|v| (v, Definite(true)));
                self.measuring_columns = true;
                return FrameStep::Ask(Question {
                    node: ctx.node,
                    solver: Solver::Flex,
                    kind: QuestionKind::Measure(space),
                });
            }
            let FrameAnswer::Layout(id) = child_answer(ctx) else {
                panic!("expected column measurement")
            };
            max = dimensions(ctx.arena.get(id).size, self.c.writing)[0];
        }
        FrameStep::Finish(FrameAnswer::Intrinsic(MinMaxSizes {
            min_content: min,
            max_content: max.max(min),
        }))
    }
}
