//! A runtime lends a color attachment for one queue submission.
use super::{Encoder, PresentDrawer, PresentRotation, PresentTransient};
use crate::VulkanDevice;
use ash::vk;
use exact_gpu_device::{Command, Frame, PresentTarget, Size, SubmissionId};

pub(crate) struct Target {
    image: vk::Image,
    format: vk::Format,
    size: Size,
}

impl VulkanDevice {
    /// Draw the frame's single SharedTexture presentation into a borrowed
    /// single-sample sRGB attachment. Success means submitted on the bound
    /// queue. Normal replies are available via Device::poll.
    ///
    /// # Safety
    /// Supply a live non-aliasing 2D color attachment on this device with
    /// exactly this size and format. Mip and layer zero must be exclusively
    /// acquired for the graphics queue, with prior contents discardable.
    /// Synchronize subsequent access with that queue. Keep the image alive
    /// until [Self::drain_images] succeeds, including after a failed submission.
    /// On success the final layout is COLOR_ATTACHMENT_OPTIMAL.
    pub unsafe fn submit_to_image(
        &mut self,
        id: SubmissionId,
        frame: &Frame,
        image: vk::Image,
        format: vk::Format,
        size: Size,
    ) -> Result<(), String> {
        if image == vk::Image::null()
            || size.width == 0
            || size.height == 0
            || !matches!(
                format,
                vk::Format::R8G8B8A8_SRGB | vk::Format::B8G8R8A8_SRGB
            )
        {
            return Err("provide a nonempty RGBA8 or BGRA8 sRGB color attachment".into());
        }
        check_presentation(frame)?;
        let serial = self.serial;
        self.run(
            id,
            frame,
            Some(Target {
                image,
                format,
                size,
            }),
        )
        .map_err(|r| r.reason)?;
        self.surface_live()?;
        if self.serial == serial {
            return Err("borrowed image was not submitted".into());
        }
        Ok(())
    }

    /// Wait for outstanding submissions and release their attachment views
    /// before the owner destroys the images. Do this at teardown, once.
    pub fn drain_images(&mut self) -> Result<(), String> {
        while !self.flight.is_empty() {
            let pending = self.flight.len();
            self.wait_oldest()?;
            self.reap()
                .map_err(|e| format!("retire Vulkan image views: {e:?}"))?;
            if self.flight.len() == pending {
                return Err("Vulkan completion did not retire the oldest image".into());
            }
        }
        Ok(())
    }
}

fn check_presentation(frame: &Frame) -> Result<(), String> {
    let mut targets = frame.commands.iter().filter_map(|c| match c {
        Command::Present { target } => Some(target),
        _ => None,
    });
    match (targets.next(), targets.next()) {
        (Some(PresentTarget::SharedTexture(_)), None) => Ok(()),
        _ => Err("present exactly one shared texture to the borrowed image".into()),
    }
}

impl Target {
    pub(crate) fn draw(
        self,
        encoder: &Encoder,
        drawer: &mut PresentDrawer,
        src: vk::Image,
        format: vk::Format,
        held: &mut Vec<PresentTransient>,
    ) -> super::Result<u64> {
        let view = encoder.cx.color_view(self.image, self.format)?;
        let attachment = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
            .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(self.image)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .level_count(1)
                    .layer_count(1),
            );
        let barriers = encoder.barrier(&[], &[attachment]);
        let mut lease = drawer.draw(
            encoder,
            src,
            format,
            view.raw,
            self.format,
            self.size,
            PresentRotation::Deg0,
        )?;
        lease.destination = Some(view);
        held.push(lease);
        Ok(barriers)
    }
}

#[cfg(test)]
mod tests;
