//! Bounded input and focus stream crossing between the main thread and frame thread (LLP 1183.014 N6).
//!
//! Capacity is settled before the world owns an input:
//! - Pending moves for a pointer coalesce in place without crossing focus transitions.
//! - A down (pointer or key) is admitted only when room remains for its own release.
//! - Focus transitions travel in the same ordered stream, with a reserved slot for
//!   focus loss so it is never refused.

use std::collections::VecDeque;

/// Maximum live inputs held in the crossing queue (matches `exact_game_host::MAX_INPUTS`).
pub const MAX_INPUT_QUEUE: usize = 64;
/// Extra reserved slot for a focus-loss transition so it is never dropped.
pub const MAX_INPUT_QUEUE_WITH_LOSS: usize = MAX_INPUT_QUEUE + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerPhase {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Down,
    Up,
}

/// One timestamped input or focus transition in the platform's monotonic nanosecond clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputItem {
    Pointer {
        pointer_id: i32,
        phase: PointerPhase,
        x_px: f32,
        y_px: f32,
        time_ns: u64,
    },
    Key {
        key_code: i32,
        scan_code: i32,
        action: KeyAction,
        repeat: i32,
        time_ns: u64,
    },
    Focus {
        focused: bool,
        time_ns: u64,
    },
}

/// Historical or current pointer sample extracted from an Android `MotionEvent`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerSample {
    pub pointer_id: i32,
    pub phase: PointerPhase,
    pub x_px: f32,
    pub y_px: f32,
    pub time_ns: u64,
}

/// Bounded crossing input queue enforcing N6's coalescing and reservation laws.
#[derive(Debug, Default)]
pub struct InputQueue {
    items: VecDeque<InputItem>,
    active_pointers: Vec<i32>,
    active_keys: Vec<i32>,
    dropped_downs: u64,
    dropped_moves: u64,
}

impl InputQueue {
    pub fn new() -> Self {
        Self {
            items: VecDeque::with_capacity(MAX_INPUT_QUEUE_WITH_LOSS),
            active_pointers: Vec::new(),
            active_keys: Vec::new(),
            dropped_downs: 0,
            dropped_moves: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn dropped_downs(&self) -> u64 {
        self.dropped_downs
    }

    pub fn dropped_moves(&self) -> u64 {
        self.dropped_moves
    }

    fn reserved_releases(&self) -> usize {
        self.active_pointers.len() + self.active_keys.len()
    }

    /// Admit a pointer sample. Returns `true` if admitted or coalesced.
    pub fn push_pointer(&mut self, sample: PointerSample) -> bool {
        match sample.phase {
            PointerPhase::Move => {
                // Coalesce with the most recent pending Move for this pointer, never
                // reordering across a Focus transition or a Down/Up/Cancel for it.
                for item in self.items.iter_mut().rev() {
                    match item {
                        InputItem::Focus { .. } => break,
                        InputItem::Pointer {
                            pointer_id,
                            phase,
                            x_px,
                            y_px,
                            time_ns,
                        } if *pointer_id == sample.pointer_id => {
                            if *phase == PointerPhase::Move {
                                *x_px = sample.x_px;
                                *y_px = sample.y_px;
                                *time_ns = sample.time_ns;
                                return true;
                            }
                            break;
                        }
                        _ => {}
                    }
                }
                if self.items.len() + self.reserved_releases() >= MAX_INPUT_QUEUE {
                    self.dropped_moves = self.dropped_moves.saturating_add(1);
                    return false;
                }
                self.items.push_back(InputItem::Pointer {
                    pointer_id: sample.pointer_id,
                    phase: PointerPhase::Move,
                    x_px: sample.x_px,
                    y_px: sample.y_px,
                    time_ns: sample.time_ns,
                });
                true
            }
            PointerPhase::Down => {
                let already_down = self.active_pointers.contains(&sample.pointer_id);
                let needed = if already_down { 1 } else { 2 };
                if self.items.len() + self.reserved_releases() + needed > MAX_INPUT_QUEUE {
                    self.dropped_downs = self.dropped_downs.saturating_add(1);
                    return false;
                }
                if !already_down {
                    self.active_pointers.push(sample.pointer_id);
                }
                self.items.push_back(InputItem::Pointer {
                    pointer_id: sample.pointer_id,
                    phase: PointerPhase::Down,
                    x_px: sample.x_px,
                    y_px: sample.y_px,
                    time_ns: sample.time_ns,
                });
                true
            }
            PointerPhase::Up | PointerPhase::Cancel => {
                if sample.phase == PointerPhase::Cancel {
                    self.active_pointers.clear();
                } else if let Some(pos) = self
                    .active_pointers
                    .iter()
                    .position(|&id| id == sample.pointer_id)
                {
                    self.active_pointers.swap_remove(pos);
                } else if self.items.len() >= MAX_INPUT_QUEUE {
                    // Orphan release for an un-admitted down when full: nothing to release.
                    return false;
                }
                self.items.push_back(InputItem::Pointer {
                    pointer_id: sample.pointer_id,
                    phase: sample.phase,
                    x_px: sample.x_px,
                    y_px: sample.y_px,
                    time_ns: sample.time_ns,
                });
                true
            }
        }
    }

    /// Admit a motion batch: historical samples oldest first (each forced to `Move`),
    /// followed by the current sample(s).
    pub fn push_motion_batch(&mut self, historical: &[PointerSample], current: &[PointerSample]) {
        for sample in historical {
            let mut hist = *sample;
            hist.phase = PointerPhase::Move;
            self.push_pointer(hist);
        }
        for sample in current {
            self.push_pointer(*sample);
        }
    }

    /// Admit a key event. Returns `true` if admitted.
    pub fn push_key(
        &mut self,
        key_code: i32,
        scan_code: i32,
        action: KeyAction,
        repeat: i32,
        time_ns: u64,
    ) -> bool {
        match action {
            KeyAction::Down => {
                // Ignore OS auto-repeat downs; only fresh presses reserve a release slot.
                if repeat > 0 {
                    return false;
                }
                let already_down = self.active_keys.contains(&key_code);
                let needed = if already_down { 1 } else { 2 };
                if self.items.len() + self.reserved_releases() + needed > MAX_INPUT_QUEUE {
                    self.dropped_downs = self.dropped_downs.saturating_add(1);
                    return false;
                }
                if !already_down {
                    self.active_keys.push(key_code);
                }
                self.items.push_back(InputItem::Key {
                    key_code,
                    scan_code,
                    action,
                    repeat,
                    time_ns,
                });
                true
            }
            KeyAction::Up => {
                if let Some(pos) = self.active_keys.iter().position(|&k| k == key_code) {
                    self.active_keys.swap_remove(pos);
                } else if self.items.len() >= MAX_INPUT_QUEUE {
                    return false;
                }
                self.items.push_back(InputItem::Key {
                    key_code,
                    scan_code,
                    action,
                    repeat,
                    time_ns,
                });
                true
            }
        }
    }

    /// Admit a focus transition in stream order. Focus loss uses the dedicated
    /// `MAX_INPUT_QUEUE_WITH_LOSS` slot and is never refused.
    pub fn push_focus(&mut self, focused: bool, time_ns: u64) -> bool {
        if !focused {
            self.active_pointers.clear();
            self.active_keys.clear();
            if self.items.len() >= MAX_INPUT_QUEUE_WITH_LOSS {
                // Evict the oldest pending Move if needed to guarantee Focus(false) fits.
                if let Some(pos) = self.items.iter().position(|i| {
                    matches!(
                        i,
                        InputItem::Pointer {
                            phase: PointerPhase::Move,
                            ..
                        }
                    )
                }) {
                    self.items.remove(pos);
                    self.dropped_moves = self.dropped_moves.saturating_add(1);
                } else {
                    self.items.pop_back();
                }
            }
            self.items.push_back(InputItem::Focus {
                focused: false,
                time_ns,
            });
            return true;
        }
        if self.items.len() + self.reserved_releases() >= MAX_INPUT_QUEUE {
            return false;
        }
        self.items.push_back(InputItem::Focus {
            focused: true,
            time_ns,
        });
        true
    }

    /// Drain all queued items in exact admission order.
    pub fn drain(&mut self, out: &mut Vec<InputItem>) {
        out.extend(self.items.drain(..));
    }

    /// Clear tracked active presses after a mount, Show, or Restore (A14).
    pub fn reset_tracked_presses(&mut self) {
        self.active_pointers.clear();
        self.active_keys.clear();
    }
}

/// Derives effective focus (`resumed && window_focused`) regardless of callback order (N6 / §5 Q6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FocusTracker {
    resumed: bool,
    window_focused: bool,
    effective: bool,
}

impl FocusTracker {
    pub const fn new() -> Self {
        Self {
            resumed: false,
            window_focused: false,
            effective: false,
        }
    }

    pub const fn effective(&self) -> bool {
        self.effective
    }

    /// Update the Activity resumed state; returns `Some(new_focus)` when effective focus changes.
    pub fn set_resumed(&mut self, resumed: bool) -> Option<bool> {
        self.resumed = resumed;
        self.recompute()
    }

    /// Update the window focus state; returns `Some(new_focus)` when effective focus changes.
    pub fn set_window_focused(&mut self, focused: bool) -> Option<bool> {
        self.window_focused = focused;
        self.recompute()
    }

    fn recompute(&mut self) -> Option<bool> {
        let next = self.resumed && self.window_focused;
        if next != self.effective {
            self.effective = next;
            Some(next)
        } else {
            None
        }
    }
}
