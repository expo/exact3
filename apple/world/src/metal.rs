//! Direct Metal [`FrameHost`] over [`exact_gpu_metal::HostLayer`] and
//! [`exact_gpu_metal::MetalFrameExecutor`] (LLP 1187.000 A1, LLP 1210.006 D2).
//!
//! Main constructs [`HostLayer`] on `WorldView`'s `CAMetalLayer` and resizes it
//! on `layoutSubviews`. The dedicated world frame thread creates [`MetalDevice`]
//! (`!Send`), drives it through [`exact_game_mount::Mount`] + [`MetalFrameExecutor`],
//! and never touches the UIKit main thread.

use crate::{
    AppleEvent, AppleMount, AppleWindow, Closure, FrameHost, HostTime, Make, Output, Reading,
    Refusal, ViewFacts, WallTime,
};
use exact_gpu_device::{Capabilities, Format, SurfaceId};
use exact_gpu_metal::{
    HostLayer, MetalDevice, MetalFrameExecutor, MetalSurfaceConfig, WINDOW_FORMAT,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const SURFACE: SurfaceId = SurfaceId(1);
const MAX_EXTENT: u32 = 8_192;

/// Frame-thread Metal host implementing [`exact_game_mount::FrameHost<MetalDevice>`].
pub struct MetalFrameHost {
    executor: MetalFrameExecutor,
    epoch_wall_ns: u64,
    size: [u32; 2],
    standalone_fallback: bool,
    wake: Arc<dyn Fn() + Send + Sync>,
    frames_presented: Arc<AtomicU64>,
    saved: Option<Vec<u8>>,
    aside: Option<Vec<u8>>,
}

impl MetalFrameHost {
    pub fn new(
        host_layer: Option<HostLayer>,
        standalone_fallback: bool,
        wake: Arc<dyn Fn() + Send + Sync>,
        frames_presented: Arc<AtomicU64>,
    ) -> Self {
        let mut executor = MetalFrameExecutor::new(SURFACE, Capabilities::default());
        if let Some(layer) = host_layer {
            executor = executor.with_host_layer(layer);
        }
        let epoch_wall_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| u64::try_from(d.as_nanos()).ok())
            .unwrap_or(0);
        Self {
            executor,
            epoch_wall_ns,
            size: [1, 1],
            standalone_fallback,
            wake,
            frames_presented,
            saved: None,
            aside: None,
        }
    }

    /// Last saved envelope written by `Mount`.
    pub fn saved(&self) -> Option<&[u8]> {
        self.saved.as_deref()
    }
}

impl FrameHost<MetalDevice> for MetalFrameHost {
    type Executor = MetalFrameExecutor;
    type Window = AppleWindow;

    fn executor(&mut self) -> &mut Self::Executor {
        &mut self.executor
    }

    fn format(&self) -> Format {
        WINDOW_FORMAT
    }

    fn monotonic(&self) -> HostTime {
        HostTime(self.executor.now_ns())
    }

    fn wall(&self) -> WallTime {
        WallTime(self.epoch_wall_ns.saturating_add(self.executor.now_ns()))
    }

    fn attach(
        &mut self,
        d: &mut MetalDevice,
        window: &Self::Window,
        pixels: [u32; 2],
    ) -> Result<SurfaceId, Refusal> {
        let clamped = clamp_pixels(pixels);
        if let Some(ref layer) = window.host_layer {
            d.attach_host_layer(SURFACE, layer, clamped, true)
                .map_err(Refusal)?;
        } else if self.standalone_fallback {
            let layer = objc2_quartz_core::CAMetalLayer::new();
            d.attach_metal_layer(
                SURFACE,
                layer,
                MetalSurfaceConfig {
                    width: clamped[0],
                    height: clamped[1],
                    format: WINDOW_FORMAT,
                    allows_next_drawable_timeout: true,
                },
            )
            .map_err(Refusal)?;
        } else {
            return Err(Refusal(
                "missing Metal HostLayer; fix: pass HostLayer from main or enable standalone fallback"
                    .into(),
            ));
        }
        self.size = clamped;
        Ok(SURFACE)
    }

    fn resize(&mut self, d: &mut MetalDevice, pixels: [u32; 2]) -> Result<(), Refusal> {
        let clamped = clamp_pixels(pixels);
        if clamped != self.size {
            d.resize_metal_layer(SURFACE, clamped[0], clamped[1])
                .map_err(Refusal)?;
            self.size = clamped;
        }
        Ok(())
    }

    fn fits(&mut self, _d: &mut MetalDevice, pixels: [u32; 2]) -> bool {
        clamp_pixels(pixels) == self.size
    }

    fn detach(&mut self, d: &mut MetalDevice) -> Result<Closure, Refusal> {
        if d.is_lost() {
            d.detach_surface(SURFACE);
            return Ok(Closure::DeviceLost);
        }
        d.detach_surface(SURFACE);
        Ok(Closure::Released)
    }

    fn close_lost(&mut self, device: &mut MetalDevice) {
        device.detach_surface(SURFACE);
    }

    fn envelope(&mut self, bytes: &[u8], aside: Option<&Refusal>) -> Result<(), Refusal> {
        if aside.is_some() {
            self.aside = Some(bytes.to_vec());
        } else {
            self.saved = Some(bytes.to_vec());
        }
        Ok(())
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

/// Opens an [`AppleMount`] driven by [`MetalDevice`] + [`MetalFrameExecutor`] on its
/// dedicated frame thread (LLP 1187.000 A1).
pub fn open_metal_mount(
    surface_name: impl Into<String>,
    make: Make<AppleEvent>,
    args: impl Into<String>,
    facts: ViewFacts,
    window: AppleWindow,
    standalone_fallback: bool,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<AppleMount, String> {
    let frames_presented = Arc::new(AtomicU64::new(0));
    let frames_for_host = frames_presented.clone();
    let layer_for_thread = window.host_layer.clone();
    AppleMount::spawn_mount(
        surface_name.into(),
        make,
        args.into(),
        facts,
        window,
        frames_presented,
        move || {
            let device = match &layer_for_thread {
                Some(layer) => MetalDevice::for_host(layer, Capabilities::default())?,
                None => MetalDevice::new(Capabilities::default())?,
            };
            let host =
                MetalFrameHost::new(layer_for_thread, standalone_fallback, wake, frames_for_host);
            Ok((host, device))
        },
    )
}

fn clamp_pixels(pixels: [u32; 2]) -> [u32; 2] {
    [
        pixels[0].clamp(1, MAX_EXTENT),
        pixels[1].clamp(1, MAX_EXTENT),
    ]
}
