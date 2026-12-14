//! Android `AMotionEvent` & `AKeyEvent` normalization with active-pointer-ID
//! tracking across `ACTION_POINTER_UP`, pre-admission move coalescing,
//! multi-hold capacity reservation, and derived focus tracking (LLP 1183.014 N6).

use crate::keys::android_keycode_to_physical;
use exact_android_shell::{strays_farther, Input as ShellInput, PadReservations, Phase};
use exact_game_core::PointerPhase;
use exact_game_host::{HostTime, WallTime, MAX_INPUTS};
use exact_game_input::{GamepadAxis, GamepadButton};
use exact_game_mount::Posted;
use std::collections::HashMap;

/// Raw Android motion action kinds matching `AMOTION_EVENT_ACTION_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AndroidMotionAction {
    Down,
    Move,
    Up,
    Cancel,
    PointerDown { action_index: usize },
    PointerUp { action_index: usize },
}

/// One pointer sample in upright view pixels at a `CLOCK_MONOTONIC` nanosecond stamp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AndroidMotionSample {
    pub pointer_id: i32,
    pub x_px: f32,
    pub y_px: f32,
    pub timestamp_ns: u64,
}

/// One decoded `AMotionEvent` batch: historical samples oldest-first, then current pointers.
#[derive(Clone, Debug, PartialEq)]
pub struct AndroidTouchBatch {
    pub action: AndroidMotionAction,
    /// Event time independent of the pointer samples.
    pub timestamp_ns: u64,
    pub history: Vec<AndroidMotionSample>,
    pub current: Vec<AndroidMotionSample>,
}

/// Raw Android key event action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AndroidKeyAction {
    Down,
    Up,
}

/// Normalized host event ready for `exact_game_mount::Handle::input` (`Posted::Device` / `Posted::Focus`).
#[derive(Clone, Debug, PartialEq)]
pub enum AndroidEvent {
    Pointer {
        at: HostTime,
        phase: PointerPhase,
        points: [f32; 2],
    },
    Key {
        at: HostTime,
        code: &'static str,
        down: bool,
    },
    PadRemoved {
        at: HostTime,
        device: i32,
    },
    PadButton {
        at: HostTime,
        device: i32,
        button: GamepadButton,
        down: bool,
    },
    PadAxis {
        at: HostTime,
        device: i32,
        axis: GamepadAxis,
        value: f32,
    },
    Focus {
        at: HostTime,
        wall: WallTime,
        focused: bool,
    },
}

impl From<AndroidEvent> for Posted<AndroidEvent> {
    fn from(event: AndroidEvent) -> Self {
        match event {
            AndroidEvent::Focus { at, wall, focused } => Self::Focus { at, wall, focused },
            AndroidEvent::Pointer { at, .. }
            | AndroidEvent::Key { at, .. }
            | AndroidEvent::PadRemoved { at, .. }
            | AndroidEvent::PadButton { at, .. }
            | AndroidEvent::PadAxis { at, .. } => Self::Device { at, event },
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ActivePointer {
    id: i32,
    points: [f32; 2],
    /// Where it went down.
    anchor: [f32; 2],
}

/// A key's holder: the shell's device and scan code. A raw key event has one.
type KeyContact = (i32, i32);
const RAW_KEY: KeyContact = (i32::MIN, 0);
type TailMove = fn(&[AndroidEvent], [f32; 2], [f32; 2], bool, &mut usize) -> Option<usize>;
type KeyLookup = for<'a> fn(
    &'a mut HashMap<i32, Vec<KeyContact>>,
    i32,
    &mut usize,
) -> Option<&'a mut Vec<KeyContact>>;

/// How many pending moves at the tail a move to `points` replaces, or `None`
/// when it needs a slot and none is left (`full`). A run of moves keeps its
/// latest and, before it, its farthest from `anchor` while that is farther (as
/// the world ranks them, [`strays_farther`]), so it is never longer than two;
/// this reads at most those two. Without a slot to keep the latest as the
/// farthest, the move takes the latest's place, so the latest is never lost.
fn replaced_moves(
    pending: &[AndroidEvent],
    anchor: [f32; 2],
    points: [f32; 2],
    full: bool,
    visits: &mut usize,
) -> Option<usize> {
    let run = pending.iter().rev().take(2).map_while(|event| {
        *visits += 1;
        match event {
            AndroidEvent::Pointer {
                phase: PointerPhase::Move,
                points,
                ..
            } => Some(*points),
            _ => None,
        }
    });
    match run.fold((0, None), |(count, _), kept| (count + 1, Some(kept))) {
        (1, Some(_)) if full => Some(1),
        (count, Some(farthest)) if strays_farther(anchor, farthest, points) => Some(count - 1),
        (0, _) if full => None,
        (count, _) => Some(count),
    }
}

fn lookup_key<'a>(
    held_keys: &'a mut HashMap<i32, Vec<KeyContact>>,
    keycode: i32,
    visits: &mut usize,
) -> Option<&'a mut Vec<KeyContact>> {
    *visits += 1;
    held_keys.get_mut(&keycode)
}

/// Pre-admission Android input adapter enforcing:
/// - primary pointer isolation via stable `active_pointer_id` (handling `ACTION_POINTER_UP` cleanly)
/// - oldest-first historical move emission
/// - pre-admission move coalescing (never crossing Down/Up/Cancel/Key/Focus
///   boundaries) that keeps a run's latest move and, before it, the run's move
///   farthest from where the contact went down when that one is farther
/// - multi-hold capacity reservation (`pending.len() + active_holds + 2 <= MAX_INPUTS`)
/// - derived focus `resumed && window_focused`: both start unobserved, and a
///   focus record is sent only when the derived focus changes and differs from
///   the world's, which begins focused like `game/mount::Handle`
/// - one world key per key code: its down when the first contact (keyboard)
///   presses it, its up when the last contact holding it releases
/// - the shared crossing's focus bound: new downs only under the focus the world
///   was given, a loss always placed (at most `MAX_INPUTS + 1` records), and a
///   gain without room waiting with both stamps until the next drain. A loss
///   while that gain waits withdraws it, since the world never saw focus return.
#[derive(Clone, Debug)]
pub struct AndroidInputAdapter {
    density: f32,
    active_pointer: Option<ActivePointer>,
    held_keys: HashMap<i32, Vec<KeyContact>>,
    pads: PadReservations,
    resumed: bool,
    window_focused: bool,
    focused: bool,
    /// Whether `focused` is the world's focus. A restored world's is unknown
    /// until the first focus record is sent.
    told: bool,
    waiting_gain: Option<(HostTime, WallTime)>,
    pending: Vec<AndroidEvent>,
    pub dropped_downs: u64,
    /// Retained records (pending events, key contacts) read per input.
    #[cfg(test)]
    visits: usize,
}

impl AndroidInputAdapter {
    /// Creates an adapter whose world begins focused, as `game/mount::Handle`
    /// does, and admits no down until `onResume` and `onWindowFocusChanged(true)`
    /// have both arrived, in either order.
    pub fn new(density: f32) -> Self {
        Self {
            density: if density.is_finite() && density > 0.0 {
                density
            } else {
                1.0
            },
            active_pointer: None,
            held_keys: HashMap::new(),
            pads: PadReservations::default(),
            resumed: false,
            window_focused: false,
            focused: true,
            told: true,
            waiting_gain: None,
            pending: Vec::new(),
            dropped_downs: 0,
            #[cfg(test)]
            visits: 0,
        }
    }

    fn visited(&mut self, _records: usize) {
        #[cfg(test)]
        {
            self.visits += _records;
        }
    }

    /// New downs need the focus the world was given and the platform's.
    fn admits_downs(&self) -> bool {
        self.focused && self.derived_focused()
    }

    pub fn set_density(&mut self, density: f32) {
        if density.is_finite() && density > 0.0 {
            self.density = density;
        }
    }

    pub fn active_pointer_id(&self) -> Option<i32> {
        self.active_pointer.map(|pointer| pointer.id)
    }

    pub fn active_holds(&self) -> usize {
        usize::from(self.active_pointer.is_some()) + self.held_keys.len() + self.pads.count()
    }

    fn spare(&self) -> usize {
        MAX_INPUTS.saturating_sub(self.pending.len() + self.active_holds())
    }

    pub fn derived_focused(&self) -> bool {
        self.resumed && self.window_focused
    }

    /// The world's focus is unknown (a world restored from a save): the next
    /// focus the platform reports is sent whatever the world was last told.
    pub fn forget_world_focus(&mut self) {
        self.told = false;
    }

    /// Whether admitted events wait for the next `drain`.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Admitted events waiting for the next `drain`, and a gain held back for room.
    pub fn waiting(&self) -> usize {
        self.pending.len() + usize::from(self.waiting_gain.is_some())
    }

    /// Takes the admitted events. A waiting gain becomes the first of the next.
    pub fn drain(&mut self) -> Vec<AndroidEvent> {
        let drained = std::mem::take(&mut self.pending);
        if let Some((at, wall)) = self.waiting_gain.take() {
            self.admit_focus(true, at, wall);
        }
        drained
    }

    fn has_room_for_new_hold(&self) -> bool {
        // Reserve 1 slot for this Down + 1 slot for its future Up/Cancel + 1 per existing hold.
        self.spare() >= 2
    }

    /// Applies one input the shell's crossing admitted (`FrameHandle::drain`).
    /// A down that did not begin its gesture is a further finger, ignored like
    /// `ACTION_POINTER_DOWN`, so the world keeps one pointer (LLP 1183.014 N6).
    pub fn on_shell_input(&mut self, input: ShellInput) {
        self.on_shell_input_with(input, replaced_moves, lookup_key);
    }

    fn on_shell_input_with(&mut self, input: ShellInput, tail_move: TailMove, lookup: KeyLookup) {
        let (action, timestamp_ns, current) = match input {
            ShellInput::Pointer(sample) => {
                self.set_density(sample.density);
                let action = match sample.phase {
                    Phase::Down if sample.primary => AndroidMotionAction::Down,
                    Phase::Down => AndroidMotionAction::PointerDown { action_index: 0 },
                    Phase::Move => AndroidMotionAction::Move,
                    Phase::Up => AndroidMotionAction::PointerUp { action_index: 0 },
                    Phase::Cancel if self.active_pointer_id() != Some(sample.id) => return,
                    Phase::Cancel => AndroidMotionAction::Cancel,
                };
                let current = vec![AndroidMotionSample {
                    pointer_id: sample.id,
                    x_px: sample.x_px,
                    y_px: sample.y_px,
                    timestamp_ns: sample.at_ns,
                }];
                (action, sample.at_ns, current)
            }
            ShellInput::PadRemoved { device, at_ns } => {
                if self.pads.remove(device) {
                    self.pending.push(AndroidEvent::PadRemoved {
                        at: HostTime(at_ns),
                        device,
                    });
                }
                return;
            }
            ShellInput::Cancel { at_ns } => (AndroidMotionAction::Cancel, at_ns, vec![]),
            ShellInput::Key(key) => {
                let action = if key.phase == Phase::Down {
                    AndroidKeyAction::Down
                } else {
                    AndroidKeyAction::Up
                };
                return self.on_key_with(
                    key.code,
                    (key.device, key.scan_code),
                    action,
                    key.at_ns,
                    lookup,
                );
            }
            ShellInput::PadButton(sample) => {
                let Some(&button) = GamepadButton::ALL.get(usize::from(sample.button)) else {
                    return;
                };
                if (self.resumed && self.window_focused)
                    && self.focused
                    && self.pads.admit(input, self.spare())
                {
                    self.pending.push(AndroidEvent::PadButton {
                        at: HostTime(sample.at_ns),
                        device: sample.device,
                        button,
                        down: sample.down,
                    });
                }
                return;
            }
            ShellInput::PadAxis(sample) => {
                let Some(&axis) = GamepadAxis::ALL.get(usize::from(sample.axis)) else {
                    return;
                };
                if (self.resumed && self.window_focused)
                    && self.focused
                    && self.pads.admit(input, self.spare())
                {
                    self.pending.push(AndroidEvent::PadAxis {
                        at: HostTime(sample.at_ns),
                        device: sample.device,
                        axis,
                        value: sample.value,
                    });
                }
                return;
            }
            ShellInput::Focus {
                focused,
                at_ns,
                wall_ns,
            } => {
                (self.resumed, self.window_focused) = (focused, focused);
                return self.admit_focus(focused, HostTime(at_ns), WallTime(wall_ns));
            }
        };
        let batch = AndroidTouchBatch {
            action,
            timestamp_ns,
            history: vec![],
            current,
        };
        self.on_touch_batch_with(&batch, tail_move);
    }

    fn push_pointer(&mut self, phase: PointerPhase, sample: AndroidMotionSample, tail: TailMove) {
        let points = [sample.x_px / self.density, sample.y_px / self.density];
        let at = HostTime(sample.timestamp_ns);
        let anchor = match (phase, self.active_pointer) {
            (PointerPhase::Move, Some(active)) => active.anchor,
            _ => points,
        };
        if phase == PointerPhase::Move {
            let mut visits = 0;
            let full = self.spare() == 0;
            let replaced = tail(&self.pending, anchor, points, full, &mut visits);
            self.visited(visits);
            let Some(replaced) = replaced.filter(|_| points.into_iter().all(f32::is_finite)) else {
                return;
            };
            self.pending.truncate(self.pending.len() - replaced);
        }
        if matches!(phase, PointerPhase::Down | PointerPhase::Move) {
            self.active_pointer = Some(ActivePointer {
                id: sample.pointer_id,
                points,
                anchor,
            });
        }
        self.pending
            .push(AndroidEvent::Pointer { at, phase, points });
    }

    /// Processes one `AMotionEvent` batch strictly following `LLP 1183.014` N6.
    pub fn on_touch_batch(&mut self, batch: &AndroidTouchBatch) {
        self.on_touch_batch_with(batch, replaced_moves);
    }

    fn on_touch_batch_with(&mut self, batch: &AndroidTouchBatch, tail: TailMove) {
        match batch.action {
            AndroidMotionAction::Down => {
                if let Some(previous) = self.active_pointer.take() {
                    self.pending.push(AndroidEvent::Pointer {
                        at: HostTime(batch.timestamp_ns),
                        phase: PointerPhase::Cancel,
                        points: previous.points,
                    });
                }
                let Some(&sample) = batch.current.first() else {
                    return;
                };
                if !(0..32).contains(&sample.pointer_id)
                    || !self.admits_downs()
                    || ![sample.x_px / self.density, sample.y_px / self.density]
                        .into_iter()
                        .all(f32::is_finite)
                {
                    return;
                }
                if !self.has_room_for_new_hold() {
                    self.dropped_downs += 1;
                    return;
                }
                self.push_pointer(PointerPhase::Down, sample, tail);
            }
            AndroidMotionAction::PointerDown { .. } => {}
            AndroidMotionAction::Move => {
                let Some(active_id) = self.active_pointer_id() else {
                    return;
                };
                for &sample in &batch.history {
                    if sample.pointer_id == active_id {
                        self.push_pointer(PointerPhase::Move, sample, tail);
                    }
                }
                if let Some(&sample) = batch.current.iter().find(|s| s.pointer_id == active_id) {
                    self.push_pointer(PointerPhase::Move, sample, tail);
                }
            }
            AndroidMotionAction::PointerUp { action_index } => {
                let changed = batch.current.get(action_index).map(|s| s.pointer_id);
                if changed.is_some() && changed == self.active_pointer_id() {
                    self.release(PointerPhase::Up, batch);
                }
            }
            AndroidMotionAction::Up => self.release(PointerPhase::Up, batch),
            AndroidMotionAction::Cancel => self.release(PointerPhase::Cancel, batch),
        }
    }

    /// Releases the active pointer at its sample in `batch`, or at its last
    /// admitted points at the batch's time when the batch lacks it.
    fn release(&mut self, phase: PointerPhase, batch: &AndroidTouchBatch) {
        let Some(active) = self.active_pointer.take() else {
            return;
        };
        let sample = batch.current.iter().find(|s| s.pointer_id == active.id);
        let points = sample.map_or(active.points, |s| {
            [s.x_px / self.density, s.y_px / self.density]
        });
        self.pending.push(AndroidEvent::Pointer {
            at: HostTime(sample.map_or(batch.timestamp_ns, |s| s.timestamp_ns)),
            phase,
            points: if points.into_iter().all(f32::is_finite) {
                points
            } else {
                active.points
            },
        });
    }

    /// Processes one hardware `AKeyEvent` with multi-hold reservation.
    pub fn on_key_event(&mut self, keycode: i32, action: AndroidKeyAction, timestamp_ns: u64) {
        self.on_key_with(keycode, RAW_KEY, action, timestamp_ns, lookup_key);
    }

    fn on_key_with(
        &mut self,
        keycode: i32,
        contact: KeyContact,
        action: AndroidKeyAction,
        timestamp_ns: u64,
        lookup: KeyLookup,
    ) {
        let Some(code) = android_keycode_to_physical(keycode) else {
            return;
        };
        let admits = self.admits_downs();
        let mut visits = 0;
        let down = match action {
            AndroidKeyAction::Down => {
                if let Some(held) = lookup(&mut self.held_keys, keycode, &mut visits) {
                    let holds = held.iter().any(|&entry| {
                        visits += 1;
                        entry == contact
                    });
                    if !holds && admits {
                        held.push(contact);
                    }
                    return self.visited(visits);
                }
                self.visited(visits);
                if !admits {
                    return;
                }
                if !self.has_room_for_new_hold() {
                    self.dropped_downs += 1;
                    return;
                }
                self.held_keys.insert(keycode, vec![contact]);
                true
            }
            AndroidKeyAction::Up => {
                let Some(held) = lookup(&mut self.held_keys, keycode, &mut visits) else {
                    return self.visited(visits);
                };
                let mut holds = false;
                held.retain(|&entry| {
                    visits += 1;
                    let keep = entry != contact;
                    holds |= !keep;
                    keep
                });
                let empty = held.is_empty();
                self.visited(visits);
                if !holds || !empty {
                    return;
                }
                self.held_keys.remove(&keycode);
                false
            }
        };
        self.pending.push(AndroidEvent::Key {
            at: HostTime(timestamp_ns),
            code,
            down,
        });
    }

    /// Updates `resumed` or `window_focused` and admits one stamped `Focus`
    /// transition whenever `resumed && window_focused` changes. Focus loss uses
    /// the reserved slot (never dropped) and clears active hold tracking; a
    /// gain without room waits for the next drain.
    pub fn set_resumed(&mut self, resumed: bool, at: HostTime, wall: WallTime) {
        let before = self.derived_focused();
        self.resumed = resumed;
        self.observed_focus(before, at, wall);
    }

    pub fn set_window_focused(&mut self, focused: bool, at: HostTime, wall: WallTime) {
        let before = self.derived_focused();
        self.window_focused = focused;
        self.observed_focus(before, at, wall);
    }

    fn observed_focus(&mut self, before: bool, at: HostTime, wall: WallTime) {
        let focused = self.derived_focused();
        if focused != before {
            self.admit_focus(focused, at, wall);
        }
    }

    fn admit_focus(&mut self, focused: bool, at: HostTime, wall: WallTime) {
        if (!focused && self.waiting_gain.take().is_some())
            || (self.told && focused == self.focused)
        {
            return;
        }
        if focused && (self.waiting_gain.is_some() || self.pending.len() >= MAX_INPUTS) {
            self.waiting_gain.get_or_insert((at, wall));
            return;
        }
        self.focused = focused;
        self.told = true;
        if !focused {
            self.active_pointer = None;
            self.held_keys.clear();
            // Session focus loss keeps connections. Android may unplug a
            // controller while this adapter is refusing physical samples.
            for device in self.pads.devices() {
                self.pending.push(AndroidEvent::PadRemoved { at, device });
            }
            self.pads = PadReservations::default();
        }
        self.pending.push(AndroidEvent::Focus { at, wall, focused });
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
