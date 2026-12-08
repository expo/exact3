use super::*;
#[cfg(target_arch = "wasm32")]
pub(crate) type Target = wgpu::Surface<'static>;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type Target = Handle<Texture>;
impl WgpuDevice {
    /// Host calls follow Lifecycle actions; a staged submission must finish first.
    pub(crate) fn surface_edit(&self, id: SurfaceId, attached: bool) -> Result<(), String> {
        if self.staged.is_some() || !self.waiting.is_empty() {
            return Err(
                "surface busy; fix: poll staged submissions before changing attachments".into(),
            );
        }
        if self.surfaces.contains_key(&id) != attached {
            return Err(format!(
                "surface {} {}; fix: {}",
                id.0,
                if attached {
                    "is not attached"
                } else {
                    "is already attached"
                },
                if attached {
                    "attach it first"
                } else {
                    "detach it first"
                }
            ));
        }
        Ok(())
    }
    /// Detaches a host target. A host drives this from Lifecycle; no lifecycle driver is installed.
    pub fn detach(&mut self, surface: SurfaceId) -> Result<(), String> {
        self.surface_edit(surface, true)?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.windows.remove(&surface);
            self.window_colors.remove(&surface);
            self.window_latencies.remove(&surface);
        }
        self.surfaces.remove(&surface);
        self.table.detach(surface);
        Ok(())
    }
    /// Attaches an offscreen texture receipt; a host drives this from Lifecycle actions.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn attach(
        &mut self,
        surface: SurfaceId,
        target: Handle<Texture>,
        size: Size,
    ) -> Result<(), String> {
        self.surface_edit(surface, false)?;
        self.surfaces.insert(surface, (target, size));
        self.table.attach(surface);
        Ok(())
    }
    /// Changes the offscreen extent from a Lifecycle size action; refuses detached ids.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn resize(&mut self, surface: SurfaceId, size: Size) -> Result<(), String> {
        self.surface_edit(surface, true)?;
        self.configure_window(surface, size)?;
        self.surfaces.get_mut(&surface).expect("attached surface").1 = size;
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn present_surface(
        &mut self,
        surface: SurfaceId,
        texture: Handle<Texture>,
    ) -> Presentation {
        self.surfaces
            .get_mut(&surface)
            .expect("validated surface")
            .0 = texture;
        self.present_window(surface, texture)
    }
}

/// A canvas's acquire answer over its texture type, so its step runs without a canvas.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug)]
pub(crate) enum CanvasGot<T> {
    Success(T),
    Suboptimal(T),
    Outdated,
    /// Any other answer, by name.
    Other(String),
}

#[cfg(any(target_arch = "wasm32", test))]
impl CanvasGot<wgpu::SurfaceTexture> {
    pub(crate) fn of(got: wgpu::CurrentSurfaceTexture) -> Self {
        use wgpu::CurrentSurfaceTexture as Got;
        match got {
            Got::Success(t) => Self::Success(t),
            Got::Suboptimal(t) => Self::Suboptimal(t),
            Got::Outdated => Self::Outdated,
            other => Self::Other(format!("{other:?}")),
        }
    }
}

/// What a canvas present does next.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug)]
pub(crate) enum CanvasStep<T> {
    /// Draw into the texture and present it.
    Draw(T),
    /// Skip the frame, reporting the fault if there is one.
    Skip(Presentation, Option<String>),
}

/// A canvas present's acquire step. A current or suboptimal texture is drawn into, as a
/// window's is; an outdated canvas is configured again by `reconfigure` and the frame is
/// skipped; anything else is a fault and skips the frame. Only an outdated canvas is
/// configured again.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn canvas_step<T>(got: CanvasGot<T>, reconfigure: impl FnOnce()) -> CanvasStep<T> {
    match got {
        CanvasGot::Success(t) | CanvasGot::Suboptimal(t) => CanvasStep::Draw(t),
        CanvasGot::Outdated => {
            reconfigure();
            CanvasStep::Skip(Presentation::PresentSkipped, None)
        }
        CanvasGot::Other(name) => CanvasStep::Skip(
            Presentation::PresentSkipped,
            Some(format!(
                "canvas acquire: {name}; fix: recover or resize the canvas"
            )),
        ),
    }
}

#[cfg(test)]
#[path = "surfaces_tests.rs"]
mod tests;
