//! A page played by the game's own bindings (LLP 1183 D12, the whole-game tier):
//! the page sends each device event, and the session applies the game's
//! [`Bindings`] through its device rules, as a window's does: what is held, a
//! loss of focus that releases it, a rebinding, the reconciliation after a load.
//! Only [`crate::export_devices`] reaches this module, so a page that keeps its
//! table of keys links none of it.

use crate::Session;
use exact_game_core::data::{self, DecodeError};
use exact_game_core::{Player, PointerPhase, ViewId};
use exact_game_session::{
    refusal, At, Bindings, DeviceEvent, GamepadAxis, GamepadButton, Held, Pad, PointerButton,
    Refusal,
};

/// Installs the device rules under `bindings`, the game's statement of them.
pub fn install(s: &mut Session, bindings: Bindings) -> u32 {
    install_with_wheel::<true>(s, bindings)
}

/// Installs the wheel capability selected by the page export.
pub fn install_with_wheel<const WHEEL: bool>(s: &mut Session, bindings: Bindings) -> u32 {
    let done = available::<WHEEL>(bindings).and_then(|b| s.shared().devices_with_wheel::<WHEEL>(b));
    s.done(done)
}

#[inline(always)]
fn admit<F>(s: &mut Session, apply: F) -> Result<(), Refusal>
where
    F: FnOnce(&mut exact_game_session::Session<()>) -> Result<(), Refusal> + 'static,
{
    s.shared().healthy()?;
    if let Some(at_ms) = s.take_stamp().filter(|_| s.world().is_some()) {
        s.defer(at_ms, Box::new(apply));
        Ok(())
    } else {
        apply(s.shared())
    }
}

fn invalid_control(s: &mut Session, what: &'static str) -> Refusal {
    s.take_stamp();
    refusal::decode_error(invalid(0, what))
}

fn text(s: &mut Session, what: &'static str) -> Result<String, Refusal> {
    String::from_utf8(std::mem::take(&mut s.bytes)).map_err(|_| invalid_control(s, what))
}

/// A key, by the W3C `code` the input bytes hold, went down or up.
pub fn key(s: &mut Session, down: bool) -> u32 {
    let done = text(s, "a key's code")
        .and_then(|code| admit(s, move |sh| sh.device(DeviceEvent::Key(code, down))));
    s.done(done)
}

fn pointer_button(s: &mut Session, code: u32) -> Result<PointerButton, Refusal> {
    use PointerButton::{Back, Forward, Left, Middle, Right};
    [Left, Middle, Right, Back, Forward]
        .get(code as usize)
        .copied()
        .ok_or_else(|| invalid_control(s, "a pointer button"))
}

/// A pointer button by its DOM number, down or up.
pub fn button(s: &mut Session, button: u32, down: bool) -> u32 {
    let done = pointer_button(s, button)
        .and_then(|button| admit(s, move |sh| sh.device(DeviceEvent::Button(button, down))));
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
            admit(s, move |sh| sh.device(DeviceEvent::Pointer(at)))
        }
        None => Err(invalid_control(s, "a pointer's phase")),
    };
    s.done(done)
}

/// A control of the page's own (a button through `press` and `release`), naming
/// the action the input bytes hold, held or let go: the world holds the action
/// while the control or a key bound to it does.
pub fn action(s: &mut Session, down: bool) -> u32 {
    let done = text(s, "an action's name")
        .and_then(|name| admit(s, move |sh| sh.device(DeviceEvent::Action(name, down))));
    s.done(done)
}

/// The page gained or lost focus: a loss releases everything held.
pub fn focus(s: &mut Session, focused: bool) -> u32 {
    let done = admit(s, move |sh| sh.device(DeviceEvent::Focus(focused)));
    s.done(done)
}

/// Replaces the bindings with the rows the input bytes hold, at the next tick,
/// releasing what they no longer bind as it was. Refuses, before changing
/// anything, a row of neither shape (naming both), and a control the bindings do
/// not know or bindings that overlap (with the input crate's refusal and its fix).
pub fn rebind(s: &mut Session) -> u32 {
    rebind_with_wheel::<true>(s)
}

fn available<const WHEEL: bool>(bindings: Bindings) -> Result<Bindings, Refusal> {
    if !WHEEL && bindings.wants_wheel(Player(0)) {
        return Err(refusal::wheel_unavailable());
    }
    Ok(bindings)
}

/// Rebinds the controls that the page's exports admit.
pub fn rebind_with_wheel<const WHEEL: bool>(s: &mut Session) -> u32 {
    let text = std::mem::take(&mut s.bytes);
    let done = s
        .flush_queued()
        .and_then(|()| rows_with(&text, s.shared().device_bindings()))
        .and_then(available::<WHEEL>)
        .and_then(|b| s.shared().rebind(b));
    s.done(done)
}

/// Player zero's bindings from rows, one a line: a target and one control binds
/// an action (`act KeyF`); a target and four keys, up, down, left and right,
/// bind an axis (`move KeyI KeyK KeyJ KeyL`). Rows of one target add to it.
pub fn rows(text: &[u8]) -> Result<Bindings, Refusal> {
    rows_with(text, None)
}

fn rows_with(text: &[u8], previous: Option<&Bindings>) -> Result<Bindings, Refusal> {
    let mut bindings = Bindings::new();
    let mut at = 0;
    for (row, line) in (1..).zip(text.split(|b| *b == b'\n')) {
        let line_text = std::str::from_utf8(line)
            .map_err(|_| refusal::decode_error(invalid(at, "a binding row's text")))?;
        let words: Vec<&str> = line_text.split_whitespace().collect();
        let config = |target, controls: &[&str]| {
            previous
                .and_then(|b| b.axis_config(Player(0), target, controls))
                .unwrap_or_default()
        };
        let bound = match words[..] {
            [] => Ok(&mut bindings),
            [target, motion @ exact_game_session::POINTER_MOTION] => {
                bindings.bind_axis(Player(0), target, motion, config(target, &[motion]))
            }
            [target, control] => bindings.bind_action(Player(0), target, control),
            [target, up, down, left, right] => {
                let keys = [up, down, left, right];
                bindings.bind_composite(Player(0), target, keys, config(target, &keys))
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
    ($bindings:expr, pointer) => {
        $crate::export_devices!(@lock $bindings, true);
        $crate::calls! { devices_wheel(s, x: f64, y: f64, fx:f64, fy:f64) -> u32 = $crate::devices::wheel_scaled(s, [x,y], [fx,fy]); }
    };
    ($bindings:expr, wheel) => {
        $crate::export_devices!(@controls $bindings, true);
        $crate::calls! {
            devices_wants(s) -> u32 = u32::from(s.shared().wants_canvas_wheel());
            devices_wheel(s, x: f64, y: f64, fx:f64, fy:f64) -> u32 = $crate::devices::canvas_wheel(s, [x,y], [fx,fy]);
        }
    };
    ($bindings:expr, motion) => {
        $crate::export_devices!(@lock $bindings, false);
    };
    (@lock $bindings:expr, $wheel:literal) => {
        $crate::export_devices!(@controls $bindings, $wheel);
        $crate::calls! {
            devices_wants(s) -> u32 = u32::from(s.shared().wants_pointer());
            devices_lock(s, held: u32) -> u32 = $crate::devices::lock(s, held != 0);
            devices_motion(s, x: f64,y: f64) -> u32 = $crate::devices::motion(s,[x,y]);
        }
    };
    ($bindings:expr) => { $crate::export_devices!(@controls $bindings, false); };
    (@controls $bindings:expr, $wheel:literal) => {
        $crate::calls! {
            devices_epoch(s) -> u32 = s.shared().device_epoch();
            devices_install(s) -> u32 = $crate::devices::install_with_wheel::<$wheel>(s, $bindings);
            devices_key(s, down: u32) -> u32 = $crate::devices::key(s, down != 0);
            devices_button(s, button: u32, down: u32) -> u32 = $crate::devices::button(s, button, down != 0);
            devices_pointer(s, x: f64, y: f64, left: f64, top: f64, phase: u32) -> u32 = $crate::devices::pointer(s, [x, y], [left, top], phase);
            devices_focus(s, focused: u32) -> u32 = $crate::devices::focus(s, focused != 0);
            devices_action(s, down: u32) -> u32 = $crate::devices::action(s, down != 0);
            devices_rebind(s) -> u32 = $crate::devices::rebind_with_wheel::<$wheel>(s);
        }
    };
}

/// Confirms the host grant, or releases the pointer and its pending travel.
pub fn lock(s: &mut Session, on: bool) -> u32 {
    let done = admit(s, move |sh| sh.device(DeviceEvent::PointerLock(on)));
    s.done(done)
}
/// Admits relative motion in device units while the session owns capture.
pub fn motion(s: &mut Session, delta: [f64; 2]) -> u32 {
    let done = admit(s, move |sh| sh.device(DeviceEvent::Motion(delta)));
    s.done(done)
}
/// Admits rightward and downward wheel travel in lines.
pub fn wheel(s: &mut Session, delta: [f64; 2]) -> u32 {
    let done = admit(s, move |sh| sh.device(DeviceEvent::Wheel(delta)));
    s.done(done)
}

/// Accumulates a wheel callback in its source units against each axis’s CSS extent.
pub fn wheel_scaled(s: &mut Session, delta: [f64; 2], factors: [f64; 2]) -> u32 {
    let done = admit(s, move |sh| sh.wheel_scaled(delta, factors));
    s.done(done)
}

/// Admits canvas-local wheel input independently of pointer capture.
pub fn canvas_wheel(s: &mut Session, delta: [f64; 2], factors: [f64; 2]) -> u32 {
    let done = admit(s, move |sh| sh.canvas_wheel(delta, factors));
    s.done(done)
}

/// Opt-in gamepad WASM entry points (`LLP 1226.002 D3`, 0 B linked when unused).
pub fn pad_join(s: &mut Session, index: u32) -> u32 {
    pad_sample(s, index, Some(Pad::Joined(Player(0))))
}

pub fn pad_leave(s: &mut Session, index: u32) -> u32 {
    pad_sample(s, index, Some(Pad::Left))
}

pub fn pad_button(s: &mut Session, index: u32, button: u32, down: bool) -> u32 {
    let sample = GamepadButton::ALL
        .get(button as usize)
        .map(|&b| Pad::Button(b, down));
    pad_sample(s, index, sample)
}

pub fn pad_axis(s: &mut Session, index: u32, axis: u32, value: f32) -> u32 {
    let sample = GamepadAxis::ALL
        .get(axis as usize)
        .filter(|_| value.is_finite())
        .map(|&a| Pad::standard_axis(a, value));
    pad_sample(s, index, sample)
}

fn pad_sample(s: &mut Session, index: u32, sample: Option<Pad>) -> u32 {
    let sample = sample.ok_or_else(|| invalid_control(s, "a standard gamepad sample"));
    let done = sample.and_then(|pad| admit(s, move |sh| sh.host_pad(index, pad)));
    s.done(done)
}

/// A gamepad page exports this shape as `gamepadShape` in its schema.
#[derive(Clone, Default, exact_game_core::Data)]
pub struct Physical {
    #[data(owned)]
    pub keys: Vec<String>,
    #[data(owned)]
    pub actions: Vec<String>,
    #[data(owned)]
    pub buttons: Vec<u32>,
    #[data(owned)]
    pub pads: Vec<[u32; 2]>,
}

/// All digital controls form one sample. A key can take over a pad's action.
pub fn pad_resume(s: &mut Session) -> u32 {
    let sample = data::decode::<Physical>(&s.bytes).map_err(refusal::decode_error);
    let done = sample.and_then(|sample| {
        let mut held = Vec::new();
        for key in sample.keys {
            held.push(Held::Key(key));
        }
        for action in sample.actions {
            held.push(Held::Action(action));
        }
        for button in sample.buttons {
            held.push(Held::Button(pointer_button(s, button)?));
        }
        for [index, bits] in sample.pads {
            held.push(Held::Pad(index, Player(0)));
            for (i, &button) in GamepadButton::ALL.iter().enumerate() {
                if bits & (1 << i) != 0 {
                    held.push(Held::PadButton(index, button));
                }
            }
        }
        s.shared().resume_physical(held)
    });
    s.done(done)
}

/// Opt-in WASM gamepad exports (`LLP 1226.002 D3`). Pages that do not invoke
/// this macro link zero bytes of gamepad handling (`P9`).
#[macro_export]
macro_rules! export_gamepad {
    () => {
        $crate::calls! {
            devices_pad_resume(s) -> u32 = $crate::devices::pad_resume(s);
            devices_pad_join(s, index: u32) -> u32 = $crate::devices::pad_join(s, index);
            devices_pad_leave(s, index: u32) -> u32 = $crate::devices::pad_leave(s, index);
            devices_pad_button(s, index: u32, button: u32, down: u32) -> u32 = $crate::devices::pad_button(s, index, button, down != 0);
            devices_pad_axis(s, index: u32, axis: u32, value: f32) -> u32 = $crate::devices::pad_axis(s, index, axis, value);
        }
    };
}

/// Adds the page's virtual controls beside `export_devices!(bindings(), motion)`
/// or its wheel-enabled `pointer` form.
#[macro_export]
macro_rules! export_virtual_controls {
    () => {
        $crate::calls! {
            devices_virtual_motion(s, x: f64, y: f64) -> u32 = $crate::devices::virtual_motion(s, [x, y]);
        }
    };
}

/// Applies host displacement at the same timestamp as its contact.
pub fn virtual_motion(s: &mut Session, delta: [f64; 2]) -> u32 {
    let done = admit(s, move |sh| sh.virtual_motion(delta));
    s.done(done)
}
