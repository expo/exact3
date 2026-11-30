//! Native results stay typed through the presentation and submission paths.
use ash::vk;

/// A frame the driver failed before the queue took it. What it acquired stays pending.
pub(crate) fn failure(e: vk::Result) -> String {
    format!("Vulkan frame was not submitted ({e:?}); fix: submit the frame again")
}

/// Only the queue call can leave an encoder possibly submitted.
#[derive(Debug)]
pub(crate) enum SubmitError {
    Before(vk::Result),
    Queue(vk::Result),
}

/// Device loss stays typed until the executor reaches its loss handler.
#[derive(Debug)]
pub(crate) enum Error {
    Extent(exact_gpu_device::Size),
    Vulkan(vk::Result),
    Refused(String),
}

impl Error {
    pub fn lost(&self) -> bool {
        matches!(
            self,
            Self::Vulkan(vk::Result::ERROR_DEVICE_LOST | vk::Result::TIMEOUT)
        )
    }

    pub fn reason(self) -> String {
        match self {
            Self::Vulkan(vk::Result::ERROR_DEVICE_LOST) => "Vulkan device lost (ERROR_DEVICE_LOST); fix: recover and rebuild".into(),
            Self::Vulkan(vk::Result::ERROR_SURFACE_LOST_KHR) => "Vulkan native surface lost (ERROR_SURFACE_LOST_KHR); fix: detach the surface and attach it again".into(),
            Self::Vulkan(vk::Result::ERROR_NATIVE_WINDOW_IN_USE_KHR) => "Vulkan window already has a surface (ERROR_NATIVE_WINDOW_IN_USE_KHR); fix: detach any surface that holds this window, then retry the call".into(),
            Self::Vulkan(vk::Result::TIMEOUT) => "Vulkan device lost after its wait timed out (TIMEOUT); fix: recover and rebuild".into(),
            Self::Vulkan(e) => failure(e),
            Self::Refused(reason) => reason,
            Self::Extent(size) => format!(
                "unsupported surface extent {size:?}; fix: resize to the window's pixel extent"
            ),
        }
    }
}

impl From<vk::Result> for Error {
    fn from(e: vk::Result) -> Self {
        Self::Vulkan(e)
    }
}

impl From<String> for Error {
    fn from(reason: String) -> Self {
        Self::Refused(reason)
    }
}

/// Calls at which a test can make the next call fail as the driver would.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Point {
    #[cfg(test)]
    #[cfg_attr(not(feature = "surface-tests"), allow(dead_code))]
    Reopen,
    Headless,
    CreateBuffer,
    BindBuffer,
    CreateImage,
    BindImage,
    ImageView,
    Framebuffer,
    Sampler,
    PipelineLayout,
    ShaderModule,
    DescriptorPool,
    DescriptorSetLayout,
    DescriptorSet,
    Pipeline,
    RenderPass,
    Binary,
    Fence,
    WaitWsi,
    #[cfg(test)]
    #[cfg_attr(not(feature = "surface-tests"), allow(dead_code))]
    WaitAcquire,
    #[cfg(test)]
    #[cfg_attr(not(feature = "surface-tests"), allow(dead_code))]
    WaitPresent,
    #[cfg(test)]
    #[cfg_attr(not(feature = "surface-tests"), allow(dead_code))]
    WaitFront,
    ResetWsi,
    Support,
    Capabilities,
    Formats,
    Modes,
    CreateChain,
    Images,
    Acquire,
    Present,
    AllocateCommand,
    ResetFence,
    Allocate,
    Begin,
    #[cfg(test)]
    End,
    Submit,
    Completed,
    Wait,
    Idle,
}
