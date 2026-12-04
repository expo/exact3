//! Host-neutral bridge pumping [`exact_android_shell::Crossing`] batches into
//! [`exact_game_mount::Handle`] (LLP 1183.014 N4, N5, N6, N8, N10).

use crate::keys::{InputTranslator, TranslatedInput};
use exact_android_shell::{
    ComputedViewFacts, Crossing, LifecycleKind, PressureLevel, WindowId as ShellWindowId,
};
use exact_game_host::{HostTime, Level, ViewFacts, WallTime};
use exact_game_hosted::DeviceEvent;
use exact_game_mount::{Handle, Posted, WindowId as MountWindowId, WindowWait};
use std::collections::VecDeque;

/// Convert `android/shell` computed facts into `game/host::ViewFacts`.
pub fn to_view_facts(facts: ComputedViewFacts) -> ViewFacts {
    ViewFacts {
        points: facts.points,
        scale: facts.scale,
        safe: facts.safe_points_trbl,
    }
}

/// Convert `android/shell` pressure level into `game/host::Level`.
pub fn to_host_level(level: PressureLevel) -> Level {
    match level {
        PressureLevel::Nominal => Level::Nominal,
        PressureLevel::Fair => Level::Fair,
        PressureLevel::Serious => Level::Serious,
        PressureLevel::Critical => Level::Critical,
    }
}

/// Stateful translator pumping drained [`Crossing`] batches into a [`Handle`].
pub struct CrossingPump {
    translator: InputTranslator,
    current_scale: f64,
    current_shell_window: Option<ShellWindowId>,
    current_mount_window: MountWindowId,
    pending_ends: VecDeque<(ShellWindowId, WindowWait)>,
    unmount_sent: bool,
}

impl CrossingPump {
    pub fn new(initial_shell_window: ShellWindowId, initial_scale: f32) -> Self {
        Self {
            translator: InputTranslator::new(),
            current_scale: f64::from(initial_scale),
            current_shell_window: Some(initial_shell_window),
            current_mount_window: MountWindowId::INITIAL,
            pending_ends: VecDeque::new(),
            unmount_sent: false,
        }
    }

    pub fn current_mount_window(&self) -> MountWindowId {
        self.current_mount_window
    }

    /// Drain one non-blocking batch from `crossing` and forward it into `handle`.
    /// Returns `true` if Activity `Destroy` has been observed.
    pub fn pump<W: Send + 'static>(
        &mut self,
        crossing: &Crossing<W>,
        handle: &mut Handle<DeviceEvent, W>,
        now_wall: WallTime,
    ) -> bool {
        let batch = crossing.poll_frame_batch();

        // 1. Pending window end (N4: sticky predicate, never through input queue).
        if let Some(end_id) = batch.pending_end {
            if self
                .current_shell_window
                .is_some_and(|active| active <= end_id)
            {
                let finished_shell = self.current_shell_window.take().unwrap();
                self.translator.reset();
                match handle.end_window(self.current_mount_window, now_wall) {
                    Ok(wait) => self.pending_ends.push_back((finished_shell, wait)),
                    Err(_) => crossing.complete_window_end(finished_shell),
                }
            } else if !self.pending_ends.iter().any(|(id, _)| *id >= end_id) {
                // Already detached or never attached.
                crossing.complete_window_end(end_id);
            }
        }

        // 2. Newly handed-over window (N4, N5).
        if let Some(new_win) = batch.new_window {
            let next_mount = MountWindowId(self.current_mount_window.0 + 1);
            let facts = to_view_facts(new_win.facts);
            self.current_scale = f64::from(new_win.facts.scale);
            self.translator.reset();
            if handle
                .window(
                    next_mount,
                    new_win.window,
                    facts,
                    WallTime(new_win.wall_time_ns),
                )
                .is_ok()
            {
                self.current_shell_window = Some(new_win.id);
                self.current_mount_window = next_mount;
            } else {
                crossing.complete_window_end(new_win.id);
            }
        }

        // 3. Updated view facts (size, density, or insets alone; N5, N7).
        if let Some((win_id, facts)) = batch.facts {
            if self.current_shell_window == Some(win_id) {
                self.current_scale = f64::from(facts.scale);
                let _ = handle.size(self.current_mount_window, to_view_facts(facts));
            }
        }

        // 4. Pressure updates (thermal + memory pair; N8).
        if let Some((memory, thermal)) = batch.pressure {
            let _ = handle.pressure(to_host_level(memory), to_host_level(thermal));
        }

        // 5. Ordered, unmerged lifecycle edges (N5, N8).
        for edge in batch.lifecycle {
            let wall = WallTime(edge.wall_time_ns);
            match edge.kind {
                LifecycleKind::Start => {
                    let _ = handle.start(wall);
                }
                LifecycleKind::Stop => {
                    self.translator.reset();
                    let _ = handle.stop(wall);
                }
                LifecycleKind::Resume | LifecycleKind::Pause => {
                    // Derived focus transitions already travel in exact order inside `batch.inputs`.
                }
                LifecycleKind::Destroy => {
                    if !self.unmount_sent {
                        self.unmount_sent = true;
                        let _ = handle.unmount(wall, true);
                    }
                }
            }
        }

        // 6. Ordered input and focus stream with NDK nanosecond timestamps (N6).
        for item in batch.inputs {
            let Some(translated) = self.translator.translate(item, self.current_scale) else {
                continue;
            };
            match translated {
                TranslatedInput::Focus { time_ns, focused } => {
                    let wall = WallTime(crossing.launch_info().wall_clock.wall_at(time_ns));
                    let _ = handle.focus(HostTime(time_ns), wall, focused);
                }
                TranslatedInput::Device { time_ns, event } => {
                    let _ = handle.input(Posted::Device {
                        at: HostTime(time_ns),
                        event,
                    });
                }
            }
        }

        // 7. Sticky Destroy (even after lifecycle overflow; N5).
        if batch.destroyed && !self.unmount_sent {
            self.unmount_sent = true;
            let _ = handle.unmount(now_wall, true);
        }

        batch.destroyed
    }

    /// Acknowledge any window ends that `Mount` has now released (N4).
    pub fn acknowledge_released<W: Send + 'static>(&mut self, crossing: &Crossing<W>) {
        let mut remaining = VecDeque::new();
        while let Some((shell_id, wait)) = self.pending_ends.pop_front() {
            if wait.wait(std::time::Duration::ZERO) == exact_game_mount::WindowEnd::Completed {
                crossing.complete_window_end(shell_id);
            } else {
                remaining.push_back((shell_id, wait));
            }
        }
        self.pending_ends = remaining;
    }

    /// Complete all remaining pending window ends before frame thread exit (N4).
    pub fn release_all_on_exit<W: Send + 'static>(&mut self, crossing: &Crossing<W>) {
        while let Some((shell_id, _)) = self.pending_ends.pop_front() {
            crossing.complete_window_end(shell_id);
        }
        if let Some(active) = self.current_shell_window.take() {
            crossing.complete_window_end(active);
        }
    }
}
