//! Device events and the controls a live hub holds under its current bindings.
use super::{axis_twice, axis_unheld, contacts_two, named_late, pad, pad_absent, pad_joined};
use super::{KEYS, MOUSE};
use crate::{Refusal, Session};
use exact_game_core::data::Hasher;
use exact_game_core::{Player, Pointer, PointerPhase as Phase, ViewId};
use exact_game_input::{AxisConfig, Bindings, ConnectionId, Control, Hub, RawEvent};
use exact_game_input::{GamepadAxis, GamepadButton, PointerButton};

/// One event of a device, as a host reads it: plain data, never saved or hashed.
#[derive(Clone, Debug, PartialEq)]
pub enum DeviceEvent {
    /// A key by its W3C `code` name (`KeyW`, `Space`), and whether it went down.
    Key(String, bool),
    /// A pointer button, and whether it went down.
    Button(PointerButton, bool),
    Pointer(At),
    #[cfg(exact_game_two_contacts)]
    Contact(exact_game_core::ContactSlot, At),
    /// Host confirmation of capture or its loss.
    PointerLock(bool),
    /// Relative device units since the previous callback, right and down positive.
    Motion([f64; 2]),
    /// Wheel travel in lines, right and down positive (sixteen logical pixels per line).
    Wheel([f64; 2]),
    /// Gamepad `index`'s event.
    Pad(u32, Pad),
    /// Focus gained or lost: a loss releases everything held.
    Focus(bool),
    /// An action a control of the host's own holds (a page's button), by name, and
    /// whether it went down: player zero holds the action while such a control or
    /// a control bound to it does.
    Action(String, bool),
}

/// The pointer over view `view`: at `at` in the host's pixels, the view's top left
/// at `origin` in them, and `ratio` of them a point (a window's scale; a page's CSS
/// pixels are points, so 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct At {
    pub view: ViewId,
    pub at: [f64; 2],
    pub origin: [f64; 2],
    pub ratio: f64,
    pub phase: Phase,
}

/// A gamepad's event: joined to a player, left, a button, or an axis's value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pad {
    Joined(Player),
    Left,
    Button(GamepadButton, bool),
    Axis(GamepadAxis, f32),
}

impl Pad {
    /// The standard layout numbers axes right, down on both sticks. Bindings
    /// take up as positive, as they do for the up key of a composite.
    pub fn standard_axis(axis: GamepadAxis, value: f32) -> Self {
        let value = match axis {
            GamepadAxis::LeftY | GamepadAxis::RightY => -value,
            _ => value,
        };
        Self::Axis(axis, value)
    }
}

/// A control or connection held in this session. An explicit resume can supply the
/// binding digest first, followed by controls with each pad joined before its inputs.
#[derive(Clone, Debug, PartialEq)]
pub enum Held {
    /// The digest of the bindings the data was made under.
    Bindings(u64),
    Key(String),
    Button(PointerButton),
    /// The pointer's contact as last read: its position and its view's size, in
    /// sixty-fourths of a point.
    Contact(Pointer),
    /// Gamepad `index`, joined to a player.
    Pad(u32, Player),
    /// A button of gamepad `index` held down.
    PadButton(u32, GamepadButton),
    /// An axis of gamepad `index` away from zero, at its last raw value.
    PadAxis(u32, GamepadAxis, f32),
    /// Player zero's action a control of the host's own holds
    /// ([`DeviceEvent::Action`]), by name.
    Action(String),
}

impl Held {
    /// What a raw event of connection `id` leaves held, and whether it is held;
    /// none for a pointer, whose contact is kept apart.
    pub(super) fn read(id: ConnectionId, raw: &RawEvent) -> Option<(Held, bool)> {
        let index = id.0.saturating_sub(pad(0).0) as u32;
        Some(match raw {
            RawEvent::Key { code, down } => (Held::Key(code.clone()), *down),
            RawEvent::PointerButton { button, down } => (Held::Button(*button), *down),
            RawEvent::GamepadButton { button, down } => (Held::PadButton(index, *button), *down),
            RawEvent::GamepadAxis { axis, value } => {
                let away = value.is_finite() && *value != 0.0;
                (Held::PadAxis(index, *axis, *value), away)
            }
            RawEvent::Pointer(_)
            | RawEvent::Motion(_)
            | RawEvent::Wheel(_)
            | RawEvent::WheelTravel(_) => return None,
        })
    }

    /// Whether `self` is the control `other` is, an axis at any value.
    pub(super) fn same(&self, other: &Held) -> bool {
        match (self, other) {
            (Held::PadAxis(i, a, _), Held::PadAxis(j, b, _)) => (i, a) == (j, b),
            _ => self == other,
        }
    }

    /// The action a control of the host's own holds, if this is one.
    pub(super) fn action(&self) -> Option<&String> {
        match self {
            Held::Action(name) => Some(name),
            _ => None,
        }
    }

    /// The pad this is of, joined or held.
    pub(super) fn pad(&self) -> Option<u32> {
        match self {
            Held::Pad(i, _) | Held::PadButton(i, _) | Held::PadAxis(i, ..) => Some(*i),
            _ => None,
        }
    }

    /// The event that tells a hub this is held: a contact as begun where it was
    /// last read, since a hub opens a contact only on its down. None for a pad's
    /// joining and a host's control, which are no events of the hub's.
    pub(super) fn told(&self, as_read: bool) -> Option<(ConnectionId, RawEvent)> {
        Some(match self.clone() {
            Held::Key(code) => (KEYS, RawEvent::Key { code, down: true }),
            Held::Button(button) => (MOUSE, RawEvent::PointerButton { button, down: true }),
            Held::Contact(pointer) if as_read => (MOUSE, RawEvent::Pointer(pointer)),
            Held::Contact(pointer) => {
                let phase = Phase::Down;
                (MOUSE, RawEvent::Pointer(Pointer { phase, ..pointer }))
            }
            Held::PadButton(i, button) => (pad(i), RawEvent::GamepadButton { button, down: true }),
            Held::PadAxis(i, axis, value) => (pad(i), RawEvent::GamepadAxis { axis, value }),
            Held::Pad(..) | Held::Bindings(_) | Held::Action(_) => return None,
        })
    }

    /// Whether `hub` still holds this after a rebinding, which lets go of what it
    /// no longer binds as it was.
    pub(super) fn kept(&self, hub: &Hub) -> bool {
        match self {
            Held::Key(code) => hub.down(KEYS, &Control::Key(code.clone())),
            Held::Button(button) => hub.down(MOUSE, &Control::PointerButton(*button)),
            Held::Contact(pointer) => hub.has_contact(MOUSE, pointer.view),
            Held::PadButton(i, button) => hub.down(pad(*i), &Control::GamepadButton(*button)),
            Held::PadAxis(i, axis, _) => hub.axis(pad(*i), *axis) != 0.0,
            _ => true,
        }
    }
}

/// Refuses resume data that joins a pad twice, holds a control of a pad it has not
/// joined before, holds an axis at two values or at zero or no number, holds two
/// contacts, or names its bindings anywhere but first.
pub(super) fn check(held: &[Held]) -> Result<(), Refusal> {
    let mut joined = vec![];
    for (n, held_now) in held.iter().enumerate() {
        let before = &held[..n];
        match (held_now, held_now.pad()) {
            (Held::Pad(i, _), _) if joined.contains(i) => return Err(pad_joined(*i)),
            (Held::Pad(i, _), _) => joined.push(*i),
            (_, Some(i)) if !joined.contains(&i) => return Err(pad_absent(i)),
            (Held::PadAxis(i, a, v), _) if !v.is_finite() || *v == 0.0 => {
                return Err(axis_unheld(*i, a.as_str()))
            }
            (Held::PadAxis(i, a, _), _) if before.iter().any(|h| h.same(held_now)) => {
                return Err(axis_twice(*i, a.as_str()))
            }
            (Held::Contact(c), _)
                if before
                    .iter()
                    .any(|h| matches!(h, Held::Contact(other) if other.view == c.view)) =>
            {
                return Err(contacts_two())
            }
            (Held::Bindings(_), _) if n > 0 => return Err(named_late()),
            _ => {}
        }
    }
    Ok(())
}

/// The digest resume data names `bindings` by: each binding's player, target,
/// controls and axis shaping, in their canonical order. A dead zone of `-0.0`
/// shapes as `0.0` and hashes as it.
pub(super) fn digest(bindings: &Bindings) -> u64 {
    let mut hash = Hasher::default();
    bindings.each(|player, target, controls, axis| {
        hash.u64(u64::from(player.0));
        hash.str(target);
        hash.u64(controls.len() as u64);
        controls.iter().for_each(|control| hash.str(control));
        let shaping = |a: AxisConfig| [a.dead_zone + 0.0, a.scale].map(f32::to_bits);
        let shaping = axis.map_or([u32::MAX; 2], shaping);
        hash.u64(u64::from(shaping[0]) << 32 | u64::from(shaping[1]));
    });
    hash.finish()
}

impl<V: crate::ViewStorage> Session<V> {
    /// The bindings the hub has visited since the rules were installed, in a
    /// development build: the work its events cost.
    #[cfg(debug_assertions)]
    pub fn binding_visits(&self) -> usize {
        self.rules_ref()
            .map_or(0, |rules| rules.hub.binding_visits())
    }
}
