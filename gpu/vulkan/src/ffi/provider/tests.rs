use super::*;
use std::cell::Cell;

#[derive(Default)]
struct Runtime {
    version: Option<u32>,
    instance: Cell<vk::Instance>,
    extensions: Vec<&'static std::ffi::CStr>,
    fences: bool,
    selected: Cell<vk::PhysicalDevice>,
    reject: bool,
    invalid: bool,
}

// SAFETY: Uses the backend loader, unmodified creation chains and default
// allocator. The saved handles are only used during the initial open.
unsafe impl VulkanProvider for Runtime {
    fn instance_extensions(&self) -> &[&std::ffi::CStr] {
        &self.extensions
    }
    fn requires_fences(&self) -> bool {
        self.fences
    }
    fn api_version(&self, ceiling: u32) -> Result<u32, String> {
        Ok(self.version.unwrap_or(ceiling))
    }
    unsafe fn create_instance(
        &self,
        entry: &Entry,
        info: &vk::InstanceCreateInfo<'_>,
    ) -> Result<vk::Instance, String> {
        // SAFETY: Forward the provider contract to Vulkan.
        let instance = unsafe { entry.create_instance(info, None) }.map_err(|e| e.to_string())?;
        self.instance.set(instance.handle());
        Ok(instance.handle())
    }
    unsafe fn physical_device(
        &self,
        instance: &ash::Instance,
    ) -> Result<vk::PhysicalDevice, String> {
        if self.invalid {
            return Ok(vk::PhysicalDevice::null());
        }
        // SAFETY: The instance is live for this call.
        let devices =
            unsafe { instance.enumerate_physical_devices() }.map_err(|e| e.to_string())?;
        let physical = *devices.first().ok_or("no physical device")?;
        self.selected.set(physical);
        Ok(physical)
    }
    unsafe fn create_device(
        &self,
        entry: &Entry,
        physical: vk::PhysicalDevice,
        info: &vk::DeviceCreateInfo<'_>,
    ) -> Result<vk::Device, String> {
        assert_eq!(self.selected.get(), physical);
        if self.reject {
            return Err("runtime rejected device".into());
        }
        // SAFETY: This is the same live loader, instance and selected adapter.
        unsafe {
            let instance = ash::Instance::load(entry.static_fn(), self.instance.get());
            instance
                .create_device(physical, info, None)
                .map(|d| d.handle())
                .map_err(|e| e.to_string())
        }
    }
}

fn open(runtime: &Runtime) -> Result<(VulkanDevice, VulkanBinding), String> {
    let validation = std::env::var_os("EXACT_VULKAN_VALIDATION").is_some();
    VulkanDevice::with_provider(Capabilities::default(), validation, runtime)
}

#[cfg(feature = "borrowed-presentation")]
pub(in crate::ffi) fn device_with_fences() -> VulkanDevice {
    open(&Runtime {
        fences: true,
        ..Default::default()
    })
    .unwrap()
    .0
}

#[test]
#[ignore = "requires a Vulkan driver"]
fn rejects_out_of_range_version_before_instance_creation() {
    for version in [vk::API_VERSION_1_0, u32::MAX] {
        let runtime = Runtime {
            version: Some(version),
            ..Default::default()
        };
        assert!(
            open(&runtime)
                .err()
                .unwrap()
                .contains("outside the supported range")
        );
        assert_eq!(runtime.instance.get(), vk::Instance::null());
    }
}

#[test]
#[ignore = "requires a Vulkan driver"]
fn never_falls_back_to_another_adapter_or_creation_path() {
    let invalid = Runtime {
        invalid: true,
        ..Default::default()
    };
    assert!(
        open(&invalid)
            .err()
            .unwrap()
            .contains("outside this Vulkan instance")
    );
    let missing = Runtime {
        extensions: vec![c"VK_EXACT_unavailable_test_extension"],
        ..Default::default()
    };
    assert!(
        open(&missing)
            .err()
            .unwrap()
            .contains("unavailable Vulkan extension")
    );
    assert_eq!(missing.instance.get(), vk::Instance::null());
    let rejected = Runtime {
        reject: true,
        ..Default::default()
    };
    assert_eq!(open(&rejected).err().unwrap(), "runtime rejected device");
}

#[test]
#[ignore = "requires a Vulkan driver"]
fn binds_the_selected_queue_and_requires_session_recreation() {
    let runtime = Runtime {
        fences: true,
        ..Default::default()
    };
    let (device, binding) = open(&runtime).unwrap();
    assert_eq!(device.profile().completion, crate::Path::Legacy);
    assert_eq!(binding.instance, runtime.instance.get());
    assert_eq!(binding.physical_device, runtime.selected.get());
    assert_eq!(binding.device, device.cx.raw.handle());
    // SAFETY: The queue was created on the live device with these indices.
    let queue = unsafe {
        device
            .cx
            .raw
            .get_device_queue(binding.queue_family_index, binding.queue_index)
    };
    assert_eq!(device.cx.queue, queue);
    assert!(
        device
            .replacement()
            .err()
            .unwrap()
            .contains("recreate the runtime session")
    );
}

#[test]
fn validates_the_selected_api_version_against_the_negotiated_ceiling() {
    let ceiling = vk::API_VERSION_1_2;
    for (version, allowed) in [
        (vk::API_VERSION_1_0, false),
        (vk::API_VERSION_1_1, true),
        (ceiling, true),
        (vk::API_VERSION_1_3, false),
        (vk::make_api_version(1, 1, 1, 0), false),
    ] {
        let runtime = Runtime {
            version: Some(version),
            ..Default::default()
        };
        assert_eq!(
            checked_version(&runtime, ceiling).ok(),
            allowed.then_some(version)
        );
    }
}
