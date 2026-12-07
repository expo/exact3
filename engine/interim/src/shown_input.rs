use super::*;
#[cfg(exact_native)]
use input_slots::FieldStamps;
#[cfg(exact_native)]
use {exact_scene::Target, input_slots::PrivacyCheck};

// Capturing the construction retires the legacy shown receiver.
#[doc(hidden)]
#[derive(Default)]
pub struct ShownQueue {
    pub(super) queued: Option<usize>,
    #[cfg(all(test, exact_native))]
    seed: crate::native_tests::Seed,
}

#[cfg(exact_native)]
const _: () = assert!(QUEUE_BOUND <= u16::BITS as usize);

impl<S: Answering> Interim<S> {
    /// Capture the construction when publishing the target, before queuing input for it.
    #[inline(never)]
    pub(super) fn capture_shown(&mut self) -> ShownIdentity {
        const { assert!(S::CAPTURES_SHOWN) };
        let session = self.scene.session();
        let book = self.replies.get_or_insert_with(Default::default);
        book.clock
            .shown_mut()
            .expect("selected shown receiver")
            .queued
            .get_or_insert(0);
        ShownIdentity {
            construction: book.epoch.construction(session),
        }
    }

    #[inline(always)]
    pub(super) fn refuses_raw_shown(&self, event: &Event) -> bool {
        #[cfg(all(test, exact_native))]
        if matches!(event, Event::Native { .. })
            && self.native_seed() == crate::native_tests::Seed::Raw
        {
            return false;
        }
        #[cfg(exact_native)]
        if matches!(event, Event::Native { kind, .. } if input_slots::reader(*kind)) {
            return true;
        }
        requires_capture(event)
            && self
                .replies
                .as_ref()
                .and_then(|book| book.clock.shown())
                .is_some_and(|q| q.queued.is_some())
    }

    #[inline(always)]
    pub(super) fn enqueue_input(
        &mut self,
        event: Event,
        shown: Option<ShownIdentity>,
        time: InputTime,
        secure_at_capture: bool,
    ) -> Verdict {
        #[cfg(exact_native)]
        if let Event::Native { kind, value, .. } = match &event {
            Event::Shown { input, .. } => input.as_ref(),
            event => event,
        } {
            match kind {
                exact_scene::NativeEvent::Key => {
                    let too_long = self.key_payload_bound().is_some_and(|bound| {
                        bound(exact_scene::NativeEvent::Key, value.len()).is_err()
                    });
                    #[cfg(test)]
                    let too_long =
                        too_long && self.native_seed() != crate::native_tests::Seed::KeyLength;
                    if too_long {
                        return Verdict::AppRefused;
                    }
                }
                exact_scene::NativeEvent::SwipeRight
                | exact_scene::NativeEvent::SwipeLeft
                | exact_scene::NativeEvent::DoubleTap
                | exact_scene::NativeEvent::LongPress => {
                    if !value.is_empty() {
                        return Verdict::AppRefused;
                    }
                }
                exact_scene::NativeEvent::DetentRelease
                | exact_scene::NativeEvent::HeightRelease
                | exact_scene::NativeEvent::TransformRelease
                | exact_scene::NativeEvent::PanRelease => {
                    if value.len() > 256 {
                        return Verdict::AppRefused;
                    }
                }
                exact_scene::NativeEvent::ReorderDrop => {
                    if exact_scene::parse_reorder_drop_payload(value).is_none() {
                        return Verdict::AppRefused;
                    }
                }
                _ => {}
            }
        }
        if self.posted_len() >= QUEUE_BOUND {
            return Verdict::QueueFull;
        }
        let mut order = posted::PostedOrder::Arrival;
        let sample = match time {
            InputTime::Host(at_ms) => {
                self.admit_arrival(at_ms, !matches!(event, Event::Clock { .. }))
            }
            InputTime::Worker(stamp) => {
                self.admit_worker_arrival(stamp).map(|(arrival, worker)| {
                    order = worker;
                    arrival
                })
            }
            InputTime::Recorded(None) => self.admit_arrival(None, false),
            InputTime::Recorded(Some(at))
                if S::Clock::SELECTED
                    && at.ms() <= exact_runner::MAX_CLOCK_MS
                    && at
                        .observed_ms()
                        .is_none_or(|ms| ms <= exact_runner::MAX_CLOCK_MS) =>
            {
                Ok(Stamp::<S>::from_sample(at))
            }
            InputTime::Recorded(Some(_)) => Err(Verdict::AppRefused),
        };
        let arrival = match sample {
            Ok(arrival) => arrival,
            Err(verdict) => return verdict,
        };
        self.push_posted(event, arrival, order, shown, secure_at_capture);
        Verdict::Queued
    }

    #[inline(always)]
    pub(super) fn push_posted(
        &mut self,
        event: Event,
        arrival: Stamp<S>,
        order: posted::PostedOrder,
        shown: Option<ShownIdentity>,
        _secure_at_capture: bool,
    ) {
        #[cfg(not(exact_native))]
        let secure = false;
        #[cfg(exact_native)]
        let secure = _secure_at_capture || self.posting_is_private(&event);
        let stamped = self.uses_posted_stamps();
        if stamped || secure {
            if stamped {
                self.sync_posted_stamps();
            } else if !self.at.queue.is_empty() {
                self.restamp_posted(self.at.queue.len());
            }
            #[cfg(exact_native)]
            let scope = posted::InputScope::new(self.publication_owner(), secure);
            let book = self.replies.get_or_insert_with(Default::default);
            let stamps = &mut book.posted_stamps;
            let mut stamp = posted::InputStamp::new(arrival, Shown::<S>::from_shown(shown), secure);
            stamp.order = order.into();
            #[cfg(exact_native)]
            let stamp = {
                if !Self::STATIC_POSTED_STAMPS
                    && secure
                    && self.input_slots.field_stamps == FieldStamps::None
                {
                    self.input_slots.field_stamps = FieldStamps::Carried;
                }
                stamps.secure += usize::from(secure);
                posted::InputStamp { scope, ..stamp }
            };
            stamps.entries.push_back(stamp);
            if S::CAPTURES_SHOWN && shown.is_some() {
                *book
                    .clock
                    .shown_mut()
                    .unwrap()
                    .queued
                    .as_mut()
                    .expect("captured shown input") += 1;
            }
        }
        self.at.queue.push_back(event);
    }

    pub(super) fn queue_shown(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: ShownInput,
        at_ms: Option<f64>,
    ) -> Verdict {
        if let Err(verdict) = self.check_shown(identity) {
            return verdict;
        }
        let (input, secure_at_capture) = input.into_parts();
        let event = match input {
            #[cfg(exact_native)]
            Event::Observed { record, .. } => {
                let verdict = if let Some(fields) = self.input_slots.fields.as_ref() {
                    fields.admit_shown(record, revision, generation)
                } else {
                    field_free_observation(record, revision, generation)
                };
                if verdict != Verdict::Accepted {
                    return verdict;
                }
                // Observation admission checks the displayed record at dispatch.
                input
            }
            #[cfg(exact_native)]
            Event::Submit { .. } if self.input_slots.submit.is_none() => {
                return Verdict::AppRefused;
            }
            input => Event::Shown {
                revision,
                generation,
                input: Box::new(input),
            },
        };
        let verdict = self.enqueue_input(
            event,
            Some(identity),
            InputTime::Host(at_ms),
            secure_at_capture,
        );
        #[cfg(exact_native)]
        if secure_at_capture && verdict == Verdict::Queued {
            self.install_record_mask();
        }
        verdict
    }

    #[inline(always)]
    pub(super) fn posted_turn(
        &mut self,
        cause: Cause<Firing<S>>,
        act: impl FnOnce(&mut Self) -> Verdict,
    ) -> Verdict {
        let (target, handler) = self.begin_posted_turn(&cause);
        let verdict = act(self);
        self.finish_turn(cause, verdict, target, handler, false)
    }

    // The ordinary and image queues share the record preparation.
    #[inline(never)]
    fn begin_posted_turn(&mut self, cause: &Cause<Firing<S>>) -> (Option<String>, Option<String>) {
        self.refresh_slots(true);
        let (target, handler) = self.aimed(cause);
        self.at.refusal = None;
        (target, handler)
    }

    #[inline(always)]
    pub(super) fn pop_posted<const DISPATCH: bool>(
        &mut self,
        observation: Option<f64>,
        #[cfg(exact_native)] shown_secure: &mut bool,
        #[cfg(exact_native)] publisher: Option<Publisher>,
    ) -> Option<Result<(Event, Stamp<S>), Verdict>> {
        self.sync_posted_stamps();
        let event = self.at.queue.pop_front()?;
        #[cfg(test)]
        {
            self.legacy_visits += 1;
        }
        let stamp: posted::InputStamp<Stamp<S>, Shown<S>> = if self.uses_posted_stamps() {
            let book = self.replies.as_mut().expect("an admitted stamp");
            let stamps = &mut book.posted_stamps;
            let stamp = stamps
                .entries
                .pop_front()
                .expect("a stamp for the queued event");
            #[cfg(exact_native)]
            {
                stamps.secure -= usize::from(stamp.scope.secure());
                if !Self::STATIC_POSTED_STAMPS
                    && self.input_slots.field_stamps == FieldStamps::Carried
                    && stamps.entries.is_empty()
                {
                    self.input_slots.field_stamps = FieldStamps::None;
                }
            }
            if stamp.shown.identity().is_some() {
                *book
                    .clock
                    .shown_mut()
                    .unwrap()
                    .queued
                    .as_mut()
                    .expect("captured shown input") -= 1;
            }
            stamp
        } else {
            Default::default()
        };
        #[cfg(exact_native)]
        {
            *shown_secure = stamp.scope.secure();
            if let Some(owner) = publisher {
                if !stamp.scope.issued_by(owner)
                    && scoped_input(&event)
                    && !self.dialog_publisher_seeded("queued owner")
                {
                    return Some(Err(self.superseded_input(&event)));
                }
            }
        }
        let (arrival, shown) = (stamp.arrival, stamp.shown);
        let arrival = if let Some(ms) = observation {
            let ingress =
                Stamp::<S>::export(arrival.record()).expect("sampled input has an arrival");
            Stamp::<S>::from_sample(
                ingress
                    .with_observation(ms)
                    .expect("valid live observation"),
            )
        } else {
            arrival
        };
        if shown.identity().is_some() {
            #[cfg(exact_native)]
            if DISPATCH {
                return Some(self.with_native_posted_arrival(event, arrival));
            }
        } else if requires_capture(&event)
            && self
                .replies
                .as_ref()
                .and_then(|book| book.clock.shown())
                .is_some_and(|q| q.queued.is_some())
        {
            return Some(Err(Verdict::WrongSession));
        }
        Some(Ok((event, arrival)))
    }

    #[cfg(exact_native)]
    #[cold]
    #[inline(never)]
    fn superseded_input(&self, event: &Event) -> Verdict {
        if self
            .input_slots
            .fields
            .as_ref()
            .is_some_and(|fields| fields.drops_superseded(self, event))
        {
            Verdict::Dropped
        } else {
            Verdict::StaleGeneration
        }
    }

    #[cfg(exact_native)]
    fn with_native_posted_arrival(
        &mut self,
        event: Event,
        arrival: Stamp<S>,
    ) -> Result<(Event, Stamp<S>), Verdict> {
        let result = if matches!(&event, Event::Shown { input, .. } if matches!(**input, Event::Submit { .. }))
        {
            self.with_input_observation(Stamp::<S>::export(arrival.record()), |engine| {
                engine.admit_core_shown_native(event)
            })
        } else {
            self.admit_core_shown_native(event)
        };
        result.map(|event| (event, arrival))
    }

    pub(super) fn construction(
        &self,
        construction: &Construction,
    ) -> Result<&ReplyBook<S::Clock>, Verdict> {
        let session = self.scene.session();
        match self.replies.as_deref() {
            Some(book) => {
                book.epoch
                    .check_construction(session, construction, |field| book.compares(field))?;
                Ok(book)
            }
            None if construction.session != session => Err(Verdict::WrongSession),
            None => Err(Verdict::StaleGeneration),
        }
    }
}

// The host's captured entry points select the check independently of queued input dispatch.
macro_rules! shown_inputs {
    ($($head:tt)*) => { $($head)* {
        #[inline]
        fn shown_identity(&mut self) -> ShownIdentity {
            self.capture_shown()
        }

        #[inline]
        fn post_shown(
            &mut self, identity: ShownIdentity, revision: u64, generation: u32,
            input: impl Into<ShownInput>,
        ) -> Verdict {
            self.queue_shown(identity, revision, generation, input.into(), None)
        }
    } };
}

shown_inputs!(impl<const CLOCK: bool> ShownInputs for Interim<CapturedInputs<CLOCK, true>> where CapturedInputs<CLOCK, true>: Answering);
shown_inputs!(impl<S: CapturesShown> ShownInputs for Calling<S>);
#[cfg(exact_canvas_draw)]
shown_inputs!(impl<S: CapturesShown> ShownInputs for Drawing<S>);

#[cfg(exact_native)]
pub(super) fn captured_field(event: &Event) -> Option<(Node, Option<u32>)> {
    use exact_scene::NativeEvent;
    let (event, shown) = match event {
        Event::Shown {
            generation, input, ..
        } => (input.as_ref(), Some(*generation)),
        event => (event, None),
    };
    let (node, generation) = match event {
        Event::Text { node, .. } => Some((*node, None)),
        Event::Native { target, kind, .. } => match kind {
            NativeEvent::Key => Some((target.node, Some(target.generation))),
            NativeEvent::Activate
            | NativeEvent::Close
            | NativeEvent::RequestClose
            | NativeEvent::Navigate
            | NativeEvent::HoverEnter
            | NativeEvent::HoverLeave
            | NativeEvent::SwipeRight
            | NativeEvent::SwipeLeft
            | NativeEvent::DetentRelease
            | NativeEvent::HeightRelease
            | NativeEvent::TransformRelease
            | NativeEvent::DoubleTap
            | NativeEvent::LongPress
            | NativeEvent::PanRelease
            | NativeEvent::ReorderDrop => None,
            #[cfg(exact_canvas_field_events)]
            NativeEvent::Focus | NativeEvent::Blur => None,
        },
        Event::Observed { record, .. } => {
            field_observation(record).then_some((record.node, Some(record.node_generation)))
        }
        Event::Press { .. }
        | Event::Back
        | Event::DismissModal { .. }
        | Event::Scroll { .. }
        | Event::Clock { .. }
        | Event::Shown { .. } => None,
        #[cfg(exact_native)]
        Event::Submit { .. } => None,
    }?;
    Some((node, generation.or(shown)))
}

#[cfg(exact_native)]
pub(super) fn field_observation(record: &Observation) -> bool {
    use exact_scene::Observed;
    matches!(
        Observed::of(record.kind),
        Some(Observed::Value | Observed::Composition)
    )
}

impl<S: Answering> Interim<S> {
    #[cfg(exact_native)]
    pub(super) fn posting_is_private(&mut self, event: &Event) -> bool {
        self.input_slots
            .capture
            .is_some_and(|capture| capture(self, event, PrivacyCheck::Posting))
    }

    #[cfg(exact_native)]
    pub(super) fn delivery_is_private(&mut self, event: &Event) -> bool {
        self.input_slots.capture_live_type
            && self
                .input_slots
                .capture
                .is_some_and(|capture| capture(self, event, PrivacyCheck::Delivery))
    }

    #[cfg(exact_native)]
    #[cold]
    #[inline(never)]
    pub(super) fn mask_lost_field_observation(
        &mut self,
        record: &mut Observation,
        value: &mut Vec<u8>,
    ) {
        if !field_observation(record) || self.input_slots.capture_live_type {
            return;
        }
        let node = record.node;
        let generation = Some(record.node_generation);
        if self.lost_published_field(node, generation)
            || self.runner.as_ref().is_some_and(|runner| {
                #[cfg(test)]
                {
                    self.input_slots.capture_reads[2] += 1;
                }
                runner
                    .kernel()
                    .arena()
                    .key_of(node)
                    .map(|key| key.generation)
                    != generation
            })
        {
            record::clear_observation(record, value);
        }
    }

    #[cfg(exact_native)]
    pub(super) fn captures_secure_field(&mut self, event: &Event, at: PrivacyCheck) -> bool {
        let Some((node, generation)) = captured_field(event) else {
            return false;
        };
        match at {
            PrivacyCheck::Posting => {
                #[cfg(test)]
                {
                    use crate::native_tests::Seed;
                    if self.native_seed() == Seed::CaptureAgain {
                        self.read_secure_field(node, generation);
                    }
                    if self.native_seed() == Seed::CaptureRequiresText
                        && self.selected_text().is_none()
                        && !matches!(event, Event::Native { .. })
                    {
                        return false;
                    }
                }
                self.read_secure_field(node, generation)
            }
            PrivacyCheck::Delivery => {
                #[cfg(test)]
                if self.native_seed() == crate::native_tests::Seed::ForgetDeliveryPrivacy {
                    return false;
                }
                self.read_live_field(node, generation, matches!(event, Event::Observed { .. }))
            }
        }
    }

    #[cfg(exact_native)]
    fn read_secure_field(&mut self, node: Node, generation: Option<u32>) -> bool {
        let shown = self.scene.snapshot();
        #[cfg(test)]
        {
            self.input_slots.capture_reads[0] += 1;
        }
        if !shown
            .item(node)
            .is_some_and(|item| generation.is_none_or(|g| item.node.generation == g))
        {
            return false;
        }
        #[cfg(test)]
        {
            self.input_slots.capture_reads[1] += 1;
        }
        shown
            .row::<exact_scene::FieldHints>(node)
            .is_some_and(|(field, _)| field.secure != 0)
    }

    #[cfg(exact_native)]
    fn read_live_field(&mut self, node: Node, generation: Option<u32>, observed: bool) -> bool {
        #[cfg(test)]
        let observed =
            observed && self.native_seed() != crate::native_tests::Seed::LiveObservationOnly;
        if observed && self.lost_published_field(node, generation) {
            return true;
        }
        self.runner.is_some()
            && self
                .live_field_privacy(node, generation)
                .unwrap_or(observed)
    }

    #[cfg(exact_native)]
    pub(super) fn live_field_privacy(
        &mut self,
        node: Node,
        generation: Option<u32>,
    ) -> Option<bool> {
        use exact_kernel::{NodeType, PropId};
        let Some(runner) = &self.runner else {
            return None;
        };
        #[cfg(test)]
        {
            self.input_slots.capture_reads[2] += 1;
        }
        let live = runner
            .kernel()
            .node(node)
            .filter(|live| generation.is_none_or(|generation| live.key.generation == generation))?;
        Some(
            live.node_type == NodeType::TextInput
                && live
                    .props
                    .str(PropId::Type)
                    .is_some_and(|ty| ty.eq_ignore_ascii_case("password")),
        )
    }

    #[cfg(exact_native)]
    fn lost_published_field(&mut self, node: Node, generation: Option<u32>) -> bool {
        #[cfg(test)]
        {
            self.input_slots.capture_reads[0] += 1;
        }
        self.scene
            .snapshot()
            .item(node)
            .is_none_or(|item| generation != Some(item.node.generation))
    }

    #[inline(always)]
    fn check_shown(&self, identity: ShownIdentity) -> Result<(), Verdict> {
        let book = self.construction(&identity.construction)?;
        if book.clock.shown().is_some_and(|q| q.queued.is_some()) {
            Ok(())
        } else {
            Err(Verdict::StaleGeneration)
        }
    }
}
impl<S: Answering> Calling<S> {
    /// Preserve the companion publisher's captured field type across its dispatch.
    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn with_shown_privacy(
        &mut self,
        secure: bool,
        dispatch: impl FnOnce(&mut Self) -> Verdict,
    ) -> Verdict {
        let previous = self.input_slots.companion_secure;
        self.input_slots.companion_secure |= secure;
        let verdict = dispatch(self);
        self.input_slots.companion_secure = previous;
        verdict
    }
}

// A valid captured composition is queued even when its displayed node has no field.
#[cfg(exact_native)]
#[cold]
fn field_free_observation(record: Observation, revision: u64, generation: u32) -> Verdict {
    shown_observation_envelope(record, revision, generation)
}

#[cfg(exact_native)]
#[inline(always)]
pub(super) fn shown_observation_envelope(
    record: Observation,
    revision: u64,
    generation: u32,
) -> Verdict {
    if record.kind != exact_scene::Observed::Composition as u32 {
        Verdict::AppRefused
    } else if record.revision != revision || record.node_generation != generation {
        Verdict::Dropped
    } else {
        Verdict::Accepted
    }
}

/// Read the capability and coverage of a target held by a companion publisher.
#[cfg(exact_native)]
#[doc(hidden)]
pub trait CompanionInput<S: Answering> {
    fn dialog_scope(&self) -> Option<&dialog_presentation::CompanionDialogs>;
    fn generation(&self) -> u32;
    fn secure_field(&self, target: Target) -> bool;
    fn admits_callback(
        &self,
        engine: &Interim<S>,
        target: Target,
        kind: exact_scene::NativeEvent,
    ) -> bool;
    fn admits(&self, engine: &Interim<S>, target: Target, required: u32) -> bool;
    fn displayed(&self, node: Node) -> Option<crate::DisplayedNode>;
}

impl<S: CapturesShown> Interim<S> {
    /// Dispatch the front of a companion's queue with its publisher's target resolver.
    #[doc(hidden)]
    pub fn dispatch_published_shown(
        &mut self,
        identity: ShownIdentity,
        target: exact_scene::Target,
        input: Event,
        resolve: impl FnOnce(&Self, exact_scene::Target) -> bool,
    ) -> Verdict {
        self.dispatch_published_shown_inner(
            identity,
            target,
            input,
            resolve,
            #[cfg(exact_native)]
            None,
        )
    }

    /// Dispatch against a companion that exposes its published capabilities.
    #[cfg(exact_native)]
    #[doc(hidden)]
    pub fn dispatch_companion_input(
        &mut self,
        identity: ShownIdentity,
        target: Target,
        input: Event,
        resolve: impl FnOnce(&Self, Target) -> bool,
        companion: &dyn CompanionInput<S>,
    ) -> Verdict {
        self.dispatch_published_shown_inner(identity, target, input, resolve, Some(companion))
    }

    #[inline(always)]
    fn dispatch_published_shown_inner(
        &mut self,
        identity: ShownIdentity,
        target: exact_scene::Target,
        input: Event,
        resolve: impl FnOnce(&Self, exact_scene::Target) -> bool,
        #[cfg(exact_native)] companion: Option<&dyn CompanionInput<S>>,
    ) -> Verdict {
        if let Err(verdict) = self.check_shown(identity) {
            return verdict;
        }
        if !self.posted_is_empty() {
            return Verdict::OutOfOrder;
        }
        if target.revision == 0 || self.runner.is_none() {
            return Verdict::Dropped;
        }
        #[cfg(exact_native)]
        let publisher = match companion {
            Some(companion) => match self.companion_input_publisher(companion) {
                Ok(publisher) => publisher,
                Err(verdict) => return verdict,
            },
            None if self.accepts_input_publisher(Publisher::Ordinary) => Publisher::Ordinary,
            None => return Verdict::OutOfOrder,
        };
        let (node, text) = match &input {
            Event::Press { node } => (*node, None),
            Event::Text { node, text } => (*node, Some(text)),
            #[cfg(exact_native)]
            Event::Submit { target: submitted } => {
                return self
                    .input_slots
                    .submit
                    .map_or(Verdict::AppRefused, |receive| {
                        receive(input_slots::field_submit::Input::Companion(
                            self, target, submitted, companion,
                        ))
                    });
            }
            #[cfg(exact_native)]
            Event::Native { .. } => {
                return self.dispatch_native_published(publisher, target, input, resolve);
            }
            _ => return Verdict::Dropped,
        };
        if node != target.node || !resolve(self, target) {
            return Verdict::Dropped;
        }
        #[cfg(exact_native)]
        let private = self.input_slots.companion_secure || self.delivery_is_private(&input);
        #[cfg(exact_native)]
        if let (Some(receive), Some(text)) = (self.selected_text(), text) {
            let text = text.clone();
            return receive(self, input, node, text, private);
        }
        #[cfg(exact_native)]
        if self.input_slots.companion_secure {
            return Verdict::AppRefused;
        }
        let raw = text.map_or(Raw::Press, |text| {
            Raw::Input(ControlValue::Text(text.clone()))
        });
        let deliver = |me: &mut Self| {
            let runner = me.runner.as_mut().expect("a resolved target has a runner");
            committed(&mut me.at.refusal, runner.dispatch(target.node, raw))
        };
        #[cfg(exact_native)]
        if private {
            return self.private_turn(Cause::Event(record::mask_capture(input)), deliver);
        }
        // Replay reads the admitted action, without reconstructing the platform publisher.
        self.turn(Cause::Event(input), deliver)
    }
}

#[cfg(exact_native)]
impl<S: Answering> Interim<S> {
    pub(super) fn host_back(&mut self) -> Verdict {
        let Some(runner) = &mut self.runner else {
            return Verdict::Ended;
        };
        committed(&mut self.at.refusal, runner.host_back(self.at.top))
    }

    fn companion_input_publisher(
        &self,
        companion: &dyn CompanionInput<S>,
    ) -> Result<Publisher, Verdict> {
        let publisher = Publisher::Image(companion.generation());
        if let Some(scope) = companion.dialog_scope() {
            if !self.owns_companion_dialogs(scope)
                || scope.retired()
                || scope.generation() != companion.generation()
            {
                return Err(Verdict::StaleGeneration);
            }
        }
        self.accepts_input_publisher(publisher)
            .then_some(publisher)
            .ok_or(Verdict::OutOfOrder)
    }

    #[doc(hidden)]
    pub fn run_published_image_input(
        &mut self,
        companion: &dyn CompanionInput<S>,
        admit_navigation: impl FnOnce(&Self, &Observation, &[u8]) -> Verdict,
        record_navigation: impl FnOnce(Observation),
    ) -> Verdict {
        let publisher = match self.companion_input_publisher(companion) {
            Ok(publisher) => publisher,
            Err(verdict) => return verdict,
        };
        let dispatch = |engine: &mut Self, observation| {
            engine.dispatch_next_image_input(
                companion,
                publisher,
                admit_navigation,
                record_navigation,
                observation,
            )
        };
        if S::Clock::SELECTED {
            self.with_due_work(dispatch)
        } else {
            dispatch(self, None)
        }
    }

    fn dispatch_next_image_input(
        &mut self,
        companion: &dyn CompanionInput<S>,
        publisher: Publisher,
        admit_navigation: impl FnOnce(&Self, &Observation, &[u8]) -> Verdict,
        record_navigation: impl FnOnce(Observation),
        observation: Option<f64>,
    ) -> Verdict {
        let mut secure = false;
        let (event, arrival) =
            match self.pop_posted::<false>(observation, &mut secure, Some(publisher)) {
                Some(Ok(record)) => record,
                Some(Err(verdict)) => return verdict,
                None => return Verdict::Idle,
            };
        if S::Clock::SELECTED && matches!(event, Event::Clock { .. }) {
            let from = self.next_turn_index();
            let verdict = self.input_event(event, false);
            self.record_arrival_from(from, arrival);
            return verdict;
        }
        self.with_posted_arrival(arrival, |engine| {
            let event = 'resolve: {
                match event {
                    Event::Shown {
                        revision,
                        generation,
                        input,
                    } => {
                        let (target, required) = match &*input {
                            Event::Native { target, kind, .. } => {
                                if target.revision != revision
                                    || target.generation != generation
                                    || !companion.admits_callback(engine, *target, *kind)
                                {
                                    return Verdict::Dropped;
                                }
                                let has_field_policy = engine.selected_text().is_some();
                                let companion_secure = *kind == exact_scene::NativeEvent::Key
                                    && (!secure || !has_field_policy)
                                    && companion.secure_field(*target);
                                if companion_secure && !has_field_policy {
                                    return Verdict::AppRefused;
                                }
                                secure |= companion_secure;
                                break 'resolve *input;
                            }
                            Event::Submit { target } => {
                                return engine.input_slots.submit.map_or(
                                    Verdict::AppRefused,
                                    |receive| {
                                        receive(input_slots::field_submit::Input::Companion(
                                            engine,
                                            Target::new(revision, target.node, generation),
                                            target,
                                            Some(companion),
                                        ))
                                    },
                                );
                            }
                            Event::Press { node } => (
                                Target::new(revision, *node, generation),
                                exact_scene::flag::PRESSABLE,
                            ),
                            Event::Text { node, .. } => (
                                Target::new(revision, *node, generation),
                                exact_scene::flag::EDITABLE,
                            ),
                            _ => return Verdict::Dropped,
                        };
                        if !companion.admits(engine, target, required) {
                            return Verdict::Dropped;
                        }
                        if matches!(&*input, Event::Text { .. }) && companion.secure_field(target) {
                            if engine.selected_text().is_none() {
                                return Verdict::AppRefused;
                            }
                            secure = true;
                        }
                        *input
                    }
                    Event::Observed { record, ref value }
                        if record.kind == exact_scene::Observed::Navigation as u32
                            && companion.dialog_scope().is_none() =>
                    {
                        let checked = admit_navigation(engine, &record, value);
                        return engine.posted_turn(Cause::Event(event), |engine| {
                            if checked != Verdict::Accepted
                                || record.phase != exact_scene::Phase::Completed as u32
                            {
                                return checked;
                            }
                            record_navigation(record);
                            engine.host_back()
                        });
                    }
                    event => event,
                }
            };
            engine.dispatch_posted(event, Self::input_event, secure, Some(companion), publisher)
        })
    }

    fn dispatch_native_published(
        &mut self,
        publisher: Publisher,
        target: exact_scene::Target,
        input: Event,
        resolve: impl FnOnce(&Self, exact_scene::Target) -> bool,
    ) -> Verdict {
        let Event::Native {
            target: native,
            kind,
            request,
            value,
        } = input
        else {
            unreachable!("only a callback uses the native resolver");
        };
        if input_slots::reader(kind) {
            if !self.native_reader_selected(kind) {
                return Verdict::AppRefused;
            }
            if native != target || !resolve(self, target) {
                return Verdict::Dropped;
            }
            let event = Event::Native {
                target,
                kind,
                request,
                value,
            };
            let private = self.input_slots.companion_secure || self.delivery_is_private(&event);
            return self.run_reader(event, private);
        }
        if native != target || !self.native_target(target, kind) || !resolve(self, target) {
            return Verdict::Dropped;
        }
        self.turn(
            Cause::Event(Event::Native {
                target,
                kind,
                request,
                value: value.clone(),
            }),
            |me| me.native_event(publisher, target, kind, request, value),
        )
    }
}

#[cfg(exact_native)]
#[inline(always)]
pub(super) fn scoped_input(event: &Event) -> bool {
    matches!(
        event,
        Event::Back
            | Event::Shown { .. }
            | Event::Observed { .. }
            | Event::Native { .. }
            | Event::Submit { .. }
    )
}

#[inline(always)]
fn requires_capture(event: &Event) -> bool {
    #[cfg(exact_native)]
    if matches!(event, Event::Native { .. }) {
        return true;
    }
    matches!(event, Event::Shown { .. })
}

#[cfg(exact_native)]
impl<S: Answering> Interim<S> {
    fn admit_core_shown_native(&mut self, event: Event) -> Result<Event, Verdict> {
        let Event::Shown {
            revision,
            generation,
            input,
        } = event
        else {
            return Ok(event);
        };
        let Event::Native { target, kind, .. } = *input else {
            if let Event::Submit { target } = *input {
                return Err(self
                    .input_slots
                    .submit
                    .map_or(Verdict::AppRefused, |receive| {
                        receive(input_slots::field_submit::Input::Core(
                            self, revision, generation, target,
                        ))
                    }));
            }
            return Ok(Event::Shown {
                revision,
                generation,
                input,
            });
        };
        if revision != target.revision || generation != target.generation {
            return Err(Verdict::Dropped);
        }
        if input_slots::reader(kind) {
            self.admit_reader(target)?;
        } else {
            self.check_core_native_target(target, kind)?;
        }
        Ok(*input)
    }
}

#[cfg(all(test, exact_native))]
impl<S: Answering> Interim<S> {
    pub(super) fn native_seed(&self) -> crate::native_tests::Seed {
        self.replies
            .as_ref()
            .and_then(|book| book.clock.shown())
            .map_or_else(Default::default, |queue| queue.seed)
    }

    pub(super) fn seed_native(&mut self, seed: crate::native_tests::Seed) {
        self.replies
            .as_mut()
            .and_then(|book| book.clock.shown_mut())
            .expect("the fixture has captured shown input")
            .seed = seed;
    }

    pub(super) fn forget_shown_privacy(&mut self) {
        let stamps = &mut self.replies.as_mut().unwrap().posted_stamps;
        for stamp in &mut stamps.entries {
            stamp.scope.forget_privacy();
        }
        stamps.secure = 0;
    }
}
pub(super) use shown_inputs;
