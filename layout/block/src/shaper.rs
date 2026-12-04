//! Replay synchronous text requests from the job's delivered batch.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::{
    collections::{BTreeMap, VecDeque},
    rc::Rc,
};
use core::{
    cell::{Cell, RefCell},
    ops::Range,
    task::Poll,
};
use exact_layout::no_std_collections::HashMap;
use exact_layout::*;

pub(crate) struct PreparationReply {
    node: NodeKey,
    releases: FragmentArena,
    outgoing: RefCell<Vec<(NodeKey, ShapeInput)>>,
    posted: Cell<bool>,
    answers: RefCell<VecDeque<ShapeResult>>,
}
impl PreparationReply {
    pub fn new(node: NodeKey, releases: FragmentArena) -> Self {
        Self {
            node,
            releases,
            outgoing: Default::default(),
            posted: Cell::new(false),
            answers: Default::default(),
        }
    }
    pub fn take_post(&self) -> Option<FrameStep> {
        self.posted
            .replace(false)
            .then(|| FrameStep::Shape(self.outgoing.take()))
    }
    pub fn receive(&self, results: &[ShapeResult]) -> bool {
        let mut answers = self.answers.borrow_mut();
        if answers.is_empty() {
            answers.reserve(results.len());
        }
        let start = answers.len();
        answers.extend(results.iter().skip(start).take(32).cloned());
        answers.len() == results.len()
    }
}

impl Drop for PreparationReply {
    fn drop(&mut self) {
        self.releases.retire_values(self.outgoing.take());
        self.releases.retire_values(self.answers.take());
    }
}

/// The glyphs of a reply copied out of the store in one call of `poll_shape`.
const GLYPHS_A_POLL: usize = 4096;
/// The bytes of a failed reply shaped provisionally in one call of `poll_shape`.
const PROVISIONAL_BYTES: usize = 1024;

/// A failed reply shaped provisionally a chunk a poll: each chunk shapes at most
/// `PROVISIONAL_BYTES` bytes through `DeterministicShaper`, then gathers into one
/// `ShapedRun` `GLYPHS_A_POLL` glyphs a poll.
struct Provisional {
    input: ShapeInput,
    cursor: usize,
    rtl: bool,
    chunks: Vec<Box<[Glyph]>>,
    total: usize,
    glyphs: Option<Vec<Glyph>>,
    safe_break: Vec<bool>,
    safe_concat: Vec<bool>,
    gather_chunk: usize,
    gather_offset: usize,
}
impl Provisional {
    fn new(input: ShapeInput, rtl: bool) -> Self {
        let cursor = if rtl {
            input.target.end
        } else {
            input.target.start
        };
        Self {
            input,
            cursor,
            rtl,
            chunks: Vec::new(),
            total: 0,
            glyphs: None,
            safe_break: Vec::new(),
            safe_concat: Vec::new(),
            gather_chunk: 0,
            gather_offset: 0,
        }
    }
    fn next_slice(&mut self, paragraph: &str) -> Option<Range<usize>> {
        if self.rtl {
            if self.cursor <= self.input.target.start {
                return None;
            }
            let raw = self
                .cursor
                .saturating_sub(PROVISIONAL_BYTES)
                .max(self.input.target.start);
            let start = if raw == self.input.target.start {
                raw
            } else {
                let mut s = paragraph.floor_char_boundary(raw);
                if s < self.input.target.start {
                    s = self.input.target.start;
                }
                if s == self.cursor {
                    s = paragraph.floor_char_boundary(self.cursor - 1);
                }
                s
            };
            let range = start..self.cursor;
            self.cursor = start;
            Some(range)
        } else {
            if self.cursor >= self.input.target.end {
                return None;
            }
            let raw = (self.cursor + PROVISIONAL_BYTES).min(self.input.target.end);
            let end = if raw == self.input.target.end {
                raw
            } else {
                let mut e = paragraph.floor_char_boundary(raw);
                if e <= self.cursor {
                    e = paragraph.ceil_char_boundary(self.cursor + 1);
                }
                e.min(self.input.target.end)
            };
            let range = self.cursor..end;
            self.cursor = end;
            Some(range)
        }
    }
    fn step_gather(&mut self, font: FontId) -> Option<ShapedRun> {
        let glyphs = self
            .glyphs
            .get_or_insert_with(|| Vec::with_capacity(self.total));
        if self.safe_break.capacity() < self.total {
            self.safe_break.reserve(self.total - self.safe_break.len());
            self.safe_concat
                .reserve(self.total - self.safe_concat.len());
        }
        let mut budget = GLYPHS_A_POLL;
        while budget > 0 && self.gather_chunk < self.chunks.len() {
            let chunk = &self.chunks[self.gather_chunk];
            let avail = chunk.len() - self.gather_offset;
            let take = avail.min(budget);
            glyphs.extend_from_slice(&chunk[self.gather_offset..self.gather_offset + take]);
            self.safe_break.extend(core::iter::repeat_n(false, take));
            self.safe_concat.extend(core::iter::repeat_n(false, take));
            self.gather_offset += take;
            budget -= take;
            if self.gather_offset == chunk.len() {
                self.chunks[self.gather_chunk] = Box::default();
                self.gather_chunk += 1;
                self.gather_offset = 0;
            }
        }
        if self.gather_chunk < self.chunks.len() {
            return None;
        }
        Some(ShapedRun {
            font,
            glyphs: self.glyphs.take().unwrap().into_boxed_slice(),
            unsafe_to_break: Some(core::mem::take(&mut self.safe_break)),
            unsafe_to_concat: Some(core::mem::take(&mut self.safe_concat)),
        })
    }
}

/// A reply as long as its run, on its way out of the store a part a poll: the paragraph
/// takes its run by value, and the store keeps the one the host delivered.
struct Copying {
    input: ShapeInput,
    from: Rc<ShapedRun>,
    glyphs: Vec<Glyph>,
    flags: [Option<BitSet>; 2],
}
impl Copying {
    fn new(input: ShapeInput, from: Rc<ShapedRun>) -> Self {
        let room = |flags: &Option<BitSet>| flags.as_ref().map(|f| Vec::with_capacity(f.len()));
        Self {
            input,
            glyphs: Vec::with_capacity(from.glyphs.len()),
            flags: [room(&from.unsafe_to_break), room(&from.unsafe_to_concat)],
            from,
        }
    }
    /// Copies one part; the run once it is whole.
    fn step(&mut self) -> Option<ShapedRun> {
        fn part<T: Copy>(to: &mut Vec<T>, from: &[T]) -> bool {
            let more = (from.len() - to.len()).min(GLYPHS_A_POLL);
            to.extend_from_slice(&from[to.len()..][..more]);
            to.len() == from.len()
        }
        let mut whole = part(&mut self.glyphs, &self.from.glyphs);
        let from = [&self.from.unsafe_to_break, &self.from.unsafe_to_concat];
        for (to, from) in self.flags.iter_mut().zip(from) {
            if let (Some(to), Some(from)) = (to, from) {
                whole &= part(to, from);
            }
        }
        let [unsafe_to_break, unsafe_to_concat] =
            whole.then(|| core::mem::take(&mut self.flags))?;
        Some(ShapedRun {
            glyphs: core::mem::take(&mut self.glyphs).into_boxed_slice(),
            font: self.from.font,
            unsafe_to_break,
            unsafe_to_concat,
        })
    }
}

/// The bytes of a paragraph one poll compares with the text the shaper holds runs of.
const TEXT_A_POLL: usize = 1 << 16;

#[derive(Default)]
pub(crate) struct BatchShaper {
    /// The text the shaper's runs are of, and the bytes of a text shown after it that
    /// are found equal to it so far.
    text: Option<ShapeParagraph>,
    compared: usize,
    copying: Option<Box<Copying>>,
    provisional: Option<Box<Provisional>>,
    provisional_bypass: bool,
    pub pending: VecDeque<ShapeInput>,
    pub preparation: Option<Rc<PreparationReply>>,
    ready: BTreeMap<ShapeInput, Option<ShapeResult>>,
    pub services: Option<Box<dyn Shaper>>,
    pub releases: Option<FragmentArena>,
    em: HashMap<FontId, f32>,
    metrics: HashMap<FontId, FontMetrics>,
    revision: u64,
}
impl BatchShaper {
    pub fn configure(
        &mut self,
        styles: &[TextStyle],
        at: usize,
        env: EnvRevision,
        epoch: Epoch,
    ) -> usize {
        if at == 0 {
            self.revision = env.0.rotate_left(29) ^ epoch.0;
        }
        let end = (at + 32).min(styles.len());
        for s in &styles[at..end] {
            self.em.insert(s.font.font, s.font.size);
            self.revision = self.revision.rotate_left(7)
                ^ u64::from(s.font.size.to_bits())
                ^ u64::from(s.font.weight);
        }
        end
    }
    fn answer(&mut self, input: ShapeInput, result: ShapeResult) {
        if let Ok(run) = &result {
            let size = self.em.get(&input.font).copied().unwrap_or(16.);
            self.em.entry(run.font).or_insert(size);
        }
        *self.ready.get_mut(&input).expect("requested run") = Some(result);
    }
    pub fn deliver(&mut self, runs: &[ShapeResult]) {
        assert_eq!(self.pending.len(), runs.len());
        for run in runs {
            let input = self.pending.pop_front().unwrap();
            self.answer(input, run.clone());
        }
    }
    pub fn batch(&self, node: NodeKey) -> FrameStep {
        FrameStep::Shape(self.pending.iter().cloned().map(|r| (node, r)).collect())
    }
    fn input(&self, r: &ShapeRequest<'_>) -> ShapeInput {
        ShapeInput {
            paragraph: r
                .shared
                .filter(|p| core::ptr::eq(p.as_str(), r.paragraph))
                .cloned()
                .unwrap_or_else(|| r.paragraph.into()),
            target: r.target.clone(),
            context: r.context.clone(),
            font: r.font,
            features: r.features,
            level: r.level,
            script: r.script,
            lang: r.lang,
            metric_revision: self.revision,
        }
    }
    fn queue(&mut self, input: ShapeInput) {
        if let alloc::collections::btree_map::Entry::Vacant(slot) = self.ready.entry(input.clone())
        {
            slot.insert(None);
            if let Some(io) = &self.preparation {
                io.outgoing.borrow_mut().push((io.node, input.clone()));
            }
            self.pending.push_back(input);
        }
    }
}
impl Drop for BatchShaper {
    fn drop(&mut self) {
        if let Some(arena) = &self.releases {
            arena.retire_values(core::mem::take(&mut self.ready));
            arena.retire_values(core::mem::take(&mut self.pending));
            if let Some(p) = self.provisional.take() {
                arena.retire_values(p.chunks);
            }
        }
    }
}
impl CollectShapes for BatchShaper {
    fn reserve(&mut self, runs: usize) {
        self.pending.reserve(runs);
        self.preparation
            .as_ref()
            .unwrap()
            .outgoing
            .borrow_mut()
            .reserve(runs);
    }
    fn collect(&mut self, r: &ShapeRequest<'_>) {
        self.queue(self.input(r));
    }
    fn poll_batch(&mut self) -> Poll<()> {
        let io = self.preparation.as_ref().unwrap().clone();
        if !io.outgoing.borrow().is_empty() {
            io.posted.set(true);
            return Poll::Pending;
        }
        let mut answers = io.answers.borrow_mut();
        for _ in 0..32 {
            let Some(answer) = answers.pop_front() else {
                break;
            };
            let input = self.pending.pop_front().unwrap();
            self.answer(input, answer);
        }
        if self.pending.is_empty() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
impl Shaper for BatchShaper {
    fn collector(&mut self) -> Option<&mut dyn CollectShapes> {
        Some(self)
    }
    fn poll_text(&mut self, shown: &ShapeParagraph) -> Poll<Option<ShapeParagraph>> {
        let held = self.text.get_or_insert_with(|| shown.clone());
        let (new, old) = (shown.as_bytes(), held.as_bytes());
        let end = (self.compared + TEXT_A_POLL).min(new.len());
        let from = self.compared.min(end);
        let equal = held.ptr_eq(shown)
            || held.hash() == shown.hash()
                && new.len() == old.len()
                && new[from..end] == old[from..end];
        if equal && end < new.len() && !held.ptr_eq(shown) {
            self.compared = end;
            return Poll::Pending;
        }
        self.compared = 0;
        if equal {
            return Poll::Ready(Some(held.clone()));
        }
        // Another text: the runs asked for from here on are of this one.
        self.text = Some(shown.clone());
        Poll::Ready(None)
    }
    fn poll_shape(&mut self, r: &ShapeRequest<'_>) -> Poll<ShapedRun> {
        if !self.pending.is_empty() && self.preparation.is_some() && self.poll_batch().is_pending()
        {
            return Poll::Pending;
        }
        let input = self.input(r);
        if self.copying.as_ref().is_some_and(|c| c.input != input) {
            self.copying = None;
        }
        if self.provisional.as_ref().is_some_and(|p| p.input != input) {
            if let (Some(arena), Some(old)) = (&self.releases, self.provisional.take()) {
                arena.retire_values(old.chunks);
            } else {
                self.provisional = None;
            }
        }
        if self.copying.is_none() && self.provisional.is_none() {
            match self.ready.get(&input) {
                Some(Some(Ok(run))) if run.glyphs.len() > GLYPHS_A_POLL => {
                    self.copying = Some(Box::new(Copying::new(input, run.clone())));
                    return Poll::Pending;
                }
                Some(Some(Err(_))) if r.target.len() > PROVISIONAL_BYTES => {
                    self.provisional = Some(Box::new(Provisional::new(input, r.level.0 % 2 == 1)));
                    return Poll::Pending;
                }
                _ => {}
            }
        }
        if let Some(copying) = &mut self.copying {
            let Some(run) = copying.step() else {
                return Poll::Pending;
            };
            self.copying = None;
            return Poll::Ready(run);
        }
        if let Some(mut prov) = self.provisional.take() {
            if let Some(slice) = prov.next_slice(r.paragraph) {
                let sub = ShapeRequest {
                    target: slice,
                    context: r.context.clone(),
                    ..*r
                };
                self.provisional_bypass = true;
                let part = self.shape(&sub);
                self.provisional_bypass = false;
                prov.total += part.glyphs.len();
                prov.chunks.push(part.glyphs);
                self.provisional = Some(prov);
                return Poll::Pending;
            }
            if let Some(run) = prov.step_gather(r.font) {
                return Poll::Ready(run);
            }
            self.provisional = Some(prov);
            return Poll::Pending;
        }
        let run = self.shape(r);
        if self.pending.is_empty() {
            Poll::Ready(run)
        } else {
            if let Some(preparation) = &self.preparation {
                preparation.posted.set(true);
            }
            Poll::Pending
        }
    }

    fn shape(&mut self, r: &ShapeRequest<'_>) -> ShapedRun {
        if !self.provisional_bypass {
            let input = self.input(r);
            match self.ready.get(&input) {
                Some(Some(Ok(run))) => return (**run).clone(),
                Some(Some(Err(_))) => {}
                _ => {
                    self.queue(input);
                    return ShapedRun {
                        font: r.font,
                        glyphs: Box::default(),
                        unsafe_to_break: None,
                        unsafe_to_concat: None,
                    };
                }
            }
        }
        DeterministicShaper {
            em: self.em.get(&r.font).copied().unwrap_or(16.),
        }
        .shape(r)
    }
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        if let Some(&metrics) = self.metrics.get(&font) {
            return metrics;
        }
        let metrics = if let Some(host) = &mut self.services {
            host.metrics(font)
        } else {
            DeterministicShaper {
                em: self.em.get(&font).copied().unwrap_or(16.),
            }
            .metrics(font)
        };
        self.metrics.insert(font, metrics);
        metrics
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        if let Some(host) = &mut self.services {
            return host.fallback(text, style, lang);
        }
        vec![(0..text.len(), style.font)]
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        self.services
            .as_mut()
            .and_then(|h| h.word_boundaries(text, lang))
    }
    fn capabilities(&self) -> ShaperCapabilities {
        if let Some(host) = &self.services {
            return host.capabilities();
        }
        ShaperCapabilities {
            range_in_context: true,
            unsafe_to_break: true,
            unsafe_to_concat: true,
        }
    }
}
