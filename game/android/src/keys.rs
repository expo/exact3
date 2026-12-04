//! Android keycode -> W3C physical key code table and single-pointer filter (LLP 1183.014 N6).
//!
//! The engine speaks physical W3C key names (`KeyW`, `ArrowLeft`, `Space`, ...) and one
//! pointer per view; a second simultaneous touch finger is ignored, never merged into the first.

use exact_android_shell::{InputItem, KeyAction, PointerPhase};
use exact_game_core::PointerPhase as EnginePointerPhase;
use exact_game_hosted::{At, DeviceEvent, VIEW_ID};

/// Translate an Android `AKEYCODE_*` constant into its W3C physical key `code` name.
/// Returns `None` for unmapped system keys (volume, home, etc.).
pub fn android_keycode_to_w3c(keycode: i32) -> Option<&'static str> {
    match keycode {
        // Letters A..Z (AKEYCODE_A = 29 .. AKEYCODE_Z = 54)
        29 => Some("KeyA"),
        30 => Some("KeyB"),
        31 => Some("KeyC"),
        32 => Some("KeyD"),
        33 => Some("KeyE"),
        34 => Some("KeyF"),
        35 => Some("KeyG"),
        36 => Some("KeyH"),
        37 => Some("KeyI"),
        38 => Some("KeyJ"),
        39 => Some("KeyK"),
        40 => Some("KeyL"),
        41 => Some("KeyM"),
        42 => Some("KeyN"),
        43 => Some("KeyO"),
        44 => Some("KeyP"),
        45 => Some("KeyQ"),
        46 => Some("KeyR"),
        47 => Some("KeyS"),
        48 => Some("KeyT"),
        49 => Some("KeyU"),
        50 => Some("KeyV"),
        51 => Some("KeyW"),
        52 => Some("KeyX"),
        53 => Some("KeyY"),
        54 => Some("KeyZ"),
        // Digits 0..9 (AKEYCODE_0 = 7 .. AKEYCODE_9 = 16)
        7 => Some("Digit0"),
        8 => Some("Digit1"),
        9 => Some("Digit2"),
        10 => Some("Digit3"),
        11 => Some("Digit4"),
        12 => Some("Digit5"),
        13 => Some("Digit6"),
        14 => Some("Digit7"),
        15 => Some("Digit8"),
        16 => Some("Digit9"),
        // Navigation / arrows
        19 => Some("ArrowUp"),
        20 => Some("ArrowDown"),
        21 => Some("ArrowLeft"),
        22 => Some("ArrowRight"),
        // Common controls
        61 => Some("Tab"),
        62 => Some("Space"),
        66 => Some("Enter"),
        67 => Some("Backspace"),
        111 => Some("Escape"),
        112 => Some("Delete"),
        // Modifiers
        57 => Some("AltLeft"),
        58 => Some("AltRight"),
        59 => Some("ShiftLeft"),
        60 => Some("ShiftRight"),
        113 => Some("ControlLeft"),
        114 => Some("ControlRight"),
        117 => Some("MetaLeft"),
        118 => Some("MetaRight"),
        // Punctuation
        55 => Some("Comma"),
        56 => Some("Period"),
        68 => Some("Backquote"),
        69 => Some("Minus"),
        70 => Some("Equal"),
        71 => Some("BracketLeft"),
        72 => Some("BracketRight"),
        73 => Some("Backslash"),
        74 => Some("Semicolon"),
        75 => Some("Quote"),
        76 => Some("Slash"),
        // Function keys F1..F12 (131..=142)
        131 => Some("F1"),
        132 => Some("F2"),
        133 => Some("F3"),
        134 => Some("F4"),
        135 => Some("F5"),
        136 => Some("F6"),
        137 => Some("F7"),
        138 => Some("F8"),
        139 => Some("F9"),
        140 => Some("F10"),
        141 => Some("F11"),
        142 => Some("F12"),
        _ => None,
    }
}

/// Decoded host-ready input event carrying the platform's monotonic nanosecond timestamp.
#[derive(Debug, PartialEq)]
pub enum TranslatedInput {
    Device { time_ns: u64, event: DeviceEvent },
    Focus { time_ns: u64, focused: bool },
}

/// Tracks the single active pointer identifier so a second finger is ignored, not merged (N6).
#[derive(Debug, Default)]
pub struct InputTranslator {
    primary_pointer: Option<i32>,
}

impl InputTranslator {
    pub fn new() -> Self {
        Self {
            primary_pointer: None,
        }
    }

    /// Drop tracked primary pointer (e.g. after focus loss, Hide, or Restore; A14).
    pub fn reset(&mut self) {
        self.primary_pointer = None;
    }

    /// Translate one crossing `InputItem` using the current view density `scale`.
    pub fn translate(&mut self, item: InputItem, scale: f64) -> Option<TranslatedInput> {
        let ratio = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        match item {
            InputItem::Focus { focused, time_ns } => {
                if !focused {
                    self.primary_pointer = None;
                }
                Some(TranslatedInput::Focus { time_ns, focused })
            }
            InputItem::Key {
                key_code,
                action,
                repeat,
                time_ns,
                ..
            } => {
                if action == KeyAction::Down && repeat > 0 {
                    return None;
                }
                let code = android_keycode_to_w3c(key_code)?;
                let down = action == KeyAction::Down;
                Some(TranslatedInput::Device {
                    time_ns,
                    event: DeviceEvent::Key(code.to_owned(), down),
                })
            }
            InputItem::Pointer {
                pointer_id,
                phase,
                x_px,
                y_px,
                time_ns,
            } => {
                let engine_phase = match phase {
                    PointerPhase::Down => {
                        if self.primary_pointer.is_some() {
                            // N6: a second finger is ignored, not merged into the first.
                            return None;
                        }
                        self.primary_pointer = Some(pointer_id);
                        EnginePointerPhase::Down
                    }
                    PointerPhase::Move => {
                        if self.primary_pointer != Some(pointer_id) {
                            return None;
                        }
                        EnginePointerPhase::Move
                    }
                    PointerPhase::Up => {
                        if self.primary_pointer != Some(pointer_id) {
                            return None;
                        }
                        self.primary_pointer = None;
                        EnginePointerPhase::Up
                    }
                    PointerPhase::Cancel => {
                        self.primary_pointer?;
                        self.primary_pointer = None;
                        EnginePointerPhase::Cancel
                    }
                };
                Some(TranslatedInput::Device {
                    time_ns,
                    event: DeviceEvent::Pointer(At {
                        view: VIEW_ID,
                        at: [f64::from(x_px), f64::from(y_px)],
                        origin: [0.0, 0.0],
                        ratio,
                        phase: engine_phase,
                    }),
                })
            }
        }
    }
}
