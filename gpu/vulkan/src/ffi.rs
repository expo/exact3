//! Vulkan calls. All handles belong to one graphics queue and its owning thread.
#![allow(unsafe_code)]

pub(crate) mod adapter;
mod copies;
#[cfg(test)]
mod layer_fault;
mod legacy_barriers;
#[cfg(test)]
pub(crate) mod model;
mod render_pass;
mod swapchain;
#[cfg(all(test, feature = "surface-tests"))]
pub(crate) use swapchain::Window;
#[cfg(all(test, feature = "xlib-test", target_os = "linux"))]
pub(crate) mod xlib;
use crate::SurfacePlatform;
pub(super) use swapchain::{Chain, Configuration, NativeSurface};

use crate::profile::{Path, Profile};
use adapter::{Adapter, Extensions};
use ash::{Entry, ext, khr, vk};
use exact_gpu_device::Capabilities;
use gpu_allocator::{
    AllocationSizes, MemoryLocation,
    vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator, AllocatorCreateDesc},
};
use std::{
    cell::RefCell,
    ffi::CStr,
    rc::Rc,
    sync::{Arc, Mutex},
};

pub(super) type Result<T> = std::result::Result<T, vk::Result>;
pub(super) type Diagnostics = Mutex<Vec<String>>;

struct Instance {
    api: u32,
    raw: ash::Instance,
    messenger: vk::DebugUtilsMessengerEXT,
    debug: Option<ext::debug_utils::Instance>,
    diagnostics: Arc<Diagnostics>,
    platform: Option<SurfacePlatform>,
    maintenance: bool,
    #[cfg(all(test, feature = "surface-tests"))]
    fixed_fifo: bool,
    _entry: Entry,
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: All devices have been dropped. The callback data outlives the messenger.
        unsafe {
            if let Some(debug) = &self.debug {
                debug.destroy_debug_utils_messenger(self.messenger, None);
            }
            self.raw.destroy_instance(None);
        }
    }
}

unsafe extern "system" fn diagnostic(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _: vk::DebugUtilsMessageTypeFlagsEXT,
    info: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    data: *mut std::ffi::c_void,
) -> vk::Bool32 {
    // SAFETY: Vulkan supplies a live message and Instance retains the callback log.
    let (log, message) = unsafe {
        (
            &*data.cast::<Diagnostics>(),
            CStr::from_ptr((*info).p_message),
        )
    };
    let message = message.to_string_lossy();
    // Tests judge the executor: this performance warning is about content that loads or
    // stores a multisampled attachment, and only the first-generation constructor reports it.
    #[cfg(all(test, not(feature = "surface-tests")))]
    if message.contains("BestPractices-vkCreateRenderPass-image-requires-memory") {
        return vk::FALSE;
    }
    if let Ok(mut log) = log.lock() {
        log.push(format!("{severity:?}: {message}"));
    }
    vk::FALSE
}

impl Instance {
    fn open(
        validation: bool,
        platform: Option<SurfacePlatform>,
    ) -> std::result::Result<Self, String> {
        // SAFETY: Load the platform Vulkan loader. Instance retains it for its whole lifetime.
        let entry = unsafe { Entry::load() }.map_err(|e| format!("Vulkan loader: {e}"))?;
        // SAFETY: This is a loader-level query before any instance is created.
        let api = unsafe { entry.try_enumerate_instance_version() }
            .map_err(|e| format!("query Vulkan loader version: {e:?}"))?
            .unwrap_or(vk::API_VERSION_1_0);
        if api < vk::API_VERSION_1_1 {
            return Err("Vulkan 1.1 loader required; fix: update the Vulkan loader".into());
        }
        let api = api.min(vk::make_api_version(0, 1, 3, 4095));
        #[cfg(test)]
        let api = crate::profile_tests::api(api);
        let diagnostics = Arc::new(Diagnostics::default());
        let layers = [c"VK_LAYER_KHRONOS_validation".as_ptr()];
        let mut extensions = Vec::new();
        let mut maintenance = false;
        if let Some(platform) = platform {
            extensions.extend([khr::surface::NAME.as_ptr(), platform.extension().as_ptr()]);
            // SAFETY: This loader query owns the returned extension names until the check ends.
            let available = unsafe { entry.enumerate_instance_extension_properties(None) }
                .map_err(|e| format!("enumerate Vulkan surface extensions: {e:?}"))?;
            let has = |name: &CStr| {
                available
                    .iter()
                    .any(|e| e.extension_name_as_c_str() == Ok(name))
            };
            maintenance =
                has(ext::surface_maintenance1::NAME) && has(khr::get_surface_capabilities2::NAME);
            if maintenance {
                extensions.extend([
                    ext::surface_maintenance1::NAME.as_ptr(),
                    khr::get_surface_capabilities2::NAME.as_ptr(),
                ]);
            }
        }
        if validation {
            extensions.push(ext::debug_utils::NAME.as_ptr());
        }
        // Core checks are on by default; synchronization and best-practice checks are added.
        let on = vk::TRUE;
        let setting = |name| {
            let mut setting = vk::LayerSettingEXT::default()
                .layer_name(c"VK_LAYER_KHRONOS_validation")
                .setting_name(name)
                .ty(vk::LayerSettingTypeEXT::BOOL32);
            setting.value_count = 1;
            setting.p_values = (&raw const on).cast();
            setting
        };
        let enabled = [
            setting(c"validate_sync"),
            setting(c"validate_best_practices"),
        ];
        let mut settings = vk::LayerSettingsCreateInfoEXT::default().settings(&enabled);
        let messenger = vk::DebugUtilsMessengerCreateInfoEXT::default()
            .message_severity(
                vk::DebugUtilsMessageSeverityFlagsEXT::WARNING
                    | vk::DebugUtilsMessageSeverityFlagsEXT::ERROR,
            )
            .message_type(
                vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                    | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                    | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
            )
            .pfn_user_callback(Some(diagnostic))
            .user_data(Arc::as_ptr(&diagnostics).cast_mut().cast());
        let mut creation_messenger = messenger;
        let app = vk::ApplicationInfo::default().api_version(api);
        let mut info = vk::InstanceCreateInfo::default()
            .application_info(&app)
            .enabled_extension_names(&extensions);
        if validation {
            info = info
                .enabled_layer_names(&layers)
                .push_next(&mut settings)
                .push_next(&mut creation_messenger);
        }
        // SAFETY: Info, names and callback data stay live through creation and instance destruction.
        let raw = unsafe { entry.create_instance(&info, None) }
            .map_err(|e| format!("create Vulkan instance: {e:?}; fix: provide a Vulkan 1.1 loader and any requested layer"))?;
        // Enabling the messenger that collects these diagnostics is itself reported once.
        diagnostics.lock().unwrap().retain(|m| {
            !m.contains("BestPractices-vkCreateInstance-specialuse-extension-debugging")
        });
        let mut instance = Self {
            api,
            raw,
            messenger: vk::DebugUtilsMessengerEXT::null(),
            debug: None,
            diagnostics,
            platform,
            maintenance,
            #[cfg(all(test, feature = "surface-tests"))]
            fixed_fifo: false,
            _entry: entry,
        };
        if validation {
            let debug = ext::debug_utils::Instance::new(&instance._entry, &instance.raw);
            // SAFETY: The enabled extension, name pointers and retained callback log belong to the instance.
            instance.messenger = unsafe { debug.create_debug_utils_messenger(&messenger, None) }
                .map_err(|e| format!("create Vulkan diagnostics: {e:?}"))?;
            instance.debug = Some(debug);
        }
        Ok(instance)
    }
}

struct MemoryPools {
    device: Allocator,
    staging: Allocator,
}

impl MemoryPools {
    fn pool(&mut self, staging: bool) -> &mut Allocator {
        if staging {
            &mut self.staging
        } else {
            &mut self.device
        }
    }
}

pub(super) struct Context {
    raw: ash::Device,
    instance: Rc<Instance>,
    idle_wait: RefCell<Option<std::sync::mpsc::Receiver<Result<()>>>>,
    pub native_loss: std::cell::Cell<bool>,
    physical: vk::PhysicalDevice,
    wsi: Option<swapchain::Wsi>,
    queue: vk::Queue,
    pool: vk::CommandPool,
    cache: vk::PipelineCache,
    semaphore: vk::Semaphore,
    fences: [vk::Fence; 3],
    memory: RefCell<Option<MemoryPools>>,
    extensions: Extensions,
    pub profile: Profile,
    pub properties: vk::PhysicalDeviceProperties,
    pub max_buffer_size: u64,
    #[cfg(all(test, feature = "corpus"))]
    pub driver: vk::PhysicalDeviceDriverProperties<'static>,
    #[cfg(any(test, feature = "surface-tests"))]
    pub trace: Rc<RefCell<crate::trace::Trace>>,
}

impl Drop for Context {
    fn drop(&mut self) {
        if self.idle_wait.get_mut().is_some() {
            // The worker can still be using this device. Raw handles have no Rust
            // destructor. Keep their allocator, instance, callback and loader as well.
            std::mem::forget(self.memory.get_mut().take());
            std::mem::forget(self.instance.clone());
            return;
        }
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(b) = &mut self.trace.borrow_mut().boundary {
            b.destroyed_device = true;
        }
        // SAFETY: The executor drained its one queue, and every resource holding Context is gone.
        unsafe {
            self.raw.destroy_semaphore(self.semaphore, None);
            for fence in self.fences {
                self.raw.destroy_fence(fence, None);
            }
            self.raw.destroy_pipeline_cache(self.cache, None);
            self.raw.destroy_command_pool(self.pool, None);
            self.memory.get_mut().take();
            self.raw.destroy_device(None);
        }
    }
}

/// A selected physical device and the instance that owns it. Logical device
/// creation can wait until the host has checked this adapter's properties.
pub struct VulkanAdapter {
    instance: Rc<Instance>,
    adapter: Adapter,
    requested: Capabilities,
    validation: bool,
    timeline: bool,
}

impl VulkanAdapter {
    pub fn select(
        requested: Capabilities,
        platform: Option<SurfacePlatform>,
    ) -> std::result::Result<Self, String> {
        Self::configured(false, true, requested, platform)
    }

    pub(super) fn configured(
        validation: bool,
        timeline: bool,
        requested: Capabilities,
        platform: Option<SurfacePlatform>,
    ) -> std::result::Result<Self, String> {
        let instance = Rc::new(Instance::open(validation, platform)?);
        let adapter = Adapter::select(&instance, timeline, requested)?;
        Ok(Self {
            instance,
            adapter,
            requested,
            validation,
            timeline,
        })
    }

    pub fn properties(&self) -> &vk::PhysicalDeviceProperties {
        &self.adapter.properties
    }

    /// Absent on Vulkan 1.1 adapters without driver properties.
    pub fn driver_id(&self) -> Option<vk::DriverId> {
        self.adapter.driver_id
    }

    pub fn open(self) -> std::result::Result<crate::VulkanDevice, String> {
        let cx = Context::on_adapter(self.instance, self.adapter, self.requested)?;
        Ok(crate::VulkanDevice::from_context(
            cx,
            self.requested,
            self.validation,
            self.timeline,
        ))
    }
}

impl Context {
    #[cfg(all(test, feature = "surface-tests"))]
    pub fn walk_context(
        fenced: bool,
        requested: Capabilities,
    ) -> std::result::Result<Rc<Self>, String> {
        let mut instance = Instance::open(true, Some(SurfacePlatform::Headless))?;
        // A fixed FIFO swapchain can pass maintenance fences without requesting a list
        // of switchable modes, even on a headless surface with an empty compatibility list.
        instance.fixed_fifo = fenced;
        Self::on_instance(Rc::new(instance), false, requested)
    }

    pub fn reopen(
        &self,
        timeline: bool,
        requested: Capabilities,
    ) -> std::result::Result<Rc<Self>, String> {
        #[cfg(all(test, feature = "surface-tests"))]
        self.inject(Point::Reopen)
            .map_err(|e| format!("open Vulkan device: {e:?}"))?;
        Self::on_instance(self.instance.clone(), timeline, requested)
    }

    fn on_instance(
        instance: Rc<Instance>,
        timeline: bool,
        requested: Capabilities,
    ) -> std::result::Result<Rc<Self>, String> {
        let a = Adapter::select(&instance, timeline, requested)?;
        Self::on_adapter(instance, a, requested)
    }

    fn on_adapter(
        instance: Rc<Instance>,
        a: Adapter,
        requested: Capabilities,
    ) -> std::result::Result<Rc<Self>, String> {
        let platform = instance.platform;
        let (raw, queue) = a.create(&instance, requested)?;
        let extensions = Extensions::load(a.profile, &instance.raw, &raw);
        let wsi = platform.map(|_| swapchain::Wsi::new(&instance, &raw, &a));
        let mut device = Self {
            wsi,
            raw,
            instance,
            queue,
            extensions,
            idle_wait: Default::default(),
            native_loss: Default::default(),
            physical: a.physical,
            profile: a.profile,
            properties: a.properties,
            max_buffer_size: a.max_buffer_size,
            #[cfg(all(test, feature = "corpus"))]
            driver: a.driver,
            #[cfg(any(test, feature = "surface-tests"))]
            trace: Default::default(),
            pool: vk::CommandPool::null(),
            cache: vk::PipelineCache::null(),
            semaphore: vk::Semaphore::null(),
            fences: [vk::Fence::null(); 3],
            memory: RefCell::new(None),
        };
        device
            .prepare(a.family)
            .map_err(|e| format!("initialize Vulkan queue: {e:?}"))?;
        let allocator = || {
            Allocator::new(&AllocatorCreateDesc {
                instance: device.instance.raw.clone(),
                device: device.raw.clone(),
                physical_device: a.physical,
                debug_settings: Default::default(),
                buffer_device_address: false,
                allocation_sizes: AllocationSizes::new(16 << 20, 4 << 20),
            })
            .map_err(|e| format!("initialize Vulkan memory: {e}"))
        };
        // Staging and local resources use disjoint memory blocks, including on unified devices.
        *device.memory.get_mut() = Some(MemoryPools {
            device: allocator()?,
            staging: allocator()?,
        });
        Ok(Rc::new(device))
    }

    fn prepare(&mut self, family: u32) -> Result<()> {
        // SAFETY: This queue family owns all command buffers and the initial queue has no work.
        unsafe {
            self.pool = self.raw.create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(family),
                None,
            )?;
            self.cache = self
                .raw
                .create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None)?;
            if self.profile.completion != Path::Legacy {
                let mut ty = vk::SemaphoreTypeCreateInfo::default()
                    .semaphore_type(vk::SemaphoreType::TIMELINE);
                self.semaphore = self.raw.create_semaphore(
                    &vk::SemaphoreCreateInfo::default().push_next(&mut ty),
                    None,
                )?;
            } else {
                for fence in &mut self.fences {
                    *fence = self
                        .raw
                        .create_fence(&vk::FenceCreateInfo::default(), None)?;
                }
            }
        }
        Ok(())
    }

    #[cfg(all(test, any(feature = "corpus", feature = "surface-tests")))]
    pub fn diagnostic_log(&self) -> Arc<Diagnostics> {
        self.instance.diagnostics.clone()
    }

    pub fn take_diagnostics(&self) -> Vec<String> {
        std::mem::take(&mut *self.instance.diagnostics.lock().unwrap())
    }

    pub fn format_features(&self, format: vk::Format) -> vk::FormatProperties {
        // SAFETY: The physical device belongs to this instance.
        let properties = unsafe {
            self.instance
                .raw
                .get_physical_device_format_properties(self.physical, format)
        };
        #[cfg(test)]
        let properties = crate::model::format(format, properties);
        properties
    }

    pub fn image_limits(
        &self,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> Result<vk::ImageFormatProperties> {
        // SAFETY: The physical device and format belong to this instance and match create_image.
        let limits = unsafe {
            self.instance
                .raw
                .get_physical_device_image_format_properties(
                    self.physical,
                    format,
                    vk::ImageType::TYPE_2D,
                    vk::ImageTiling::OPTIMAL,
                    usage,
                    vk::ImageCreateFlags::empty(),
                )
        }?;
        #[cfg(test)]
        let limits = crate::model::image_limits(format, usage, limits);
        Ok(limits)
    }

    pub fn begin(self: &Rc<Self>) -> Result<Encoder> {
        self.inject(Point::AllocateCommand)?;
        let info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        // SAFETY: The executor owns this command pool exclusively. The returned command buffer is new.
        unsafe {
            let cmd = self.raw.allocate_command_buffers(&info)?[0];
            self.count(true);
            let encoder = Encoder {
                cmd,
                cx: self.clone(),
            };
            self.inject(Point::Begin)?;
            self.raw.begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            Ok(encoder)
        }
    }

    pub fn end(&self, encoder: &Encoder) -> Result<()> {
        #[cfg(test)]
        self.inject(Point::End)?;
        // SAFETY: The encoder is recording outside rendering on this device.
        unsafe { self.raw.end_command_buffer(encoder.cmd) }
    }

    /// Submits the ended encoder. `ERROR_DEVICE_LOST` leaves its work possibly queued; any
    /// other error leaves it unsubmitted.
    pub fn submit(
        &self,
        encoder: &Encoder,
        serial: u64,
        batch: &crate::present::Presentation,
    ) -> std::result::Result<(), SubmitError> {
        let command = [encoder.cmd];
        let slot = self.fences[fence_slot(serial)];
        let waits: Vec<_> = batch.pictures.values().map(|p| p.wait).collect();
        let stages = vec![vk::PipelineStageFlags::TRANSFER; waits.len()];
        let mut signals: Vec<_> = batch.pictures.values().map(|p| p.signal).collect();
        // SAFETY: The encoder belongs to this queue. Every wait has an acquisition and every
        // binary signal belongs to its acquired image. Only a retired fence slot is reset.
        unsafe {
            let info = vk::SubmitInfo::default()
                .command_buffers(&command)
                .wait_semaphores(&waits)
                .wait_dst_stage_mask(&stages);
            if self.semaphore == vk::Semaphore::null() {
                self.inject(Point::ResetFence)
                    .map_err(SubmitError::Before)?;
                self.raw
                    .reset_fences(&[slot])
                    .map_err(SubmitError::Before)?;
                self.inject(Point::Submit).map_err(SubmitError::Queue)?;
                self.raw
                    .queue_submit(self.queue, &[info.signal_semaphores(&signals)], slot)
            } else {
                let wait_values = vec![0; waits.len()];
                let mut values = vec![0; signals.len()];
                let (values, native_signals) = if signals.is_empty() {
                    (
                        std::slice::from_ref(&serial),
                        std::slice::from_ref(&self.semaphore),
                    )
                } else {
                    values.push(serial);
                    signals.push(self.semaphore);
                    (values.as_slice(), signals.as_slice())
                };
                let mut timeline = vk::TimelineSemaphoreSubmitInfo::default()
                    .wait_semaphore_values(&wait_values)
                    .signal_semaphore_values(values);
                self.inject(Point::Submit).map_err(SubmitError::Queue)?;
                self.raw.queue_submit(
                    self.queue,
                    &[info
                        .signal_semaphores(native_signals)
                        .push_next(&mut timeline)],
                    vk::Fence::null(),
                )
            }
        }
        .map_err(SubmitError::Queue)?;
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(b) = self.trace.borrow_mut().boundary.as_mut() {
            signals.retain(|s| *s != self.semaphore);
            b.events.push(crate::surface_boundary::Event::Submit(
                serial, waits, signals,
            ));
        }
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(w) = &self.wsi {
            w.submitted.set(serial);
        }
        Ok(())
    }

    pub fn completed(&self, serial: u64) -> Result<bool> {
        self.inject(Point::Completed)?;
        #[cfg(any(test, feature = "surface-tests"))]
        if self.trace.borrow_mut().pending(serial, None) {
            return Ok(false);
        }
        // A successful wait establishes host visibility before the readback is copied.
        match self.wait_completion(serial, 0) {
            Ok(()) => Ok(true),
            Err(vk::Result::TIMEOUT) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn wait(&self, serial: u64) -> Result<()> {
        let timeout = crate::present::BOUND.as_nanos() as u64;
        self.inject(Point::Wait)?;
        #[cfg(test)]
        if self.trace.borrow_mut().pending(serial, Some(timeout)) {
            return Err(vk::Result::TIMEOUT);
        }
        self.wait_completion(serial, timeout)
    }

    fn wait_completion(&self, serial: u64, timeout: u64) -> Result<()> {
        // SAFETY: The serial is in flight on the queue, and completion is awaited on its own object.
        unsafe {
            if self.semaphore == vk::Semaphore::null() {
                self.raw
                    .wait_for_fences(&[self.fences[fence_slot(serial)]], true, timeout)
            } else {
                self.wait_timeline(serial, timeout)
            }
        }
    }

    fn wait_timeline(&self, serial: u64, timeout: u64) -> Result<()> {
        let info = vk::SemaphoreWaitInfo::default()
            .semaphores(std::slice::from_ref(&self.semaphore))
            .values(std::slice::from_ref(&serial));
        // SAFETY: The device's selected timeline signals this serial from its queue.
        unsafe {
            if let Some(ext) = &self.extensions.timeline {
                ext.wait_semaphores(&info, timeout)
            } else {
                self.raw.wait_semaphores(&info, timeout)
            }
        }
    }

    #[cfg(all(test, feature = "surface-tests"))]
    pub fn idle(&self) -> Result<()> {
        self.idle_until(std::time::Instant::now() + crate::present::BOUND)
    }

    pub fn idle_until(&self, until: std::time::Instant) -> Result<()> {
        let dealt = self.inject(Point::Idle);
        #[cfg(all(test, feature = "surface-tests"))]
        if dealt == Err(vk::Result::TIMEOUT)
            && self.boundary(|b| b.idle_return.is_some()) == Some(true)
        {
            // Start the real worker and withhold its return across this virtual deadline.
            return self.wait_queue(std::time::Instant::now());
        }
        dealt?;
        self.wait_queue(until)?;
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(w) = &self.wsi
            && let Some(b) = self.trace.borrow_mut().boundary.as_mut()
        {
            b.events
                .push(crate::surface_boundary::Event::QueueIdle(w.submitted.get()));
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn queue_idle(&self) -> Result<()> {
        self.wait_queue(std::time::Instant::now() + crate::present::BOUND)
    }

    // A later device loss permits destruction only once the outstanding host call returns.
    pub fn finish_idle_wait(&self, until: std::time::Instant) -> Result<()> {
        if self.idle_wait.borrow().is_some() {
            match self.wait_queue(until) {
                Err(e @ vk::Result::ERROR_DEVICE_LOST) => {
                    self.observe(e);
                    Ok(())
                }
                result => result,
            }
        } else {
            Ok(())
        }
    }

    // Vulkan has no timeout on queue_wait_idle. A missed host deadline leaves the same
    // wait in flight. Only closure can use the queue again, by collecting that result.
    fn wait_queue(&self, until: std::time::Instant) -> Result<()> {
        use std::sync::mpsc;
        let mut pending = self.idle_wait.borrow_mut();
        if pending.is_none() {
            let (send, receive) = mpsc::channel();
            let device = self.raw.clone();
            let loader = self.instance._entry.clone();
            let queue = self.queue;
            #[cfg(all(test, feature = "surface-tests"))]
            let late = self.boundary(|b| b.idle_return.take()).flatten();
            std::thread::Builder::new()
                .spawn(move || {
                    let _loader = loader;
                    // SAFETY: The session grants this wait exclusive queue access. A timed-out
                    // generation retains the device and its instance until the wait returns.
                    let result = unsafe { device.queue_wait_idle(queue) };
                    #[cfg(all(test, feature = "surface-tests"))]
                    if let Some((reached, release)) = late {
                        let _ = reached.send(());
                        let _ = release.recv();
                    }
                    let _ = send.send(result);
                })
                .map_err(|_| vk::Result::ERROR_OUT_OF_HOST_MEMORY)?;
            *pending = Some(receive);
        }
        match pending
            .as_ref()
            .unwrap()
            .recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
        {
            Ok(result) => {
                pending.take();
                result
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(vk::Result::TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(vk::Result::ERROR_UNKNOWN),
        }
    }

    fn allocate(
        self: &Rc<Self>,
        requirements: vk::MemoryRequirements,
        location: MemoryLocation,
        linear: bool,
        scheme: AllocationScheme,
    ) -> std::result::Result<Memory, Error> {
        self.inject(Point::Allocate)?;
        let staging = matches!(location, MemoryLocation::CpuToGpu);
        let allocation = self
            .memory
            .borrow_mut()
            .as_mut()
            .unwrap()
            .pool(staging)
            .allocate(&AllocationCreateDesc {
                name: "GPU resource",
                requirements,
                location,
                linear,
                allocation_scheme: scheme,
            })
            .map_err(|e| {
                format!("Vulkan memory allocation: {e}; fix: reduce resource size or count")
            })?;
        self.count(true);
        Ok(Memory {
            allocation: Some(allocation),
            cx: self.clone(),
            staging,
        })
    }

    pub fn buffer(
        self: &Rc<Self>,
        size: u64,
        usage: vk::BufferUsageFlags,
        host: bool,
    ) -> std::result::Result<Buffer, Error> {
        let info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        self.inject(Point::CreateBuffer)?;
        // SAFETY: Checked descriptor and supported usage. The handle is owned before any further work.
        let (handle, needs, dedicated) = unsafe {
            let handle = Owned::new(self.raw.create_buffer(&info, None)?, self);
            let mut dedicated = vk::MemoryDedicatedRequirements::default();
            let mut needs = vk::MemoryRequirements2::default().push_next(&mut dedicated);
            self.raw.get_buffer_memory_requirements2(
                &vk::BufferMemoryRequirementsInfo2::default().buffer(handle.raw),
                &mut needs,
            );
            (
                handle,
                needs.memory_requirements,
                dedicated.requires_dedicated_allocation != 0,
            )
        };
        let location = if host {
            MemoryLocation::CpuToGpu
        } else {
            MemoryLocation::GpuOnly
        };
        let scheme = if dedicated {
            AllocationScheme::DedicatedBuffer(handle.raw)
        } else {
            AllocationScheme::GpuAllocatorManaged
        };
        let memory = self.allocate(needs, location, true, scheme)?;
        let allocation = memory.allocation.as_ref().unwrap();
        if host
            && !allocation
                .memory_properties()
                .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
        {
            return Err(Error::Refused(
                "Vulkan staging needs coherent host-visible memory".into(),
            ));
        }
        self.inject(Point::BindBuffer)?;
        // SAFETY: The allocation uses this buffer's requirements and remains owned until its destruction.
        unsafe {
            self.raw
                .bind_buffer_memory(handle.raw, allocation.memory(), allocation.offset())
        }?;
        Ok(Buffer {
            handle,
            memory,
            size,
        })
    }

    pub fn image(
        self: &Rc<Self>,
        info: &vk::ImageCreateInfo<'_>,
    ) -> std::result::Result<Image, Error> {
        #[cfg(test)]
        crate::model::image(info);
        self.inject(Point::CreateImage)?;
        // SAFETY: The image descriptor was checked against the physical device.
        let (handle, needs, dedicated) = unsafe {
            let handle = Owned::new(self.raw.create_image(info, None)?, self);
            let mut dedicated = vk::MemoryDedicatedRequirements::default();
            let mut needs = vk::MemoryRequirements2::default().push_next(&mut dedicated);
            self.raw.get_image_memory_requirements2(
                &vk::ImageMemoryRequirementsInfo2::default().image(handle.raw),
                &mut needs,
            );
            (
                handle,
                needs.memory_requirements,
                dedicated.requires_dedicated_allocation != 0,
            )
        };
        let scheme = if dedicated {
            AllocationScheme::DedicatedImage(handle.raw)
        } else {
            AllocationScheme::GpuAllocatorManaged
        };
        let memory = self.allocate(needs, MemoryLocation::GpuOnly, false, scheme)?;
        let allocation = memory.allocation.as_ref().unwrap();
        self.inject(Point::BindImage)?;
        // SAFETY: This allocation was made for the image requirements and outlives the image handle.
        unsafe {
            self.raw
                .bind_image_memory(handle.raw, allocation.memory(), allocation.offset())
        }?;
        Ok(Image {
            handle,
            _memory: memory,
        })
    }
}

impl crate::VulkanDevice {
    /// Registers baked shaders, all of the call's records or none.
    ///
    /// # Safety
    ///
    /// Each record's words passed the pinned SPIR-V validator: they are this build's bake
    /// output or a manifest that bake wrote. Here a record is checked for corruption, for the
    /// shape of its module and its entry points, and for device limits, not for the rest of
    /// the validator's rules, which `vkCreateShaderModule` requires.
    pub unsafe fn register_shaders(
        &mut self,
        artifacts: Vec<exact_gpu_manifest::vulkan::BakedVulkanShader>,
    ) -> std::result::Result<(), String> {
        self.register(artifacts)
    }
}

/// The fence of a serial, from the full 64-bit serial on every target.
pub(super) fn fence_slot(serial: u64) -> usize {
    #[cfg(test)]
    if crate::model::truncated_fence_serials() {
        return serial as u32 as usize % 3;
    }
    (serial % 3) as usize
}

#[cfg(all(test, feature = "corpus"))]
pub(crate) use crate::native_result::failure;
pub(crate) use crate::native_result::{Error, Point, SubmitError};

impl Context {
    pub fn observe(&self, result: vk::Result) {
        if result == vk::Result::ERROR_DEVICE_LOST {
            self.native_loss.set(true);
            #[cfg(all(test, feature = "surface-tests"))]
            if let Some(b) = &mut self.trace.borrow_mut().boundary {
                b.events.push(crate::surface_boundary::Event::TerminalLoss);
            }
        }
    }

    fn inject(&self, _point: Point) -> Result<()> {
        #[cfg(any(test, feature = "surface-tests"))]
        {
            let scripted = self.trace.borrow_mut().fire(_point);
            if let Some(e) = scripted {
                #[cfg(test)]
                if e == vk::Result::ERROR_DEVICE_LOST {
                    // The physical driver under the boundary remains live.
                    #[cfg(all(test, feature = "surface-tests"))]
                    self.settle_simulated_loss()
                        .expect("physical queue and fences must settle before dealing device loss");
                    #[cfg(not(feature = "surface-tests"))]
                    self.queue_idle()
                        .expect("physical queue must settle before dealing device loss");
                }
                #[cfg(all(test, feature = "surface-tests"))]
                if !matches!(_point, Point::Acquire | Point::Present | Point::CreateChain) {
                    self.boundary(|b| b.returned(_point, e));
                }
                return Err(e);
            }
        }
        Ok(())
    }

    fn count(&self, _created: bool) {
        #[cfg(test)]
        self.trace.borrow_mut().count(_created);
    }
}

pub(super) trait Destroy: vk::Handle + Copy {
    fn destroy(self, d: &ash::Device);
}

macro_rules! owned {
    ($($ty:ident : $destroy:ident),+ $(,)?) => {$(
        impl Destroy for vk::$ty {
            fn destroy(self, d: &ash::Device) {
                // SAFETY: Owned keeps the allocating device alive and is dropped after pending use.
                unsafe { d.$destroy(self, None) };
            }
        }
    )+};
}
owned! {
    Semaphore: destroy_semaphore,
    Fence: destroy_fence,
    Buffer: destroy_buffer,
    Image: destroy_image,
    ImageView: destroy_image_view,
    Sampler: destroy_sampler,
    DescriptorSetLayout: destroy_descriptor_set_layout,
    DescriptorPool: destroy_descriptor_pool,
    PipelineLayout: destroy_pipeline_layout,
    ShaderModule: destroy_shader_module,
    Pipeline: destroy_pipeline,
    RenderPass: destroy_render_pass,
    Framebuffer: destroy_framebuffer,
}

pub(super) struct Owned<T: Destroy> {
    pub raw: T,
    cx: Rc<Context>,
}

impl<T: Destroy> Owned<T> {
    fn new(raw: T, cx: &Rc<Context>) -> Self {
        cx.count(true);
        Self {
            raw,
            cx: cx.clone(),
        }
    }
}

impl<T: Destroy> Drop for Owned<T> {
    fn drop(&mut self) {
        #[cfg(all(test, feature = "surface-tests"))]
        if matches!(T::TYPE, vk::ObjectType::SEMAPHORE | vk::ObjectType::FENCE) {
            self.cx.boundary(|b| {
                b.events.push(crate::surface_boundary::Event::DestroySync(
                    T::TYPE,
                    self.raw.as_raw(),
                ))
            });
        }
        self.raw.destroy(&self.cx.raw);
        self.cx.count(false);
    }
}

struct Memory {
    allocation: Option<Allocation>,
    cx: Rc<Context>,
    staging: bool,
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.cx
            .memory
            .borrow_mut()
            .as_mut()
            .unwrap()
            .pool(self.staging)
            .free(self.allocation.take().unwrap())
            .expect("live Vulkan suballocation");
        self.cx.count(false);
    }
}

pub(super) struct Buffer {
    handle: Owned<vk::Buffer>,
    memory: Memory,
    pub size: u64,
}

impl Buffer {
    pub fn raw(&self) -> vk::Buffer {
        self.handle.raw
    }
    pub fn write(&mut self, offset: usize, length: usize) -> &mut [u8] {
        &mut self
            .memory
            .allocation
            .as_mut()
            .unwrap()
            .mapped_slice_mut()
            .expect("staging allocation is mapped")[offset..offset + length]
    }
    pub fn read(&self, offset: usize, length: usize) -> &[u8] {
        &self
            .memory
            .allocation
            .as_ref()
            .unwrap()
            .mapped_slice()
            .expect("readback allocation is mapped")[offset..offset + length]
    }
}

pub(super) struct Image {
    handle: Owned<vk::Image>,
    _memory: Memory,
}

impl Image {
    pub fn raw(&self) -> vk::Image {
        self.handle.raw
    }
}

pub(super) struct Encoder {
    cmd: vk::CommandBuffer,
    pub cx: Rc<Context>,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: Unsubmitted encoders or completed submissions may free their buffer.
        unsafe { self.cx.raw.free_command_buffers(self.cx.pool, &[self.cmd]) };
        self.cx.count(false);
    }
}

macro_rules! create {
    ($($name:ident : $method:ident ($info:ident) -> $handle:ident),+ $(,)?) => {
        impl Context {$(
            pub fn $name(self: &Rc<Self>, info: &vk::$info<'_>) -> Result<Owned<vk::$handle>> {
                self.inject(Point::$handle)?;
                // SAFETY: The checked descriptor borrows its live inputs from this device.
                unsafe { self.raw.$method(info, None) }.map(|raw| Owned::new(raw, self))
            }
        )+}
    };
}
create! {
    view: create_image_view(ImageViewCreateInfo) -> ImageView,
    framebuffer: create_framebuffer(FramebufferCreateInfo) -> Framebuffer,
    sampler: create_sampler(SamplerCreateInfo) -> Sampler,
    pipeline_layout: create_pipeline_layout(PipelineLayoutCreateInfo) -> PipelineLayout,
    shader: create_shader_module(ShaderModuleCreateInfo) -> ShaderModule,
    descriptor_pool: create_descriptor_pool(DescriptorPoolCreateInfo) -> DescriptorPool,
}

pub(super) enum Descriptor {
    Buffer(vk::DescriptorBufferInfo),
    Image(vk::DescriptorImageInfo),
}

impl Context {
    pub fn set_layout(
        self: &Rc<Self>,
        info: &vk::DescriptorSetLayoutCreateInfo<'_>,
    ) -> Result<Owned<vk::DescriptorSetLayout>> {
        let mut support = vk::DescriptorSetLayoutSupport::default();
        self.inject(Point::DescriptorSetLayout)?;
        // SAFETY: The info points to typed bindings on this device, and support is queried first.
        unsafe {
            self.raw
                .get_descriptor_set_layout_support(info, &mut support);
            if support.supported == vk::FALSE {
                return Err(vk::Result::ERROR_FEATURE_NOT_PRESENT);
            }
            self.raw
                .create_descriptor_set_layout(info, None)
                .map(|raw| Owned::new(raw, self))
        }
    }

    pub fn descriptor_set(
        &self,
        pool: vk::DescriptorPool,
        layout: vk::DescriptorSetLayout,
        slots: &[(u32, vk::DescriptorType, Descriptor)],
    ) -> Result<vk::DescriptorSet> {
        let layouts = [layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(pool)
            .set_layouts(&layouts);
        self.inject(Point::DescriptorSet)?;
        // SAFETY: The retiring group owns the pool and references every descriptor resource.
        unsafe {
            let set = self.raw.allocate_descriptor_sets(&info)?[0];
            let writes: Vec<_> = slots
                .iter()
                .map(|(slot, kind, desc)| {
                    let write = vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(*slot)
                        .descriptor_type(*kind);
                    match desc {
                        Descriptor::Buffer(info) => write.buffer_info(std::slice::from_ref(info)),
                        Descriptor::Image(info) => write.image_info(std::slice::from_ref(info)),
                    }
                })
                .collect();
            self.raw.update_descriptor_sets(&writes, &[]);
            Ok(set)
        }
    }

    pub fn pipeline(
        self: &Rc<Self>,
        info: vk::GraphicsPipelineCreateInfo<'_>,
    ) -> Result<Owned<vk::Pipeline>> {
        self.inject(Point::Pipeline)?;
        // SAFETY: Checked pipeline layout, formats and shader entries belong to this device.
        unsafe {
            match self
                .raw
                .create_graphics_pipelines(self.cache, &[info], None)
            {
                Ok(p) => Ok(Owned::new(p[0], self)),
                Err((partial, error)) => {
                    for p in partial {
                        self.raw.destroy_pipeline(p, None);
                    }
                    Err(error)
                }
            }
        }
    }
}

impl Encoder {
    pub fn barrier(
        &self,
        buffers: &[vk::BufferMemoryBarrier2<'_>],
        images: &[vk::ImageMemoryBarrier2<'_>],
    ) -> u64 {
        if self.cx.profile.barriers == Path::Legacy {
            return self.legacy_barriers(buffers, images);
        }
        #[cfg(test)]
        let (buffers, images) = &self.cx.trace.borrow_mut().barriers(buffers, images);
        let info = vk::DependencyInfo::default()
            .buffer_memory_barriers(buffers)
            .image_memory_barriers(images);
        // SAFETY: Barriers are outside rendering, from tracked scopes on the only queue family.
        unsafe {
            if let Some(ext) = &self.cx.extensions.sync {
                ext.cmd_pipeline_barrier2(self.cmd, &info);
            } else {
                self.cx.raw.cmd_pipeline_barrier2(self.cmd, &info);
            }
        }
        1
    }

    pub fn zero_buffer(&self, buffer: &Buffer) {
        // SAFETY: The entire buffer is aligned to four bytes and has transfer-destination usage.
        unsafe {
            self.cx
                .raw
                .cmd_fill_buffer(self.cmd, buffer.raw(), 0, vk::WHOLE_SIZE, 0)
        };
    }

    pub fn zero_image(&self, image: &Image, range: vk::ImageSubresourceRange) {
        let target = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
        // SAFETY: The range is allocated and tracked as a transfer destination. The aspect determines the clear command.
        unsafe {
            if range.aspect_mask == vk::ImageAspectFlags::DEPTH {
                self.cx.raw.cmd_clear_depth_stencil_image(
                    self.cmd,
                    image.raw(),
                    target,
                    &vk::ClearDepthStencilValue::default(),
                    &[range],
                );
            } else {
                self.cx.raw.cmd_clear_color_image(
                    self.cmd,
                    image.raw(),
                    target,
                    &vk::ClearColorValue { uint32: [0; 4] },
                    &[range],
                );
            }
        }
    }

    pub fn start_pass(&self, info: &vk::RenderingInfo<'_>) {
        #[cfg(test)]
        if self.cx.trace.borrow().seed == crate::trace::Seed::ObjectPerPass {
            drop(self.cx.sampler(&vk::SamplerCreateInfo::default()));
        }
        // SAFETY: Attachment layouts and hazards were resolved before starting dynamic rendering.
        unsafe {
            if let Some(ext) = &self.cx.extensions.rendering {
                ext.cmd_begin_rendering(self.cmd, info);
            } else {
                self.cx.raw.cmd_begin_rendering(self.cmd, info);
            }
        }
    }

    pub fn start_legacy_pass(&self, info: &vk::RenderPassBeginInfo<'_>) {
        // SAFETY: A compatible framebuffer and its attachment views remain live through execution.
        unsafe {
            self.cx
                .raw
                .cmd_begin_render_pass(self.cmd, info, vk::SubpassContents::INLINE)
        };
    }

    pub fn end_pass(&self) {
        // SAFETY: The validated pass started rendering on this command buffer.
        unsafe {
            if self.cx.profile.rendering == Path::Legacy {
                self.cx.raw.cmd_end_render_pass(self.cmd);
            } else if let Some(ext) = &self.cx.extensions.rendering {
                ext.cmd_end_rendering(self.cmd);
            } else {
                self.cx.raw.cmd_end_rendering(self.cmd);
            }
        }
    }

    pub fn viewport(&self, v: vk::Viewport) {
        // SAFETY: The viewport was checked against the device limits before encoding.
        unsafe { self.cx.raw.cmd_set_viewport(self.cmd, 0, &[v]) };
    }

    pub fn blend_constants(&self, v: [f32; 4]) {
        // SAFETY: The bound pipeline declares blend constants dynamic and each channel was
        // checked finite.
        unsafe { self.cx.raw.cmd_set_blend_constants(self.cmd, &v) };
    }

    pub fn scissor(&self, v: vk::Rect2D) {
        // SAFETY: The rectangle was checked against the active render area before encoding.
        unsafe { self.cx.raw.cmd_set_scissor(self.cmd, 0, &[v]) };
    }

    pub fn bind_pipeline(&self, pipeline: vk::Pipeline) {
        // SAFETY: The staged pipeline is live and compatible with this graphics pass.
        unsafe {
            self.cx
                .raw
                .cmd_bind_pipeline(self.cmd, vk::PipelineBindPoint::GRAPHICS, pipeline)
        };
    }

    pub fn bind_set(&self, layout: vk::PipelineLayout, slot: u32, set: vk::DescriptorSet) {
        // SAFETY: Preflight matched the set with the pipeline layout at this slot.
        unsafe {
            self.cx.raw.cmd_bind_descriptor_sets(
                self.cmd,
                vk::PipelineBindPoint::GRAPHICS,
                layout,
                slot,
                &[set],
                &[],
            );
        }
    }

    pub fn bind_vertex(&self, slot: u32, b: &Buffer, offset: u64, size: u64) {
        // SAFETY: Preflight checked the slot and range, and any use of an unsized binding.
        unsafe {
            if self.cx.profile.vertex_binding == Path::Legacy {
                self.cx
                    .raw
                    .cmd_bind_vertex_buffers(self.cmd, slot, &[b.raw()], &[offset]);
            } else if let Some(ext) = &self.cx.extensions.vertices {
                ext.cmd_bind_vertex_buffers2(
                    self.cmd,
                    slot,
                    &[b.raw()],
                    &[offset],
                    Some(&[size]),
                    None,
                );
            } else {
                self.cx.raw.cmd_bind_vertex_buffers2(
                    self.cmd,
                    slot,
                    &[b.raw()],
                    &[offset],
                    Some(&[size]),
                    None,
                );
            }
        }
    }

    pub fn bind_index(&self, b: &Buffer, kind: vk::IndexType, offset: u64, size: u64) {
        #[cfg(test)]
        crate::model::index(kind);
        // SAFETY: Direct index spans are checked. Indirect indexed draws require sized, robust index access.
        unsafe {
            if let Some(ext) = &self.cx.extensions.indices {
                ext.cmd_bind_index_buffer2(self.cmd, b.raw(), offset, size, kind);
            } else {
                self.cx
                    .raw
                    .cmd_bind_index_buffer(self.cmd, b.raw(), offset, kind);
            }
        }
    }

    pub fn draw(&self, vertices: &exact_gpu_device::Span, instances: &exact_gpu_device::Span) {
        // SAFETY: A compatible graphics pipeline and its checked resources are bound.
        unsafe {
            self.cx.raw.cmd_draw(
                self.cmd,
                vertices.end - vertices.start,
                instances.end - instances.start,
                vertices.start,
                instances.start,
            );
        }
    }

    pub fn draw_indexed(
        &self,
        indices: &exact_gpu_device::Span,
        base: i32,
        instances: &exact_gpu_device::Span,
    ) {
        // SAFETY: The index span fits the bound range and vertex fetch uses device robustness.
        unsafe {
            self.cx.raw.cmd_draw_indexed(
                self.cmd,
                indices.end - indices.start,
                instances.end - instances.start,
                indices.start,
                base,
                instances.start,
            );
        }
    }

    pub fn draw_indirect(&self, buffer: &Buffer, offset: u64, indexed: bool) {
        // SAFETY: The aligned argument fits the buffer. Indexed indirect requires sized robust indices.
        unsafe {
            if indexed {
                self.cx
                    .raw
                    .cmd_draw_indexed_indirect(self.cmd, buffer.raw(), offset, 1, 20);
            } else {
                self.cx
                    .raw
                    .cmd_draw_indirect(self.cmd, buffer.raw(), offset, 1, 16);
            }
        }
    }
}
