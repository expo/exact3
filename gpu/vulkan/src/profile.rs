//! Capability selection from the effective Vulkan API, advertised extensions and features.
use crate::SurfacePlatform;
use ash::{ext, google, khr, vk};
use exact_gpu_device::{Capabilities, Capability};
use std::ffi::CStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    Legacy,
    Core,
    Extension,
}

impl Path {
    fn select(core: bool, extension: bool) -> Self {
        if core {
            Self::Core
        } else if extension {
            Self::Extension
        } else {
            Self::Legacy
        }
    }
}

/// The API and optional operations selected for one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    /// Vulkan's packed version of the selected device API.
    pub api_version: u32,
    pub rendering: Path,
    pub render_pass2: Path,
    pub barriers: Path,
    pub copies: Path,
    pub completion: Path,
    pub vertex_binding: Path,
    /// How the driver says how it made each pipeline: in core from Vulkan 1.3, and below it
    /// through `VK_EXT_pipeline_creation_feedback` where the device offers that. `Legacy` is
    /// a driver that says nothing, on which no warm launch is a reading (LLP 1187 §3).
    pub feedback: Path,
    pub maintenance5: bool,
    pub robustness2: bool,
    pub display_timing: bool,
    pub independent_blend: bool,
    pub indirect_first_instance: bool,
    pub sampler_anisotropy: bool,
    pub max_sampler_anisotropy: u8,
    pub sample_count_two: bool,
    pub astc_ldr: bool,
    /// `fullDrawIndexUint32`: without it an index value above 2^24 - 1 is out of range.
    pub full_draw_index: bool,
}

impl Profile {
    pub(super) fn select<M: crate::Mode>(
        api: u32,
        features: &Features,
        has: impl Fn(&CStr) -> bool,
        limits: &vk::PhysicalDeviceLimits,
        platform: Option<SurfacePlatform>,
    ) -> Result<Self, &'static str> {
        if features.core.robust_buffer_access == vk::FALSE {
            return Err(
                "Vulkan robustBufferAccess required; fix: provide a device with robust buffer access",
            );
        }
        let core12 = api >= vk::API_VERSION_1_2;
        let core13 = api >= vk::API_VERSION_1_3;
        let render_dependencies =
            core12 || (has(khr::depth_stencil_resolve::NAME) && has(khr::create_renderpass2::NAME));
        let rendering = enabled(
            features.rendering.dynamic_rendering,
            Path::select(
                core13,
                has(khr::dynamic_rendering::NAME) && render_dependencies,
            ),
        );
        Ok(Self {
            api_version: api,
            rendering,
            render_pass2: Path::select(core12, has(khr::create_renderpass2::NAME)),
            barriers: enabled(
                features.sync.synchronization2,
                Path::select(core13, has(khr::synchronization2::NAME)),
            ),
            copies: Path::select(core13, has(khr::copy_commands2::NAME)),
            completion: enabled(
                features.timeline.timeline_semaphore,
                Path::select(core12, has(khr::timeline_semaphore::NAME)),
            ),
            vertex_binding: Path::select(
                core13,
                has(ext::extended_dynamic_state::NAME)
                    && features.vertices.extended_dynamic_state != vk::FALSE,
            ),
            feedback: Path::select(core13, has(ext::pipeline_creation_feedback::NAME)),
            maintenance5: features.maintenance.maintenance5 != vk::FALSE
                && has(khr::maintenance5::NAME)
                && (core13 || rendering == Path::Extension),
            robustness2: has(ext::robustness2::NAME)
                && features.robustness.robust_buffer_access2 != vk::FALSE,
            display_timing: M::PACED
                && platform == Some(SurfacePlatform::Android)
                && has(google::display_timing::NAME)
                && has(khr::swapchain::NAME),
            independent_blend: features.core.independent_blend != vk::FALSE,
            indirect_first_instance: features.core.draw_indirect_first_instance != vk::FALSE,
            sampler_anisotropy: features.core.sampler_anisotropy != vk::FALSE,
            max_sampler_anisotropy: if features.core.sampler_anisotropy != vk::FALSE
                && limits.max_sampler_anisotropy.is_finite()
            {
                limits.max_sampler_anisotropy.clamp(1.0, 16.0) as u8
            } else {
                1
            },
            full_draw_index: features.core.full_draw_index_uint32 != vk::FALSE,
            astc_ldr: features.core.texture_compression_astc_ldr != vk::FALSE,
            sample_count_two: (limits.framebuffer_color_sample_counts
                & limits.framebuffer_depth_sample_counts)
                .contains(vk::SampleCountFlags::TYPE_2),
        })
    }

    pub(super) fn extensions<M: crate::Mode>(self) -> Vec<*const std::ffi::c_char> {
        let names = self.extension_names::<M>();
        names.into_iter().map(CStr::as_ptr).collect()
    }

    /// The device extensions this profile enables.
    pub(super) fn extension_names<M: crate::Mode>(self) -> Vec<&'static CStr> {
        let mut names = Vec::new();
        for (enabled, name) in [
            (
                self.rendering == Path::Extension,
                khr::dynamic_rendering::NAME,
            ),
            (
                self.render_pass2 == Path::Extension,
                khr::create_renderpass2::NAME,
            ),
            (
                self.rendering == Path::Extension && self.api_version < vk::API_VERSION_1_2,
                khr::depth_stencil_resolve::NAME,
            ),
            (
                self.barriers == Path::Extension,
                khr::synchronization2::NAME,
            ),
            (self.copies == Path::Extension, khr::copy_commands2::NAME),
            (
                self.completion == Path::Extension,
                khr::timeline_semaphore::NAME,
            ),
            (
                self.vertex_binding == Path::Extension,
                ext::extended_dynamic_state::NAME,
            ),
            (
                self.feedback == Path::Extension,
                ext::pipeline_creation_feedback::NAME,
            ),
            (self.maintenance5, khr::maintenance5::NAME),
            (self.robustness2, ext::robustness2::NAME),
        ] {
            if enabled {
                names.push(name);
            }
        }
        if M::PACED && self.display_timing {
            names.push(google::display_timing::NAME);
        }
        names
    }

    /// Clamps a validated sampler anisotropy (`1..=16`) to what this device supports,
    /// matching WebGPU/`wgpu`/Metal clamp semantics while keeping `VkSamplerCreateInfo` valid.
    pub(super) fn clamp_anisotropy(self, requested: u8) -> u8 {
        if self.sampler_anisotropy {
            requested.min(self.max_sampler_anisotropy).max(1)
        } else {
            1
        }
    }

    pub(super) fn grant(self, requested: Capabilities) -> Result<(), String> {
        use Capability::*;
        let declared = [
            (IndirectFirstInstance, self.indirect_first_instance),
            (MultiDrawIndirect, false),
            (MultiDrawIndirectCount, false),
            (TransientAttachments, false),
            (ShaderF16, false),
            (TextureCompressionAstc, self.astc_ldr),
            (TextureCompressionBc, false),
            (TextureCompressionEtc2, false),
            (TimestampQueries, false),
            (FramebufferFetch, false),
            (BaseInstance, true),
            (SampleCountTwo, self.sample_count_two),
        ];
        let mut remaining = requested.0;
        let mut missing = Vec::new();
        for (capability, supported) in declared {
            if requested.has(capability) {
                if !supported {
                    missing.push(format!("{capability:?}"));
                }
                remaining &= !(1 << capability as u32);
            }
        }
        if remaining != 0 {
            missing.push(format!("unknown capability bits {remaining:#x}"));
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "ungranted Vulkan capabilities {}; fix: lower requirements",
                missing.join(", ")
            ))
        }
    }
}

fn enabled(feature: vk::Bool32, path: Path) -> Path {
    if feature == vk::FALSE {
        Path::Legacy
    } else {
        path
    }
}

#[derive(Default)]
pub(super) struct Features {
    pub core: vk::PhysicalDeviceFeatures,
    pub rendering: vk::PhysicalDeviceDynamicRenderingFeatures<'static>,
    pub sync: vk::PhysicalDeviceSynchronization2Features<'static>,
    pub timeline: vk::PhysicalDeviceTimelineSemaphoreFeatures<'static>,
    pub vertices: vk::PhysicalDeviceExtendedDynamicStateFeaturesEXT<'static>,
    pub maintenance: vk::PhysicalDeviceMaintenance5FeaturesKHR<'static>,
    pub robustness: vk::PhysicalDeviceRobustness2FeaturesEXT<'static>,
}

#[cfg(test)]
mod anisotropy_tests {
    use super::*;

    fn profile_with(enabled: bool, max_aniso: f32) -> Profile {
        let mut features = Features::default();
        features.core.robust_buffer_access = vk::TRUE;
        features.core.sampler_anisotropy = if enabled { vk::TRUE } else { vk::FALSE };
        let limits = vk::PhysicalDeviceLimits {
            max_sampler_anisotropy: max_aniso,
            ..Default::default()
        };
        Profile::select::<crate::presentation_mode::Plain>(
            vk::API_VERSION_1_3,
            &features,
            |_| false,
            &limits,
            None,
        )
        .expect("Vulkan 1.3 profile selects")
    }

    #[test]
    fn sampler_anisotropy_clamps_to_device_support_and_handles_nan() {
        let off = profile_with(false, 16.0);
        assert!(!off.sampler_anisotropy);
        assert_eq!(off.max_sampler_anisotropy, 1);
        assert_eq!(off.clamp_anisotropy(8), 1);

        let cap4 = profile_with(true, 4.0);
        assert!(cap4.sampler_anisotropy);
        assert_eq!(cap4.max_sampler_anisotropy, 4);
        assert_eq!(cap4.clamp_anisotropy(16), 4);
        assert_eq!(cap4.clamp_anisotropy(2), 2);

        let cap16 = profile_with(true, 32.0);
        assert_eq!(cap16.max_sampler_anisotropy, 16);
        assert_eq!(cap16.clamp_anisotropy(16), 16);

        let nan = profile_with(true, f32::NAN);
        assert_eq!(nan.max_sampler_anisotropy, 1);
        assert_eq!(nan.clamp_anisotropy(8), 1);
    }

    #[test]
    fn astc_ldr_capability_is_granted_iff_physical_device_supports_it() {
        let mut features = Features::default();
        features.core.robust_buffer_access = vk::TRUE;
        features.core.texture_compression_astc_ldr = vk::FALSE;
        let without = Profile::select::<crate::presentation_mode::Plain>(
            vk::API_VERSION_1_3,
            &features,
            |_| false,
            &vk::PhysicalDeviceLimits::default(),
            None,
        )
        .expect("Vulkan 1.3 profile selects without ASTC");
        assert!(!without.astc_ldr);
        let err = without
            .grant(Capabilities::TEXTURE_COMPRESSION_ASTC)
            .expect_err("absent ASTC LDR must refuse TEXTURE_COMPRESSION_ASTC");
        assert!(err.contains("TextureCompressionAstc"), "{err}");

        features.core.texture_compression_astc_ldr = vk::TRUE;
        let with = Profile::select::<crate::presentation_mode::Plain>(
            vk::API_VERSION_1_3,
            &features,
            |_| false,
            &vk::PhysicalDeviceLimits::default(),
            None,
        )
        .expect("Vulkan 1.3 profile selects with ASTC");
        assert!(with.astc_ldr);
        with.grant(Capabilities::BASE_INSTANCE | Capabilities::TEXTURE_COMPRESSION_ASTC)
            .expect("supported ASTC LDR must grant TEXTURE_COMPRESSION_ASTC");
    }
}
