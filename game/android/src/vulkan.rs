//! The Vulkan executor's surface under the frame host (LLP 1187.001 B1, B2;
//! LLP 1183.014 N4, N9). On Android the lease's window is the view's; on Linux,
//! where no Android window exists, the same operations draw to the executor's
//! offscreen target, which a test reads back.

use crate::host::{AndroidSurfaceOps, ANDROID_FORMAT};
use crate::pump::Lease;
use exact_game_host::Refusal;
use exact_game_mount::Closure;
use exact_gpu_device::{Capabilities, Size, SurfaceId};
use exact_gpu_vulkan::PacedVulkanDevice;

/// The one surface a mount presents to.
pub const SURFACE: SurfaceId = SurfaceId(1);

/// What the executor is opened with: the engine's renderer draws a run of
/// instances from a nonzero first instance.
pub const CAPABILITIES: Capabilities = Capabilities::BASE_INSTANCE;

/// Selects the Vulkan capabilities to request at device open from `supported`:
/// always requires `BASE_INSTANCE`, enables `TRANSIENT_ATTACHMENTS` when the
/// adapter exposes a `LAZILY_ALLOCATED` memory type, and admits supported
/// block-compressed texture formats (`ASTC`, `ETC2`, `BC`).
pub fn select_capabilities(supported: Capabilities) -> Capabilities {
    let mut selected = Capabilities::BASE_INSTANCE;
    for optional in [
        Capabilities::INDIRECT_FIRST_INSTANCE,
        Capabilities::TRANSIENT_ATTACHMENTS,
        Capabilities::TEXTURE_COMPRESSION_ASTC,
        Capabilities::TEXTURE_COMPRESSION_ETC2,
        Capabilities::TEXTURE_COMPRESSION_BC,
    ] {
        if supported.contains(optional) {
            selected = selected | optional;
        }
    }
    selected
}

/// Optional GPU capabilities negotiated at Android Vulkan device creation with
/// clean fallback to [`CAPABILITIES`] when unsupported (LLP 1226.001 D1, Z3).
pub const OPTIONAL_CAPABILITIES: Capabilities = Capabilities::TEXTURE_COMPRESSION_ASTC;

/// What the shell's window carries: the view's window on Android, nothing on Linux.
#[cfg(target_os = "android")]
pub type Owner = exact_android_shell::android::NativeWindow;
#[cfg(not(target_os = "android"))]
pub type Owner = ();

/// Makes the executor's window from the view's: one more owned reference. The
/// library supplies it, since it is unsafe code (LLP 1183.014 N5).
#[cfg(target_os = "android")]
pub type WindowOf = fn(&Owner) -> exact_gpu_vulkan::AndroidWindow;

/// The executor's surface on the current device; a recovered device starts with none.
#[cfg_attr(not(target_os = "android"), derive(Default))]
pub struct VulkanSurface {
    attached: bool,
    #[cfg(target_os = "android")]
    window: WindowOf,
}

fn size([width, height]: [u32; 2]) -> Size {
    Size { width, height }
}

impl VulkanSurface {
    #[cfg(target_os = "android")]
    pub fn new(window: WindowOf) -> Self {
        Self {
            attached: false,
            window,
        }
    }

    #[cfg(target_os = "android")]
    fn attach_owner(
        &self,
        d: &mut PacedVulkanDevice,
        owner: &Owner,
        pixels: [u32; 2],
    ) -> Result<(), String> {
        let window = (self.window)(owner);
        d.attach_android_surface(SURFACE, size(pixels), ANDROID_FORMAT, &window)
    }

    #[cfg(not(target_os = "android"))]
    fn attach_owner(
        &self,
        d: &mut PacedVulkanDevice,
        _: &Owner,
        pixels: [u32; 2],
    ) -> Result<(), String> {
        // The offscreen target is RGBA8, the format the mount states (N9).
        let _ = ANDROID_FORMAT;
        d.offscreen_target(SURFACE, size(pixels))
    }
}

/// What a detach asks of the device, which a test double can answer.
pub trait DetachDevice {
    fn is_lost(&self) -> bool;
    fn detach_surface(&mut self, id: SurfaceId) -> Result<(), String>;
}

impl DetachDevice for PacedVulkanDevice {
    fn is_lost(&self) -> bool {
        PacedVulkanDevice::is_lost(self)
    }

    fn detach_surface(&mut self, id: SurfaceId) -> Result<(), String> {
        PacedVulkanDevice::detach_surface(self, id)
    }
}

/// Detaches the mount's surface from `d`, if `attached`. A device lost
/// before or during the detach leaves its generation for the mount to close
/// (`DeviceLost`); any other failure is refused and leaves it attached.
pub fn detach_surface<D: DetachDevice>(attached: &mut bool, d: &mut D) -> Result<Closure, Refusal> {
    if !*attached {
        return Ok(Closure::Released);
    }
    if d.is_lost() {
        *attached = false;
        return Ok(Closure::DeviceLost);
    }
    let detached = d.detach_surface(SURFACE);
    if detached.is_err() && d.is_lost() {
        *attached = false;
        return Ok(Closure::DeviceLost);
    }
    detached.map_err(Refusal)?;
    *attached = false;
    Ok(Closure::Released)
}

impl AndroidSurfaceOps<PacedVulkanDevice> for VulkanSurface {
    type Window = Lease<Owner>;

    fn attach(
        &mut self,
        d: &mut PacedVulkanDevice,
        window: &Self::Window,
        pixels: [u32; 2],
    ) -> Result<SurfaceId, Refusal> {
        self.attach_owner(d, window.owner(), pixels)
            .map_err(Refusal)?;
        self.attached = true;
        Ok(SURFACE)
    }

    fn resize(&mut self, d: &mut PacedVulkanDevice, pixels: [u32; 2]) -> Result<(), Refusal> {
        // The view has already changed: a chain that raced it skips its
        // present until the window's extent and the chain's agree (LLP 1187.001 B1).
        #[cfg(target_os = "android")]
        let resized = d.resize_window(SURFACE, size(pixels));
        // The offscreen target takes its new extent between frames.
        #[cfg(not(target_os = "android"))]
        let resized = d.offscreen_target(SURFACE, size(pixels));
        resized.map_err(Refusal)
    }

    /// The executor skips a present while the window's extent differs from the
    /// chain's (B1), so the mount presents whenever a surface is attached.
    fn fits(&mut self, _: &mut PacedVulkanDevice, _: [u32; 2]) -> bool {
        self.attached
    }

    fn detach(&mut self, d: &mut PacedVulkanDevice) -> Result<Closure, Refusal> {
        detach_surface(&mut self.attached, d)
    }

    /// The executor closes a lost generation's surfaces when it ends it
    /// (`end_generation`); nothing of this surface stays attached.
    fn close_lost(&mut self, _: &mut PacedVulkanDevice) {
        self.attached = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device that is healthy until its detach, which fails as `fails` says.
    struct Double {
        lost: bool,
        fails: Option<bool>,
        detaches: usize,
    }

    impl DetachDevice for Double {
        fn is_lost(&self) -> bool {
            self.lost
        }

        /// `Some(true)` loses the device inside the detach; `Some(false)`
        /// refuses it with the device healthy.
        fn detach_surface(&mut self, _: SurfaceId) -> Result<(), String> {
            self.detaches += 1;
            match self.fails {
                Some(lose) => {
                    self.lost = lose;
                    Err("the detach failed".into())
                }
                None => Ok(()),
            }
        }
    }

    type Detach = fn(&mut bool, &mut Double) -> Result<Closure, Refusal>;

    /// A loss inside the detach answers `DeviceLost` and leaves nothing
    /// attached; a healthy detach is `Released`; a refusal with the device
    /// healthy keeps the surface attached.
    fn check(detach: Detach) -> Result<(), String> {
        let cases = [
            (Some(true), Some(Closure::DeviceLost), false),
            (None, Some(Closure::Released), false),
            (Some(false), None, true),
        ];
        for (fails, want, still) in cases {
            let mut d = Double {
                lost: false,
                fails,
                detaches: 0,
            };
            let mut attached = true;
            let got = detach(&mut attached, &mut d).ok();
            if got != want || attached != still || d.detaches != 1 {
                return Err(format!(
                    "a detach failing {fails:?} answered {got:?}, attached {attached}"
                ));
            }
        }
        Ok(())
    }

    #[test]
    fn a_device_lost_inside_the_detach_closes_as_lost() {
        check(detach_surface).unwrap();
    }

    /// The detach that refused whatever its device's state after the call.
    fn seeded_refuses_any_failure(attached: &mut bool, d: &mut Double) -> Result<Closure, Refusal> {
        if d.is_lost() {
            *attached = false;
            return Ok(Closure::DeviceLost);
        }
        d.detach_surface(SURFACE).map_err(Refusal)?;
        *attached = false;
        Ok(Closure::Released)
    }

    #[test]
    fn seeded_a_detach_that_refuses_a_loss_inside_it_is_refused() {
        let why = check(seeded_refuses_any_failure).unwrap_err();
        assert!(why.contains("Some(true) answered None"), "{why}");
    }

    #[test]
    fn select_capabilities_keeps_base_instance_and_admits_supported_optional_bits() {
        assert_eq!(
            select_capabilities(Capabilities::default()),
            Capabilities::BASE_INSTANCE
        );
        let tile_gpu = Capabilities::BASE_INSTANCE
            | Capabilities::INDIRECT_FIRST_INSTANCE
            | Capabilities::TRANSIENT_ATTACHMENTS
            | Capabilities::TEXTURE_COMPRESSION_ASTC
            | Capabilities::TEXTURE_COMPRESSION_ETC2;
        assert_eq!(select_capabilities(tile_gpu), tile_gpu);
        // Unimplemented or opt-in-only bits are not requested blindly.
        let with_extra = tile_gpu
            | Capabilities::MULTI_DRAW_INDIRECT
            | Capabilities::FRAMEBUFFER_FETCH
            | Capabilities::TIMESTAMP_QUERIES;
        assert_eq!(select_capabilities(with_extra), tile_gpu);
    }
}
