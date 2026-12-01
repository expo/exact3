//! Surface and swapchain calls. Images are owned by the swapchain.
use super::*;
#[cfg(all(test, feature = "surface-tests"))]
#[path = "surface_tests.rs"]
mod surface_tests;
#[cfg(all(test, feature = "surface-tests"))]
use crate::surface_boundary::{Boundary, Event};
use exact_gpu_device::{Format, Size, SurfaceId};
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
        self.cx.boundary(|b| {
            b.simulated.retain(|_, (chain, _)| *chain != self.raw);
            b.events.push(Event::Release(self.raw, self.rule.get()));
        });
    }
}

pub(crate) struct Configuration {
    info: vk::SwapchainCreateInfoKHR<'static>,
    #[cfg(all(test, feature = "surface-tests"))]
    pub limits: (u32, u32),
    #[cfg(all(test, feature = "surface-tests"))]
    pub modes: Vec<vk::PresentModeKHR>,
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

impl crate::VulkanDevice {
    /// Attaches a host window and retains it until its surface and swapchain are released.
    ///
    /// # Safety
    ///
    /// The callback must transfer sole ownership of a fresh surface made with the supplied
    /// instance, its enabled window-system extension and default allocator. The window owner
    /// must keep all native window and display handles valid until it is dropped. That is
    /// when its surface is detached, or with the device.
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

impl NativeSurface {
    fn call(&self, cx: &Context, point: Point) -> Result<()> {
        let result = cx.inject(point);
        #[cfg(all(test, feature = "surface-tests"))]
        if result == Err(vk::Result::ERROR_SURFACE_LOST_KHR) {
            self.lost.set(true);
        }
        result
    }

    pub fn configuration(
        &self,
        cx: &Context,
        size: Size,
        format: Format,
        convert: bool,
    ) -> std::result::Result<Configuration, Error> {
        #[cfg(all(test, feature = "surface-tests"))]
        if self.lost.get() {
            return Err(vk::Result::ERROR_SURFACE_LOST_KHR.into());
        }
        let wsi = cx.wsi();
        let loader = &wsi.surface;
        let gpu = cx.physical;
        // SAFETY: Each query uses this surface's creating instance, selected adapter and queue family.
        let (caps, formats, modes) = unsafe {
            self.call(cx, Point::Support)?;
            if !loader.get_physical_device_surface_support(gpu, wsi.family, self.raw)? {
                return Err(
                    "graphics queue cannot present; fix: use a surface supported by this queue"
                        .to_string()
                        .into(),
                );
            }
            let formats = enumerate(|n, out| {
                self.call(cx, Point::Formats)?;
                (loader.fp().get_physical_device_surface_formats_khr)(gpu, self.raw, n, out)
                    .result()
            })?;
            let modes = enumerate(|n, out| {
                self.call(cx, Point::Modes)?;
                (loader.fp().get_physical_device_surface_present_modes_khr)(gpu, self.raw, n, out)
                    .result()
            })?;
            #[cfg(all(test, feature = "surface-tests"))]
            let modes = cx.boundary(|b| b.modes.clone()).flatten().unwrap_or(modes);
            // The compatibility query below names FIFO, which the surface must report first.
            if !modes.contains(&vk::PresentModeKHR::FIFO) {
                return Err(
                    "Vulkan surface has no FIFO present mode; fix: use another surface"
                        .to_string()
                        .into(),
                );
            }
            self.call(cx, Point::Capabilities)?;
            let caps = if wsi.selects_modes() {
                let query = khr::get_surface_capabilities2::Instance::new(
                    &cx.instance._entry,
                    &cx.instance.raw,
                );
                let mut mode =
                    vk::SurfacePresentModeEXT::default().present_mode(vk::PresentModeKHR::FIFO);
                let input = vk::PhysicalDeviceSurfaceInfo2KHR::default()
                    .surface(self.raw)
                    .push_next(&mut mode);
                let mut compatible = vec![vk::PresentModeKHR::default(); modes.len()];
                let mut output = vk::SurfacePresentModeCompatibilityEXT::default()
                    .present_modes(&mut compatible);
                let mut result = vk::SurfaceCapabilities2KHR::default().push_next(&mut output);
                query.get_physical_device_surface_capabilities2(gpu, &input, &mut result)?;
                let caps = result.surface_capabilities;
                let n = output.present_mode_count as usize;
                if !compatible
                    .get(..n)
                    .is_some_and(|m| m.contains(&vk::PresentModeKHR::FIFO))
                {
                    return Err("incompatible FIFO surface; fix: choose another window"
                        .to_string()
                        .into());
                }
                // Chain creation is held to the extents of the core query, read last. The
                // validation layer checks an extent against the core query it last saw, so
                // a resized window needs this query made again.
                let core = loader.get_physical_device_surface_capabilities(gpu, self.raw)?;
                vk::SurfaceCapabilitiesKHR {
                    current_extent: core.current_extent,
                    min_image_extent: core.min_image_extent,
                    max_image_extent: core.max_image_extent,
                    ..caps
                }
            } else {
                loader.get_physical_device_surface_capabilities(gpu, self.raw)?
            };
            (caps, formats, modes)
        };
        // Only a test reads the reported modes again.
        #[cfg(not(all(test, feature = "surface-tests")))]
        drop(modes);
        let extent = vk::Extent2D {
            width: size.width,
            height: size.height,
        };
        let current = caps.current_extent;
        #[cfg(all(test, feature = "surface-tests"))]
        let current = cx
            .boundary(|b| b.current_extent)
            .flatten()
            .unwrap_or(current);
        #[cfg(feature = "surface-tests")]
        let current = self.extent.get().unwrap_or(current);
        let size_ok = |x, lo, hi| (lo..=hi).contains(&x);
        if (current.width != u32::MAX && current != extent)
            || !size_ok(
                size.width,
                caps.min_image_extent.width,
                caps.max_image_extent.width,
            )
            || !size_ok(
                size.height,
                caps.min_image_extent.height,
                caps.max_image_extent.height,
            )
        {
            return Err(Error::Extent(size));
        }
        #[cfg(all(test, feature = "surface-tests"))]
        let formats = if cx.boundary(|b| b.bgra_only) == Some(true) {
            formats
                .into_iter()
                .filter(|f| f.format == vk::Format::B8G8R8A8_UNORM)
                .collect()
        } else {
            formats
        };
        let format = crate::convert::format(format);
        let f = formats
            .iter()
            .find(|f| f.format == format || f.format == vk::Format::UNDEFINED)
            .or_else(|| {
                use vk::FormatFeatureFlags as F;
                let bgra = vk::Format::B8G8R8A8_UNORM;
                (convert
                    && cx
                        .format_features(format)
                        .optimal_tiling_features
                        .contains(F::BLIT_SRC)
                    && cx
                        .format_features(bgra)
                        .optimal_tiling_features
                        .contains(F::BLIT_DST))
                .then(|| formats.iter().find(|f| f.format == bgra))
                .flatten()
            })
            .ok_or_else(|| {
                format!(
                    "unsupported surface format {format:?}; fix: attach in an advertised format"
                )
            })?;
        let usage = vk::ImageUsageFlags::TRANSFER_DST;
        if !caps.supported_usage_flags.contains(usage) {
            return Err(
                "Vulkan surface cannot take a transfer destination; fix: use another surface"
                    .to_string()
                    .into(),
            );
        }
        let usage = usage | (caps.supported_usage_flags & vk::ImageUsageFlags::TRANSFER_SRC);
        let alpha = [
            vk::CompositeAlphaFlagsKHR::OPAQUE,
            vk::CompositeAlphaFlagsKHR::INHERIT,
            vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
            vk::CompositeAlphaFlagsKHR::POST_MULTIPLIED,
        ]
        .into_iter()
        .find(|a| caps.supported_composite_alpha.contains(*a))
        .ok_or_else(|| "no supported surface alpha mode; fix: use another surface".to_string())?;
        let count = caps.min_image_count.max(3);
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(self.raw)
            .min_image_count(if caps.max_image_count == 0 {
                count
            } else {
                count.min(caps.max_image_count)
            })
            .image_format(if f.format == vk::Format::UNDEFINED {
                format
            } else {
                f.format
            })
            .image_color_space(f.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(usage)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(alpha)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(false);
        Ok(Configuration {
            info,
            #[cfg(all(test, feature = "surface-tests"))]
            limits: (caps.min_image_count, caps.max_image_count),
            #[cfg(all(test, feature = "surface-tests"))]
            modes,
        })
    }

    pub fn chain(
        self: &Rc<Self>,
        cx: &Rc<Context>,
        configuration: &Configuration,
        old: Option<&Chain>,
    ) -> Result<(Chain, Vec<vk::Image>)> {
        // Even a failed create with oldSwapchain retires it. The double must also
        // allow the real call to retire it before returning its scripted failure.
        let scripted = self.call(cx, Point::CreateChain);
        if old.is_none() {
            #[cfg(all(test, feature = "surface-tests"))]
            if let Err(e) = scripted {
                cx.boundary(|b| b.returned(Point::CreateChain, e));
            }
            scripted?;
            // The strictest window system refuses a second chain beside a retired one.
            #[cfg(all(test, feature = "surface-tests"))]
            if cx.boundary(|b| !b.strict && b.live_chains(self.raw) != 0) == Some(true) {
                return Err(vk::Result::ERROR_NATIVE_WINDOW_IN_USE_KHR);
            }
        }
        let loader = &cx.wsi().chain;
        let modes = [vk::PresentModeKHR::FIFO];
        let mut selected = vk::SwapchainPresentModesCreateInfoEXT::default().present_modes(&modes);
        let mut info = configuration
            .info
            .old_swapchain(old.map_or(vk::SwapchainKHR::null(), |c| c.raw));
        if cx.wsi().selects_modes() {
            info = info.push_next(&mut selected);
        }
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(old) = old {
            cx.boundary(|b| b.events.push(Event::Retire(old.raw)));
        }
        // SAFETY: Configuration matches queried capabilities; any old chain is still owned by the surface.
        let created = unsafe { loader.create_swapchain(&info, None) };
        #[cfg(all(test, feature = "surface-tests"))]
        cx.boundary(|b| {
            b.returned(
                Point::CreateChain,
                created.and(scripted).err().unwrap_or(vk::Result::SUCCESS),
            )
        });
        let raw = created?;
        cx.count(true);
        #[cfg(all(test, feature = "surface-tests"))]
        cx.boundary(|b| {
            b.events
                .push(Event::NewChain(raw, self.raw, old.map(|c| c.raw)))
        });
        let chain = Chain {
            #[cfg(all(test, feature = "surface-tests"))]
            model: Default::default(),
            #[cfg(all(test, feature = "surface-tests"))]
            front: Default::default(),
            #[cfg(all(test, feature = "surface-tests"))]
            rule: Default::default(),
            raw,
            _surface: self.clone(),
            cx: cx.clone(),
        };
        // SAFETY: The new chain owns its images. The query gets null or writable storage for the supplied count.
        let images = scripted.and_then(|()| unsafe {
            enumerate(|n, out| {
                cx.inject(Point::Images)?;
                (loader.fp().get_swapchain_images_khr)(loader.device(), raw, n, out).result()
            })
        });
        #[cfg(all(test, feature = "surface-tests"))]
        let images = images.and_then(|images| {
            if chain.profile() == crate::surface_boundary::Profile::HeldFront {
                *chain.front.borrow_mut() = Some(surface_tests::FrontImage::new(cx)?);
            }
            Ok(images)
        });
        match images {
            Ok(images) => Ok((chain, images)),
            Err(e) => {
                // A chain that never gave an image has nothing pending.
                chain.destroy(crate::present::Release::Evidence);
                Err(e)
            }
        }
    }
}

impl Configuration {
    pub fn format(&self) -> Format {
        match self.info.image_format {
            vk::Format::B8G8R8A8_UNORM => Format::Bgra8Unorm,
            _ => Format::Rgba8Unorm,
        }
    }

    pub fn readable(&self) -> bool {
        self.info
            .image_usage
            .contains(vk::ImageUsageFlags::TRANSFER_SRC)
    }
}

impl Chain {
    #[cfg(all(test, feature = "surface-tests"))]
    fn profile(&self) -> crate::surface_boundary::Profile {
        use crate::surface_boundary::Profile;
        self.cx
            .trace
            .borrow()
            .boundary
            .as_ref()
            .filter(|b| !b.strict)
            .map_or(Profile::Immediate, |b| b.profile)
    }

    fn status(&self, point: Point) -> Result<()> {
        let result = self.cx.inject(point);
        #[cfg(all(test, feature = "surface-tests"))]
        let result = {
            use crate::surface_boundary::Profile;
            let profile = self.profile();
            let mut result = self.model.borrow_mut().answer(profile, result);
            let mut shown = profile == Profile::Persistent && self.model.borrow().persists();
            if point == Point::Acquire && result.is_ok() {
                if profile == Profile::Suboptimal {
                    result = Err(vk::Result::SUBOPTIMAL_KHR);
                    shown = true;
                } else if profile == Profile::UnchangedExtent {
                    let mut trace = self.cx.trace.borrow_mut();
                    let b = trace.boundary.as_mut().unwrap();
                    if b.invalidated == Some(self.raw) {
                        b.invalidated = None;
                        shown = true;
                        result = self
                            .model
                            .borrow_mut()
                            .answer(profile, Err(vk::Result::ERROR_OUT_OF_DATE_KHR));
                    }
                }
            }
            if result == Err(vk::Result::ERROR_SURFACE_LOST_KHR) {
                self._surface.lost.set(true);
            }
            if shown {
                self.cx.boundary(|b| b.shown += 1);
            }
            result
        };
        result
    }
    #[cfg(all(test, feature = "surface-tests"))]
    pub fn handle(&self) -> vk::SwapchainKHR {
        self.raw
    }
    /// Destroys the swapchain under the release rule its owner applied.
    pub fn destroy(self, _rule: crate::present::Release) {
        #[cfg(all(test, feature = "surface-tests"))]
        self.rule.set(Some(_rule));
    }
    pub fn acquire(
        &self,
        semaphore: &mut Owned<vk::Semaphore>,
        fence: &mut Owned<vk::Fence>,
    ) -> Result<(u32, bool)> {
        #[cfg(all(test, feature = "surface-tests"))]
        let cx = &self.cx;
        let suboptimal = match self.status(Point::Acquire) {
            Err(vk::Result::SUBOPTIMAL_KHR) => true,
            result => {
                result?;
                false
            }
        };
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(error) = cx.boundary(|b| b.acquire_result.take()).flatten() {
            return Err(error);
        }
        let result = self.next_image(crate::present::BOUND.as_nanos() as u64, semaphore, fence);
        #[cfg(all(test, feature = "surface-tests"))]
        cx.boundary(|b| match result {
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => b.native_out_of_date += 1,
            Ok((index, status)) => {
                b.native_suboptimal += status as usize;
                b.events
                    .push(Event::Acquire(self.raw, index, semaphore.raw));
                b.events
                    .push(Event::AcquireFence(self.raw, index, fence.raw));
            }
            Err(_) => {}
        });
        let (index, status) = result?;
        Ok((index, status || suboptimal))
    }

    pub fn present(
        &self,
        index: u32,
        finished: vk::Semaphore,
        fence: Option<vk::Fence>,
    ) -> Result<bool> {
        #[cfg(all(test, feature = "surface-tests"))]
        let cx = &self.cx;
        let scripted = self.status(Point::Present);
        let given = fence.filter(|_| self.cx.wsi().present_fences);
        // A dealt rejection runs the native present only when its queue operations
        // are known to be enqueued. An unclassified answer exercises no enqueue.
        let unqueued = !matches!(
            scripted,
            Ok(())
                | Err(vk::Result::SUBOPTIMAL_KHR
                    | vk::Result::ERROR_OUT_OF_DATE_KHR
                    | vk::Result::ERROR_SURFACE_LOST_KHR
                    | vk::Result::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT)
        ) && scripted != Err(vk::Result::from_raw(-1_000_208_000));
        let native = if unqueued {
            scripted.map(|_| false)
        } else {
            self.queue_present(index, finished, given)
        };
        let result = native.and_then(|suboptimal| match scripted {
            Ok(()) => Ok(suboptimal),
            Err(vk::Result::SUBOPTIMAL_KHR) => Ok(true),
            Err(error) => Err(error),
        });
        #[cfg(all(test, feature = "surface-tests"))]
        if result.is_ok()
            && let Some(front) = self.front.borrow_mut().as_mut()
        {
            front.displayed = Some(index);
        }
        #[cfg(all(test, feature = "surface-tests"))]
        cx.boundary(|b| {
            if !unqueued
                && !matches!(
                    native,
                    Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY
                        | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)
                )
            {
                b.events
                    .push(Event::DriverPresent(self.raw, finished, given));
            }
            b.native_suboptimal += usize::from(native == Ok(true));
            b.native_out_of_date += usize::from(native == Err(vk::Result::ERROR_OUT_OF_DATE_KHR));
            b.events
                .push(Event::Present(self.raw, index, finished, result));
            if let Some(fence) = fence {
                b.present_fence(
                    self.raw,
                    index,
                    fence,
                    given.is_some() && !unqueued,
                    &result,
                );
            }
        });
        result
    }

    fn queue_present(
        &self,
        index: u32,
        finished: vk::Semaphore,
        fence: Option<vk::Fence>,
    ) -> Result<bool> {
        let cx = &self.cx;
        let mut info = vk::PresentInfoKHR::default()
            .wait_semaphores(std::slice::from_ref(&finished))
            .swapchains(std::slice::from_ref(&self.raw))
            .image_indices(std::slice::from_ref(&index));
        let mut fenced = vk::SwapchainPresentFenceInfoEXT::default().fences(fence.as_slice());
        if fence.is_some() {
            info = info.push_next(&mut fenced);
        }
        // SAFETY: The image is acquired in PRESENT_SRC. The queue signalled each binary wait after rendering.
        unsafe { cx.wsi().chain.queue_present(cx.queue, &info) }
    }

    fn next_image(
        &self,
        timeout: u64,
        semaphore: &mut Owned<vk::Semaphore>,
        fence: &mut Owned<vk::Fence>,
    ) -> Result<(u32, bool)> {
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(front) = self.front.borrow_mut().as_mut() {
            return front.acquire(self, timeout, semaphore, fence);
        }
        self.driver_acquire(timeout, semaphore.raw, fence.raw)
    }

    fn driver_acquire(
        &self,
        timeout: u64,
        semaphore: vk::Semaphore,
        fence: vk::Fence,
    ) -> Result<(u32, bool)> {
        // SAFETY: Only a current, non-retired swapchain is acquired. Its acquire semaphore and fence are idle and unsignalled.
        unsafe {
            self.cx
                .wsi()
                .chain
                .acquire_next_image(self.raw, timeout, semaphore, fence)
        }
    }
}

#[cfg(target_os = "linux")]
impl crate::VulkanDevice {
    /// Attaches an owned desktop window. The game's target is RGBA8. On a
    /// BGRA8-only window the presentation copy converts the channels.
    pub fn attach_window<W>(
        &mut self,
        id: SurfaceId,
        size: Size,
        window: Arc<W>,
    ) -> std::result::Result<(), String>
    where
        W: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle + 'static,
    {
        self.desktop_window(id, size, window, crate::present::Attachment::Window)
            .map(drop)
    }

    /// Reattaches from the retained window. A surface lost again before attachment
    /// returns false. A raced extent defers the first image until a matching resize.
    pub fn reattach_window<W>(
        &mut self,
        id: SurfaceId,
        size: Size,
        window: Arc<W>,
    ) -> std::result::Result<bool, String>
    where
        W: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle + 'static,
    {
        self.desktop_window(id, size, window, crate::present::Attachment::Renewal)
    }

    fn desktop_window<W>(
        &mut self,
        id: SurfaceId,
        size: Size,
        window: Arc<W>,
        attachment: crate::present::Attachment,
    ) -> std::result::Result<bool, String>
    where
        W: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle + 'static,
    {
        use raw_window_handle::{RawDisplayHandle as Display, RawWindowHandle as Window};
        let format = Format::Rgba8Unorm;
        self.check_attach(id, size, format)?;
        let display = window
            .display_handle()
            .map_err(|e| format!("window display: {e}; fix: attach a live window"))?;
        let handle = window
            .window_handle()
            .map_err(|e| format!("window handle: {e}; fix: attach a live window"))?;
        let instance = &self.cx.instance;
        // SAFETY: The borrowed handles are live for creation. The native surface keeps
        // their window owner through its destruction, after the last swapchain. Each
        // call uses this instance's enabled extension and the default allocator.
        let raw = unsafe {
            match (self.cx.platform(), display.as_raw(), handle.as_raw()) {
                (Some(SurfacePlatform::Xlib), Display::Xlib(d), Window::Xlib(w)) => {
                    let display = d.display.ok_or("no Xlib display; fix: attach a window with a display connection")?;
                    let info = vk::XlibSurfaceCreateInfoKHR::default().dpy(display.as_ptr().cast()).window(w.window);
                    khr::xlib_surface::Instance::new(&instance._entry, &instance.raw).create_xlib_surface(&info, None)
                }
                (Some(SurfacePlatform::Wayland), Display::Wayland(d), Window::Wayland(w)) => {
                    let info = vk::WaylandSurfaceCreateInfoKHR::default().display(d.display.as_ptr().cast()).surface(w.surface.as_ptr().cast());
                    khr::wayland_surface::Instance::new(&instance._entry, &instance.raw).create_wayland_surface(&info, None)
                }
                _ => return Err("Vulkan window system differs from the device's; fix: open the device for this window's display".into()),
            }
        };
        let native = raw
            .map(|raw| self.owned_window(raw, window))
            .map_err(Error::from);
        self.attach_created(id, size, format, native, attachment)
    }
}
