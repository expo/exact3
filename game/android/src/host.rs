//! Android Vulkan frame-thread host (LLP 1183.014 S1, S2, R1; LLP 1187.001 V3-V5).
//!
//! Drives [`exact_game_mount::Mount`] over [`exact_gpu_vulkan::VulkanFrameExecutor`]
//! (ALooper + AChoreographer + ANativeWindow_setFrameRate + VK_GOOGLE_display_timing
//! + pre-rotation), [`exact_game_hosted::HostedWorld`], and [`exact_android_shell::Crossing`].
#![cfg(target_os = "android")]

use crate::games::{open_game_world, resolve_game_name, vulkan_bundle_asset_path};
use crate::pump::{to_view_facts, CrossingPump};
use crate::saves::SaveStore;
use exact_android_shell::ndk::{self, AssetStore, NativeWindow};
use exact_android_shell::{Crossing, WallClock};
use exact_game_host::{Format, HostTime, Refusal, WallTime};
use exact_game_hosted::DeviceEvent;
use exact_game_mount::{channel_with_wake, Closure, FrameHost, Launch, Mount, Output, Turn};
use exact_gpu_device::{Capabilities, Size, SurfaceId};
use exact_gpu_vulkan::{SurfacePlatform, VulkanDevice, VulkanFrameExecutor, VulkanInterrupt};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const SURFACE_ID: SurfaceId = SurfaceId(1);

/// Lightweight startup wait used only before the first `ANativeWindow` arrives.
struct LaunchWake {
    pair: (Mutex<bool>, Condvar),
}

impl LaunchWake {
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

    fn wait_timeout(&self, duration: Duration) {
        let (lock, cv) = &self.pair;
        let mut g = lock.lock().unwrap();
        if *g {
            *g = false;
            return;
        }
        let (mut g2, _) = cv.wait_timeout(g, duration).unwrap();
        *g2 = false;
    }
}

/// Unsafe confinement: attach an owned `NativeWindow` to a `VulkanDevice` via
/// `VulkanDevice::attach_android_surface` (`VK_KHR_android_surface` + `ANativeWindow_setFrameRate`).
#[allow(unsafe_code)]
fn attach_android_window(
    device: &mut VulkanDevice,
    surface_id: SurfaceId,
    size: Size,
    window: NativeWindow,
) -> Result<(), String> {
    let raw_ptr = window.as_ptr();
    // SAFETY: `window` holds an acquired `ANativeWindow` reference whose raw pointer
    // remains valid for the lifetime of `owner` retained by `VulkanDevice`.
    unsafe {
        device.attach_android_surface(
            surface_id,
            size,
            exact_gpu_device::Format::Rgba8Unorm,
            raw_ptr,
            window,
        )
    }
}

struct AndroidFrameHost {
    executor: VulkanFrameExecutor,
    wall_clock: WallClock,
    saves: SaveStore,
    attached: bool,
    pixels: [u32; 2],
}

impl FrameHost<VulkanDevice> for AndroidFrameHost {
    type Executor = VulkanFrameExecutor;
    type Window = NativeWindow;

    fn executor(&mut self) -> &mut Self::Executor {
        &mut self.executor
    }

    fn format(&self) -> Format {
        // LLP 1183.014 N9 / LLP 1187.001 B1: Android target format is Rgba8Unorm.
        Format::Rgba8Unorm
    }

    fn monotonic(&self) -> HostTime {
        HostTime(VulkanFrameExecutor::now())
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
        self.executor.follow(device, SURFACE_ID).map_err(Refusal)?;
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

    let launch_wake = LaunchWake::new();
    let launch_cb = Arc::clone(&launch_wake);
    crossing.register_wake(Arc::new(move || launch_cb.signal()));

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
        launch_wake.wait_timeout(Duration::from_millis(50));
    };

    let capabilities = Capabilities::default();
    let validation = cfg!(debug_assertions);
    let device =
        match VulkanDevice::with_surfaces(capabilities, validation, SurfacePlatform::Android) {
            Ok(d) => d,
            Err(why) => {
                ndk::log_error(&why);
                crossing.set_startup_error(why);
                crossing.complete_window_end(first_window.id);
                return;
            }
        };

    // Real V3 VulkanFrameExecutor on ALooper + AChoreographer + eventfd wake (LLP 1187.001 B4).
    let interrupt = VulkanInterrupt::new();
    let executor = match VulkanFrameExecutor::configured(
        capabilities,
        validation,
        Some(SurfacePlatform::Android),
        &interrupt,
    ) {
        Ok(exec) => exec,
        Err(why) => {
            ndk::log_error(&why);
            crossing.set_startup_error(why);
            crossing.complete_window_end(first_window.id);
            return;
        }
    };

    let (mut handle, notices) = channel_with_wake::<DeviceEvent, NativeWindow>(interrupt.signal());
    crossing.register_wake(Arc::new(interrupt.signal()));

    let initial_shell_id = first_window.id;
    let initial_facts = to_view_facts(first_window.facts);
    let initial_scale = first_window.facts.scale;
    let initial_wall = WallTime(first_window.wall_time_ns);

    let host = AndroidFrameHost {
        executor,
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
    ndk::log_info(&format!(
        "mounted `{game_name}` on Android VulkanFrameExecutor (V3-V5)"
    ));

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
