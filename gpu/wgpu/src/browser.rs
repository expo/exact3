use super::*;
impl WgpuDevice {
    /// Acceptance-only mutation of the pre-poll loss guard.
    #[cfg(debug_assertions)]
    pub fn seed_browser_loss_guard(&self) {
        self.loss_signal
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// The creating device's WebGPU handle supplies adapter info and its loss wakeup.
    pub fn browser_device(&self) -> &wgpu::webgpu::GpuDevice {
        self.raw.as_webgpu().expect("WebGPU backend")
    }
    /// Attaches a canvas from a host Lifecycle action; duplicate ids and invalid sizes are refused.
    pub async fn attach(
        &mut self,
        id: SurfaceId,
        target: wgpu::SurfaceTarget<'static>,
        size: Size,
    ) -> Result<(), String> {
        self.surface_edit(id, false)?;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(target)
            .map_err(|e| format!("canvas refused: {e}; fix: provide an unused WebGPU canvas"))?;
        self.configure(&surface, size).await?;
        self.surfaces.insert(id, (surface, size));
        self.table.attach(id);
        Ok(())
    }
    /// Applies a host Lifecycle size action; invalid sizes leave the previous size intact.
    pub async fn resize(&mut self, id: SurfaceId, size: Size) -> Result<(), String> {
        self.surface_edit(id, true)?;
        self.configure(&self.surfaces[&id].0, size).await?;
        self.surfaces.get_mut(&id).expect("attached surface").1 = size;
        Ok(())
    }
    pub(crate) async fn configure(
        &self,
        surface: &wgpu::Surface<'static>,
        size: Size,
    ) -> Result<(), String> {
        let limit = self.raw.limits().max_texture_dimension_2d;
        if size.width == 0 || size.height == 0 || size.width > limit || size.height > limit {
            return Err(
                "canvas size refused; fix: use positive dimensions within device limits".into(),
            );
        }
        let scope = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
        surface.configure(&self.raw, &canvas_config(size));
        if let Some(error) = scope.pop().await {
            return Err(format!(
                "canvas configuration refused: {error}; fix: use an RGBA8 WebGPU canvas"
            ));
        }
        Ok(())
    }
    pub(crate) fn present_surface(
        &mut self,
        id: SurfaceId,
        handle: Handle<Texture>,
    ) -> Presentation {
        let (surface, size) = &self.surfaces[&id];
        let got = surfaces::CanvasGot::of(surface.get_current_texture());
        // The size was accepted when it was configured, so no error scope is needed.
        let reconfigure = || surface.configure(&self.raw, &canvas_config(*size));
        let current = match surfaces::canvas_step(got, reconfigure) {
            surfaces::CanvasStep::Draw(t) => t,
            surfaces::CanvasStep::Skip(presentation, fault) => {
                if let Some(reason) = fault {
                    self.reply(ReplyBody::Fault {
                        command_index: None,
                        reason,
                    });
                }
                return presentation;
            }
        };
        let texture = &self.resources.textures[&handle.index].0;
        let mut encoder = self
            .raw
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_texture(
            texture.as_image_copy(),
            current.texture.as_image_copy(),
            texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        self.queue.present(current);
        Presentation::NotReported
    }
}

/// A canvas's configuration at `size`.
fn canvas_config(size: Size) -> wgpu::SurfaceConfiguration {
    wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
        format: wgpu::TextureFormat::Rgba8Unorm,
        width: size.width,
        height: size.height,
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        alpha_mode: wgpu::CompositeAlphaMode::Opaque,
        view_formats: vec![],
        color_space: wgpu::SurfaceColorSpace::Auto,
    }
}
