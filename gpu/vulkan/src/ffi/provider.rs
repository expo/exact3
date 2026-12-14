//! Optional creation hooks for runtimes that mandate a physical device (LLP 1187.003).
use super::{Adapter, Context, Instance};
use crate::{VulkanDevice, presentation_mode::Plain};
use ash::{Entry, vk};
use exact_gpu_device::Capabilities;
use std::rc::Rc;

/// Supplies Vulkan creation calls only. The backend owns both returned objects.
///
/// # Safety
/// Implementations must use the supplied loader and create infos, preserving
/// features, queue requests, callbacks and extension chains. Transfer unique
/// ownership with the default allocator. Retain no pointers into the calls.
/// Returned objects must remain valid independently of the provider.
pub unsafe trait VulkanProvider {
    /// Instance extensions required by the runtime when it creates the device.
    fn instance_extensions(&self) -> &[&std::ffi::CStr] {
        &[]
    }

    /// Use fences when the runtime supplies its own timeline feature structure.
    fn requires_fences(&self) -> bool {
        false
    }

    /// Choose a version between Vulkan 1.1 and the backend/loader ceiling.
    fn api_version(&self, ceiling: u32) -> Result<u32, String>;

    /// # Safety
    /// The caller supplies a valid creation chain and keeps the loader and
    /// any debug callback data alive for the lifetime of the instance.
    unsafe fn create_instance(
        &self,
        entry: &Entry,
        info: &vk::InstanceCreateInfo<'_>,
    ) -> Result<vk::Instance, String>;

    /// # Safety
    /// The instance must be live and created by this provider.
    unsafe fn physical_device(
        &self,
        instance: &ash::Instance,
    ) -> Result<vk::PhysicalDevice, String>;

    /// # Safety
    /// The adapter belongs to the live instance created with this loader.
    /// The creation chain and its pointers are valid through this call.
    unsafe fn create_device(
        &self,
        entry: &Entry,
        physical: vk::PhysicalDevice,
        info: &vk::DeviceCreateInfo<'_>,
    ) -> Result<vk::Device, String>;
}

/// Borrowed handles for a runtime graphics binding. Valid only until device
/// destruction or loss. The backend retains exclusive ownership of the queue.
pub struct VulkanBinding {
    pub instance: vk::Instance,
    pub physical_device: vk::PhysicalDevice,
    pub device: vk::Device,
    pub queue_family_index: u32,
    pub queue_index: u32,
}

impl VulkanDevice {
    /// Open one offscreen queue on the mandatory adapter. Recreate the binding
    /// together with its runtime session on device loss.
    pub fn with_provider(
        requested: Capabilities,
        validation: bool,
        provider: &dyn VulkanProvider,
    ) -> Result<(Self, VulkanBinding), String> {
        let instance = Rc::new(Instance::open(validation, None, Some(provider))?);
        // SAFETY: The provider created this live instance above.
        let physical = unsafe { provider.physical_device(&instance.raw) }?;
        // SAFETY: The instance and loader outlive enumeration and probing.
        let adapters = unsafe { instance.raw.enumerate_physical_devices() }
            .map_err(|e| format!("enumerate Vulkan adapters: {e:?}"))?;
        if !adapters.contains(&physical) {
            return Err("runtime selected an adapter outside this Vulkan instance".into());
        }
        let timeline = !provider.requires_fences();
        let adapter = Adapter::probe::<Plain>(&instance, physical, timeline)?;
        adapter.profile.grant(requested)?;
        let family = adapter.family;
        let (cx, _) =
            Context::on_adapter::<Plain>(instance, adapter, requested, &[], Some(provider))?;
        let binding = VulkanBinding {
            instance: cx.instance.raw.handle(),
            physical_device: physical,
            device: cx.raw.handle(),
            queue_family_index: family,
            queue_index: 0,
        };
        Ok((
            Self::from_context(cx, requested, validation, timeline)?,
            binding,
        ))
    }
}

pub(super) fn checked_version(provider: &dyn VulkanProvider, ceiling: u32) -> Result<u32, String> {
    let selected = provider.api_version(ceiling)?;
    if !(vk::API_VERSION_1_1..=ceiling).contains(&selected) {
        return Err("runtime Vulkan version outside the supported range".into());
    }
    Ok(selected)
}

#[cfg(test)]
mod tests;
