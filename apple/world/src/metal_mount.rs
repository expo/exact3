//! Real Metal frame-thread mount for Apple hosts (LLP 1187.000 U1, A1-A15).
//!
//! Drives [`exact_game_mount::Mount`] over [`exact_gpu_metal::MetalFrameExecutor`],
//! [`exact_gpu_metal::HostLayer`], and [`exact_game_hosted::HostedWorld`] using
//! the per-app [`SpecFactory`] supplied by the generated world link wrapper (P9).
//!
//! Zero process-global mutable state: every clock anchor, channel handle, and
//! Metal layer ownership hangs directly off [`MetalWorldMount`].

use exact_game_core::PointerPhase;
use exact_game_host::{Format, HostTime, Level, Made, Refusal, ViewFacts, WallTime};
use exact_game_hosted::{At, DeviceEvent, HostSpec, HostedWorld, VIEW_ID};
use exact_game_mount::{
    channel_with_wake, Closure, FrameHost, Handle, Launch, Mount, Output, Posted, WindowId,
};
use exact_gpu_device::{Capabilities, SurfaceId};
use exact_gpu_metal::{HostLayer, MetalDevice, MetalFrameExecutor, MetalInterrupt};
use objc2::MainThreadMarker;
use objc2_quartz_core::CAMetalLayer;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

/// Per-app factory resolving a surface name to its [`HostSpec`] (P9: links only
/// the game crate(s) declared in the app's `app.json` `"worlds"` map).
pub type SpecFactory = fn(&str) -> Option<HostSpec>;

const SURFACE_ID: SurfaceId = SurfaceId(1);

/// Monotonic nanoseconds including system sleep (LLP 1187.000 A12).
pub(crate) fn monotonic_sleep_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid aligned `timespec` out-parameter.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    if rc != 0 || ts.tv_sec < 0 || ts.tv_nsec < 0 {
        return 0;
    }
    (ts.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec as u64)
}

/// Per-mount A12 wall clock: Unix epoch read once at launch plus elapsed
/// monotonic nanoseconds including sleep (zero process-global mutable state).
#[derive(Clone, Copy)]
pub(crate) struct WallClock {
    unix_launch_ns: u64,
    mono_launch_ns: u64,
}

impl WallClock {
    pub(crate) fn new() -> Self {
        let unix_launch_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        Self {
            unix_launch_ns,
            mono_launch_ns: monotonic_sleep_ns(),
        }
    }

    pub(crate) fn now(self) -> WallTime {
        let elapsed = monotonic_sleep_ns().saturating_sub(self.mono_launch_ns);
        WallTime(self.unix_launch_ns.saturating_add(elapsed))
    }
}

fn make_world_for_name(
    factory: SpecFactory,
    surface_name: &str,
    arguments: &str,
    kept: Option<&[u8]>,
    now: WallTime,
) -> Result<Made<DeviceEvent>, Refusal> {
    let spec = factory(surface_name)
        .ok_or_else(|| Refusal(format!("unknown Apple world surface: {surface_name}")))?;
    HostedWorld::open(spec, arguments, kept, now)
}

/// Frame-thread host adapter implementing [`FrameHost<MetalDevice>`] over
/// [`MetalFrameExecutor`] and [`HostLayer`].
struct AppleFrameHost {
    executor: MetalFrameExecutor,
    wall: WallClock,
    wake: Arc<dyn Fn() + Send + Sync>,
    saved_envelope: Arc<Mutex<Option<Vec<u8>>>>,
    attached: bool,
}

impl FrameHost<MetalDevice> for AppleFrameHost {
    type Executor = MetalFrameExecutor;
    type Window = HostLayer;

    fn executor(&mut self) -> &mut Self::Executor {
        &mut self.executor
    }

    fn format(&self) -> Format {
        Format::Rgba8Unorm
    }

    fn monotonic(&self) -> HostTime {
        HostTime(MetalFrameExecutor::now())
    }

    fn wall(&self) -> WallTime {
        self.wall.now()
    }

    fn attach(
        &mut self,
        d: &mut MetalDevice,
        window: &Self::Window,
        pixels: [u32; 2],
    ) -> Result<SurfaceId, Refusal> {
        d.attach_host_layer(SURFACE_ID, window, pixels, true)
            .map_err(Refusal)?;
        self.executor.follow(d, SURFACE_ID).map_err(Refusal)?;
        self.attached = true;
        Ok(SURFACE_ID)
    }

    fn resize(&mut self, d: &mut MetalDevice, pixels: [u32; 2]) -> Result<(), Refusal> {
        if self.attached {
            d.resize_metal_layer(SURFACE_ID, pixels[0], pixels[1])
                .map_err(Refusal)?;
        }
        Ok(())
    }

    fn fits(&mut self, _d: &mut MetalDevice, pixels: [u32; 2]) -> bool {
        self.executor.fits(pixels)
    }

    fn detach(&mut self, d: &mut MetalDevice) -> Result<Closure, Refusal> {
        if self.attached {
            self.attached = false;
            d.detach_surface(SURFACE_ID);
        }
        Ok(Closure::Released)
    }

    fn close_lost(&mut self, _device: &mut MetalDevice) {
        self.attached = false;
    }

    fn envelope(&mut self, bytes: &[u8], aside: Option<&Refusal>) -> Result<(), Refusal> {
        if aside.is_none() {
            if let Ok(mut guard) = self.saved_envelope.lock() {
                *guard = Some(bytes.to_vec());
            }
        }
        Ok(())
    }

    fn output(&mut self, value: Output) {
        if matches!(value, Output::RecordReady) {
            (self.wake)();
        }
    }
}

/// Main-thread handle to a live Metal-backed game world running through
/// [`Mount`] and [`MetalFrameExecutor`].
pub(crate) struct MetalWorldMount {
    handle: Mutex<Handle<DeviceEvent, HostLayer>>,
    host_layer: HostLayer,
    window_id: WindowId,
    wall: WallClock,
    scale: Mutex<f32>,
}

impl MetalWorldMount {
    /// Mounts a real Metal-backed game world onto `layer` on the main thread.
    pub(crate) fn start(
        factory: SpecFactory,
        surface_name: &str,
        layer: &CAMetalLayer,
        main: MainThreadMarker,
        pixels: [u32; 2],
        scale: f32,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let scale = scale.max(1.0);
        let pixels = [pixels[0].max(1), pixels[1].max(1)];
        let host_layer = HostLayer::new(layer, main)?;
        host_layer.set_pixel_size(pixels, main)?;
        let thread_layer = host_layer.clone();

        let wall = WallClock::new();
        let launch_wall = wall.now();
        let facts = ViewFacts {
            points: [pixels[0] as f32 / scale, pixels[1] as f32 / scale],
            scale,
            safe: [0.0; 4],
        };

        let interrupt = MetalInterrupt::new();
        let (handle, notices) = channel_with_wake::<DeviceEvent, HostLayer>(interrupt.signal());
        let saved_envelope: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let surface_owned = surface_name.to_owned();
        let thread_name = format!("exact-metal-world-{surface_name}");

        let (boot_tx, boot_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
        thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let opened = (|| -> Result<Option<Mount<DeviceEvent, MetalDevice, AppleFrameHost>>, String> {
                    let executor = MetalFrameExecutor::for_host(
                        &thread_layer,
                        Capabilities::BASE_INSTANCE,
                        &interrupt,
                    )?;
                    let device =
                        MetalDevice::for_host(&thread_layer, Capabilities::BASE_INSTANCE)?;
                    let host = AppleFrameHost {
                        executor,
                        wall,
                        wake,
                        saved_envelope,
                        attached: false,
                    };
                    let launch = Launch {
                        make: move |args: &str, kept: Option<&[u8]>, at: WallTime| {
                            make_world_for_name(factory, &surface_owned, args, kept, at)
                        },
                        at: launch_wall,
                        args: "{}",
                        kept: None,
                        window: thread_layer,
                        facts,
                    };
                    Mount::open(host, device, notices, launch).map_err(|r| r.0)
                })();
                match opened {
                    Ok(Some(mut mount)) => {
                        let _ = boot_tx.send(Ok(()));
                        if let Err(err) = mount.run(std::time::Duration::from_secs(1)) {
                            eprintln!("exact_world frame loop ended: {err:?}");
                        }
                    }
                    Ok(None) => {
                        let _ = boot_tx.send(Ok(()));
                    }
                    Err(err) => {
                        let _ = boot_tx.send(Err(err));
                    }
                }
            })
            .map_err(|e| format!("failed to spawn Metal world frame thread: {e}"))?;

        boot_rx
            .recv()
            .map_err(|_| "Metal world frame thread exited before boot".to_string())??;

        Ok(Self {
            handle: Mutex::new(handle),
            host_layer,
            window_id: WindowId(0),
            wall,
            scale: Mutex::new(scale),
        })
    }

    pub(crate) fn resize(&self, pixels: [u32; 2], scale: f32) {
        let scale = scale.max(1.0);
        let pixels = [pixels[0].max(1), pixels[1].max(1)];
        if let Some(main) = MainThreadMarker::new() {
            let _ = self.host_layer.set_pixel_size(pixels, main);
        }
        if let Ok(mut guard) = self.scale.lock() {
            *guard = scale;
        }
        let facts = ViewFacts {
            points: [pixels[0] as f32 / scale, pixels[1] as f32 / scale],
            scale,
            safe: [0.0; 4],
        };
        if let Ok(mut h) = self.handle.lock() {
            let _ = h.size(self.window_id, facts);
        }
    }

    pub(crate) fn pointer(&self, phase: PointerPhase, at_pts: [f64; 2], timestamp_s: f64) {
        let scale = self.scale.lock().map_or(1.0, |g| *g) as f64;
        let at = HostTime(seconds_to_ns(timestamp_s));
        let event = DeviceEvent::Pointer(At {
            view: VIEW_ID,
            at: [at_pts[0] * scale, at_pts[1] * scale],
            origin: [0.0, 0.0],
            ratio: scale,
            phase,
        });
        if let Ok(mut h) = self.handle.lock() {
            let _ = h.input(Posted::Device { at, event });
        }
    }

    pub(crate) fn key(&self, code: &str, down: bool, timestamp_s: f64) {
        let at = HostTime(seconds_to_ns(timestamp_s));
        let event = DeviceEvent::Key(code.to_owned(), down);
        if let Ok(mut h) = self.handle.lock() {
            let _ = h.input(Posted::Device { at, event });
        }
    }

    pub(crate) fn focus(&self, focused: bool, timestamp_s: f64) {
        let at = HostTime(seconds_to_ns(timestamp_s));
        let wall = self.wall.now();
        if let Ok(mut h) = self.handle.lock() {
            let _ = h.focus(at, wall, focused);
        }
    }

    pub(crate) fn pressure(&self, memory: Level, thermal: Level) {
        if let Ok(mut h) = self.handle.lock() {
            let _ = h.pressure(memory, thermal);
        }
    }

    pub(crate) fn post_message(&self, text: &str) -> bool {
        let at = HostTime(MetalFrameExecutor::now());
        if let Ok(mut h) = self.handle.lock() {
            h.input(Posted::Post {
                at,
                text: text.into(),
            })
            .is_ok()
        } else {
            false
        }
    }

    pub(crate) fn take_record(&self) -> Option<String> {
        let mut h = self.handle.lock().ok()?;
        h.take_record().map(|snap| snap.text)
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        if let Ok(mut h) = self.handle.lock() {
            let _ = h.visible(visible, self.wall.now());
        }
    }

    pub(crate) fn set_suspended(&self, suspended: bool) {
        let wall = self.wall.now();
        if let Ok(mut h) = self.handle.lock() {
            if suspended {
                let _ = h.stop(wall);
            } else {
                let _ = h.start(wall);
            }
        }
    }

    /// Non-blocking unmount on main thread (LLP 1187.000 A1 / P2): posts
    /// `Detach` with save requested and returns immediately while the frame
    /// thread saves, detaches, and drops the device and world.
    pub(crate) fn close_nonblocking(self) {
        let wall = self.wall.now();
        if let Ok(mut h) = self.handle.lock() {
            let _ = h.unmount(wall, true);
        }
        let _ = self.host_layer.release();
    }
}

fn seconds_to_ns(seconds: f64) -> u64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return MetalFrameExecutor::now();
    }
    (seconds * 1_000_000_000.0).round() as u64
}
