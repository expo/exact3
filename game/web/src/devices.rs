//! A page played by the game's own bindings (LLP 1183 D12, the whole-game tier):
//! the page sends each device event, and the session applies the game's
//! [`Bindings`] through its device rules, as a window's does: what is held, a
//! loss of focus that releases it, a rebinding, the reconciliation after a load.
//! Only [`crate::export_devices`] reaches this module, so a page that keeps its
//! table of keys links none of it.

use crate::Session;
use exact_game_core::data::DecodeError;
use exact_game_core::{Player, PointerPhase, ViewId};
use exact_game_session::{refusal, At, AxisConfig, Bindings, DeviceEvent, PointerButton};

/// Installs the device rules under `bindings`, the game's statement of them.
pub fn install(s: &mut Session, bindings: Bindings) -> u32 {
    let done = s.shared().devices(bindings);
    s.done(done)
}

/// A key, by the W3C `code` the input bytes hold, went down or up.
pub fn key(s: &mut Session, down: bool) -> u32 {
    let code = String::from_utf8(std::mem::take(&mut s.bytes));
    let done = code
        .map_err(|_| refusal::decode_error(invalid(0, "a key's code")))
        .and_then(|code| s.shared().device(DeviceEvent::Key(code, down)));
    s.done(done)
}

/// A pointer button, by the page's number for it (0 left, 1 middle, 2 right,
/// 3 back, 4 forward), went down or up.
pub fn button(s: &mut Session, button: u32, down: bool) -> u32 {
    use PointerButton::{Back, Forward, Left, Middle, Right};
    let done = match [Left, Middle, Right, Back, Forward].get(button as usize) {
        Some(&button) => s.shared().device(DeviceEvent::Button(button, down)),
        None => Err(refusal::decode_error(invalid(0, "a pointer button"))),
    };
    s.done(done)
}

/// The pointer over view 0, at `at` in the page's CSS pixels with the view's top
/// left at `origin`, in a phase (0 down, 1 move, 2 up, 3 cancel).
pub fn pointer(s: &mut Session, at: [f64; 2], origin: [f64; 2], phase: u32) -> u32 {
    use PointerPhase::{Cancel, Down, Move, Up};
    let done = match [Down, Move, Up, Cancel].get(phase as usize) {
        Some(&phase) => {
            let at = At {
                view: ViewId(0),
                at,
                origin,
                ratio: 1.0,
                phase,
            };
            s.shared().device(DeviceEvent::Pointer(at))
        }
        None => Err(refusal::decode_error(invalid(0, "a pointer's phase"))),
    };
    s.done(done)
}

/// A control of the page's own (a button through `press` and `release`), naming
/// the action the input bytes hold, held or let go: the world holds the action
/// while the control or a key bound to it does.
pub fn action(s: &mut Session, down: bool) -> u32 {
    let name = String::from_utf8(std::mem::take(&mut s.bytes));
    let done = name
        .map_err(|_| refusal::decode_error(invalid(0, "an action's name")))
        .and_then(|name| s.shared().device(DeviceEvent::Action(name, down)));
    s.done(done)
}

/// The page gained or lost focus: a loss releases everything held.
pub fn focus(s: &mut Session, focused: bool) -> u32 {
    let done = s.shared().device(DeviceEvent::Focus(focused));
    s.done(done)
}

/// Replaces the bindings with the rows the input bytes hold, at the next tick,
/// releasing what they no longer bind as it was. Refuses, before changing
/// anything, a row of neither shape (naming both), and a control the bindings do
/// not know or bindings that overlap (with the input crate's refusal and its fix).
pub fn rebind(s: &mut Session) -> u32 {
    let text = std::mem::take(&mut s.bytes);
    let done = rows(&text).and_then(|bindings| s.shared().rebind(bindings));
    s.done(done)
}

/// Player zero's bindings from rows, one a line: a target and one control binds
/// an action (`act KeyF`); a target and four keys, up, down, left and right,
/// bind an axis (`move KeyI KeyK KeyJ KeyL`). Rows of one target add to it.
pub fn rows(text: &[u8]) -> Result<Bindings, exact_game_session::Refusal> {
    let mut bindings = Bindings::new();
    let mut at = 0;
    for (row, line) in (1..).zip(text.split(|b| *b == b'\n')) {
        let line_text = std::str::from_utf8(line)
            .map_err(|_| refusal::decode_error(invalid(at, "a binding row's text")))?;
        let words: Vec<&str> = line_text.split_whitespace().collect();
        let bound = match words[..] {
            [] => Ok(&mut bindings),
            [target, control] => bindings.bind_action(Player(0), target, control),
            [target, up, down, left, right] => {
                let keys = [up, down, left, right];
                bindings.bind_composite(Player(0), target, keys, AxisConfig::default())
            }
            _ => return Err(refusal::binding_row(row)),
        };
        bound.map_err(refusal::bindings_refusal)?;
        at += line.len() + 1;
    }
    Ok(bindings)
}

fn invalid(at: usize, what: &'static str) -> DecodeError {
    DecodeError::Invalid { at, what }
}

/// Exports a page's device rules under `bindings`, the game's statement of them:
/// a whole-game page that plays by them (`devices: true` in its description)
/// adds this beside [`crate::export!`].
#[macro_export]
macro_rules! export_devices {
    ($bindings:expr) => {
        $crate::calls! {
            devices_install(s) -> u32 = $crate::devices::install(s, $bindings);
            devices_key(s, down: u32) -> u32 = $crate::devices::key(s, down != 0);
            devices_button(s, button: u32, down: u32) -> u32 = $crate::devices::button(s, button, down != 0);
            devices_pointer(s, x: f64, y: f64, left: f64, top: f64, phase: u32) -> u32 = $crate::devices::pointer(s, [x, y], [left, top], phase);
            devices_focus(s, focused: u32) -> u32 = $crate::devices::focus(s, focused != 0);
            devices_action(s, down: u32) -> u32 = $crate::devices::action(s, down != 0);
            devices_rebind(s) -> u32 = $crate::devices::rebind(s);
        }
    };
}
