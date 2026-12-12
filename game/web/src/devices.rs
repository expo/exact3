//! A page played by the game's own bindings (LLP 1183 D12, the whole-game tier):
//! the page sends each device event, and the session applies the game's
//! [`Bindings`] through its device rules, as a window's does: what is held, a
//! loss of focus that releases it, a rebinding, the reconciliation after a load.
//! Only [`crate::export_devices`] reaches this module, so a page that keeps its
//! table of keys links none of it.

use crate::Session;
use exact_game_core::data::DecodeError;
use exact_game_core::{Player, PointerPhase, ViewId};
use exact_game_session::{refusal, At, Bindings, DeviceEvent, PointerButton};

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
fn admit<T: 'static>(
    s: &mut Session,
    value: T,
    apply: fn(&mut exact_game_session::Session<()>, T) -> Result<(), exact_game_session::Refusal>,
) -> Result<(), exact_game_session::Refusal> {
    s.shared().healthy()?;
    match s.take_stamp() {
        Some(at_ms) if s.world().is_some() => {
            type Pair<T> = (
                T,
                fn(
                    &mut exact_game_session::Session<()>,
                    T,
                ) -> Result<(), exact_game_session::Refusal>,
            );
            s.enqueue_deferred(at_ms, (value, apply), |session, data| {
                let (v, f) = *data.downcast::<Pair<T>>().expect("device payload");
                f(session, v)
            });
            Ok(())
        }
        _ => apply(s.shared(), value),
    }
}

/// A key, by the W3C `code` the input bytes hold, went down or up.
pub fn key(s: &mut Session, down: bool) -> u32 {
    let code = String::from_utf8(std::mem::take(&mut s.bytes));
    let done = code
        .map_err(|_| {
            s.take_stamp();
            refusal::decode_error(invalid(0, "a key's code"))
        })
        .and_then(|code| {
            admit(s, (code, down), |sh, (c, d)| {
                sh.device(DeviceEvent::Key(c, d))
            })
        });
    s.done(done)
}

/// A pointer button, by the page's number for it (0 left, 1 middle, 2 right,
/// 3 back, 4 forward), went down or up.
pub fn button(s: &mut Session, button: u32, down: bool) -> u32 {
    use PointerButton::{Back, Forward, Left, Middle, Right};
    let done = match [Left, Middle, Right, Back, Forward].get(button as usize) {
        Some(&button) => admit(s, (button, down), |sh, (b, d)| {
            sh.device(DeviceEvent::Button(b, d))
        }),
        None => {
            s.take_stamp();
            Err(refusal::decode_error(invalid(0, "a pointer button")))
        }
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
            admit(s, at, |sh, at| sh.device(DeviceEvent::Pointer(at)))
        }
        None => {
            s.take_stamp();
            Err(refusal::decode_error(invalid(0, "a pointer's phase")))
        }
    };
    s.done(done)
}

/// A control of the page's own (a button through `press` and `release`), naming
/// the action the input bytes hold, held or let go: the world holds the action
/// while the control or a key bound to it does.
pub fn action(s: &mut Session, down: bool) -> u32 {
    let name = String::from_utf8(std::mem::take(&mut s.bytes));
    let done = name
        .map_err(|_| {
            s.take_stamp();
            refusal::decode_error(invalid(0, "an action's name"))
        })
        .and_then(|name| {
            admit(s, (name, down), |sh, (n, d)| {
                sh.device(DeviceEvent::Action(n, d))
            })
        });
    s.done(done)
}

/// The page gained or lost focus: a loss releases everything held.
pub fn focus(s: &mut Session, focused: bool) -> u32 {
    let done = admit(s, focused, |sh, f| sh.device(DeviceEvent::Focus(f)));
    s.done(done)
}

/// Replaces the bindings with the rows the input bytes hold, at the next tick,
/// releasing what they no longer bind as it was. Refuses, before changing
/// anything, a row of neither shape (naming both), and a control the bindings do
/// not know or bindings that overlap (with the input crate's refusal and its fix).
pub fn rebind(s: &mut Session) -> u32 {
    rebind_with_wheel::<true>(s)
}

fn available<const WHEEL: bool>(
    bindings: Bindings,
) -> Result<Bindings, exact_game_session::Refusal> {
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
pub fn rows(text: &[u8]) -> Result<Bindings, exact_game_session::Refusal> {
    rows_with(text, None)
}

fn rows_with(
    text: &[u8],
    previous: Option<&Bindings>,
) -> Result<Bindings, exact_game_session::Refusal> {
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
    let done = admit(s, on, |sh, on| sh.device(DeviceEvent::PointerLock(on)));
    s.done(done)
}
/// Admits relative motion in device units while the session owns capture.
pub fn motion(s: &mut Session, delta: [f64; 2]) -> u32 {
    let done = admit(s, delta, |sh, d| sh.device(DeviceEvent::Motion(d)));
    s.done(done)
}
/// Admits rightward and downward wheel travel in lines.
pub fn wheel(s: &mut Session, delta: [f64; 2]) -> u32 {
    let done = admit(s, delta, |sh, d| sh.device(DeviceEvent::Wheel(d)));
    s.done(done)
}

/// Accumulates a wheel callback in its source units against each axis’s CSS extent.
pub fn wheel_scaled(s: &mut Session, delta: [f64; 2], factors: [f64; 2]) -> u32 {
    let done = admit(s, (delta, factors), |sh, (d, f)| sh.wheel_scaled(d, f));
    s.done(done)
}

/// Opt-in gamepad WASM entry points (`LLP 1226.002 D3`, 0 B linked when unused).
pub fn pad_join(s: &mut Session, index: u32) -> u32 {
    let done = admit(s, index, |sh, i| {
        sh.device(DeviceEvent::Pad(
            i,
            exact_game_session::Pad::Joined(Player(0)),
        ))
    });
    s.done(done)
}

pub fn pad_leave(s: &mut Session, index: u32) -> u32 {
    let done = admit(s, index, |sh, i| {
        sh.device(DeviceEvent::Pad(i, exact_game_session::Pad::Left))
    });
    s.done(done)
}

pub fn pad_button(s: &mut Session, index: u32, button: u32, down: bool) -> u32 {
    let btn = match button {
        0 => exact_game_session::GamepadButton::South,
        1 => exact_game_session::GamepadButton::East,
        2 => exact_game_session::GamepadButton::West,
        3 => exact_game_session::GamepadButton::North,
        4 => exact_game_session::GamepadButton::L1,
        5 => exact_game_session::GamepadButton::R1,
        6 => exact_game_session::GamepadButton::L2,
        7 => exact_game_session::GamepadButton::R2,
        8 => exact_game_session::GamepadButton::Select,
        9 => exact_game_session::GamepadButton::Start,
        10 => exact_game_session::GamepadButton::L3,
        11 => exact_game_session::GamepadButton::R3,
        12 => exact_game_session::GamepadButton::Up,
        13 => exact_game_session::GamepadButton::Down,
        14 => exact_game_session::GamepadButton::Left,
        15 => exact_game_session::GamepadButton::Right,
        _ => exact_game_session::GamepadButton::Home,
    };
    let done = admit(s, (index, btn, down), |sh, (i, b, d)| {
        sh.device(DeviceEvent::Pad(i, exact_game_session::Pad::Button(b, d)))
    });
    s.done(done)
}

pub fn pad_axis(s: &mut Session, index: u32, axis: u32, value: f32) -> u32 {
    let ax = match axis {
        0 => exact_game_session::GamepadAxis::LeftX,
        1 => exact_game_session::GamepadAxis::LeftY,
        2 => exact_game_session::GamepadAxis::RightX,
        3 => exact_game_session::GamepadAxis::RightY,
        4 => exact_game_session::GamepadAxis::LeftTrigger,
        _ => exact_game_session::GamepadAxis::RightTrigger,
    };
    let done = admit(s, (index, ax, value), |sh, (i, a, v)| {
        sh.device(DeviceEvent::Pad(i, exact_game_session::Pad::Axis(a, v)))
    });
    s.done(done)
}

/// Opt-in WASM gamepad exports (`LLP 1226.002 D3`). Pages that do not invoke
/// this macro link zero bytes of gamepad handling (`P9`).
#[macro_export]
macro_rules! export_gamepad {
    () => {
        $crate::calls! {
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
    let done = admit(s, delta, |sh, d| sh.virtual_motion(d));
    s.done(done)
}
