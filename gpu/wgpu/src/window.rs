//! A native window as a surface. The device is made on the windows' instance; a
//! presented target is drawn into the window's texture by one blit, because a
//! window's surface offers its platform's formats (an 8-bit BGRA one on macOS)
//! and a target is RGBA8.
use super::*;

/// The instance a host's window surfaces and their device are made on. A device
/// presents only to surfaces of its own instance.
#[derive(Clone)]
pub struct Windows(wgpu::Instance);

/// A window's surface and the instance that made it. It is made on the thread the
/// platform requires (the main thread on macOS, where making it sets the view's
/// layer and the view is an object of the main thread), then moved to the device's
/// thread, and given back to be dropped there before the window.
pub struct WindowSurface {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
}

impl Windows {
    pub fn new() -> Self {
        Windows(wgpu::Instance::new(
            wgpu::InstanceDescriptor::new_without_display_handle(),
        ))
    }

    /// Refuses a window the platform gives no surface for.
    pub fn surface(
        &self,
        window: impl Into<wgpu::SurfaceTarget<'static>>,
    ) -> Result<WindowSurface, String> {
        let surface = self.0.create_surface(window);
        let surface =
            surface.map_err(|e| format!("window refused: {e}; fix: pass an open window"))?;
        let instance = self.0.clone();
        Ok(WindowSurface { instance, surface })
    }
}

impl Default for Windows {
    fn default() -> Self {
        Self::new()
    }
}

/// The adapter a headless device would get, or `None` where the machine has none.
pub async fn find_adapter() -> Option<wgpu::AdapterInfo> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = instance.request_adapter(&Default::default()).await;
    adapter.ok().map(|a| a.get_info())
}

/// What became of the last present to a window, or of a wait for its texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    /// The frame reached the window (a texture is held for it).
    Shown,
    /// Nothing was shown (the window is covered, outdated or slow); draw again.
    Again,
    /// The surface is lost: make a new one from the window and renew it.
    Lost,
    /// The device is lost: recover it, and draw again on the one made.
    Device,
}

/// The 8-bit unorm format the blit is written for, of those a surface offers;
/// refuses a surface with neither.
fn pick(offered: &[wgpu::TextureFormat]) -> Result<wgpu::TextureFormat, String> {
    let wanted = [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8Unorm,
    ];
    wanted.into_iter().find(|f| offered.contains(f)).ok_or_else(|| {
        format!("the window offers no Bgra8Unorm or Rgba8Unorm surface, only {offered:?}; fix: open it on a display with an 8-bit format")
    })
}

/// The presentation mode with the least latency that does not tear: a mailbox
/// where the surface offers one, else first in, first out, which every surface
/// offers. Immediate and relaxed modes tear, and are not used. First in, first
/// out paces its presenter: an acquire waits until a texture leaves the screen
/// at a refresh. A mailbox does not (a surface that grants it more than one
/// frame of latency hands out a texture while one waits to be shown), so its
/// presenter keeps a timer at the display's period ([`WgpuDevice::window_paces`]).
/// That timer paces submission, at most a frame a period; an input that comes
/// just after it starts waits nearly a period to be drawn, where a mailbox
/// submitted to at once would not. When a frame is seen is the compositor's:
/// first in, first out shows each frame submitted at a refresh, in order; a
/// mailbox shows the last one submitted at the next refresh.
fn mode(offered: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    let mailbox = offered.contains(&wgpu::PresentMode::Mailbox);
    [wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox][usize::from(mailbox)]
}

/// Gives back a texture `held`: drops it, then, where the platform reclaims an
/// image only by configuring the surface again (`reclaims`), configures it. A
/// configure while a texture the surface handed out is alive is refused, so the
/// texture is gone first.
fn give_back<T>(
    held: Option<T>,
    reclaims: bool,
    configure: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let had = held.is_some();
    drop(held);
    match had && reclaims {
        true => configure(),
        false => Ok(()),
    }
}

/// The frame latency asked of every window: one frame queued behind the one on
/// screen. The surface clamps it to the least it allows.
const LATENCY: u32 = 1;

/// How a window's surface is configured.
#[derive(Clone, Copy)]
struct Setup {
    format: wgpu::TextureFormat,
    mode: wgpu::PresentMode,
    usage: wgpu::TextureUsages,
}

pub(crate) struct Window {
    pub(crate) surface: wgpu::Surface<'static>,
    setup: Setup,
    blit: wgpu::RenderPipeline,
    presented: Option<(SubmissionId, Presented)>,
    /// A texture acquired ahead of its present, and a readback the next present asks.
    held: Option<wgpu::SurfaceTexture>,
    read: Option<ReadbackId>,
}

const BLIT: &str = "@group(0) @binding(0) var t: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(t, vec2<i32>(p.xy), 0);
}";

type Acquired = Result<wgpu::SurfaceTexture, (Presented, Option<String>)>;

impl WgpuDevice {
    /// A device that presents surface `id` to the window, at `size` in pixels; a
    /// refusal gives the window's surface back, to be dropped where it was made.
    pub async fn for_window(
        window: WindowSurface,
        id: SurfaceId,
        size: Size,
        requested: Capabilities,
    ) -> Result<Self, (String, Box<WindowSurface>)> {
        let instance = window.instance.clone();
        let mut device = match Self::on(instance, Some(&window.surface), requested, false).await {
            Ok(device) => device,
            Err(e) => return Err((e, Box::new(window))),
        };
        if let Err(e) = device.attach(id, Handle::new(0, device.generation()), size) {
            return Err((e, Box::new(window)));
        }
        device.renew(id, window)?;
        Ok(device)
    }

    /// The window's format, presentation mode and frame latency, for a report.
    pub fn window_setup(&self, id: SurfaceId) -> Option<String> {
        let Setup { format, mode, .. } = self.windows.get(&id)?.setup;
        Some(format!(
            "{format:?}, {mode:?}, frame latency {LATENCY} asked (the least the surface allows)"
        ))
    }

    /// The last present to window `id`: the submission that made it and what
    /// became of it. A submission that presented nothing to the window has no
    /// outcome here; nor has a surface with no window (an offscreen target).
    pub fn window_presented(&self, id: SurfaceId) -> Option<(SubmissionId, Presented)> {
        self.windows.get(&id).and_then(|w| w.presented)
    }

    /// Replaces window `id`'s lost surface with one made again from its window,
    /// and gives the old one back to be dropped where it was made; a refusal
    /// gives back the new one.
    pub fn renew(
        &mut self,
        id: SurfaceId,
        window: WindowSurface,
    ) -> Result<Option<WindowSurface>, (String, Box<WindowSurface>)> {
        let setup = self.setup(&window.surface).and_then(|setup| {
            let size = self.surfaces[&id].1;
            self.configure(&window.surface, setup, size).map(|()| setup)
        });
        let setup = match setup {
            Ok(setup) => setup,
            Err(e) => return Err((e, Box::new(window))),
        };
        let window = self.window(window.surface, setup);
        let old = self.windows.insert(id, window);
        Ok(old.map(|w| WindowSurface {
            instance: self.instance.clone(),
            surface: w.surface,
        }))
    }

    /// Takes window `id`'s surface out of the device, to be dropped before the window.
    pub fn take_window(&mut self, id: SurfaceId) -> Option<WindowSurface> {
        let window = self.windows.remove(&id)?;
        let instance = self.instance.clone();
        Some(WindowSurface {
            instance,
            surface: window.surface,
        })
    }

    /// Waits for window `id`'s next texture, as its mode and frame latency allow,
    /// and holds it for the next present, so that a host can wait for the display
    /// before it reads input. Where none comes, says what became of the wait (and
    /// why, where the platform refused it); the present then acquires its own. A
    /// lost device is told as such, of an offscreen target too.
    pub fn acquire_window(&mut self, id: SurfaceId) -> Result<(), (Presented, Option<String>)> {
        if self.device_lost() {
            return Err((Presented::Device, None));
        }
        if self.windows.get(&id).is_some_and(|w| w.held.is_none()) {
            let held = self.acquire(id)?;
            self.windows.get_mut(&id).expect("a window just read").held = Some(held);
        }
        Ok(())
    }

    /// Gives back window `id`'s texture held and not presented, discarding it. On
    /// Metal and GL the discard frees the image at once; on DX12 it is no longer
    /// counted as acquired. Vulkan's swapchain gives an acquired image back only
    /// when presented, so there the surface is configured again to reclaim it.
    pub fn release_window(&mut self, id: SurfaceId) -> Result<(), String> {
        let held = self.windows.get_mut(&id).and_then(|w| w.held.take());
        let vulkan = self.adapter().backend == wgpu::Backend::Vulkan;
        give_back(held, vulkan, || {
            self.configure_window(id, self.surfaces[&id].1)
        })
    }

    /// Whether window `id`'s acquire hands out at most one texture a refresh:
    /// first in, first out does; a mailbox may hand out more.
    pub fn window_paces(&self, id: SurfaceId) -> bool {
        let fifo = |w: &Window| w.setup.mode == wgpu::PresentMode::Fifo;
        self.windows.get(&id).is_some_and(fifo)
    }

    /// Asks the next present to window `id` to read the window's texture back
    /// after its blit, replying `into` (in the surface's format) with its
    /// submission. Refuses a surface whose texture this platform will not copy.
    pub fn read_window(&mut self, id: SurfaceId, into: ReadbackId) -> Result<(), String> {
        let no = || format!("surface {} has no window; fix: read the target", id.0);
        let window = self.windows.get_mut(&id).ok_or_else(no)?;
        let allowed = window.surface.get_capabilities(&self.physical).usages;
        if !allowed.contains(wgpu::TextureUsages::COPY_SRC) {
            return Err(format!(
                "this platform's window texture allows {allowed:?}, not COPY_SRC; fix: compare the target instead"
            ));
        }
        window.read = Some(into);
        if !window.setup.usage.contains(wgpu::TextureUsages::COPY_SRC) {
            window.setup.usage |= wgpu::TextureUsages::COPY_SRC;
            self.configure_window(id, self.surfaces[&id].1)?;
        }
        Ok(())
    }

    /// A seeded fault: the blit reads the target transposed.
    #[doc(hidden)]
    pub fn seed_transposed_blit(&mut self) {
        let source = BLIT.replace("p.xy", "p.yx");
        let ids: Vec<SurfaceId> = self.windows.keys().copied().collect();
        for id in ids {
            let blit = self.blit(&source, self.windows[&id].setup.format);
            self.windows.get_mut(&id).expect("a window").blit = blit;
        }
    }

    fn setup(&self, surface: &wgpu::Surface<'static>) -> Result<Setup, String> {
        let offered = surface.get_capabilities(&self.physical);
        Ok(Setup {
            format: pick(&offered.formats)?,
            mode: mode(&offered.present_modes),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        })
    }

    fn window(&self, surface: wgpu::Surface<'static>, setup: Setup) -> Window {
        let (blit, presented, held, read) = (self.blit(BLIT, setup.format), None, None, None);
        Window {
            surface,
            setup,
            blit,
            presented,
            held,
            read,
        }
    }

    fn blit(&self, source: &str, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        let module = self.raw.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let stage = |entry| (&module, Some(entry), Default::default());
        let (vs, fs) = (stage("vs"), stage("fs"));
        self.raw
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: wgpu::VertexState {
                    module: vs.0,
                    entry_point: vs.1,
                    compilation_options: vs.2,
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: fs.0,
                    entry_point: fs.1,
                    compilation_options: fs.2,
                    targets: &[Some(wgpu::ColorTargetState::from(format))],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
    }

    /// Moves every window of a lost device to `next`, once each is configured on it;
    /// a refusal leaves every window where it was.
    pub(crate) fn hand_windows(&mut self, next: &mut WgpuDevice) -> Result<(), String> {
        let mut setups = vec![];
        for (id, window) in &mut self.windows {
            window.held = None;
            let setup = next.setup(&window.surface)?;
            next.configure(&window.surface, setup, self.surfaces[id].1)?;
            setups.push((*id, setup));
        }
        for (id, setup) in setups {
            let surface = self
                .windows
                .remove(&id)
                .expect("a window just configured")
                .surface;
            let window = next.window(surface, setup);
            next.windows.insert(id, window);
        }
        Ok(())
    }

    /// A surface the adapter of a recovered device must present to.
    pub(crate) fn a_window(&self) -> Option<&wgpu::Surface<'static>> {
        self.windows.values().next().map(|w| &w.surface)
    }

    /// Configures a surface in its mode and at the latency asked: a visible
    /// window's acquire then waits until the frame before the last is replaced
    /// on screen, which paces its presenter.
    fn configure(
        &self,
        surface: &wgpu::Surface<'static>,
        setup: Setup,
        size: Size,
    ) -> Result<(), String> {
        let scope = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
        surface.configure(
            &self.raw,
            &wgpu::SurfaceConfiguration {
                usage: setup.usage,
                format: setup.format,
                width: size.width,
                height: size.height,
                present_mode: setup.mode,
                desired_maximum_frame_latency: LATENCY,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                view_formats: vec![],
                color_space: wgpu::SurfaceColorSpace::Auto,
            },
        );
        let mut error = Box::pin(scope.pop());
        match error.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(None) => Ok(()),
            Poll::Ready(Some(e)) => Err(format!(
                "window configuration refused: {e}; fix: use a size within device limits"
            )),
            Poll::Pending => Err("window configuration pending; fix: run natively".into()),
        }
    }

    /// Configures window `id` at `size`, giving back a texture it holds first.
    pub(crate) fn configure_window(&mut self, id: SurfaceId, size: Size) -> Result<(), String> {
        let Some(window) = self.windows.get_mut(&id) else {
            return Ok(());
        };
        window.held = None;
        let window = &self.windows[&id];
        self.configure(&window.surface, window.setup, size)
    }

    /// Window `id`'s next texture, or what a present without one comes to: an
    /// outdated surface is configured again and this frame is not shown; a lost
    /// one is renewed by the host.
    fn acquire(&self, id: SurfaceId) -> Acquired {
        use wgpu::CurrentSurfaceTexture as Got;
        let window = &self.windows[&id];
        match window.surface.get_current_texture() {
            Got::Success(t) | Got::Suboptimal(t) => Ok(t),
            Got::Outdated => {
                let _ = self.configure(&window.surface, window.setup, self.surfaces[&id].1);
                Err((Presented::Again, None))
            }
            Got::Timeout | Got::Occluded => Err((Presented::Again, None)),
            Got::Lost => Err((Presented::Lost, None)),
            _ if self.device_lost() => Err((Presented::Device, None)),
            error => Err((Presented::Again, Some(format!("{error:?}")))),
        }
    }

    /// Whether the device is lost, told by a check or by the platform; the
    /// platform's notice waits in the replies until the next poll.
    fn device_lost(&self) -> bool {
        self.lost || self.loss_signal.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Draws `handle` into the window's texture, held or acquired now, and records
    /// what became of it; reads the texture back first when asked.
    pub(crate) fn present_window(&mut self, id: SurfaceId, handle: Handle<Texture>) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let current = match window.held.take() {
            Some(texture) => Ok(texture),
            None => self.acquire(id),
        };
        let window = self.windows.get_mut(&id).expect("a window just read");
        let outcome = current.as_ref().map_or_else(|e| e.0, |_| Presented::Shown);
        window.presented = Some((self.current, outcome));
        let current = match current {
            Ok(current) => current,
            Err((_, error)) => {
                if let Some(error) = error {
                    self.reply(ReplyBody::Fault {
                        command_index: None,
                        reason: format!("window acquire: {error}; fix: recover the device"),
                    });
                }
                return;
            }
        };
        let window = &self.windows[&id];
        let source = &self.resources.textures[&handle.index].0;
        let view = source.create_view(&Default::default());
        let group = self.raw.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &window.blit.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        let out = current.texture.create_view(&Default::default());
        let mut encoder = self
            .raw
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &out,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(&window.blit);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        let bgra = window.setup.format == wgpu::TextureFormat::Bgra8Unorm;
        if let Some(into) = self.windows.get_mut(&id).and_then(|w| w.read.take()) {
            let desc = TextureDesc {
                size: self.surfaces[&id].1,
                format: [Format::Rgba8Unorm, Format::Bgra8Unorm][usize::from(bgra)],
                samples: SampleCount::One,
                usage: TextureUsage::COPY_SRC,
                layers: 0,
            };
            self.copy_out(&current.texture, &desc, into, 0);
        }
        self.queue.present(current);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use wgpu::TextureFormat as F;

    type Pick = fn(&[F]) -> Result<F, String>;

    /// A window's format is an 8-bit unorm one whatever the order offered, and a
    /// surface with none is refused by name.
    fn check(pick: Pick) -> Result<(), String> {
        let offered = [
            F::Rgba16Float,
            F::Bgra8UnormSrgb,
            F::Bgra8Unorm,
            F::Rgba8Unorm,
        ];
        let got = pick(&offered)?;
        if got != F::Bgra8Unorm {
            return Err(format!("picked {got:?} of {offered:?}"));
        }
        match pick(&[F::Rgba16Float, F::Rgb10a2Unorm]) {
            Err(e) if e.contains("no Bgra8Unorm or Rgba8Unorm") => Ok(()),
            other => Err(format!(
                "a surface with no 8-bit unorm format gave {other:?}"
            )),
        }
    }

    type Mode = fn(&[wgpu::PresentMode]) -> wgpu::PresentMode;

    /// A window presents by mailbox where offered, else first in, first out, and
    /// never by a mode that tears, whatever the order offered.
    fn modes(mode: Mode) -> Result<(), String> {
        use wgpu::PresentMode as P;
        let cases: [(&[P], P); 4] = [
            (&[P::Fifo, P::Immediate, P::Mailbox], P::Mailbox),
            (&[P::Immediate, P::Fifo], P::Fifo),
            (&[P::FifoRelaxed, P::Fifo], P::Fifo),
            (&[P::Fifo], P::Fifo),
        ];
        for (offered, want) in cases {
            let got = mode(offered);
            if got != want {
                return Err(format!("offered {offered:?}, chose {got:?}, not {want:?}"));
            }
        }
        Ok(())
    }

    #[test]
    fn a_window_presents_with_the_least_latency_that_does_not_tear() {
        modes(super::mode).unwrap();
    }

    #[test]
    fn seeded_the_first_mode_offered_is_refused() {
        let error = modes(|offered| offered[0]).expect_err("the seeded failure was not refused");
        assert!(
            error.contains("chose"),
            "refused for another reason: {error}"
        );
    }

    type GiveBack =
        fn(Option<Rc<()>>, bool, &mut dyn FnMut() -> Result<(), String>) -> Result<(), String>;

    /// A texture held and not presented is given back before the surface is
    /// configured again. The double is a swapchain that reclaims an image only by
    /// a configure (as Vulkan's does) and, as the GPU library does, refuses a
    /// configure while a texture it handed out is alive; it counts its configures.
    fn gives_back(give_back: GiveBack) -> Result<(), String> {
        let swapchain = Rc::new(());
        let configures = Cell::new(0);
        let mut configure = || {
            if Rc::strong_count(&swapchain) > 1 {
                return Err("configure refused: an output texture is alive".to_string());
            }
            configures.set(configures.get() + 1);
            Ok(())
        };
        for (held, reclaims, want) in [(true, true, 1), (false, true, 0), (true, false, 0)] {
            let texture = held.then(|| swapchain.clone());
            configures.set(0);
            give_back(texture, reclaims, &mut configure)?;
            if (configures.get(), Rc::strong_count(&swapchain)) != (want, 1) {
                return Err(format!(
                    "held {held}, reclaims {reclaims}: {} configures, {} textures alive",
                    configures.get(),
                    Rc::strong_count(&swapchain) - 1
                ));
            }
        }
        Ok(())
    }

    #[test]
    fn a_texture_given_back_is_gone_before_the_surface_is_configured_again() {
        gives_back(|held, reclaims, configure| super::give_back(held, reclaims, configure))
            .unwrap();
    }

    #[test]
    fn seeded_a_configure_before_the_texture_is_dropped_is_refused() {
        let seeded: GiveBack = |held, reclaims, configure| {
            let configured = match held.is_some() && reclaims {
                true => configure(),
                false => Ok(()),
            };
            drop(held);
            configured
        };
        let error = gives_back(seeded).expect_err("the seeded failure was not refused");
        assert!(
            error.contains("an output texture is alive"),
            "refused for another reason: {error}"
        );
    }

    #[test]
    fn a_window_takes_an_8_bit_unorm_format_or_is_refused_by_name() {
        check(super::pick).unwrap();
    }

    #[test]
    fn seeded_the_first_format_that_is_not_srgb_is_refused() {
        let first: Pick = |offered| {
            offered
                .iter()
                .copied()
                .find(|f| !f.is_srgb())
                .ok_or_else(String::new)
        };
        let error = check(first).expect_err("the seeded failure was not refused");
        assert!(
            error.contains("picked Rgba16Float"),
            "refused for another reason: {error}"
        );
    }
}
