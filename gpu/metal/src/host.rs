//! A view-owned backing layer and the device on its session's frame thread.
use super::*;
use objc2::{MainThreadMarker, Message};
use objc2_quartz_core::CAMetalLayer;
use std::{cell::Cell, rc::Rc};

/// A view's backing layer, configured on the main thread with the system Metal device.
/// Keep a clone on main for layout. Call [`HostLayer::set_pixel_size`] there first,
/// then send those pixels and the view's visibility to the frame thread for attachment
/// or resize. Turn off automatic drawable resizing (`MTKView.autoResizeDrawable`).
/// Either order can skip a picture. At an unchanged frame extent, four consecutive
/// mismatched drawables may skip. The fifth refuses the present with both sizes.
/// Main owns every layer property. Keep the assigned device, drawable pool, format,
/// colour space, framebuffer access and timeout for the lifetime of the handle.
/// The frame thread asks only for the next drawable. See [Creating a custom Metal view](https://developer.apple.com/documentation/metal/creating-a-custom-metal-view).
/// On main, never hold the layer's Objective-C monitor while waiting for the frame thread.
/// Resizing needs no lock because the monitor protects the attachment claim.
///
/// After detach, loss or drop, the executor releases its drawables and command
/// buffers before returning its own layer references to main. Metal and Core
/// Animation may retain the layer through a drawable still presenting. Its last
/// release and deallocation may run on one of their threads.
#[derive(Clone)]
pub struct HostLayer {
    pub(super) layer: ffi::Layer,
    device: Obj<dyn MTLDevice>,
    adapter: AdapterIdentity,
}

impl HostLayer {
    pub fn new(layer: &CAMetalLayer, main: MainThreadMarker) -> Result<Self, String> {
        let (device, adapter) = ffi::native("choose the host layer's device", || {
            MTLCreateSystemDefaultDevice().map(|device| {
                let adapter = identity(&device);
                (device, adapter)
            })
        })?
        .ok_or("no default Metal device; fix: use a Metal-capable display")?;
        let layer = ffi::native("retain the host's backing layer", || {
            ffi::Layer::new(layer.retain(), true)
        })?;
        surface::configure_view_layer(layer.on_main(main), main, &device)?;
        Ok(Self {
            layer,
            device,
            adapter,
        })
    }

    /// Set the drawable extent from view layout. A zero side suspends presentation
    /// through the size value sent to the frame thread and leaves the pool alone.
    pub fn set_pixel_size(&self, pixels: [u32; 2], main: MainThreadMarker) -> Result<(), String> {
        surface::size_view_layer(&self.layer, pixels, main)
    }

    /// An attempted release off main gives back the live value and its refusal.
    pub fn release(self) -> Result<(), (Self, &'static str)> {
        if MainThreadMarker::new().is_none() {
            return Err((
                self,
                "a host layer needs the main thread; fix: return it to the view",
            ));
        }
        Ok(())
    }
}

thread_local! {
    static DEVICES: Cell<usize> = const { Cell::new(0) };
    static EXCLUSIVE: Cell<bool> = const { Cell::new(false) };
}

/// The reservation follows the logical device through recovery.
pub(super) struct DeviceThread {
    pub(super) host: bool,
}
impl DeviceThread {
    pub fn claim(host: bool) -> Result<Rc<Self>, String> {
        if EXCLUSIVE.get() || (host && DEVICES.get() != 0) {
            return Err("frame thread already owns a device; fix: detach and drop it first".into());
        }
        if host && MainThreadMarker::new().is_some() {
            return Err("host device needs a frame thread; fix: make it off main".into());
        }
        DEVICES.set(DEVICES.get() + 1);
        EXCLUSIVE.set(host);
        Ok(Rc::new(Self { host }))
    }
}
impl Drop for DeviceThread {
    fn drop(&mut self) {
        DEVICES.set(DEVICES.get() - 1);
        EXCLUSIVE.set(false);
    }
}

impl MetalDevice {
    /// Create the frame executor on the device main assigned to this view.
    pub fn for_host(host: &HostLayer, requested: Capabilities) -> Result<Self, String> {
        Self::make(
            requested,
            DeviceThread::claim(true)?,
            Some(host.device.clone()),
        )
    }

    /// Attach with the current view size and visibility, including on reattachment.
    /// Apply subsequent host values before taking the affected frame.
    pub fn attach_host_layer(
        &mut self,
        surface: SurfaceId,
        host: &HostLayer,
        pixels: [u32; 2],
        visible: bool,
    ) -> Result<(), String> {
        if !self.thread.host {
            return Err("host layer needs its session device; fix: use MetalDevice::for_host on the frame thread".into());
        }
        self.attach_view(surface, host, pixels, visible)
    }

    pub(super) fn attach_view(
        &mut self,
        surface: SurfaceId,
        host: &HostLayer,
        pixels: [u32; 2],
        visible: bool,
    ) -> Result<(), String> {
        if self.adapter != host.adapter {
            return Err(format!(
                "host layer belongs to another Metal device ({:?}, executor {:?}); fix: create the executor for this host layer",
                host.adapter, self.adapter
            ));
        }
        self.convert_presents()?;
        self.attach_layer(
            surface,
            host.layer.clone(),
            MetalSurfaceConfig {
                width: pixels[0],
                height: pixels[1],
                format: WINDOW_FORMAT,
                allows_next_drawable_timeout: true,
            },
            visible,
        )
    }
}

#[cfg(all(test, any(target_os = "macos", target_env = "sim")))]
#[test]
fn another_host_device_is_refused_before_claiming_its_layer() {
    let device = MTLCreateSystemDefaultDevice().unwrap();
    let mut host = HostLayer {
        adapter: identity(&device),
        device,
        layer: ffi::Layer::new(CAMetalLayer::new(), true),
    };
    let mut executor = MetalDevice::for_host(&host, Capabilities::default()).unwrap();
    assert_eq!(executor.adapter_identity(), host.adapter);
    // The registry identity carried from a different view on a single-GPU system.
    host.adapter.device ^= 1;
    let why = executor
        .attach_host_layer(SurfaceId(1), &host, [8, 8], false)
        .unwrap_err();
    assert!(
        why.contains("another Metal device") && why.contains("fix:"),
        "{why}"
    );
    assert!(executor.metal_surface(SurfaceId(1)).is_none());
    host.adapter = executor.adapter_identity();
    executor
        .attach_host_layer(SurfaceId(1), &host, [8, 8], false)
        .unwrap();
}
