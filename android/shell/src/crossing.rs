//! Thread-safe crossing between the Android main thread and the frame thread (LLP 1183.014 N4, N5, N8).
//!
//! Generic over the owned window handle `W` so all concurrency, wake, timeout,
//! and lifecycle ordering laws run with real threads on the build machine.

use crate::facts::{compute_view_facts, ComputedViewFacts, RawViewFacts, ViewInsets};
use crate::input::{FocusTracker, InputItem, InputQueue, KeyAction, PointerSample};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Bound for `surfaceDestroyed` waiting on the frame thread to detach (LLP 1187.001 B2, N4).
pub const WINDOW_END_BOUND: Duration = Duration::from_secs(1);

/// Maximum unconsumed lifecycle edges buffered before applying the overflow law (N5).
pub const MAX_LIFECYCLE_EDGES: usize = 64;

/// Strictly monotonic identity assigned to each handed-over surface window (N4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub u64);

/// Activity lifecycle edge delivered in exact arrival order (N5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleKind {
    Start = 0,
    Resume = 1,
    Pause = 2,
    Stop = 3,
    Destroy = 4,
}

impl LifecycleKind {
    pub fn from_ordinal(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::Start),
            1 => Some(Self::Resume),
            2 => Some(Self::Pause),
            3 => Some(Self::Stop),
            4 => Some(Self::Destroy),
            _ => None,
        }
    }
}

/// One timestamped lifecycle transition in arrival order (N5, N8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LifecycleEdge {
    pub kind: LifecycleKind,
    pub wall_time_ns: u64,
    pub boot_time_ns: u64,
}

/// Host-neutral pressure level mirrored from NDK thermal and Android trim callbacks (N8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum PressureLevel {
    #[default]
    Nominal,
    Fair,
    Serious,
    Critical,
}

impl PressureLevel {
    /// Map Android NDK `AThermal_getCurrentThermalStatus` constants (N8).
    /// `NONE=0 -> Nominal`, `LIGHT=1 -> Fair`, `MODERATE=2 -> Serious`, `SEVERE=3+ -> Critical`.
    pub const fn from_ndk_thermal(status: i32) -> Self {
        match status {
            i32::MIN..=0 => Self::Nominal,
            1 => Self::Fair,
            2 => Self::Serious,
            _ => Self::Critical,
        }
    }

    /// Map Android `ComponentCallbacks2` trim levels (N8).
    /// API 33 running levels (5/10/15) map to Fair/Serious/Critical; UI_HIDDEN (20) and
    /// background levels (40/60/80) leave visible memory pressure Nominal.
    pub const fn from_android_trim(level: i32) -> Option<Self> {
        match level {
            5 => Some(Self::Fair),      // TRIM_MEMORY_RUNNING_MODERATE
            10 => Some(Self::Serious),  // TRIM_MEMORY_RUNNING_LOW
            15 => Some(Self::Critical), // TRIM_MEMORY_RUNNING_CRITICAL
            _ => None,
        }
    }
}

/// Result of `surface_destroyed` waiting on the frame thread (N4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndWaitResult {
    /// The frame thread released the window (or it was never attached / already superseded).
    Released,
    /// The wait reached its bound; `pending_end` remains set for the frame thread.
    TimedOut,
}

/// Per-Activity A12/N8 wall clock: Unix epoch read once at launch plus `CLOCK_BOOTTIME` delta.
#[derive(Clone, Copy, Debug)]
pub struct WallClock {
    unix_launch_ns: u64,
    boot_launch_ns: u64,
}

impl WallClock {
    pub const fn new(unix_launch_ns: u64, boot_launch_ns: u64) -> Self {
        Self {
            unix_launch_ns,
            boot_launch_ns,
        }
    }

    pub const fn wall_at(self, boot_time_ns: u64) -> u64 {
        self.unix_launch_ns
            .saturating_add(boot_time_ns.saturating_sub(self.boot_launch_ns))
    }
}

/// Static launch metadata handed once to the frame thread (N5).
#[derive(Clone, Debug)]
pub struct LaunchInfo {
    pub game_name: Option<String>,
    pub files_dir: String,
    pub wall_clock: WallClock,
}

/// One window hand-over package from the main thread to the frame thread.
#[derive(Debug)]
pub struct NewWindow<W> {
    pub id: WindowId,
    pub window: W,
    pub facts: ComputedViewFacts,
    pub wall_time_ns: u64,
    pub boot_time_ns: u64,
}

/// Everything drained by the frame thread in one non-blocking lock acquisition (N4).
#[derive(Debug)]
pub struct FrameBatch<W> {
    /// Highest window id whose `surfaceDestroyed` is currently pending.
    pub pending_end: Option<WindowId>,
    /// Newly created window waiting to be attached (newest replaces an unconsumed older one).
    pub new_window: Option<NewWindow<W>>,
    /// Latest view facts (size, density, or insets) for the named window.
    pub facts: Option<(WindowId, ComputedViewFacts)>,
    /// Ordered, unmerged lifecycle edges.
    pub lifecycle: Vec<LifecycleEdge>,
    /// Number of middle lifecycle edges dropped if the frame thread stalled past `MAX_LIFECYCLE_EDGES`.
    pub lifecycle_overflow: u32,
    /// Ordered input and focus stream.
    pub inputs: Vec<InputItem>,
    /// Updated `(memory, thermal)` pressure pair if either changed.
    pub pressure: Option<(PressureLevel, PressureLevel)>,
    /// Sticky Activity destroy flag (never lost even under lifecycle overflow).
    pub destroyed: bool,
    /// Count of `surfaceDestroyed` waits that exceeded their bound.
    pub window_end_timeouts: u64,
}

/// Registered level-triggered frame-thread wake callback (N4, N5, N10).
pub type WakeFn = Arc<dyn Fn() + Send + Sync>;

struct Inner<W> {
    next_window_id: u64,
    latest_window_id: WindowId,
    /// Window currently handed to the frame thread (taken via `poll_batch`), if any.
    active_window_id: Option<WindowId>,
    /// Unconsumed new window waiting for the frame thread.
    pending_window: Option<NewWindow<W>>,
    /// Unconsumed latest view facts.
    pending_facts: Option<(WindowId, ComputedViewFacts)>,
    /// Cached latest raw facts so an insets-only or density-only callback can emit new facts (N5).
    last_raw_facts: Option<RawViewFacts>,

    /// Sticky non-queue window end predicate (N4). Stays `Some` until `completed_end >= id`.
    pending_end: Option<WindowId>,
    /// Highest window id whose release the frame thread has completed.
    completed_end: WindowId,
    window_end_timeouts: u64,

    /// Ordered, unmerged lifecycle edges (N5).
    lifecycle: VecDeque<LifecycleEdge>,
    lifecycle_overflow: u32,
    destroyed: bool,
    frame_thread_exited: bool,

    focus: FocusTracker,
    inputs: InputQueue,

    memory_pressure: PressureLevel,
    thermal_pressure: PressureLevel,
    pressure_dirty: bool,

    startup_error: Option<String>,
    wake: Option<WakeFn>,
}

impl<W> Inner<W> {
    fn has_pending_work(&self) -> bool {
        self.pending_end.is_some()
            || self.pending_window.is_some()
            || self.pending_facts.is_some()
            || !self.lifecycle.is_empty()
            || !self.inputs.is_empty()
            || self.pressure_dirty
            || self.destroyed
    }
}

/// Shared main-thread ↔ frame-thread crossing state (N4, N5).
pub struct Crossing<W: Send + 'static> {
    launch: LaunchInfo,
    bound: Duration,
    state: Mutex<Inner<W>>,
    end_cv: Condvar,
}

impl<W: Send + 'static> Crossing<W> {
    pub fn new(launch: LaunchInfo, initial_thermal: PressureLevel) -> Arc<Self> {
        Self::with_bound(launch, initial_thermal, WINDOW_END_BOUND)
    }

    pub fn with_bound(
        launch: LaunchInfo,
        initial_thermal: PressureLevel,
        bound: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            launch,
            bound,
            state: Mutex::new(Inner {
                next_window_id: 1,
                latest_window_id: WindowId(0),
                active_window_id: None,
                pending_window: None,
                pending_facts: None,
                last_raw_facts: None,
                pending_end: None,
                completed_end: WindowId(0),
                window_end_timeouts: 0,
                lifecycle: VecDeque::with_capacity(MAX_LIFECYCLE_EDGES),
                lifecycle_overflow: 0,
                destroyed: false,
                frame_thread_exited: false,
                focus: FocusTracker::new(),
                inputs: InputQueue::new(),
                memory_pressure: PressureLevel::Nominal,
                thermal_pressure: initial_thermal,
                pressure_dirty: true,
                startup_error: None,
                wake: None,
            }),
            end_cv: Condvar::new(),
        })
    }

    pub fn launch_info(&self) -> &LaunchInfo {
        &self.launch
    }

    /// Register the frame thread's level-triggered wake callback (N4, N5, N10).
    /// Immediately fires the wake if any event arrived before registration.
    pub fn register_wake(&self, wake: WakeFn) {
        let should_fire = {
            let mut g = self.state.lock().unwrap();
            g.wake = Some(Arc::clone(&wake));
            g.has_pending_work()
        };
        if should_fire {
            wake();
        }
    }

    fn signal_wake(wake: Option<WakeFn>) {
        if let Some(w) = wake {
            w();
        }
    }

    /// Main thread: hand over a newly created `ANativeWindow` with its initial facts.
    pub fn surface_created(&self, window: W, raw: RawViewFacts, boot_time_ns: u64) -> WindowId {
        let computed = compute_view_facts(raw);
        let wall_time_ns = self.launch.wall_clock.wall_at(boot_time_ns);
        let (id, wake) = {
            let mut g = self.state.lock().unwrap();
            let id = WindowId(g.next_window_id);
            g.next_window_id += 1;
            g.latest_window_id = id;
            g.last_raw_facts = Some(raw);
            // If an earlier unconsumed window is replaced before the frame thread
            // took it, advance `completed_end` past that superseded window so a late
            // surfaceDestroyed on it never blocks or acknowledges the newer window.
            if let Some(superseded) = g.pending_window.take() {
                if g.completed_end < superseded.id {
                    g.completed_end = superseded.id;
                }
                self.end_cv.notify_all();
            }
            g.pending_window = Some(NewWindow {
                id,
                window,
                facts: computed,
                wall_time_ns,
                boot_time_ns,
            });
            g.pending_facts = None;
            (id, g.wake.clone())
        };
        Self::signal_wake(wake);
        id
    }

    /// Main thread: update surface pixel dimensions, density, and insets for `window_id`.
    pub fn surface_changed(&self, window_id: WindowId, raw: RawViewFacts) {
        let computed = compute_view_facts(raw);
        let wake = {
            let mut g = self.state.lock().unwrap();
            if window_id != g.latest_window_id {
                return;
            }
            g.last_raw_facts = Some(raw);
            if let Some(pending) = g.pending_window.as_mut() {
                if pending.id == window_id {
                    pending.facts = computed;
                }
            }
            g.pending_facts = Some((window_id, computed));
            g.wake.clone()
        };
        Self::signal_wake(wake);
    }

    /// Main thread: insets or density changed without a surface pixel resize (N5, N7).
    pub fn insets_changed(&self, density: f32, safe_insets_px: ViewInsets) {
        let wake = {
            let mut g = self.state.lock().unwrap();
            let Some(mut raw) = g.last_raw_facts else {
                return;
            };
            raw.density = density;
            raw.safe_insets_px = safe_insets_px;
            g.last_raw_facts = Some(raw);
            let computed = compute_view_facts(raw);
            let id = g.latest_window_id;
            if let Some(pending) = g.pending_window.as_mut() {
                if pending.id == id {
                    pending.facts = computed;
                }
            }
            g.pending_facts = Some((id, computed));
            g.wake.clone()
        };
        Self::signal_wake(wake);
    }

    /// Main thread: `surfaceDestroyed` for `window_id`. Blocks up to `bound` (1 s)
    /// until the frame thread completes release of `window_id` (N4, B2).
    pub fn surface_destroyed(&self, window_id: WindowId) -> EndWaitResult {
        if window_id.0 == 0 {
            return EndWaitResult::Released;
        }
        let wake = {
            let mut g = self.state.lock().unwrap();
            if g.completed_end >= window_id || g.frame_thread_exited {
                return EndWaitResult::Released;
            }
            // If this window was never picked up by the frame thread, drop it and
            // complete immediately only if no older window is still active.
            if g.pending_window.as_ref().is_some_and(|w| w.id == window_id) {
                g.pending_window = None;
                if g.active_window_id.is_none() {
                    g.completed_end = g.completed_end.max(window_id);
                    self.end_cv.notify_all();
                    return EndWaitResult::Released;
                }
            }
            g.pending_end = Some(g.pending_end.map_or(window_id, |prev| prev.max(window_id)));
            g.wake.clone()
        };
        Self::signal_wake(wake);

        let deadline = Instant::now() + self.bound;
        let mut g = self.state.lock().unwrap();
        loop {
            if g.completed_end >= window_id || g.frame_thread_exited {
                return EndWaitResult::Released;
            }
            let now = Instant::now();
            if now >= deadline {
                // N4: missed bound leaves `pending_end` true and counts the timeout.
                g.window_end_timeouts = g.window_end_timeouts.saturating_add(1);
                return EndWaitResult::TimedOut;
            }
            let (guard, timeout) = self.end_cv.wait_timeout(g, deadline - now).unwrap();
            g = guard;
            if timeout.timed_out() && g.completed_end < window_id && !g.frame_thread_exited {
                g.window_end_timeouts = g.window_end_timeouts.saturating_add(1);
                return EndWaitResult::TimedOut;
            }
        }
    }

    /// Frame thread: acknowledge release of `window_id` and wake a waiting holder (N4).
    /// A stale completion for an older window never clears a newer window's `pending_end`.
    pub fn complete_window_end(&self, window_id: WindowId) {
        let mut g = self.state.lock().unwrap();
        if g.active_window_id.is_some_and(|active| active <= window_id) {
            g.active_window_id = None;
        }
        if g.completed_end < window_id {
            g.completed_end = window_id;
        }
        if g.pending_end
            .is_some_and(|pending| pending <= g.completed_end)
        {
            g.pending_end = None;
        }
        self.end_cv.notify_all();
    }

    /// Main thread: record an Activity lifecycle edge in arrival order, never merged (N5, N8).
    ///
    /// Overflow law (N5): if a stalled frame thread allows the ring to reach
    /// `MAX_LIFECYCLE_EDGES`, `Destroy` is recorded in the sticky `destroyed` flag,
    /// `lifecycle_overflow` is incremented, and the oldest interior edge after index 0
    /// is evicted so the opening absence edge and the newest edge are both preserved.
    pub fn push_lifecycle(&self, kind: LifecycleKind, boot_time_ns: u64) {
        let wall_time_ns = self.launch.wall_clock.wall_at(boot_time_ns);
        let edge = LifecycleEdge {
            kind,
            wall_time_ns,
            boot_time_ns,
        };
        let wake = {
            let mut g = self.state.lock().unwrap();
            if kind == LifecycleKind::Start && g.memory_pressure != PressureLevel::Nominal {
                // N8: reset API 33 running trim pressure on next Start.
                g.memory_pressure = PressureLevel::Nominal;
                g.pressure_dirty = true;
            }
            if kind == LifecycleKind::Resume {
                if let Some(focused) = g.focus.set_resumed(true) {
                    g.inputs.push_focus(focused, boot_time_ns);
                }
            } else if kind == LifecycleKind::Pause {
                if let Some(focused) = g.focus.set_resumed(false) {
                    g.inputs.push_focus(focused, boot_time_ns);
                }
            } else if kind == LifecycleKind::Destroy {
                g.destroyed = true;
                // N4: answer any waiting holder if the frame thread already exited.
                if g.frame_thread_exited {
                    self.end_cv.notify_all();
                }
            }
            if g.lifecycle.len() >= MAX_LIFECYCLE_EDGES {
                g.lifecycle_overflow = g.lifecycle_overflow.saturating_add(1);
                // Keep index 0 (opening edge) and evict index 1 so newest state lands cleanly.
                if g.lifecycle.len() > 1 {
                    g.lifecycle.remove(1);
                } else {
                    g.lifecycle.pop_front();
                }
            }
            g.lifecycle.push_back(edge);
            g.wake.clone()
        };
        Self::signal_wake(wake);
    }

    /// Main thread: update Activity window focus (combined with resumed state per N6 / §5 Q6).
    pub fn set_window_focus(&self, has_focus: bool, boot_time_ns: u64) {
        let wake = {
            let mut g = self.state.lock().unwrap();
            let Some(focused) = g.focus.set_window_focused(has_focus) else {
                return;
            };
            g.inputs.push_focus(focused, boot_time_ns);
            g.wake.clone()
        };
        Self::signal_wake(wake);
    }

    /// Main thread: admit a motion batch (historical oldest-first, then current) (N6).
    pub fn push_motion_batch(&self, historical: &[PointerSample], current: &[PointerSample]) {
        let wake = {
            let mut g = self.state.lock().unwrap();
            g.inputs.push_motion_batch(historical, current);
            g.wake.clone()
        };
        Self::signal_wake(wake);
    }

    /// Main thread: admit a single key event (N6).
    pub fn push_key(
        &self,
        key_code: i32,
        scan_code: i32,
        action: KeyAction,
        repeat: i32,
        time_ns: u64,
    ) {
        let wake = {
            let mut g = self.state.lock().unwrap();
            g.inputs
                .push_key(key_code, scan_code, action, repeat, time_ns);
            g.wake.clone()
        };
        Self::signal_wake(wake);
    }

    /// System thermal listener thread (or main thread): publish NDK thermal status without acting on it (N5, A1).
    pub fn set_thermal(&self, level: PressureLevel) {
        let wake = {
            let mut g = self.state.lock().unwrap();
            if g.thermal_pressure == level {
                return;
            }
            g.thermal_pressure = level;
            g.pressure_dirty = true;
            g.wake.clone()
        };
        Self::signal_wake(wake);
    }

    /// Main thread: publish Android `onTrimMemory` level (N8).
    pub fn set_trim_memory(&self, android_level: i32) {
        let Some(level) = PressureLevel::from_android_trim(android_level) else {
            return;
        };
        let wake = {
            let mut g = self.state.lock().unwrap();
            if g.memory_pressure == level {
                return;
            }
            g.memory_pressure = level;
            g.pressure_dirty = true;
            g.wake.clone()
        };
        Self::signal_wake(wake);
    }

    /// Frame thread: drain all pending state in one short lock acquisition (N4).
    pub fn poll_frame_batch(&self) -> FrameBatch<W> {
        let mut g = self.state.lock().unwrap();
        let pending_end = g.pending_end;
        let new_window = g.pending_window.take();
        if let Some(ref w) = new_window {
            g.active_window_id = Some(w.id);
        }
        let facts = g.pending_facts.take();
        let lifecycle: Vec<_> = g.lifecycle.drain(..).collect();
        let lifecycle_overflow = g.lifecycle_overflow;
        g.lifecycle_overflow = 0;
        let mut inputs = Vec::new();
        g.inputs.drain(&mut inputs);
        let pressure = if g.pressure_dirty {
            g.pressure_dirty = false;
            Some((g.memory_pressure, g.thermal_pressure))
        } else {
            None
        };
        FrameBatch {
            pending_end,
            new_window,
            facts,
            lifecycle,
            lifecycle_overflow,
            inputs,
            pressure,
            destroyed: g.destroyed,
            window_end_timeouts: g.window_end_timeouts,
        }
    }

    /// Frame thread: publish a refusal sentence for `nativeStartupError` (N1, N5).
    pub fn set_startup_error(&self, message: String) {
        let mut g = self.state.lock().unwrap();
        if g.startup_error.is_none() {
            g.startup_error = Some(message);
        }
    }

    /// Main thread: read any startup refusal sentence (N1).
    pub fn startup_error(&self) -> Option<String> {
        self.state.lock().unwrap().startup_error.clone()
    }

    /// Frame thread: mark exit and wake any waiting `surfaceDestroyed` holder (N4).
    pub fn mark_frame_thread_exited(&self) {
        let mut g = self.state.lock().unwrap();
        g.frame_thread_exited = true;
        self.end_cv.notify_all();
    }

    /// Inspect the current window end timeout count (diagnostic / test).
    pub fn window_end_timeouts(&self) -> u64 {
        self.state.lock().unwrap().window_end_timeouts
    }

    /// Inspect whether a `pending_end` is still outstanding (diagnostic / test).
    pub fn pending_end(&self) -> Option<WindowId> {
        self.state.lock().unwrap().pending_end
    }
}
