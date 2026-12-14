//! Lazily allocated Vulkan transient attachment memory placement (LLP 1232.001 D2).
use super::*;

/// Returns `true` only when the physical device exposes a `LAZILY_ALLOCATED` memory type.
pub(crate) fn has_lazily_allocated_memory(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
) -> bool {
    // SAFETY: The physical device belongs to this live Vulkan instance.
    let props = unsafe { instance.get_physical_device_memory_properties(physical) };
    select_lazily_allocated_type(&props, u32::MAX).is_some()
}

/// Picks a memory type index compatible with `type_bits` that carries
/// `VK_MEMORY_PROPERTY_LAZILY_ALLOCATED_BIT` (preferring `DEVICE_LOCAL | LAZILY_ALLOCATED`).
/// Fails closed (`None`) when absent — never falls back to plain `DEVICE_LOCAL` (`P13`).
pub(crate) fn select_lazily_allocated_type(
    props: &vk::PhysicalDeviceMemoryProperties,
    type_bits: u32,
) -> Option<u32> {
    let count = props.memory_type_count as usize;
    let mut fallback_lazy = None;
    for (i, ty) in props.memory_types.iter().take(count).enumerate() {
        if (type_bits & (1u32 << i)) == 0 {
            continue;
        }
        let flags = ty.property_flags;
        if flags.contains(vk::MemoryPropertyFlags::LAZILY_ALLOCATED) {
            if flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL) {
                return Some(i as u32);
            }
            fallback_lazy.get_or_insert(i as u32);
        }
    }
    fallback_lazy
}

struct LazyMemory {
    raw: vk::DeviceMemory,
    cx: Rc<Context>,
}

impl Drop for LazyMemory {
    fn drop(&mut self) {
        // SAFETY: `TransientImage` drops its `vk::Image` before `_memory` and the queue is idle.
        unsafe { self.cx.raw.free_memory(self.raw, None) };
        self.cx.count(false);
    }
}

pub(crate) struct TransientImage {
    handle: Owned<vk::Image>,
    _memory: LazyMemory,
}

impl TransientImage {
    pub fn raw(&self) -> vk::Image {
        self.handle.raw
    }
}

impl Context {
    pub(crate) fn transient_image(
        self: &Rc<Self>,
        info: &vk::ImageCreateInfo<'_>,
    ) -> std::result::Result<TransientImage, Error> {
        #[cfg(test)]
        crate::model::image(info);
        self.inject(Point::CreateImage)?;
        // SAFETY: The image descriptor was preflighted for transient attachment usage.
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
        // SAFETY: `self.physical` belongs to `self.instance`.
        let props = unsafe {
            self.instance
                .raw
                .get_physical_device_memory_properties(self.physical)
        };
        let memory_type_index = select_lazily_allocated_type(&props, needs.memory_type_bits)
            .ok_or_else(|| {
                Error::Refused(
                    "Vulkan transient image has no compatible LAZILY_ALLOCATED memory type; fix: drop TRANSIENT or choose a tile-memory device"
                        .into(),
                )
            })?;
        self.inject(Point::Allocate)?;
        let mut dedicated_info = vk::MemoryDedicatedAllocateInfo::default().image(handle.raw);
        let mut alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(needs.size)
            .memory_type_index(memory_type_index);
        if dedicated {
            alloc = alloc.push_next(&mut dedicated_info);
        }
        // SAFETY: `alloc` uses the queried size and a compatible `LAZILY_ALLOCATED` memory type.
        let raw_mem = unsafe { self.raw.allocate_memory(&alloc, None)? };
        self.count(true);
        let memory = LazyMemory {
            raw: raw_mem,
            cx: self.clone(),
        };
        self.inject(Point::BindImage)?;
        // SAFETY: `memory` satisfies `handle`'s requirements and outlives `handle`.
        unsafe { self.raw.bind_image_memory(handle.raw, memory.raw, 0)? };
        Ok(TransientImage {
            handle,
            _memory: memory,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_memory_selection_requires_lazily_allocated_without_device_local_fallback() {
        let mut props = vk::PhysicalDeviceMemoryProperties {
            memory_type_count: 2,
            ..Default::default()
        };
        props.memory_types[0].property_flags = vk::MemoryPropertyFlags::DEVICE_LOCAL;
        props.memory_types[1].property_flags =
            vk::MemoryPropertyFlags::DEVICE_LOCAL | vk::MemoryPropertyFlags::LAZILY_ALLOCATED;
        assert_eq!(select_lazily_allocated_type(&props, 0b11), Some(1));
        assert_eq!(select_lazily_allocated_type(&props, 0b01), None);

        // Seeded physical device with no LAZILY_ALLOCATED heap fails closed.
        props.memory_types[1].property_flags = vk::MemoryPropertyFlags::HOST_VISIBLE;
        assert_eq!(select_lazily_allocated_type(&props, 0b11), None);
    }
}
