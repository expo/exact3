//! Shape tickets and replies are allocated on the first request from an inline frame.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

/// A single-use ticket already delivered by the host. Only a fully checked run
/// can enter the metric cache or reach its frame.
#[derive(Debug)]
pub(crate) struct CheckingShape {
    ticket: ShapeTicket,
    index: usize,
    input: ShapeInput,
    run: ShapedRun,
    checked: usize,
}
const GLYPHS_PER_CHECK: usize = 1024;

pub(crate) trait ShapeStore {
    fn tables(&self) -> &ShapeTables;
    fn tables_mut(&mut self) -> &mut ShapeTables;
    fn close(self: Box<Self>, arena: &FragmentArena);
}

/// The runs a job's cache holds at most, and so the texts.
const CAPACITY: usize = 256;
/// The hasher of the cache's two tables, which has no random seed. Each table holds
/// at most `CAPACITY` entries whatever its keys, so no choice of keys makes a search
/// longer than 256 comparisons, and a seed would only decide at which reply a table
/// is rebuilt: a call's instructions are then its inputs' and no run's own.
type Unseeded = core::hash::BuildHasherDefault<crate::no_std_collections::DefaultHasher>;

#[derive(Default)]
pub(crate) struct ShapeTables {
    pub(crate) pending: BTreeMap<u64, PendingShapes>,
    pub(crate) checking: VecDeque<CheckingShape>,
    pub(crate) shapes: HashMap<Rc<ShapeInput>, Rc<ShapedRun>, Unseeded>,
    pub(crate) shape_order: VecDeque<Rc<ShapeInput>>,
    /// The paragraph that stands for a text in the cache, by the text's hash, and how
    /// many cached inputs hold it. Every cached input of a hash holds this allocation
    /// and no other. A paragraph posted again is another allocation of an equal text,
    /// which `post` compares with this one a part a poll and then replaces by it, and
    /// a reply whose text is another allocation is cached only where it is short
    /// enough to compare in its call (`finish_shape`), so that the cache is searched
    /// by identity and never compares a whole text.
    pub(crate) texts: HashMap<u64, (ShapeParagraph, u32), Unseeded>,
}
/// The bytes of a paragraph one poll compares with the cached text of its hash.
const TEXT_A_POLL: usize = 1 << 16;
impl ShapeStore for ShapeTables {
    fn tables(&self) -> &ShapeTables {
        self
    }
    fn tables_mut(&mut self) -> &mut ShapeTables {
        self
    }
    fn close(self: Box<Self>, arena: &FragmentArena) {
        let Self {
            pending,
            checking,
            shapes,
            shape_order,
            texts,
        } = *self;
        if !pending.is_empty() {
            arena.retire_steps(
                pending
                    .into_values()
                    .flat_map(|tickets| tickets.into_values().map(drop)),
            );
        }
        arena.retire_values(checking);
        arena.retire_values(shapes);
        arena.retire_values(shape_order);
        arena.retire_values(texts);
    }
}

/// The core's measured-leaf jobs never post a shaping batch.
pub(crate) trait ShapePost {
    fn posting(&mut self) -> &mut Posting;
    fn finish(self: Box<Self>, job_id: u64, tables: &mut ShapeTables) -> ShapeBatch;
    fn close(self: Box<Self>, arena: &FragmentArena);
}
impl ShapePost for Posting {
    fn posting(&mut self) -> &mut Posting {
        self
    }
    fn finish(self: Box<Self>, job_id: u64, tables: &mut ShapeTables) -> ShapeBatch {
        // Only a batch that reaches the host can receive replies after cancellation.
        if !self.tickets.is_empty() {
            assert!(tables.pending.insert(job_id, self.tickets).is_none());
        }
        self.batch
    }
    fn close(self: Box<Self>, arena: &FragmentArena) {
        arena.retire_values(self.batch.requests);
        arena.retire_values(self.inputs);
        arena.retire_values(self.tickets);
    }
}

impl<T: LayoutTree> LayoutJob<T> {
    /// Attach a session-local synchronous shaper used by transactional revalidation
    /// when a Tier-2 inline frame requests glyph shaping (`LLP 1186.003` D4).
    /// Leaving this `None` preserves the Tier-1 `UnlinkedSolver("shaping")` refusal.
    pub fn set_shaper(&mut self, shaper: Option<Box<dyn Shaper>>) {
        self.state.shaper = shaper;
    }

    /// Borrow interned line records from the job's fragment arena.
    pub fn with_lines<R>(&self, id: LinesId, read: impl FnOnce(&[LineRecord]) -> R) -> R {
        self.state.arena.with_lines(id, read)
    }

    /// Resolve a `FrameStep::Shape` synchronously through the session-local shaper.
    /// Returns `false` when no shaper is linked so callers emit `UnlinkedSolver("shaping")`.
    pub(crate) fn shape_sync(&mut self, w: &mut Work, inputs: Vec<(NodeKey, ShapeInput)>) -> bool {
        let Some(shaper) = self.state.shaper.as_mut() else {
            return false;
        };
        let frame = w.stack.last_mut().unwrap();
        self.state
            .arena
            .retire_values(core::mem::take(&mut frame.shaping));
        frame.shaping.reserve(inputs.len());
        let serial = self.state.serial;
        for (_, input) in inputs {
            let req = input.request();
            let result = if !req.is_valid() {
                Err(ShapeFailure::InvalidReply)
            } else {
                let run = shaper.shape(&req);
                req.accepts(&run)
                    .then(|| Rc::new(run))
                    .ok_or(ShapeFailure::InvalidReply)
            };
            if result.is_err() {
                frame.provisional = Some(EstimateRevision(serial));
            }
            frame.shaping.push(result);
        }
        true
    }

    pub(super) fn start_post(&mut self, w: &mut Work, inputs: Vec<(NodeKey, ShapeInput)>) {
        let frame = w.stack.last_mut().unwrap();
        self.state
            .arena
            .retire_values(core::mem::take(&mut frame.shaping));
        w.requested = inputs.len();
        w.received = 0;
        frame.shaping.reserve(inputs.len());
        w.posting = Some(Box::new(Posting {
            batch: ShapeBatch {
                requests: Vec::with_capacity(inputs.len()),
            },
            inputs: inputs.into_iter(),
            shared_text: None,
            tickets: Default::default(),
            held: None,
            distinct: None,
        }));
    }

    pub(super) fn post(&mut self, w: &mut Work) -> Option<ShapeBatch> {
        let tables = self
            .state
            .shaping
            .get_or_insert_with(|| Box::<ShapeTables>::default())
            .tables_mut();
        let posting = w.posting.as_mut().unwrap().posting();
        let frame = w.stack.last_mut().unwrap();
        let shaping = &mut frame.shaping;
        for _ in 0..32 {
            let (node, mut input, mut comparing) = match posting.held.take() {
                Some((node, input, cached, compared)) => (node, input, Some((cached, compared))),
                None => match posting.inputs.next() {
                    Some((node, input)) => (node, input, None),
                    None => break,
                },
            };
            let index = shaping.len();
            // Whether the text is known to differ from the one that stands for its hash.
            let mut differs = false;
            if comparing.is_none() {
                if !input.request().is_valid() {
                    shaping.push(Err(ShapeFailure::InvalidReply));
                    frame.provisional = Some(EstimateRevision(self.state.serial));
                    w.received += 1;
                    continue;
                }
                if let Some((source, shared)) = &posting.shared_text {
                    if input.paragraph.ptr_eq(source) {
                        input.paragraph = shared.clone();
                    }
                }
                let cached = tables.texts.get(&input.paragraph.hash()).map(|t| &t.0);
                let cached = cached.filter(|c| !c.ptr_eq(&input.paragraph));
                let distinct = posting.distinct.as_ref();
                differs = cached.is_some() && distinct.is_some_and(|d| d.ptr_eq(&input.paragraph));
                comparing = cached.filter(|_| !differs).map(|c| (c.clone(), 0));
            }
            if let Some((cached, compared)) = comparing {
                let (text, held) = (input.paragraph.as_bytes(), cached.as_bytes());
                let end = (compared + TEXT_A_POLL).min(text.len());
                let equal = text.len() == held.len() && text[compared..end] == held[compared..end];
                if equal && end < text.len() {
                    posting.held = Some((node, input, cached, end));
                    return None;
                }
                // A reply between two polls may have put another allocation in the
                // place of the text compared. The cache holds its runs under the one
                // that stands now: the paragraph's own, which is searched for as it
                // is, or a third, which the paragraph is compared with from its first
                // byte.
                match tables.texts.get(&input.paragraph.hash()).map(|t| &t.0) {
                    Some(stands) if stands.ptr_eq(&input.paragraph) => {}
                    Some(stands) if !stands.ptr_eq(&cached) => {
                        posting.held = Some((node, input, stands.clone(), 0));
                        return None;
                    }
                    _ if equal => {
                        let own = core::mem::replace(&mut input.paragraph, cached.clone());
                        posting.shared_text = Some((own, cached));
                    }
                    _ => {
                        posting.distinct = Some(input.paragraph.clone());
                        differs = true;
                    }
                }
            }
            // A text that differs from the one standing for its hash has no run cached
            // (`finish_shape`), and is not searched for: the search would compare the
            // two texts as far as they agree.
            let hit = (!differs).then(|| tables.shapes.get_key_value(&input));
            if let Some((cached, hit)) = hit.flatten() {
                if !input.paragraph.ptr_eq(&cached.paragraph) {
                    posting.shared_text = Some((input.paragraph, cached.paragraph.clone()));
                }
                shaping.push(Ok(hit.clone()));
                w.received += 1;
                continue;
            }
            shaping.push(Err(ShapeFailure::Unavailable));
            let run_index = w.next_run;
            w.next_run = w.next_run.checked_add(1).expect("job run index exhausted");
            let ticket = ShapeTicket {
                session: self.state.session,
                generation: self.state.generation,
                job_id: self.state.serial,
                node,
                epoch: self.tree.epoch(node),
                run_index,
            };
            assert!(
                posting
                    .tickets
                    .insert(ticket, (index, input.clone()))
                    .is_none(),
                "duplicate run ticket"
            );
            posting.batch.requests.push((ticket, input));
        }
        posting
            .inputs
            .as_slice()
            .is_empty()
            .then(|| w.posting.take().unwrap().finish(self.state.serial, tables))
    }
    /// Public for tests and the corpus: no product lays out outside a turn.
    pub fn deliver_shaping(
        &mut self,
        ticket: ShapeTicket,
        result: Result<ShapedRun, ShapeFailure>,
    ) -> Result<(), Stale> {
        let tables = self.state.shaping.as_mut().ok_or(Stale)?.tables_mut();
        let tickets = tables.pending.get_mut(&ticket.job_id).ok_or(Stale)?;
        let (index, input) = tickets.remove(&ticket).ok_or(Stale)?;
        if tickets.is_empty() {
            tables.pending.remove(&ticket.job_id);
        }
        let live = self.shape_is_current(ticket);
        if live {
            self.state.current.as_mut().unwrap().received += 1;
        }
        match result {
            Ok(run) if run.glyphs.len() > GLYPHS_PER_CHECK => {
                self.state
                    .shaping
                    .as_mut()
                    .unwrap()
                    .tables_mut()
                    .checking
                    .push_back(CheckingShape {
                        ticket,
                        index,
                        input,
                        run,
                        checked: 0,
                    });
            }
            reply => {
                let result = reply.and_then(|run| {
                    input
                        .request()
                        .accepts(&run)
                        .then_some(run)
                        .ok_or(ShapeFailure::InvalidReply)
                });
                self.finish_shape(ticket, index, input, result);
            }
        }
        live.then_some(()).ok_or(Stale)
    }

    /// Whether the layout in flight is the one `ticket` was issued to. The work a
    /// dropped revalidation left is no ticket's: a reply that arrives before its turn
    /// is rolled back is cached at the most.
    fn shape_is_current(&self, ticket: ShapeTicket) -> bool {
        self.state.current.is_some()
            && !self.state.txn.validating
            && ticket.job_id == self.state.serial
            && self.tree.contains(ticket.node)
            && self.tree.epoch(ticket.node) == ticket.epoch
    }

    pub(super) fn check_shape(&mut self) {
        let tables = self.state.shaping.as_mut().unwrap().tables_mut();
        let check = tables.checking.front_mut().unwrap();
        let request = check.input.request();
        let end = (check.checked + GLYPHS_PER_CHECK).min(check.run.glyphs.len());
        let mut previous = check
            .checked
            .checked_sub(1)
            .map(|i| check.run.glyphs[i].cluster);
        let valid = (check.checked != 0 || request.accepts_font(&check.run))
            && check.run.glyphs[check.checked..end].iter().all(|glyph| {
                let accepted = request.accepts_glyph(glyph, previous);
                previous = Some(glyph.cluster);
                accepted
            });
        check.checked = end;
        if valid && end < check.run.glyphs.len() {
            return;
        }
        let check = tables.checking.pop_front().unwrap();
        self.finish_shape(
            check.ticket,
            check.index,
            check.input,
            valid.then_some(check.run).ok_or(ShapeFailure::InvalidReply),
        );
    }

    fn finish_shape(
        &mut self,
        ticket: ShapeTicket,
        index: usize,
        input: ShapeInput,
        result: Result<ShapedRun, ShapeFailure>,
    ) {
        let tables = self.state.shaping.as_mut().unwrap().tables_mut();
        let mut input = input;
        let result = result.map(|run| {
            let run = Rc::new(run);
            // A text is cached under the allocation that stands for its hash. A reply
            // that brings another is cached under the standing one where the two are
            // equal and no longer than one poll compares, and otherwise not at all: a
            // cached input of another allocation would be found by comparing the two
            // texts whole.
            let stands = match tables.texts.get(&input.paragraph.hash()) {
                Some((text, _)) if !text.ptr_eq(&input.paragraph) => {
                    let equal = input.paragraph.len() <= TEXT_A_POLL
                        && input.paragraph.as_str() == text.as_str();
                    if equal {
                        input.paragraph = text.clone();
                    }
                    equal
                }
                _ => true,
            };
            if stands && !tables.shapes.contains_key(&input) {
                if tables.shape_order.len() == CAPACITY {
                    let oldest = tables.shape_order.pop_front().unwrap();
                    tables.shapes.remove(&oldest);
                    let hash = oldest.paragraph.hash();
                    let text = tables.texts.get_mut(&hash);
                    if let Some(text) = text.filter(|t| t.0.ptr_eq(&oldest.paragraph)) {
                        text.1 -= 1;
                        if text.1 == 0 {
                            tables.texts.remove(&hash);
                        }
                    }
                }
                let text = tables.texts.entry(input.paragraph.hash());
                text.or_insert_with(|| (input.paragraph.clone(), 0)).1 += 1;
                let input = Rc::new(input);
                tables.shape_order.push_back(input.clone());
                tables.shapes.insert(input, run.clone());
            }
            run
        });
        if self.shape_is_current(ticket) {
            let frame = self
                .state
                .current
                .as_mut()
                .unwrap()
                .stack
                .last_mut()
                .unwrap();
            if result.is_err() {
                frame.provisional = Some(EstimateRevision(self.state.serial));
            }
            frame.shaping[index] = result;
        }
    }
    pub(super) fn await_post(&mut self, w: Box<Work>, batch: ShapeBatch) -> Poll {
        self.state.current = Some(w);
        let mut all = self.writes.len();
        if all != 0 {
            self.cancel();
            self.apply_writes(&mut all);
        }
        Poll::NeedsShaping(batch)
    }
}
