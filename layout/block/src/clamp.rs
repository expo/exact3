//! Legacy line clamping as the pinned browser lays it out (LLP 1186, "Line
//! clamping"): a box with `display: -webkit-box`, `-webkit-box-orient:
//! vertical` and `-webkit-line-clamp: N` is a block formatting context whose
//! automatic block size ends at the end of its Nth line, counted in block
//! order through its in-flow block descendants that do not establish a
//! formatting context of their own. Every box from the container down to the
//! box holding that line ends there too, with its own end padding and
//! border; content after it is laid out as usual and overflows.
//!
//! A frame built here wraps the adapter's block frame. Only an adapter that
//! finds a clamp builds one, so a tree without a clamp links none of this.
use crate::geometry::separate;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::rc::Rc;
use core::{
    cell::RefCell,
    num::{NonZeroU32, NonZeroU8},
};
use exact_layout::no_std_collections::HashMap;
use exact_layout::*;

type MakeFrame = Rc<dyn Fn(&QuestionKind) -> Box<dyn SolverFrame>>;

/// The block sizes a clamp gives the boxes on the path to its last line,
/// shared by the frames of one job while the clamped container lays out.
#[derive(Clone, Default)]
pub struct ClampSizes(Rc<RefCell<HashMap<NodeKey, LayoutUnit>>>);

enum Pass {
    /// The container laid out as an unclamped block.
    Natural,
    /// Its natural layout searched for the clamp's end.
    Searching(FragmentId, Box<Search>),
    /// A leading image and bare text fit if the shaped block ellipsis fits too.
    Ellipsis {
        natural: FragmentId,
        end: LayoutUnit,
        room: LayoutUnit,
        search: Box<Search>,
    },
    /// The container and its path laid out at their clamped sizes.
    Clamped(Vec<NodeKey>),
}

/// A block frame for a box with a line clamp, or for any block box of a tree
/// that holds one (it then only gives a box on a clamp's path its size).
pub struct ClampFrame {
    inner: Box<dyn SolverFrame>,
    kind: QuestionKind,
    lines: Option<NonZeroU32>,
    sizes: ClampSizes,
    make: MakeFrame,
    pass: Pass,
}

impl ClampFrame {
    /// `make` builds the adapter's block frame for a question; `lines` is the
    /// box's clamp. Its used block size is resolved in the layout offer.
    pub fn new(
        kind: &QuestionKind,
        lines: Option<NonZeroU8>,
        sizes: ClampSizes,
        make: impl Fn(&QuestionKind) -> Box<dyn SolverFrame> + 'static,
    ) -> Self {
        Self::with_line_limit(kind, lines.map(Into::into), sizes, make)
    }

    /// The positive integer from a product style row, with the same layout
    /// offer and shared descendant sizes as a compact authored clamp.
    pub fn with_line_limit(
        kind: &QuestionKind,
        lines: Option<NonZeroU32>,
        sizes: ClampSizes,
        make: impl Fn(&QuestionKind) -> Box<dyn SolverFrame> + 'static,
    ) -> Self {
        let make: MakeFrame = Rc::new(make);
        Self {
            inner: make(kind),
            kind: kind.clone(),
            // An intrinsic inline size is read from all the content, and a
            // block size its parent fixes is kept.
            lines: lines.filter(|_| match kind {
                QuestionKind::Layout(space) | QuestionKind::Measure(space) => {
                    space.fixed[1].is_none()
                }
                QuestionKind::Intrinsic(_) => false,
            }),
            sizes,
            make,
            pass: Pass::Natural,
        }
    }

    fn give_size(&self, question: &mut Question) {
        let Some(&size) = self.sizes.0.borrow().get(&question.node) else {
            return;
        };
        if let QuestionKind::Layout(space) | QuestionKind::Measure(space) = &mut question.kind {
            space.fixed[1] = Some((size, Definite(false)));
        }
    }
}

/// One block on the way down a clamp search: the state a recursive descent
/// would keep in its stack frame.
struct Level {
    fragment: Rc<Fragment>,
    /// The index of the next line record of its own lines.
    at: usize,
    /// The next child to visit.
    child: usize,
    end: Option<LayoutUnit>,
    /// Whether the clamp line is in the current run of lines, and whether the
    /// run goes on past it.
    in_run: bool,
    past: bool,
    /// The block offset of the child being searched.
    entered: LayoutUnit,
}

impl Level {
    fn new(fragment: Rc<Fragment>) -> Self {
        Self {
            fragment,
            at: 0,
            child: 0,
            end: None,
            in_run: false,
            past: false,
            entered: LayoutUnit::ZERO,
        }
    }
}

/// Lines read per unit of budget.
const LINES_PER_UNIT: u32 = 64;

/// A search for where a clamp ends, resumable between steps and charged to
/// the budget: one unit for each block it enters and for each batch of
/// [`LINES_PER_UNIT`] lines it reads. It keeps its own stack, so the depth of
/// a document never reaches the native one.
///
/// Where a block's content ends under a clamp with `remaining` lines left
/// before it: at the end of the line that leaves none, which may lie in a
/// descendant, or none if no such line is in it. Each block on the way to
/// such a line, and each later block in the clamp's formatting context, ends
/// at its own first line once none are left: its border-box block size is
/// added to `sizes`.
///
/// The browser holds a run of lines that has block siblings in an anonymous
/// block, which the clamp ends too, so a later sibling starts at the clamp
/// point; the solver has no such box and refuses a run that goes on past its
/// clamp line before a block sibling. A size given below the clamped box's
/// children is not part of any cache key, so such a path is refused by name
/// too, as is a box on the path whose own block-size limits would move it,
/// and a clamp line that holds text and an atomic inline, where the
/// browser's ellipsis reservation moves the line's content.
struct Search {
    arena: FragmentArena,
    stack: Vec<Level>,
    remaining: i64,
    block_bounds: [LayoutUnit; 2],
    sizes: Vec<(NodeKey, LayoutUnit)>,
    mixed_line: MixedLine,
}

#[derive(Clone, Copy)]
enum MixedLine {
    Absent,
    LeadingImage(LayoutUnit),
    Unmeasured,
}

enum Found {
    Pending,
    Done(Option<LayoutUnit>),
}

impl Search {
    fn new(
        arena: &FragmentArena,
        root: Rc<Fragment>,
        lines: NonZeroU32,
        block_bounds: [LayoutUnit; 2],
    ) -> Self {
        Self {
            arena: arena.clone(),
            stack: vec![Level::new(root)],
            remaining: i64::from(lines.get()),
            block_bounds,
            sizes: Vec::new(),
            mixed_line: MixedLine::Absent,
        }
    }

    /// Reads the top level's lines that start above `limit`, while the budget
    /// lasts; false if it ran out first.
    fn read_lines(
        &mut self,
        ctx: &StepContext<'_>,
        budget: &mut Budget,
        limit: Option<LayoutUnit>,
    ) -> bool {
        let remaining = &mut self.remaining;
        let mixed_line = &mut self.mixed_line;
        let level = self.stack.last_mut().unwrap();
        let Some(id) = level.fragment.lines else {
            return true;
        };
        ctx.arena.with_lines(id, |lines| loop {
            if !budget.charge(1) {
                return false;
            }
            for _ in 0..LINES_PER_UNIT {
                let Some(line) = lines.get(level.at) else {
                    return true;
                };
                let (top, height) = (line.origin.y, line.height);
                let atomic = !line.glyphs.is_empty() && !line.atomics.is_empty();
                if limit.is_some_and(|limit| top >= limit) {
                    return true;
                }
                level.at += 1;
                level.past |= level.in_run;
                *remaining -= 1;
                if *remaining <= 0 && level.end.is_none() {
                    level.end = Some(top + height);
                    level.in_run = true;
                    if atomic {
                        *mixed_line = match (*mixed_line, *remaining) {
                            (MixedLine::Absent, 0) => {
                                leading_image_space(ctx, &level.fragment, line)
                                    .map_or(MixedLine::Unmeasured, MixedLine::LeadingImage)
                            }
                            _ => MixedLine::Unmeasured,
                        };
                    }
                }
            }
        })
    }

    fn step(&mut self, ctx: &StepContext<'_>, budget: &mut Budget) -> Result<Found, LayoutRefusal> {
        loop {
            let level = self.stack.last().unwrap();
            if let Some(child) = level.fragment.children.get(level.child).copied() {
                let inner = ctx.arena.get(child.fragment);
                let style = ctx.tree.style(inner.node);
                if separate(style) || style.display != Display::Block {
                    self.stack.last_mut().unwrap().child += 1;
                    continue;
                }
                if !self.read_lines(ctx, budget, Some(child.offset.y)) {
                    return Ok(Found::Pending);
                }
                let level = self.stack.last_mut().unwrap();
                if level.past {
                    return Err(LayoutRefusal::UnlinkedSolver("line-clamp-anonymous-block"));
                }
                if !budget.charge(1) {
                    return Ok(Found::Pending);
                }
                level.in_run = false;
                level.child += 1;
                level.entered = child.offset.y;
                self.stack.push(Level::new(inner));
                continue;
            }
            if !self.read_lines(ctx, budget, None) {
                return Ok(Found::Pending);
            }
            let done = self.stack.pop().unwrap();
            let nested = self.stack.len() > 1;
            let Some(parent) = self.stack.last_mut() else {
                return Ok(Found::Done(done.end));
            };
            if let Some(inner_end) = done.end {
                let style = ctx.tree.style(done.fragment.node);
                if nested {
                    return Err(LayoutRefusal::UnlinkedSolver("line-clamp-nested-path"));
                }
                if style.min_size[1] != LengthValue::Auto || style.max_size[1] != LengthValue::Auto
                {
                    return Err(LayoutRefusal::UnlinkedSolver("line-clamp-path-limits"));
                }
                let size = inner_end + done.fragment.padding.bottom + done.fragment.border.bottom;
                self.sizes.push((done.fragment.node, size));
                parent.end.get_or_insert(parent.entered + size);
            }
        }
    }
}

/// The natural line answers every box and text range when the image is its
/// sole box, it stays at inline start, and the block ellipsis fits after the
/// last glyph. An explicit inline wrapper has a separate ellipsis rectangle.
fn leading_image_space(
    ctx: &StepContext<'_>,
    block: &Fragment,
    line: &LineRecord,
) -> Option<LayoutUnit> {
    let [image] = line.atomics.as_slice() else {
        return None;
    };
    let style = ctx.tree.style(block.node);
    let text = ctx.tree.text_style(block.node);
    if block.node != ctx.node
        || block.children.len() != 1
        || ctx.arena.get(block.children.get(0)?.fragment).node != image.node
        || !ctx.tree.has_measured_leaf(image.node)
        || style.writing != Writing::default()
        || !matches!(text.text_align, TextAlign::Start | TextAlign::Left)
        || text.letter_spacing != LayoutUnit::ZERO
        || style
            .overflow
            .iter()
            .any(|o| matches!(o, Overflow::Auto | Overflow::Scroll))
        || image.source.start != line.source.start
        || image.bounds.x != line.origin.x
    {
        return None;
    }
    let right = block.size.width - block.padding.right - block.border.right;
    Some(right - line.inline_extent[1].max(line.origin.x + line.used))
}

impl SolverFrame for ClampFrame {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if matches!(self.pass, Pass::Ellipsis { .. }) {
            let Pass::Ellipsis {
                natural,
                end,
                room,
                search,
            } = core::mem::replace(&mut self.pass, Pass::Natural)
            else {
                unreachable!()
            };
            if let [Ok(run)] = ctx.shaping {
                if let [glyph] = &*run.glyphs {
                    if glyph.id != 0
                        && glyph.advance > 0.
                        && f64::from(glyph.advance) <= room.to_f64()
                    {
                        return self.apply_size(ctx, natural, end, search);
                    }
                }
            }
            ctx.arena.release(natural);
            return FrameStep::Refuse(LayoutRefusal::UnlinkedSolver("line-clamp-atomic-line"));
        }
        if let Pass::Searching(id, search) = &mut self.pass {
            let id = *id;
            let found = search.step(ctx, budget);
            return match found {
                Ok(Found::Pending) => FrameStep::Continue,
                Ok(Found::Done(end)) => {
                    let Pass::Searching(_, search) =
                        core::mem::replace(&mut self.pass, Pass::Natural)
                    else {
                        unreachable!()
                    };
                    self.clamp(ctx, id, end, search)
                }
                Err(refusal) => {
                    self.pass = Pass::Natural;
                    ctx.arena.release(id);
                    FrameStep::Refuse(refusal)
                }
            };
        }
        match self.inner.step(ctx, budget) {
            FrameStep::Ask(mut question) => {
                self.give_size(&mut question);
                FrameStep::Ask(question)
            }
            FrameStep::Finish(FrameAnswer::Layout(id)) => {
                let (Some(lines), Pass::Natural) = (self.lines, &self.pass) else {
                    self.forget();
                    return FrameStep::Finish(FrameAnswer::Layout(id));
                };
                // A percentage block size can resolve in one offer and be
                // automatic in the next. Only an automatic size needs a cut.
                let (QuestionKind::Layout(space) | QuestionKind::Measure(space)) = &self.kind
                else {
                    unreachable!("only a layout offer can clamp a line");
                };
                let metrics = match crate::geometry::Metrics::new(
                    ctx.tree.style(ctx.node),
                    space,
                    ctx.tree.calc_table(),
                ) {
                    Ok(metrics) if metrics.size[1].is_some() => {
                        return FrameStep::Finish(FrameAnswer::Layout(id))
                    }
                    Ok(metrics) => metrics,
                    Err(diagnostic) => {
                        ctx.arena.release(id);
                        return FrameStep::Refuse(LayoutRefusal::InvalidLength(diagnostic));
                    }
                };
                self.pass = Pass::Searching(
                    id,
                    Box::new(Search::new(
                        ctx.arena,
                        ctx.arena.get(id),
                        lines,
                        metrics.block_bounds(),
                    )),
                );
                FrameStep::Continue
            }
            step => step,
        }
    }
}

impl ClampFrame {
    /// Ends the search of the natural layout `id`: keeps it, or lays the box
    /// out again at its clamped size, resolved through its own `min-height`
    /// and `max-height` and definite only as its automatic size was.
    fn clamp(
        &mut self,
        ctx: &StepContext<'_>,
        id: FragmentId,
        end: Option<LayoutUnit>,
        search: Box<Search>,
    ) -> FrameStep {
        // The clamp applies only when a line follows its last line;
        // otherwise the box keeps its natural size, floats included.
        let (Some(end), true) = (end, search.remaining < 0) else {
            return FrameStep::Finish(FrameAnswer::Layout(id));
        };
        match (search.mixed_line, &self.kind) {
            (MixedLine::Absent, _) => self.apply_size(ctx, id, end, search),
            (
                MixedLine::LeadingImage(room),
                QuestionKind::Layout(space) | QuestionKind::Measure(space),
            ) if room > LayoutUnit::ZERO
                && space.exclusions.is_none()
                && space.fragmentainer.is_none() =>
            {
                let revision = space.env.0.rotate_left(29) ^ ctx.tree.epoch(ctx.node).0;
                let mark =
                    exact_text::shaping::block_ellipsis(ctx.tree.text_style(ctx.node), revision);
                self.pass = Pass::Ellipsis {
                    natural: id,
                    end,
                    room,
                    search,
                };
                FrameStep::Shape(vec![(ctx.node, mark)])
            }
            _ => {
                ctx.arena.release(id);
                FrameStep::Refuse(LayoutRefusal::UnlinkedSolver("line-clamp-atomic-line"))
            }
        }
    }

    fn apply_size(
        &mut self,
        ctx: &StepContext<'_>,
        id: FragmentId,
        end: LayoutUnit,
        search: Box<Search>,
    ) -> FrameStep {
        let natural = ctx.arena.get(id);
        let [min, max] = search.block_bounds;
        let size = (end + natural.padding.bottom + natural.border.bottom)
            .min(max)
            .max(min);
        drop(natural);
        let mut kind = self.kind.clone();
        if let QuestionKind::Layout(space) | QuestionKind::Measure(space) = &mut kind {
            space.fixed[1] = Some((size, Definite(false)));
        }
        ctx.arena.release(id);
        self.sizes
            .0
            .borrow_mut()
            .extend(search.sizes.iter().copied());
        self.pass = Pass::Clamped(search.sizes.into_iter().map(|(key, _)| key).collect());
        self.inner = (self.make)(&kind);
        FrameStep::Continue
    }

    /// Remove the sizes this frame's clamped pass gave.
    fn forget(&mut self) {
        match core::mem::replace(&mut self.pass, Pass::Natural) {
            Pass::Clamped(keys) => {
                let mut sizes = self.sizes.0.borrow_mut();
                for key in keys {
                    sizes.remove(&key);
                }
            }
            // A search cancelled with the job gives back the layout it held.
            Pass::Searching(id, search)
            | Pass::Ellipsis {
                natural: id,
                search,
                ..
            } => search.arena.release(id),
            Pass::Natural => (),
        }
    }
}

impl Drop for ClampFrame {
    fn drop(&mut self) {
        // A cancelled clamped pass leaves no size behind.
        self.forget();
    }
}
