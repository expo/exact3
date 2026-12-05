use crate::geometry::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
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
        ignore_inline_bounds: space.ignore_own_bounds[0],
    }
}
pub(crate) struct Item {
    pub node: NodeKey,
    pub metrics: BoxMetrics,
    keywords: FlexItemKeywords,
    pub axis: usize, // main axis in the child's writing mode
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
        c: &Container,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let swap = usize::from(vertical(s.writing) != vertical(c.writing));
        let axis = c.main ^ swap;
        let other = 1 - axis;
        let basis = c.item_basis();
        // The gutter consumes part of the item after its CSS size is assigned.
        let metrics = BoxMetrics::new(s, [basis[swap], basis[1 ^ swap]], basis[0], calc, false)?;
        let margin = resolve_lengths(s.margin, [basis[0]; 4], calc)?.map(|v| v.unwrap_or(ZERO));
        let auto = s.margin.map(|v| v == LengthValue::Auto);
        let align = align(parent, s);
        let cross_sides = c.sides(1 - c.main);
        let stretch = matches!(align, AlignItems::Stretch | AlignItems::Normal)
            && s.flex_item_keywords.preferred(other).is_none()
            && s.size[other] == LengthValue::Auto
            && cross_sides.iter().all(|&i| !auto[i]);
        let inner_base = |v: U| match s.box_sizing {
            BoxSizing::ContentBox => v.max(ZERO),
            // CSS Box Sizing 3 §3.1: the content box is floored at zero.
            BoxSizing::BorderBox => (v.max(ZERO) - metrics.edges[axis]).max(ZERO),
        };
        let explicit = resolve_length(s.flex_basis, basis[c.main], calc)?.map(inner_base);
        let specified = resolve_length(s.size[axis], basis[c.main], calc)?.map(inner_base);
        let base = explicit.or_else(|| {
            (s.flex_basis == LengthValue::Auto && s.flex_item_keywords.basis().is_none())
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
                .filter(|_| {
                    s.flex_item_keywords.basis().is_none()
                        && s.flex_item_keywords.preferred(axis).is_none()
                })
                .and_then(|v| metrics.ratio(s, axis, v))
                .map(|v| (v - metrics.edges[axis]).max(ZERO))
        });
        Ok(Self {
            node,
            metrics,
            keywords: s.flex_item_keywords,
            axis,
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
            // Chrome preserves the content minimum for parallel,
            // non-replaced row items with a definite cross size.
            let cross_max_caps_content = replaced || a != 0 || self.cross_size_suggestion.is_none();
            if let Some(upper) = self.metrics.max[cross]
                .filter(|_| cross_max_caps_content)
                .and_then(|max| self.metrics.ratio(s, a, max.max(self.metrics.min[cross])))
            {
                suggestion = suggestion.min(upper);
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
                .min(self.metrics.max[a].unwrap_or(U::MAX));
            self.minimum = Some((suggestion - edges).max(ZERO));
        }
    }
    pub fn target(&self, s: &BoxStyle) -> FlexItem {
        FlexItem {
            base: self.base.unwrap(),
            min: self.minimum.unwrap_or(ZERO),
            max: self.metrics.max[self.axis].unwrap_or(U::MAX) - self.metrics.edges[self.axis],
            grow: s.flex_grow,
            shrink: s.flex_shrink,
        }
    }
    pub fn margin_sum(&self, c: &Container, a: usize) -> i64 {
        let [i, j] = c.sides(a);
        i64::from(self.margin[i].raw()) + i64::from(self.margin[j].raw())
    }
    pub fn stretched(&self, c: &Container, line: U) -> U {
        self.metrics.clamp(
            1 - self.axis,
            unit(i64::from(line.raw()) - self.margin_sum(c, 1 - c.main)),
        )
    }
    /// The fit-content offer in the cross axis, whatever an earlier probe fixed.
    pub fn cross_offer(&self, c: &Container) -> Option<U> {
        c.inner[1 - c.main].map(|v| unit(i64::from(v.raw()) - self.margin_sum(c, 1 - c.main)))
    }
    pub fn base_space(&self, s: &BoxStyle, c: &Container, env: EnvRevision) -> ConstraintSpace {
        let mut space = ConstraintSpace {
            writing: s.writing,
            env,
            new_formatting_context: true,
            percent_basis: c.item_basis(),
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
        c: &Container,
        ctx: &StepContext<'_>,
        env: EnvRevision,
        probe_ratio_minimum: bool,
    ) -> Option<(U, Question)> {
        let stretch_is_definite = self.stretch && self.single_line && c.definite[1 - c.main];
        if self.axis != 1
            || self.cross.is_some()
            || stretch_is_definite
            || (self.stretch && !probe_ratio_minimum)
        {
            return None;
        }
        let preferred_ratio_cross = self.metrics.size[1].is_some() && s.aspect_ratio.is_some();
        if preferred_ratio_cross != probe_ratio_minimum {
            return None;
        }
        let mut space = self.base_space(s, c, env);
        // A definite preferred main size supplies the final cross size
        // through the ratio, but the content probe needs its own width.
        space.ignore_own_size[0] = probe_ratio_minimum;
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
    pub fn fitted_inline(&self, available: U, sizes: MinMaxSizes) -> U {
        self.metrics.clamp(
            0,
            keyword_size(
                self.keywords
                    .preferred(0)
                    .unwrap_or(IntrinsicSizeKeyword::FitContent),
                available,
                sizes,
            ),
        )
    }

    /// Resolve the authored inline size before the automatic minimum caps its suggestion.
    pub fn resolve_inline_keywords(&mut self, s: &BoxStyle, offer: U, sizes: MinMaxSizes) {
        let preferred = self
            .keywords
            .preferred(0)
            .map(|k| keyword_size(k, offer, sizes));
        if let Some(value) = preferred {
            self.metrics.size[0] = Some(value);
        }
        let basis = match self.keywords.basis() {
            Some(keyword) => Some(keyword_size(keyword, offer, sizes)),
            None if s.flex_basis == LengthValue::Auto => preferred,
            None => None,
        };
        if let Some(value) = basis {
            self.base = Some((value - self.metrics.edges[0]).max(ZERO));
        }
    }
    pub fn content_question(
        &self,
        s: &BoxStyle,
        c: &Container,
        ctx: &StepContext<'_>,
        env: EnvRevision,
        fitted_inline: Option<U>,
    ) -> Question {
        let mut space = self.base_space(s, c, env);
        space.ignore_own_bounds[self.axis] = self.base.is_none()
            && (s.min_size[self.axis] != LengthValue::Auto
                || s.max_size[self.axis] != LengthValue::Auto);
        if let Some(inline) = fitted_inline {
            space.fixed[0] = Some((inline, Definite(true)));
            space.available[0] = Available::Definite(inline);
        }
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
    pub fn read_content(&mut self, ctx: &StepContext<'_>, offer: Available, c: &Container) {
        let s = ctx.tree.style(self.node);
        match child_answer(ctx) {
            FrameAnswer::Intrinsic(sizes) => {
                if self.keywords != FlexItemKeywords::default() {
                    let available = c.inner[0].map_or(sizes.max_content, |v| {
                        unit(i64::from(v.raw()) - self.margin_sum(c, 0))
                    });
                    self.resolve_inline_keywords(s, available, sizes);
                }
                self.supply_content(
                    s,
                    sizes.min_content,
                    if offer == Available::MinContent {
                        sizes.min_content
                    } else {
                        sizes.max_content
                    },
                    s.leaf_sizing.is_replaced(),
                );
            }
            FrameAnswer::Layout(id) => {
                let size = dimensions(ctx.arena.get(id).size, s.writing)[self.axis];
                self.supply_content(s, size, size, s.leaf_sizing.is_replaced());
            }
        }
    }
    /// The hypothetical cross size of an item in a wrapping column (Flexbox §9.4).
    pub fn wrapped_cross_fit(
        &self,
        style: &BoxStyle,
        c: &Container,
        tree: &dyn LayoutTree,
        parent: &ConstraintSpace,
        kind: &mut QuestionKind,
    ) -> Option<Available> {
        if self.single_line || self.axis != 1 {
            return None;
        }
        let measure_stretch = self.stretch && matches!(kind, QuestionKind::Measure(_));
        let (QuestionKind::Measure(space) | QuestionKind::Layout(space)) = kind else {
            unreachable!()
        };
        let offer = if style.aspect_ratio.is_some()
            && style.size[0] == LengthValue::Auto
            && c.inner[0].is_none()
            && parent.available[0] == Available::MaxContent
        {
            // Intrinsic line widths precede transfer from the flexed height.
            space.fixed[1] = None;
            space.ignore_own_size[0] = false;
            Available::MaxContent
        } else if !self.stretch
            && style.aspect_ratio.is_none()
            && style.size[0] == LengthValue::Auto
        {
            let offer = self.cross_offer(c)?;
            // Fit the item at its used main size, including an indefinite flex basis.
            space.fixed[1].as_mut()?.1 = Definite(true);
            space.ignore_own_size[0] = true;
            Available::Definite(offer)
        } else if measure_stretch
            && space.fixed[0].is_none()
            && matches!(space.available[0], Available::Definite(_))
        {
            space.available[0]
        } else {
            return None;
        };
        *kind = QuestionKind::Intrinsic(intrinsic_input(tree, self.node, space));
        Some(offer)
    }

    pub fn layout_question(
        &self,
        s: &BoxStyle,
        c: &Container,
        env: EnvRevision,
        main: U,
        stretch: Option<(U, bool)>,
        measure: bool,
        ratio_content_floor: bool,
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
                    .filter(|_| !self.transfers_flexed_height(s))
                    .or_else(|| {
                        // Flexbox §9.4 measures the hypothetical cross size
                        // with the used main size. A ratio-dependent auto
                        // size can grow to its content floor (Sizing
                        // 4 §4.3), so pass the main size and let it measure.
                        self.metrics
                            .ratio(s, b, main)
                            .filter(|_| !ratio_content_floor)
                            .map(|v| self.metrics.clamp(b, v))
                    })
                    .map(|v| (v, Definite(true)))
            });
        if let Some((v, _)) = space.fixed[b] {
            space.available[b] = Available::Definite(v);
        } else if b == 0 && space.available[b] != Available::MinContent {
            // An auto cross size without a ratio is fit-content.
            space.ignore_own_size[b] = !ratio_content_floor;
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

    pub fn uses_ratio_content_floor(&self, s: &BoxStyle) -> bool {
        let cross = 1 - self.axis;
        s.aspect_ratio.is_some()
            && !self.transfers_flexed_height(s)
            && s.size[cross] == LengthValue::Auto
            && s.min_size[cross] == LengthValue::Auto
            && matches!(s.overflow[cross], Overflow::Visible | Overflow::Clip)
    }

    fn transfers_flexed_height(&self, style: &BoxStyle) -> bool {
        // The fitted inline size serves the main-size probe. A column item
        // with no resolved preferred size on either axis transfers its final
        // flexed block size through the aspect ratio for cross placement.
        self.axis == 1
            && style.aspect_ratio.is_some()
            && self.metrics.size == [None; 2]
            && self.keywords.preferred(0).is_none()
            && self.keywords.preferred(1).is_none()
    }
}

pub(crate) fn child_answer(ctx: &StepContext<'_>) -> FrameAnswer {
    match ctx.child {
        Some(Ok(answer)) => answer,
        _ => unreachable!("a flex child refusal ends the job before its parent resumes"),
    }
}

fn keyword_size(keyword: IntrinsicSizeKeyword, offer: U, sizes: MinMaxSizes) -> U {
    match keyword {
        IntrinsicSizeKeyword::MinContent => sizes.min_content,
        IntrinsicSizeKeyword::MaxContent => sizes.max_content,
        IntrinsicSizeKeyword::FitContent => offer.min(sizes.max_content).max(sizes.min_content),
    }
}
