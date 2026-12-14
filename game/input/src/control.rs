//! Physical devices, connections, standard-layout controls and raw host events.
use crate::bindings::BindingError;
use exact_game_core::Pointer;
/// An opaque host-supplied identifier for one connected input device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnectionId(pub u64);
/// The class of physical device a connection or prompt belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeviceKind {
    Keyboard,
    Gamepad,
    Pointer,
}
/// A physical device descriptor owned by the host; never enters a simulation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub kind: DeviceKind,
    pub name: String,
}
impl Device {
    pub fn new(kind: DeviceKind, name: impl Into<String>) -> Self {
        let name = name.into();
        Self { kind, name }
    }
    pub fn keyboard(n: impl Into<String>) -> Self {
        Self::new(DeviceKind::Keyboard, n)
    }
    pub fn gamepad(n: impl Into<String>) -> Self {
        Self::new(DeviceKind::Gamepad, n)
    }
    pub fn pointer(n: impl Into<String>) -> Self {
        Self::new(DeviceKind::Pointer, n)
    }
}
macro_rules! named_enum {
    ($(#[$m:meta])* pub enum $ty:ident { $($v:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, exact_game_core::Data)]
        pub enum $ty { $($v),+ }
        impl $ty {
            pub fn as_str(self) -> &'static str { match self { $(Self::$v => $s),+ } }
            pub const ALL: &'static [Self] = &[$(Self::$v),+];
            pub fn parse(s: &str) -> Option<Self> { Self::ALL.iter().copied().find(|v| v.as_str() == s) }
        }
    };
    ($(#[$m:meta])* pub enum $ty:ident : $ax:ident { $($v:ident = $s:literal => [$($a:ident),+]),+ $(,)? }) => {
        named_enum! { $(#[$m])* pub enum $ty { $($v = $s),+ } }
        impl $ty {
            pub(crate) fn axes(self) -> &'static [$ax] { match self { $(Self::$v => &[$($ax::$a),+]),+ } }
        }
    };
}
macro_rules! controls {
    (
        keys: [$($key:literal),+ $(,)?],
        buttons: [$($button:ident = $button_name:literal),+ $(,)?],
        pointers: [$($pointer:ident = $pointer_name:literal),+ $(,)?],
        motion: $motion:literal, travel: $travel:literal,
        wheel: [$($wheel:ident = $wheel_name:literal),+ $(,)?],
        axes: [$($axis:ident = $axis_name:literal),+ $(,)?],
        sources: [$($source:ident = $source_name:literal => [$($part:ident),+]);+ $(;)?]
    ) => {
        named_enum! { /// Standard-layout gamepad buttons (W3C Gamepad API mapping).
            pub enum GamepadButton { $($button = $button_name),+ } }
        named_enum! { /// Standard pointer buttons.
            pub enum PointerButton { $($pointer = $pointer_name),+ } }
        named_enum! { /// Standard-layout scalar gamepad axes (`+x` right, `+y` up).
            pub enum GamepadAxis { $($axis = $axis_name),+ } }
        named_enum! { /// Bindable gamepad axis sources.
            pub enum AxisSource : GamepadAxis {
                $($source = $source_name => [$($part),+]),+
            }
        }
        named_enum! { /// A digital wheel step in one direction.
            pub enum Wheel { $($wheel = $wheel_name),+ } }
        named_enum! { /// A pointer axis whose value is a displacement during one tick.
            pub enum RelativeAxis { Motion = $motion, Wheel = $travel } }
        pub const POINTER_MOTION: &str = $motion;
        /// A digital binding source for keys, buttons and directional wheel steps.
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Control {
            Key(String),
            GamepadButton(GamepadButton),
            PointerButton(PointerButton),
            Wheel(Wheel),
        }
        impl Control {
            /// Every accepted binding source name, generated from the acceptance table.
            pub const ALL: &'static str = concat!(
                $($key, " ",)+ $($button_name, " ",)+ $($pointer_name, " ",)+
                $($source_name, " ",)+ $($wheel_name, " ",)+ $motion, " ", $travel,
            );
            pub fn kind(&self) -> DeviceKind {
                match self {
                    Self::Key(_) => DeviceKind::Keyboard,
                    Self::GamepadButton(_) => DeviceKind::Gamepad,
                    Self::Wheel(_) | Self::PointerButton(_) => DeviceKind::Pointer,
                }
            }
            pub fn as_str(&self) -> &str {
                match self {
                    Self::Key(c) => c,
                    Self::GamepadButton(b) => b.as_str(),
                    Self::PointerButton(b) => b.as_str(),
                    Self::Wheel(b) => b.as_str(),
                }
            }
            pub fn parse(name: &str) -> Result<Self, BindingError> {
                GamepadButton::parse(name)
                    .map(Self::GamepadButton)
                    .or_else(|| Wheel::parse(name).map(Self::Wheel))
                    .or_else(|| PointerButton::parse(name).map(Self::PointerButton))
                    .or_else(|| is_known_key_code(name).then(|| Self::Key(name.into())))
                    .ok_or_else(|| BindingError::UnknownControl(name.into()))
            }

        }
        pub(crate) const KEYS: &[&str] = &[$($key),+];
        pub(crate) fn is_known_key_code(name: &str) -> bool { key_number(name).is_some() }
        #[cfg(test)]
        pub(crate) fn is_known_control(name: &str) -> bool {
            is_known_key_code(name) || GamepadButton::parse(name).is_some()
                || Wheel::parse(name).is_some() || RelativeAxis::parse(name).is_some() || PointerButton::parse(name).is_some() || AxisSource::parse(name).is_some()
        }
    };
}

controls! {
    keys: [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK", "KeyL", "KeyM",
        "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV", "KeyW", "KeyX", "KeyY", "KeyZ",
        "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9",
        "Numpad0", "Numpad1", "Numpad2", "Numpad3", "Numpad4", "Numpad5", "Numpad6", "Numpad7", "Numpad8", "Numpad9",
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
        "AltLeft", "AltRight", "ArrowDown", "ArrowLeft", "ArrowRight", "ArrowUp", "Backquote", "Backslash", "Backspace", "BracketLeft", "BracketRight", "CapsLock", "Comma", "ControlLeft", "ControlRight", "Delete", "End", "Enter", "Equal", "Escape", "Home", "Insert", "IntlBackslash", "MetaLeft", "MetaRight", "Minus", "NumpadAdd", "NumpadDecimal", "NumpadDivide", "NumpadEnter", "NumpadEqual", "NumpadMultiply", "NumpadSubtract", "PageDown", "PageUp", "Period", "Quote", "Semicolon", "ShiftLeft", "ShiftRight", "Slash", "Space", "Tab",
    ],
    buttons: [South = "GamepadSouth", East = "GamepadEast", West = "GamepadWest", North = "GamepadNorth", L1 = "GamepadL1", R1 = "GamepadR1", L2 = "GamepadL2", R2 = "GamepadR2", Select = "GamepadSelect", Start = "GamepadStart", L3 = "GamepadL3", R3 = "GamepadR3", Up = "GamepadUp", Down = "GamepadDown", Left = "GamepadLeft", Right = "GamepadRight", Home = "GamepadHome"],
    pointers: [Left = "MouseLeft", Right = "MouseRight", Middle = "MouseMiddle", Back = "MouseBack", Forward = "MouseForward"],
    motion: "PointerMotion", travel: "WheelTravel",
    wheel: [Up = "WheelUp", Down = "WheelDown", Left = "WheelLeft", Right = "WheelRight"],
    axes: [LeftX = "GamepadLeftX", LeftY = "GamepadLeftY", RightX = "GamepadRightX", RightY = "GamepadRightY", LeftTrigger = "GamepadLeftTrigger", RightTrigger = "GamepadRightTrigger"],
    sources: [LeftStick = "GamepadLeftStick" => [LeftX, LeftY]; RightStick = "GamepadRightStick" => [RightX, RightY]; Triggers = "GamepadTriggers" => [LeftTrigger, RightTrigger]; LeftX = "GamepadLeftX" => [LeftX]; LeftY = "GamepadLeftY" => [LeftY]; RightX = "GamepadRightX" => [RightX]; RightY = "GamepadRightY" => [RightY]; LeftTrigger = "GamepadLeftTrigger" => [LeftTrigger]; RightTrigger = "GamepadRightTrigger" => [RightTrigger]]
}

#[cfg(not(any(
    exact_delivery_refusals,
    exact_input_delivery_refusals,
    all(target_arch = "wasm32", not(debug_assertions))
)))]
pub(crate) const MAX_CONTROL_NAME: usize = 128;

#[cfg(not(any(
    exact_delivery_refusals,
    exact_input_delivery_refusals,
    all(target_arch = "wasm32", not(debug_assertions))
)))]
pub(crate) fn nearest_controls(given: &str) -> Vec<&'static str> {
    let distance = |candidate: &str| {
        let bytes = given.as_bytes();
        let key = bytes
            .get(..3)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"Key"))
            && bytes[3..].eq_ignore_ascii_case(candidate.as_bytes());
        let arrow = candidate.as_bytes().starts_with(b"Arrow")
            && candidate.as_bytes()[5..].eq_ignore_ascii_case(bytes);
        if key || arrow {
            return 0;
        }
        let mut previous = [0usize; MAX_CONTROL_NAME + 1];
        let mut next = [0usize; MAX_CONTROL_NAME + 1];
        for (column, value) in previous[..=candidate.len()].iter_mut().enumerate() {
            *value = column;
        }
        for (row, left) in given.bytes().enumerate() {
            next[0] = row + 1;
            for (column, right) in candidate.bytes().enumerate() {
                next[column + 1] = (next[column] + 1)
                    .min(previous[column + 1] + 1)
                    .min(previous[column] + usize::from(left != right));
            }
            std::mem::swap(&mut previous, &mut next);
        }
        previous[candidate.len()]
    };
    let mut nearest = Vec::<(usize, &'static str)>::new();
    for candidate in Control::ALL.split_whitespace() {
        let score = distance(candidate);
        let at = nearest
            .iter()
            .position(|&(old, name)| (score, candidate) < (old, name))
            .unwrap_or(nearest.len());
        nearest.insert(at, (score, candidate));
        nearest.truncate(3);
    }
    nearest.into_iter().map(|(_, name)| name).collect()
}
/// Four physical keyboard keys `[up, down, left, right]` forming one 2D axis.
pub type CompositeKeys = [String; 4];
/// A raw device event delivered by the host for one connection.
#[derive(Clone, Debug, PartialEq)]
pub enum RawEvent {
    Key {
        code: String,
        down: bool,
    },
    GamepadButton {
        button: GamepadButton,
        down: bool,
    },
    GamepadAxis {
        axis: GamepadAxis,
        value: f32,
    },
    PointerButton {
        button: PointerButton,
        down: bool,
    },
    Pointer(Pointer),
    /// Summed motion for one tick, in signed sixty-fourths, right and down positive.
    Motion([i32; 2]),
    /// Whole wheel lines for one tick, right and down positive.
    Wheel([i32; 2]),
    /// Signed wheel displacement over one tick, in lines, right and down positive.
    WheelTravel([f32; 2]),
}
/// A physical control and device kind for a UI prompt glyph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub kind: DeviceKind,
    pub control: String,
}

pub(crate) const BUTTON_BASE: u16 = KEYS.len() as u16;
pub(crate) const POINTER_BASE: u16 = BUTTON_BASE + GamepadButton::ALL.len() as u16;
pub(crate) const AXIS_BASE: u16 = POINTER_BASE + PointerButton::ALL.len() as u16;
pub(crate) const WHEEL_BASE: u16 = AXIS_BASE + GamepadAxis::ALL.len() as u16;
pub(crate) const MOTION: u16 = WHEEL_BASE + Wheel::ALL.len() as u16;
pub(crate) fn key_number(name: &str) -> Option<u16> {
    KEYS.iter().position(|&key| key == name).map(|i| i as u16)
}
pub(crate) fn channel(number: u16) -> u16 {
    if number == BUTTON_BASE + GamepadButton::L2 as u16 {
        return AXIS_BASE + GamepadAxis::LeftTrigger as u16;
    }
    if number == BUTTON_BASE + GamepadButton::R2 as u16 {
        return AXIS_BASE + GamepadAxis::RightTrigger as u16;
    }
    number
}
pub(crate) fn control_kind(number: u16) -> DeviceKind {
    if number < BUTTON_BASE {
        DeviceKind::Keyboard
    } else if number < POINTER_BASE {
        DeviceKind::Gamepad
    } else {
        DeviceKind::Pointer
    }
}
pub(crate) fn control_name(number: u16) -> &'static str {
    if number < BUTTON_BASE {
        KEYS[number as usize]
    } else if number < POINTER_BASE {
        GamepadButton::ALL[(number - BUTTON_BASE) as usize].as_str()
    } else if number >= WHEEL_BASE {
        Wheel::ALL[(number - WHEEL_BASE) as usize].as_str()
    } else {
        PointerButton::ALL[(number - POINTER_BASE) as usize].as_str()
    }
}
impl Control {
    pub(crate) fn number(&self) -> Option<u16> {
        Some(match self {
            Self::Key(code) => return key_number(code),
            Self::GamepadButton(button) => BUTTON_BASE + *button as u16,
            Self::Wheel(wheel) => WHEEL_BASE + *wheel as u16,
            Self::PointerButton(button) => POINTER_BASE + *button as u16,
        })
    }
}
