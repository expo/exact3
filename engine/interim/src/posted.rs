use super::*;
#[cfg(exact_native)]
use input_slots::FieldStamps;

pub(super) type Stamp<S> = <<S as Answering>::Clock as ClockStorage>::Arrival;
pub(super) type Shown<S> = <<S as Answering>::Clock as ClockStorage>::Shown;
pub(super) type RetainedTurn<S> = record::KeptTurn<Firing<S>, <Stamp<S> as ArrivalStamp>::Record>;
pub(super) type RecordedTurn<S> = Turn<Firing<S>, <Stamp<S> as ArrivalStamp>::Record>;

/// A borrowed record header that leaves written values unencoded.
pub struct TurnHead<'a, S: Answering> {
    pub index: u64,
    pub cause: &'a Cause<Firing<S>>,
    pub verdict: Verdict,
}

#[cfg(exact_native)]
pub(super) type LegacyPrivacy<S> =
    fn(&mut Interim<S>, Option<&mut PostedTransfer<Stamp<S>, Shown<S>>>);

/// The field events contain no floating-point values. Match by value across a
/// deque edit so an insertion or removal cannot recapture a retained edit.
#[cfg(exact_native)]
#[derive(PartialEq)]
struct LegacyEdit<'a>(&'a Event);

#[cfg(exact_native)]
impl Eq for LegacyEdit<'_> {}

#[cfg(exact_native)]
impl std::hash::Hash for LegacyEdit<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let event = match self.0 {
            Event::Shown {
                revision,
                generation,
                input,
            } => {
                (revision, generation).hash(state);
                input.as_ref()
            }
            event => event,
        };
        std::mem::discriminant(event).hash(state);
        match event {
            Event::Text { node, text } => (node, text).hash(state),
            Event::Native {
                target,
                request,
                value,
                ..
            } => (
                target.revision,
                target.generation,
                target.node,
                request,
                value,
            )
                .hash(state),
            Event::Observed { record, value } => {
                let Observation {
                    session,
                    revision,
                    generation,
                    node,
                    node_generation,
                    interaction,
                    kind,
                    phase,
                    value_offset,
                    value_count,
                } = *record;
                (
                    session,
                    revision,
                    generation,
                    node,
                    node_generation,
                    interaction,
                    kind,
                    phase,
                    value_offset,
                    value_count,
                    value,
                )
                    .hash(state);
            }
            _ => unreachable!("only field edits have legacy keys"),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum InputTime {
    Host(Option<f64>),
    Worker(Option<Arrival>),
    Recorded(Option<Arrival>),
}

#[derive(Clone, Copy, Default)]
pub enum PostedOrder {
    #[default]
    Arrival,
    // Promotion changes the admitted arrival while preserving which timers precede the post.
    Worker(f64),
    Untimed,
}

#[doc(hidden)]
pub trait ArrivalStamp: Copy {
    type Record: Default + Clone;
    type Order: Copy + Default + From<PostedOrder> + Into<PostedOrder>;
    fn from_sample(sample: Arrival) -> Self;
    fn record(self) -> Self::Record;
    fn export(record: Self::Record) -> Option<Arrival>;
}

impl ArrivalStamp for () {
    type Record = ();
    type Order = ();
    fn from_sample(_: Arrival) -> Self {}
    fn record(self) -> Self::Record {}
    fn export(_: Self::Record) -> Option<Arrival> {
        None
    }
}

impl ArrivalStamp for Arrival {
    type Record = Option<Self>;
    type Order = PostedOrder;
    fn from_sample(sample: Arrival) -> Self {
        sample
    }
    fn record(self) -> Self::Record {
        Some(self)
    }
    fn export(record: Self::Record) -> Option<Arrival> {
        record
    }
}

impl From<PostedOrder> for () {
    fn from(_: PostedOrder) -> Self {}
}

impl From<()> for PostedOrder {
    fn from(_: ()) -> Self {
        Self::Arrival
    }
}

#[doc(hidden)]
pub trait ShownStamp: Copy {
    fn from_shown(shown: Option<ShownIdentity>) -> Self;
    fn identity(self) -> Option<ShownIdentity>;
}

impl ShownStamp for () {
    fn from_shown(shown: Option<ShownIdentity>) -> Self {
        debug_assert!(shown.is_none());
    }
    fn identity(self) -> Option<ShownIdentity> {
        None
    }
}

impl ShownStamp for Option<ShownIdentity> {
    fn from_shown(shown: Option<ShownIdentity>) -> Self {
        shown
    }
    fn identity(self) -> Option<ShownIdentity> {
        self
    }
}

#[cfg(exact_native)]
#[derive(Clone, Copy)]
pub(super) struct InputScope(u64);

#[cfg(exact_native)]
impl InputScope {
    const PRIVATE: u64 = 1;

    pub(super) fn new(publisher: Publisher, secure: bool) -> Self {
        // Zero denotes the ordinary publisher. Image generations start above
        // the tag bits so they cannot collide with Canvas or the private bit.
        let owner = match publisher {
            Publisher::Ordinary => 0,
            Publisher::Image(generation) => (u64::from(generation) + 1) << 2,
            #[cfg(exact_canvas_draw)]
            Publisher::Canvas => 2,
        };
        Self(owner | u64::from(secure))
    }

    pub(super) fn issued_by(self, publisher: Publisher) -> bool {
        self.0 & !Self::PRIVATE == Self::new(publisher, false).0
    }

    pub(super) fn secure(self) -> bool {
        self.0 & Self::PRIVATE != 0
    }

    pub(super) fn mark_private(&mut self) {
        self.0 |= Self::PRIVATE;
    }

    #[cfg(test)]
    pub(super) fn forget_privacy(&mut self) {
        self.0 &= !Self::PRIVATE;
    }
}

#[derive(Clone, Copy)]
pub(super) struct InputStamp<A: ArrivalStamp, I> {
    pub(super) arrival: A,
    pub(super) order: A::Order,
    pub(super) shown: I,
    #[cfg(exact_native)]
    pub(super) scope: InputScope,
}

impl<A: ArrivalStamp, I: ShownStamp> Default for InputStamp<A, I> {
    fn default() -> Self {
        Self::new(
            A::from_sample(Arrival::try_from(0.).expect("zero is a valid reading")),
            I::from_shown(None),
            false,
        )
    }
}

impl<A: ArrivalStamp, I> InputStamp<A, I> {
    pub(super) fn new(arrival: A, shown: I, _secure: bool) -> Self {
        Self {
            arrival,
            order: Default::default(),
            shown,
            #[cfg(exact_native)]
            scope: InputScope::new(Publisher::Ordinary, _secure),
        }
    }
}

#[cfg(exact_native)]
const _: () = assert!(
    std::mem::size_of::<InputStamp<(), Option<ShownIdentity>>>()
        == std::mem::size_of::<(Option<ShownIdentity>, bool)>()
);

pub(super) struct QueueStamps<A: ArrivalStamp, I> {
    pub(super) entries: VecDeque<InputStamp<A, I>>,
    #[cfg(exact_native)]
    pub(super) secure: usize,
}

impl<A: ArrivalStamp, I> Default for QueueStamps<A, I> {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            #[cfg(exact_native)]
            secure: 0,
        }
    }
}

impl<A: ArrivalStamp, I> QueueStamps<A, I> {
    fn append(&mut self, later: &mut Self) {
        self.entries.append(&mut later.entries);
        #[cfg(exact_native)]
        {
            self.secure += std::mem::take(&mut later.secure);
        }
    }
}

/// A FIFO carried outside its engine. Return it to the same construction.
///
/// ```compile_fail,E0432
/// use exact_engine_api::{Arrival, Event, PostedInput};
/// let _ = PostedInput::from_ingress(Event::Back, Arrival::try_from(3.).unwrap(), (), false);
/// ```
///
/// ```compile_fail,E0599
/// use exact_engine_interim::Interim;
/// fn rewrite(engine: &mut Interim) {
///     engine.take_posted().unwrap().records_mut().clear();
/// }
/// ```
pub struct PostedTransfer<A: ArrivalStamp, I> {
    pub(super) events: VecDeque<Event>,
    pub(super) stamps: QueueStamps<A, I>,
    origin: Construction,
    raw_generations: Vec<(Node, u32)>,
    shown: usize,
}

/// A compatibility borrow of the ordinary input deque.
pub struct Posted<'a, S: Answering>(&'a mut Interim<S>);

impl<S: Answering> std::ops::Deref for Posted<'_, S> {
    type Target = VecDeque<Event>;

    fn deref(&self) -> &Self::Target {
        &self.0.at.queue
    }
}

impl<S: Answering> std::ops::DerefMut for Posted<'_, S> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0.at.queue
    }
}

impl<S: Answering> Posted<'_, S> {
    pub fn push_back(&mut self, event: Event) {
        let engine = &mut *self.0;
        if S::Clock::SELECTED {
            engine.sync_posted_stamps();
            let stamp = engine
                .admit_arrival(None, true)
                .expect("a valid session clock");
            engine.push_posted(event, stamp, Default::default(), None, false);
        } else {
            engine.at.queue.push_back(event);
        }
    }
}

impl<S: Answering> Extend<Event> for Posted<'_, S> {
    fn extend<T: IntoIterator<Item = Event>>(&mut self, events: T) {
        for event in events {
            self.push_back(event);
        }
    }
}

impl<A: ArrivalStamp, I> PostedTransfer<A, I> {
    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Check for a field edit without exposing the event or its payload.
    /// Raw edits use the live wire generation at take. Shown edits name their own generation.
    pub fn posted_field_edit(&self, target: exact_scene::Target) -> bool {
        field_edit_queue::matches_edit(self.events.iter(), self.origin.session, target, || {
            self.raw_generations
                .iter()
                .find(|(node, _)| *node == target.node)
                .is_none_or(|(_, generation)| *generation == target.generation)
        })
    }
}

impl<S: Answering> Interim<S> {
    pub(super) const STATIC_POSTED_STAMPS: bool = S::Clock::SELECTED || S::CAPTURES_SHOWN;

    pub fn posted_len(&self) -> usize {
        self.at.queue.len()
    }

    pub fn posted_is_empty(&self) -> bool {
        self.at.queue.is_empty()
    }

    /// Take the queue without dispatching or reading the clock.
    /// Run captured deadline inputs before moving the ordinary host queue.
    pub fn take_posted(&mut self) -> Result<PostedTransfer<Stamp<S>, Shown<S>>, Verdict> {
        if self.has_posted_wake() {
            return Err(Verdict::OutOfOrder);
        }
        self.sync_posted_stamps();
        let raw_generations = self
            .at
            .queue
            .iter()
            .filter_map(|event| {
                if let Event::Text { node, .. } = event {
                    self.raw_field_generation(*node)
                        .map(|generation| (*node, generation))
                } else {
                    None
                }
            })
            .collect();
        let session = self.scene.session();
        let book = self.replies.get_or_insert_with(Default::default);
        let origin = book.epoch.construction(session);
        let shown = book
            .clock
            .shown_mut()
            .and_then(|queue| queue.queued.as_mut())
            .map_or(0, std::mem::take);
        #[cfg(exact_native)]
        if !Self::STATIC_POSTED_STAMPS && self.input_slots.field_stamps == FieldStamps::Carried {
            self.input_slots.field_stamps = FieldStamps::None;
        }
        Ok(PostedTransfer {
            events: std::mem::take(&mut self.at.queue),
            stamps: std::mem::take(&mut book.posted_stamps),
            origin,
            raw_generations,
            shown,
        })
    }

    /// Return the carrier's FIFO before newer arrivals. A refusal returns the complete queue.
    ///
    /// ```compile_fail,E0308
    /// use exact_engine_api::Event;
    /// use exact_engine_interim::Interim;
    /// use std::collections::VecDeque;
    /// fn restore(engine: &mut Interim, events: VecDeque<Event>) {
    ///     let _ = engine.restore_posted(events);
    /// }
    /// ```
    // A refused transfer is handed back whole, by value, so refusal allocates nothing.
    #[allow(clippy::result_large_err, clippy::type_complexity)]
    pub fn restore_posted(
        &mut self,
        mut transfer: PostedTransfer<Stamp<S>, Shown<S>>,
    ) -> Result<(), (Verdict, PostedTransfer<Stamp<S>, Shown<S>>)> {
        // The legacy borrow can build a larger FIFO. Moving it back to an empty
        // engine adds no inputs to it. Combining two FIFOs is still bounded.
        if !self.posted_is_empty() && self.posted_len().saturating_add(transfer.len()) > QUEUE_BOUND
        {
            return Err((Verdict::QueueFull, transfer));
        }
        if let Err(verdict) = self.construction(&transfer.origin) {
            return Err((verdict, transfer));
        }
        // All captured identities were checked at ingress. Only a wake admitted
        // after the take can require looking through the carrier's raw clocks.
        let scan = self.has_posted_wake();
        #[cfg(test)]
        let scan = scan || self.seed_second_transfer_scan;
        let raw_tags = if scan {
            self.carried_wake_tags(&transfer)
        } else {
            0
        };

        if self.uses_posted_stamps() && transfer.stamps.entries.is_empty() && !transfer.is_empty() {
            // The field policy can be installed while a clockless carrier holds
            // an ordinary queue. Only its previously unstamped prefix is missing.
            transfer
                .stamps
                .entries
                .resize(transfer.len(), Default::default());
            #[cfg(exact_native)]
            if let Some(classify) = self.input_slots.legacy_privacy {
                classify(self, Some(&mut transfer));
            }
        }
        #[cfg(exact_native)]
        if !transfer.stamps.entries.is_empty()
            && !self.uses_posted_stamps()
            && !self.at.queue.is_empty()
        {
            // An attested observation can give an otherwise ordinary queue stamps.
            self.restamp_posted(self.at.queue.len());
        }
        self.sync_posted_stamps();
        let book = self
            .replies
            .as_mut()
            .expect("the transfer came from this book");
        #[cfg(test)]
        let raw_tags = if book.queue_seed == Some(input::QueueSeed::ReuseRawTag) {
            0
        } else {
            raw_tags
        };
        if S::Clock::SELECTED && raw_tags != 0 {
            if let Some(clock) = book.clock.arm_mut() {
                clock.disambiguate_wakes(
                    raw_tags,
                    &mut self.at.queue,
                    #[cfg(test)]
                    &mut book.queue_visits,
                );
            }
        }
        if transfer.shown != 0 {
            *book
                .clock
                .shown_mut()
                .unwrap()
                .queued
                .as_mut()
                .expect("the carrier came from this shown queue") += transfer.shown;
        }
        #[cfg(exact_native)]
        if !Self::STATIC_POSTED_STAMPS
            && self.input_slots.field_stamps == FieldStamps::None
            && !transfer.stamps.entries.is_empty()
        {
            self.input_slots.field_stamps = FieldStamps::Carried;
        }
        transfer.stamps.append(&mut book.posted_stamps);
        book.posted_stamps = transfer.stamps;
        transfer.events.append(&mut self.at.queue);
        self.at.queue = transfer.events;
        Ok(())
    }

    fn carried_wake_tags(&mut self, transfer: &PostedTransfer<Stamp<S>, Shown<S>>) -> u32 {
        let carried = transfer.events.iter();
        #[cfg(test)]
        let carried = carried.clone().chain(
            self.seed_second_transfer_scan
                .then_some(carried)
                .into_iter()
                .flatten(),
        );
        carried.fold(0, |tags, event| {
            #[cfg(test)]
            {
                self.transfer_visits += 1;
            }
            tags | input::wake_tag(event)
        })
    }

    #[inline(always)]
    pub(super) fn has_posted_wake(&self) -> bool {
        S::Clock::SELECTED
            && self
                .replies
                .as_ref()
                .and_then(|book| book.clock.arm())
                .is_some_and(ClockArm::has_wakes)
    }

    /// Borrow the event deque for compatibility. Appends keep the earlier arrival records.
    /// Before dispatch or publication, any newly introduced field edits are classified
    /// against the current presentation.
    pub fn posted(&mut self) -> Posted<'_, S> {
        assert!(
            !self.has_posted_wake(),
            "run captured deadline inputs before moving the host queue"
        );
        #[cfg(exact_native)]
        let fields = self.input_slots.capture.is_some();
        #[cfg(not(exact_native))]
        let fields = false;
        if S::CAPTURES_SHOWN || fields || self.has_private_posted() {
            let clear = self.replies.as_ref().is_none_or(|book| {
                let clear = book
                    .clock
                    .shown()
                    .and_then(|queue| queue.queued)
                    .unwrap_or(0)
                    == 0;
                #[cfg(exact_native)]
                let clear = clear && book.posted_stamps.secure == 0;
                clear
            });
            assert!(
                clear,
                "run captured shown inputs before moving the host queue"
            );
        }
        #[cfg(exact_native)]
        if self.input_slots.legacy_privacy.is_some() && self.input_slots.legacy_before.is_none() {
            let events = self.at.queue.iter();
            #[cfg(test)]
            let events = events.inspect(|_| {
                self.input_slots.legacy_edit_visits[0].update(|n| n + 1);
            });
            self.input_slots.legacy_before = Some(
                events
                    .filter(|event| shown_input::captured_field(event).is_some())
                    .cloned()
                    .collect(),
            );
        }
        Posted(self)
    }

    #[inline(always)]
    pub(super) fn stamp_borrowed_posted(&mut self) {
        #[cfg(exact_native)]
        if self.input_slots.legacy_before.is_some() {
            self.sync_posted_stamps();
        }
    }

    #[inline(always)]
    fn has_private_posted(&self) -> bool {
        #[cfg(exact_native)]
        return (Self::STATIC_POSTED_STAMPS || self.input_slots.field_stamps != FieldStamps::None)
            && self
                .replies
                .as_ref()
                .is_some_and(|book| book.posted_stamps.secure != 0);
        #[cfg(not(exact_native))]
        false
    }

    #[inline(always)]
    pub(super) fn uses_posted_stamps(&self) -> bool {
        #[cfg(exact_native)]
        let captures_secure =
            self.input_slots.field_stamps != FieldStamps::None || self.publication.is_some();
        #[cfg(not(exact_native))]
        let captures_secure = false;
        Self::STATIC_POSTED_STAMPS || captures_secure
    }

    #[inline(always)]
    fn posted_stamp_count(&self) -> usize {
        #[cfg(all(test, exact_native))]
        self.input_slots.stamp_count_reads.update(|n| n + 1);
        self.replies
            .as_ref()
            .map_or(0, |book| book.posted_stamps.entries.len())
    }

    #[inline(always)]
    pub(super) fn sync_posted_stamps(&mut self) {
        if self.uses_posted_stamps() {
            let len = self.at.queue.len();
            let same = self.posted_stamp_count() == len;
            #[cfg(test)]
            let same = same && !self.seed_legacy_rescan;
            if !same {
                self.restamp_posted(len);
            }
            #[cfg(exact_native)]
            if self.input_slots.legacy_before.is_some() || !same {
                if let Some(classify) = self.input_slots.legacy_privacy {
                    classify(self, None);
                }
            }
        }
    }

    #[cfg(exact_native)]
    pub(super) fn classify_legacy_posted(
        &mut self,
        transfer: Option<&mut PostedTransfer<Stamp<S>, Shown<S>>>,
    ) {
        let original = if transfer.is_none() {
            self.input_slots.legacy_before.take()
        } else {
            None
        };
        #[cfg(test)]
        if self.native_seed() == crate::native_tests::Seed::ForgetLegacyPrivacy {
            return;
        }
        if let Some(transfer) = transfer {
            self.classify_legacy_events(&transfer.events, &mut transfer.stamps, &[]);
            return;
        }
        let queue = std::mem::take(&mut self.at.queue);
        if let Some(book) = &mut self.replies {
            let mut stamps = std::mem::take(&mut book.posted_stamps);
            self.classify_legacy_events(&queue, &mut stamps, original.as_deref().unwrap_or(&[]));
            self.replies
                .as_mut()
                .expect("restamped queue")
                .posted_stamps = stamps;
        }
        self.at.queue = queue;
    }

    #[cfg(exact_native)]
    fn classify_legacy_events(
        &mut self,
        events: &VecDeque<Event>,
        stamps: &mut QueueStamps<Stamp<S>, Shown<S>>,
        original: &[Event],
    ) {
        assert_eq!(
            events.len(),
            stamps.entries.len(),
            "a stamp for each legacy event"
        );
        #[cfg(test)]
        let examined = std::cell::Cell::new(0);
        let edits = || {
            let events = events.iter().enumerate();
            #[cfg(test)]
            let events = events.inspect(|_| examined.update(|n| n + 1));
            events.filter(|(_, event)| shown_input::captured_field(event).is_some())
        };
        if edits().map(|(_, event)| event).eq(original) {
            #[cfg(test)]
            self.input_slots.legacy_edit_visits[1].update(|n| n + examined.get());
            return;
        }
        let mut retained = std::collections::HashMap::with_capacity(original.len());
        for event in original {
            *retained.entry(LegacyEdit(event)).or_insert(0usize) += 1;
        }
        for (index, event) in edits() {
            if let Some(count) = retained.get_mut(&LegacyEdit(event)) {
                if *count > 0 {
                    *count -= 1;
                    continue;
                }
            }
            let stamp = &mut stamps.entries[index];
            if !stamp.scope.secure() && self.posting_is_private(event) {
                stamp.scope.mark_private();
                stamps.secure += 1;
            }
        }
        #[cfg(test)]
        self.input_slots.legacy_edit_visits[1].update(|n| n + examined.get() + original.len());
    }

    #[cold]
    pub(super) fn restamp_posted(&mut self, len: usize) {
        let arrival = self
            .admit_arrival(None, false)
            .expect("an existing clock reading is valid");
        let stamps = &mut self
            .replies
            .get_or_insert_with(Default::default)
            .posted_stamps;
        #[cfg(exact_native)]
        assert_eq!(
            stamps.secure, 0,
            "the legacy queue cannot borrow secure edits"
        );
        stamps.entries.clear();
        stamps.entries.resize(
            len,
            InputStamp::new(arrival, Shown::<S>::from_shown(None), false),
        );
        #[cfg(test)]
        {
            self.legacy_visits += len;
        }
    }

    /// Replay a journaled event through ordinary dispatch and restore its recorded arrival.
    #[doc(hidden)]
    pub fn replay_event(&mut self, event: Event, arrival: Option<Arrival>) -> Verdict {
        self.replay_journal_event(event, arrival, false)
    }

    /// Replay a turn, translating the construction of an observation the journal admitted.
    #[doc(hidden)]
    pub fn replay_journal_event(
        &mut self,
        event: Event,
        arrival: Option<Arrival>,
        admitted_observation: bool,
    ) -> Verdict {
        if !self.posted_is_empty() {
            return Verdict::OutOfOrder;
        }
        #[cfg(exact_native)]
        let (event, original_generation) = {
            let mut event = event;
            let generation = match &mut event {
                Event::Observed { record, .. }
                    if admitted_observation && self.publication_owner() == Publisher::Ordinary =>
                {
                    Some(std::mem::replace(
                        &mut record.generation,
                        self.scene.snapshot().header.generation,
                    ))
                }
                _ => None,
            };
            (event, generation)
        };
        #[cfg(not(exact_native))]
        let _ = admitted_observation;
        let posted = self.post_input(event, InputTime::Recorded(arrival));
        if posted != Verdict::Queued {
            return posted;
        }
        let from = self.next_turn_index();
        let previous = self.recorded_arrival();
        let publisher = self.publication_owner();
        let verdict = self
            .run_posted_input::<false>(Self::input_event, publisher)
            .unwrap_or(Verdict::OutOfOrder);
        #[cfg(exact_native)]
        if let Some(generation) = original_generation {
            for turn in self.turns_from_mut(from) {
                if let Cause::Event(Event::Observed { record, .. }) = &mut turn.cause {
                    record.generation = generation;
                }
            }
        }
        if S::Clock::SELECTED && arrival.is_none() {
            if let Some(clock) = self.replies.as_mut().and_then(|book| book.clock.arm_mut()) {
                clock.arrival = previous;
            }
            for turn in self.turns_from_mut(from) {
                turn.arrival = Default::default();
            }
        }
        verdict
    }

    pub(super) fn replay_arrival_from(&mut self, from: u64, arrival: Arrival) {
        self.record_arrival_from(from, Stamp::<S>::from_sample(arrival));
    }

    /// Post a new event with the host's reading on the selected session clock.
    pub fn post_at(&mut self, event: Event, at_ms: f64) -> Verdict {
        self.post_input(event, InputTime::Host(Some(at_ms)))
    }

    /// Post a field observation with the host's capture-time privacy policy.
    #[cfg(exact_native)]
    pub fn post_observation(&mut self, input: ShownInput) -> Verdict {
        let (event, secure) = input.into_parts();
        if !matches!(
            &event,
            Event::Observed { record, .. } if shown_input::field_observation(record)
        ) {
            return Verdict::AppRefused;
        }
        let verdict = self.enqueue_input(event, None, InputTime::Host(None), secure);
        if secure && verdict == Verdict::Queued {
            self.install_record_mask();
        }
        verdict
    }

    /// Post a shown input with the host's reading on the selected session clock.
    pub fn post_shown_at(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<ShownInput>,
        at_ms: f64,
    ) -> Verdict
    where
        S: CapturesShown,
    {
        self.queue_shown(identity, revision, generation, input.into(), Some(at_ms))
    }

    pub(super) fn admit_worker_arrival(
        &mut self,
        stamp: Option<Arrival>,
    ) -> Result<(Stamp<S>, PostedOrder), Verdict> {
        let floor = self.admit_arrival(None, false)?;
        let Some(stamp) = stamp else {
            return Ok((floor, PostedOrder::Untimed));
        };
        if stamp.ms() > exact_runner::MAX_CLOCK_MS {
            return Err(Verdict::AppRefused);
        }
        let floor_ms = Stamp::<S>::export(floor.record())
            .expect("selected worker arrivals")
            .ms();
        Ok(if stamp.ms() < floor_ms {
            (floor, PostedOrder::Worker(stamp.ms()))
        } else {
            (Stamp::<S>::from_sample(stamp), PostedOrder::Arrival)
        })
    }

    #[inline(always)]
    pub(super) fn admit_arrival(
        &mut self,
        supplied: Option<f64>,
        observe: bool,
    ) -> Result<Stamp<S>, Verdict> {
        if !S::Clock::SELECTED && supplied.is_some() {
            return Err(Verdict::AppRefused);
        }
        let recent = if S::Clock::SELECTED {
            let now = self.runner.as_ref().map_or(0., Runner::now_ms);
            let pending = if self.posted_is_empty() {
                0.
            } else {
                self.replies
                    .as_ref()
                    .and_then(|book| book.posted_stamps.entries.back())
                    .and_then(|stamp| Stamp::<S>::export(stamp.arrival.record()))
                    .map_or(0., Arrival::ms)
            };
            now.max(pending)
                .max(self.recorded_arrival().map_or(0., Arrival::ms))
        } else {
            0.
        };
        let ms = supplied.unwrap_or_else(|| {
            if S::Clock::SELECTED && observe {
                if let Some(at) = self.runner.as_mut().and_then(Runner::read_live_clock) {
                    return recent.max(at);
                }
            }
            recent
        });
        let arrival = Arrival::try_from(ms).map_err(|_| Verdict::AppRefused)?;
        if ms < recent || ms > exact_runner::MAX_CLOCK_MS {
            return Err(Verdict::AppRefused);
        }
        Ok(Stamp::<S>::from_sample(arrival))
    }

    #[inline(always)]
    fn recorded_arrival(&self) -> Option<Arrival> {
        self.replies
            .as_ref()
            .and_then(|book| book.clock.arm())
            .and_then(|clock| clock.arrival)
    }

    #[inline(always)]
    fn remember_arrival(&mut self, arrival: Stamp<S>) {
        if S::Clock::SELECTED {
            let book = self.replies.get_or_insert_with(Default::default);
            let clock = book.clock.arm_mut().expect("selected arrival clock");
            let arrival = Stamp::<S>::export(arrival.record()).expect("selected arrival clock");
            if clock
                .arrival
                .is_none_or(|previous| previous.ms() <= arrival.ms())
            {
                clock.arrival = Some(arrival);
            }
        }
    }

    #[inline(always)]
    pub(super) fn with_posted_arrival(
        &mut self,
        arrival: Stamp<S>,
        run: impl FnOnce(&mut Self) -> Verdict,
    ) -> Verdict {
        self.with_input_observation(Stamp::<S>::export(arrival.record()), run)
    }

    #[inline(always)]
    pub(super) fn with_input_observation<T>(
        &mut self,
        recorded: Option<Arrival>,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        if !S::Clock::SELECTED {
            return run(self);
        }
        let observation = self.runner.as_mut().and_then(|runner| {
            runner.begin_live_input(
                recorded.and_then(Arrival::observed_ms),
                recorded.map(Arrival::ms),
            )
        });
        let from = self.next_turn_index();
        let result = run(self);
        let arrival = if let Some((observed_ms, finish)) = observation {
            let recorded_turn = from < self.next_turn_index();
            finish(
                self.runner.as_mut().expect("sampled input has a runner"),
                recorded_turn,
            );
            Some(
                recorded
                    .unwrap_or_else(|| Arrival::try_from(observed_ms).expect("valid live ingress"))
                    .with_observation(observed_ms)
                    .expect("valid live observation"),
            )
        } else {
            recorded
        };
        if let Some(arrival) = arrival {
            self.record_arrival_from(from, Stamp::<S>::from_sample(arrival));
        }
        result
    }

    #[inline(always)]
    pub(super) fn record_arrival_from(&mut self, from: u64, arrival: Stamp<S>) {
        if S::Clock::SELECTED && from < self.next_turn_index() {
            self.remember_arrival(arrival);
            for turn in self.turns_from_mut(from) {
                turn.arrival = arrival.record();
                if let Cause::ClockFired(firing) = &mut turn.cause {
                    firing.firing_mut().arrival = Stamp::<S>::export(turn.arrival.clone());
                }
            }
        }
    }
}
