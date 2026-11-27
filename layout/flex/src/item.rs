use crate::geometry::*;
use exact_layout::*;

pub(crate) fn intrinsic_input(
    tree: &dyn LayoutTree,
    node: NodeKey,
    space: &ConstraintSpace,
) -> IntrinsicInput {
    let deps = tree.deps(node);
    let s = tree.style(node);
    let reads_block = deps.available_block != 0
        || deps.percentage[1] != 0
        || deps.calc[1] != 0
        || s.aspect_ratio.is_some()
        || matches!(
            s.flex_direction,
            FlexDirection::Column | FlexDirection::ColumnReverse
        );
    IntrinsicInput {
        writing: s.writing,
        epoch: tree.epoch(node),
        env: space.env,
        percent_basis: [0, 1].map(|a| {
            space.percent_basis[a].filter(|_| deps.percentage[a] != 0 || deps.calc[a] != 0)
        }),
        definite_block: space.fixed[1]
            .filter(|v| v.1 .0 && reads_block)
            .map(|v| v.0),
        ignore_preferred_inline_size: space.ignore_own_size[0],
    }
}
pub(crate) struct Item {
    pub node: NodeKey,
    pub metrics: BoxMetrics,
    pub axis: usize, // main axis in the child's writing mode
    pub swap: usize,
    pub margin: [U; 4],
    pub auto: [bool; 4],
    pub align: AlignItems,
    pub stretch: bool,
    single_line: bool,
    pub base: Option<U>, // content box
    pub basis_definite: bool,
    pub minimum: Option<U>,
    pub deferred: bool,
    pub cross: Option<U>, // border box
    cross_size_suggestion: Option<U>,
    pub natural: U,
    pub baseline: U,
    pub final_id: Option<OwnedFragment>,
}

pub(crate) struct OwnedFragment {
    arena: FragmentArena,
    pub id: FragmentId,
}
impl OwnedFragment {
    pub fn borrow(arena: &FragmentArena, id: FragmentId) -> Self {
        arena.retain(id);
        Self {
            arena: arena.clone(),
            id,
        }
    }
}
impl Drop for OwnedFragment {
    fn drop(&mut self) {
        self.arena.release(self.id);
    }
}

impl Item {
    pub fn new(
        node: NodeKey,
        parent: &BoxStyle,
        s: &BoxStyle,
        c: Container,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let swap = usize::from(vertical(s.writing) != vertical(c.writing));
        let axis = c.main ^ swap;
        let other = 1 - axis;
        let basis = c.basis();
        let metrics = BoxMetrics::new(s, [basis[swap], basis[1 ^ swap]], basis[0], calc)?;
        let margin = resolve_lengths(s.margin, [basis[0]; 4], calc)?.map(|v| v.unwrap_or(ZERO));
        let auto = s.margin.map(|v| v == LengthValue::Auto);
        let align = align(parent, s);
        let cross_sides = c.sides(1 - c.main);
        let stretch = matches!(align, AlignItems::Stretch | AlignItems::Normal)
            && s.size[other] == LengthValue::Auto
            && cross_sides.iter().all(|&i| !auto[i]);
        let inner_base = |v: U| match s.box_sizing {
            BoxSizing::ContentBox => v.max(ZERO),
            BoxSizing::BorderBox => v.max(ZERO) - metrics.edges[axis],
        };
        let explicit = resolve_length(s.flex_basis, basis[c.main], calc)?.map(inner_base);
        let specified = resolve_length(s.size[axis], basis[c.main], calc)?.map(inner_base);
        let base = explicit.or_else(|| {
            (s.flex_basis == LengthValue::Auto)
                .then_some(specified)
                .flatten()
        });
        let cross = metrics.size[other].map(|v| metrics.clamp(other, v));
        let transfer_cross = cross.or_else(|| {
            (stretch && parent.flex_wrap == FlexWrap::Nowrap && c.definite[1 - c.main]).then(|| {
                metrics.clamp(
                    other,
                    c.inner[1 - c.main].unwrap() - margin[cross_sides[0]] - margin[cross_sides[1]],
                )
            })
        });
        let automatic = s.min_size[axis] == LengthValue::Auto
            && matches!(s.overflow[axis], Overflow::Visible | Overflow::Clip);
        let deferred = automatic && specified.is_some() && base == specified;
        let base = base.or_else(|| {
            transfer_cross
                .and_then(|v| metrics.ratio(s, axis, v))
                .map(|v| v - metrics.edges[axis])
        });
        Ok(Self {
            node,
            metrics,
            axis,
            swap,
            margin,
            auto,
            align,
            stretch,
            single_line: parent.flex_wrap == FlexWrap::Nowrap,
            base,
            basis_definite: base.is_some(),
            minimum: (!automatic).then_some(metrics.min[axis] - metrics.edges[axis]),
            deferred,
            cross,
            cross_size_suggestion: transfer_cross,
            natural: ZERO,
            baseline: ZERO,
            final_id: None,
        })
    }
    pub fn supply_content(&mut self, s: &BoxStyle, min: U, max: U, replaced: bool) {
        let a = self.axis;
        let edges = self.metrics.edges[a];
        self.base.get_or_insert((max - edges).max(ZERO));
        if self.minimum.is_none() {
            let cross = 1 - a;
            let mut suggestion = min;
            if let Some(lower) = self.metrics.ratio(s, a, self.metrics.min[cross]) {
                suggestion = suggestion.max(lower);
            }
            if self.metrics.max[cross] != U::MAX {
                if let Some(upper) = self.metrics.ratio(s, a, self.metrics.max[cross]) {
                    suggestion = suggestion.min(upper);
                }
            }
            if let Some(transferred) = self
                .cross_size_suggestion
                .and_then(|v| self.metrics.ratio(s, a, v))
            {
                suggestion = if replaced {
                    suggestion.min(transferred)
                } else {
                    suggestion.max(transferred)
                };
            }
            suggestion = suggestion
                .min(self.metrics.size[a].unwrap_or(U::MAX))
                .min(self.metrics.max[a]);
            self.minimum = Some((suggestion - edges).max(ZERO));
        }
    }
    pub fn target(&self, s: &BoxStyle) -> FlexItem {
        FlexItem {
            base: self.base.unwrap(),
            min: self.minimum.unwrap_or(ZERO),
            max: self.metrics.max[self.axis] - self.metrics.edges[self.axis],
            grow: s.flex_grow,
            shrink: s.flex_shrink,
        }
    }
    pub fn margin_sum(&self, c: Container, a: usize) -> i64 {
        let [i, j] = c.sides(a);
        i64::from(self.margin[i].raw()) + i64::from(self.margin[j].raw())
    }
    pub fn stretched(&self, c: Container, line: U) -> U {
        self.metrics.clamp(
            1 - self.axis,
            unit(i64::from(line.raw()) - self.margin_sum(c, 1 - c.main)),
        )
    }
    pub fn base_space(&self, s: &BoxStyle, c: Container, env: EnvRevision) -> ConstraintSpace {
        let basis = c.basis();
        let mut space = ConstraintSpace {
            writing: s.writing,
            env,
            new_formatting_context: true,
            percent_basis: [basis[self.swap], basis[1 ^ self.swap]],
            ..Default::default()
        };
        let b = 1 - self.axis;
        let cross = self.cross.or_else(|| {
            (self.stretch && self.single_line && c.definite[1 - c.main])
                .then(|| self.stretched(c, c.inner[1 - c.main].unwrap()))
        });
        if let Some(v) = cross {
            space.fixed[b] = Some((v, Definite(true)));
            space.available[b] = Available::Definite(v);
        } else if let Some(v) = c.inner[1 - c.main] {
            space.ignore_own_size[b] = b == 0;
            space.available[b] =
                Available::Definite(unit(i64::from(v.raw()) - self.margin_sum(c, 1 - c.main)));
        }
        space
    }
    pub fn fit_inline_question(
        &self,
        s: &BoxStyle,
        c: Container,
        ctx: &StepContext<'_>,
        env: EnvRevision,
    ) -> Option<(U, Question)> {
        if self.axis != 1 || self.cross.is_some() || self.stretch {
            return None;
        }
        // A definite preferred main size supplies the cross size through the ratio.
        if self.metrics.size[1].is_some() && s.aspect_ratio.is_some() {
            return None;
        }
        let mut space = self.base_space(s, c, env);
        space.ignore_own_size[0] = false;
        let Available::Definite(offer) = space.available[0] else {
            return None;
        };
        Some((
            offer,
            Question {
                node: self.node,
                solver: solver(s),
                kind: QuestionKind::Intrinsic(intrinsic_input(ctx.tree, self.node, &space)),
            },
        ))
    }
    pub fn content_question(
        &self,
        s: &BoxStyle,
        c: Container,
        ctx: &StepContext<'_>,
        env: EnvRevision,
    ) -> Question {
        let mut space = self.base_space(s, c, env);
        let kind = if self.axis == 0 {
            space.ignore_own_size[0] = self.metrics.size[0].is_some();
            QuestionKind::Intrinsic(intrinsic_input(ctx.tree, self.node, &space))
        } else {
            space.ignore_own_size[1] = true;
            QuestionKind::Measure(space)
        };
        Question {
            solver: solver(s),
            node: self.node,
            kind,
        }
    }
    pub fn read_content(
        &mut self,
        ctx: &StepContext<'_>,
        classify: crate::ReplacedItem,
        offer: Available,
    ) {
        let s = ctx.tree.style(self.node);
        match child_answer(ctx) {
            FrameAnswer::Intrinsic(sizes) => self.supply_content(
                s,
                sizes.min_content,
                if offer == Available::MinContent {
                    sizes.min_content
                } else {
                    sizes.max_content
                },
                classify(ctx.tree, self.node),
            ),
            FrameAnswer::Layout(id) => {
                let size = dimensions(ctx.arena.get(id).size, s.writing)[self.axis];
                self.supply_content(s, size, size, classify(ctx.tree, self.node));
            }
        }
    }
    pub fn layout_question(
        &self,
        s: &BoxStyle,
        c: Container,
        env: EnvRevision,
        main: U,
        stretch: Option<(U, bool)>,
        measure: bool,
    ) -> Question {
        let mut space = self.base_space(s, c, env);
        let a = self.axis;
        let b = 1 - a;
        let main = main + self.metrics.edges[a];
        space.fixed[a] = Some((main, Definite(c.definite[c.main] || self.basis_definite)));
        space.available[a] = Available::Definite(main);
        space.fixed[b] = stretch
            .map(|(v, d)| (self.stretched(c, v), Definite(d)))
            .or_else(|| {
                self.cross
                    .or_else(|| {
                        self.metrics
                            .ratio(s, b, main)
                            .map(|v| self.metrics.clamp(b, v))
                    })
                    .map(|v| (v, Definite(true)))
            });
        if let Some((v, _)) = space.fixed[b] {
            space.available[b] = Available::Definite(v);
        } else if b == 0 && space.available[b] != Available::MinContent {
            // An auto, non-stretched cross size is fit-content.
            space.ignore_own_size[b] = true;
        }
        let kind = if measure {
            QuestionKind::Measure(space)
        } else {
            QuestionKind::Layout(space)
        };
        Question {
            solver: solver(s),
            node: self.node,
            kind,
        }
    }
}

pub(crate) fn child_answer(ctx: &StepContext<'_>) -> FrameAnswer {
    ctx.child
        .expect("outstanding flex child question")
        .expect("required child solver was refused")
}
