//! One column of a multi-column flow, cut from the unbroken column content
//! (CSS Fragmentation 3 §§3–4). The content is laid out once at the column
//! width; a column is the band of it from the previous break to the break
//! this module chooses. A box the band cuts is a piece: it keeps the part of
//! its border box inside the band, fills to the column's end when it
//! continues, and its block-start and block-end decorations stay with its
//! first and last pieces (`box-decoration-break: slice`).
mod edges;
mod resume;
mod scope;
use edges::{edge_break, following_margin};
pub(super) mod leading;
use exact_layout::*;
use exact_layout_block::{is_inline, lines as line_output, positioned, sides};

type U = LayoutUnit;
const Z: U = U::ZERO;

fn point(x: U, y: U) -> LayoutPoint {
    LayoutPoint { x, y }
}

/// Break appeal, best last: a column breaks at the latest possible point of
/// the best appeal whose content before it fits.
const LAST_RESORT: u8 = 0;
const VIOLATES_AVOID: u8 = 1;
const VIOLATES_LINES: u8 = 2;
const PERFECT: u8 = 3;

/// Where a column resumes: its ordinal, the block offset in the unbroken
/// content where it starts, and the next ordinal of each box the previous
/// break cut. The default is the first column.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resume {
    column: u32,
    start: U,
    after: Option<Break>,
    open: Vec<(NodeKey, u32)>,
}

/// A break's identity, which its position alone does not give when boxes
/// have no block size: the box it is inside, the index of the child (or
/// line) after it, `u32::MAX` for a division of the box's own block size,
/// and whether it is the forced break that keeps the next margin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Break {
    pub owner: NodeKey,
    pub ordinal: u32,
    pub forced: bool,
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    /// Where the next column starts.
    pos: U,
    /// Where the content before the break ends.
    fit: U,
    appeal: u8,
    forced: bool,
    at: Break,
}

/// One column cut from unbroken content: its pieces at offsets from the
/// column's top, its used block size and where the next column resumes.
pub struct Column {
    pub children: Vec<PlacedChild>,
    pub next: Option<Resume>,
    /// For an unforced break, how much taller the column had to be to take
    /// the content up to the next break point no worse than the chosen one.
    pub shortage: Option<U>,
    /// Whether the chosen break broke a break-avoidance rule; balancing
    /// grows past it while it can.
    pub violates: bool,
    /// The farthest point of the unbroken content the cut read: the column
    /// end or the last break point it weighed.
    pub reach: U,
    /// Pieces this column inserted, released by `release` once the caller
    /// holds what it placed.
    inserted: Vec<FragmentId>,
}

impl Column {
    pub fn release(self, arena: &FragmentArena) {
        for id in self.inserted {
            arena.release(id);
        }
    }
}

/// The deepest box nesting a cut visits; deeper content is refused by
/// name, so no tree, however deep, exhausts the native stack.
pub const MAX_DEPTH: u32 = 64;

struct Cutter<'a, 'b> {
    ctx: &'a StepContext<'b>,
    depth: u32,
    start: U,
    end: U,
    candidates: Vec<Candidate>,
    done: bool,
    tallest: U,
    /// Whether the content holds a nested multi-column container.
    nested: bool,
    /// The break this column starts after, and whether the scan has passed
    /// it: a later break at the column's start is one only when a box lies
    /// between the two.
    after: Option<Break>,
    started: bool,
    /// The content's top-level children this cut may take: the run between
    /// two column spanners.
    segment: std::ops::Range<usize>,
}

fn refuse(reason: &'static str) -> LayoutRefusal {
    LayoutRefusal::UnsupportedFragmentation(reason)
}

fn inner_flow(tree: &dyn LayoutTree, node: NodeKey) -> bool {
    tree.style(node).establishes_columns()
        && (!tree.children(node).is_empty() || !tree.text(node).is_empty())
}

/// A box no break enters: it moves whole to the next column, and overflows
/// one it is taller than.
pub(crate) fn monolithic(tree: &dyn LayoutTree, node: NodeKey) -> bool {
    let style = tree.style(node);
    style.leaf_sizing == LeafSizing::Button
        || style.is_scroll_container()
        || style.leaf_sizing.is_replaced()
        || tree.has_measured_leaf(node)
        || !matches!(
            style.display,
            Display::Block | Display::Flex | Display::Grid
        )
        || inner_flow(tree, node)
}

/// Whether a flex or grid container's items stand in rows one below the
/// other, each starting at or below the previous one's end: its breaks are
/// between rows and inside items, as in block flow. A container with items side by side
/// moves whole, as the captured browser documents show.
fn stacked(arena: &FragmentArena, frag: &Fragment) -> bool {
    let mut previous: Option<(U, U)> = None;
    frag.children.iter().all(|c| {
        let child = arena.get(c.fragment);
        let (top, end) = (c.offset.y, c.offset.y + child.size.height);
        // An item at the top of an empty one before it stands beside it.
        let below = previous.is_none_or(|(t, e)| top >= e && (top > t || e > t));
        previous = Some((top, end));
        below
    })
}

fn bottom(frag: &Fragment, top: U) -> U {
    top + frag.size.height
}

/// The index to start visiting a box's children from for a band starting
/// at `y`: the first child that reaches `y`. Tops need not increase (a
/// negative margin lifts a child above its predecessor's end), so every
/// child before is read.
fn first_reaching(ctx: &StepContext<'_>, frag: &Fragment, top: U, y: U) -> usize {
    frag.children
        .iter()
        .position(|c| bottom(&ctx.arena.get(c.fragment), top + c.offset.y) >= y)
        .unwrap_or(frag.children.len())
}

impl Cutter<'_, '_> {
    fn push(&mut self, candidate: Candidate, holds_content: bool) {
        if self.done {
            return;
        }
        if Some(candidate.at) == self.after && candidate.pos == self.start {
            self.started = true;
            return;
        }
        // The boundary the column resumes after is spent: its other break
        // point, past a forced break's kept margin, is a last resort, taken
        // only when the box after the margin does not fit.
        let mut candidate = candidate;
        if self.after.is_some_and(|after| {
            (after.owner, after.ordinal) == (candidate.at.owner, candidate.at.ordinal)
                && after.ordinal != u32::MAX
        }) {
            candidate.appeal = LAST_RESORT;
        }
        let at_start = candidate.pos == self.start && self.started && holds_content;
        if candidate.pos < self.start || (candidate.pos == self.start && !at_start) {
            return;
        }
        // The scan ends at the first perfect point whose content does not
        // fit: no later point can be chosen, and balancing reads how much
        // more room it needed.
        if candidate.fit > self.end && candidate.appeal == PERFECT {
            self.done = true;
        }
        self.candidates.push(candidate);
    }

    /// Refuses what the cutter cannot place; `Ok(false)` for a box outside
    /// the flow (an absolute box the columns solver places, at the top level
    /// only).
    fn check(&self, node: NodeKey, parent: &Fragment) -> Result<bool, LayoutRefusal> {
        let style = self.ctx.tree.style(node);
        let top_level = parent.node == self.ctx.node;
        super::scope::fragment_child(self.ctx.tree, self.ctx.node, node, parent.node)?;
        if positioned(style) {
            if !top_level {
                let tree = self.ctx.tree;
                let direct = tree.parent(parent.node) == Some(self.ctx.node)
                    && super::positioned_flow::can_place(
                        tree.style(parent.node),
                        tree.style(self.ctx.node),
                    );
                let indefinite_item = tree.style(parent.node).display != Display::Block
                    && !(matches!(style.inset[0], LengthValue::Px(_))
                        && matches!(style.inset[3], LengthValue::Px(_)));
                if !direct
                    || indefinite_item
                    || ((!tree.text(node).is_empty() || !tree.children(node).is_empty())
                        && !(parent.overflow.y + parent.overflow.height <= parent.size.height
                            && style.position == Position::Absolute
                            && matches!(style.inset[0], LengthValue::Px(_))
                            && matches!(style.inset[3], LengthValue::Px(_))
                            && style.size.iter().all(|s| matches!(s, LengthValue::Px(_)))))
                    || style.size.iter().any(|s| s.is_percentage())
                    || (style.inset[0] == LengthValue::Auto
                        && style.inset[2] == LengthValue::Auto
                        && !matches!(style.margin[0], LengthValue::Auto | LengthValue::Px(0.)))
                {
                    return Err(refuse("positioned subtree in fragmented flow"));
                }
            }
            return Ok(false);
        }
        if style.position == Position::Relative
            && style.inset.iter().any(|inset| *inset != LengthValue::Auto)
        {
            return Err(refuse("relative positioning across columns"));
        }
        if style.column_style().spans_all && !top_level {
            return Err(refuse("column spanner inside a child"));
        }
        Ok(true)
    }

    /// A grid container with items side by side divides at the column end
    /// when every item the end crosses is an empty box that divides there
    /// too; otherwise it moves whole, as a flex row does.
    fn slice_parallel(&mut self, frag: &Fragment, top: U, avoid: bool) {
        let ctx = self.ctx;
        let floor = (top + frag.border.top + frag.padding.top).max(self.start);
        let ceiling = bottom(frag, top) - frag.border.bottom - frag.padding.bottom;
        if !(floor < self.end && self.end < ceiling) {
            return;
        }
        let divides = frag.children.iter().all(|c| {
            let item = ctx.arena.get(c.fragment);
            let item_top = top + c.offset.y;
            let crossed = item_top < self.end && self.end < bottom(&item, item_top);
            !crossed
                || (positioned(ctx.tree.style(item.node))
                    && super::positioned_flow::aligned_leaf(ctx, &item).is_some())
                || (item.children.is_empty()
                    && item.lines.is_none()
                    && !monolithic(ctx.tree, item.node)
                    && !ctx.tree.style(item.node).column_style().avoid_inside)
        });
        if divides {
            let avoid = avoid || ctx.tree.style(frag.node).column_style().avoid_inside;
            let at = Break {
                owner: frag.node,
                ordinal: u32::MAX,
                forced: false,
            };
            let candidate = Candidate {
                pos: self.end,
                fit: self.end,
                appeal: if avoid { VIOLATES_AVOID } else { PERFECT },
                forced: false,
                at,
            };
            self.push(candidate, false);
        }
    }

    /// Gathers the break points of a box at `top` in document order, until
    /// the first whose content does not fit.
    fn scan(&mut self, frag: &Fragment, top: U, avoid: bool) -> Result<(), LayoutRefusal> {
        if self.depth >= MAX_DEPTH {
            return Err(refuse("boxes nested deeper than a cut visits"));
        }
        self.depth += 1;
        let result = self.scan_box(frag, top, avoid);
        self.depth -= 1;
        result
    }

    fn block_end(&mut self, frag: &Fragment, top: U, content_end: U, avoid: bool) {
        let ctx = self.ctx;
        // The column's end inside the box's own block size and past its
        // last child: the box divides there.
        let floor = (top + frag.border.top + frag.padding.top).max(self.start);
        let ceiling = bottom(frag, top) - frag.border.bottom - frag.padding.bottom;
        if self.end >= content_end
            && floor < self.end
            && self.end < ceiling
            && frag.node != ctx.node
        {
            let avoid = avoid || ctx.tree.style(frag.node).column_style().avoid_inside;
            let at = Break {
                owner: frag.node,
                ordinal: u32::MAX,
                forced: false,
            };
            let candidate = Candidate {
                pos: self.end,
                fit: self.end,
                appeal: if avoid { VIOLATES_AVOID } else { PERFECT },
                forced: false,
                at,
            };
            self.push(candidate, false);
        }
    }

    fn scan_box(&mut self, frag: &Fragment, top: U, avoid: bool) -> Result<(), LayoutRefusal> {
        let ctx = self.ctx;
        if let Some(lines) = frag.lines {
            // Inline pieces and atomic inlines go with the line their top is
            // on; a block beside lines is not cut.
            if frag.children.iter().any(|c| {
                let node = ctx.arena.get(c.fragment).node;
                !is_inline(ctx.tree.style(node))
            }) {
                return Err(refuse("lines beside a block across columns"));
            }
            let text = ctx.tree.text_style(frag.node);
            let [orphans, widows] = [text.orphans, text.widows].map(|n| usize::from(n.0.get()));
            let boxes = line_output::line_boxes(&ctx.arena.lines(lines));
            self.tallest = boxes.iter().fold(self.tallest, |t, &(_, h)| t.max(h));
            if let Some(&(first_top, first_height)) = boxes.first() {
                self.tallest = self.tallest.max(first_top + first_height);
            }
            // A paragraph too short to keep `orphans` lines before a break
            // and `widows` after it keeps `orphans`: a break with as many
            // before it is no violation, as the pinned browser balances.
            let unsatisfiable = boxes.len() < orphans + widows;
            let first = boxes.partition_point(|&(y, _)| top + y < self.start);
            let content_top = top + frag.border.top + frag.padding.top;
            for j in first..boxes.len() {
                let (before, after) = (j - first, boxes.len() - j);
                // Before the first line the content before the break is the
                // box's own block-start edge.
                let fit = match j.checked_sub(1) {
                    Some(previous) => top + boxes[previous].0 + boxes[previous].1,
                    None => content_top,
                };
                let appeal = if j == 0 {
                    LAST_RESORT
                } else if avoid {
                    VIOLATES_AVOID
                } else if before < orphans || (after < widows && !unsatisfiable) {
                    VIOLATES_LINES
                } else {
                    PERFECT
                };
                let at = Break {
                    owner: frag.node,
                    ordinal: j as u32,
                    forced: false,
                };
                self.push(
                    Candidate {
                        pos: top + boxes[j].0,
                        fit,
                        appeal,
                        forced: false,
                        at,
                    },
                    false,
                );
                if self.done {
                    return Ok(());
                }
            }
            let last = boxes.last().map_or(content_top, |&(y, h)| top + y + h);
            self.block_end(frag, top, last, avoid);
            return Ok(());
        }
        if frag.children.is_empty() {
            // An empty content box has no break between its two decorated edges.
            let edges =
                frag.border.top + frag.padding.top + frag.padding.bottom + frag.border.bottom;
            if frag.size.height == edges {
                self.tallest = self.tallest.max(edges);
            }
        }
        let start = first_reaching(ctx, frag, top, self.start);
        let mut content_end = U::MIN;
        let mut previous: Option<(FragmentId, U, bool)> = None;
        for (index, c) in frag.children.iter().enumerate().skip(start) {
            if frag.node == ctx.node && !self.segment.contains(&index) {
                continue;
            }
            let child = ctx.arena.get(c.fragment);
            if !self.check(child.node, frag)? {
                continue;
            }
            let style = ctx.tree.style(child.node);
            let child_top = top + c.offset.y;
            let child_bottom = bottom(&child, child_top);
            // A float is beside the flow: the only break point between it
            // and the sibling before it is a forced one.
            let float = style.float != FloatSide::None;
            if previous.is_none()
                && frag.node == ctx.node
                && !float
                && child_top > top
                && self.after.is_none()
                && child.lines.is_none()
                && monolithic(ctx.tree, child.node)
                && ((index == 0 && child.children.is_empty() && child.out_of_flow.is_empty())
                    || (self.segment.start == 0
                        && child.size.height == Z
                        && ctx.tree.style(ctx.node).column_style().fill == ColumnFill::Balance))
            {
                // A first monolithic box and its leading margin set a
                // balancing floor. Under a smaller cap the margin ends the
                // first column and the box moves whole to the next.
                self.tallest = self.tallest.max(child_bottom - top);
                if child_bottom > self.end {
                    self.push(
                        Candidate {
                            pos: child_top,
                            fit: top,
                            appeal: PERFECT,
                            forced: false,
                            at: Break {
                                owner: frag.node,
                                ordinal: index as u32,
                                forced: false,
                            },
                        },
                        false,
                    );
                }
            }
            if let Some((id, fit, holds_content)) = previous {
                let before = edge_break(ctx, id, 1);
                let after = if float {
                    ColumnBreak::Auto
                } else {
                    edge_break(ctx, c.fragment, 0)
                };
                let forced = before == ColumnBreak::Force || after == ColumnBreak::Force;
                let margin = sides(
                    style.margin,
                    Some(frag.size.width - frag.padding.left - frag.padding.right),
                    ctx.tree.calc_table(),
                )
                .map_err(|_| refuse("margin across a break"))?;
                let avoided = avoid || before == ColumnBreak::Avoid || after == ColumnBreak::Avoid;
                let at = Break {
                    owner: frag.node,
                    ordinal: index as u32,
                    forced: false,
                };
                if forced {
                    // A forced break keeps the following margin (a negative one
                    // is not kept above the column top); the box
                    // can still move on past it, truncating it.
                    let kept = following_margin(ctx, child.clone(), margin.top)?;
                    if monolithic(ctx.tree, child.node) {
                        self.tallest = self.tallest.max(kept + child.size.height);
                    }
                    let candidate = Candidate {
                        pos: (child_top - kept).max(fit),
                        fit,
                        appeal: PERFECT,
                        forced,
                        at: Break { forced, ..at },
                    };
                    self.push(candidate, holds_content);
                }
                let appeal = if avoided && !forced {
                    VIOLATES_AVOID
                } else {
                    PERFECT
                };
                if !float {
                    // A negative margin lifts the box above the content
                    // before it: the next column starts where that ends.
                    let candidate = Candidate {
                        pos: child_top.max(fit),
                        fit,
                        appeal,
                        forced: false,
                        at,
                    };
                    self.push(candidate, holds_content);
                }
            }
            if self.done {
                return Ok(());
            }
            content_end = content_end.max(child_bottom);
            if style.leaf_sizing == LeafSizing::Button && !style.is_scroll_container() {
                for p in child.children.iter() {
                    let node = ctx.arena.get(p.fragment).node;
                    let item = ctx.tree.style(node);
                    // An independent subtree moves with the control. A percentage
                    // still needs the containing fragment that supplied its basis.
                    if positioned(item) && item.size.iter().any(|size| size.is_percentage()) {
                        self.check(node, &child)?;
                    }
                }
            }
            let parallel = style.display != Display::Block && !stacked(&ctx.arena, &child);
            if parallel
                && child.children.iter().any(|p| {
                    let item = ctx.arena.get(p.fragment);
                    let s = ctx.tree.style(item.node);
                    if !positioned(s) {
                        return false;
                    }
                    let contained = frag.node == ctx.node
                        && style.position == Position::Relative
                        && !style.is_scroll_container()
                        && item.children.is_empty()
                        && item.lines.is_none()
                        && s.position == Position::Absolute
                        && matches!(s.inset[0], LengthValue::Px(_))
                        && matches!(s.inset[3], LengthValue::Px(_))
                        && matches!(s.size[0], LengthValue::Px(_))
                        && p.offset.y >= Z
                        && (p.offset.y + item.size.height <= child.size.height
                            || super::positioned_flow::can_place(style, ctx.tree.style(ctx.node)));
                    (ctx.tree.parent(item.node) != Some(child.node)
                        && s.inset[0] == LengthValue::Auto
                        && s.inset[2] == LengthValue::Auto)
                        || s.establishes_columns()
                        || (s.size.iter().any(|v| v.is_percentage()) && !contained)
                })
            {
                return Err(refuse("positioned contents of parallel column flows"));
            }
            let item_container = matches!(style.display, Display::Flex | Display::Grid);
            if parallel
                && item_container
                && !monolithic(ctx.tree, child.node)
                && child_bottom > self.start
            {
                if scope::parallel_items(ctx, &child, style) {
                    scope::check_parallel_edges(ctx, &child, &child, Z, self.depth, [true; 2])?;
                }
                self.slice_parallel(&child, child_top, avoid);
                if self.done {
                    return Ok(());
                }
            }
            if style.establishes_columns() {
                self.check_nested_column(frag, &child, child_top, previous)?;
            }
            if parallel || monolithic(ctx.tree, child.node) {
                self.tallest = self.tallest.max(child.size.height);
            } else if child_bottom > self.start {
                // Balancing takes a box that avoids breaks inside for one
                // that has none.
                if style.column_style().avoid_inside {
                    self.tallest = self.tallest.max(child.size.height);
                }
                let avoid = avoid || style.column_style().avoid_inside;
                self.scan(&child, child_top, avoid)?;
                if self.done {
                    return Ok(());
                }
            }
            if !float {
                // A resumed first child still precedes the next boundary
                // when it has zero height and both starts coincide.
                self.started |= self
                    .after
                    .is_some_and(|at| at.owner == frag.node && at.ordinal == index as u32);
                previous = Some((c.fragment, child_bottom, self.started));
            } else if let Some(p) = &mut previous {
                // A forced break before the float is offered once; the next
                // boundary is after the float.
                if edge_break(ctx, p.0, 1) == ColumnBreak::Force {
                    *p = (c.fragment, p.1, self.started);
                }
            }
        }
        self.block_end(frag, top, content_end, avoid);
        Ok(())
    }
}

/// The tallest piece of the content no break enters: a monolithic box or a
/// line box. Balancing never chooses a column shorter. Refused for content
/// holding a nested multi-column container, which the browser balances
/// through and this cutter does not divide.
pub fn tallest_unbreakable(
    ctx: &StepContext<'_>,
    content: &Fragment,
    segment: std::ops::Range<usize>,
) -> Result<U, LayoutRefusal> {
    let mut cutter = Cutter {
        depth: 0,
        segment,
        ctx,
        start: Z,
        end: U::MAX,
        candidates: Vec::new(),
        done: false,
        tallest: Z,
        nested: false,
        after: None,
        started: true,
    };
    cutter.scan(content, Z, false)?;
    if cutter.nested {
        return Err(refuse("a nested multi-column container in a balanced row"));
    }
    Ok(cutter.tallest)
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum CutPurpose {
    Balance,
    Place { balanced_tracks: bool },
    PlaceNaturalSequential,
    PlaceDefiniteSequential,
}

struct Pieces<'a, 'b> {
    single_row: bool,
    ctx: &'a StepContext<'b>,
    start: U,
    end: U,
    stop: Option<U>,
    stop_at: Option<Break>,
    after: Option<Break>,
    open: &'a [(NodeKey, u32)],
    next: Vec<(NodeKey, u32)>,
    inserted: Vec<FragmentId>,
    depth: u32,
    purpose: CutPurpose,
    /// Whether the chosen break is a forced one.
    stop_forced: bool,
    stop_perfect: bool,
    /// The first column, which also holds what a negative margin lifts
    /// above the content's top.
    first: bool,
    /// Inside a box placed from its own top though that is above the
    /// column's start: the first column's, or one after the break that a
    /// negative margin lifts above it.
    lifted: bool,
}

impl Drop for Pieces<'_, '_> {
    fn drop(&mut self) {
        for id in self.inserted.drain(..) {
            self.ctx.arena.release(id);
        }
    }
}

impl Pieces<'_, '_> {
    /// A float or positioned box, whose place is not in flow order.
    fn beside(&self, c: &PlacedChild) -> bool {
        let style = self.ctx.tree.style(self.ctx.arena.get(c.fragment).node);
        style.float != FloatSide::None || positioned(style)
    }

    fn child(
        &mut self,
        c: &PlacedChild,
        (parent, index): (NodeKey, u32),
        top: U,
        parent_top: U,
    ) -> Result<Option<PlacedChild>, LayoutRefusal> {
        let frag = self.ctx.arena.get(c.fragment);
        let style = self.ctx.tree.style(frag.node);
        let absolute = positioned(style);
        if absolute
            && (parent == self.ctx.node
                || self.purpose == CutPurpose::Balance
                || self.single_row
                    && self.ctx.tree.parent(parent) == Some(self.ctx.node)
                    && super::positioned_flow::can_place(
                        self.ctx.tree.style(parent),
                        self.ctx.tree.style(self.ctx.node),
                    ))
        {
            return Ok(None);
        }
        let float = style.float != FloatSide::None;
        let bottom = bottom(&frag, top);
        // The unbroken containing block has already resolved the child's
        // insets. A fragment of that block carries the part of the child in
        // its own band. An independently laid out subtree can move whole.
        if absolute {
            let stop = self.stop.unwrap_or(U::MAX);
            if top >= stop || (top < self.start && bottom <= self.start) {
                return Ok(None);
            }
            if (top >= self.start || self.first) && bottom <= stop {
                return Ok(Some(PlacedChild {
                    fragment: c.fragment,
                    offset: point(c.offset.x, top - parent_top),
                }));
            }
            if (!frag.children.is_empty()
                && super::positioned_flow::aligned_leaf(self.ctx, &frag).is_none())
                || frag.lines.is_some()
                || monolithic(self.ctx.tree, frag.node)
                || style.column_style().clone_decorations
            {
                return Err(refuse("positioned contents across a column boundary"));
            }
        }
        let holds_break = self
            .stop_at
            .map(|at| at.owner)
            .is_some_and(|mut owner| loop {
                if owner == frag.node {
                    break true;
                }
                if owner == self.ctx.node {
                    break false;
                }
                match self.ctx.tree.parent(owner) {
                    Some(parent) => owner = parent,
                    None => break false,
                }
            });
        let later = !absolute
            && match self.stop_at {
                Some(at) if at.owner == parent && at.ordinal != u32::MAX && !float => {
                    index >= at.ordinal
                }
                _ => self
                    .stop
                    .is_some_and(|stop| top > stop || (top == stop && !holds_break)),
            };
        let earlier = !absolute
            && match self.after {
                Some(at) if at.owner == parent && at.ordinal != u32::MAX && !float => {
                    index < at.ordinal
                }
                _ => bottom <= self.start && top < self.start && !self.first && !self.lifted,
            };
        // A box of a class the cutter cannot divide, moved whole to the
        // next column only because it crosses this one's end, is divided
        // there by the browser: refused by name.
        let pushed = later && !self.stop_forced && top >= self.start && top < self.end;
        if self.purpose != CutPurpose::Balance
            && pushed
            && bottom > self.end
            && !(style.establishes_columns() && style.column_style().avoid_inside)
        {
            self.refuse_crossing(&frag, style, false)?;
        }
        if self.purpose != CutPurpose::Balance && !earlier && !absolute {
            if !later && self.overlapping_forced_flex_items(&frag, style) {
                return Err(refuse("forced break between overlapping column flex items"));
            }
            if parent == self.ctx.node
                && !later
                && !holds_break
                && top > self.start
                && top >= self.end
                && bottom > top
            {
                return Err(refuse("leading margin beyond an unbroken column"));
            }
            if later
                && !self.stop_forced
                && self.stop == Some(top)
                && top > self.end
                && matches!(style.display, Display::Flex | Display::Grid)
                && self.ctx.tree.text(frag.node).is_empty()
                && frag
                    .children
                    .iter()
                    .all(|c| monolithic(self.ctx.tree, self.ctx.arena.get(c.fragment).node))
                && self
                    .stop_at
                    .is_some_and(|b| b.owner == parent && b.ordinal == index)
            {
                return Err(refuse("flex or grid box after a discarded column margin"));
            }
            if self.stop_forced
                && holds_break
                && style.display == Display::Block
                && self.purpose == CutPurpose::PlaceNaturalSequential
                && self.ctx.tree.parent(self.ctx.node).is_some_and(|n| {
                    matches!(
                        self.ctx.tree.style(n).display,
                        Display::Flex | Display::Grid
                    )
                })
            {
                return Err(refuse(
                    "forced break within an intrinsically sized sequential column item",
                ));
            }
            if self.stop_forced && holds_break && style.display == Display::Flex {
                return Err(refuse(
                    "forced break inside a fragmented flex item container",
                ));
            }
            if self.stop_forced
                && later
                && top < self.end
                && self.end < bottom
                && matches!(style.display, Display::Grid | Display::Flex)
                && !stacked(&self.ctx.arena, &frag)
                && frag.children.iter().any(|p| {
                    let item = self.ctx.arena.get(p.fragment);
                    self.ctx.tree.style(item.node).column_style().breaks[0] == ColumnBreak::Force
                        && item.scroll.as_deref().is_some_and(|s| {
                            top + p.offset.y + s.overflow.y + s.overflow.height > self.end
                        })
                })
            {
                return Err(refuse(
                    "forced scrolling flex or grid item across a column boundary",
                ));
            }
        }
        if later || earlier {
            return Ok(None);
        }
        // A box the chosen break is inside has content after it, whatever
        // its own block size.
        let continues = self.stop.is_some_and(|stop| bottom > stop) || holds_break;
        let open = self
            .open
            .iter()
            .find(|(node, _)| *node == frag.node)
            .map(|&(_, index)| index);
        // A box no break enters is placed whole in the column it starts in,
        // even where a float beside it divides at the column end.
        let whole = monolithic(self.ctx.tree, frag.node);
        let after_break = matches!(self.after, Some(at)
            if at.owner == parent && at.ordinal != u32::MAX && !float && index >= at.ordinal);
        let lifted = self.first || self.lifted || (after_break && top < self.start);
        let before_start = top < self.start && !lifted;
        if whole && before_start {
            return Ok(None);
        }
        if self.purpose != CutPurpose::Balance && bottom > self.end && top < self.end {
            if whole
                && parent == self.ctx.node
                && index == 0
                && self.first
                && top > self.start
                && (!frag.children.is_empty() || frag.lines.is_some())
            {
                return Err(refuse(
                    "leading margin and populated monolithic box across a column end",
                ));
            }
            if !continues
                && !whole
                && style.display == Display::Block
                && frag.children.iter().any(|c| {
                    let child = self.ctx.arena.get(c.fragment);
                    let y = top + c.offset.y;
                    !positioned(self.ctx.tree.style(child.node))
                        && y < self.end
                        && y + child.size.height > self.end
                        && monolithic(self.ctx.tree, child.node)
                })
            {
                return Err(refuse(
                    "uncut block containing an indivisible box across the column end",
                ));
            }
            self.refuse_crossing(&frag, style, continues)?;
        }
        if !before_start && (whole || !continues) && open.is_none() {
            if self.purpose != CutPurpose::Balance
                && parent == self.ctx.node
                && self.displaced_positioned_overflow(&frag)
            {
                return Err(refuse(
                    "positioned inline overflow in a later scrolling column",
                ));
            }
            let mut fragment = c.fragment;
            if self.purpose != CutPurpose::Balance
                && parent == self.ctx.node
                && style.establishes_columns()
                && style.column_style().fill == ColumnFill::Auto
                && style.size[1] == LengthValue::Auto
                && !style.is_scroll_container()
            {
                // The empty inner track consumes the rest of this outer
                // fragmentainer for overflow only. Its border box stays natural.
                let extent = (self.end.max(self.start + U::from_raw(64)) - top).max(Z);
                if inner_flow(self.ctx.tree, frag.node) {
                    if frag.overflow.y + frag.overflow.height < extent {
                        return Err(refuse(
                            "unfilled sequential track inside a populated column",
                        ));
                    }
                } else if extent <= frag.size.height
                    && extent > frag.size.height - frag.border.bottom
                {
                    return Err(refuse(
                        "an inner column track ending in its block-end border",
                    ));
                }
                if frag.overflow.y + frag.overflow.height < extent {
                    let mut piece = (*frag).clone();
                    piece.overflow.height = extent - piece.overflow.y;
                    fragment = self.ctx.arena.insert(piece);
                    self.inserted.push(fragment);
                }
            }
            return Ok(Some(PlacedChild {
                offset: point(c.offset.x, top - parent_top),
                fragment,
            }));
        }
        if self.purpose != CutPurpose::Balance
            && !(self.single_row
                && parent == self.ctx.node
                && super::positioned_flow::can_place(style, self.ctx.tree.style(self.ctx.node)))
            && frag.children.iter().any(|p| {
                let child = self.ctx.arena.get(p.fragment);
                positioned(self.ctx.tree.style(child.node))
                    && (p.offset.y < Z || p.offset.y + child.size.height > frag.size.height)
            })
        {
            return Err(refuse(
                "positioned box outside its fragmented containing block",
            ));
        }
        if self.purpose != CutPurpose::Balance
            && continues
            && style.display == Display::Block
            && self.early_inline_overflow(&frag, top)
        {
            return Err(refuse("zero-height inline overflow in a divided block"));
        }
        let piece_top = if lifted { top } else { top.max(self.start) };
        let piece_bottom = if continues {
            self.end.max(piece_top)
        } else {
            bottom
        };
        if self.purpose != CutPurpose::Balance
            && style.column_style().clone_decorations
            && (continues || open.is_some())
        {
            return Err(refuse("a cloned box decoration across a column boundary"));
        }
        if self.purpose != CutPurpose::Balance && continues && !self.stop_forced {
            if style.display == Display::Flex
                && !self.ctx.tree.text(frag.node).is_empty()
                && !self.empty_flex_tail(&frag, parent)
                && !self.shares_line_cut(&frag, style)
            {
                return Err(refuse("anonymous flex paragraph across a column break"));
            }
            if !absolute
                && style.size[1].is_percentage_in(self.ctx.tree.calc_table())
                && !self.supported_percentage(&frag, parent)
            {
                return Err(refuse("percentage block size across a column break"));
            }
            if frag.lines.is_some()
                && self.ctx.tree.text_style(frag.node).white_space == WhiteSpace::Normal
                && style.size[1] != LengthValue::Auto
                && self.stop_at.is_some_and(|at| {
                    at.owner == frag.node && at.ordinal > 0 && at.ordinal != u32::MAX
                })
            {
                return Err(refuse(
                    "line break within a paragraph of independent block size",
                ));
            }
            if frag.lines.is_some()
                && self.ctx.tree.text_style(frag.node).white_space == WhiteSpace::Normal
                && bottom <= self.end
                && self.stop_at.is_some_and(|at| {
                    at.owner == frag.node && at.ordinal > 0 && at.ordinal != u32::MAX
                })
            {
                return Err(refuse(
                    "interior line break in a paragraph that fits the column",
                ));
            }
            if frag.lines.is_some()
                && (self.stop == Some(top)
                    && top > self.start
                    && self.ctx.tree.text_style(frag.node).white_space == WhiteSpace::Normal
                    || self.stop.is_some_and(|stop| stop >= self.end)
                    || style.size[1] != LengthValue::Auto)
                && self
                    .stop_at
                    .is_some_and(|at| at.owner == frag.node && at.ordinal == 0)
            {
                return Err(refuse("column break before the first paragraph line"));
            }
        }
        let index = match open {
            Some(index) => index,
            None if before_start => return Err(refuse("stale block continuation")),
            None => 0,
        };
        if self.depth >= MAX_DEPTH {
            return Err(refuse("boxes nested deeper than a cut visits"));
        }
        self.depth += 1;
        let mut children = Vec::new();
        let first = if lifted {
            0
        } else {
            first_reaching(self.ctx, &frag, top, self.start)
        };
        let outer = std::mem::replace(&mut self.lifted, lifted);
        for (i, grandchild) in frag.children.iter().enumerate().skip(first) {
            let top = top + grandchild.offset.y;
            if self.stop.is_some_and(|stop| top > stop) && !self.beside(grandchild) {
                break;
            }
            match self.child(grandchild, (frag.node, i as u32), top, piece_top) {
                Ok(Some(placed)) => children.push(placed),
                Ok(None) => (),
                Err(refusal) => {
                    self.depth -= 1;
                    self.lifted = outer;
                    return Err(refusal);
                }
            }
        }
        self.depth -= 1;
        self.lifted = outer;
        let mut baselines = Baselines::default();
        let lines = frag.lines.map(|lines| {
            let (records, kept) = line_output::cut_lines_with_baselines(
                &self.ctx.arena.lines(lines),
                self.start - top,
                self.stop.map_or(U::MAX, |stop| stop - top),
                top - piece_top,
            );
            baselines = kept;
            // Cutting is outside the bound on a run: a piece's lines are interned whole.
            let (mut lookup, arena) = (LineIntern::of(records), &self.ctx.arena);
            loop {
                if let Some(id) = arena.poll_lines(&mut lookup, &mut Budget::new(u32::MAX)) {
                    break id;
                }
            }
        });
        // A continuing piece reaches the column end, or the end of a line
        // or a box no break enters that it holds, if that is lower.
        let cut = lines.map(|id| self.ctx.arena.lines(id));
        let line_ends = cut.iter().flat_map(|lines| lines.iter());
        let held = children
            .iter()
            .map(|p| p.offset.y + self.ctx.arena.get(p.fragment).size.height)
            .chain(line_ends.map(|line| line.origin.y + line.height))
            .max()
            .map_or(piece_top, |end| piece_top + end);
        let piece_bottom = if continues {
            piece_bottom.max(held)
        } else {
            piece_bottom
        };
        let size = LayoutSize {
            width: frag.size.width,
            height: piece_bottom - piece_top,
        };
        // The piece's overflow is its own border box, the lines it holds
        // and its pieces' overflow: not the whole box's.
        let mut overflow = LayoutRect {
            width: size.width,
            height: size.height,
            ..LayoutRect::default()
        };
        if let Some(lines) = &cut {
            for line in lines.iter() {
                overflow = union(overflow, line.bounds());
            }
        }
        for placed in &children {
            let child = self.ctx.arena.get(placed.fragment);
            let style = self.ctx.tree.style(child.node);
            super::include_baselines(&mut baselines, &child, style, placed.offset.y);
            let rect = child.overflow_for_parent(style);
            overflow = union(
                overflow,
                LayoutRect {
                    x: rect.x + placed.offset.x,
                    y: rect.y + placed.offset.y,
                    ..rect
                },
            );
        }
        let mut border = frag.border;
        let mut padding = frag.padding;
        if index > 0 {
            (border.top, padding.top) = (Z, Z);
        }
        if continues {
            (border.bottom, padding.bottom) = (Z, Z);
            self.next.push((frag.node, index + 1));
        }
        let id = self.ctx.arena.insert(Fragment {
            index,
            size,
            children: children.into(),
            lines,
            overflow,
            border,
            padding,
            baselines,
            break_token: None,
            scroll: None,
            ..(*frag).clone()
        });
        if let Some(lines) = lines {
            self.ctx.arena.release_lines(lines);
        }
        self.inserted.push(id);
        Ok(Some(PlacedChild {
            offset: point(c.offset.x, piece_top - parent_top),
            fragment: id,
        }))
    }
}

pub(super) fn union(a: LayoutRect, b: LayoutRect) -> LayoutRect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    LayoutRect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// Cuts a column from the top-level children in `segment` only.
///
/// Balancing probes search for the height. Publication judges unsupported
/// divisions at the height actually used.
pub fn column_in(
    ctx: &StepContext<'_>,
    content: &Fragment,
    resume: &Resume,
    limit: U,
    segment: std::ops::Range<usize>,
    purpose: CutPurpose,
) -> Result<Column, LayoutRefusal> {
    if segment == (0..1) {
        if let Some(column) = leading::split(ctx, content, resume, limit) {
            return Ok(column);
        }
    }
    let start = resume.start;
    let end = start + limit;
    let mut cutter = Cutter {
        depth: 0,
        segment: segment.clone(),
        ctx,
        start,
        end,
        candidates: Vec::new(),
        done: false,
        tallest: Z,
        nested: false,
        after: resume.after,
        started: resume.after.is_none(),
    };
    cutter.scan(content, Z, false)?;
    let content_end = content
        .children
        .iter()
        .enumerate()
        .filter(|(i, _)| segment.contains(i))
        .map(|(_, c)| (ctx.arena.get(c.fragment), c.offset.y))
        .filter(|(f, _)| !positioned(ctx.tree.style(f.node)))
        .map(|(f, top)| bottom(&f, top))
        .max()
        .unwrap_or(Z)
        .max(content.lines.map_or(Z, |lines| {
            line_output::line_boxes(&ctx.arena.lines(lines))
                .last()
                .map_or(Z, |&(y, h)| y + h)
        }));
    let fitting = || {
        cutter
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| c.fit <= end)
    };
    let chosen = if let Some((i, forced)) = fitting().find(|(_, c)| c.forced) {
        Some((i, *forced))
    } else if content_end <= end {
        None
    } else {
        fitting()
            .max_by_key(|(i, c)| (c.appeal, c.pos, *i))
            .map(|(i, c)| (i, *c))
            .or_else(|| {
                cutter.candidates.first().map(|c| {
                    let c = Candidate {
                        appeal: LAST_RESORT,
                        ..*c
                    };
                    (0, c)
                })
            })
    };
    // How much taller the column had to be to reach the next point no worse
    // than the chosen one, or the content's end.
    let shortage = chosen.filter(|(_, c)| !c.forced).map(|(i, c)| {
        let next = cutter.candidates[i + 1..]
            .iter()
            .find(|n| n.appeal >= c.appeal && n.fit > end)
            .map_or(content_end, |n| n.fit);
        (next - end).max(U::from_raw(1))
    });
    // Balancing stretches past a broken break-avoidance rule, not past a
    // line rule, as the pinned browser does.
    let violates = chosen.is_some_and(|(_, c)| !c.forced && c.appeal == VIOLATES_AVOID);
    // Balancing grows a column whose break violates a rule until it reaches
    // the next perfect point, or the content's end.
    let shortage = match chosen {
        Some((i, _)) if violates => {
            let next = cutter.candidates[i + 1..]
                .iter()
                .find(|n| n.appeal == PERFECT && n.fit > end)
                .map_or(content_end, |n| n.fit);
            Some((next - end).max(U::from_raw(1)))
        }
        _ => shortage,
    };
    let reach = cutter
        .candidates
        .iter()
        .map(|c| c.pos.max(c.fit))
        .fold(end, U::max);
    let chosen = chosen.map(|(_, c)| c);
    let stop = chosen.map(|c| c.pos);
    let mut pieces = Pieces {
        single_row: segment.start == 0 && segment.end == content.children.len(),
        ctx,
        start,
        end,
        stop,
        stop_at: chosen.map(|c| c.at),
        stop_forced: chosen.is_some_and(|c| c.forced),
        stop_perfect: chosen.is_some_and(|c| c.appeal == PERFECT),
        after: resume.after,
        open: &resume.open,
        next: Vec::new(),
        inserted: Vec::new(),
        depth: 0,
        purpose,
        first: resume.after.is_none() && resume.open.is_empty() && start == Z,
        lifted: false,
    };
    let mut children = Vec::new();
    let first = if pieces.first {
        0
    } else {
        first_reaching(ctx, content, Z, start)
    };
    for (i, c) in content.children.iter().enumerate().skip(first) {
        if !segment.contains(&i) {
            continue;
        }
        if stop.is_some_and(|stop| c.offset.y > stop) && !pieces.beside(c) {
            break;
        }
        if let Some(placed) = pieces.child(c, (content.node, i as u32), c.offset.y, start)? {
            children.push(placed);
        }
    }
    Ok(Column {
        children,
        next: chosen.map(|chosen| Resume {
            column: resume.column + 1,
            start: chosen.pos,
            after: Some(chosen.at),
            open: std::mem::take(&mut pieces.next),
        }),
        inserted: std::mem::take(&mut pieces.inserted),
        shortage,
        violates,
        reach,
    })
}
