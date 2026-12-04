//! Retained content-box measurements, in logical inline and block order.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;
use alloc::rc::Rc;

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
    /// A block-level host-measured text leaf: in block flow (or as a layout root)
    /// its automatic inline size fills a definite inline offer and wraps there,
    /// while still answering intrinsic min/max contributions and constrained
    /// widths from the host source.
    BlockText,
    Replaced {
        ratio_from_host: bool,
    },
    /// HTML button sizing uses the anonymous content box and keeps it
    /// monolithic in an enclosing fragmentation context.
    Button,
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
    /// At a fixed inline size the source has no ratio and both block contributions equal its natural height.
    /// Supplying the returned block size again preserves the size and baseline.
    fn natural_block_is_final(&self) -> bool {
        false
    }
    /// Advances any resumable measurement work before `measure(known)` is called.
    /// Returns `true` once `measure(known)` can answer in bounded work.
    fn prepare_measure(&self, _known: [Option<U>; 2]) -> bool {
        true
    }
    /// Variant of [`Self::prepare_measure`] that also receives the containing-block
    /// percentage basis, whether the question is a final layout pass, and whether
    /// `contributions[0].min_content` is read by the caller.
    fn prepare_measure_with_basis(
        &self,
        known: [Option<U>; 2],
        _percent_basis: [Option<U>; 2],
        _is_layout: bool,
        _needs_min: bool,
    ) -> bool {
        self.prepare_measure(known)
    }
    /// When `true`, a `false` return from [`Self::prepare_measure_with_basis`]
    /// yields the current step immediately so the caller can supply host
    /// measurements without spending the remaining step budget spinning.
    fn yield_on_not_ready(&self) -> bool {
        false
    }
    fn measure(&self, known: [Option<U>; 2]) -> Result<LeafMetrics, LeafFailure>;
    /// Variant of [`Self::measure`] that also receives the containing-block
    /// percentage basis, whether the question is a final layout pass, and whether
    /// `contributions[0].min_content` is read by the caller.
    fn measure_with_basis(
        &self,
        known: [Option<U>; 2],
        _percent_basis: [Option<U>; 2],
        _is_layout: bool,
        _needs_min: bool,
    ) -> Result<LeafMetrics, LeafFailure> {
        self.measure(known)
    }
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

    pub(crate) fn valid(&self, known: [Option<U>; 2]) -> bool {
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

fn ratio_components(ratio: f64, size: [U; 2]) -> Option<[U; 2]> {
    let [inline, block] = size;
    (inline > ZERO && block > ZERO && ratio == inline.to_f64() / block.to_f64()).then_some(size)
}

fn transfer_natural(
    ratio: f64,
    components: Option<[U; 2]>,
    axis: usize,
    from: U,
) -> Result<U, UnitDiagnostic> {
    if let Some(parts) = components {
        return Ok(mul_div(
            from,
            i64::from(parts[1 - axis].raw()),
            i64::from(parts[axis].raw()),
            Rounding::Trunc,
        )
        .0);
    }
    let from = from.to_f64();
    U::saturating_from_f64(
        if axis == 0 {
            from / ratio
        } else {
            from * ratio
        },
        Rounding::Trunc,
    )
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
                if let Some(ratio) = self.ratio.filter(|_| known[1 - axis].is_none()) {
                    answer.size[1 - axis] =
                        transfer_natural(ratio, ratio_components(ratio, self.size), axis, v)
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
    fn save(&mut self, node: NodeKey) -> bool;
    fn restore(&mut self, node: NodeKey, was_present: bool);
    fn clear_saved(&mut self, keep: usize);
    fn retire_saved(&mut self) -> bool;
}

#[derive(Default)]
struct MeasuredLeaves {
    entries: crate::pages::Pages<Option<Source>>,
    // Posted and awaiting entries in undo order. The job records only membership.
    saved: Vec<Option<Source>>,
}

impl LeafTable for MeasuredLeaves {
    fn get(&self, node: NodeKey) -> Option<Option<&Source>> {
        self.entries.get(&node).map(Option::as_ref)
    }
    fn set(&mut self, node: NodeKey, entry: Option<Option<Source>>) {
        match entry {
            Some(entry) => {
                self.entries.insert(node, entry);
            }
            None => {
                self.entries.remove(&node);
            }
        }
    }
    fn save(&mut self, node: NodeKey) -> bool {
        let Some(entry) = self.entries.get(&node) else {
            return false;
        };
        self.saved.push(entry.clone());
        true
    }
    fn restore(&mut self, node: NodeKey, was_present: bool) {
        let entry = was_present.then(|| self.saved.pop().expect("saved measured leaf"));
        self.set(node, entry);
    }
    fn retire_saved(&mut self) -> bool {
        self.saved.pop().is_some()
    }
    fn clear_saved(&mut self, keep: usize) {
        if self.saved.capacity() > keep {
            self.saved = Vec::new();
        } else {
            self.saved.clear();
        }
    }
}

/// Whether `new` is the source a box has: posting it again changes nothing.
fn same_source(current: Option<Option<&Source>>, new: Option<&Source>) -> bool {
    match (current, new) {
        (None, None) => true,
        (Some(Some(old)), Some(new)) => core::ptr::addr_eq(Rc::as_ptr(old), Rc::as_ptr(new)),
        _ => false,
    }
}

impl SimpleTree {
    /// Whether `source` is the one `node` has.
    #[cfg(debug_assertions)]
    pub(crate) fn has_source(&self, node: NodeKey, source: Option<&Source>) -> bool {
        same_source(self.leaves.as_ref().and_then(|t| t.get(node)), source)
    }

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
        if same_source(current, source.as_ref()) {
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
            .get_or_insert_with(|| Box::<MeasuredLeaves>::default())
            .set(node, source.map(Some));
        self.adjust(Some(node), reads(was), reads(present));
        self.touch(node);
        Ok(())
    }

    /// Replace an existing measured leaf's source without walking ancestor epochs.
    /// Returns `true` when table membership (and therefore `SubtreeDeps`) did not
    /// change, so only `node`'s local epoch was bumped.
    pub fn replace_measured_leaf_local(&mut self, node: NodeKey, source: Option<Source>) -> bool {
        assert!(self.contains(node), "measured leaf requires a live node");
        let current = self.leaves.as_ref().and_then(|t| t.get(node));
        let was = current.is_some();
        if same_source(current, source.as_ref()) {
            return true;
        }
        let present = source.is_some();
        self.leaves
            .get_or_insert_with(|| Box::<MeasuredLeaves>::default())
            .set(node, source.map(Some));
        if was == present {
            self.touch_local(node);
            true
        } else {
            let reads = |on: bool| SubtreeDeps {
                available_block: u64::from(on),
                ..Default::default()
            };
            self.adjust(Some(node), reads(was), reads(present));
            self.touch_local(node);
            false
        }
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
    is_layout: bool,
}

/// Project the formatting parent's offer into the question before cache lookup.
pub(crate) fn apply_block_offer(
    tree: &dyn LayoutTree,
    node: NodeKey,
    space: &mut ConstraintSpace,
) -> Result<(), LayoutRefusal> {
    let Available::Definite(width) = space.available[0] else {
        return Ok(());
    };
    let style = tree.style(node);
    let fills_block = match style.leaf_sizing {
        LeafSizing::Block { .. } => {
            space.ignore_own_size[0]
                || resolve_length(style.size[0], space.percent_basis[0], tree.calc_table())?
                    .is_none()
        }
        LeafSizing::BlockText => {
            style.float == FloatSide::None
                && !space.ignore_own_size[0]
                && resolve_length(style.size[0], space.percent_basis[0], tree.calc_table())?
                    .is_none()
        }
        _ => false,
    };
    if fills_block
        && tree.has_measured_leaf(node)
        && space.fixed[0].is_none()
        && style.aspect_ratio.is_none()
        && !matches!(style.position, Position::Absolute | Position::Fixed)
        && tree
            .parent(node)
            .is_none_or(|p| matches!(tree.style(p).display, Display::Block | Display::InlineBlock))
    {
        space.fixed[0] = Some((width, Definite(true)));
    }
    Ok(())
}

/// Synchronous host leaf measurement callback passed to [`LayoutJob::step_with_leaf`].
pub type LeafCallback<'a> = dyn FnMut(NodeKey, [Option<U>; 2], [Option<U>; 2], bool, bool) -> Result<LeafMetrics, LeafFailure>
    + 'a;

pub(crate) fn frame(kind: &QuestionKind, source: Option<Source>) -> Box<dyn SolverFrame> {
    Box::new(LeafFrame::new(kind, source))
}

pub(crate) fn answer_direct(
    kind: QuestionKind,
    source: Option<Source>,
    ctx: &mut StepContext<'_>,
    budget: &mut Budget,
    cb: &mut LeafCallback<'_>,
) -> FrameStep {
    let leaf = LeafFrame::from_owned(kind, source);
    match leaf.answer(ctx, budget, Some(cb)) {
        Ok(Some(answer)) => FrameStep::Finish(answer),
        Ok(None) => FrameStep::Continue,
        Err(error) => FrameStep::Refuse(error),
    }
}

impl LeafFrame {
    fn from_owned(kind: QuestionKind, source: Option<Source>) -> Self {
        let intrinsic = matches!(kind, QuestionKind::Intrinsic(_));
        let is_layout = matches!(kind, QuestionKind::Layout(_));
        let space = match kind {
            QuestionKind::Intrinsic(i) => ConstraintSpace {
                writing: i.writing,
                env: i.env,
                percent_basis: i.percent_basis,
                fixed: [None, i.definite_block.map(|v| (v, Definite(true)))],
                ignore_own_size: [i.ignore_preferred_inline_size, false],
                ignore_own_bounds: [i.ignore_inline_bounds, false],
                ..Default::default()
            },
            QuestionKind::Measure(s) | QuestionKind::Layout(s) => s,
        };
        Self {
            source,
            space,
            intrinsic,
            is_layout,
        }
    }

    fn new(kind: &QuestionKind, source: Option<Source>) -> Self {
        let space = match kind {
            QuestionKind::Intrinsic(i) => ConstraintSpace {
                writing: i.writing,
                env: i.env,
                percent_basis: i.percent_basis,
                fixed: [None, i.definite_block.map(|v| (v, Definite(true)))],
                ignore_own_size: [i.ignore_preferred_inline_size, false],
                ignore_own_bounds: [i.ignore_inline_bounds, false],
                ..Default::default()
            },
            QuestionKind::Measure(s) | QuestionKind::Layout(s) => s.clone(),
        };
        Self {
            source,
            space,
            intrinsic: matches!(kind, QuestionKind::Intrinsic(_)),
            is_layout: matches!(kind, QuestionKind::Layout(_)),
        }
    }

    #[inline]
    fn needs_min(&self) -> bool {
        self.intrinsic || self.space.available[0] == Available::MinContent
    }

    fn ready(&self, ctx: &StepContext<'_>, known: [Option<U>; 2]) -> bool {
        matches!(
            ctx.tree.style(ctx.node).leaf_sizing,
            LeafSizing::Block { .. }
        ) || self.source.as_ref().is_none_or(|s| {
            s.prepare_measure_with_basis(
                known,
                self.space.percent_basis,
                self.is_layout,
                self.needs_min(),
            )
        })
    }

    fn read(
        &self,
        ctx: &StepContext<'_>,
        known: [Option<U>; 2],
        cb: &mut Option<&mut LeafCallback<'_>>,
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
        let answer = if let Some(callback) = cb.as_deref_mut() {
            callback(
                ctx.node,
                known,
                self.space.percent_basis,
                self.is_layout,
                self.needs_min(),
            )
            .map_err(LayoutRefusal::Leaf)?
        } else {
            let source = self.source.as_ref();
            source
                .ok_or(LeafFailure::Unavailable)
                .and_then(|source| {
                    source.measure_with_basis(
                        known,
                        self.space.percent_basis,
                        self.is_layout,
                        self.needs_min(),
                    )
                })
                .map_err(LayoutRefusal::Leaf)?
        };
        if !answer.valid(known) {
            return Err(LayoutRefusal::Leaf(LeafFailure::InvalidReply));
        }
        Ok(answer)
    }

    fn answer(
        &self,
        ctx: &StepContext<'_>,
        _budget: &mut Budget,
        mut cb: Option<&mut LeafCallback<'_>>,
    ) -> Result<Option<FrameAnswer>, LayoutRefusal> {
        if !ctx.tree.children(ctx.node).is_empty() || !ctx.tree.text(ctx.node).is_empty() {
            return Err(LayoutRefusal::Leaf(LeafFailure::HasChildren));
        }
        let style = ctx.tree.style(ctx.node);
        if matches!(
            style.leaf_sizing,
            LeafSizing::BlockText | LeafSizing::Button
        ) {
            let text = ctx.tree.text_style(ctx.node);
            if let Some(name) = text
                .properties
                .as_ref()
                .and_then(|props| props.unsupported_measurement(text, style.writing))
            {
                return Err(LayoutRefusal::UnlinkedSolver(name));
            }
        }
        let space = &self.space;
        let calc = ctx.tree.calc_table();
        let [top, right, bottom, left] =
            resolve_lengths(style.padding, [space.percent_basis[0]; 4], calc)?
                .map(|p| p.unwrap_or(ZERO).max(ZERO));
        let border = style.padding_edge_inset();
        let edges = [
            left + right + border.left + border.right,
            top + bottom + border.top + border.bottom,
        ];
        let content = |values: [LengthValue; 2]| -> Result<[Option<U>; 2], UnitDiagnostic> {
            if values == [LengthValue::Auto; 2] {
                return Ok([None, None]);
            }
            let values = resolve_lengths(values, space.percent_basis, calc)?;
            Ok([0, 1].map(|a| {
                values[a].map(|v| match style.box_sizing {
                    BoxSizing::ContentBox => (v - style.gutter_extent(a)).max(ZERO),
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
        let mut max = content(style.max_size)?.map(|v| v.unwrap_or(U::MAX));
        for a in 0..2 {
            if space.ignore_own_bounds[a] {
                min[a] = ZERO;
                max[a] = U::MAX;
            }
        }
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
        let opposed = [3, 1];
        if positioned
            && !style.leaf_sizing.is_replaced()
            && opposed.iter().all(|&i| style.inset[i] != LengthValue::Auto)
            && known[0].is_none()
            && (known[1].is_none() || style.aspect_ratio.is_none())
            && !self.intrinsic
        {
            known[0] = available_inline.map(|v| clamp(0, v));
        }
        if cb.is_none() && !self.ready(ctx, known) {
            return Ok(None);
        }
        let mut answer = self.read(ctx, known, &mut cb)?;
        let authored = AspectRatio::preferred(style.aspect_ratio)?;
        let natural_ratio = matches!(
            style.leaf_sizing,
            LeafSizing::Replaced {
                ratio_from_host: true
            }
        ) || authored.is_none();
        let natural = answer.ratio.filter(|_| natural_ratio);
        let natural_components = natural
            .filter(|_| style.leaf_sizing.is_replaced())
            .and_then(|ratio| ratio_components(ratio, answer.size));
        let authored = authored.filter(|_| !natural_ratio);
        let has_ratio = natural.is_some() || authored.is_some();
        let cyclic_inline =
            self.intrinsic && style.leaf_sizing.is_replaced() && space.percent_basis[0].is_none();
        // An ignored preferred size or ignored bounds take no cyclic branch.
        let cyclic_preferred =
            cyclic_inline && !space.ignore_own_size[0] && style.size[0].reads_basis(calc);
        let cyclic_maximum =
            cyclic_inline && !space.ignore_own_bounds[0] && style.max_size[0].reads_basis(calc);
        let round_trip_default = cyclic_preferred && style.size[0].is_percentage_in(calc);
        if style.leaf_sizing.is_replaced() && !answer.has_natural_size && has_ratio {
            // A ratio without a natural size fills a definite offer. Its inline
            // contributions start at zero, or keep the default object width at
            // max-content when a percentage inline size cannot resolve.
            answer.contributions[0].min_content = ZERO;
            if !style.size[0].reads_basis(calc) {
                answer.contributions[0].max_content = ZERO;
            }
        }
        // An authored ratio relates the sizing box; a natural ratio relates the content.
        let ratio_edges = if !natural_ratio && style.ratio_box_sizing() == BoxSizing::BorderBox {
            edges
        } else {
            [ZERO; 2]
        };
        let transfer = |axis: usize, value: U| -> Result<U, UnitDiagnostic> {
            let from = value + ratio_edges[axis];
            let to = match (natural, authored) {
                (Some(ratio), _) => transfer_natural(ratio, natural_components, axis, from)?,
                (None, Some(ratio)) => ratio.transfer(from, axis == 1),
                (None, None) => unreachable!("a ratio was selected"),
            };
            Ok((to - ratio_edges[1 - axis]).max(ZERO))
        };
        let size_for = |inline: U, block: U| -> Result<[U; 2], LayoutRefusal> {
            let mut size = [known[0].unwrap_or(inline), known[1].unwrap_or(block)];
            if has_ratio {
                if known[0].is_none() && known[1].is_some() {
                    size[0] = transfer(1, size[1])?;
                } else if known[1].is_none() {
                    if !answer.has_natural_size && known[0].is_none() {
                        size[0] = size[0].max(transfer(1, ZERO)?);
                    }
                    size[0] = clamp(0, size[0]);
                    size[1] = transfer(0, size[0])?;
                    let block = clamp(1, size[1]);
                    if known[0].is_none()
                        && (block != size[1]
                            || style.leaf_sizing.is_replaced()
                                && (answer.has_natural_size || positioned || round_trip_default))
                    {
                        size[0] = transfer(1, block)?;
                    }
                }
            }
            Ok([0, 1].map(|a| known[a].unwrap_or_else(|| clamp(a, size[a])) + edges[a]))
        };
        let intrinsic = answer.contributions[0];
        if self.intrinsic {
            let min_content = if cyclic_preferred || cyclic_maximum {
                // The browser's replaced contribution uses the inline minimum.
                // A direct flex item's transferred suggestion is resolved by flex.
                #[cfg(debug_assertions)]
                {
                    _budget.layout_work.cyclic_leaf_preferred += u32::from(cyclic_preferred);
                    _budget.layout_work.cyclic_leaf_maxima += u32::from(cyclic_maximum);
                }
                min[0] + edges[0]
            } else {
                size_for(intrinsic.min_content, answer.size[1])?[0]
            };
            return Ok(Some(FrameAnswer::Intrinsic(MinMaxSizes {
                min_content,
                max_content: size_for(intrinsic.max_content, answer.size[1])?[0],
            })));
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
                if cb.is_none() && !self.ready(ctx, constrained) {
                    return Ok(None);
                }
                measured = self.read(ctx, constrained, &mut cb)?;
                let mut revised = offered(&measured);
                revised[axis] = used[axis];
                size = size_for(revised[0], revised[1])?;
            }
        }
        if matches!(
            style.leaf_sizing,
            LeafSizing::Intrinsic | LeafSizing::Button
        ) && style.aspect_ratio.is_some()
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
            if cb.is_none() && !self.ready(ctx, final_known) {
                return Ok(None);
            }
            self.read(ctx, final_known, &mut cb)?.baseline
        };
        let baseline = baseline.map(|b| b + top + border.top);
        let [width, height] = size;
        Ok(Some(FrameAnswer::Layout(ctx.arena.insert(Fragment {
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
            border: style.border,
            scroll: ScrollContent::default().finish(
                style,
                LayoutSize { width, height },
                space.writing.reversed_physical_axes(),
            ),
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
        }))))
    }
}

impl SolverFrame for LeafFrame {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        match self.answer(ctx, budget, None) {
            Ok(Some(answer)) => FrameStep::Finish(answer),
            Ok(None) => {
                if self.source.as_ref().is_some_and(|s| s.yield_on_not_ready()) {
                    budget.charge(budget.remaining);
                }
                FrameStep::Continue
            }
            Err(error) => FrameStep::Refuse(error),
        }
    }
}
