//! Surface and swapchain calls. Images are owned by the swapchain.
use super::*;
mod chain;
mod surface;
#[cfg(all(test, feature = "surface-tests"))]
#[path = "surface_tests.rs"]
mod surface_tests;
#[cfg(all(test, feature = "surface-tests"))]
use crate::surface_boundary::{Boundary, Event};
use exact_gpu_device::{Format, Size, SurfaceId};
#[cfg(any(target_os = "android", feature = "frame-pacing", test))]
use std::num::NonZeroU32;
#[cfg(all(test, feature = "surface-tests"))]
pub(crate) use surface_tests::Window;

pub(super) struct Wsi {
    surface: khr::surface::Instance,
    chain: khr::swapchain::Device,
    family: u32,
    present_fences: bool,
    #[cfg(all(test, feature = "surface-tests"))]
    fixed_fifo: bool,
    #[cfg(all(test, feature = "surface-tests"))]
    pub(super) submitted: std::cell::Cell<u64>,
}

impl Wsi {
    fn selects_modes(&self) -> bool {
        #[cfg(all(test, feature = "surface-tests"))]
        if self.fixed_fifo {
            return false;
        }
        self.present_fences
    }

    pub fn new(instance: &Instance, raw: &ash::Device, adapter: &Adapter) -> Self {
        Self {
            surface: khr::surface::Instance::new(&instance._entry, &instance.raw),
            chain: khr::swapchain::Device::new(&instance.raw, raw),
            family: adapter.family,
            present_fences: adapter.present_fences,
            #[cfg(all(test, feature = "surface-tests"))]
            fixed_fifo: adapter.fixed_fifo,
            #[cfg(all(test, feature = "surface-tests"))]
            submitted: Default::default(),
        }
    }
}

pub(crate) struct NativeSurface {
    #[cfg(all(test, feature = "surface-tests"))]
    lost: std::cell::Cell<bool>,
    #[cfg(feature = "surface-tests")]
    pub(crate) extent: std::cell::Cell<Option<vk::Extent2D>>,
    /// The transform and extent at which this window system answered suboptimal a chain
    /// that left the surface's turn to the presentation engine.
    suboptimal: std::cell::Cell<Option<Turned>>,
    raw: vk::SurfaceKHR,
    loader: khr::surface::Instance,
    _instance: Rc<Instance>,
    #[cfg(test)]
    trace: Rc<RefCell<crate::trace::Trace>>,
    /// The host's window owner, kept until the surface is destroyed.
    _window: Box<dyn std::any::Any>,
}

impl Drop for NativeSurface {
    fn drop(&mut self) {
        // SAFETY: All swapchains retain this surface and the host window until their destruction.
        unsafe { self.loader.destroy_surface(self.raw, None) };
        #[cfg(test)]
        self.trace.borrow_mut().count(false);
    }
}

pub(crate) struct Chain {
    #[cfg(all(test, feature = "surface-tests"))]
    model: std::cell::RefCell<crate::surface_boundary::ChainModel>,
    #[cfg(all(test, feature = "surface-tests"))]
    front: std::cell::RefCell<Option<surface_tests::FrontImage>>,
    #[cfg(all(test, feature = "surface-tests"))]
    rule: std::cell::Cell<Option<crate::present::Release>>,
    /// The pre-transform this chain was made with, which the Android double compares with
    /// its window's current one at each present.
    #[cfg(all(test, feature = "surface-tests"))]
    pre_transform: vk::SurfaceTransformFlagsKHR,
    /// Set where the chain declares the identity on a turned surface.
    turned: Option<Turned>,
    raw: vk::SwapchainKHR,
    _surface: Rc<NativeSurface>,
    cx: Rc<Context>,
}

impl Drop for Chain {
    fn drop(&mut self) {
        // SAFETY: Closure finished all native uses, or the device returned device loss.
        unsafe { self.cx.wsi().chain.destroy_swapchain(self.raw, None) };
        self.cx.count(false);
        #[cfg(all(test, feature = "surface-tests"))]
        self.cx
            .boundary(|b| b.release_chain(self.raw, self.rule.get()));
    }
}

/// A surface's rotated or mirrored current transform, and the extent of a chain at it.
type Turned = (vk::SurfaceTransformFlagsKHR, vk::Extent2D);

/// The pre-transform a chain declares on a surface with these capabilities, or the refusal
/// of its current transform. The present is a copy, so a chain declares no rotation and no
/// mirror, which nothing would draw (LLP 1187.001 B3). The identity is declared, and so is
/// `INHERIT`, where the platform owns the orientation. At a rotation or a mirror the chain
/// declares the identity where the surface supports it, and the presentation engine turns
/// the picture. That chain is refused where it is suboptimal at every present, since the
/// executor would replace it at every frame: on Android, and on a surface that has
/// answered it so at this transform and extent. A surface that does not support the
/// identity is refused too.
fn pre_transform(
    caps: &vk::SurfaceCapabilitiesKHR,
    color_attachable: bool,
) -> std::result::Result<vk::SurfaceTransformFlagsKHR, Error> {
    use vk::SurfaceTransformFlagsKHR as T;
    let current = caps.current_transform;
    if current == T::IDENTITY
        || current == T::INHERIT
        || (matches!(current, T::ROTATE_90 | T::ROTATE_180 | T::ROTATE_270)
            && caps.supported_transforms.contains(current)
            && color_attachable)
    {
        Ok(current)
    } else {
        Err(Error::Transform(current))
    }
}

/// What a chain is held to where its present mode's own capabilities were asked for before
/// the core ones: the mode's, with what the core query, made last, says of the window as
/// it then is, its extents and its transforms. The validation layer checks an extent
/// against the core query it last saw, so a resized window needs that query made again,
/// and a window turned between the two queries is judged as turned.
fn newest(
    of_mode: Option<vk::SurfaceCapabilitiesKHR>,
    core: vk::SurfaceCapabilitiesKHR,
) -> vk::SurfaceCapabilitiesKHR {
    match of_mode {
        Some(caps) => vk::SurfaceCapabilitiesKHR {
            current_extent: core.current_extent,
            min_image_extent: core.min_image_extent,
            max_image_extent: core.max_image_extent,
            current_transform: core.current_transform,
            supported_transforms: core.supported_transforms,
            ..caps
        },
        None => core,
    }
}

pub(crate) struct Configuration {
    info: vk::SwapchainCreateInfoKHR<'static>,
    turned: Option<Turned>,
    #[cfg(all(test, feature = "surface-tests"))]
    pub limits: (u32, u32),
    #[cfg(all(test, feature = "surface-tests"))]
    pub modes: Vec<vk::PresentModeKHR>,
    /// What the driver itself reported, where a double answered for the window in its place.
    #[cfg(all(test, feature = "surface-tests"))]
    driver: vk::SurfaceCapabilitiesKHR,
}

impl Configuration {
    pub fn format(&self) -> Format {
        match self.info.image_format {
            vk::Format::B8G8R8A8_UNORM => Format::Bgra8Unorm,
            _ => Format::Rgba8Unorm,
        }
    }

    pub fn vk_format(&self) -> vk::Format {
        self.info.image_format
    }

    pub fn readable(&self) -> bool {
        self.info
            .image_usage
            .contains(vk::ImageUsageFlags::TRANSFER_SRC)
    }

    pub fn color_attachable(&self) -> bool {
        self.info
            .image_usage
            .contains(vk::ImageUsageFlags::COLOR_ATTACHMENT)
    }

    pub fn rotation(&self) -> PresentRotation {
        PresentRotation::from_transform(self.info.pre_transform).unwrap_or_default()
    }

    pub fn extent(&self) -> Size {
        Size {
            width: self.info.image_extent.width,
            height: self.info.image_extent.height,
        }
    }
}

impl Context {
    #[cfg(all(test, feature = "surface-tests"))]
    pub fn received<T>(&self, point: Point, result: &Result<T>, suboptimal: bool) {
        let status = match result {
            Ok(_) if suboptimal => vk::Result::SUBOPTIMAL_KHR,
            Ok(_) => vk::Result::SUCCESS,
            Err(e) => *e,
        };
        self.boundary(|b| {
            b.received.push((point, status));
            b.returned(point, status);
        });
    }

    fn wsi(&self) -> &Wsi {
        self.wsi.as_ref().expect("surface-capable device")
    }

    /// Tells or asks the boundary double, when a test installed one.
    #[cfg(all(test, feature = "surface-tests"))]
    pub(super) fn boundary<T>(&self, tell: impl FnOnce(&mut Boundary) -> T) -> Option<T> {
        self.trace.borrow_mut().boundary.as_mut().map(tell)
    }

    #[cfg(all(test, feature = "surface-tests"))]
    pub(super) fn note_queue_idle(&self) {
        if let Some(wsi) = &self.wsi {
            self.boundary(|b| b.events.push(Event::QueueIdle(wsi.submitted.get())));
        }
    }

    #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
    pub fn load_display_timing(&self) -> Option<ash::google::display_timing::Device> {
        self.profile
            .display_timing
            .then(|| ash::google::display_timing::Device::new(&self.instance.raw, &self.raw))
    }

    #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
    pub fn display_timing(&self) -> bool {
        #[cfg(all(test, feature = "surface-tests"))]
        if self.boundary(|b| b.timing.is_some()) == Some(true) {
            return true;
        }
        self.profile.display_timing
    }

    #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
    pub fn timing_now(&self) -> u64 {
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(at) = self
            .boundary(|b| b.timing.as_ref().map(|timing| timing.now))
            .flatten()
        {
            return at;
        }
        crate::monotonic_ns()
    }

    pub fn platform(&self) -> Option<SurfacePlatform> {
        self.instance.platform
    }

    pub fn headless(self: &Rc<Self>) -> std::result::Result<Rc<NativeSurface>, Error> {
        if self.platform() != Some(SurfacePlatform::Headless) {
            return Err(
                "headless surface unavailable; fix: open with SurfacePlatform::Headless"
                    .to_string()
                    .into(),
            );
        }
        self.inject(Point::Headless)?;
        let loader =
            ext::headless_surface::Instance::new(&self.instance._entry, &self.instance.raw);
        // SAFETY: This instance enabled the headless extension; ownership transfers to the surface.
        let raw = unsafe {
            loader.create_headless_surface(&vk::HeadlessSurfaceCreateInfoEXT::default(), None)
        }?;
        self.count(true);
        Ok(Rc::new(NativeSurface {
            #[cfg(all(test, feature = "surface-tests"))]
            lost: Default::default(),
            #[cfg(feature = "surface-tests")]
            extent: Default::default(),
            suboptimal: Default::default(),
            raw,
            loader: self.wsi().surface.clone(),
            _instance: self.instance.clone(),
            #[cfg(test)]
            trace: self.trace.clone(),
            _window: Box::new(()),
        }))
    }

    pub fn binary(self: &Rc<Self>) -> Result<Owned<vk::Semaphore>> {
        self.inject(Point::Binary)?;
        self.native_binary()
    }

    fn native_binary(self: &Rc<Self>) -> Result<Owned<vk::Semaphore>> {
        // SAFETY: The live device owns the new unsignalled binary semaphore.
        unsafe {
            self.raw
                .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
        }
        .map(|raw| Owned::new(raw, self))
    }

    pub fn fence(self: &Rc<Self>) -> Result<Owned<vk::Fence>> {
        self.inject(Point::Fence)?;
        self.native_fence()
    }

    fn native_fence(self: &Rc<Self>) -> Result<Owned<vk::Fence>> {
        // SAFETY: The live device owns the new unsignalled fence.
        unsafe { self.raw.create_fence(&vk::FenceCreateInfo::default(), None) }
            .map(|raw| Owned::new(raw, self))
    }

    pub fn wait_wsi(&self, fence: vk::Fence) -> Result<()> {
        self.wait_wsi_for(fence, crate::present::BOUND.as_nanos() as u64)
    }

    pub fn wait_wsi_for(&self, fence: vk::Fence, timeout: u64) -> Result<()> {
        #[cfg(all(test, feature = "surface-tests"))]
        self.boundary(|b| b.events.push(Event::FenceWait(fence)));
        self.inject(Point::WaitWsi)?;
        #[cfg(all(test, feature = "surface-tests"))]
        let until = std::time::Instant::now() + std::time::Duration::from_nanos(timeout);
        #[cfg(all(test, feature = "surface-tests"))]
        if timeout != 0 && self.boundary(|b| b.needs_idle(fence)) == Some(true) {
            self.idle_until(until)?;
        }
        #[cfg(all(test, feature = "surface-tests"))]
        let simulated = self.boundary(|b| b.simulated_wait(fence, timeout));
        #[cfg(not(all(test, feature = "surface-tests")))]
        let simulated: Option<Option<Result<()>>> = None;
        let result = match simulated.flatten() {
            #[cfg(all(test, feature = "surface-tests"))]
            Some(Ok(())) if self.wsi().present_fences => self.wait_native(
                fence,
                if timeout == 0 {
                    0
                } else {
                    crate::present::left(until)?
                },
            ),
            Some(answer) => answer,
            None => self.wait_native(fence, timeout),
        };
        #[cfg(all(test, feature = "surface-tests"))]
        self.boundary(|b| match result {
            Ok(()) => b.events.push(Event::FenceSignalled(fence)),
            Err(vk::Result::TIMEOUT) if timeout != 0 => b.events.push(Event::FenceExpired),
            Err(_) => {}
        });
        result
    }

    // The real driver behind a simulated terminal loss is still live. Settle its physical
    // fences before delivering loss; the model observes only loss, never a fence signal.
    #[cfg(all(test, feature = "surface-tests"))]
    pub(super) fn settle_simulated_loss(&self) -> Result<()> {
        let until = std::time::Instant::now() + crate::present::BOUND;
        self.wait_queue(until)?;
        if let Some(b) = &self.trace.borrow().boundary {
            let native = |fence: &&vk::Fence| {
                self.wsi.as_ref().is_some_and(|w| w.present_fences)
                    || !b.simulated.contains_key(*fence)
            };
            for fence in b.outstanding_fences().keys().filter(native) {
                self.wait_native(*fence, crate::present::left(until)?)?;
            }
        }
        Ok(())
    }

    fn wait_native(&self, fence: vk::Fence, timeout: u64) -> Result<()> {
        // SAFETY: Only fences attached to a successful operation are awaited.
        unsafe { self.raw.wait_for_fences(&[fence], true, timeout) }
    }

    pub fn reset_wsi(&self, fence: vk::Fence) -> Result<()> {
        self.inject(Point::ResetWsi)?;
        #[cfg(all(test, feature = "surface-tests"))]
        self.boundary(|b| b.simulated_reset(fence));
        // SAFETY: Its previous WSI operation has signalled the fence, established by a host wait.
        unsafe { self.raw.reset_fences(&[fence]) }
    }

    #[cfg(all(test, feature = "surface-tests"))]
    pub fn fixed_fifo(&self) -> bool {
        self.wsi().fixed_fifo
    }

    pub fn present_fences(&self) -> bool {
        #[cfg(all(test, feature = "surface-tests"))]
        if self.boundary(|b| b.simulates_fences()) == Some(true) {
            return true;
        }
        self.wsi().present_fences
    }
}

impl<M: crate::Mode> crate::GraphicsQueue<M> {
    #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
    pub(crate) fn request_surface_rate(
        &self,
        id: SurfaceId,
        _hz: NonZeroU32,
    ) -> std::result::Result<(), String> {
        let surface = self.surfaces.get(&id.0);
        if surface.is_none() && !self.offscreen.contains_key(&id.0) {
            return Err(format!(
                "unknown Vulkan surface {}; fix: attach it first",
                id.0
            ));
        }
        #[cfg(any(target_os = "android", all(test, feature = "surface-tests")))]
        if let Some(surface) = surface {
            let android = self.cx.platform() == Some(SurfacePlatform::Android);
            #[cfg(all(test, feature = "surface-tests"))]
            let android = android || self.cx.boundary(|b| b.android()) == Some(true);
            if android {
                return surface.native.set_android_frame_rate(_hz);
            }
        }
        Ok(())
    }

    /// Attaches a host window and retains it until its surface and swapchain are released.
    ///
    /// # Safety
    ///
    /// The callback must transfer sole ownership of a fresh surface made with the supplied
    /// instance, its enabled window-system extension and default allocator. The window owner
    /// must keep all native window and display handles valid until it is dropped. That is
    /// when its surface is detached, or with the device.
    ///
    /// The chain has the target's own format and the present converts nothing: a surface
    /// that does not advertise that format is refused, with the format named. An Android
    /// window advertises `R8G8B8A8_UNORM` (LLP 1187.001 B1), so its target is `Rgba8Unorm`,
    /// and a `Bgra8Unorm` target is refused there unless the window lists that format too.
    pub unsafe fn attach_native_surface<W: 'static>(
        &mut self,
        id: SurfaceId,
        size: Size,
        format: Format,
        window: W,
        create: impl FnOnce(&Entry, &ash::Instance, &W) -> Result<vk::SurfaceKHR>,
    ) -> std::result::Result<(), String> {
        self.check_attach(id, size, format)?;
        let cx = self.cx.clone();
        let raw = create(&cx.instance._entry, &cx.instance.raw, &window)
            .map_err(|e| self.surface_error(crate::present::Call::Attach, e.into()))?;
        let native = self.owned_window(raw, window);
        self.attach(id, size, format, native)
    }

    fn owned_window<W: 'static>(&self, raw: vk::SurfaceKHR, window: W) -> Rc<NativeSurface> {
        let cx = &self.cx;
        cx.count(true);
        Rc::new(NativeSurface {
            #[cfg(all(test, feature = "surface-tests"))]
            lost: Default::default(),
            #[cfg(feature = "surface-tests")]
            extent: Default::default(),
            suboptimal: Default::default(),
            raw,
            loader: cx.wsi().surface.clone(),
            _instance: cx.instance.clone(),
            #[cfg(test)]
            trace: cx.trace.clone(),
            _window: Box::new(window),
        })
    }
}

/// Query the current count and then the values. Each call can fail independently and
/// a changing list can outgrow the supplied array between queries.
fn enumerate<T: Default + Clone>(
    mut query: impl FnMut(&mut u32, *mut T) -> Result<()>,
) -> Result<Vec<T>> {
    loop {
        let mut count = 0;
        query(&mut count, std::ptr::null_mut())?;
        let mut values = Vec::new();
        if count == 0 {
            return Ok(values);
        }
        values
            .try_reserve_exact(count as usize)
            .map_err(|_| vk::Result::ERROR_OUT_OF_HOST_MEMORY)?;
        values.resize(count as usize, T::default());
        match query(&mut count, values.as_mut_ptr()) {
            Ok(()) => {
                values.truncate(count as usize);
                return Ok(values);
            }
            Err(vk::Result::INCOMPLETE) => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod pre_transform_tests {
    use super::*;

    #[test]
    fn pre_transform_admits_rotations_and_refuses_mirrors_and_unadvertised() {
        use vk::SurfaceTransformFlagsKHR as T;
        let caps = |current: T, supported: T| vk::SurfaceCapabilitiesKHR {
            current_transform: current,
            supported_transforms: supported,
            ..Default::default()
        };
        for t in [
            T::IDENTITY,
            T::INHERIT,
            T::ROTATE_90,
            T::ROTATE_180,
            T::ROTATE_270,
        ] {
            assert_eq!(pre_transform(&caps(t, t), true).unwrap(), t);
        }
        // Unadvertised rotation or non-color-attachable surface must be refused.
        assert!(pre_transform(&caps(T::ROTATE_90, T::IDENTITY), true).is_err());
        assert!(pre_transform(&caps(T::ROTATE_90, T::ROTATE_90), false).is_err());
        // Mirror transforms are always refused.
        for mirror in [
            T::HORIZONTAL_MIRROR,
            T::HORIZONTAL_MIRROR_ROTATE_90,
            T::HORIZONTAL_MIRROR_ROTATE_180,
            T::HORIZONTAL_MIRROR_ROTATE_270,
        ] {
            assert!(pre_transform(&caps(mirror, mirror), true).is_err());
        }
    }
}
