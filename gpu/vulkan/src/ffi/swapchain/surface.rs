//! Surface capability queries, swapchain creation, and Linux desktop window attachment.
use super::super::*;
use super::*;
#[cfg(all(test, feature = "surface-tests"))]
use crate::surface_boundary::Event;
#[cfg(target_os = "linux")]
use exact_gpu_device::SurfaceId;
use exact_gpu_device::{Format, Size};

impl NativeSurface {
    #[cfg(any(target_os = "android", all(test, feature = "surface-tests")))]
    pub fn set_android_frame_rate(
        &self,
        hz: std::num::NonZeroU32,
    ) -> std::result::Result<(), String> {
        #[cfg(all(test, feature = "surface-tests"))]
        if self.record_android_rate(hz) {
            return Ok(());
        }
        #[cfg(target_os = "android")]
        return self
            ._window
            .downcast_ref::<super::super::pacing::AndroidWindow>()
            .ok_or("ANativeWindow is unavailable; fix: attach an AndroidWindow")?
            .set_rate(hz);
        #[cfg(not(target_os = "android"))]
        Ok(())
    }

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
        let (of_mode, core, formats, modes) = unsafe {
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
            let modes = cx.boundary(|b| b.listed_modes()).flatten().unwrap_or(modes);
            // The compatibility query below names FIFO, which the surface must report first.
            if !modes.contains(&vk::PresentModeKHR::FIFO) {
                return Err(
                    "Vulkan surface has no FIFO present mode; fix: use another surface"
                        .to_string()
                        .into(),
                );
            }
            self.call(cx, Point::Capabilities)?;
            let of_mode = if wsi.selects_modes() {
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
                Some(caps)
            } else {
                None
            };
            // A double whose window system selects modes answers the mode's query too, from
            // the driver's core one, and answers each query as it is made.
            #[cfg(all(test, feature = "surface-tests"))]
            let of_mode = match of_mode {
                None if cx.boundary(|b| b.mode_query) == Some(true) => {
                    Some(loader.get_physical_device_surface_capabilities(gpu, self.raw)?)
                }
                made => made,
            };
            #[cfg(all(test, feature = "surface-tests"))]
            let of_mode = of_mode.map(|c| cx.boundary(|b| b.capabilities(c)).unwrap_or(c));
            // The core query is made last, also after the mode's own.
            let core = loader.get_physical_device_surface_capabilities(gpu, self.raw)?;
            (of_mode, core, formats, modes)
        };
        // Only a test reads the reported modes again.
        #[cfg(not(all(test, feature = "surface-tests")))]
        drop(modes);
        #[cfg(all(test, feature = "surface-tests"))]
        let driver = core;
        #[cfg(all(test, feature = "surface-tests"))]
        let core = cx.boundary(|b| b.capabilities(core)).unwrap_or(core);
        let caps = newest(of_mode, core);
        let extent = vk::Extent2D {
            width: size.width,
            height: size.height,
        };
        let color_attachable = caps
            .supported_usage_flags
            .contains(vk::ImageUsageFlags::COLOR_ATTACHMENT);
        // The transform is judged before the extent, so a refused one is named at any size.
        let turned = (caps.current_transform, extent);
        let pre_transform = pre_transform(&caps, color_attachable)?;
        let rotation = PresentRotation::from_transform(pre_transform).unwrap_or_default();
        let chain_size = rotation.chain_extent(size);
        let chain_extent = vk::Extent2D {
            width: chain_size.width,
            height: chain_size.height,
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
                chain_extent.width,
                caps.min_image_extent.width,
                caps.max_image_extent.width,
            )
            || !size_ok(
                chain_extent.height,
                caps.min_image_extent.height,
                caps.max_image_extent.height,
            )
        {
            return Err(Error::Extent(size));
        }
        #[cfg(all(test, feature = "surface-tests"))]
        let formats: Vec<_> = match cx.boundary(|b| b.only_format()).flatten() {
            Some(only) => formats.into_iter().filter(|f| f.format == only).collect(),
            None => formats,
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
        let usage = usage
            | (caps.supported_usage_flags
                & (vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::COLOR_ATTACHMENT));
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
            .image_extent(chain_extent)
            .image_array_layers(1)
            .image_usage(usage)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(pre_transform)
            .composite_alpha(alpha)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(false);
        Ok(Configuration {
            info,
            turned: (pre_transform != caps.current_transform).then_some(turned),
            #[cfg(all(test, feature = "surface-tests"))]
            limits: (caps.min_image_count, caps.max_image_count),
            #[cfg(all(test, feature = "surface-tests"))]
            modes,
            #[cfg(all(test, feature = "surface-tests"))]
            driver,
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
        // The driver stands in for the window the Android double describes: it is asked
        // for no fewer images than its own minimum, for the surplus a test arranges of the
        // layer, and for an alpha mode it supports.
        #[cfg(all(test, feature = "surface-tests"))]
        let asked = info.min_image_count;
        #[cfg(all(test, feature = "surface-tests"))]
        if cx.boundary(|b| b.android()) == Some(true) {
            let driver = &configuration.driver;
            let surplus = cx.boundary(|b| b.surplus_images).unwrap_or(0);
            info = info.min_image_count((asked + surplus).max(driver.min_image_count));
            if !driver
                .supported_composite_alpha
                .contains(info.composite_alpha)
            {
                info = info.composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE);
            }
        }
        // Nor does the driver take a pre-transform that only the double's window supports.
        #[cfg(all(test, feature = "surface-tests"))]
        if !configuration
            .driver
            .supported_transforms
            .contains(info.pre_transform)
        {
            info = info.pre_transform(configuration.driver.current_transform);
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
            #[cfg(all(test, feature = "surface-tests"))]
            pre_transform: configuration.info.pre_transform,
            turned: configuration.turned,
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
            let made = crate::surface_boundary::Made {
                asked,
                returned: images.len(),
                alpha: configuration.info.composite_alpha,
                mode: configuration.info.present_mode,
                pre_transform: configuration.info.pre_transform,
            };
            cx.boundary(|b| b.made.push(made));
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

#[cfg(target_os = "linux")]
impl<M: crate::Mode> crate::GraphicsQueue<M> {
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
                    let display = d
                        .display
                        .ok_or("no Xlib display; fix: attach a window with a display connection")?;
                    let info = vk::XlibSurfaceCreateInfoKHR::default()
                        .dpy(display.as_ptr().cast())
                        .window(w.window);
                    khr::xlib_surface::Instance::new(&instance._entry, &instance.raw)
                        .create_xlib_surface(&info, None)
                }
                (Some(SurfacePlatform::Wayland), Display::Wayland(d), Window::Wayland(w)) => {
                    let info = vk::WaylandSurfaceCreateInfoKHR::default()
                        .display(d.display.as_ptr().cast())
                        .surface(w.surface.as_ptr().cast());
                    khr::wayland_surface::Instance::new(&instance._entry, &instance.raw)
                        .create_wayland_surface(&info, None)
                }
                _ => {
                    return Err(
                        "Vulkan window system differs from the device's; fix: open the device for this window's display"
                            .into(),
                    );
                }
            }
        };
        let native = raw
            .map(|raw| self.owned_window(raw, window))
            .map_err(Error::from);
        self.attach_created(id, size, format, native, attachment)
    }
}
