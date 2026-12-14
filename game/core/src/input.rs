//! Input by player (LLP 1183.000 F5): events stamped with the tick that admits
//! them, and what a tick reads of them.
//!
//! Devices, bindings and gestures are a host's. A world sees actions and axes by
//! name, and pointers in a view's own integer units. Each player/view has one
//! logical pointer at a time; the hub suppresses competing contacts until they end.
//! An opted-in game can also read the two logical contacts of one view.

use crate::data::{DecodeError, Reader, Writer};
use crate::sim::QueuedArgs;
use crate::{Data, Player, Tick};
use exact_game_data::OrderedMap;
use std::cell::RefCell;

mod contacts;
pub(crate) use contacts::Anchors;
pub use contacts::ContactSlot;

/// Where a pointer contact is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum PointerPhase {
    Down,
    Move,
    Up,
    Cancel,
}

/// A ray in the world, quantized: each component in 65,536ths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Ray {
    pub origin: [i32; 3],
    pub direction: [i32; 3],
}

/// A pointer in a view's own units (LLP 1183.000 F3): the same tap is the same
/// bytes at any pixel scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Pointer {
    /// In sixty-fourths of a point.
    pub position: [i32; 2],
    /// The view's size, in sixty-fourths of a point.
    pub view_size: [u32; 2],
    pub view: u32,
    pub phase: PointerPhase,
    /// The ray the view computed, present only when the host supplies one.
    pub ray: Option<Ray>,
}

/// A message sent into the simulation from the app (LLP 1183.000 F8).
#[derive(Clone, Debug, PartialEq, Eq, Data)]
pub struct Inbound {
    #[data(owned)]
    pub topic: String,
    #[data(owned)]
    pub payload: Vec<u8>,
}

impl Inbound {
    /// The value the message carries.
    pub fn value<T: Data>(&self) -> Result<T, DecodeError> {
        crate::data::decode(&self.payload)
    }
}

#[doc(hidden)]
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputFault {
    UnsavedPressBuffer,
    PausePlaysBacklog,
    ArrivalOrderedPresses,
    FoldReportsPress,
    FoldDropsReleases,
    FoldScansQueue,
    PauseReencodes,
    DuplicatePresent,
    UnboundedPresses,
    FoldStreamOrder,
    FoldOwnsContacts,
    ReverseStream,
    HashOmitsHeldMoves,
    AdmissionKeepsHeldMove,
    FrontRemovedArguments,
}

/// What happened.
#[derive(Clone, Debug, PartialEq, Data)]
pub enum InputKind {
    /// An action went down.
    #[data(tag = 0)]
    Pressed(#[data(tag = 0, owned)] String),
    /// An action came up.
    #[data(tag = 1)]
    Released(#[data(tag = 0, owned)] String),
    /// An axis took a value.
    #[data(tag = 2)]
    Axis(#[data(tag = 0, owned)] String, #[data(tag = 1)] [f32; 2]),
    #[data(tag = 3)]
    Pointer(#[data(tag = 0)] Pointer),
    /// The game's arguments changed, to these canonical bytes. `Sim::set_args`
    /// records it; the player is not read.
    #[data(tag = 4)]
    Arguments(#[data(tag = 0, owned)] Vec<u8>),
    /// A message sent into the world; waits during pause for the first tick after.
    #[data(tag = 5)]
    Message(#[data(tag = 0)] Inbound),
    /// Replaces supplied content with a value resolved before this input is queued.
    #[data(tag = 6)]
    Content {
        #[data(tag = 0)]
        resource: u64,
        #[data(tag = 1)]
        digest: u64,
    },
    /// One logical contact of an opted-in view, recorded independently of device identity.
    #[cfg(exact_game_two_contacts)]
    #[data(tag = 7)]
    Contact(#[data(tag = 0)] ContactSlot, #[data(tag = 1)] Pointer),
}

impl InputKind {
    /// A cancellation keeps the pointer's logical identity and last reported coordinates.
    pub fn cancelled_pointer(&self) -> Option<Self> {
        match *self {
            Self::Pointer(mut p) => {
                p.phase = PointerPhase::Cancel;
                Some(Self::Pointer(p))
            }
            #[cfg(exact_game_two_contacts)]
            Self::Contact(slot, mut p) => {
                p.phase = PointerPhase::Cancel;
                Some(Self::Contact(slot, p))
            }
            _ => None,
        }
    }
    /// The sample and its logical slot. A primary-pointer event has no slot.
    pub fn pointer_sample(&self) -> Option<(Option<ContactSlot>, &Pointer)> {
        match self {
            Self::Pointer(sample) => Some((None, sample)),
            #[cfg(exact_game_two_contacts)]
            Self::Contact(slot, sample) => Some((Some(*slot), sample)),
            _ => None,
        }
    }
}

/// One input, admitted at the start of the tick it names.
#[derive(Clone, Debug, PartialEq, Data)]
pub struct InputEvent {
    pub at: Tick,
    pub player: Player,
    pub kind: InputKind,
}

/// What one player holds from tick to tick.
#[derive(Clone, Debug, Default, PartialEq, Data)]
struct Held {
    player: Player,
    /// The actions that are down, sorted.
    #[data(owned)]
    actions: Vec<String>,
    /// Each axis with its last value, sorted by name.
    #[data(owned)]
    axes: Vec<Axis>,
}

#[derive(Clone, Debug, Default, PartialEq, Data)]
struct Axis {
    #[data(owned)]
    name: String,
    value: [f32; 2],
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Data)]
pub(crate) struct Press(Player, #[data(owned)] String, Tick);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
struct ContactState(Player, u32, bool);

/// Press anchor of a held contact in sixty-fourths of a point, kept beside
/// held moves so excursion ranking survives saves, loads, and checkpoints with
/// zero bytes stored while idle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub(crate) struct ContactAnchor(Player, u32, [i32; 2]);

/// The part of input that is saved, hashed and in a checkpoint: what each player
/// holds, buffered presses, and the events not yet admitted.
#[derive(Clone, Debug, Default, PartialEq, Data)]
pub(crate) struct Pending {
    #[data(owned)]
    held: Vec<Held>,
    /// Events for ticks not yet run, in the order they are admitted.
    #[data(owned)]
    queue: Vec<InputEvent>,
    #[data(owned)]
    presses: Vec<Press>,
    #[data(owned)]
    contacts: Vec<ContactState>,
}

impl Pending {
    pub(crate) fn development_pending(&self) -> bool {
        self.queue.iter().any(crate::development::reserved)
    }

    pub(crate) fn delivery_checked(&self) -> Result<(), crate::LoadError> {
        if crate::development::DELIVERY && self.development_pending() {
            return Err(crate::LoadError::Content(crate::development::delivery()));
        }
        Ok(())
    }
    /// The pending input a save holds, followed by held moves and press anchors
    /// only when any exist.
    #[inline(never)]
    pub(crate) fn read(
        bytes: &[u8],
        version: u32,
    ) -> Result<(Self, Vec<InputEvent>, Anchors), DecodeError> {
        let r = &mut Reader::new(bytes);
        let pending = if version == 3 {
            Self {
                held: Vec::decode(r)?,
                queue: Vec::decode(r)?,
                ..Self::default()
            }
        } else {
            Self::decode(r)?
        };
        let moves = match r.is_empty() {
            true => vec![],
            false => Vec::decode(r)?,
        };
        let anchors = Anchors::read(r)?;
        r.finish()?;
        Ok((pending, moves, anchors))
    }

    pub(crate) fn write(&self, moves: &Vec<InputEvent>, anchors: &Anchors, w: &mut Writer) {
        self.encode(w);
        if !moves.is_empty() || !anchors.is_empty() {
            moves.encode(w);
            anchors.write(w);
        }
    }
    /// Checks the live door's temporal, press and anchor limits before installing saved input.
    pub(crate) fn validate(
        &self,
        now: Tick,
        moves: &[InputEvent],
        anchors: &[ContactAnchor],
    ) -> Result<(), DecodeError> {
        let invalid = |what| DecodeError::Invalid { at: 0, what };
        let mut names = Vec::new();
        for press in &self.presses {
            names.push((press.0, press.1.as_str()));
        }
        let mut previous = now;
        for event in &self.queue {
            if event.at < previous {
                return Err(invalid("pending ticks in ascending order, none before the saved tick; queue through Sim::input"));
            }
            previous = event.at;
            if let InputKind::Pressed(name) = &event.kind {
                names.push((event.player, name.as_str()));
            }
        }
        crate::data::shared_sort_by(&mut names, Ord::cmp);
        names.dedup();
        let mut count = 0;
        let mut player = None;
        for (next, _) in names {
            if player != Some(next) {
                count = 0;
                player = Some(next);
            }
            count += 1;
            if count > PlayerInput::MAX_ACTIONS {
                return Err(invalid("at most 256 buffered or queued actions per player; consume or reduce pending presses"));
            }
        }
        if moves.iter().any(|e| {
            e.at < now
                || !e
                    .kind
                    .pointer_sample()
                    .is_some_and(|(_, p)| p.phase == PointerPhase::Move)
        }) {
            return Err(invalid(
                "held pointer moves for an unrun tick; queue other input through Sim::input",
            ));
        }
        if !anchors.is_empty() {
            let mut held: Vec<_> = self.contacts.iter().map(|c| (c.0, c.1)).collect();
            crate::data::shared_sort_by(&mut held, Ord::cmp);
            let mut seen = Vec::with_capacity(anchors.len());
            for anchor in anchors {
                let key = (anchor.0, anchor.1);
                if held.binary_search(&key).is_err() {
                    return Err(invalid(
                        "press anchor for a contact that is not held; queue pointer input through Sim::input",
                    ));
                }
                seen.push(key);
            }
            crate::data::shared_sort_by(&mut seen, Ord::cmp);
            if seen.windows(2).any(|w| w[0] == w[1]) {
                return Err(invalid(
                    "duplicate press anchor for one contact; queue pointer input through Sim::input",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn hash_encode(&self, w: &mut Writer) {
        self.held.encode(w);
        self.queue.encode(w);
        if !self.presses.is_empty() || !self.contacts.is_empty() {
            self.presses.encode(w);
            self.contacts.encode(w);
        }
    }

    pub(crate) fn content(&self) -> impl Iterator<Item = (Tick, u64, u64)> + '_ {
        self.queue.iter().filter_map(|e| match e.kind {
            InputKind::Content { resource, digest } => Some((e.at, resource, digest)),
            _ => None,
        })
    }
    pub(crate) fn migrate_content(&mut self, steps: &[crate::data::Migration]) {
        self.queue.retain_mut(|event| {
            if let InputKind::Content { resource, .. } = &mut event.kind {
                for step in steps {
                    if step.source() == *resource && !step.is_typed() {
                        let Some(id) = step.destination() else {
                            return false;
                        };
                        *resource = id;
                    }
                }
            }
            true
        });
    }
    pub(crate) fn argument_ticks(&self) -> impl Iterator<Item = Tick> + '_ {
        self.queue
            .iter()
            .filter(|e| matches!(e.kind, InputKind::Arguments(_)))
            .map(|e| e.at)
    }

    /// The canonical bytes of each queued change of arguments.
    pub(crate) fn arguments(&mut self) -> impl Iterator<Item = &mut Vec<u8>> {
        self.queue
            .iter_mut()
            .filter_map(|event| match &mut event.kind {
                InputKind::Arguments(bytes) => Some(bytes),
                _ => None,
            })
    }
}

impl crate::Sim {
    /// Whether input waits for a tick, including a contact's held move. This reads
    /// the queues in constant work; held actions alone do not request another tick.
    pub fn input_waits(&self) -> bool {
        !self.input.pending.queue.is_empty() || !self.input.moves.is_empty()
    }

    /// Each contact's held pointer moves for the next tick, which a host holds here until
    /// a tick runs and then queues (LLP 1183.008.000 W2). It is pending state of the world:
    /// a save, a checkpoint and a fork hold it, and a load or a restore gives it back,
    /// still held. No tick admits what is here. The hash covers these moves in player
    /// and view order; an admitted pointer consumes its held slot for the same tick.
    pub fn held_moves(&mut self) -> &mut Vec<InputEvent> {
        &mut self.input.moves
    }

    /// Press anchor of `(player, view)` at the simulation's next tick: starts from
    /// contacts already admitted on earlier ticks and applies any `Down`, `Up` or
    /// `Cancel` queued for `self.tick()`, ignoring events queued for later ticks.
    pub fn contact_anchor(&self, player: Player, view: u32) -> Option<[i32; 2]> {
        self.pointer_anchor(player, view, None)
    }

    /// The press position of this logical contact after input queued for the next tick.
    pub fn slot_anchor(&self, player: Player, view: u32, slot: ContactSlot) -> Option<[i32; 2]> {
        self.pointer_anchor(player, view, Some(slot))
    }

    fn pointer_anchor(
        &self,
        player: Player,
        view: u32,
        slot: Option<ContactSlot>,
    ) -> Option<[i32; 2]> {
        let mut anchor = match slot {
            Some(slot) => self.input.anchors.slot_anchor(player, view, slot),
            None => self
                .input
                .anchors
                .primary
                .iter()
                .find(|a| a.0 == player && a.1 == view)
                .map(|a| a.2),
        };
        let now = self.tick();
        for event in &self.input.pending.queue {
            if event.at != now || event.player != player {
                continue;
            }
            if let Some((sample_slot, p)) = event.kind.pointer_sample() {
                if p.view == view && sample_slot == slot {
                    match p.phase {
                        PointerPhase::Down => anchor = Some(p.position),
                        PointerPhase::Up | PointerPhase::Cancel => anchor = None,
                        PointerPhase::Move => {}
                    }
                }
            }
        }
        anchor
    }

    /// Logical contacts still down after input already queued for this tick. Focus loss
    /// queues one cancellation for each, through the same door as physical releases.
    #[cfg(exact_game_two_contacts)]
    pub fn contact_cancellations(&self) -> Vec<InputEvent> {
        let mut active = Anchors {
            slots: self.input.anchors.slots.clone(),
            ..Default::default()
        };
        let queued = self
            .input
            .pending
            .queue
            .iter()
            .take_while(|e| e.at <= self.tick());
        for event in queued
            .chain(&self.input.moves)
            .filter(|event| event.at == self.tick())
        {
            if let InputKind::Contact(slot, p) = event.kind {
                active.admit(event.player, slot, p, true);
            }
        }
        active
            .slots
            .into_iter()
            .map(|held| {
                let mut pointer = held.pointer;
                pointer.phase = PointerPhase::Cancel;
                InputEvent {
                    at: self.tick(),
                    player: held.player,
                    kind: InputKind::Contact(held.slot, pointer),
                }
            })
            .collect()
    }

    /// What input holds between ticks, as the events that make it, stamped with the
    /// next tick: each player's actions down (`Pressed`) and axes at their values
    /// (`Axis`), each contact (`Pointer`, `Down` in its view, at no position), then
    /// the events not yet admitted, in the order they will be. For a host that
    /// reconciles its devices with a restored world; a tick cannot reach it.
    pub fn holding(&self) -> Vec<InputEvent> {
        let (pending, at) = (&self.input.pending, self.tick());
        let mut out = vec![];
        let mut push = |player, kind| out.push(InputEvent { at, player, kind });
        for held in &pending.held {
            for action in &held.actions {
                push(held.player, InputKind::Pressed(action.clone()));
            }
            for axis in &held.axes {
                push(held.player, InputKind::Axis(axis.name.clone(), axis.value));
            }
        }
        for &ContactState(player, view, _) in &pending.contacts {
            let pointer = Pointer {
                position: [0; 2],
                view_size: [0; 2],
                view,
                phase: PointerPhase::Down,
                ray: None,
            };
            push(player, InputKind::Pointer(pointer));
        }
        #[cfg(exact_game_two_contacts)]
        for held in &self.input.anchors.slots {
            push(
                held.player,
                InputKind::Contact(
                    held.slot,
                    Pointer {
                        phase: PointerPhase::Down,
                        ..held.pointer
                    },
                ),
            );
        }
        out.extend(pending.queue.iter().cloned());
        out
    }
}

/// Input as a tick reads it. What was pressed or released in one tick is that
/// tick's alone, and is never saved. Within one player's action, axis or pointer
/// view, events apply in host queue order: press then release is not held;
/// release then press is held. Streams are independent of one another.
#[derive(Clone, Default)]
pub struct Input {
    pub(crate) pending: Pending,
    /// Each contact's held moves for the next tick, which its host holds ([`Sim::held_moves`]).
    pub(crate) moves: Vec<InputEvent>,
    /// Press anchors of admitted contacts still held, empty while idle.
    pub(crate) anchors: Anchors,
    tick: Tick,
    pressed: Vec<Edge>,
    /// How this tick read each action that was pressed and released before it:
    /// with `held`, at a line, or with `pressed` ([`Input::held_only`]).
    #[cfg(debug_assertions)]
    taps: std::cell::RefCell<Vec<(Edge, Option<At>)>>,
    released: Vec<Edge>,
    pointers: Vec<Contact>,
    #[cfg(exact_game_two_contacts)]
    contact_events: Vec<(Player, ContactSlot, Pointer)>,
    messages: Vec<Inbound>,
    consumed: RefCell<Vec<Edge>>,
    /// Reused by event ordering after its largest tick.
    sort: crate::data::SortScratch,
    #[cfg(debug_assertions)]
    pub(crate) volatile: Option<Vec<Press>>,
    #[cfg(debug_assertions)]
    pub(crate) fault: Option<InputFault>,
    #[cfg(debug_assertions)]
    pub(crate) fold_visits: usize,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Input")
            .field("held", &self.pending.held)
            .field("tick", &self.tick)
            .field("buffered", &self.pending.presses)
            .field("consumed", &self.consumed.borrow())
            .field("messages", &self.messages)
            .field("pressed", &self.pressed)
            .field("released", &self.released)
            .field("pointers", &self.pointers)
            .finish()
    }
}

macro_rules! visits {
    ($input:ident, $n:expr) => {
        #[cfg(debug_assertions)]
        {
            $input.fold_visits += $n;
        }
    };
}
type Edge = (Player, String);

#[derive(Clone, Debug)]
struct Contact {
    player: Player,
    pointer: Pointer,
}

impl Input {
    /// Input with nothing pressed or released yet, over what a checkpoint holds.
    pub(crate) fn resume(pending: Pending) -> Input {
        Input {
            pending,
            ..Input::default()
        }
    }

    fn presses_mut(&mut self) -> &mut Vec<Press> {
        #[cfg(debug_assertions)]
        if let Some(v) = &mut self.volatile {
            return v;
        }
        &mut self.pending.presses
    }

    pub(crate) fn hash_moves(&self, hash: &mut crate::data::Hasher, scratch: &mut Writer) {
        #[cfg(debug_assertions)]
        let omit_moves = self.fault == Some(InputFault::HashOmitsHeldMoves);
        #[cfg(not(debug_assertions))]
        let omit_moves = false;
        if !omit_moves && !self.moves.is_empty() {
            let key = |e: &InputEvent| {
                let (slot, pointer) = e
                    .kind
                    .pointer_sample()
                    .expect("held moves belong to pointers");
                (e.player, pointer.view, slot)
            };
            let mut moves: Vec<_> = self.moves.iter().collect();
            crate::data::shared_sort_by(&mut moves, |a, b| key(a).cmp(&key(b)));
            scratch.clear();
            scratch.len(moves.len());
            for event in moves {
                event.encode(scratch);
            }
            hash.bytes(scratch.as_bytes());
        }
        if !self.anchors.primary.is_empty() {
            let mut anchors: Vec<_> = self.anchors.primary.iter().collect();
            crate::data::shared_sort_by(&mut anchors, |a, b| (a.0, a.1).cmp(&(b.0, b.1)));
            scratch.clear();
            scratch.u8(1);
            scratch.len(anchors.len());
            for anchor in anchors {
                anchor.encode(scratch);
            }
            hash.bytes(scratch.as_bytes());
        }
        #[cfg(exact_game_two_contacts)]
        if !self.anchors.slots.is_empty() {
            scratch.clear();
            scratch.u8(2);
            self.anchors.slots.encode(scratch);
            hash.bytes(scratch.as_bytes());
        }
    }

    /// Queues an event behind the ones for its tick and before any for a later
    /// one. Returns how many changes of arguments are queued before it.
    pub(crate) fn push(&mut self, event: InputEvent) -> usize {
        let consumes = true;
        #[cfg(debug_assertions)]
        let consumes = consumes && self.fault != Some(InputFault::AdmissionKeepsHeldMove);
        if consumes && !self.moves.is_empty() {
            if let Some((slot, pointer)) = event.kind.pointer_sample() {
                self.moves.retain(|held| {
                    held.at != event.at
                        || held.player != event.player
                        || !held.kind.pointer_sample().is_some_and(|(held_slot, p)| {
                            p.view == pointer.view && held_slot == slot
                        })
                });
            }
        }
        let queue = &mut self.pending.queue;
        let at = queue.partition_point(|queued| queued.at <= event.at);
        let arguments = |queued: &&InputEvent| matches!(queued.kind, InputKind::Arguments(_));
        let before = queue[..at].iter().filter(arguments).count();
        queue.insert(at, event);
        before
    }

    pub(crate) fn check_press(&self, e: &InputEvent) -> Result<(), crate::sim::Refused> {
        #[cfg(debug_assertions)]
        if self.fault == Some(InputFault::UnboundedPresses) {
            return Ok(());
        }
        let InputKind::Pressed(name) = &e.kind else {
            return Ok(());
        };
        let pending = &self.pending;
        let buffered = pending
            .presses
            .iter()
            .filter(|p| p.0 == e.player)
            .map(|p| &p.1);
        let queued = pending.queue.iter().filter_map(|q| match &q.kind {
            InputKind::Pressed(n) if q.player == e.player => Some(n),
            _ => None,
        });
        let mut names: Vec<_> = buffered.chain(queued).collect();
        crate::data::shared_sort_by(&mut names, Ord::cmp);
        names.dedup();
        if !names.contains(&name) && names.len() >= PlayerInput::MAX_ACTIONS {
            return Err(crate::sim::Refused::PressLimit {
                player: e.player,
                action: name.clone(),
            });
        }
        Ok(())
    }

    /// Forgets the queued events (a seeded fault).
    pub(crate) fn forget(&mut self) {
        self.pending.queue.clear();
    }

    fn held(&mut self, player: Player) -> &mut Held {
        let held = &mut self.pending.held;
        let at = match held.binary_search_by_key(&player, |h| {
            visits!(self, 1);
            h.player
        }) {
            Ok(at) => at,
            Err(at) => {
                visits!(self, held.len() - at);
                held.insert(
                    at,
                    Held {
                        player,
                        ..Held::default()
                    },
                );
                at
            }
        };
        &mut held[at]
    }

    /// Admits due events after clearing edges; paused intervals have no new presses.
    /// Preserves queue order within streams, ordering them by player/name/view.
    /// Counts sort comparisons, map operations, scans and retained queue moves.
    pub(crate) fn admit(
        &mut self,
        tick: Tick,
        fold: bool,
        queued: &mut Vec<QueuedArgs>,
    ) -> Option<QueuedArgs> {
        let mut arguments = None;
        let mut admitted = 0;
        self.tick = tick;
        visits!(
            self,
            self.pressed.len()
                + self.released.len()
                + self.pointers.len()
                + self.messages.len()
                + self.consumed.get_mut().len()
        );
        self.pressed.clear();
        self.released.clear();
        self.pointers.clear();
        #[cfg(exact_game_two_contacts)]
        self.contact_events.clear();
        self.messages.clear();
        self.consumed.get_mut().clear();
        let max = PlayerInput::MAX_WINDOW as u64;
        visits!(self, self.presses_mut().len());
        self.presses_mut()
            .retain(|p| p.2 .0 <= tick.0 && tick.0 - p.2 .0 <= max);
        let due = self.pending.queue.partition_point(|queued| {
            visits!(self, 1);
            queued.at <= tick
        });
        // Folded actions grow with players and authored action names.
        let mut before = OrderedMap::new();
        if fold {
            for held in &mut self.pending.held {
                visits!(self, 1);
                for name in std::mem::take(&mut held.actions) {
                    visits!(self, 2);
                    before.insert((held.player, name), (true, true));
                }
            }
        }
        #[cfg(debug_assertions)]
        if fold && self.fault == Some(InputFault::FoldScansQueue) {
            for _ in 0..due {
                for _ in &self.pending.queue {
                    self.fold_visits += 1;
                }
            }
        }
        visits!(self, usize::from(due > 0) * self.pending.queue.len());
        let mut events: Vec<_> = self.pending.queue.drain(..due).collect();
        #[cfg(debug_assertions)]
        if self.fault == Some(InputFault::ReverseStream) {
            events.reverse();
        }
        let ordered = fold;
        #[cfg(debug_assertions)]
        let ordered = ordered && self.fault != Some(InputFault::FoldStreamOrder);
        if ordered {
            fn key(e: &InputEvent) -> (Player, &str, u8, u32) {
                match &e.kind {
                    InputKind::Pressed(n) | InputKind::Released(n) => (e.player, n, 0, 0),
                    InputKind::Axis(n, _) => (e.player, n, 1, 0),
                    InputKind::Pointer(p) => (e.player, "", 2, p.view),
                    #[cfg(exact_game_two_contacts)]
                    InputKind::Contact(slot, p) => (e.player, "", 6 + *slot as u8, p.view),
                    InputKind::Message(_) => (Player(0), "", 3, 0),
                    InputKind::Arguments(_) => (Player(0), "", 4, 0),
                    InputKind::Content { .. } => (Player(0), "", 5, 0),
                }
            }
            let mut sort = std::mem::take(&mut self.sort);
            crate::data::shared_sort_by_with(&mut events, &mut sort, |a, b| {
                visits!(self, 1);
                key(a).cmp(&key(b))
            });
            self.sort = sort;
        }
        for InputEvent { player, kind, .. } in events {
            visits!(self, 1);
            if fold {
                if let InputKind::Pressed(n) | InputKind::Released(n) = &kind {
                    #[cfg(debug_assertions)]
                    if matches!(kind, InputKind::Released(_))
                        && self.fault == Some(InputFault::FoldDropsReleases)
                    {
                        continue;
                    }
                    visits!(self, 1);
                    let key = (player, n.clone());
                    if before.get(&key).is_none() {
                        before.insert(key.clone(), (false, false));
                    }
                    let state = before.get_mut(&key).expect("the input state just inserted");
                    state.1 = matches!(kind, InputKind::Pressed(_));
                    self.held(player);
                    #[cfg(debug_assertions)]
                    if self.fault == Some(InputFault::FoldReportsPress) {
                        self.pressed.push((player, n.clone()));
                    }
                    continue;
                }
            }
            match kind {
                InputKind::Pressed(action) => {
                    let actions = &mut self.held(player).actions;
                    if let Err(at) = actions.binary_search(&action) {
                        actions.insert(at, action.clone());
                    }
                    #[cfg(debug_assertions)]
                    let unsorted = self.fault == Some(InputFault::ArrivalOrderedPresses);
                    #[cfg(not(debug_assertions))]
                    let unsorted = false;
                    let ps = self.presses_mut();
                    ps.retain(|p| p.0 != player || p.1 != action);
                    let at = if unsorted {
                        ps.len()
                    } else {
                        ps.partition_point(|p| (p.0, &p.1) < (player, &action))
                    };
                    ps.insert(at, Press(player, action.clone(), tick));
                    self.pressed.push((player, action));
                }
                InputKind::Released(action) => {
                    self.held(player).actions.retain(|held| *held != action);
                    self.released.push((player, action));
                }
                InputKind::Axis(name, value) => {
                    let axes = &mut self.held(player).axes;
                    let mut _work = 0;
                    match axes.binary_search_by(|axis| {
                        #[cfg(debug_assertions)]
                        {
                            _work += 1;
                        }
                        axis.name.cmp(&name)
                    }) {
                        Ok(at) => axes[at].value = value,
                        Err(at) => {
                            #[cfg(debug_assertions)]
                            {
                                _work += axes.len() - at;
                            }
                            axes.insert(at, Axis { name, value });
                        }
                    }
                    visits!(self, _work);
                }
                #[cfg(exact_game_two_contacts)]
                InputKind::Contact(slot, pointer) => {
                    if self.anchors.admit(player, slot, pointer, !fold) {
                        self.contact_events.push((player, slot, pointer));
                    }
                }
                InputKind::Pointer(pointer) => {
                    let contacts = &mut self.pending.contacts;
                    let owned = !fold;
                    #[cfg(debug_assertions)]
                    let owned = owned || self.fault == Some(InputFault::FoldOwnsContacts);
                    let at = match contacts.binary_search_by_key(&(player, pointer.view), |c| {
                        visits!(self, 1);
                        (c.0, c.1)
                    }) {
                        Ok(at) => at,
                        Err(at) if pointer.phase == PointerPhase::Down => {
                            visits!(self, contacts.len() - at);
                            contacts.insert(at, ContactState(player, pointer.view, owned));
                            at
                        }
                        Err(_) => continue,
                    };
                    if contacts[at].2 {
                        self.pointers.push(Contact { player, pointer });
                    }
                    if pointer.phase == PointerPhase::Down {
                        if let Some(a) = self
                            .anchors
                            .primary
                            .iter_mut()
                            .find(|a| a.0 == player && a.1 == pointer.view)
                        {
                            a.2 = pointer.position;
                        } else {
                            self.anchors.primary.push(ContactAnchor(
                                player,
                                pointer.view,
                                pointer.position,
                            ));
                        }
                    }
                    if matches!(pointer.phase, PointerPhase::Up | PointerPhase::Cancel) {
                        visits!(self, contacts.len() - at - 1);
                        contacts.remove(at);
                        self.anchors
                            .primary
                            .retain(|a| a.0 != player || a.1 != pointer.view);
                        if self.anchors.primary.is_empty() {
                            self.anchors.primary = Vec::new();
                        }
                    }
                }
                InputKind::Arguments(_) => {
                    #[cfg(debug_assertions)]
                    if self.fault == Some(InputFault::FrontRemovedArguments) {
                        visits!(self, queued.len());
                        arguments = (!queued.is_empty()).then(|| queued.remove(0)).or(arguments);
                        continue;
                    }
                    admitted += 1;
                }
                InputKind::Message(inbound) => self.messages.push(inbound),
                InputKind::Content { .. } => {}
            }
        }
        // The admitted changes are the argument queue's prefix, in its order: the
        // changes still to come are copied out once, and the last admitted is kept.
        let admitted = admitted.min(queued.len());
        if admitted > 0 {
            visits!(self, queued.len());
            let later = queued.split_off(admitted);
            arguments = std::mem::replace(queued, later).pop();
        }
        for ((player, action), (was, now)) in before.iter() {
            visits!(self, 1);
            if *now {
                self.held(*player).actions.push(action.clone());
            }
            if *was && !*now {
                self.released.push((*player, action.clone()));
            }
        }
        arguments
    }

    /// Commits buffered presses consumed during the tick into saved state.
    pub(crate) fn finish_tick(&mut self) {
        let done = std::mem::take(self.consumed.get_mut());
        self.presses_mut()
            .retain(|p| !done.iter().any(|e| e.0 == p.0 && e.1 == p.1));
    }

    /// Messages sent into the world that this tick admits, in arrival order.
    pub fn messages(&self) -> &[Inbound] {
        &self.messages
    }

    /// One player's input in this tick.
    pub fn player(&self, player: Player) -> PlayerInput<'_> {
        PlayerInput {
            input: self,
            player,
        }
    }
}

/// One player's input, as a tick reads it.
#[derive(Clone, Copy)]
pub struct PlayerInput<'a> {
    input: &'a Input,
    player: Player,
}

impl<'a> PlayerInput<'a> {
    /// The largest window accepted by [`PlayerInput::pressed_within`], in ticks.
    pub const MAX_WINDOW: u32 = 60;
    /// At most 256 distinct actions per player may be queued or buffered.
    pub const MAX_ACTIONS: usize = 256;

    fn edge(&self, edges: &[Edge], action: &str) -> bool {
        edges
            .iter()
            .any(|edge| edge.0 == self.player && edge.1 == action)
    }

    fn state(&self) -> Option<&'a Held> {
        self.input
            .pending
            .held
            .iter()
            .find(|held| held.player == self.player)
    }

    /// Whether the action went down in this tick. A press and its release between
    /// two ticks read as pressed and released in one tick, with `held` false.
    pub fn pressed(&self, action: &str) -> bool {
        #[cfg(debug_assertions)]
        self.input.tapped(self.player, action, None);
        self.edge(&self.input.pressed, action)
    }

    /// True if `action` was pressed in this tick or the `ticks` before it and not consumed.
    pub fn pressed_within(&self, action: &str, ticks: u32) -> bool {
        let max = Self::MAX_WINDOW;
        assert!(ticks <= max, "window {ticks} exceeds {max}");
        let (now, pl, w) = (self.input.tick.0, self.player, ticks as u64);
        let ps = &self.input.pending.presses;
        #[cfg(debug_assertions)]
        let ps = self.input.volatile.as_ref().unwrap_or(ps);
        let hit = |p: &Press| p.0 == pl && p.1 == action && p.2 .0 <= now && now - p.2 .0 <= w;
        !self.edge(&self.input.consumed.borrow(), action) && ps.iter().any(hit)
    }

    /// Marks the action's last buffered press as used.
    pub fn consume(&self, action: &str) {
        let mut c = self.input.consumed.borrow_mut();
        if !self.edge(&c, action) {
            c.push((self.player, action.into()));
        }
    }

    /// Whether the action came up in this tick.
    pub fn released(&self, action: &str) -> bool {
        self.edge(&self.input.released, action)
    }

    /// Whether the action is down now.
    #[track_caller]
    pub fn held(&self, action: &str) -> bool {
        #[cfg(debug_assertions)]
        self.input
            .tapped(self.player, action, Some(std::panic::Location::caller()));
        self.state()
            .is_some_and(|held| held.actions.iter().any(|a| a == action))
    }

    /// An axis's last value, or zero when it never had one.
    pub fn axis(&self, name: &str) -> [f32; 2] {
        let axes = self.state().map(|held| &held.axes[..]).unwrap_or_default();
        axes.iter()
            .find(|axis| axis.name == name)
            .map_or([0.0; 2], |axis| axis.value)
    }

    /// The player's pointer events of this tick, in order.
    pub fn pointers(&self) -> impl Iterator<Item = &'a Pointer> + 'a {
        let player = self.player;
        self.input
            .pointers
            .iter()
            .filter(move |c| c.player == player)
            .map(|c| &c.pointer)
    }

    /// Logical contacts admitted by an opted-in world, in the order delivered to this tick.
    pub fn contacts(&self) -> impl Iterator<Item = (ContactSlot, &'a Pointer)> + 'a {
        #[cfg(exact_game_two_contacts)]
        {
            let player = self.player;
            self.input
                .contact_events
                .iter()
                .filter(move |c| c.0 == player)
                .map(|c| (c.1, &c.2))
        }
        #[cfg(not(exact_game_two_contacts))]
        std::iter::empty()
    }
}

/// Where a tick read an action.
#[cfg(debug_assertions)]
type At = &'static std::panic::Location<'static>;

#[cfg(debug_assertions)]
impl Pending {
    /// The events not yet admitted, in the order they will be.
    pub(crate) fn queued(&self) -> impl Iterator<Item = &InputEvent> {
        self.queue.iter()
    }
}

#[cfg(debug_assertions)]
impl Input {
    /// Notes how a tick read an action whose press and release were both
    /// admitted as the tick began, and which is therefore up in it.
    fn tapped(&self, player: Player, action: &str, held_at: Option<At>) {
        let edge = |edges: &[Edge]| {
            let same = |e: &Edge| e.0 == player && e.1 == action;
            edges.iter().any(same)
        };
        let down = |held: &Held| held.player == player && held.actions.iter().any(|a| a == action);
        if edge(&self.pressed) && edge(&self.released) && !self.pending.held.iter().any(down) {
            let action = action.to_owned();
            self.taps.borrow_mut().push(((player, action), held_at));
        }
    }

    /// The taps the tick read with `held` and never with `pressed`: each with
    /// its player, its action and the line of the first `held` that read it.
    /// What the tick read is forgotten.
    pub(crate) fn held_only(&mut self) -> Vec<(Player, String, At)> {
        let taps = std::mem::take(self.taps.get_mut());
        let same = |a: &Edge, b: &Edge| a == b;
        let mut found: Vec<(Player, String, At)> = Vec::new();
        for (tap, at) in &taps {
            let pressed = taps
                .iter()
                .any(|(read, at)| at.is_none() && same(read, tap));
            let listed = |(player, action, site): &(Player, String, At)| {
                *player == tap.0 && *action == tap.1 && Some(*site) == *at
            };
            if let Some(at) = at.filter(|_| !pressed && !found.iter().any(listed)) {
                found.push((tap.0, tap.1.clone(), at));
            }
        }
        found
    }
}

#[cfg(all(test, debug_assertions))]
mod tools_tests {
    use super::*;
    fn stable_debug(expose_history: bool) -> bool {
        let mut input = Input::default();
        input.pressed.push((Player(0), "tap".into()));
        input.released = input.pressed.clone();
        let show = |input: &Input| {
            if expose_history {
                format!("{input:?}, taps: {:?}", input.taps)
            } else {
                format!("{input:?}")
            }
        };
        let before = show(&input);
        input.player(Player(0)).held("tap");
        before == show(&input)
    }
    #[test]
    fn debug_ignores_read_history_and_refuses_a_formatter_that_includes_it() {
        assert!(stable_debug(false));
        assert!(!stable_debug(true));
    }
    #[test]
    fn debug_shows_admitted_input_and_ignores_queues_and_fold_bookkeeping() {
        let mut input = Input::default();
        let mut before = format!("{input:?}");
        input.tick = Tick(3);
        input
            .pending
            .presses
            .push(Press(Player(0), "buffered".into(), Tick(2)));
        input.messages.push(Inbound {
            topic: "admitted".into(),
            payload: vec![7],
        });
        let shown = format!("{input:?}");
        assert_ne!(shown, before);
        assert!(shown.contains("buffered") && shown.contains("admitted"));
        before = shown;
        input.player(Player(0)).consume("buffered");
        assert_ne!(format!("{input:?}"), before);
        before = format!("{input:?}");
        input.push(InputEvent {
            at: Tick(9),
            player: Player(0),
            kind: InputKind::Message(Inbound {
                topic: "future".into(),
                payload: vec![8],
            }),
        });
        input.fold_visits = 123;
        input.fault = Some(InputFault::FoldScansQueue);
        input
            .pending
            .contacts
            .push(ContactState(Player(0), 4, true));
        assert_eq!(format!("{input:?}"), before);
        assert!(!before.contains("future"));
    }
    #[test]
    fn pending_validate_rejects_orphan_and_duplicate_anchors_and_accepts_omitted() {
        let mut pending = Pending::default();
        pending.contacts.push(ContactState(Player(0), 2, true));
        // Older saves omit anchors even when contacts are held.
        assert!(pending.validate(Tick(1), &[], &[]).is_ok());
        assert!(pending
            .validate(Tick(1), &[], &[ContactAnchor(Player(0), 2, [10, 0])])
            .is_ok());
        // Orphan anchor (no matching held contact) is refused.
        assert!(pending
            .validate(Tick(1), &[], &[ContactAnchor(Player(0), 9, [10, 0])])
            .is_err());
        // Duplicate anchors for the same (player, view) are refused.
        assert!(pending
            .validate(
                Tick(1),
                &[],
                &[
                    ContactAnchor(Player(0), 2, [10, 0]),
                    ContactAnchor(Player(0), 2, [20, 0]),
                ],
            )
            .is_err());
    }
}
