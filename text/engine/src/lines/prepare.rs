use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

/// Paragraph analysis, shaping and width accumulation, retained between charges.
pub struct Preparation<S> {
    task: Pin<Box<dyn Future<Output = Result<(Prepared, S), LayoutRefusal>>>>,
}

impl<S: Shaper + 'static> Preparation<S> {
    /// Start collecting items for a paragraph owned by a layout job.
    pub fn collect_items(releases: exact_layout::FragmentArena) -> Items {
        Items::with_releases(releases)
    }

    pub fn new(
        mut items: Items,
        styles: alloc::rc::Rc<Vec<TextStyle>>,
        mut settings: Settings,
        mut shaper: S,
        basis: Option<LayoutUnit>,
        calc: &CalcTable,
        intrinsic: Option<Available>,
        releases: exact_layout::FragmentArena,
    ) -> Result<Self, LayoutRefusal> {
        items.attach_releases(releases.clone());
        settings.resolve_indent(&styles, basis, Some(calc))?;
        let task = Box::pin(async move {
            let mut work = crate::work::Work::scheduled(releases);
            for (i, style) in styles.iter().enumerate() {
                charge!(work);
                settings.admit_style(style, i == 0)?;
            }
            let mut prepared =
                Prepared::prepare_steps(items, styles, settings, &mut shaper, None, work).await?;
            if let Some(offer) = intrinsic {
                prepared.intrinsic_breaks(offer).await;
            }
            Ok((prepared, shaper))
        });
        Ok(Self { task })
    }
    /// One group of preparation steps or the next request to the host.
    pub fn step(&mut self, budget: &mut Budget) -> Poll<Result<(Prepared, S), LayoutRefusal>> {
        if !budget.charge(1) {
            return Poll::Pending;
        }
        self.task
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    }
}

fn tab_space_run(
    run: &itemize::Run,
    root: &TextStyle,
    shaper: &mut dyn Shaper,
    tab_face: &mut Option<Option<FontId>>,
) -> itemize::Run {
    let mut space = run.clone();
    space.bytes = 0..1;
    space.style = 0;
    if let Some(font) = *tab_face.get_or_insert_with(|| {
        shaper
            .fallback(" ", &root.font, root.lang)
            .first()
            .map(|&(_, font)| font)
    }) {
        space.font = font;
    }
    space
}

impl Prepared {
    /// The maximum traverses forced lines. The minimum traverses each
    /// intrinsic opportunity using the same line cursor.
    async fn intrinsic_breaks(&mut self, offer: Available) {
        let minimum = offer == Available::MinContent;
        if !minimum {
            self.raw_breaks = Some(self.breaks.clone());
        }
        self.settings.width = if minimum {
            LayoutUnit::ZERO
        } else {
            LayoutUnit::MAX
        };
        let work = &mut crate::work::Work::default();
        let mut kept = 0;
        for i in 0..self.breaks.len() {
            charge!(work);
            let mut b = self.breaks[i];
            let keep = match b.kind {
                BreakKind::End | BreakKind::Forced => true,
                BreakKind::Soft => minimum,
                BreakKind::Emergency if minimum => {
                    let style = &self.styles[self.flow.cells[self.flow.index(b.byte) - 1].style];
                    b.kind = BreakKind::Soft;
                    style.overflow_wrap == OverflowWrap::Anywhere
                        || style.word_break == WordBreak::BreakWord
                }
                _ => false,
            };
            if keep {
                self.breaks[kept] = b;
                kept += 1;
            }
        }
        self.breaks.truncate(kept);
    }

    /// Re-filter a `MaxContent`-prepared paragraph's saved break list for the
    /// `MinContent` pass without re-running whitespace collapse, bidi,
    /// itemization, font fallback, or shaping. Returns `true` when finished.
    pub fn switch_to_min_intrinsic_step(
        &mut self,
        cursor: &mut usize,
        kept: &mut usize,
        budget: &mut Budget,
    ) -> bool {
        if *cursor == 0 {
            if let Some(raw) = self.raw_breaks.take() {
                self.breaks = raw;
            }
            self.settings.width = LayoutUnit::ZERO;
        }
        let len = self.breaks.len();
        while *cursor < len {
            if !budget.charge(1) {
                return false;
            }
            let end = (*cursor + 64).min(len);
            while *cursor < end {
                let mut b = self.breaks[*cursor];
                let keep = match b.kind {
                    BreakKind::End | BreakKind::Forced | BreakKind::Soft => true,
                    BreakKind::Emergency => {
                        let style =
                            &self.styles[self.flow.cells[self.flow.index(b.byte) - 1].style];
                        b.kind = BreakKind::Soft;
                        style.overflow_wrap == OverflowWrap::Anywhere
                            || style.word_break == WordBreak::BreakWord
                    }
                };
                if keep {
                    self.breaks[*kept] = b;
                    *kept += 1;
                }
                *cursor += 1;
            }
        }
        self.breaks.truncate(*kept);
        true
    }
    pub(crate) fn prepare(
        items: &Items,
        styles: &[TextStyle],
        settings: Settings,
        shaper: &mut dyn Shaper,
        seed: Option<(&bidi::Checkpoint, BreakState)>,
    ) -> Result<Self, LayoutRefusal> {
        crate::work::finish(Self::prepare_steps(
            items.clone(),
            alloc::rc::Rc::new(styles.to_vec()),
            settings,
            shaper,
            seed,
            crate::work::Work::default(),
        ))
    }

    async fn prepare_steps(
        items: Items,
        owned_styles: alloc::rc::Rc<Vec<TextStyle>>,
        settings: Settings,
        shaper: &mut dyn Shaper,
        seed: Option<(&bidi::Checkpoint, BreakState)>,
        mut work: crate::work::Work,
    ) -> Result<Self, LayoutRefusal> {
        let styles = &owned_styles[..];
        let work = &mut work;
        let mut flow = whitespace::collapsed(
            &items,
            styles,
            settings.applies(PlaceRule::Collapsing),
            settings.applies(PlaceRule::CollapsedBox),
            work,
        )
        .await;
        // A shaper that holds runs of an equal text is asked by the text it holds them
        // under, so no request of this paragraph compares the two again.
        while work.can_wait_for_shaping {
            match shaper.poll_text(&flow.text) {
                Poll::Pending => crate::work::checkpoint().await,
                Poll::Ready(known) => {
                    flow.text = known.unwrap_or(flow.text);
                    break;
                }
            }
        }
        let default_base = u8::from(settings.direction == Direction::Rtl);
        let cells = flow.cells.len();
        let mut start = 0;
        let mut parts = Vec::new();
        if flow.text.is_ascii() {
            let mut offset = 0usize;
            for chunk in flow.text.as_bytes().chunks(256) {
                if work.due_chunk(chunk.len()) {
                    crate::work::checkpoint().await;
                }
                for (k, &b) in chunk.iter().enumerate() {
                    if b < 0x20 && matches!(b, b'\n' | b'\r' | 0x0B | 0x0C | 0x1C..=0x1E) {
                        parts.push(offset + k + 1);
                    }
                }
                offset += chunk.len();
            }
        } else {
            for (i, ch) in flow.text.char_indices() {
                charge!(work);
                let is_break = if ch.is_ascii() {
                    matches!(ch, '\n' | '\r' | '\x0B' | '\x0C' | '\x1C'..='\x1E')
                } else {
                    crate::linebreak::mandatory(line_break_class(ch))
                        || exact_text_tables::bidi_class(ch) == exact_text_tables::BidiClass::B
                };
                if is_break {
                    parts.push(i + ch.len_utf8());
                }
            }
        }
        if start < flow.text.len() && parts.last() != Some(&flow.text.len()) {
            parts.push(flow.text.len());
        }
        let style0 = &styles[0];
        let (open0, close0) = if matches!(
            style0.unicode_bidi,
            UnicodeBidi::BidiOverride | UnicodeBidi::IsolateOverride
        ) {
            bidi::controls(UnicodeBidi::BidiOverride, settings.direction)
        } else {
            ("", "")
        };
        let (mut merged, bases) = if parts.len() == 1 && open0.is_empty() {
            let part = &flow.text[..parts[0]];
            let base = (style0.unicode_bidi != UnicodeBidi::Plaintext).then_some(default_base);
            let p = if let Some((checkpoint, _)) = seed {
                bidi::resolve_steps(part, None, Some(checkpoint), work).await
            } else {
                bidi::resolve_steps(part, base, None, work).await
            };
            let bases = crate::work::filled(work, p.base, p.levels.len()).await;
            (p, bases)
        } else {
            let mut merged = bidi::resolve("", Some(default_base));
            // Each of these has a place for every cell from the start, so a part of the
            // paragraph added moves none before it.
            let mut bases = Vec::with_capacity(cells);
            for table in [&mut merged.original, &mut merged.classes] {
                table.reserve(cells);
            }
            merged.levels.reserve(cells);
            merged.checkpoints.reserve(cells);
            for end in parts {
                let part = &flow.text[start..end];
                start = end;
                let offset = flow.byte(bases.len());
                let base = (style0.unicode_bidi != UnicodeBidi::Plaintext).then_some(merged.base);
                let wrapped = if open0.is_empty() {
                    String::new()
                } else {
                    format!("{open0}{part}{close0}")
                };
                let p = if let Some((checkpoint, _)) = seed.filter(|_| offset == 0) {
                    bidi::resolve_steps(part, None, Some(checkpoint), work).await
                } else {
                    bidi::resolve_steps(
                        if open0.is_empty() { part } else { &wrapped },
                        base,
                        None,
                        work,
                    )
                    .await
                };
                let skip = usize::from(!open0.is_empty());
                let r = skip..p.levels.len() - skip;
                let whole = bases.len() + r.len();
                crate::work::grow(work, &mut bases, p.base, whole).await;
                crate::work::extend(work, &mut merged.levels, &p.levels[r.clone()]).await;
                crate::work::extend(work, &mut merged.original, &p.original[r.clone()]).await;
                crate::work::extend(work, &mut merged.classes, &p.classes[r]).await;
                for mut checkpoint in p.checkpoints {
                    charge!(work);
                    checkpoint.byte += offset;
                    merged.checkpoints.push(checkpoint);
                }
            }
            (merged, bases)
        };
        merged.base = bases.first().copied().unwrap_or(merged.base);
        let cluster_starts = crate::grapheme::boundary_steps(&flow.text, cells, work).await;
        let mut itemization =
            itemize::itemize_steps(&flow, styles, &merged, &cluster_starts, shaper, work).await?;
        let (breaks, word_segmentations) = for_flow(
            &flow,
            styles,
            shaper,
            &cluster_starts,
            seed.map(|s| s.1).unwrap_or_default(),
            [
                PlaceRule::Wrap,
                PlaceRule::EndStays,
                PlaceRule::NewlineRange,
                PlaceRule::PlaceBetweenSpaces,
                PlaceRule::SeparatedPlaces,
            ]
            .map(|rule| settings.applies(rule)),
            work,
        )
        .await;
        let mut tab_face = None;
        if work.can_wait_for_shaping
            && (itemization.runs.len() > 1 || !flow.space_or_hyphen_shapes.is_empty())
        {
            if let Some(collector) = shaper.collector() {
                collector.reserve(itemization.runs.len());
                for run in &itemization.runs {
                    charge!(work);
                    let span = flow.index(run.bytes.start)..flow.index(run.bytes.end);
                    if span.len() == 1
                        && matches!(flow.cells[span.start].kind, ItemKind::EmptyInline { .. })
                    {
                        continue;
                    }
                    shaping::collect_request(
                        collector,
                        &flow.text,
                        run,
                        &styles[run.style],
                        run.bytes.clone(),
                        Default::default(),
                        work,
                    )
                    .await;
                }
                for &i in &flow.space_or_hyphen_shapes {
                    charge!(work);
                    let c = &flow.cells[i];
                    let at = itemization
                        .runs
                        .partition_point(|run| run.bytes.end <= c.byte);
                    let run = &itemization.runs[at];
                    if c.kind == ItemKind::Tab {
                        let space = tab_space_run(run, &styles[0], shaper, &mut tab_face);
                        shaping::collect_request(
                            shaper.collector().unwrap(),
                            &" ".into(),
                            &space,
                            &styles[0],
                            0..1,
                            Default::default(),
                            work,
                        )
                        .await;
                    } else if settings.applies(PlaceRule::HyphenBeforeSpace)
                        && whitespace::wraps(styles[c.style].white_space)
                        && hyphen::following(&flow, styles, &merged.levels, i).is_some()
                    {
                        shaping::collect_request(
                            shaper.collector().unwrap(),
                            &flow.text,
                            run,
                            &styles[c.style],
                            c.byte..flow.byte(i + 1),
                            shaping::Edges {
                                hyphen: true,
                                ..Default::default()
                            },
                            work,
                        )
                        .await;
                    }
                }
                while shaper.collector().unwrap().poll_batch().is_pending() {
                    crate::work::checkpoint().await;
                }
            }
        }
        let mut runs = CachedRuns {
            values: Vec::with_capacity(itemization.runs.len()),
            releases: work.releases.clone(),
        };
        let mut advances = crate::work::filled(work, 0., cells).await;
        let mut metrics = Vec::with_capacity(itemization.runs.len());
        let mut tabs = vec![];
        let mut spaced_hyphens = Vec::new();
        let mut shape_failure = None;
        let mut accepted = |result: Result<ShapedRun, ShapeFailure>, font| {
            result.unwrap_or_else(|error| {
                shape_failure = Some(error);
                shaping::empty_run(font)
            })
        };
        for run in &mut itemization.runs {
            charge!(work);
            let style = &styles[run.style];
            let span = flow.index(run.bytes.start)..flow.index(run.bytes.end);
            let mut shaped = if span.len() == 1
                && matches!(flow.cells[span.start].kind, ItemKind::EmptyInline { .. })
            {
                shaping::empty_run(run.font)
            } else {
                accepted(
                    shaping::isolated_steps(
                        shaper,
                        &flow.text,
                        run,
                        style,
                        run.bytes.clone(),
                        Default::default(),
                        work,
                    )
                    .await,
                    run.font,
                )
            };
            if span.len() == 1 {
                match flow.cells[span.start].kind {
                    ItemKind::AtomicInline { width, .. } => {
                        advances[span.start] = width.to_f64();
                        shaped.glyphs = Box::default();
                    }
                    ItemKind::ForcedBreak => shaped.glyphs = Box::default(),
                    ItemKind::Tab => {
                        // Tab stops are measured in the block container's
                        // space advance (CSS Text 3 §4.2).
                        let root = &styles[0];
                        let space = tab_space_run(run, root, shaper, &mut tab_face);
                        let width = accepted(
                            shaping::isolated_steps(
                                shaper,
                                &" ".into(),
                                &space,
                                root,
                                0..1,
                                Default::default(),
                                work,
                            )
                            .await,
                            space.font,
                        )
                        .glyphs
                        .iter()
                        .map(|g| f64::from(g.advance))
                        .sum::<f64>();
                        let interval = match style.properties.as_deref().and_then(|p| p.tab_size) {
                            Some(exact_layout::TabSize::Length(length)) => length.to_f64(),
                            Some(exact_layout::TabSize::Spaces(count)) => width * f64::from(count),
                            None => width * settings.tab_size,
                        };
                        tabs.push((
                            span.start,
                            TabStop {
                                interval,
                                minimum: width * 0.5,
                            },
                        ));
                        shaped.glyphs = Box::default();
                    }
                    _ => (),
                }
            }
            for g in &shaped.glyphs {
                charge!(work);
                advances[flow.index(g.cluster as usize)] += f64::from(g.advance);
            }
            run.font = shaped.font;
            let m = shaper.metrics(shaped.font);
            metrics.push(m);
            runs.push(CachedRun::build(run.clone(), shaped, work).await);
        }
        let strut = shaper.metrics(styles[0].font.font);
        let box_fonts = crate::work::collect(
            work,
            itemization
                .boxes
                .iter()
                .map(|bx| shaper.metrics(styles[bx.style].font.font)),
        )
        .await;
        let mut edge_width = crate::work::filled(work, (0., 0.), cells).await;
        for e in &itemization.edges {
            charge!(work);
            let i = flow.index(e.byte);
            if e.start {
                if let Some(v) = edge_width.get_mut(i) {
                    v.0 += e.width
                }
            } else if i > 0 {
                edge_width[i - 1].1 += e.width
            }
        }
        // A list of one more than the cells, its room taken once and its first entry set.
        fn started<T>(first: T, cells: usize) -> Vec<T> {
            let mut list = Vec::with_capacity(cells + 1);
            list.push(first);
            list
        }
        let mut prefix = started(0., cells);
        let mut break_space_items: Vec<Range<usize>> = Vec::new();
        let (mut edge_prefix, mut removed_edge_prefix) = if itemization.edges.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            (started(0., cells), started(0., cells))
        };
        let mut trim_end = started(0, cells);
        let mut trim_start = crate::work::filled(work, 0, cells + 1).await;
        for (i, c) in flow.cells.iter().enumerate() {
            charge!(work);
            if c.kind == ItemKind::SoftHyphen
                && settings.applies(PlaceRule::HyphenBeforeSpace)
                && whitespace::wraps(styles[c.style].white_space)
            {
                if let Some((end, following)) = hyphen::following(&flow, styles, &merged.levels, i)
                {
                    let at = runs.partition_point(|r| r.run.bytes.end <= c.byte);
                    let run = &runs[at].run;
                    let glyphs = accepted(
                        shaping::isolated_steps(
                            shaper,
                            &flow.text,
                            run,
                            &styles[c.style],
                            c.byte..flow.byte(i + 1),
                            shaping::Edges {
                                hyphen: true,
                                ..Default::default()
                            },
                            work,
                        )
                        .await,
                        run.font,
                    );
                    let width = glyphs.glyphs.iter().map(|g| f64::from(g.advance)).sum();
                    spaced_hyphens.push(SpacedHyphen {
                        cell: i,
                        end,
                        following,
                        width,
                        glyphs,
                    });
                }
            }
            advances[i] += edge_width[i].0 + edge_width[i].1;
            if let Some(&previous) = edge_prefix.last() {
                edge_prefix.push(previous + edge_width[i].0 + edge_width[i].1);
                // At a soft wrap, the edges on a collapsible space the line
                // removes take no part in its fit: a box closed after such a
                // space may overflow (the pinned browser's closing-edge
                // controls). At a forced break or the paragraph's end they do.
                let removed = c.ch == ' '
                    && whitespace::phase_two(styles[c.style].white_space)
                        == whitespace::Trailing::Remove;
                let previous = removed_edge_prefix.last().copied().unwrap_or_default();
                removed_edge_prefix.push(
                    previous
                        + if removed {
                            edge_width[i].0 + edge_width[i].1
                        } else {
                            0.
                        },
                );
            }
            if matches!(c.kind, ItemKind::Text) {
                if styles[c.style].white_space == WhiteSpace::BreakSpaces {
                    match break_space_items.last_mut() {
                        Some(run)
                            if run.end == i
                                && flow.cells[i - 1].kind == ItemKind::Text
                                && flow.cells[i - 1].style == c.style
                                && merged.levels[i - 1] == merged.levels[i] =>
                        {
                            run.end += 1
                        }
                        _ => break_space_items.push(i..i + 1),
                    }
                }
                advances[i] += styles[c.style].letter_spacing.to_f64();
                if c.ch == ' ' {
                    advances[i] += styles[c.style].word_spacing.to_f64()
                }
            }
            // A forced ending in the same text item terminates that item.
            // A separate forced ending leaves the space's soft break intact.
            if c.kind == ItemKind::ForcedBreak
                && i > 0
                && flow.cells[i - 1].ch == ' '
                && flow.same_text_item(i - 1, i)
            {
                if let Some(item) = break_space_items.last_mut().filter(|item| item.end == i) {
                    item.end += 1;
                }
            }
            prefix.push(prefix[i] + advances[i]);
            let trailing = whitespace::phase_two(styles[c.style].white_space);
            let space = matches!(c.ch, ' ' | '\t');
            // A preserved space hangs even when it carries a box's edge; the
            // edge is still measured after it (CSS Text 3 §4.1.3).
            // The border around a blank leaf establishes line height, while
            // the collapsed leaf still lets a preceding trailing space trim.
            let trim = match c.kind {
                ItemKind::EmptyInline { decorated } => {
                    !decorated
                        || !c.source.is_empty()
                            && flow.opening_decorations_at(c.byte).last() == Some(false)
                }
                _ => false,
            } || (space && trailing != whitespace::Trailing::Keep)
                || (edge_width[i] == (0., 0.) && c.kind == ItemKind::ForcedBreak);
            trim_end.push(if trim { trim_end[i] } else { i + 1 });
        }
        trim_start[flow.cells.len()] = flow.cells.len();
        // A line's leading collapsible spaces are removed past any
        // out-of-flow place before or among them: the place is no content
        // of the line, and its own style is not read.
        for (i, c) in flow.cells.iter().enumerate().rev() {
            charge!(work);
            let space = c.ch == ' ' && whitespace::collapses(styles[c.style].white_space);
            let place = c.kind.place() && settings.applies(PlaceRule::LeadingTrim);
            trim_start[i] = if (space || place) && edge_width[i] == (0., 0.) {
                trim_start[i + 1]
            } else {
                i
            }
        }
        Ok(Self {
            cluster_starts,
            word_segmentations,
            items,
            flow,
            styles: owned_styles,
            bidi: merged,
            breaks,
            raw_breaks: None,
            itemization,
            runs,
            settings,
            shape_failure,
            prefix,
            break_space_items,
            spaced_hyphens,
            tabs,
            trim_end,
            trim_start,
            edge_width,
            edge_prefix,
            removed_edge_prefix,
            metrics,
            box_fonts,
            bases,
            strut,
        })
    }
}
