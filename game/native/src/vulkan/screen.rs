use super::{attach, extent, window_time, Layer, SURFACE};
use crate::{Presented, Screen};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, PresentTarget, ReadbackId, Reply, ReplyBody, SubmissionId,
};
use exact_gpu_vulkan::VulkanDevice;

const RETRY_SPACING: std::time::Duration = std::time::Duration::from_millis(250);
const RESTART_GRACE: std::time::Duration = std::time::Duration::from_secs(2);
const SURFACE_LOSS: &str = "Vulkan native surface lost on repeated replacements without a shown frame (ERROR_SURFACE_LOST_KHR); fix: reopen the window";

struct SurfaceLoss {
    since: std::time::Instant,
    last_try: std::time::Instant,
    replacements: u8,
}

impl SurfaceLoss {
    fn new(now: std::time::Instant) -> Self {
        Self {
            since: now,
            last_try: now,
            replacements: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Attachment {
    Attached,
    /// The replacement was lost. Frames can still commit their texture and uploads.
    TargetOnly,
    /// No target survived the detach preceding a device loss or failed installation.
    Detached,
}

/// A world-thread device with its view's offscreen target or native swapchain.
pub struct VulkanScreen {
    device: VulkanDevice,
    window: Option<Layer>,
    pixels: [u32; 2],
    presented: Option<(SubmissionId, Presented)>,
    /// Replies held while an already committed present waits for its fault.
    pending: Vec<Reply>,
    attachment: Attachment,
    loss: Option<SurfaceLoss>,
}

impl VulkanScreen {
    pub(super) fn on(
        mut device: VulkanDevice,
        window: Option<Layer>,
        pixels: [u32; 2],
    ) -> Result<VulkanScreen, (String, Option<Layer>)> {
        let size = extent(pixels);
        let attached = match &window {
            Some(window) => attach(&mut device, window, size, false).map(drop),
            None => device.offscreen_target(SURFACE, size),
        };
        match attached {
            Ok(()) => Ok(VulkanScreen {
                device,
                window,
                pixels,
                presented: None,
                pending: vec![],
                attachment: Attachment::Attached,
                loss: None,
            }),
            Err(why) => Err((why, window)),
        }
    }

    fn reattach(
        device: &mut VulkanDevice,
        window: &Layer,
        pixels: [u32; 2],
    ) -> Result<Attachment, String> {
        let size = extent(pixels);
        if attach(device, window, size, true)? {
            return Ok(Attachment::Attached);
        }
        device.offscreen_target(SURFACE, size)?;
        Ok(Attachment::TargetOnly)
    }

    fn detach(&mut self) -> Result<(), String> {
        if self.attachment != Attachment::Detached {
            self.device.detach_surface(SURFACE)?;
            self.attachment = Attachment::Detached;
        }
        Ok(())
    }

    /// Ends the current generation. Its next frame recovers and rebuilds the view.
    #[doc(hidden)]
    pub fn simulate_loss(&mut self) {
        self.device.lose_device();
    }

    fn poll_with(&mut self, device_first: impl FnOnce(&mut [Reply])) -> Vec<Reply> {
        let mut replies = self.device.poll();
        if let Some((id, _)) = self.presented {
            if self.device.awaits_present_fault(id) {
                self.pending.append(&mut replies);
                return replies;
            }
        }
        if !self.pending.is_empty() {
            self.pending.append(&mut replies);
            std::mem::swap(&mut self.pending, &mut replies);
        }
        if let Some(at) = replies
            .iter()
            .position(|r| matches!(r.body, ReplyBody::DeviceLost { .. }))
        {
            // The host recovers the generation before handling a fault that lost it.
            device_first(&mut replies[..=at]);
            if let Some((_, outcome)) = &mut self.presented {
                *outcome = Presented::Device;
            }
            return replies;
        }
        let Some((id, outcome)) = &mut self.presented else {
            return replies;
        };
        let lost = self.device.surface_lost(SURFACE);
        let mut committed = false;
        replies.retain(|r| {
            if r.submission != *id {
                return true;
            }
            match &r.body {
                ReplyBody::Committed => committed = true,
                ReplyBody::PresentSkipped { surface } if *surface == SURFACE => {
                    *outcome = if lost {
                        Presented::Lost
                    } else {
                        Presented::Again
                    };
                }
                // The host renews this surface from the same window.
                ReplyBody::Fault { reason, .. }
                    if lost && reason.contains("ERROR_SURFACE_LOST_KHR") =>
                {
                    return false
                }
                _ => {}
            }
            true
        });
        if committed && *outcome == Presented::Shown {
            self.loss = None;
        }
        replies
    }
}

impl Device for VulkanScreen {
    fn capabilities(&self) -> Capabilities {
        self.device.capabilities()
    }
    fn generation(&self) -> u32 {
        self.device.generation()
    }
    fn compiles_source(&self) -> bool {
        false
    }
    fn submit(&mut self, id: SubmissionId, frame: &Frame) {
        self.device.submit(id, frame);
        let presents = |cmd: &Command| match cmd {
            Command::Present {
                target: PresentTarget::Surface { surface, .. },
            } => *surface == SURFACE,
            _ => false,
        };
        let outcome = if self.attachment == Attachment::TargetOnly {
            Presented::Lost
        } else {
            Presented::Shown
        };
        self.presented =
            (self.window.is_some() && frame.commands.iter().any(presents)).then_some((id, outcome));
    }
    fn poll(&mut self) -> Vec<Reply> {
        self.poll_with(|replies| replies.rotate_right(1))
    }
}

impl Screen for VulkanScreen {
    type Surface = Layer;
    fn presented(&self) -> Option<(SubmissionId, Presented)> {
        self.presented
    }
    fn acquire(&mut self) -> Result<Presented, String> {
        Ok(if self.device.is_lost() {
            Presented::Device
        } else if self.attachment != Attachment::Attached || self.device.surface_lost(SURFACE) {
            Presented::Lost
        } else {
            Presented::Shown
        })
    }
    // Vulkan acquires inside submission. A turn that did not draw holds no image.
    fn release(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn paces(&self) -> bool {
        false
    }
    fn read_window(&mut self, into: ReadbackId) -> Result<(), String> {
        if self.device.is_lost() || self.attachment == Attachment::TargetOnly {
            return Ok(()); // Submission reports the loss; there is no window image to read.
        }
        self.device.read_surface(SURFACE, into)
    }
    fn renewal_due(&mut self) -> Result<bool, String> {
        let now = window_time(self.window.as_ref().expect("window under renewal"));
        let loss = self.loss.get_or_insert_with(|| SurfaceLoss::new(now));
        if loss.replacements >= 3 && now.duration_since(loss.since) >= RESTART_GRACE {
            return Err(SURFACE_LOSS.into());
        }
        Ok(loss.replacements == 0 || now.duration_since(loss.last_try) >= RETRY_SPACING)
    }
    fn renew(&mut self, surface: Layer) -> Result<Option<Layer>, (String, Layer)> {
        let now = window_time(&surface);
        let loss = self.loss.get_or_insert_with(|| SurfaceLoss::new(now));
        loss.replacements = loss.replacements.saturating_add(1);
        loss.last_try = now;
        let renewed = self
            .detach()
            .and_then(|()| Self::reattach(&mut self.device, &surface, self.pixels));
        match renewed {
            Ok(attachment) => {
                self.attachment = attachment;
                Ok(self.window.replace(surface))
            }
            Err(_) if self.device.is_lost() => Ok(self.window.replace(surface)),
            Err(why) => Err((why, surface)),
        }
    }
    fn take_window(&mut self) -> Option<Layer> {
        if self.window.is_some() && !self.device.is_lost() {
            if let Err(why) = self.detach() {
                eprintln!("{why}");
            }
        }
        // The executor retains its own window owner until final closure succeeds.
        self.window.take()
    }
    fn restore(&mut self, _: bool) -> Result<(), String> {
        if !self.device.is_lost() {
            self.device.lose_device();
        }
        // The current generation's loss may have been observed at acquire or resize
        // before poll. Its replies must not trigger recovery again on the new device.
        self.device.poll();
        self.device.recover_device()?;
        if self.attachment != Attachment::Attached {
            self.detach()?;
            let window = self.window.as_ref().expect("window under renewal");
            self.attachment = Self::reattach(&mut self.device, window, self.pixels)?;
        }
        self.pending.clear();
        self.presented = None;
        self.resize(self.pixels)
    }
    fn resize(&mut self, pixels: [u32; 2]) -> Result<(), String> {
        self.pixels = pixels;
        if self.device.is_lost() || self.device.surface_lost(SURFACE) {
            return Ok(());
        }
        match (&self.window, self.attachment) {
            (None, _) | (_, Attachment::TargetOnly) => {
                self.device.offscreen_target(SURFACE, extent(pixels))
            }
            (_, Attachment::Detached) => Ok(()),
            (Some(_), Attachment::Attached) => {
                match self.device.resize_window(SURFACE, extent(pixels)) {
                    Err(_) if self.device.is_lost() || self.device.surface_lost(SURFACE) => Ok(()),
                    resized => resized,
                }
            }
        }
    }
    fn describe(&self) -> String {
        let target = if self.window.is_some() {
            "window"
        } else {
            "offscreen"
        };
        format!("Vulkan {}, {target}", self.device.name())
    }
    fn register_shaders(&mut self, manifest: &[u8]) -> Result<(), String> {
        self.device.register_manifest(manifest)
    }
}
