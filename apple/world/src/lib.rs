//! iOS UIKit World Host link unit (LLP 1187.000 U1–U3, LLP 1210.006 D2).
//!
//! Consolidated directly onto [`exact_game_mount::Mount`], [`exact_game_host::World`],
//! and [`exact_gpu_metal::HostLayer`] + [`exact_gpu_metal::MetalFrameExecutor`].
//! Holds zero process-global mutable state (P12) and zero hardcoded worlds:
//! every mounted surface resolves from an externally supplied [`Registered`] table.

#[allow(unsafe_code)]
pub mod ffi;
#[cfg(target_vendor = "apple")]
pub mod metal;

pub use exact_game_core::PointerPhase;
pub use exact_game_host::{
    Format, FrameAnswer, FrameClock, HostTime, Input, Made, Make, Next, Occupancy, RecordAnswer,
    Refusal, Registered, ViewFacts, WallTime, World, MAX_RECORD_BYTES,
};
pub use exact_game_mount::{
    channel, Closure, Forecast, FrameExecutor, FrameHost, Handle, Launch, Mount, Notices, Output,
    Posted, Reading, Snapshot, WindowId,
};

use exact_gpu_device::{Capabilities, Device, Recorder, SurfaceId};
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum projected 3D-to-2D world anchors carried across one frame hand-off.
pub const MAX_ANCHORS: usize = 128;

/// Maximum queued haptic cues buffered before the UIKit main thread drains them.
pub const MAX_PENDING_HAPTICS: usize = 32;

/// Haptic cue kind constants matching `ExactWorldHaptic::kind` in `exact_world.h`.
pub const HAPTIC_IMPACT_LIGHT: u8 = 0;
pub const HAPTIC_IMPACT_MEDIUM: u8 = 1;
pub const HAPTIC_IMPACT_HEAVY: u8 = 2;
pub const HAPTIC_SELECTION: u8 = 3;
pub const HAPTIC_NOTIFY_SUCCESS: u8 = 4;
pub const HAPTIC_NOTIFY_WARNING: u8 = 5;
pub const HAPTIC_NOTIFY_ERROR: u8 = 6;

/// Default rest bound passed to [`Mount::run`] (250 ms).
const REST_BOUND: Duration = Duration::from_millis(250);
/// Default display period when using the portable [`Forecast`] clock (60 Hz).
const FORECAST_PERIOD_NS: u64 = 16_666_667;

/// Projected 3D world-space anchor in logical UIKit view points, carried across
/// the frame-thread boundary without triggering a Contract HUD commit.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldAnchor {
    pub id: u32,
    pub screen_x: f32,
    pub screen_y: f32,
    pub depth: f32,
    pub visible: bool,
}

/// Synchronized haptic cue emitted by a game world for public UIKit feedback
/// generators (`UIImpactFeedbackGenerator`, `UISelectionFeedbackGenerator`,
/// `UINotificationFeedbackGenerator`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldHaptic {
    pub kind: u8,
    pub intensity: f32,
    pub sharpness: f32,
}

/// Input events forwarded from UIKit (`WorldView.swift`) to a mounted [`World`].
#[derive(Clone, Debug, PartialEq)]
pub enum AppleEvent {
    Pointer { phase: PointerPhase, at: [f64; 2] },
    Action { name: String, down: bool },
}

/// Platform window handle transferred onto the frame thread for `Mount::open`.
#[derive(Clone, Default)]
pub struct AppleWindow {
    #[cfg(target_vendor = "apple")]
    pub host_layer: Option<exact_gpu_metal::HostLayer>,
}

/// Optional sideband mailboxes for projected 3D anchors and synchronized haptic cues.
#[derive(Clone, Default)]
pub struct WorldSideband {
    anchors: Arc<Mutex<Option<Vec<WorldAnchor>>>>,
    haptics: Arc<Mutex<Vec<WorldHaptic>>>,
}

impl WorldSideband {
    pub fn publish_anchors(&self, mut next: Vec<WorldAnchor>) {
        if next.len() > MAX_ANCHORS {
            next.truncate(MAX_ANCHORS);
        }
        *self.anchors.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
    }

    pub fn push_haptics(&self, cues: impl IntoIterator<Item = WorldHaptic>) {
        let mut queue = self.haptics.lock().unwrap_or_else(|e| e.into_inner());
        for mut cue in cues {
            if queue.len() >= MAX_PENDING_HAPTICS {
                break;
            }
            cue.intensity = if cue.intensity.is_finite() {
                cue.intensity.clamp(0.0, 1.0)
            } else {
                0.5
            };
            cue.sharpness = if cue.sharpness.is_finite() {
                cue.sharpness.clamp(0.0, 1.0)
            } else {
                0.5
            };
            queue.push(cue);
        }
    }

    pub fn take_anchors(&self) -> Option<Vec<WorldAnchor>> {
        self.anchors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub fn take_haptics(&self) -> Vec<WorldHaptic> {
        let mut queue = self.haptics.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *queue)
    }
}

/// Looks up `surface_name` in an externally registered table of [`Registered`] worlds.
pub fn find_registered(
    registry: &[Registered<AppleEvent>],
    surface_name: &str,
) -> Result<Make<AppleEvent>, String> {
    if surface_name.trim().is_empty() {
        return Err("world surface name must not be empty".into());
    }
    registry
        .iter()
        .find(|entry| entry.surface == surface_name)
        .map(|entry| entry.make)
        .ok_or_else(|| {
            format!(
                "no registered world for surface \"{surface_name}\"; fix: register the game in the app's Registered<AppleEvent> table"
            )
        })
}

/// Hostless [`FrameHost`] over [`Recorder`] + [`Forecast`] for cross-platform tests
/// and non-Apple hosts, sharing the exact same [`Mount`] loop as Metal.
pub struct RecorderFrameHost {
    forecast: Forecast,
    wake: Arc<dyn Fn() + Send + Sync>,
    frames_presented: Arc<AtomicU64>,
}

impl RecorderFrameHost {
    pub fn new(
        period_ns: u64,
        wake: Arc<dyn Fn() + Send + Sync>,
        frames_presented: Arc<AtomicU64>,
    ) -> Result<Self, String> {
        let period = NonZeroU64::new(period_ns.max(1)).expect("nonzero period");
        let forecast = Forecast::new(period).map_err(|e| e.0)?;
        Ok(Self {
            forecast,
            wake,
            frames_presented,
        })
    }
}

impl FrameHost<Recorder> for RecorderFrameHost {
    type Executor = Forecast;
    type Window = AppleWindow;

    fn executor(&mut self) -> &mut Self::Executor {
        &mut self.forecast
    }

    fn format(&self) -> Format {
        Format::Bgra8Unorm
    }

    fn monotonic(&self) -> HostTime {
        self.forecast.now()
    }

    fn wall(&self) -> WallTime {
        self.forecast.wall_time()
    }

    fn attach(
        &mut self,
        d: &mut Recorder,
        _window: &Self::Window,
        _pixels: [u32; 2],
    ) -> Result<SurfaceId, Refusal> {
        d.attach(SurfaceId(1));
        Ok(SurfaceId(1))
    }

    fn resize(&mut self, _d: &mut Recorder, _pixels: [u32; 2]) -> Result<(), Refusal> {
        Ok(())
    }

    fn fits(&mut self, _d: &mut Recorder, _pixels: [u32; 2]) -> bool {
        true
    }

    fn detach(&mut self, _d: &mut Recorder) -> Result<Closure, Refusal> {
        Ok(Closure::Released)
    }

    fn close_lost(&mut self, _device: &mut Recorder) {}

    fn envelope(&mut self, bytes: &[u8], aside: Option<&Refusal>) -> Result<(), Refusal> {
        self.forecast.envelope(bytes, aside)
    }

    fn output(&mut self, value: Output) {
        match value {
            Output::RecordReady => (self.wake)(),
            Output::Reading(Reading::Picture { .. }) => {
                self.frames_presented.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }
}

/// Session-owned Apple world handle backed directly by [`exact_game_mount::Mount`].
/// Dropping [`AppleMount`] unmounts cleanly and joins its frame thread.
pub struct AppleMount {
    surface_name: String,
    handle: Handle<AppleEvent, AppleWindow>,
    window_id: WindowId,
    origin: Instant,
    epoch_wall_ns: u64,
    frames_presented: Arc<AtomicU64>,
    sideband: WorldSideband,
    #[cfg(target_vendor = "apple")]
    host_layer: Option<exact_gpu_metal::HostLayer>,
    thread: Option<JoinHandle<()>>,
}

impl AppleMount {
    /// Looks up `surface_name` in `registry` and mounts it onto a dedicated frame thread.
    /// On Apple targets with a `HostLayer`, runs on `exact_gpu_metal::MetalDevice` +
    /// `exact_gpu_metal::MetalFrameExecutor`; otherwise runs on `RecorderFrameHost`.
    pub fn open_registered(
        registry: &[Registered<AppleEvent>],
        surface_name: impl Into<String>,
        args: impl Into<String>,
        facts: ViewFacts,
        window: AppleWindow,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let surface_name = surface_name.into();
        let make = find_registered(registry, &surface_name)?;
        let args = args.into();

        #[cfg(target_vendor = "apple")]
        if window.host_layer.is_some() {
            return metal::open_metal_mount(surface_name, make, args, facts, window, false, wake);
        }

        Self::open_with_recorder(surface_name, make, args, facts, window, wake)
    }

    /// Mounts `make` onto a dedicated frame thread using the hostless [`RecorderFrameHost`].
    pub fn open_with_recorder(
        surface_name: impl Into<String>,
        make: Make<AppleEvent>,
        args: impl Into<String>,
        facts: ViewFacts,
        window: AppleWindow,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let frames_presented = Arc::new(AtomicU64::new(0));
        let frames_for_host = frames_presented.clone();
        Self::spawn_mount(
            surface_name.into(),
            make,
            args.into(),
            facts,
            window,
            frames_presented,
            move || {
                let host = RecorderFrameHost::new(FORECAST_PERIOD_NS, wake, frames_for_host)?;
                let device = Recorder::new(1, Capabilities::default());
                Ok((host, device))
            },
        )
    }

    /// Spawns the frame thread, opens [`Mount::open`], and drives [`Mount::run`] until unmount.
    pub(crate) fn spawn_mount<D, H, F>(
        surface_name: String,
        make: Make<AppleEvent>,
        args: String,
        facts: ViewFacts,
        window: AppleWindow,
        frames_presented: Arc<AtomicU64>,
        make_backend: F,
    ) -> Result<Self, String>
    where
        D: Device + 'static,
        H: FrameHost<D, Window = AppleWindow> + 'static,
        F: FnOnce() -> Result<(H, D), String> + Send + 'static,
    {
        if surface_name.trim().is_empty() {
            return Err("world surface name must not be empty".into());
        }
        facts.pixels().map_err(|e| e.0)?;

        let origin = Instant::now();
        let epoch_wall_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| u64::try_from(d.as_nanos()).ok())
            .unwrap_or(0);
        let at = WallTime(epoch_wall_ns);

        #[cfg(target_vendor = "apple")]
        let host_layer = window.host_layer.clone();

        let (handle, notices) = channel::<AppleEvent, AppleWindow>();
        let (boot_tx, boot_rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let thread_name = format!("exact-world-{surface_name}");

        let join = thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let (host, device) = match make_backend() {
                    Ok(pair) => pair,
                    Err(err) => {
                        let _ = boot_tx.send(Err(err));
                        return;
                    }
                };
                let launch = Launch {
                    make,
                    args: &args,
                    at,
                    kept: None,
                    window,
                    facts,
                };
                let mounted = match Mount::open(host, device, notices, launch) {
                    Ok(Some(m)) => m,
                    Ok(None) => {
                        let _ = boot_tx.send(Err("world launch was cancelled".into()));
                        return;
                    }
                    Err(err) => {
                        let _ = boot_tx.send(Err(err.0));
                        return;
                    }
                };
                let _ = boot_tx.send(Ok(()));
                let mut mount = mounted;
                let _ = mount.run(REST_BOUND);
            })
            .map_err(|e| format!("failed to spawn world thread: {e}"))?;

        match boot_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                surface_name,
                handle,
                window_id: WindowId(1),
                origin,
                epoch_wall_ns,
                frames_presented,
                sideband: WorldSideband::default(),
                #[cfg(target_vendor = "apple")]
                host_layer,
                thread: Some(join),
            }),
            Ok(Err(err)) => {
                let _ = join.join();
                Err(err)
            }
            Err(_) => {
                let _ = join.join();
                Err("world thread exited before mount opened".into())
            }
        }
    }

    fn host_time(&self, timestamp_s: f64) -> HostTime {
        if timestamp_s.is_finite() && timestamp_s > 0.0 {
            HostTime((timestamp_s * 1_000_000_000.0) as u64)
        } else {
            HostTime(
                self.origin
                    .elapsed()
                    .as_nanos()
                    .try_into()
                    .unwrap_or(u64::MAX),
            )
        }
    }

    fn wall_time(&self) -> WallTime {
        let elapsed = self
            .origin
            .elapsed()
            .as_nanos()
            .try_into()
            .unwrap_or(u64::MAX);
        WallTime(self.epoch_wall_ns.saturating_add(elapsed))
    }

    /// Surface name bound to `exactSurface(<name>)`.
    pub fn surface_name(&self) -> &str {
        &self.surface_name
    }

    /// Sideband mailbox for 3D anchors and haptic cues.
    pub fn sideband(&self) -> &WorldSideband {
        &self.sideband
    }

    /// Forwards a monotonic-timestamp touch/pointer event to the frame thread.
    pub fn pointer(&mut self, phase: PointerPhase, at: [f64; 2], timestamp_s: f64) -> bool {
        self.handle
            .input(Posted::Device {
                at: self.host_time(timestamp_s),
                event: AppleEvent::Pointer { phase, at },
            })
            .is_ok()
    }

    /// Forwards a logical key/action press or release to the frame thread.
    pub fn action(&mut self, name: impl Into<String>, down: bool, timestamp_s: f64) -> bool {
        self.handle
            .input(Posted::Device {
                at: self.host_time(timestamp_s),
                event: AppleEvent::Action {
                    name: name.into(),
                    down,
                },
            })
            .is_ok()
    }

    /// Releases a Contract `postMessage(text, surface)` command to the world thread.
    pub fn post_message(&mut self, text: impl Into<String>) -> Result<(), String> {
        let text = text.into();
        if text.len() > MAX_RECORD_BYTES {
            return Err(format!(
                "postMessage exceeds {MAX_RECORD_BYTES} bytes ({})",
                text.len()
            ));
        }
        self.handle
            .input(Posted::Post {
                at: self.host_time(0.0),
                text: text.into_boxed_str(),
            })
            .map_err(|e| e.why.0)
    }

    /// Updates drawable pixel dimensions and display scale from `layoutSubviews`.
    pub fn resize(&mut self, pixels: [u32; 2], scale: f32) -> bool {
        let scale = scale.max(1.0);
        let facts = ViewFacts {
            points: [pixels[0] as f32 / scale, pixels[1] as f32 / scale],
            scale,
            safe: [0.0; 4],
        };
        #[cfg(target_vendor = "apple")]
        if let Some(ref layer) = self.host_layer {
            if let Some(main) = objc2::MainThreadMarker::new() {
                let _ = layer.set_pixel_size(pixels, main);
            }
        }
        self.handle.size(self.window_id, facts).is_ok()
    }

    /// Updates visibility from `didMoveToWindow`.
    pub fn set_visible(&mut self, visible: bool) -> bool {
        let wall = self.wall_time();
        self.handle.visible(visible, wall).is_ok()
    }

    /// Suspends or resumes simulation stepping on app lifecycle edges.
    pub fn set_suspended(&mut self, suspended: bool) -> bool {
        let wall = self.wall_time();
        if suspended {
            self.handle.stop(wall).is_ok()
        } else {
            self.handle.start(wall).is_ok()
        }
    }

    /// Takes the newest coalesced `exactSurface` JSON record published by the frame thread.
    pub fn take_record(&mut self) -> Option<String> {
        self.handle.take_record().map(|snap| snap.text)
    }

    /// Takes the newest coalesced projected 3D anchor list, if updated.
    pub fn take_anchors(&self) -> Option<Vec<WorldAnchor>> {
        self.sideband.take_anchors()
    }

    /// Drains all queued synchronized haptic cues in FIFO order.
    pub fn take_haptics(&self) -> Vec<WorldHaptic> {
        self.sideband.take_haptics()
    }

    /// Cumulative frames presented by this mount's executor.
    pub fn frame_count(&self) -> u64 {
        self.frames_presented.load(Ordering::Relaxed)
    }

    /// Unmounts the world cleanly and joins its frame thread.
    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let wall = self.wall_time();
        let _ = self.handle.unmount(wall, false);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        #[cfg(target_vendor = "apple")]
        if let Some(layer) = self.host_layer.take() {
            let _ = layer.release();
        }
    }
}

impl Drop for AppleMount {
    fn drop(&mut self) {
        self.shutdown();
    }
}
