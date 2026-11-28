//! Multi-column formatting (LLP 1186): block flow lays the content out once
//! at the column width, unbroken; each column is cut from that layout.
#![forbid(unsafe_code)]

mod balance;
mod cut;
mod record;

use cut::Resume;
use exact_layout::*;
use exact_layout_block::BlockMetrics;

type U = LayoutUnit;
const ZERO: U = U::ZERO;

pub fn register_columns(registry: &mut SolverRegistry) {
    registry.columns = columns_factory;
}

pub fn columns_factory(
    _: NodeKey,
    kind: &QuestionKind,
) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    let space = match kind {
        QuestionKind::Layout(space) | QuestionKind::Measure(space) => space,
        QuestionKind::Intrinsic(_) => {
            return Err(LayoutRefusal::UnsupportedFragmentation(
                "intrinsic column sizing",
            ));
        }
    };
    if space.writing.mode != WritingMode::HorizontalTb {
        return Err(LayoutRefusal::UnsupportedWritingMode);
    }
    Ok(Box::new(Columns::new(
        space.clone(),
        matches!(kind, QuestionKind::Measure(_)),
    )))
}

struct Tracks {
    width: U,
    count: i64,
    advance: i64,
}

impl Tracks {
    fn new(
        inline: U,
        gaps: impl Fn(i64) -> i64,
        style: ColumnStyle,
    ) -> Result<Self, LayoutRefusal> {
        let gap = gaps(1);
        let inline = i64::from(inline.raw());
        let preferred = style.width.map(|width| i64::from(width.raw()));
        let authored_count = style.count.map(|count| i64::from(count.get()));
        let count = match (preferred, authored_count) {
            (Some(width), count) if width >= 0 => {
                let fit = ((inline + gap) / (width.max(64) + gap)).max(1);
                count.map_or(fit, |n| n.min(fit))
            }
            (None, Some(count)) => count,
            _ => return Err(LayoutRefusal::UnsupportedSpace),
        };
        let remaining = (inline - gaps(count - 1)).max(0);
        Ok(Self {
            width: unit(remaining / count),
            count,
            advance: remaining + gaps(count),
        })
    }

    fn offset(&self, index: u32) -> U {
        let numerator = i128::from(self.advance) * i128::from(index);
        let count = i128::from(self.count);
        unit(i64::try_from((numerator + count / 2) / count).unwrap_or(i64::MAX))
    }
}

fn unit(raw: i64) -> U {
    LayoutSum::from_raw(raw).saturate_to_unit()
}

fn gap_px(
    value: LengthValue,
    font: f32,
    inline: U,
    calc: &CalcTable,
) -> Result<f64, LayoutRefusal> {
    let px = match value {
        LengthValue::Auto => f64::from(font),
        LengthValue::Px(px) => f64::from(px),
        LengthValue::Percent(percent) => inline.to_f64() * f64::from(percent),
        LengthValue::AuthoredPercent(percent) => inline.to_f64() * percent.fraction(),
        // A comparison entry resolves through the shared resolver.
        LengthValue::Calc(id) if calc.get(id).fraction.is_infinite() => {
            exact_layout::resolve_length(value, Some(inline), calc)
                .map_err(LayoutRefusal::InvalidLength)?
                .map_or(f64::NAN, |v| v.to_f64())
        }
        LengthValue::Calc(id) => calc.get(id).at(inline),
    };
    if !px.is_finite() {
        return Err(LayoutRefusal::InvalidLength(UnitDiagnostic::NanInput));
    }
    Ok(px.max(0.))
}

enum Phase {
    Start,
    Measure,
    Balance,
    Column,
    Spanner,
    Position,
    Release,
}

struct Columns {
    space: ConstraintSpace,
    measure: bool,
    metrics: BlockMetrics,
    tracks: Option<Tracks>,
    phase: Phase,
    size: LayoutSize,
    available_block: U,
    /// The unbroken column content every column is cut from.
    content: Option<FragmentId>,
    /// The runs of top-level children between column spanners; the
    /// spanner after a run is the child at its end.
    segments: Vec<std::ops::Range<usize>>,
    segment: usize,
    /// Where the current row of columns starts, below the content edge.
    row: U,
    resume: Resume,
    column: u32,
    /// The columns of the container's last cut this layout may take back,
    /// and the record of this cut, a column at a time.
    retained: Option<record::Retained>,
    /// Where the first row's second column starts, once it is cut.
    first_break: Option<U>,
    balancer: Option<balance::Balancer>,
    /// Absolutely positioned boxes the content holds: placed here against
    /// this container's padding box once its size is known, or passed on.
    positioned: std::collections::VecDeque<OutOfFlow>,
    position: Option<exact_layout_block::positioned::PositionedBox>,
    exported: Vec<OutOfFlow>,
    record: Vec<RecordedColumn>,
    children: Vec<PlacedChild>,
    refs: Vec<FragmentId>,
    arena: Option<FragmentArena>,
    scroll: ScrollContent,
    /// A scrolling container's placed children, folded into its scroll
    /// bounds at publication.
    scrolled: Vec<(LayoutRect, LayoutPoint, LayoutSize)>,
    root: Option<FragmentId>,
}

impl Columns {
    fn new(space: ConstraintSpace, measure: bool) -> Self {
        Self {
            space,
            measure,
            metrics: BlockMetrics::default(),
            tracks: None,
            phase: Phase::Start,
            size: LayoutSize::default(),
            available_block: ZERO,
            content: None,
            segments: Vec::new(),
            segment: 0,
            row: ZERO,
            resume: Resume::default(),
            column: 0,
            retained: None,
            first_break: None,
            balancer: None,
            positioned: Default::default(),
            position: None,
            exported: Vec::new(),
            record: Vec::new(),
            children: Vec::new(),
            refs: Vec::new(),
            arena: None,
            scroll: ScrollContent::default(),
            scrolled: Vec::new(),
            root: None,
        }
    }

    /// The unbroken column content: block flow at the column width with an
    /// unbounded column offer.
    fn ask_content(&self, ctx: &StepContext<'_>) -> FrameStep {
        let width = self.tracks.as_ref().unwrap().width;
        let space = ConstraintSpace {
            available: [Available::Definite(width), Available::MaxContent],
            percent_basis: [
                Some(width),
                self.metrics.inner(1).filter(|_| self.metrics.definite[1]),
            ],
            fragmentainer: Some(Fragmentainer {
                available_block: U::MAX,
                break_rules: BreakRules::COLUMN_CONTENT,
            }),
            writing: self.space.writing,
            env: self.space.env,
            ..ConstraintSpace::default()
        };
        FrameStep::Ask(Question {
            solver: Solver::Block,
            node: ctx.node,
            kind: if self.measure {
                QuestionKind::Measure(space)
            } else {
                QuestionKind::Layout(space)
            },
        })
    }

    fn start(&mut self, ctx: &StepContext<'_>) -> Result<FrameStep, LayoutRefusal> {
        let style = ctx.tree.style(ctx.node);
        if self.space.fragmentainer.is_some()
            || style.align_content != AlignContent::Normal
            || style.aspect_ratio.is_some()
        {
            return Err(LayoutRefusal::UnsupportedFragmentation(
                "nested fragmentation, column alignment or ratio",
            ));
        }
        self.metrics = BlockMetrics::new(style, &self.space, ctx.tree.calc_table())?;
        let inline = self
            .metrics
            .inner(0)
            .ok_or(LayoutRefusal::UnsupportedFragmentation(
                "indefinite column width",
            ))?;
        self.size.width = self.metrics.used(0, ZERO);
        let gap = gap_px(
            style.column_style().gap,
            ctx.tree.text_style(ctx.node).font.size,
            inline,
            ctx.tree.calc_table(),
        )?;
        self.tracks = Some(Tracks::new(
            inline,
            |count| (gap * 64. * count as f64).min(f64::from(i32::MAX)) as i64,
            *style.column_style(),
        )?);
        self.arena = Some(ctx.arena.clone());
        self.phase = Phase::Measure;
        Ok(self.ask_content(ctx))
    }

    /// The column block size of a row when it needs no search: none for
    /// an empty row, the height left when the last row fills in sequence.
    /// Otherwise the balancer that searches for it.
    fn row_block_size(
        &self,
        ctx: &StepContext<'_>,
        content: &Fragment,
        segment: &std::ops::Range<usize>,
        start: &Resume,
    ) -> Result<U, balance::Balancer> {
        let style = ctx.tree.style(ctx.node);
        let end = content
            .children
            .iter()
            .enumerate()
            .filter(|(i, _)| segment.contains(i))
            .map(|(_, c)| (ctx.arena.get(c.fragment), c.offset.y))
            .filter(|(f, _)| !exact_layout_block::positioned(ctx.tree.style(f.node)))
            .map(|(f, top)| top + f.size.height)
            .max();
        let Some(end) = end else {
            return Ok(ZERO);
        };
        let natural = (end - start.start()).max(ZERO);
        let cap = self.metrics.clamp(1, U::MAX) - self.metrics.edges[1] - self.row;
        let remaining = self.metrics.inner(1).map(|inner| inner - self.row);
        let last = self.segment + 1 == self.segments.len();
        let pixel = U::from_raw(64);
        if style.column_style().fill == ColumnFill::Auto && last {
            return Ok(remaining.unwrap_or(natural.min(cap)).max(pixel));
        }
        Err(balance::Balancer::new(
            segment.clone(),
            start.clone(),
            end,
            remaining.unwrap_or(cap).max(pixel),
            self.tracks.as_ref().unwrap().count,
        ))
    }

    /// Starts the current row: its first continuation and block size.
    fn start_row(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        let content = ctx.arena.get(self.content.unwrap());
        let segment = self.segments[self.segment].clone();
        let start = match self.segment {
            0 => Resume::default(),
            _ => match Resume::segment(ctx, &content, segment.start) {
                Ok(start) => start,
                Err(reason) => return FrameStep::Refuse(reason),
            },
        };
        match self.row_block_size(ctx, &content, &segment, &start) {
            Ok(block) => self.begin_columns(ctx, block, start),
            Err(balancer) => {
                self.balancer = Some(balancer);
                self.phase = Phase::Balance;
                FrameStep::Continue
            }
        }
    }

    /// One step of the balancing search: one cut.
    fn balance_step(&mut self, ctx: &StepContext<'_>, budget: &mut Budget) -> FrameStep {
        let content = ctx.arena.get(self.content.unwrap());
        let balancer = self.balancer.as_mut().unwrap();
        #[cfg(debug_assertions)]
        {
            budget.layout_work.column_answers += 1;
        }
        let _ = &budget;
        match balancer.step(ctx, &content) {
            Ok(None) => FrameStep::Continue,
            Ok(Some(block)) => {
                let start = self.balancer.take().unwrap().start();
                self.begin_columns(ctx, block, start)
            }
            Err(reason) => FrameStep::Refuse(reason),
        }
    }

    /// The row's block size is known: its columns are cut from `start`.
    fn begin_columns(&mut self, ctx: &StepContext<'_>, block: U, start: Resume) -> FrameStep {
        self.available_block = block;
        self.resume = start;
        self.column = 0;
        self.phase = Phase::Column;
        if self.segments.len() == 1 {
            let content = ctx.arena.get(self.content.unwrap());
            let width = self.tracks.as_ref().unwrap().width;
            self.retained = record::Retained::new(ctx, &content, width, block);
        }
        FrameStep::Continue
    }

    /// Ends the current row and asks for the spanner after it, if any.
    fn end_row(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        self.row = self.row + self.available_block;
        let segment = self.segments[self.segment].clone();
        let content = ctx.arena.get(self.content.unwrap());
        let Some(spanner) = content.children.get(segment.end) else {
            return self.start_positioning(ctx, &content);
        };
        let node = ctx.arena.get(spanner.fragment).node;
        let style = ctx.tree.style(node);
        if !matches!(
            style.display,
            Display::Block | Display::Flex | Display::Grid
        ) {
            return FrameStep::Refuse(LayoutRefusal::UnsupportedFragmentation(
                "a column spanner that is not a block, flex or grid container",
            ));
        }
        let inline = self.metrics.inner(0).unwrap();
        let space = ConstraintSpace {
            available: [Available::Definite(inline), Available::MaxContent],
            percent_basis: [Some(inline), None],
            new_formatting_context: true,
            writing: style.writing,
            env: self.space.env,
            ..ConstraintSpace::default()
        };
        self.phase = Phase::Spanner;
        FrameStep::Ask(Question {
            solver: exact_layout_block::solver(style),
            node,
            kind: if self.measure {
                QuestionKind::Measure(space)
            } else {
                QuestionKind::Layout(space)
            },
        })
    }

    /// Places a spanner across the full content width below its row, and
    /// starts the row after it.
    fn place_spanner(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        let Some(Ok(FrameAnswer::Layout(id))) = ctx.child else {
            unreachable!()
        };
        let fragment = ctx.arena.get(id);
        let spanner = ctx.tree.style(fragment.node);
        let inline = self.metrics.inner(0).unwrap();
        let margin =
            match exact_layout_block::sides(spanner.margin, Some(inline), ctx.tree.calc_table()) {
                Ok(margin) => margin,
                Err(error) => return error.into(),
            };
        let x = match ctx.tree.style(ctx.node).writing.direction {
            Direction::Ltr => margin.left,
            Direction::Rtl => inline - fragment.size.width - margin.right,
        };
        let origin = LayoutPoint {
            x: self.metrics.start.x + x,
            y: self.metrics.start.y + self.row + margin.top,
        };
        let placed = PlacedChild {
            offset: LayoutPoint::default(),
            fragment: id,
        };
        self.place(ctx, origin, placed);
        self.row = self.row + margin.top + fragment.size.height + margin.bottom;
        self.segment += 1;
        self.start_row(ctx)
    }

    fn position(&self, style: &BoxStyle) -> LayoutPoint {
        let tracks = self.tracks.as_ref().unwrap();
        let advance = tracks.offset(self.column);
        let x = match style.writing.direction {
            Direction::Ltr => advance,
            Direction::Rtl => self.metrics.inner(0).unwrap() - tracks.width - advance,
        };
        LayoutPoint {
            x: x + self.metrics.start.x,
            y: self.metrics.start.y + self.row,
        }
    }

    fn place(&mut self, ctx: &StepContext<'_>, offset: LayoutPoint, child: PlacedChild) {
        let fragment = ctx.arena.get(child.fragment);
        let rect = fragment.overflow_for_parent(ctx.tree.style(fragment.node));
        let offset = LayoutPoint {
            x: offset.x + child.offset.x,
            y: offset.y + child.offset.y,
        };
        ctx.arena.retain(child.fragment);
        self.refs.push(child.fragment);
        self.children.push(PlacedChild { offset, ..child });
        let style = ctx.tree.style(ctx.node);
        if style.is_scroll_container() {
            // The scrollport needs the final size, known once the last row
            // ends: the contribution is folded in at publication.
            self.scrolled.push((rect, offset, fragment.size));
        } else {
            self.scroll.include(rect, offset);
        }
    }

    /// The rows are done: the size is final, so the positioned boxes the
    /// content holds can be placed.
    fn start_positioning(&mut self, ctx: &StepContext<'_>, content: &Fragment) -> FrameStep {
        self.size.height = self.metrics.used(1, self.row);
        // A box placed by its static position is placed against the
        // unbroken content: that is the cut layout's position only in the
        // first column of a single row. Elsewhere it is refused by name.
        let first_band = match self.segments.len() {
            1 => self.first_break.unwrap_or(U::MAX),
            _ => ZERO,
        };
        let stray = content.out_of_flow.iter().any(|e| {
            let inset = ctx.tree.style(e.node).inset;
            let automatic =
                |a: usize, b: usize| inset[a] == LengthValue::Auto && inset[b] == LengthValue::Auto;
            (automatic(0, 2) || automatic(1, 3)) && e.static_position.y >= first_band
        });
        if stray {
            return FrameStep::Refuse(LayoutRefusal::UnsupportedFragmentation(
                "an absolute box at its static position past the first column",
            ));
        }
        // The content box is this container's own node: an entry moves by
        // the content's offset and keeps no containing block of its own.
        let origin = self.metrics.start;
        self.positioned = content
            .out_of_flow
            .iter()
            .map(|e| {
                let mut e = e.clone();
                e.static_position.x = e.static_position.x + origin.x;
                e.static_position.y = e.static_position.y + origin.y;
                if let Some(cb) = &mut e.containing_block {
                    cb.padding_box.x = cb.padding_box.x + origin.x;
                    cb.padding_box.y = cb.padding_box.y + origin.y;
                }
                e
            })
            .collect();
        self.phase = Phase::Position;
        FrameStep::Continue
    }

    fn position_step(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        use exact_layout_block::positioned::{PositionedBox, PositionedStep};
        if self.position.is_none() {
            let Some(e) = self.positioned.pop_front() else {
                return self.publish(ctx);
            };
            let style = ctx.tree.style(ctx.node);
            let child = ctx.tree.style(e.node);
            let contains = e.containing_block.is_some()
                || self.space.layout_root
                || ctx.tree.parent(ctx.node).is_none()
                || (style.position != Position::Static && child.position != Position::Fixed);
            if !contains {
                self.exported.push(e);
                return FrameStep::Continue;
            }
            let b = style.padding_edge_inset();
            let cb = PositioningContainer {
                padding_box: LayoutRect {
                    x: b.left,
                    y: b.top,
                    width: self.size.width - b.left - b.right,
                    height: self.size.height - b.top - b.bottom,
                },
                writing: style.writing,
            };
            let solver = exact_layout_block::solver(child);
            match PositionedBox::new(e, solver, cb, self.space.env, ctx.tree) {
                Ok(position) => self.position = Some(position),
                Err(error) => return error.into(),
            }
        }
        match self.position.as_mut().unwrap().step(ctx) {
            PositionedStep::Ask(question) => FrameStep::Ask(question),
            PositionedStep::Place(id, offset) => {
                self.position = None;
                let placed = PlacedChild {
                    offset: LayoutPoint::default(),
                    fragment: id,
                };
                self.place(ctx, offset, placed);
                FrameStep::Continue
            }
        }
    }

    fn publish(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        let style = ctx.tree.style(ctx.node);
        let reverse = style.writing.reversed_physical_axes();
        for (rect, offset, size) in std::mem::take(&mut self.scrolled) {
            let port = style.scrollport(self.size);
            self.scroll
                .include_in_flow(rect, offset, port, [reverse, [false; 2]]);
            let padding = self.metrics.padding;
            self.scroll
                .include_flow(offset, size, LayoutSides::default(), padding, reverse);
        }
        let width = self.tracks.as_ref().unwrap().width;
        if width == ZERO && self.column != 0 {
            let last = self.position(style);
            let first = self.metrics.start.x
                + match style.writing.direction {
                    Direction::Ltr => ZERO,
                    Direction::Rtl => self.metrics.inner(0).unwrap(),
                };
            let x = first.min(last.x);
            self.scroll.include(
                LayoutRect {
                    width: first.max(last.x) - x,
                    height: self.available_block,
                    ..LayoutRect::default()
                },
                LayoutPoint {
                    x,
                    y: last.y - self.available_block,
                },
            );
        }
        let scroll = self.scroll.finish(
            style,
            self.size,
            style.writing.reversed_physical_axes(),
            [false; 2],
        );
        let overflow = scroll.map_or_else(
            || self.scroll.border_overflow(self.size),
            |scroll| scroll.border_overflow(self.size),
        );
        let id = ctx.arena.insert(Fragment {
            node: ctx.node,
            key: ctx.key.unwrap(),
            size: self.size,
            children: std::mem::take(&mut self.children).into(),
            padding: self.metrics.padding,
            border: style.border,
            scroll,
            overflow,
            proof: if self.metrics.definite[1] {
                HeightProof::Definite
            } else {
                HeightProof::Measured
            },
            provisional: ctx.provisional,
            out_of_flow: std::mem::take(&mut self.exported).into(),
            ..Fragment::default()
        });
        self.root = Some(id);
        self.phase = Phase::Release;
        let record = (self.segments.len() == 1).then(|| ColumnRecord {
            node: ctx.node,
            content: self.content.unwrap(),
            column_width: self.tracks.as_ref().unwrap().width,
            block_size: self.available_block,
            columns: std::mem::take(&mut self.record),
        });
        // The record is this frame's own and names only fragments it holds.
        let _ = ctx.arena.set_column_record(ctx.node, record);
        FrameStep::Continue
    }

    /// Places a column taken back from the record, if the record holds the
    /// current one.
    fn take_back(&mut self, ctx: &StepContext<'_>, budget: &mut Budget) -> Option<FrameStep> {
        let retained = self.retained.as_mut()?;
        let (column, next) = match retained.tail {
            Some(m) => {
                retained.tail = Some(m + 1);
                retained.column(m, ctx.node)?
            }
            None if !retained.prefix_done => {
                retained.prefix_column(self.column as usize, &self.resume)?
            }
            None => return None,
        };
        #[cfg(debug_assertions)]
        {
            budget.layout_work.column_retained += column.pieces.len() as u32;
        }
        let _ = &budget;
        let position = self.position(ctx.tree.style(ctx.node));
        for child in &column.pieces {
            self.place(ctx, position, *child);
        }
        self.record.push(column);
        if self.segment == 0 && self.column == 0 {
            self.first_break = next.as_ref().map(Resume::start);
        }
        Some(match next {
            Some(next) => {
                self.column = self.column.checked_add(1).expect("column ordinal overflow");
                self.resume = next;
                FrameStep::Continue
            }
            None => self.end_row(ctx),
        })
    }
}

impl SolverFrame for Columns {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if !budget.charge(1) {
            return FrameStep::Continue;
        }
        let style = ctx.tree.style(ctx.node);
        match self.phase {
            Phase::Start => self.start(ctx).unwrap_or_else(FrameStep::Refuse),
            Phase::Measure => {
                let Some(Ok(FrameAnswer::Layout(id))) = ctx.child else {
                    unreachable!()
                };
                ctx.arena.retain(id);
                self.refs.push(id);
                self.content = Some(id);
                let content = ctx.arena.get(id);
                if content.lines.is_some() {
                    return FrameStep::Refuse(LayoutRefusal::UnsupportedFragmentation(
                        "the multi-column container's own text",
                    ));
                }
                let mut first = 0;
                for (i, child) in content.children.iter().enumerate() {
                    let style = ctx.tree.style(ctx.arena.get(child.fragment).node);
                    // Only an in-flow block-level box spans (Multicol 1 §6).
                    let eligible = !exact_layout_block::positioned(style)
                        && style.float == FloatSide::None
                        && matches!(
                            style.display,
                            Display::Block | Display::Flex | Display::Grid
                        );
                    if style.column_style().spans_all && eligible {
                        self.segments.push(first..i);
                        first = i + 1;
                    }
                }
                self.segments.push(first..content.children.len());
                self.start_row(ctx)
            }
            Phase::Balance => self.balance_step(ctx, budget),
            Phase::Column => {
                let content = ctx.arena.get(self.content.unwrap());
                let segment = self.segments[self.segment].clone();
                if segment.is_empty() {
                    return self.end_row(ctx);
                }
                if let Some(step) = self.take_back(ctx, budget) {
                    return step;
                }
                if let Some(retained) = &mut self.retained {
                    retained.prefix_done = true;
                }
                let column = cut::column_in(
                    ctx,
                    &content,
                    &self.resume,
                    self.available_block,
                    segment,
                    true,
                );
                let column = match column {
                    Ok(column) => column,
                    Err(reason) => return FrameStep::Refuse(reason),
                };
                #[cfg(debug_assertions)]
                {
                    budget.layout_work.column_answers += 1;
                    budget.layout_work.column_placements += column.children.len() as u32;
                }
                let position = self.position(style);
                for child in &column.children {
                    self.place(ctx, position, *child);
                }
                let next = column.next.clone();
                self.record.push(RecordedColumn {
                    pieces: column.children.clone(),
                    next: next.as_ref().map(Resume::to_bytes),
                    start: self.resume.start(),
                    reach: column.reach,
                });
                column.release(&ctx.arena);
                if let (Some(retained), Some(next)) = (&mut self.retained, &next) {
                    retained.tail = retained.converge(next, ctx.node);
                }
                if self.segment == 0 && self.column == 0 {
                    self.first_break = next.as_ref().map(Resume::start);
                }
                match next {
                    Some(next) => {
                        self.column = self.column.checked_add(1).expect("column ordinal overflow");
                        self.resume = next;
                        FrameStep::Continue
                    }
                    None => self.end_row(ctx),
                }
            }
            Phase::Spanner => self.place_spanner(ctx),
            Phase::Position => self.position_step(ctx),
            Phase::Release => {
                if let Some(id) = self.refs.pop() {
                    ctx.arena.release(id);
                    FrameStep::Continue
                } else {
                    FrameStep::Finish(FrameAnswer::Layout(self.root.take().unwrap()))
                }
            }
        }
    }
}

impl Drop for Columns {
    fn drop(&mut self) {
        if let Some(arena) = &self.arena {
            for id in self.refs.drain(..).chain(self.root.take()) {
                arena.release(id);
            }
        }
    }
}
