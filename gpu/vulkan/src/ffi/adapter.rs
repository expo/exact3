use super::*;
use crate::profile::{Features, Path, Profile};
use exact_gpu_device::{Capabilities, Capability};

impl VulkanAdapter {
    /// The capabilities this selected physical device supports.
    pub fn supported_capabilities(&self) -> Capabilities {
        self.adapter.profile.supported_capabilities()
    }
}

pub(super) struct Adapter {
    pub physical: vk::PhysicalDevice,
    pub family: u32,
    pub present_fences: bool,
    #[cfg(all(test, feature = "surface-tests"))]
    pub fixed_fifo: bool,
    pub properties: vk::PhysicalDeviceProperties,
    pub driver_id: Option<vk::DriverId>,
    pub profile: Profile,
    pub max_buffer_size: u64,
    #[cfg(all(test, feature = "corpus"))]
    pub driver: vk::PhysicalDeviceDriverProperties<'static>,
    /// The core features and `robustImageAccess2` as reported, which a probe that matches the
    /// reference's device enables from.
    #[cfg(test)]
    reported: (vk::PhysicalDeviceFeatures, vk::Bool32),
}

impl Instance {
    pub(super) fn physical_devices(&self) -> std::result::Result<Vec<vk::PhysicalDevice>, String> {
        // SAFETY: The instance is live during adapter enumeration.
        unsafe { self.raw.enumerate_physical_devices() }
            .map_err(|e| format!("enumerate Vulkan adapters: {e:?}"))
    }
}

impl Adapter {
    /// Ranks only the adapters that grant every requested capability, so a preferred adapter
    /// lacking one does not hide another that has it.
    pub fn select<M: crate::Mode>(
        instance: &Instance,
        timeline: bool,
        requested: Capabilities,
    ) -> std::result::Result<Self, String> {
        let candidates = instance.physical_devices()?.into_iter().map(|physical| {
            // SAFETY: The adapter belongs to this live instance.
            let kind = unsafe { instance.raw.get_physical_device_properties(physical) }.device_type;
            let probed = Self::probe::<M>(instance, physical, timeline);
            (
                kind,
                probed.and_then(|a| a.profile.grant(requested).map(|()| a)),
            )
        });
        choose(candidates.collect())
    }

    pub(super) fn probe<M: crate::Mode>(
        instance: &Instance,
        physical: vk::PhysicalDevice,
        timeline: bool,
    ) -> std::result::Result<Self, String> {
        let driver = &instance.raw;
        // SAFETY: The adapter belongs to this instance. All queried structures are owned locally.
        unsafe {
            let properties = driver.get_physical_device_properties(physical);
            let api = properties.api_version.min(instance.api);
            if api < vk::API_VERSION_1_1 {
                return Err("adapter API below Vulkan 1.1".into());
            }
            let queue_families = driver.get_physical_device_queue_family_properties(physical);
            let (family, timestamp_valid_bits) = queue_families
                .iter()
                .enumerate()
                .find(|(_, q)| {
                    q.queue_count > 0
                        && q.queue_flags
                            .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
                })
                .map(|(i, q)| (i as u32, q.timestamp_valid_bits))
                .ok_or("no graphics+compute queue")?;
            let extensions = driver
                .enumerate_device_extension_properties(physical)
                .map_err(|e| format!("enumerate Vulkan device extensions: {e:?}"))?;
            let has = |name: &CStr| {
                #[cfg(test)]
                if !crate::profile_tests::extension(name) {
                    return false;
                }
                extensions
                    .iter()
                    .any(|e| CStr::from_ptr(e.extension_name.as_ptr()) == name)
            };
            if instance.platform.is_some() && !has(khr::swapchain::NAME) {
                return Err(
                    "Vulkan swapchain unavailable; fix: open an adapter with presentation support"
                        .into(),
                );
            }
            let mut maintenance1 = vk::PhysicalDeviceSwapchainMaintenance1FeaturesEXT::default();
            let mut features = Features::default();
            let mut query = vk::PhysicalDeviceFeatures2::default();
            if api >= vk::API_VERSION_1_3 || has(khr::dynamic_rendering::NAME) {
                query = query.push_next(&mut features.rendering);
            }
            if api >= vk::API_VERSION_1_3 || has(khr::synchronization2::NAME) {
                query = query.push_next(&mut features.sync);
            }
            if api >= vk::API_VERSION_1_2 || has(khr::timeline_semaphore::NAME) {
                query = query.push_next(&mut features.timeline);
            }
            if has(ext::extended_dynamic_state::NAME) {
                query = query.push_next(&mut features.vertices);
            }
            if has(khr::maintenance5::NAME) {
                query = query.push_next(&mut features.maintenance);
            }
            if has(ext::robustness2::NAME) {
                query = query.push_next(&mut features.robustness);
            }
            if api >= vk::API_VERSION_1_2 || has(khr::shader_float16_int8::NAME) {
                query = query.push_next(&mut features.float16_int8);
            }
            if api >= vk::API_VERSION_1_2 || has(khr::_16bit_storage::NAME) {
                query = query.push_next(&mut features.storage16);
            }
            if instance.maintenance && has(ext::swapchain_maintenance1::NAME) {
                query = query.push_next(&mut maintenance1);
            }
            driver.get_physical_device_features2(physical, &mut query);
            features.core = query.features;
            features.timestamp_valid_bits = timestamp_valid_bits;
            features.has_lazily_allocated_heap =
                transient::has_lazily_allocated_memory(driver, physical);
            #[cfg(test)]
            let properties = crate::model::adapter(properties, &mut features.core);
            let mut profile =
                Profile::select::<M>(api, &features, has, &properties.limits, instance.platform)?;
            #[cfg(test)]
            crate::profile_tests::restrict(&mut profile);
            if !timeline {
                profile.completion = Path::Legacy;
            }

            let mut maintenance3 = vk::PhysicalDeviceMaintenance3Properties::default();
            let mut maintenance4 = vk::PhysicalDeviceMaintenance4Properties::default();
            let mut about = vk::PhysicalDeviceDriverProperties::default();
            let mut chain = vk::PhysicalDeviceProperties2::default().push_next(&mut maintenance3);
            if api >= vk::API_VERSION_1_3 {
                chain = chain.push_next(&mut maintenance4);
            }
            // Driver identity is observational. Use the real adapter's properties even in a restricted test.
            if properties.api_version >= vk::API_VERSION_1_2
                || extensions.iter().any(|e| {
                    CStr::from_ptr(e.extension_name.as_ptr()) == khr::driver_properties::NAME
                })
            {
                chain = chain.push_next(&mut about);
            }
            driver.get_physical_device_properties2(physical, &mut chain);
            let max_buffer_size = if api >= vk::API_VERSION_1_3 {
                maintenance4.max_buffer_size
            } else {
                maintenance3.max_memory_allocation_size
            };
            // Some headless implementations advertise maintenance but return no compatible
            // mode, including FIFO itself. Select core WSI on that adapter before opening
            // its device. A display surface is supplied by the host after device creation.
            let mut present_fences = maintenance1.swapchain_maintenance1 != 0;
            #[cfg(all(test, feature = "surface-tests"))]
            let mut fixed_fifo = false;
            if present_fences && instance.platform == Some(SurfacePlatform::Headless) {
                let headless = ext::headless_surface::Instance::new(&instance._entry, driver);
                let surface = headless
                    .create_headless_surface(&vk::HeadlessSurfaceCreateInfoEXT::default(), None)
                    .map_err(|e| format!("probe headless maintenance: {e:?}"))?;
                let query = khr::get_surface_capabilities2::Instance::new(&instance._entry, driver);
                let mut mode =
                    vk::SurfacePresentModeEXT::default().present_mode(vk::PresentModeKHR::FIFO);
                let input = vk::PhysicalDeviceSurfaceInfo2KHR::default()
                    .surface(surface)
                    .push_next(&mut mode);
                let mut count = vk::SurfacePresentModeCompatibilityEXT::default();
                let mut caps = vk::SurfaceCapabilities2KHR::default().push_next(&mut count);
                let available =
                    query.get_physical_device_surface_capabilities2(physical, &input, &mut caps);
                khr::surface::Instance::new(&instance._entry, driver)
                    .destroy_surface(surface, None);
                available.map_err(|e| format!("query headless maintenance: {e:?}"))?;
                present_fences = count.present_mode_count != 0;
                #[cfg(all(test, feature = "surface-tests"))]
                if instance.fixed_fifo && !present_fences {
                    fixed_fifo = true;
                    present_fences = true;
                }
            }
            Ok(Self {
                physical,
                family,
                properties,
                driver_id: (about.driver_id.as_raw() != 0).then_some(about.driver_id),
                profile,
                max_buffer_size,
                present_fences,
                #[cfg(all(test, feature = "surface-tests"))]
                fixed_fifo,
                #[cfg(all(test, feature = "corpus"))]
                driver: vk::PhysicalDeviceDriverProperties {
                    p_next: std::ptr::null_mut(),
                    ..about
                },
                #[cfg(test)]
                reported: (features.core, features.robustness.robust_image_access2),
            })
        }
    }

    pub fn create<M: crate::Mode>(
        &self,
        instance: &Instance,
        requested: Capabilities,
        #[cfg(feature = "runtime-creation")] provider: Option<&dyn VulkanProvider>,
    ) -> std::result::Result<(ash::Device, vk::Queue), String> {
        let p = self.profile;
        debug_assert!(p.grant(requested).is_ok(), "granted before ranking");
        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(self.family)
            .queue_priorities(&priorities)];
        let mut rendering =
            vk::PhysicalDeviceDynamicRenderingFeatures::default().dynamic_rendering(true);
        let mut sync = vk::PhysicalDeviceSynchronization2Features::default().synchronization2(true);
        let mut timeline =
            vk::PhysicalDeviceTimelineSemaphoreFeatures::default().timeline_semaphore(true);
        let mut vertices = vk::PhysicalDeviceExtendedDynamicStateFeaturesEXT::default()
            .extended_dynamic_state(true);
        let mut maintenance =
            vk::PhysicalDeviceMaintenance5FeaturesKHR::default().maintenance5(true);
        let mut robustness =
            vk::PhysicalDeviceRobustness2FeaturesEXT::default().robust_buffer_access2(true);
        let mut float16_int8 =
            vk::PhysicalDeviceShaderFloat16Int8Features::default().shader_float16(true);
        let mut storage16 = vk::PhysicalDevice16BitStorageFeatures::default()
            .storage_buffer16_bit_access(true)
            .uniform_and_storage_buffer16_bit_access(true);
        let mut extensions = p.extensions::<M>();
        let enable_f16 = requested.has(Capability::ShaderF16);
        if enable_f16 && p.api_version < vk::API_VERSION_1_2 {
            extensions.push(khr::shader_float16_int8::NAME.as_ptr());
            extensions.push(khr::_16bit_storage::NAME.as_ptr());
        }
        let mut maintenance1 = vk::PhysicalDeviceSwapchainMaintenance1FeaturesEXT::default()
            .swapchain_maintenance1(true);
        if instance.platform.is_some() {
            extensions.push(khr::swapchain::NAME.as_ptr());
            if self.present_fences {
                extensions.push(ext::swapchain_maintenance1::NAME.as_ptr());
            }
        }
        let features = vk::PhysicalDeviceFeatures::default()
            .robust_buffer_access(true)
            .independent_blend(p.independent_blend)
            .draw_indirect_first_instance(p.indirect_first_instance)
            .sampler_anisotropy(p.sampler_anisotropy)
            .full_draw_index_uint32(p.full_draw_index)
            .texture_compression_astc_ldr(
                p.texture_compression_astc && requested.has(Capability::TextureCompressionAstc),
            )
            .texture_compression_bc(
                p.texture_compression_bc && requested.has(Capability::TextureCompressionBc),
            )
            .texture_compression_etc2(
                p.texture_compression_etc2 && requested.has(Capability::TextureCompressionEtc2),
            );
        #[cfg(test)]
        let matched = crate::model::matched();
        #[cfg(test)]
        let features = matched.features(features, &self.reported.0);
        #[cfg(test)]
        let mut images =
            vk::PhysicalDeviceImageRobustnessFeatures::default().robust_image_access(true);
        #[cfg(test)]
        if matched.features {
            robustness = robustness.robust_image_access2(self.reported.1 != vk::FALSE);
        }
        #[cfg(test)]
        crate::model::device(&features);
        let mut info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queues)
            .enabled_extension_names(&extensions)
            .enabled_features(&features);
        // Vulkan 1.3 requires every device to support `robustImageAccess`.
        #[cfg(test)]
        if matched.features && p.api_version >= vk::API_VERSION_1_3 {
            info = info.push_next(&mut images);
        }
        #[cfg(test)]
        matched.log(|| {
            let names = p.extension_names::<M>();
            format!(
                "device: extensions {names:?}; {features:?}; chained: image robustness {}, dynamic rendering {}, synchronization2 {}, timeline semaphore {}, extended dynamic state {}, maintenance5 {}, {robustness:?}",
                matched.features && p.api_version >= vk::API_VERSION_1_3,
                p.rendering != Path::Legacy,
                p.barriers != Path::Legacy,
                p.completion != Path::Legacy,
                p.vertex_binding == Path::Extension,
                p.maintenance5,
            )
        });
        if self.present_fences {
            info = info.push_next(&mut maintenance1);
        }
        if p.rendering != Path::Legacy {
            info = info.push_next(&mut rendering);
        }
        if p.barriers != Path::Legacy {
            info = info.push_next(&mut sync);
        }
        if p.completion != Path::Legacy {
            info = info.push_next(&mut timeline);
        }
        if p.vertex_binding == Path::Extension {
            info = info.push_next(&mut vertices);
        }
        if p.maintenance5 {
            info = info.push_next(&mut maintenance);
        }
        if p.robustness2 {
            info = info.push_next(&mut robustness);
        }
        if enable_f16 {
            info = info.push_next(&mut float16_int8).push_next(&mut storage16);
        }
        // SAFETY: All requested features, extensions and the queue were reported by this adapter.
        let made = unsafe {
            let create = || {
                instance
                    .raw
                    .create_device(self.physical, &info, None)
                    .map_err(|e| format!("create Vulkan device: {e:?}"))
            };
            #[cfg(feature = "runtime-creation")]
            let create = || {
                if let Some(provider) = provider {
                    let handle = provider.create_device(&instance._entry, self.physical, &info)?;
                    if handle == vk::Device::null() {
                        return Err("runtime returned a null Vulkan device".into());
                    }
                    Ok(ash::Device::load(instance.raw.fp_v1_0(), handle))
                } else {
                    create()
                }
            };
            let raw = create()?;
            let queue = raw.get_device_queue(self.family, 0);
            (raw, queue)
        };
        if p.feedback == Path::Extension
            && let Ok(mut log) = instance.diagnostics.lock()
        {
            log.retain(|message| !feedback_advisory(message));
        }
        Ok(made)
    }
}

/// The validation layer's advice against enabling `VK_EXT_pipeline_creation_feedback`, which
/// the registry marks as meant for developer tools. The profile enables it below Vulkan 1.3
/// to read how each pipeline was made (LLP 1187 §3), so that one advisory is dropped where it
/// does. The same advice about any other extension stays.
pub(crate) fn feedback_advisory(message: &str) -> bool {
    message.contains("BestPractices-vkCreateDevice-specialuse-extension-devtools")
        && message.contains("VK_EXT_pipeline_creation_feedback")
}

/// The most preferred adapter among those that probed and granted the request, or every
/// adapter's refusal.
type Choice<T> = std::result::Result<T, String>;

pub(crate) fn choose<T>(candidates: Vec<(vk::PhysicalDeviceType, Choice<T>)>) -> Choice<T> {
    let rank = |kind| match kind {
        vk::PhysicalDeviceType::DISCRETE_GPU => 0,
        vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
        vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
        vk::PhysicalDeviceType::CPU => 3,
        _ => 4,
    };
    let mut refusals = Vec::new();
    let mut best = None;
    for (kind, candidate) in candidates {
        match candidate {
            Ok(a) if best.as_ref().is_none_or(|(k, _)| rank(kind) < rank(*k)) => {
                best = Some((kind, a))
            }
            Ok(_) => {}
            Err(reason) => refusals.push(reason),
        }
    }
    best.map(|(_, a)| a).ok_or_else(|| {
        format!(
            "no Vulkan 1.1 graphics adapter; fix: provide a compatible driver. {}",
            refusals.join(", "),
        )
    })
}

#[derive(Default)]
pub(super) struct Extensions {
    pub rendering: Option<khr::dynamic_rendering::Device>,
    pub render_pass2: Option<khr::create_renderpass2::Device>,
    pub sync: Option<khr::synchronization2::Device>,
    pub copies: Option<khr::copy_commands2::Device>,
    pub timeline: Option<khr::timeline_semaphore::Device>,
    pub vertices: Option<ext::extended_dynamic_state::Device>,
    pub indices: Option<khr::maintenance5::Device>,
}

impl Extensions {
    pub fn load(p: Profile, instance: &ash::Instance, device: &ash::Device) -> Self {
        Self {
            rendering: (p.rendering == Path::Extension)
                .then(|| khr::dynamic_rendering::Device::new(instance, device)),
            render_pass2: (p.render_pass2 == Path::Extension)
                .then(|| khr::create_renderpass2::Device::new(instance, device)),
            sync: (p.barriers == Path::Extension)
                .then(|| khr::synchronization2::Device::new(instance, device)),
            copies: (p.copies == Path::Extension)
                .then(|| khr::copy_commands2::Device::new(instance, device)),
            timeline: (p.completion == Path::Extension)
                .then(|| khr::timeline_semaphore::Device::new(instance, device)),
            vertices: (p.vertex_binding == Path::Extension)
                .then(|| ext::extended_dynamic_state::Device::new(instance, device)),
            indices: p
                .maintenance5
                .then(|| khr::maintenance5::Device::new(instance, device)),
        }
    }
}
