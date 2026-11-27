//! Retained content-box measurements, in logical inline and block order.
use crate::*;
use std::{collections::HashMap, rc::Rc};

type U = LayoutUnit;
const ZERO: U = U::ZERO;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LeafSizing {
    #[default]
    Intrinsic,
    /// A block whose content size is `em` multiples of its own font size,
    /// whatever its host reports, and whose automatic inline size in a block
    /// container fills the offer (a determinate progress: 10 by 1).
    Block {
        em: [u8; 2],
    },
    Replaced {
        ratio_from_host: bool,
    },
}
impl LeafSizing {
    pub fn is_replaced(self) -> bool {
        matches!(self, Self::Replaced { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafFailure {
    Unavailable,
    InvalidReply,
    HasChildren,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LeafMetrics {
    pub size: [U; 2],
    pub has_natural_size: bool,
    pub contributions: [MinMaxSizes; 2],
    pub ratio: Option<f64>,
    pub baseline: Option<U>,
}

/// A read of immutable, already acquired host data. A changed source is installed
/// through a tree write. A constrained answer must echo each known content size.
pub trait MeasureLeaf {
    fn measure(&self, known: [Option<U>; 2]) -> Result<LeafMetrics, LeafFailure>;
}

impl LeafMetrics {
    pub fn fixed(size: [U; 2]) -> Self {
        Self {
            size,
            has_natural_size: true,
            contributions: size.map(|v| MinMaxSizes {
                min_content: v,
                max_content: v,
            }),
            ratio: None,
            baseline: None,
        }
    }

    fn valid(&self, known: [Option<U>; 2]) -> bool {
        self.ratio.is_none_or(|r| r.is_finite() && r > 0.)
            && (0..2).all(|a| {
                let pair = self.contributions[a];
                self.size[a] >= ZERO
                    && known[a].is_none_or(|v| v == self.size[a])
                    && pair.min_content >= ZERO
                    && pair.min_content <= pair.max_content
            })
    }
}

/// Deterministic fixed metrics, optionally related by a natural content-box ratio.
impl MeasureLeaf for LeafMetrics {
    fn measure(&self, known: [Option<U>; 2]) -> Result<LeafMetrics, LeafFailure> {
        let mut answer = *self;
        if !self.valid([None; 2]) {
            return Err(LeafFailure::InvalidReply);
        }
        for axis in 0..2 {
            if let Some(v) = known[axis] {
                answer.size[axis] = v;
                if let Some(r) = self.ratio.filter(|_| known[1 - axis].is_none()) {
                    let other = if axis == 0 {
                        v.to_f64() / r
                    } else {
                        v.to_f64() * r
                    };
                    answer.size[1 - axis] = U::saturating_from_f64(other, Rounding::Trunc)
                        .map_err(|_| LeafFailure::InvalidReply)?;
                    answer.contributions[1 - axis] = MinMaxSizes {
                        min_content: answer.size[1 - axis],
                        max_content: answer.size[1 - axis],
                    };
                }
            }
        }
        Ok(answer)
    }
}

type Source = Rc<dyn MeasureLeaf>;

/// A refused post: the node was written after the epoch the measurement cites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeafSuperseded;

/// Each measured node's posted source, or `None` while the node awaits a post
/// for its current font. The first post creates it, so a tree that measures no
/// leaf carries no table and links none of this.
pub(crate) trait LeafTable {
    fn get(&self, node: NodeKey) -> Option<Option<&Source>>;
    fn set(&mut self, node: NodeKey, entry: Option<Option<Source>>);
}

impl LeafTable for HashMap<NodeKey, Option<Source>> {
    fn get(&self, node: NodeKey) -> Option<Option<&Source>> {
        HashMap::get(self, &node).map(Option::as_ref)
    }
    fn set(&mut self, node: NodeKey, entry: Option<Option<Source>>) {
        match entry {
            Some(entry) => {
                self.insert(node, entry);
            }
            None => {
                self.remove(&node);
            }
        }
    }
}

impl SimpleTree {
    /// Post the host's measurement of `node`, taken against the node as it
    /// stood at `measured_at` (its epoch when the host read it), or `None` when
    /// the node is no longer a measured leaf. A post that cites an older epoch
    /// is refused, so a late write cannot replace newer metrics; reposting the
    /// installed source, or absence, changes nothing.
    pub fn set_measured_leaf(
        &mut self,
        node: NodeKey,
        measured_at: Epoch,
        source: Option<Source>,
    ) -> Result<(), LeafSuperseded> {
        assert!(self.contains(node), "measured leaf requires a live node");
        let current = self.leaves.as_ref().and_then(|t| t.get(node));
        let was = current.is_some();
        if match (current, &source) {
            (None, None) => true,
            (Some(Some(old)), Some(new)) => std::ptr::addr_eq(Rc::as_ptr(old), Rc::as_ptr(new)),
            _ => false,
        } {
            return Ok(());
        }
        if measured_at != self.epoch(node) {
            return Err(LeafSuperseded);
        }
        let reads = |present: bool| SubtreeDeps {
            available_block: u64::from(present),
            ..Default::default()
        };
        let present = source.is_some();
        self.leaves
            .get_or_insert_with(|| Box::new(HashMap::<NodeKey, Option<Source>>::new()))
            .set(node, source.map(Some));
        self.adjust(Some(node), reads(was), reads(present));
        self.touch(node);
        Ok(())
    }

    /// The source posted for `node`'s current inputs, if any.
    pub fn measured_leaf(&self, node: NodeKey) -> Option<&Source> {
        self.leaves.as_ref()?.get(node)?
    }
}

struct LeafFrame {
    source: Option<Source>,
    space: ConstraintSpace,
    intrinsic: bool,
}

/// Project the formatting parent's offer into the question before cache lookup.
pub(crate) fn apply_block_offer(
    tree: &SimpleTree,
    node: NodeKey,
    space: &mut ConstraintSpace,
) -> Result<(), LayoutRefusal> {
    let Available::Definite(width) = space.available[0] else {
        return Ok(());
    };
    let style = tree.style(node);
    if matches!(style.leaf_sizing, LeafSizing::Block { .. })
        && tree.measured_leaf(node).is_some()
        && space.fixed[0].is_none()
        && style.aspect_ratio.is_none()
        && !matches!(style.position, Position::Absolute | Position::Fixed)
        && tree
            .parent(node)
            .is_none_or(|p| matches!(tree.style(p).display, Display::Block | Display::InlineBlock))
        && (space.ignore_own_size[0]
            || resolve_length(style.size[0], space.percent_basis[0], tree.calc_table())?.is_none())
    {
        space.fixed[0] = Some((width, Definite(true)));
    }
    Ok(())
}

pub(crate) fn frame(kind: &QuestionKind, source: Option<Source>) -> Box<dyn SolverFrame> {
    let space = match kind {
        QuestionKind::Intrinsic(i) => ConstraintSpace {
            writing: i.writing,
            env: i.env,
            percent_basis: i.percent_basis,
            fixed: [None, i.definite_block.map(|v| (v, Definite(true)))],
            ..Default::default()
        },
        QuestionKind::Measure(s) | QuestionKind::Layout(s) => s.clone(),
    };
    Box::new(LeafFrame {
        source,
        space,
        intrinsic: matches!(kind, QuestionKind::Intrinsic(_)),
    })
}

impl LeafFrame {
    fn read(
        &self,
        ctx: &StepContext<'_>,
        known: [Option<U>; 2],
    ) -> Result<LeafMetrics, LayoutRefusal> {
        if let LeafSizing::Block { em } = ctx.tree.style(ctx.node).leaf_sizing {
            let font = f64::from(ctx.tree.text_style(ctx.node).font.size);
            let size = |a: usize| U::saturating_from_f64(f64::from(em[a]) * font, Rounding::Trunc);
            let mut answer = LeafMetrics::fixed([size(0)?, size(1)?]);
            for (size, known) in answer.size.iter_mut().zip(known) {
                *size = known.unwrap_or(*size);
            }
            return Ok(answer);
        }
        let source = self.source.as_ref();
        let answer = source
            .ok_or(LeafFailure::Unavailable)
            .and_then(|source| source.measure(known))
            .map_err(LayoutRefusal::Leaf)?;
        if !answer.valid(known) {
            return Err(LayoutRefusal::Leaf(LeafFailure::InvalidReply));
        }
        Ok(answer)
    }

    fn answer(&self, ctx: &StepContext<'_>) -> Result<FrameAnswer, LayoutRefusal> {
        if !ctx.tree.children(ctx.node).is_empty() || !ctx.tree.text(ctx.node).is_empty() {
            return Err(LayoutRefusal::Leaf(LeafFailure::HasChildren));
        }
        let style = ctx.tree.style(ctx.node);
        let space = &self.space;
        let calc = ctx.tree.calc_table();
        let [top, right, bottom, left] =
            resolve_lengths(style.padding, [space.percent_basis[0]; 4], calc)?
                .map(|p| p.unwrap_or(ZERO).max(ZERO));
        let border = style.border;
        let mut edges = [
            left + right + border.left + border.right,
            top + bottom + border.top + border.bottom,
        ];
        let vertical = space.writing.mode != WritingMode::HorizontalTb;
        if vertical {
            edges.swap(0, 1);
        }
        let content = |values| -> Result<_, UnitDiagnostic> {
            let values = resolve_lengths(values, space.percent_basis, calc)?;
            Ok([0, 1].map(|a| {
                values[a].map(|v| match style.box_sizing {
                    BoxSizing::ContentBox => v.max(ZERO),
                    BoxSizing::BorderBox => (v - edges[a]).max(ZERO),
                })
            }))
        };
        let specified = content(style.size)?;
        let mut min = content(style.min_size)?.map(Option::unwrap_or_default);
        if self.intrinsic && style.leaf_sizing.is_replaced() && space.percent_basis[0].is_none() {
            if let Some(v) = resolve_length(style.min_size[0], Some(ZERO), calc)? {
                min[0] = match style.box_sizing {
                    BoxSizing::ContentBox => v.max(ZERO),
                    BoxSizing::BorderBox => (v - edges[0]).max(ZERO),
                };
            }
        }
        let max = content(style.max_size)?.map(|v| v.unwrap_or(U::MAX));
        let clamp = |a: usize, v: U| v.min(max[a]).max(min[a]);
        let mut known = [0, 1].map(|a| {
            space.fixed[a]
                .map(|(v, _)| clamp(a, (v - edges[a]).max(ZERO)))
                .or_else(|| {
                    specified[a]
                        .filter(|_| !space.ignore_own_size[a])
                        .map(|v| clamp(a, v))
                })
        });
        let available_inline = match space.available[0] {
            Available::Definite(v) => Some((v - edges[0]).max(ZERO)),
            _ => None,
        };
        let positioned = matches!(style.position, Position::Absolute | Position::Fixed);
        let opposed = if vertical { [0, 2] } else { [3, 1] };
        if positioned
            && !style.leaf_sizing.is_replaced()
            && opposed.iter().all(|&i| style.inset[i] != LengthValue::Auto)
            && known[0].is_none()
            && (known[1].is_none() || style.aspect_ratio.is_none())
            && !self.intrinsic
        {
            known[0] = available_inline.map(|v| clamp(0, v));
        }
        let mut answer = self.read(ctx, known)?;
        let cyclic = |v| match v {
            LengthValue::Percent(_) => true,
            LengthValue::Calc(id) => calc.get(id).fraction != 0.,
            _ => false,
        };
        let authored = AspectRatio::preferred(style.aspect_ratio)?;
        let natural_ratio = matches!(
            style.leaf_sizing,
            LeafSizing::Replaced {
                ratio_from_host: true
            }
        ) || authored.is_none();
        let natural = answer.ratio.filter(|_| natural_ratio);
        let authored = authored.filter(|_| !natural_ratio);
        let has_ratio = natural.is_some() || authored.is_some();
        if style.leaf_sizing.is_replaced() && !answer.has_natural_size && has_ratio {
            // A ratio without a natural size fills a definite offer. Its inline
            // contributions start at zero, or keep the default object width at
            // max-content when a percentage inline size cannot resolve.
            answer.contributions[0].min_content = ZERO;
            if !cyclic(style.size[0]) {
                answer.contributions[0].max_content = ZERO;
            }
        }
        let size_for = |inline: U, block: U| -> Result<[U; 2], LayoutRefusal> {
            let mut size = [known[0].unwrap_or(inline), known[1].unwrap_or(block)];
            if has_ratio {
                // An authored ratio relates the sizing box; a natural ratio relates the content.
                let e = if !natural_ratio && style.box_sizing == BoxSizing::BorderBox {
                    edges
                } else {
                    [ZERO; 2]
                };
                let transfer = |axis: usize, v: U| -> Result<U, UnitDiagnostic> {
                    let from = v + e[axis];
                    let to = match (natural, authored) {
                        (Some(r), _) => {
                            let n = from.to_f64();
                            U::saturating_from_f64(
                                if axis == 0 { n / r } else { n * r },
                                Rounding::Trunc,
                            )?
                        }
                        (None, Some(ratio)) => ratio.transfer(from, axis == 1),
                        (None, None) => unreachable!("a ratio was selected"),
                    };
                    Ok((to - e[1 - axis]).max(ZERO))
                };
                if known[0].is_none() && known[1].is_some() {
                    size[0] = transfer(1, size[1])?;
                } else if known[1].is_none() {
                    if !answer.has_natural_size && known[0].is_none() {
                        size[0] = size[0].max(transfer(1, ZERO)?);
                    }
                    size[0] = clamp(0, size[0]);
                    size[1] = transfer(0, size[0])?;
                    if known[0].is_none() && clamp(1, size[1]) != size[1] {
                        size[0] = transfer(1, clamp(1, size[1]))?;
                    }
                }
            }
            Ok([0, 1].map(|a| known[a].unwrap_or_else(|| clamp(a, size[a])) + edges[a]))
        };
        let intrinsic = answer.contributions[0];
        if self.intrinsic {
            let compressible = style.leaf_sizing.is_replaced()
                && space.percent_basis[0].is_none()
                && (cyclic(style.size[0]) || cyclic(style.max_size[0]));
            let minimum = if compressible {
                ZERO
            } else {
                intrinsic.min_content
            };
            return Ok(FrameAnswer::Intrinsic(MinMaxSizes {
                min_content: size_for(minimum, answer.size[1])?[0],
                max_content: size_for(intrinsic.max_content, answer.size[1])?[0],
            }));
        }
        let offered = |metrics: &LeafMetrics| {
            [0, 1].map(|a| match space.available[a] {
                Available::MinContent => metrics.contributions[a].min_content,
                Available::MaxContent => metrics.contributions[a].max_content,
                Available::Definite(_) if a == 0 && !metrics.has_natural_size && has_ratio => {
                    available_inline.unwrap()
                }
                Available::Definite(_) => metrics.size[a],
            })
        };
        let requested = offered(&answer);
        let mut size = size_for(requested[0], requested[1])?;
        let mut measured = answer;
        if !has_ratio && known == [None; 2] {
            let used = [0, 1].map(|a| size[a] - edges[a]);
            // The block size was measured at the answer's inline size: a different
            // used inline size is measured again, as is a bound on the block size.
            let measured_at = [answer.size[0], requested[1]];
            if let Some(axis) = (0..2).find(|&a| used[a] != measured_at[a]) {
                let mut constrained = [None; 2];
                constrained[axis] = Some(used[axis]);
                measured = self.read(ctx, constrained)?;
                let mut revised = offered(&measured);
                revised[axis] = used[axis];
                size = size_for(revised[0], revised[1])?;
            }
        }
        if style.leaf_sizing == LeafSizing::Intrinsic
            && style.aspect_ratio.is_some()
            && style.size[1] == LengthValue::Auto
            && style.min_size[1] == LengthValue::Auto
            && matches!(style.overflow[1], Overflow::Visible | Overflow::Clip)
        {
            let floor = clamp(1, answer.contributions[1].min_content) + edges[1];
            size[1] = size[1].max(floor);
        }
        let final_known = [0, 1].map(|a| Some(size[a] - edges[a]));
        let baseline = if final_known.map(Option::unwrap) == measured.size {
            measured.baseline
        } else {
            self.read(ctx, final_known)?.baseline
        };
        let baseline = baseline.map(|b| {
            b + match space.writing.mode {
                WritingMode::HorizontalTb => top + border.top,
                WritingMode::VerticalRl => right + border.right,
                WritingMode::VerticalLr => left + border.left,
            }
        });
        let [width, height] = if vertical { [size[1], size[0]] } else { size };
        Ok(FrameAnswer::Layout(ctx.arena.insert(Fragment {
            node: ctx.node,
            key: ctx.key.unwrap(),
            size: LayoutSize { width, height },
            overflow: LayoutRect {
                width,
                height,
                ..Default::default()
            },
            padding: LayoutSides {
                top,
                right,
                bottom,
                left,
            },
            border,
            baselines: Baselines {
                first: baseline,
                last: baseline,
            },
            // In its parent's block formatting context a leaf resolves at the offset
            // the parent assigned and passes the parent's floats on unchanged.
            bfc_block_offset: (!space.new_formatting_context).then(|| {
                space.bfc_offset.map_or(
                    space.margin_strut.positive + space.margin_strut.negative,
                    |p| p.y,
                )
            }),
            exclusions_out: space.exclusions.filter(|_| !space.new_formatting_context),
            proof: if known[1].is_some() && space.fixed[1].is_none_or(|(_, d)| d.0) {
                HeightProof::Definite
            } else {
                HeightProof::Measured
            },
            ..Default::default()
        })))
    }
}

impl SolverFrame for LeafFrame {
    fn step(&mut self, ctx: &mut StepContext<'_>, _: &mut Budget) -> FrameStep {
        match self.answer(ctx) {
            Ok(answer) => FrameStep::Finish(answer),
            Err(error) => FrameStep::Refuse(error),
        }
    }
}
