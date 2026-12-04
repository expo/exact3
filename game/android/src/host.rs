//! Android Vulkan frame-thread host (LLP 1183.014 S1, S2, N4, N9, N10, N11).
#![cfg(target_os = "android")]

use crate::games::{open_game_world, resolve_game_name, vulkan_bundle_asset_path};
use crate::pump::{to_view_facts, CrossingPump};
use crate::saves::SaveStore;
use ash::vk;
use exact_android_shell::ndk::{self, AssetStore, NativeWindow};
use exact_android_shell::{Crossing, WallClock};
use exact_game_host::{Format, HostTime, Refusal, WallTime};
use exact_game_hosted::DeviceEvent;
use exact_game_mount::{
    channel_with_wake, Closure, FrameExecutor, FrameHost, Launch, Mount, NoticeWake, Output,
    TargetKind, Turn, Wait,
};
use exact_gpu_device::{Capabilities, Size, SubmissionId, SurfaceId};
use exact_gpu_vulkan::{SurfacePlatform, VulkanDevice};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const SURFACE_ID: SurfaceId = SurfaceId(1);
/// Nominal 60 Hz bring-up forecast period (16.666 ms) used until VulkanFrameExecutor V3 lands.
const FORECAST_PERIOD_NS: u64 = 16_666_667;

/// Level-triggered condition variable shared between Crossing, NoticeWake, and the bring-up wait.
struct WaitSignal {
    pair: (Mutex<bool>, Condvar),
}

impl WaitSignal {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            pair: (Mutex::new(false), Condvar::new()),
        })
    }

    fn signal(&self) {
        let (lock, cv) = &self.pair;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }

    fn wait_timeout(&self, duration: Option<Duration>) {
        let (lock, cv) = &self.pair;
        let mut g = lock.lock().unwrap();
        if *g {
            *g = false;
            return;
        }
        match duration {
            Some(d) => {
                let (mut g2, _) = cv.wait_timeout(g, d).unwrap();
                *g2 = false;
            }
            None => {
                let mut g2 = cv.wait(g).unwrap();
                *g2 = false;
            }
        }
    }
}

/// Bring-up forecast executor for Android S2 (LLP 1183.014 §4 S2).
///
/// Explicitly returns `TargetKind::Forecast` so pacing readings are never mistaken
/// for Choreographer / VK_GOOGLE_display_timing measurements; replaced by
/// `VulkanFrameExecutor` once LLP 1187.001 V3-V5 lands.
struct AndroidForecastExecutor {
    signal: Arc<WaitSignal>,
    asking: bool,
    minimum_ns: u64,
    capabilities: Capabilities,
}

impl AndroidForecastExecutor {
    fn new(signal: Arc<WaitSignal>, capabilities: Capabilities) -> Self {
        Self {
            signal,
            asking: false,
            minimum_ns: 0,
            capabilities,
        }
    }
}

impl FrameExecutor<VulkanDevice> for AndroidForecastExecutor {
    type Binding = ();

    fn wait(
        &mut self,
        wake: &NoticeWake,
        deadline: Option<u64>,
        bound_ns: u64,
    ) -> Result<Wait<()>, String> {
        let start = ndk::boot_time_ns();
        let period = FORECAST_PERIOD_NS.max(self.minimum_ns);
        let update = self
            .asking
            .then(|| start.saturating_add(period.min(bound_ns)));
        let due = update.into_iter().chain(deadline).min();
        loop {
            if wake.interrupted() {
                return Ok(Wait::Wake);
            }
            let now = ndk::boot_time_ns();
            if deadline.is_some_and(|d| d <= now) {
                return Ok(Wait::Deadline);
            }
            if update.is_some_and(|d| d <= now) {
                return Ok(if period <= bound_ns {
                    Wait::Update {
                        target: update.unwrap(),
                        period,
                        kind: TargetKind::Forecast,
                        binding: (),
                    }
                } else {
                    Wait::Rest
                });
            }
            self.signal
                .wait_timeout(due.map(|d| Duration::from_nanos(d.saturating_sub(now))));
        }
    }

    fn updates(&mut self, enabled: bool) -> Result<(), String> {
        self.asking = enabled;
        Ok(())
    }

    fn visible(&mut self, _device: &mut VulkanDevice, visible: bool) -> Result<(), String> {
        if !visible {
            self.asking = false;
        }
        Ok(())
    }

    fn rate(&mut self, _device: &mut VulkanDevice, hz: NonZeroU32) -> Result<(), String> {
        self.minimum_ns = 1_000_000_000u64.div_ceil(u64::from(hz.get()));
        Ok(())
    }

    fn poll_by(&self, _device: &VulkanDevice) -> Option<u64> {
        None
    }

    fn expires(&self, _device: &VulkanDevice, _id: SubmissionId, began: u64) -> u64 {
        began.saturating_add(2_000_000_000)
    }

    fn register(&mut self, device: &mut VulkanDevice, bundle: &[u8]) -> Result<(), String> {
        device.register_manifest(bundle)
    }

    fn recover(
        &mut self,
        old: Option<VulkanDevice>,
        _generation: u32,
    ) -> Result<VulkanDevice, String> {
        drop(old);
        VulkanDevice::with_surfaces(
            self.capabilities,
            cfg!(debug_assertions),
            SurfacePlatform::Android,
        )
    }
}

/// Unsafe confinement: attach an owned `NativeWindow` to a `VulkanDevice` via `VK_KHR_android_surface`.
#[allow(unsafe_code)]
fn attach_android_window(
    device: &mut VulkanDevice,
    surface_id: SurfaceId,
    size: Size,
    window: NativeWindow,
) -> Result<(), String> {
    // SAFETY: `window` holds an acquired `ANativeWindow` reference retained by
    // `VulkanDevice` until `detach_surface` or device drop.
    unsafe {
        device.attach_native_surface(
            surface_id,
            size,
            exact_gpu_device::Format::Rgba8Unorm,
            window,
            |entry, instance, win| {
                let loader = ash::khr::android_surface::Instance::new(entry, instance);
                let info = vk::AndroidSurfaceCreateInfoKHR::default().window(win.as_ptr());
                loader.create_android_surface(&info, None)
            },
        )
    }
}

struct AndroidFrameHost {
    executor: AndroidForecastExecutor,
    wall_clock: WallClock,
    saves: SaveStore,
    attached: bool,
    pixels: [u32; 2],
}

impl FrameHost<VulkanDevice> for AndroidFrameHost {
    type Executor = AndroidForecastExecutor;
    type Window = NativeWindow;

    fn executor(&mut self) -> &mut Self::Executor {
        &mut self.executor
    }

    fn format(&self) -> Format {
        // LLP 1183.014 N9 / LLP 1187.001 B1: Android target format is Rgba8Unorm.
        Format::Rgba8Unorm
    }

    fn monotonic(&self) -> HostTime {
        HostTime(ndk::boot_time_ns())
    }

    fn wall(&self) -> WallTime {
        WallTime(self.wall_clock.wall_at(ndk::boot_time_ns()))
    }

    fn attach(
        &mut self,
        device: &mut VulkanDevice,
        window: &Self::Window,
        pixels: [u32; 2],
    ) -> Result<SurfaceId, Refusal> {
        let size = Size {
            width: pixels[0].max(1),
            height: pixels[1].max(1),
        };
        let owned = window.acquire_clone();
        attach_android_window(device, SURFACE_ID, size, owned).map_err(Refusal)?;
        self.attached = true;
        self.pixels = [size.width, size.height];
        Ok(SURFACE_ID)
    }

    fn resize(&mut self, device: &mut VulkanDevice, pixels: [u32; 2]) -> Result<(), Refusal> {
        let size = Size {
            width: pixels[0].max(1),
            height: pixels[1].max(1),
        };
        if self.attached {
            device.resize_window(SURFACE_ID, size).map_err(Refusal)?;
        }
        self.pixels = [size.width, size.height];
        Ok(())
    }

    fn fits(&mut self, _device: &mut VulkanDevice, pixels: [u32; 2]) -> bool {
        self.attached && self.pixels == pixels
    }

    fn detach(&mut self, device: &mut VulkanDevice) -> Result<Closure, Refusal> {
        if !self.attached {
            return Ok(Closure::Released);
        }
        self.attached = false;
        if device.is_lost() {
            return Ok(Closure::DeviceLost);
        }
        match device.detach_surface(SURFACE_ID) {
            Ok(()) => Ok(Closure::Released),
            Err(_) if device.is_lost() => Ok(Closure::DeviceLost),
            Err(why) => Err(Refusal(why)),
        }
    }

    fn close_lost(&mut self, device: &mut VulkanDevice) {
        self.attached = false;
        if !device.is_lost() {
            device.lose_device();
        }
    }

    fn envelope(&mut self, bytes: &[u8], aside: Option<&Refusal>) -> Result<(), Refusal> {
        self.saves.handle_envelope(bytes, aside)
    }

    fn output(&mut self, value: Output) {
        match value {
            Output::Refused(why) => ndk::log_warn(&format!("mount refused: {}", why.0)),
            Output::WindowTimeout(id) => {
                ndk::log_warn(&format!("mount window {} release timed out", id.0))
            }
            Output::FreshPresses | Output::RecordReady | Output::Reading(_) => {}
        }
    }
}

/// Entry point spawned by `android/shell` on the dedicated frame thread (N5).
pub fn frame_main(crossing: Arc<Crossing<NativeWindow>>, assets: Option<Arc<AssetStore>>) {
    let launch_info = crossing.launch_info().clone();
    let game_name = match resolve_game_name(launch_info.game_name.as_deref()) {
        Ok(name) => name,
        Err(why) => {
            ndk::log_error(&why.0);
            crossing.set_startup_error(why.0);
            return;
        }
    };

    let saves = match SaveStore::open(Path::new(&launch_info.files_dir), game_name) {
        Ok(s) => s,
        Err(why) => {
            ndk::log_error(&why.0);
            crossing.set_startup_error(why.0);
            return;
        }
    };
    let kept = saves.load_latest().ok().flatten();

    // Load baked Vulkan shader bundle from APK assets if present (N11).
    let mut bundles = Vec::new();
    let bundle_path = vulkan_bundle_asset_path(game_name);
    if let Some(ref store) = assets {
        if let Ok(bytes) = store.read(&bundle_path) {
            bundles.push(bytes);
        }
    }

    let signal = WaitSignal::new();
    let signal_cb = Arc::clone(&signal);
    crossing.register_wake(Arc::new(move || signal_cb.signal()));

    // Wait for the first ANativeWindow hand-over or Activity Destroy (cancelled launch).
    let first_window = loop {
        let batch = crossing.poll_frame_batch();
        if let Some(end_id) = batch.pending_end {
            crossing.complete_window_end(end_id);
        }
        if batch.destroyed {
            return;
        }
        if let Some(win) = batch.new_window {
            break win;
        }
        signal.wait_timeout(Some(Duration::from_millis(50)));
    };

    let capabilities = Capabilities::default();
    let device = match VulkanDevice::with_surfaces(
        capabilities,
        cfg!(debug_assertions),
        SurfacePlatform::Android,
    ) {
        Ok(d) => d,
        Err(why) => {
            ndk::log_error(&why);
            crossing.set_startup_error(why);
            crossing.complete_window_end(first_window.id);
            return;
        }
    };

    let signal_mount = Arc::clone(&signal);
    let (mut handle, notices) = channel_with_wake::<DeviceEvent, NativeWindow>(move || {
        signal_mount.signal();
    });

    let initial_shell_id = first_window.id;
    let initial_facts = to_view_facts(first_window.facts);
    let initial_scale = first_window.facts.scale;
    let initial_wall = WallTime(first_window.wall_time_ns);

    let host = AndroidFrameHost {
        executor: AndroidForecastExecutor::new(Arc::clone(&signal), capabilities),
        wall_clock: launch_info.wall_clock,
        saves,
        attached: false,
        pixels: first_window.facts.pixels,
    };

    let bundles_for_open = bundles;
    let launch = Launch {
        make: |args: &str, kept: Option<&[u8]>, at: WallTime| {
            open_game_world(game_name, args, kept, at, bundles_for_open, None)
        },
        args: "{}",
        at: initial_wall,
        kept: kept.as_deref(),
        window: first_window.window,
        facts: initial_facts,
    };

    let mut mount = match Mount::open(host, device, notices, launch) {
        Ok(Some(m)) => m,
        Ok(None) => {
            crossing.complete_window_end(initial_shell_id);
            return;
        }
        Err(why) => {
            ndk::log_error(&why.0);
            crossing.set_startup_error(why.0);
            crossing.complete_window_end(initial_shell_id);
            return;
        }
    };

    let mut pump = CrossingPump::new(initial_shell_id, initial_scale);
    ndk::log_info(&format!("mounted `{game_name}` on Android Vulkan surface"));

    loop {
        let now_wall = WallTime(launch_info.wall_clock.wall_at(ndk::boot_time_ns()));
        pump.pump(&crossing, &mut handle, now_wall);
        match mount.turn(Duration::from_millis(500)) {
            Ok(Turn::Ended) => break,
            Ok(Turn::Frame(_) | Turn::Wait(_)) => {
                pump.acknowledge_released(&crossing);
            }
            Err(failed) => {
                ndk::log_error(&format!("mount turn failed: {}", failed.why.0));
                break;
            }
        }
    }

    drop(mount);
    drop(handle);
    pump.release_all_on_exit(&crossing);
}
