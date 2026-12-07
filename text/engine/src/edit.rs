//! Paragraph-owned artifacts and UTF-8 edit receipts (LLP 1186 E9).
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{
    bidi,
    items::{ItemKind, Items},
    linebreak::BreakState,
    lines::{BalancePolicy, Exclusions, Line, Prepared, Settings},
    shaping,
};
mod source;
use alloc::rc::Rc;
use core::{ops::Range, task::Poll};
use exact_layout::*;
use exact_text_tables::{bidi_class, script, BidiClass, Script as UcdScript};
use source::StyledSource;

#[derive(Clone, Debug)]
pub struct EditReceipt {
    pub range: Range<usize>,
    pub new_text: String,
    pub epoch: Epoch,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReflowMetrics {
    /// Retained scalars included in preparation windows, counting lookahead and repeated windows.
    pub existing_cp_in_windows: usize,
    /// New scalars included in preparation windows.
    pub new_cp_in_windows: usize,
    pub runs_reshaped: usize,
    pub existing_lines_revisited: usize,
    pub new_lines_emitted: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    StaleEpoch,
    InvalidRange,
    Layout(LayoutRefusal),
}
#[derive(Clone, Debug)]
struct Restart {
    bidi: bidi::Checkpoint,
    breaker: BreakState,
    after_lookahead: BreakState,
    next_script: UcdScript,
    next_level: Option<u8>,
    previous_level: Option<u8>,
    boxes: Vec<(NodeKey, Direction, VerticalAlign, usize, bool)>,
}
impl Restart {
    fn compatible(&self, r: &Self) -> bool {
        self.bidi.compatible(&r.bidi)
            && self.breaker == r.breaker
            && self.after_lookahead == r.after_lookahead
            && self.next_script == r.next_script
            && self.next_level == r.next_level
            && self.previous_level == r.previous_level
            && self.boxes == r.boxes
    }
}
/// A strong successor commits the script tail and resolves intervening spaces.
/// The retained bidi checkpoint must precede those spaces with every nested stack closed.
fn restart(p: &Prepared, byte: usize) -> Option<Restart> {
    if byte == 0 || byte >= p.flow.text.len() || p.styles[0].unicode_bidi != UnicodeBidi::Normal {
        return None;
    }
    let i = p.flow.index(byte);
    let next = p.flow.cells[i].ch();
    if !matches!(
        bidi_class(next),
        BidiClass::R | BidiClass::L | BidiClass::AL
    ) || matches!(script(next), UcdScript::Common | UcdScript::Inherited)
    {
        return None;
    }
    let edit = p.edit.as_ref()?;
    let cps = &edit.checkpoints;
    let cp = cps.get(cps.partition_point(|c| c.byte <= byte).checked_sub(1)?)?;
    if !p.flow.text[cp.byte..byte].chars().all(|c| c == ' ') {
        return None;
    }
    let j = p.runs.partition_point(|r| r.run.bytes.end <= byte);
    if !p.runs[j].safe_at(byte) || byte > p.itemization.committed_through {
        return None;
    }
    let b = p.breaks.binary_search_by_key(&byte, |b| b.byte()).ok()?;
    let stack = |mut current: Option<usize>| {
        let mut stack = vec![];
        while let Some(j) = current {
            stack.push(j);
            current = p.itemization.boxes[j].parent
        }
        stack.reverse();
        stack
    };
    let boxes = stack(p.itemization.context(i - 1))
        .into_iter()
        .zip(stack(p.itemization.context(i)))
        .take_while(|(a, b)| a == b)
        .map(|(j, _)| {
            let b = &p.itemization.boxes[j];
            (b.node, b.direction, b.align, b.style, b.culled)
        })
        .collect();
    let (breaker, after_lookahead) = edit.break_states[b];
    Some(Restart {
        boxes,
        bidi: cp.clone(),
        after_lookahead,
        breaker,
        next_script: script(next),
        previous_level: p.bidi.level(i - 1),
        next_level: p.bidi.level(i),
    })
}
#[derive(Clone)]
struct CachedLine {
    artifacts: Rc<Prepared>,
    local: Range<usize>,
    restart: Option<Restart>,
}
pub struct ParagraphState {
    text: String,
    styles: Vec<TextStyle>,
    styled: Option<StyledSource>,
    settings: Settings,
    epoch: Epoch,
    lines: Vec<Line>,
    cache: Vec<CachedLine>,
    had_exclusions: bool,
    environment: Option<EnvRevision>,
    balance: Option<BalancePolicy>,
}
fn shifted(n: usize, delta: isize) -> usize {
    n.checked_add_signed(delta)
        .expect("mapped paragraph offset")
}
fn shift_range(r: &mut Range<usize>, by: isize) {
    r.start = shifted(r.start, by);
    r.end = shifted(r.end, by)
}
fn place(l: &mut Line, source: isize, flat: isize, block: LayoutUnit) {
    shift_range(&mut l.source, source);
    if let Some((extent, _)) = &mut l.selection_extension {
        shift_range(&mut extent.source, source);
    }
    shift_range(&mut l.bytes, flat);
    l.block = l.block.add(block);
    l.discretionary = l.discretionary.map(|byte| shifted(byte, flat));
    for item in &mut l.text_ranges {
        item.byte = shifted(item.byte, flat);
        shift_range(&mut item.range.source, source);
    }
    for atom in &mut l.atomics {
        shift_range(&mut atom.source, source)
    }
    for g in &mut l.glyphs {
        shift_range(&mut g.source, source);
        g.glyph.cluster = shifted(g.glyph.cluster as usize, flat).try_into().unwrap()
    }
}
impl ParagraphState {
    pub fn new(
        text: String,
        style: TextStyle,
        settings: Settings,
        epoch: Epoch,
        shaper: &mut dyn Shaper,
        exclusions: Option<&Exclusions<'_>>,
    ) -> Result<Self, LayoutRefusal> {
        let items = Items::plain(&text);
        Self::build(
            text,
            &items,
            vec![style],
            settings,
            epoch,
            shaper,
            exclusions,
        )
    }
    pub fn with_items(
        source: String,
        items: &Items,
        styles: Vec<TextStyle>,
        settings: Settings,
        epoch: Epoch,
        shaper: &mut dyn Shaper,
        exclusions: Option<&Exclusions<'_>>,
    ) -> Result<Self, LayoutRefusal> {
        let styled = StyledSource::new(&source, items);
        let mut state = Self::build(source, items, styles, settings, epoch, shaper, exclusions)?;
        state.styled = Some(styled);
        Ok(state)
    }
    fn build(
        text: String,
        items: &Items,
        styles: Vec<TextStyle>,
        settings: Settings,
        epoch: Epoch,
        shaper: &mut dyn Shaper,
        exclusions: Option<&Exclusions<'_>>,
    ) -> Result<Self, LayoutRefusal> {
        let p = Rc::new(Prepared::new_editable(items, &styles, settings, shaper)?);
        let lines = p.layout(shaper, exclusions);
        let cache = lines
            .iter()
            .map(|l| CachedLine {
                restart: restart(&p, l.bytes.start),
                local: l.bytes.clone(),
                artifacts: p.clone(),
            })
            .collect();
        Ok(Self {
            text,
            styles,
            styled: None,
            settings: p.settings.clone(),
            epoch,
            lines,
            cache,
            had_exclusions: exclusions.is_some(),
            environment: None,
            balance: None,
        })
    }
    /// Install the linked selection policy when resolving a balanced paragraph.
    pub fn set_balance(
        &mut self,
        policy: BalancePolicy,
        shaper: &mut dyn Shaper,
    ) -> Result<(), LayoutRefusal> {
        if self.styles[0].text_wrap == TextWrap::Balance && !self.had_exclusions {
            let mut items = Items::default();
            if let Some(styled) = &self.styled {
                styled.window(&mut items, &self.text, 0..self.text.len())
            } else {
                items.push_text(&self.text, 0, 0)
            }
            let p = Rc::new(Prepared::prepare_editable(
                &items,
                &self.styles,
                self.settings.clone(),
                shaper,
                None,
            )?);
            self.lines = p.balanced(shaper, policy);
            self.cache = self
                .lines
                .iter()
                .map(|line| CachedLine {
                    local: line.bytes.clone(),
                    artifacts: p.clone(),
                    restart: restart(&p, line.bytes.start),
                })
                .collect()
        }
        self.balance = Some(policy);
        Ok(())
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }
    fn expanded_edge(&self, byte: usize, left: bool) -> usize {
        let line = self
            .lines
            .partition_point(|l| l.source.end <= byte)
            .min(self.lines.len().saturating_sub(1));
        let Some(c) = self.cache.get(line) else {
            return byte;
        };
        let l = &self.lines[line];
        let p = &c.artifacts;
        let base = p.flow.source_start(p.flow.index(c.local.start));
        let local = byte.saturating_sub(l.source.start) + base;
        let mut lo = 0usize;
        let mut hi = p.flow.cells.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if p.flow.source_end(mid) <= local {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let after = lo;
        let mut i = after.min(p.flow.cells.len() - 1);
        if left && after > 0 && (after == p.flow.cells.len() || p.flow.source_start(i) == local) {
            i = after - 1;
        }
        let j = p
            .runs
            .partition_point(|r| r.run.bytes.end <= p.flow.byte(i));
        let letter = |i: usize| {
            matches!(
                bidi_class(p.flow.cells[i].ch()),
                BidiClass::AL | BidiClass::R | BidiClass::NSM
            ) || p.flow.cells[i].ch() == '\u{200d}'
        };
        if let Some(r) = p
            .runs
            .get(j)
            .filter(|r| shaping::joining_run(&r.run) && letter(i))
        {
            if left {
                while i > 0 && p.flow.byte(i) > r.run.bytes.start && letter(i - 1) {
                    i -= 1
                }
            } else {
                while p.flow.byte(i + 1) < r.run.bytes.end && letter(i + 1) {
                    i += 1
                }
            }
        }
        let cluster_starts = &p.edit.as_ref().expect("editable paragraph").cluster_starts;
        let cell_byte = p.flow.byte(i) as u32;
        let k = cluster_starts.partition_point(|&n| n <= cell_byte);
        let edge = if left {
            p.flow
                .source_start(p.flow.index(cluster_starts[k - 1] as usize))
        } else {
            p.flow
                .source_end(p.flow.index(cluster_starts[k] as usize) - 1)
        };
        shifted(l.source.start, edge as isize - base as isize)
    }
    pub fn apply(
        &mut self,
        edit: EditReceipt,
        shaper: &mut dyn Shaper,
        exclusions: Option<&Exclusions<'_>>,
    ) -> Result<ReflowMetrics, EditError> {
        self.apply_in_environment(edit, shaper, exclusions, None)
    }
    /// Equal revisions certify that the exclusion function describes the same geometry.
    pub fn apply_in_environment(
        &mut self,
        edit: EditReceipt,
        shaper: &mut dyn Shaper,
        exclusions: Option<&Exclusions<'_>>,
        revision: Option<EnvRevision>,
    ) -> Result<ReflowMetrics, EditError> {
        let geometry_changed = self.had_exclusions != exclusions.is_some()
            || exclusions.is_some() && (self.environment.is_none() || self.environment != revision);
        let balance = self
            .balance
            .filter(|_| self.styles[0].text_wrap == TextWrap::Balance && exclusions.is_none());
        if edit.epoch <= self.epoch {
            return Err(EditError::StaleEpoch);
        }
        if self.text.get(edit.range.clone()).is_none() {
            return Err(EditError::InvalidRange);
        }
        // A host may select any target's face from the whole flattened paragraph.
        // Small windows can also refuse the edit, so prepare those before changing the source.
        let staged = !shaper.fallback_is_edit_local() || shaper.fallback_window_limit() < 4;
        let rebuild = staged || geometry_changed || balance.is_some();
        let mut metrics = ReflowMetrics::default();
        let n = self.lines.len();
        let touched = self
            .expanded_edge(edit.range.start, true)
            .min(edit.range.start);
        let dirty_end = self
            .expanded_edge(edit.range.end, false)
            .max(edit.range.end);
        let changed = self
            .lines
            .partition_point(|l| l.source.end <= touched)
            .min(n.saturating_sub(1));
        let mut begin = changed.saturating_sub(1);
        if rebuild || self.styles[0].unicode_bidi == UnicodeBidi::Plaintext {
            begin = 0
        }
        while begin > 0 && self.cache[begin].restart.is_none() {
            begin -= 1
        }
        let source = if begin == 0 {
            0
        } else {
            self.lines[begin].source.start
        };
        let flat = if begin == 0 {
            0
        } else {
            self.lines[begin].bytes.start
        };
        let block = if begin == 0 {
            LayoutUnit::ZERO
        } else {
            self.lines[begin].block
        };
        let seed = self.cache.get(begin).and_then(|c| c.restart.clone());
        let delta = edit.new_text.len() as isize - edit.range.len() as isize;
        let mut next = staged.then(|| (self.text.clone(), self.styled.clone()));
        let (text, styled) = match &mut next {
            Some((text, styled)) => (text, styled),
            None => (&mut self.text, &mut self.styled),
        };
        if let Some(rich) = styled {
            rich.apply(&edit)
        }
        text.replace_range(edit.range.clone(), &edit.new_text);
        let new_end = edit.range.start + edit.new_text.len();
        let suffix = self.lines.partition_point(|l| l.source.start <= dirty_end);
        let mut window = if rebuild { n } else { (suffix + 3).min(n) };
        // A partial preparation window ends at a certified boundary with a lookahead line.
        // Geometric extension bounds rescans if a changed state propagates down the paragraph.
        loop {
            while window < n
                && (self.cache[window].restart.is_none()
                    || self.styles[0].unicode_bidi == UnicodeBidi::Plaintext)
            {
                window += 1
            }
            let limit = if window == n {
                text.len()
            } else {
                shifted(self.lines[window].source.start, delta)
            };
            let slice = &text[source..limit];
            metrics.existing_cp_in_windows += text[source..edit.range.start].chars().count()
                + text[new_end..limit].chars().count();
            metrics.new_cp_in_windows += edit.new_text.chars().count();
            let mut counted = CountShapes {
                inner: shaper,
                calls: 0,
            };
            let items = if let Some(styled) = &styled {
                let mut items = Items::default();
                if let Some(s) = &seed {
                    for &(node, direction, vertical_align, style, culled) in &s.boxes {
                        items.push(
                            ItemKind::InlineBoxStart {
                                node,
                                direction,
                                continuation: true,
                                padding_start: LayoutUnit::ZERO,
                                border_start: LayoutUnit::ZERO,
                                margin_start: LayoutUnit::ZERO,
                                vertical_align,
                                paint_only: culled,
                            },
                            0..0,
                            style,
                        );
                    }
                }
                styled.window(&mut items, text, source..limit);
                items
            } else {
                Items::plain(slice)
            };
            let p = Rc::new(
                Prepared::prepare_editable(
                    &items,
                    &self.styles,
                    self.settings.clone(),
                    &mut counted,
                    seed.as_ref().map(|s| (&s.bidi, s.breaker)),
                )
                .map_err(EditError::Layout)?,
            );
            let mut job = p.synchronous_job();
            job.block = block;
            job.continuation = begin > 0;
            let mut chosen = balance.map(|policy| p.balanced(&mut counted, policy).into_iter());
            let mut next_lines = vec![];
            let mut next_cache = vec![];
            let mut convergence = None;
            loop {
                let line = if let Some(lines) = &mut chosen {
                    let Some(line) = lines.next() else { break };
                    line
                } else {
                    match job.next(&p, &mut counted, exclusions, &mut Budget::new(u32::MAX)) {
                        Poll::Ready(Some(l)) => l,
                        Poll::Ready(None) => break,
                        Poll::Pending => continue,
                    }
                };
                let local = line.bytes.clone();
                let end = local.end;
                let mut line = line;
                place(&mut line, source as isize, flat as isize, LayoutUnit::ZERO);
                if line.source.start < edit.range.start || line.source.start >= new_end {
                    metrics.existing_lines_revisited += 1
                } else {
                    metrics.new_lines_emitted += 1
                }
                let state = if local.start == 0 {
                    seed.clone()
                } else {
                    restart(&p, local.start)
                };
                next_cache.push(CachedLine {
                    local,
                    artifacts: p.clone(),
                    restart: state,
                });
                let source_end = line.source.end;
                let flat_end = line.bytes.end;
                next_lines.push(line);
                if source_end < shifted(dirty_end, delta) || source_end == limit || rebuild {
                    continue;
                }
                let old_end = shifted(source_end, -delta);
                let Ok(j) = self
                    .lines
                    .binary_search_by_key(&old_end, |l| l.source.start)
                else {
                    continue;
                };
                if j <= begin || j >= window {
                    continue;
                }
                let Some(old) = &self.cache[j].restart else {
                    continue;
                };
                if restart(&p, end).is_some_and(|s| s.compatible(old))
                    && (exclusions.is_none() || self.lines[j].block == job.block)
                {
                    convergence = Some((
                        j,
                        flat_end as isize - self.lines[j].bytes.start as isize,
                        job.block.sub(self.lines[j].block),
                    ));
                    break;
                }
            }
            metrics.runs_reshaped += counted.calls;
            if window < n && convergence.is_none() {
                window = (begin + 2 * (window - begin)).min(n);
                continue;
            }
            let stop = if let Some((j, flat_delta, block_delta)) = convergence {
                for l in &mut self.lines[j..] {
                    place(l, delta, flat_delta, block_delta)
                }
                j
            } else {
                n
            };
            self.lines.splice(begin..stop, next_lines);
            self.cache.splice(begin..stop, next_cache);
            break;
        }
        if let Some((text, styled)) = next {
            self.text = text;
            self.styled = styled;
        }
        self.environment = revision;
        self.epoch = edit.epoch;
        self.had_exclusions = exclusions.is_some();
        Ok(metrics)
    }
}
struct CountShapes<'a> {
    inner: &'a mut dyn Shaper,
    calls: usize,
}
impl Shaper for CountShapes<'_> {
    fn shape(&mut self, req: &ShapeRequest<'_>) -> ShapedRun {
        self.calls += 1;
        self.inner.shape(req)
    }
    fn metrics(&mut self, f: FontId) -> FontMetrics {
        self.inner.metrics(f)
    }
    fn fallback(&mut self, s: &str, f: &FontStyle, l: Lang) -> Vec<(Range<usize>, FontId)> {
        self.inner.fallback(s, f, l)
    }
    fn fallback_is_edit_local(&self) -> bool {
        self.inner.fallback_is_edit_local()
    }
    fn fallback_window_limit(&self) -> usize {
        self.inner.fallback_window_limit()
    }
    fn fallback_window(
        &mut self,
        paragraph: &str,
        target: Range<usize>,
        font: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        self.inner.fallback_window(paragraph, target, font, lang)
    }
    fn word_boundaries(&mut self, s: &str, l: Lang) -> Option<Segmentation> {
        self.inner.word_boundaries(s, l)
    }
    fn capabilities(&self) -> ShaperCapabilities {
        self.inner.capabilities()
    }
}
