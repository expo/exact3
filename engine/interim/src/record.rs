//! What a turn's record carries beyond [`Turn`], kept only where the development source
//! map is installed, for the session's reader (LLP 1172.025 A3). Read-only: nothing here
//! changes what a turn does.
use super::*;

use exact_kernel::PropId;
use exact_plan::EventKind;
use std::cell::OnceCell;

/// One turn's detail, beside the turn of the same index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    /// The test id of the node the input was aimed at.
    pub target: Option<String>,
    /// The action the node's handler for the input names.
    pub handler: Option<String>,
    /// Each write's value before the turn, in the turn's order; none at launch.
    pub old: Vec<Option<String>>,
    /// The cause of a refused turn or a dropped command in an accepted turn.
    pub refusal: Option<String>,
}

pub(super) enum KeptValue {
    Value(Value),
    Text(String),
}

impl KeptValue {
    fn text(&self, encode: &(impl Fn(&Value) -> String + ?Sized)) -> String {
        match self {
            Self::Value(value) => encode(value),
            Self::Text(text) => text.clone(),
        }
    }
}

pub(super) struct KeptWrite {
    pub slot: String,
    pub value: KeptValue,
    pub source: Option<Source>,
}

impl From<Write> for KeptWrite {
    fn from(
        Write {
            slot,
            value,
            source,
        }: Write,
    ) -> Self {
        Self {
            slot,
            value: KeptValue::Text(value),
            source,
        }
    }
}

pub(super) struct KeptTurn<F, A> {
    pub index: u64,
    pub cause: Cause<F>,
    pub writes: Vec<KeptWrite>,
    pub verdict: Verdict,
    pub released: Vec<Ticket>,
    pub cancelled: Vec<Ticket>,
    pub url: String,
    pub arrival: A,
    detail: Option<Box<dyn StoredDetail>>,
}

impl<F: Clone, A: Clone> KeptTurn<F, A> {
    fn export(&self, encode: impl Fn(&Value) -> String) -> Turn<F, A> {
        Turn {
            index: self.index,
            cause: self.cause.clone(),
            reads: Vec::new(),
            writes: self
                .writes
                .iter()
                .map(|write| Write {
                    slot: write.slot.clone(),
                    value: write.value.text(&encode),
                    source: write.source,
                })
                .collect(),
            verdict: self.verdict,
            released: self.released.clone(),
            cancelled: self.cancelled.clone(),
            url: self.url.clone(),
            arrival: self.arrival.clone(),
        }
    }
}

pub(super) trait StoredDetail {
    fn export(&self, encode: &dyn Fn(&Value) -> String) -> &Detail;
    fn note_refusal(&mut self, reason: String);
    #[cfg(exact_native)]
    fn mask(&mut self, mask: &str);
    #[cfg(any(debug_assertions, exact_slot_tests))]
    fn storage(&self, shared: &mut work::SharedBytes) -> usize;
}

pub(super) struct KeptDetail {
    detail: Detail,
    old: Vec<Option<KeptValue>>,
    text: OnceCell<Detail>,
}

impl KeptDetail {
    pub(super) fn new(detail: Detail, old: Vec<Option<KeptValue>>) -> Self {
        Self {
            detail,
            old,
            text: OnceCell::new(),
        }
    }
}

impl StoredDetail for KeptDetail {
    fn export(&self, encode: &dyn Fn(&Value) -> String) -> &Detail {
        self.text.get_or_init(|| {
            let mut detail = self.detail.clone();
            detail.old = self
                .old
                .iter()
                .map(|old| old.as_ref().map(|old| old.text(encode)))
                .collect();
            detail
        })
    }

    fn note_refusal(&mut self, reason: String) {
        self.text.take();
        self.detail.refusal.get_or_insert(reason);
    }

    #[cfg(exact_native)]
    fn mask(&mut self, mask: &str) {
        self.text.take();
        for old in self.old.iter_mut().flatten() {
            *old = KeptValue::Text(mask.into());
        }
        if let Some(refusal) = &mut self.detail.refusal {
            *refusal = "secure input was refused".into();
        }
    }

    #[cfg(any(debug_assertions, exact_slot_tests))]
    fn storage(&self, shared: &mut work::SharedBytes) -> usize {
        work::detail_bytes(self, shared)
    }
}

/// A declaration's kind, as the source map lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Declaration {
    Slot,
    Resource,
    Action,
}

/// One-based `file:line:col`, using the source's public identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub file: String,
    pub line: u32,
    pub col: u32,
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.col)
    }
}

pub(super) type Declarations = BTreeMap<(Declaration, String), Place>;

/// The value of a slot as written into a turn or a development state reply.
#[inline(always)]
pub(super) fn slot_value(value: &Value, encode: impl FnOnce(&Value, &mut String)) -> String {
    let mut text = String::new();
    encode(value, &mut text);
    text
}

/// The declarations the source map's JSON lists, by kind and name.
pub(super) fn declarations(json: &str) -> Declarations {
    let Ok(map) = serde_json::from_str::<Json>(json) else {
        return Declarations::new();
    };
    let kinds = [
        ("slots", Declaration::Slot),
        ("resources", Declaration::Resource),
        ("actions", Declaration::Action),
    ];
    let mut out = Declarations::new();
    for (key, kind) in kinds {
        for (name, at) in map[key].as_object().into_iter().flatten() {
            let Some(file) = at["file"].as_str() else {
                continue;
            };
            let number = |k: &str| at[k].as_u64().unwrap_or_default() as u32;
            let (line, col) = (number("line"), number("col"));
            out.insert(
                (kind, name.clone()),
                Place {
                    file: file.into(),
                    line,
                    col,
                },
            );
        }
    }
    out
}

#[cfg(exact_native)]
pub(super) fn mask_capture(mut event: Event) -> Event {
    clear_capture(&mut event);
    event
}

#[cfg(exact_native)]
fn clear_capture(event: &mut Event) {
    match event {
        Event::Text { text, .. } => *text = String::new(),
        Event::Native { value, .. } => *value = String::new(),
        Event::Observed { record, value } => clear_observation(record, value),
        Event::Shown { input, .. } => clear_capture(input),
        Event::Press { .. }
        | Event::Back
        | Event::DismissModal { .. }
        | Event::Scroll { .. }
        | Event::Clock { .. } => {}
        #[cfg(exact_native)]
        Event::Submit { .. } => {}
    }
}

#[cfg(exact_native)]
pub(super) fn clear_observation(record: &mut Observation, value: &mut Vec<u8>) {
    record.value_offset = 0;
    record.value_count = 0;
    *value = Vec::new();
}

#[cfg(exact_native)]
pub(super) enum PrivateRecord<'a> {
    Cause(&'a mut Event),
    Writes,
}

#[cfg(exact_native)]
pub(super) type RecordMask<S> = fn(&mut Interim<S>, PrivateRecord<'_>);

#[cfg(exact_native)]
impl<S: Answering> Interim<S> {
    pub(super) fn install_record_mask(&mut self) {
        self.input_slots.mask = Some(|engine, part| match part {
            PrivateRecord::Cause(cause) => clear_capture(cause),
            PrivateRecord::Writes => engine.mask_capture_writes(),
        });
    }

    #[inline(never)]
    pub(super) fn mask_private_record(&mut self, part: PrivateRecord<'_>) {
        self.input_slots
            .mask
            .expect("private input selects its record mask")(self, part);
    }
}

impl<S: Answering> Interim<S> {
    /// The absolute index of the next turn, including turns already forgotten.
    pub fn next_turn_index(&self) -> u64 {
        self.next_turn
    }

    fn retained_offset(&self, from: u64) -> usize {
        let base = self.next_turn - self.turns.len() as u64;
        let offset = from.min(self.next_turn).saturating_sub(base) as usize;
        offset.max(self.forgotten_prefix)
    }

    pub(super) fn turns_from(&self, from: u64) -> impl Iterator<Item = &RetainedTurn<S>> {
        self.turns[self.retained_offset(from)..].iter().flatten()
    }

    pub(super) fn turns_from_mut(
        &mut self,
        from: u64,
    ) -> impl Iterator<Item = &mut RetainedTurn<S>> {
        let offset = self.retained_offset(from);
        self.turns[offset..].iter_mut().flatten()
    }

    pub(super) fn forget_records(&mut self, before: u64) {
        let until = self
            .retained_offset(before)
            .min(self.turns.len().saturating_sub(1));
        if until <= self.forgotten_prefix {
            return;
        }
        for entry in &mut self.turns[self.forgotten_prefix..until] {
            *entry = None;
        }
        self.forgotten_prefix = until;
        // Charge each moved record to a discarded one. Small cursor advances
        // never move a long retained suffix.
        if until >= self.turns.len() - until {
            self.turns.drain(..until);
            self.forgotten_prefix = 0;
            if self.turns.capacity() / 4 > self.turns.len().max(4) {
                self.turns.shrink_to_fit();
            }
        }
    }

    pub(super) fn last_record(&self) -> Option<&RetainedTurn<S>> {
        self.turns.last()?.as_ref()
    }

    pub(super) fn last_record_mut(&mut self) -> Option<&mut RetainedTurn<S>> {
        self.turns.last_mut()?.as_mut()
    }

    pub(super) fn note_turn_refusal(&mut self, index: u64, reason: String) {
        let offset = self.retained_offset(index);
        if let Some(Some(turn)) = self.turns.get_mut(offset) {
            if turn.index == index {
                if let Some(detail) = &mut turn.detail {
                    detail.note_refusal(reason);
                }
            }
        }
    }

    #[inline(never)]
    pub(super) fn finish_turn(
        &mut self,
        cause: Cause<Firing<S>>,
        verdict: Verdict,
        target: Option<String>,
        handler: Option<String>,
        changed_resource: bool,
    ) -> Verdict {
        let delivered = match &cause {
            Cause::Deliver(ticket) if S::CALLS => Some(*ticket),
            _ => None,
        };
        let (released, cancelled) = self.effects(delivered);
        if matches!(verdict, Verdict::CommitRefused | Verdict::ReplyRefused) {
            layout::invalidate_unfinished_input(&mut self.scene, &self.plan, self.runner.as_ref());
        }
        let mut old = Vec::new();
        let mut writes = self.slot_writes(&mut old);
        let wrote_slot = !writes.is_empty();
        if S::CALLS {
            if let Some(runner) = self.runner.as_mut() {
                let mut resources = Vec::new();
                S::wrote(runner, verdict, &mut resources);
                writes.extend(resources.into_iter().map(KeptWrite::from));
            }
        }
        #[cfg(exact_native)]
        if let (Some(carrier), Some(runner)) = (&self.dialogs, &mut self.runner) {
            if let Some(note) = (carrier.hooks().diagnostic)(runner) {
                runner.log(note.clone());
                self.at.refusal.get_or_insert(note);
            }
        }
        let detail = self.map.as_ref().map(|map| {
            if S::CALLS {
                // The hook appends resource writes beyond the plan slots.
                old.resize_with(writes.len(), || None);
            }
            map.detail(
                Detail {
                    target,
                    handler,
                    refusal: self.at.refusal.take(),
                    old: Vec::new(),
                },
                old,
            )
        });
        self.recheck_slots_after_write();
        self.record_turn(KeptTurn {
            index: self.next_turn_index(),
            cause,
            writes,
            verdict,
            released,
            cancelled,
            url: self.at.url.clone(),
            arrival: Default::default(),
            detail,
        });
        S::turn_recorded(self, verdict, wrote_slot, changed_resource);
        verdict
    }

    pub(super) fn export_turn(&self, turn: &RetainedTurn<S>) -> posted::RecordedTurn<S> {
        turn.export(|value| self.encode_record(value))
    }

    pub(super) fn posted_turns(&self, from: u64) -> Vec<Turn> {
        self.turns_from(from)
            .map(|turn| {
                self.export_turn(turn)
                    .map_record(ClockRecord::into_firing, Stamp::<S>::export)
            })
            .collect()
    }

    fn encode_record(&self, value: &Value) -> String {
        let text = json(value);
        #[cfg(any(debug_assertions, exact_slot_tests))]
        self.slot_work.encoded(&self.at, &text);
        if let Some(counts) = self
            .runner
            .as_ref()
            .and_then(|r| r.data_ref().slot_encoding_counts())
        {
            slots::count_encoding(counts, &text);
        }
        text
    }

    #[doc = "The record masks a secure field's captured input and its own turn's writes.\nA later turn's record of app state is not masked."]
    #[cfg(exact_native)]
    pub(super) fn private_turn(
        &mut self,
        cause: Cause<Firing<S>>,
        act: impl FnOnce(&mut Self) -> Verdict,
    ) -> Verdict {
        let verdict = self.turn(cause, act);
        self.mask_capture_writes();
        verdict
    }

    #[cfg(exact_native)]
    fn mask_capture_writes(&mut self) {
        const MASK: &str = "\"•••\"";
        let turn = self.last_record_mut().expect("input recorded its turn");
        for write in &mut turn.writes {
            write.value = KeptValue::Text(MASK.into());
        }
        if let Some(detail) = &mut turn.detail {
            detail.mask(MASK);
        }
    }

    #[inline(always)]
    pub(super) fn record_turn(&mut self, turn: RetainedTurn<S>) {
        self.retire_after_commit(turn.verdict == Verdict::Accepted);
        self.turns.push(Some(turn));
        self.next_turn += 1;
    }

    pub(super) fn record_delivery(
        &mut self,
        ticket: Ticket,
        verdict: Verdict,
        refusal: Option<String>,
    ) -> Verdict {
        let at = &mut self.at;
        #[cfg(test)]
        {
            at.reply_cost[1] += 1;
            at.reply_cost[2] += at.url.len();
        }
        let detail = self.map.as_ref().map(|map| {
            map.detail(
                Detail {
                    refusal,
                    ..Detail::default()
                },
                Vec::new(),
            )
        });
        let turn = KeptTurn {
            index: self.next_turn,
            cause: Cause::Deliver(ticket),
            writes: vec![],
            verdict,
            released: vec![],
            cancelled: vec![],
            url: at.url.clone(),
            arrival: Default::default(),
            detail,
        };
        self.record_turn(turn);
        verdict
    }

    /// The detail of turn `turn`; none without the development source map.
    pub fn detail(&self, turn: u64) -> Option<&Detail> {
        let kept = self.turns.get(self.retained_offset(turn))?.as_ref()?;
        if kept.index != turn {
            return None;
        }
        Some(
            kept.detail
                .as_deref()?
                .export(&|value| self.encode_record(value)),
        )
    }

    /// Where the slot, resource or action `name` was declared.
    pub fn declared(&self, kind: Declaration, name: &str) -> Option<Place> {
        self.declarations.get(&(kind, name.to_string())).cloned()
    }

    /// A source range's start, as a place, read from the file it names.
    pub fn place(&self, source: Source) -> Option<Place> {
        let file = self.at.files.get(source.file as usize)?;
        let text = std::fs::read_to_string(self.app.join(file)).ok()?;
        let before = text.get(..source.start as usize)?;
        let line = before.matches('\n').count() as u32 + 1;
        let col = (before.len() - before.rfind('\n').map_or(0, |i| i + 1)) as u32 + 1;
        let file = file
            .strip_prefix(&self.app)
            .unwrap_or(file)
            .display()
            .to_string();
        Some(Place { file, line, col })
    }

    /// The target and handler of an input aimed at a node, read before it runs.
    pub(super) fn aimed(&self, cause: &Cause<Firing<S>>) -> (Option<String>, Option<String>) {
        let (node, kind) = match cause {
            #[cfg(exact_native)]
            Cause::Event(Event::Native { target, kind, .. }) => (
                target.node,
                match kind {
                    exact_scene::NativeEvent::Activate => EventKind::Press,
                    exact_scene::NativeEvent::Close => EventKind::Close,
                    exact_scene::NativeEvent::RequestClose => EventKind::Cancel,
                    exact_scene::NativeEvent::Navigate => EventKind::Navigate,
                    exact_scene::NativeEvent::Key => EventKind::Key,
                    exact_scene::NativeEvent::HoverEnter | exact_scene::NativeEvent::HoverLeave => {
                        EventKind::Hover
                    }
                    exact_scene::NativeEvent::SwipeRight => EventKind::Swiperight,
                    exact_scene::NativeEvent::SwipeLeft => EventKind::Swipeleft,
                    exact_scene::NativeEvent::DetentRelease => EventKind::Detentrelease,
                    exact_scene::NativeEvent::HeightRelease => EventKind::Heightrelease,
                    exact_scene::NativeEvent::TransformRelease => EventKind::Transformrelease,
                    exact_scene::NativeEvent::DoubleTap => EventKind::Dblclick,
                    exact_scene::NativeEvent::LongPress => EventKind::Longpress,
                    exact_scene::NativeEvent::PanRelease => EventKind::Panrelease,
                    exact_scene::NativeEvent::ReorderDrop => EventKind::Reorderdrop,
                    #[cfg(exact_canvas_field_events)]
                    exact_scene::NativeEvent::Focus => EventKind::Focus,
                    #[cfg(exact_canvas_field_events)]
                    exact_scene::NativeEvent::Blur => EventKind::Blur,
                },
            ),
            Cause::Event(Event::Press { node }) => (*node, EventKind::Press),
            Cause::Event(Event::Text { node, .. }) => (*node, EventKind::Input),
            #[cfg(exact_native)]
            Cause::Event(Event::Submit { target }) => (target.node, EventKind::Submit),
            Cause::Event(Event::Scroll { node, .. }) => (*node, EventKind::Reachend),
            _ => return (None, None),
        };
        let Some(runner) = self.runner.as_ref().filter(|_| self.map.is_some()) else {
            return (None, None);
        };
        let shown = runner.kernel().node(node);
        let target = shown.and_then(|n| n.props.str(PropId::TestId).map(String::from));
        let handler = runner.site_of(node).and_then(|(id, _)| {
            let plan = &self.plan;
            let mut bound = plan.node(id).handlers.iter().map(|h| plan.handler(h));
            let h = bound.find(|h| h.event == kind)?;
            Some(plan.str(plan.action(h.action).name).to_string())
        });
        (target, handler)
    }
}

// These expressions keep the shared engine's call sites and panic locations stable.
macro_rules! call_issued {
    ($owner:expr, $runner:expr, $call:ident, $capability:ident, $source:ident) => {{
        let issued = $source::CALLS && $runner.data().issued(&$call, &$capability);
        #[cfg(all(exact_canvas_draw, exact_app_calls))]
        if issued {
            if let Some(selection) = &mut $owner.draw_surfaces {
                selection.issued($call.ticket, &$call.target);
            }
        }
        issued
    }};
}

macro_rules! settled {
    ($owner:expr, $cancelled:ident) => {{
        #[cfg(all(exact_canvas_draw, exact_app_calls))]
        if let Some(selection) = &mut $owner.draw_surfaces {
            for &ticket in &$cancelled {
                selection.settled(ticket);
            }
        }
        &$cancelled
    }};
}
pub(super) use {call_issued, settled};

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;

#[path = "record_work.rs"]
mod work;
