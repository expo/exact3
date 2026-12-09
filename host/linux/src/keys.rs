//! The panel's keys (LLP 1231 D4). The system interface hands an app its buttons as
//! ordinary keyboard keys; the host names each as the web names that key, so that a
//! page's `keydown` handlers and `aria-keyshortcuts` read the same words here as on any
//! host.

use crate::remote::Direction;

/// A button of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// The D-pad's four directions.
    Arrow(Direction),
    /// The D-pad's centre.
    Ok,
    /// One step back.
    Back,
    /// The first soft key, whose legend is Esc.
    Escape,
    /// The other soft keys, left to right from 1: View, Power, Edit and Run.
    Soft(u8),
}

impl Key {
    /// The key a Linux key code is, as `linux/input-event-codes.h` numbers them: the arrows,
    /// Enter, Backspace, Escape, and Z X C V B for the five soft keys.
    pub fn of_code(code: u32) -> Option<Self> {
        Some(match code {
            103 => Self::Arrow(Direction::Up),
            108 => Self::Arrow(Direction::Down),
            105 => Self::Arrow(Direction::Left),
            106 => Self::Arrow(Direction::Right),
            28 | 96 => Self::Ok,
            14 => Self::Back,
            1 | 44 => Self::Escape,
            45 => Self::Soft(1),
            46 => Self::Soft(2),
            47 => Self::Soft(3),
            48 => Self::Soft(4),
            _ => return None,
        })
    }

    /// The key's name as UI Events names it (`KeyboardEvent.key`): what a `keydown`
    /// handler is given and what a chord of `aria-keyshortcuts` ends in. A soft key but
    /// the first is the letter the system interface sends for it, which is a key a chord
    /// may name. Back is the system's and has no name.
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::Arrow(Direction::Up) => "ArrowUp",
            Self::Arrow(Direction::Down) => "ArrowDown",
            Self::Arrow(Direction::Left) => "ArrowLeft",
            Self::Arrow(Direction::Right) => "ArrowRight",
            Self::Ok => "Enter",
            Self::Escape => "Escape",
            Self::Soft(1) => "x",
            Self::Soft(2) => "c",
            Self::Soft(3) => "v",
            Self::Soft(_) => "b",
            Self::Back => return None,
        })
    }
}

/// The named keys a chord may end in, beside a single character and F1 to F35.
const NAMED: [&str; 14] = [
    "Enter",
    "Tab",
    "Escape",
    "Backspace",
    "Delete",
    "Insert",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Home",
    "End",
    "PageUp",
    "PageDown",
];

/// Whether one chord as ARIA spells it (`K`, `Plus`, `F13`, `Meta+Shift+K`) is the key
/// `name` (`KeyboardEvent.key`) with no modifier held: the panel has none, so a chord
/// with one never is. The key is compared without case.
pub fn chord_matches(chord: &str, name: &str) -> bool {
    let key = match chord {
        "+" | "Plus" => "+",
        "Space" => " ",
        key => key,
    };
    let function = key
        .strip_prefix('F')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=35).contains(&n) && key == format!("F{n}"));
    if key.chars().count() != 1 && !NAMED.contains(&key) && !function {
        return false;
    }
    key.to_lowercase() == name.to_lowercase()
}
