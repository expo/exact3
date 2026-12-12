use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

pub const INPUT_CAPACITY: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerSample {
    pub id: i32,
    pub phase: Phase,
    pub at_ns: u64,
    pub x_px: f32,
    pub y_px: f32,
    /// Scale used to project the sample. An invalid terminal sample keeps the
    /// last valid position and its scale.
    pub density: f32,
    /// True only on the down that begins a gesture (`ACTION_DOWN`), which
    /// releases every held pointer first. A further finger's down
    /// (`ACTION_POINTER_DOWN`) and every other phase carry false.
    pub primary: bool,
}

impl PointerSample {
    pub fn points(&self) -> [f32; 2] {
        [self.x_px / self.density, self.y_px / self.density]
    }

    /// The sample in points, projected in `f32` as the adapter hands it to the
    /// world and widened to `f64` for overflow-free ranking.
    fn points_f64(&self) -> [f64; 2] {
        self.points().map(f64::from)
    }
}

/// A world coordinate in sixty-fourths of a point, a half toward positive
/// infinity as the game session rounds it, or `None` outside `i32`.
fn units(points: f64) -> Option<i64> {
    let v = points * 64.0;
    let units = v.floor() + f64::from(u8::from(v - v.floor() >= 0.5));
    (f64::from(i32::MIN)..=f64::from(i32::MAX))
        .contains(&units)
        .then_some(units as i64)
}

/// Whether `a` lies strictly farther than `b` from `anchor`, all in points: in
/// the world's sixty-fourths of a point while every coordinate fits an `i32`,
/// so two samples the world rounds alike tie, and else by `f64::hypot`, which
/// does not overflow on finite coordinates.
pub fn strays_farther(anchor: [f32; 2], a: [f32; 2], b: [f32; 2]) -> bool {
    let wide = |p: [f32; 2]| p.map(f64::from);
    farther_f64(wide(anchor), wide(a), wide(b))
}

fn farther_f64(anchor: [f64; 2], a: [f64; 2], b: [f64; 2]) -> bool {
    let quantized = |p: [f64; 2]| Some([units(p[0])?, units(p[1])?]);
    if let (Some(o), Some(a), Some(b)) = (quantized(anchor), quantized(a), quantized(b)) {
        let reach = |p: [i64; 2]| {
            let [dx, dy] = [0, 1].map(|i| i128::from(p[i] - o[i]));
            dx * dx + dy * dy
        };
        return reach(a) > reach(b);
    }
    let reach = |p: [f64; 2]| (p[0] - anchor[0]).hypot(p[1] - anchor[1]);
    reach(a) > reach(b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeySample {
    pub device: i32,
    pub code: i32,
    pub scan_code: i32,
    pub phase: Phase,
    pub at_ns: u64,
    /// A positive count on a down acknowledges an existing hold.
    pub repeat_count: i32,
}

/// Gamepad button press/release decoded from an Android controller `AKeyEvent`
/// (`LLP 1226.002 D3`). `button` indexes canonical `GamepadButton` (`0..=16`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PadButtonSample {
    pub device: i32,
    pub button: u8,
    pub down: bool,
    pub at_ns: u64,
}

/// Gamepad axis sample decoded from an Android `AINPUT_SOURCE_JOYSTICK` `AMotionEvent`
/// (`LLP 1226.002 D3`). `axis` indexes canonical `GamepadAxis` (`0..=5`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PadAxisSample {
    pub device: i32,
    pub axis: u8,
    pub value: f32,
    pub at_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Pointer(PointerSample),
    Key(KeySample),
    PadButton(PadButtonSample),
    PadAxis(PadAxisSample),
    PadRemoved {
        device: i32,
        at_ns: u64,
    },
    Cancel {
        at_ns: u64,
    },
    Focus {
        focused: bool,
        /// Monotonic time for ordering input against frame ticks.
        at_ns: u64,
        /// Wall time for lifecycle effects such as saving.
        wall_ns: u64,
    },
}

#[cfg(any(test, target_os = "android"))]
pub(crate) enum MotionInput {
    Sample(Input, bool),
    Moves(Vec<PointerSample>),
    /// `ACTION_CANCEL` with the event's current samples.
    Cancel {
        at_ns: u64,
        samples: Vec<PointerSample>,
    },
}

// Appends share the prior snapshot. Only the frame walks the settled records.
#[derive(Clone, Default)]
struct InputQueue {
    newest: Option<Arc<InputRecord>>,
    len: usize,
}

struct InputRecord {
    input: Input,
    moves_before: Option<Arc<Moves>>,
    previous: Option<Arc<InputRecord>>,
}

impl InputQueue {
    fn push(&mut self, input: Input, moves_before: Option<Arc<Moves>>) {
        self.len += 1 + moves_before.as_ref().map_or(0, |moves| moves.len);
        self.newest = Some(Arc::new(InputRecord {
            input,
            moves_before,
            previous: self.newest.take(),
        }));
    }

    fn newest_first(&self) -> impl Iterator<Item = Input> + '_ {
        std::iter::successors(self.newest.as_deref(), |record| record.previous.as_deref()).flat_map(
            |record| {
                std::iter::once(record.input).chain(
                    record
                        .moves_before
                        .iter()
                        .flat_map(|moves| moves.newest_first()),
                )
            },
        )
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum KeyContact {
    ScanCode(i32, i32),
    KeyCode(i32, i32),
}

impl From<KeySample> for KeyContact {
    fn from(sample: KeySample) -> Self {
        if sample.scan_code != 0 {
            Self::ScanCode(sample.device, sample.scan_code)
        } else {
            Self::KeyCode(sample.device, sample.code)
        }
    }
}

// Android's motion dispatcher assigns IDs in 0..32.
const POINTER_IDS: usize = 32;

#[derive(Clone, Copy)]
struct PendingMove {
    sample: PointerSample,
    previous: Option<usize>,
    next: Option<usize>,
}

// Each ID has two slots: its latest sample, and an earlier one farther from
// where the contact went down, so a run that strays and returns keeps how far
// it went. Links keep the order the kept samples were admitted in.
#[derive(Clone, Default)]
struct Moves {
    slots: [[Option<PendingMove>; POINTER_IDS]; 2],
    tail: Option<usize>,
    len: usize,
    #[cfg(test)]
    link_slots: usize,
    #[cfg(test)]
    visits: Arc<std::sync::atomic::AtomicUsize>,
}

/// What a contact's next move does to its pending moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    /// It has none: the move takes a slot.
    First,
    /// Its latest is farther and none is kept: the latest stays as its
    /// farthest, and the move takes a slot.
    Keep,
    /// The move replaces its latest.
    Replace,
    /// The move is as far as its kept farthest and replaces both, freeing a slot.
    Merge,
}

impl Moves {
    fn entry(&self, slot: usize) -> Option<PendingMove> {
        self.slots[slot / POINTER_IDS][slot % POINTER_IDS]
    }

    fn link_slot(&mut self, slot: usize) -> &mut Option<PendingMove> {
        #[cfg(test)]
        {
            self.link_slots += 1;
        }
        &mut self.slots[slot / POINTER_IDS][slot % POINTER_IDS]
    }

    fn relocate(&mut self, from: usize, to: usize) {
        let entry = self.link_slot(from).take().unwrap();
        if let Some(previous) = entry.previous {
            self.link_slot(previous).as_mut().unwrap().next = Some(to);
        }
        if let Some(next) = entry.next {
            self.link_slot(next).as_mut().unwrap().previous = Some(to);
        } else {
            self.tail = Some(to);
        }
        *self.link_slot(to) = Some(entry);
    }

    fn unlink(&mut self, entry: PendingMove) {
        if let Some(previous) = entry.previous {
            self.link_slot(previous).as_mut().unwrap().next = entry.next;
        }
        if let Some(next) = entry.next {
            self.link_slot(next).as_mut().unwrap().previous = entry.previous;
        } else {
            self.tail = entry.previous;
        }
    }

    fn append(&mut self, id: usize, sample: PointerSample, slot: Slot) {
        match slot {
            Slot::First => {}
            Slot::Keep => self.relocate(id, id + POINTER_IDS),
            Slot::Replace | Slot::Merge => {
                self.unlink(self.slots[0][id].unwrap());
                self.len -= 1;
            }
        }
        if slot == Slot::Merge {
            let kept = self.slots[1][id].take().unwrap();
            self.unlink(kept);
            self.len -= 1;
        }
        self.len += 1;
        let previous = self.tail.replace(id);
        if let Some(tail) = previous {
            self.link_slot(tail).as_mut().unwrap().next = Some(id);
        }
        *self.link_slot(id) = Some(PendingMove {
            sample,
            previous,
            next: None,
        });
    }

    fn newest_first(&self) -> impl Iterator<Item = Input> + '_ {
        let records = std::iter::successors(self.tail.and_then(|slot| self.entry(slot)), |entry| {
            entry.previous.and_then(|slot| self.entry(slot))
        })
        .map(|entry| Input::Pointer(entry.sample));
        #[cfg(test)]
        let records = count_visits(records, &self.visits);
        records
    }
}

/// Each queue books a slot for removal and one for every button up or
/// axis return it may owe. Only the session interprets the controls.
#[derive(Clone, Debug, Default)]
pub struct PadReservations {
    controls: Arc<BTreeMap<i32, u64>>,
    slots: usize,
}

impl PadReservations {
    pub fn count(&self) -> usize {
        self.slots
    }

    pub fn devices(&self) -> impl Iterator<Item = i32> + '_ {
        self.controls.keys().copied()
    }

    /// `spare` excludes existing reservations. A release spends its own slot.
    pub fn admit(&mut self, input: Input, spare: usize) -> bool {
        let (device, bit, active) = match input {
            Input::PadButton(s) if s.button < 32 => (s.device, 1_u64 << s.button, s.down),
            Input::PadAxis(s) if s.axis < 32 && s.value.is_finite() => {
                (s.device, 1_u64 << (32 + s.axis), s.value != 0.0)
            }
            _ => return false,
        };
        // A virtual key event (device -1) cannot claim controller zero.
        if device < 0 {
            return false;
        }
        let previous = self.controls.get(&device).copied();
        let held = previous.unwrap_or(0);
        let next = if active { held | bit } else { held & !bit };
        let booked = usize::from(previous.is_none()) + usize::from(active && held != next);
        let freed = usize::from(!active && held != next);
        if spare + freed < 1 + booked {
            return false;
        }
        if previous != Some(next) {
            Arc::make_mut(&mut self.controls).insert(device, next);
            self.slots = self.slots + booked - freed;
        }
        true
    }

    pub fn remove(&mut self, device: i32) -> bool {
        if !self.controls.contains_key(&device) {
            return false;
        }
        let held = Arc::make_mut(&mut self.controls).remove(&device).unwrap();
        self.slots -= 1 + held.count_ones() as usize;
        true
    }
}

#[derive(Clone, Default)]
pub(crate) struct Inputs {
    queue: InputQueue,
    // A loss can follow a full batch. Keep it separate so a claim need not read it.
    overflow_loss: Option<Input>,
    moves: Arc<Moves>,
    pointers: [Option<PointerSample>; POINTER_IDS],
    /// Where each held contact went down, in points.
    anchors: [[f64; 2]; POINTER_IDS],
    held_pointers: usize,
    keys: Arc<HashMap<KeyContact, i32>>,
    pads: PadReservations,
    last_removal_ns: u64,
    focused: bool,
    #[cfg(test)]
    pub(crate) focus_visits: usize,
    #[cfg(test)]
    pub(crate) move_sample_checks: usize,
    #[cfg(test)]
    pub(crate) projection_checks: usize,
    #[cfg(test)]
    pub(crate) pointer_index_checks: usize,
    #[cfg(test)]
    pub(crate) move_seed: Option<MoveSeed>,
}

/// Seeded failures of pending-move accounting.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MoveSeed {
    /// A return move finding no slot is refused, not put in place of its
    /// contact's latest.
    RefuseFullReturn,
    /// A batch counts no slot its merging contacts free.
    NoMergeCredit,
    /// A batch gives slots in its own order, so a move keeping its contact's
    /// latest can take the slot a first move needs.
    BatchOrder,
}

pub(crate) struct ClaimedInputs {
    queue: InputQueue,
    moves: Option<Arc<Moves>>,
}

impl ClaimedInputs {
    pub(crate) fn collect(
        self,
        #[cfg(test)] visits: &std::sync::atomic::AtomicUsize,
    ) -> VecDeque<Input> {
        let mut batch = VecDeque::with_capacity(
            self.queue.len + self.moves.as_ref().map_or(0, |moves| moves.len),
        );
        let records = self
            .moves
            .iter()
            .flat_map(|moves| moves.newest_first())
            .chain(self.queue.newest_first());
        #[cfg(test)]
        let records = count_visits(records, visits);
        for input in records {
            batch.push_front(input);
        }
        batch
    }
}

#[cfg(test)]
fn count_visits<'a>(
    records: impl Iterator<Item = Input> + 'a,
    visits: &'a std::sync::atomic::AtomicUsize,
) -> impl Iterator<Item = Input> + 'a {
    records.inspect(move |_| {
        visits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    })
}

pub(crate) enum Posted {
    Refused,
    CanceledPrevious,
    Repeat,
    Queued,
}

impl Inputs {
    // Reserve releases for held contacts and keep ordinary input below the
    // focus-loss place.
    fn room(&self, slots: usize) -> bool {
        slots <= self.spare()
    }

    fn spare(&self) -> usize {
        INPUT_CAPACITY
            .saturating_sub(self.len() + self.held_pointers + self.keys.len() + self.pads.count())
    }

    /// Fits a move that would take a slot into `spare`. A move that would keep
    /// its contact's latest as the farthest and finds no slot replaces that
    /// latest instead, so the latest is never lost; a contact's first pending
    /// move without one is refused.
    fn fit(&self, slot: Slot, spare: &mut usize) -> Option<Slot> {
        if !matches!(slot, Slot::First | Slot::Keep) {
            return Some(slot);
        }
        if *spare != 0 {
            *spare -= 1;
            return Some(slot);
        }
        #[cfg(test)]
        if self.move_seed == Some(MoveSeed::RefuseFullReturn) {
            return None;
        }
        (slot == Slot::Keep).then_some(Slot::Replace)
    }

    fn take_moves(&mut self) -> Option<Arc<Moves>> {
        (self.moves.len != 0).then(|| std::mem::take(&mut self.moves))
    }

    fn push(&mut self, input: Input) {
        // Seal the move run at this boundary. Only a successful claim walks it.
        let moves = self.take_moves();
        self.queue.push(input, moves);
    }

    pub(crate) fn focus(&mut self, focused: bool, at_ns: u64, wall_ns: u64) -> bool {
        #[cfg(test)]
        {
            self.focus_visits += 1;
        }
        if focused != self.focused {
            if focused && self.len() >= INPUT_CAPACITY {
                return false;
            }
            debug_assert!(self.len() <= INPUT_CAPACITY);
            self.focused = focused;
            let input = Input::Focus {
                focused,
                at_ns,
                wall_ns,
            };
            if self.len() == INPUT_CAPACITY {
                self.overflow_loss = Some(input);
            } else {
                self.push(input);
            }
            if !focused {
                self.pointers = [None; POINTER_IDS];
                self.held_pointers = 0;
                self.keys = Arc::default();
                self.pads = PadReservations::default();
            }
        }
        true
    }

    fn cancel_pointers(&mut self, at_ns: u64) {
        self.pointers = [None; POINTER_IDS];
        self.held_pointers = 0;
        self.push(Input::Cancel { at_ns });
    }

    pub(crate) fn post(&mut self, input: Input, fresh: bool) -> Posted {
        use Posted::*;
        if !self.focused {
            return Refused;
        }
        match input {
            Input::Pointer(sample) => self.post_pointer(sample, Self::held_pointer),
            Input::Key(sample) => self.post_key(sample),
            Input::PadButton(mut sample) => {
                if !self.pads.admit(input, self.spare()) {
                    return Refused;
                }
                // The world sorts by stamp. A replacement's first samples
                // may predate the callback that freed its device ID.
                sample.at_ns = sample.at_ns.max(self.last_removal_ns);
                self.push(Input::PadButton(sample));
                Queued
            }
            Input::PadAxis(mut sample) => {
                if !self.pads.admit(input, self.spare()) {
                    return Refused;
                }
                sample.at_ns = sample.at_ns.max(self.last_removal_ns);
                self.push(Input::PadAxis(sample));
                Queued
            }
            Input::PadRemoved { device, at_ns } if self.pads.remove(device) => {
                self.last_removal_ns = at_ns;
                self.push(input);
                Queued
            }
            Input::Cancel { at_ns } if self.held_pointers != 0 => {
                self.cancel_pointers(at_ns);
                if fresh {
                    CanceledPrevious
                } else {
                    Queued
                }
            }
            _ => Refused,
        }
    }

    pub(crate) fn holds_key(&self, sample: KeySample) -> bool {
        self.focused && self.keys.get(&KeyContact::from(sample)) == Some(&sample.code)
    }

    fn post_key(&mut self, sample: KeySample) -> Posted {
        use Posted::*;
        let contact = KeyContact::from(sample);
        let held = self.keys.get(&contact).copied();
        match sample.phase {
            Phase::Down if held == Some(sample.code) => return Repeat,
            Phase::Down if held.is_none() && sample.repeat_count <= 0 && self.room(2) => {
                Arc::make_mut(&mut self.keys).insert(contact, sample.code);
            }
            Phase::Up | Phase::Cancel if held == Some(sample.code) => {
                Arc::make_mut(&mut self.keys).remove(&contact);
            }
            _ => return Refused,
        }
        self.push(Input::Key(sample));
        Queued
    }

    fn held_pointer(&mut self, id: usize) -> Option<PointerSample> {
        #[cfg(test)]
        {
            self.pointer_index_checks += 1;
        }
        self.pointers[id]
    }

    #[cfg(any(test, target_os = "android"))]
    pub(crate) fn post_moves(&mut self, samples: &[PointerSample], density: Option<f32>) -> Posted {
        if !self.focused {
            return Posted::Refused;
        }
        let mut planned = Vec::with_capacity(samples.len().min(POINTER_IDS));
        let mut seen = 0u32;
        for &sample in samples {
            let sample = PointerSample {
                density: density.unwrap_or(sample.density),
                ..sample
            };
            let Some(id) = self.pointer_id(sample) else {
                continue;
            };
            let bit = 1 << id;
            if seen & bit != 0 {
                continue;
            }
            seen |= bit;
            if self.held_pointer(id).is_none() {
                continue;
            }
            if !self.projectable(sample) {
                return Posted::Refused;
            }
            if let Some(slot) = self.move_slot(id, sample) {
                planned.push((id, sample, slot));
            }
        }
        // Contacts that merge free their slots for the batch's others, and a
        // first move, which has no latest to replace, is given a slot before a
        // move that would keep its contact's latest.
        let merges = planned.iter().filter(|(.., s)| *s == Slot::Merge).count();
        #[cfg(test)]
        let merges = merges * usize::from(self.move_seed != Some(MoveSeed::NoMergeCredit));
        let mut spare = self.spare() + merges;
        let passes: &[Option<bool>] = &[Some(true), Some(false)];
        #[cfg(test)]
        let passes: &[Option<bool>] = match self.move_seed {
            Some(MoveSeed::BatchOrder) => &[None],
            _ => passes,
        };
        for &pass in passes {
            for (_, _, slot) in &mut planned {
                if pass.is_none_or(|first| (*slot == Slot::First) == first) {
                    let Some(fitted) = self.fit(*slot, &mut spare) else {
                        return Posted::Refused;
                    };
                    *slot = fitted;
                }
            }
        }
        if planned.is_empty() {
            return Posted::Refused;
        }
        for (id, sample, slot) in planned {
            self.record_move(id, sample, slot);
        }
        Posted::Queued
    }

    /// Releases each held contact at its own sample when that sample can be
    /// projected, else at its last admitted sample, then every held contact
    /// the event did not carry at its last admitted points. Each release was
    /// reserved when its contact was admitted.
    #[cfg(any(test, target_os = "android"))]
    pub(crate) fn post_cancel(
        &mut self,
        samples: &[PointerSample],
        at_ns: u64,
        density: Option<f32>,
    ) -> Posted {
        if !self.focused || self.held_pointers == 0 {
            return Posted::Refused;
        }
        for &sample in samples {
            let sample = PointerSample {
                phase: Phase::Cancel,
                at_ns,
                density: density.unwrap_or(sample.density),
                primary: false,
                ..sample
            };
            self.post_pointer(sample, Self::held_pointer);
        }
        if self.held_pointers != 0 {
            self.cancel_pointers(at_ns);
        }
        Posted::Queued
    }

    fn pointer_id(&mut self, sample: PointerSample) -> Option<usize> {
        #[cfg(test)]
        {
            self.pointer_index_checks += 1;
        }
        let id = sample.id as usize;
        (id < POINTER_IDS).then_some(id)
    }

    fn projectable(&mut self, sample: PointerSample) -> bool {
        #[cfg(test)]
        {
            self.projection_checks += 1;
        }
        sample.density.is_finite()
            && sample.density > 0.0
            && sample.points().into_iter().all(f32::is_finite)
    }

    // What the move does to the ID's pending moves, or `None` when it adds
    // nothing. One check reads the ID's two slots and its anchor.
    fn move_slot(&mut self, id: usize, sample: PointerSample) -> Option<Slot> {
        #[cfg(test)]
        {
            self.pointer_index_checks += 1;
        }
        let Some(old) = self.moves.slots[0][id] else {
            return Some(Slot::First);
        };
        #[cfg(test)]
        {
            self.move_sample_checks += 1;
        }
        if sample.at_ns < old.sample.at_ns || sample == old.sample {
            return None;
        }
        let farther = |a: &PointerSample, b: &PointerSample| {
            farther_f64(self.anchors[id], a.points_f64(), b.points_f64())
        };
        Some(match self.moves.slots[1][id] {
            None if farther(&old.sample, &sample) => Slot::Keep,
            Some(kept) if !farther(&kept.sample, &sample) => Slot::Merge,
            _ => Slot::Replace,
        })
    }

    fn record_move(&mut self, id: usize, sample: PointerSample, slot: Slot) {
        Arc::make_mut(&mut self.moves).append(id, sample, slot);
        self.pointers[id] = Some(sample);
    }

    fn post_pointer(
        &mut self,
        mut sample: PointerSample,
        lookup: impl FnOnce(&mut Self, usize) -> Option<PointerSample>,
    ) -> Posted {
        use Posted::*;
        sample.primary &= sample.phase == Phase::Down;
        let canceled = sample.primary && self.held_pointers != 0;
        if canceled {
            // The previous gesture already reserved space for its release.
            self.cancel_pointers(sample.at_ns);
        }
        let Some(id) = self.pointer_id(sample) else {
            return if canceled { CanceledPrevious } else { Refused };
        };
        let held = lookup(self, id);
        if !self.projectable(sample) {
            let (Phase::Up | Phase::Cancel, Some(last)) = (sample.phase, held) else {
                return if canceled { CanceledPrevious } else { Refused };
            };
            sample = PointerSample {
                phase: sample.phase,
                at_ns: sample.at_ns,
                primary: false,
                ..last
            };
        }
        match sample.phase {
            Phase::Down if held.is_none() && self.room(2) => {
                self.pointers[id] = Some(sample);
                self.anchors[id] = sample.points_f64();
                self.held_pointers += 1;
            }
            Phase::Up | Phase::Cancel if held.is_some() => {
                self.pointers[id] = None;
                self.held_pointers -= 1;
            }
            Phase::Move if held.is_some() => {
                let mut spare = self.spare();
                let Some(slot) = self
                    .move_slot(id, sample)
                    .and_then(|slot| self.fit(slot, &mut spare))
                else {
                    return Refused;
                };
                self.record_move(id, sample, slot);
                return Queued;
            }
            _ if canceled => return CanceledPrevious,
            _ => return Refused,
        }
        self.push(Input::Pointer(sample));
        Queued
    }

    pub(crate) fn claim(&mut self) -> ClaimedInputs {
        let queue = std::mem::take(&mut self.queue);
        let moves = self.take_moves();
        if let Some(loss) = self.overflow_loss.take() {
            self.queue.push(loss, None);
        }
        ClaimedInputs { queue, moves }
    }

    #[cfg(test)]
    pub(crate) fn extra_settled_drain_pass(&self, visits: &std::sync::atomic::AtomicUsize) {
        for _ in count_visits(self.queue.newest_first(), visits) {}
    }

    #[cfg(test)]
    pub(crate) fn move_visits(&self) -> Arc<std::sync::atomic::AtomicUsize> {
        self.moves.visits.clone()
    }

    #[cfg(test)]
    pub(crate) fn extra_pending_move_drain_pass(&self) {
        for _ in self.moves.newest_first() {}
    }

    pub(crate) fn pending(&self) -> bool {
        self.len() != 0
    }

    pub(crate) fn len(&self) -> usize {
        self.queue.len + self.moves.len + usize::from(self.overflow_loss.is_some())
    }

    #[cfg(test)]
    pub(crate) fn post_with_held_scan(&mut self, input: Input) -> Posted {
        assert!(self.focused);
        let Input::Pointer(sample) = input else {
            unreachable!();
        };
        self.post_pointer(sample, |inputs, id| {
            inputs
                .pointers
                .iter()
                .enumerate()
                .find(|(index, _)| {
                    inputs.pointer_index_checks += 1;
                    *index == id
                })
                .and_then(|(_, held)| *held)
        })
    }

    #[cfg(test)]
    pub(crate) fn settled_copies_since(&self, previous: &Self) -> usize {
        let mut current = self.queue.newest.as_deref().unwrap().previous.as_deref();
        let mut previous = previous.queue.newest.as_deref();
        let mut copies = 0;
        while let (Some(next), Some(old)) = (current, previous) {
            if std::ptr::eq(next, old) {
                break;
            }
            copies += 1;
            current = next.previous.as_deref();
            previous = old.previous.as_deref();
        }
        copies
    }

    #[cfg(test)]
    pub(crate) fn copy_settled_records(&mut self) {
        let records: Vec<_> = self.queue.newest_first().collect();
        let mut queue = InputQueue::default();
        for input in records.into_iter().rev() {
            queue.push(input, None);
        }
        self.queue = queue;
    }

    #[cfg(test)]
    pub(crate) fn queued(&self) -> VecDeque<Input> {
        let mut records: VecDeque<_> = self
            .moves
            .newest_first()
            .chain(self.queue.newest_first())
            .collect();
        records.make_contiguous().reverse();
        records.extend(self.overflow_loss);
        records
    }

    #[cfg(test)]
    pub(crate) fn move_link_slots(&self) -> usize {
        self.moves.link_slots
    }
}
