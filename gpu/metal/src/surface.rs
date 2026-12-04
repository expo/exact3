//! Host-owned layer configuration and late drawable acquisition (LLP 1187 D4.2).
use super::*;
use objc2_core_foundation::CGSize;
use objc2_core_graphics::CGColorSpace;
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug)]
pub struct MetalSurfaceConfig {
    pub width: u32,
    pub height: u32,
    pub format: Format,
    pub allows_next_drawable_timeout: bool,
}

#[derive(Default)]
pub(super) enum NextDrawable {
    #[default]
    NextFromLayer,
    DisplayLink(Option<Obj<dyn CAMetalDrawable>>),
    Paced(pacing::Pending),
}
pub struct MetalSurface {
    config: MetalSurfaceConfig,
    mismatches: u8,
    visible: bool,
    pub(super) window_size: Option<window::WindowSize>,
    pub(super) last_present: Option<u64>,
    pub(super) source: NextDrawable,
    pub(super) snapshot: Option<Obj<dyn MTLTexture>>,
    first_picture_presented: Arc<AtomicBool>,
    pub(super) pacing: pacing::Paced,
    pub(super) presentations: Option<Presentations>,
    /// The token on the layer that keeps any other attachment off it.
    claim: Option<pacing::Claim>,
    /// The readback the next present takes of its drawable.
    pub(super) read: Option<ReadbackId>,
    /// A drawable held across a resize is presented, whatever its extent.
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    pub(super) stale: bool,
    // Dropped last: a supplied drawable and the pacing slot each retain their layer.
    pub(super) layer: ffi::Layer,
}
pub(super) type Presentations = Arc<std::sync::Mutex<VecDeque<pacing::Presented>>>;

type SurfaceDrawable = (Obj<dyn CAMetalDrawable>, Obj<dyn MTLTexture>);

impl MetalSurface {
    /// The layer's own `nextDrawable` is called only when no link holds the layer.
    fn next_drawable(&self) -> Option<Obj<dyn CAMetalDrawable>> {
        if let pacing::Paced::Frames(followed) = &self.pacing {
            // The update its frame's wait took, and no other drawable.
            return followed.take([self.config.width, self.config.height]);
        }
        match &self.source {
            NextDrawable::NextFromLayer if self.pacing.layer_free() => self.layer.next_drawable(),
            NextDrawable::NextFromLayer => None,
            NextDrawable::DisplayLink(update) => update.clone(),
            NextDrawable::Paced(pending) => Some(pending.drawable.0.clone()),
        }
    }
    pub(super) fn visible(&self) -> bool {
        self.visible && self.config.width.min(self.config.height) != 0
    }
    pub(super) fn drawable_known_missing(&self) -> bool {
        if let pacing::Paced::Frames(followed) = &self.pacing {
            return !self.visible() || !followed.holds();
        }
        !self.visible()
            || match self.source {
                NextDrawable::NextFromLayer => !self.pacing.layer_free(),
                NextDrawable::DisplayLink(ref update) => update.is_none(),
                NextDrawable::Paced(_) => false,
            }
    }
    /// What another path than a follow has of this surface: a frame executor's
    /// source, a link, or a drawable acquired for its next present.
    pub(super) fn older(&self) -> Option<frames::Older> {
        use NextDrawable::{DisplayLink, NextFromLayer};
        match (&self.pacing, &self.source) {
            (pacing::Paced::Frames(_), _) => Some(frames::Older::Followed),
            (pacing::Paced::Off(_), NextFromLayer | DisplayLink(None)) => None,
            (pacing::Paced::Off(_), _) => Some(frames::Older::Holding),
            _ => Some(frames::Older::Paced),
        }
    }
    pub(super) fn check_size(&self) -> Result<(), String> {
        if let Some(request) = &self.window_size {
            return request.check();
        }
        if let Some(raw) = self.layer.raw()
            && ffi::native("read drawable size", || raw.drawableSize())?
                != CGSize::new(self.config.width.into(), self.config.height.into())
        {
            return Err("drawableSize changed outside the executor; fix: disable automatic drawable resizing and reattach the layer".into());
        }
        Ok(())
    }
    /// After a frame: the next one takes the layer's `nextDrawable` only once
    /// no link holds the layer.
    pub(super) fn submitted(&mut self) {
        let _ = self.settle();
        self.read = None;
        self.source = match self.pacing {
            pacing::Paced::Link(_) => NextDrawable::DisplayLink(None),
            _ => NextDrawable::NextFromLayer,
        };
    }
    /// Presents through `nextDrawable`, waiting at most the layer's timeout.
    pub(super) fn fall_back(&mut self, reason: &'static str) -> Result<(), String> {
        self.pacing = pacing::Paced::Off(reason);
        self.enable_timeout()
    }
    fn enable_timeout(&mut self) -> Result<(), String> {
        // Only an unhosted layer can have a frame-thread-owned, disabled timeout.
        if let Some(raw) = self.layer.raw()
            && !self.config.allows_next_drawable_timeout
        {
            layer_change(
                "enable the layer's timeout",
                || raw.setAllowsNextDrawableTimeout(true),
                || raw.setAllowsNextDrawableTimeout(false),
            )?;
            self.config.allows_next_drawable_timeout = true;
        }
        Ok(())
    }
    /// A stopped link that has let go of the layer leaves it on `nextDrawable`;
    /// one that could not is reported, and the layer acquires nothing more.
    pub(super) fn settle(&mut self) -> Result<(), String> {
        let pacing::Paced::Stopping(pacer, reason) = &mut self.pacing else {
            return Ok(());
        };
        let reason = *reason;
        match pacer.detached() {
            None => Ok(()),
            Some(Ok(())) => self.fall_back(reason),
            Some(Err(failure)) => {
                self.pacing = pacing::Paced::Undetached(failure.clone());
                Err(failure)
            }
        }
    }
    /// Stops a running link. The frame that follows presents nothing, and the
    /// layer returns to `nextDrawable` once the link reports it let go.
    pub(super) fn stop_link(&mut self, reason: &'static str) -> Result<(), String> {
        if let pacing::Paced::Link(_) = self.pacing {
            let pacing::Paced::Link(pacer) =
                std::mem::replace(&mut self.pacing, pacing::Paced::Off(reason))
            else {
                unreachable!()
            };
            pacer.stop();
            self.pacing = pacing::Paced::Stopping(pacer, reason);
            self.source = NextDrawable::DisplayLink(None);
            // Once the link lets go, the layer's nextDrawable waits at most its timeout.
            self.enable_timeout()?;
        }
        if let pacing::Paced::Stopping(pacer, _) = &mut self.pacing {
            #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
            if pacer.seed() == pacing_tests::PacingSeed::Unjoined {
                return Ok(());
            }
            pacer.wait_detached(STOP_WAIT);
        }
        self.settle()
    }
    pub(super) fn format(&self) -> Format {
        self.config.format
    }
    pub fn first_picture_presented(&self) -> bool {
        self.first_picture_presented.load(Ordering::Acquire)
    }
    pub(super) fn acquire(&mut self) -> Result<Option<SurfaceDrawable>, String> {
        let Some(drawable) = self.next_drawable() else {
            return Ok(None);
        };
        let texture =
            ffi::drawable_texture(&drawable).ok_or("Metal drawable texture unavailable")?;
        let layer = ffi::drawable_layer(&drawable).ok_or("Metal drawable layer unavailable")?;
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        let any_extent = self.stale;
        #[cfg(not(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions)))]
        let any_extent = false;
        // A host update may still carry a drawable from before a resize or reattachment.
        if layer != self.layer.pointer() {
            return Ok(None);
        }
        let (width, height) = (texture.width(), texture.height());
        if !any_extent
            && (width, height) != (self.config.width as usize, self.config.height as usize)
        {
            if self.layer.hosted() {
                if let pacing::Paced::Link(pacer) = &self.pacing
                    && let NextDrawable::Paced(pending) =
                        std::mem::replace(&mut self.source, NextDrawable::DisplayLink(None))
                {
                    pacer.shared.put_back(pending, true);
                }
                self.mismatches = self.mismatches.saturating_add(1);
                if self.mismatches > STALE_EXTENTS {
                    self.submitted();
                    let refusal = frames::Refusal::Unfit {
                        extent: [width, height],
                        frame: [self.config.width, self.config.height],
                    };
                    return Err(refusal.to_string());
                }
            }
            return Ok(None);
        }
        self.mismatches = 0;
        if texture.pixelFormat() != pixel_format(self.config.format)
            || texture.textureType() != MTLTextureType::Type2D
            || texture.sampleCount() != 1
            || texture.isFramebufferOnly()
        {
            return Ok(None);
        }
        Ok(Some((drawable, texture)))
    }
    pub(super) fn present(
        &self,
        cmd: &ProtocolObject<dyn MTLCommandBuffer>,
        drawable: &ProtocolObject<dyn CAMetalDrawable>,
        submission: SubmissionId,
        ticket: Option<impl Fn(Option<f64>) + Send + Sync + 'static>,
    ) {
        let drawable = ProtocolObject::from_ref(drawable);
        if !self.first_picture_presented() {
            ffi::on_presented(cmd, drawable, self.first_picture_presented.clone());
        }
        if ticket.is_some() || self.presentations.is_some() {
            let log = self.presentations.clone();
            ffi::record_presented(drawable, move |shown| {
                if let Some(ticket) = &ticket {
                    ticket(shown.as_ref().ok().map(|(_, at)| *at));
                }
                if let Some(log) = &log {
                    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
                    if log.len() == pacing::INSTRUMENT_FRAMES {
                        log.pop_front();
                    }
                    log.push_back(pacing::Presented { submission, shown });
                }
            });
        }
        cmd.presentDrawable(drawable);
    }
}
/// Drawables in a row of an extent other than the frame's that are no fault:
/// the three-drawable pool and one handoff catch up with a resize.
pub(super) const STALE_EXTENTS: u8 = 4;

/// How long a stop waits for the link to report that it let go of the layer.
/// A link still waiting for its first update finishes its bounded grace period asynchronously.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

impl Drop for MetalSurface {
    /// Stops the link and releases the layer for another attachment once no
    /// link holds it: here, or on the pacing thread after its link lets go.
    /// A layer whose link could not be detached stays claimed.
    fn drop(&mut self) {
        self.window_size.take();
        let _ = self.stop_link("the layer was detached");
        let Some(claim) = self.claim.take() else {
            return;
        };
        let free = match &self.pacing {
            pacing::Paced::Off(_) => Some(claim),
            // The executor's link is invalidated in this call, on this thread:
            // the layer is free once it returns, and stays claimed if it fails.
            pacing::Paced::Frames(followed) => followed.end().ok().map(|()| claim),
            pacing::Paced::Stopping(pacer, _) => match pacer.orphan(claim) {
                Some((claim, true)) => Some(claim),
                _ => None,
            },
            _ => None,
        };
        if let Some(claim) = free {
            let _ = self.layer.release_claim(&claim);
        }
    }
}

struct DrawableSettings {
    format: MTLPixelFormat,
    colorspace: Option<Retained<CGColorSpace>>,
    framebuffer_only: bool,
    timeout: bool,
}

impl DrawableSettings {
    fn new(format: Format, srgb: bool, timeout: bool) -> Result<Self, String> {
        let colorspace = if srgb {
            Some(
                ffi::srgb_space()
                    .ok_or("sRGB color space unavailable")?
                    .into(),
            )
        } else {
            None
        };
        Ok(Self {
            format: pixel_format(format),
            colorspace,
            framebuffer_only: false,
            timeout,
        })
    }
    fn read(layer: &CAMetalLayer) -> Self {
        Self {
            format: layer.pixelFormat(),
            colorspace: layer.colorspace(),
            framebuffer_only: layer.framebufferOnly(),
            timeout: layer.allowsNextDrawableTimeout(),
        }
    }
    // Main owns these settings on a view's layer. The frame thread owns them on a raw layer.
    fn apply(&self, layer: &CAMetalLayer) {
        layer.setPixelFormat(self.format);
        layer.setColorspace(self.colorspace.as_deref());
        layer.setFramebufferOnly(self.framebuffer_only);
        layer.setAllowsNextDrawableTimeout(self.timeout);
    }
}

pub(super) fn configure_view_layer(
    layer: &CAMetalLayer,
    _: objc2::MainThreadMarker,
    device: &ProtocolObject<dyn MTLDevice>,
) -> Result<(), String> {
    let settings = DrawableSettings::new(WINDOW_FORMAT, true, true)?;
    let claim = ffi::native("claim layer for configuration", || ffi::claim_layer(layer))??;
    let result = ffi::native("read layer settings", || {
        (
            DrawableSettings::read(layer),
            layer.maximumDrawableCount(),
            layer.device(),
        )
    })
    .and_then(|(before, count, previous_device)| {
        layer_change(
            "configure view layer",
            || {
                // Main sets the three-drawable pool before handing the layer to the frame thread.
                layer.setMaximumDrawableCount(3);
                settings.apply(layer);
                layer.setDevice(Some(device));
            },
            || {
                layer.setDevice(previous_device.as_deref());
                before.apply(layer);
                layer.setMaximumDrawableCount(count);
            },
        )
    });
    ffi::native("release layer", || ffi::release_layer(layer, &claim))?;
    result
}

fn layer_change(
    operation: &str,
    apply: impl FnOnce(),
    rollback: impl FnOnce(),
) -> Result<(), String> {
    ffi::native(operation, apply).map_err(|reason| match ffi::native("restore layer", rollback) {
        Ok(()) => reason,
        Err(restore) => format!("{reason}; {restore}; fix: replace the layer"),
    })
}

pub(super) fn size_view_layer(
    layer: &ffi::Layer,
    pixels: [u32; 2],
    main: objc2::MainThreadMarker,
) -> Result<(), String> {
    if pixels.contains(&0) {
        return Ok(());
    }
    set_pixel_size(layer.on_main(main), pixels)
}

fn set_pixel_size(layer: &CAMetalLayer, [width, height]: [u32; 2]) -> Result<(), String> {
    let before = ffi::native("read drawable size", || layer.drawableSize())?;
    let size = CGSize::new(width.into(), height.into());
    if before == size {
        return Ok(());
    }
    layer_change(
        "resize layer",
        || layer.setDrawableSize(size),
        || layer.setDrawableSize(before),
    )
}

fn configure_raw_layer(
    layer: &CAMetalLayer,
    device: &ProtocolObject<dyn MTLDevice>,
    config: MetalSurfaceConfig,
) -> Result<(), String> {
    let settings = DrawableSettings::new(
        config.format,
        config.format == Format::Bgra8UnormSrgb,
        config.allows_next_drawable_timeout,
    )?;
    let (previous, extent, before) = ffi::native("prepare layer", || {
        (
            layer.device(),
            layer.drawableSize(),
            DrawableSettings::read(layer),
        )
    })?;
    layer_change(
        "attach layer",
        || {
            layer.setDevice(Some(device));
            layer.setDrawableSize(CGSize::new(config.width.into(), config.height.into()));
            settings.apply(layer);
        },
        || {
            before.apply(layer);
            layer.setDrawableSize(extent);
            layer.setDevice(previous.as_deref());
        },
    )
}

impl MetalDevice {
    pub fn metal_surface(&self, surface: SurfaceId) -> Option<&MetalSurface> {
        self.layers.get(&surface)
    }
    /// Configures a raw layer whose drawable settings belong exclusively to this thread.
    /// Use `attach_host_layer` for a view's backing layer.
    pub fn attach_metal_layer(
        &mut self,
        surface: SurfaceId,
        layer: Retained<CAMetalLayer>,
        config: MetalSurfaceConfig,
    ) -> Result<(), String> {
        self.attach_layer(surface, ffi::Layer::new(layer, false), config, true)
    }
    pub(super) fn attach_layer(
        &mut self,
        surface: SurfaceId,
        layer: ffi::Layer,
        config: MetalSurfaceConfig,
        visible: bool,
    ) -> Result<(), String> {
        if self.layers.contains_key(&surface) {
            return Err("Metal layer already attached; fix: detach before attaching".into());
        }
        self.check_extent(config.width, config.height, layer.hosted())?;
        if !matches!(
            config.format,
            Format::Bgra8Unorm | Format::Bgra8UnormSrgb | Format::Rgba16Float
        ) {
            return Err(
                "unsupported layer format; fix: render into a BGRA8 or RGBA16Float target".into(),
            );
        }
        let claim = layer.claim()?;
        if let Some(raw) = layer.raw() {
            configure_raw_layer(raw, &self.raw, config).inspect_err(|_| {
                let _ = layer.release_claim(&claim);
            })?;
        }
        self.layers.insert(
            surface,
            MetalSurface {
                layer,
                config,
                visible,
                mismatches: 0,
                window_size: None,
                last_present: None,
                source: Default::default(),
                snapshot: None,
                first_picture_presented: Default::default(),
                pacing: pacing::Paced::Off("not paced; fix: call pace_metal_layer"),
                presentations: None,
                claim: Some(claim),
                read: None,
                #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
                stale: false,
            },
        );
        self.table.attach(surface);
        Ok(())
    }
    pub(super) fn check_extent(&self, width: u32, height: u32, hosted: bool) -> Result<(), String> {
        if (!hosted && width.min(height) == 0) || width.max(height) > self.max_dimension {
            Err("invalid drawable extent; fix: supply supported nonzero dimensions".into())
        } else {
            Ok(())
        }
    }
    /// Applies the host's Hide or Show value on the frame thread before taking its next frame.
    pub fn set_surface_visible(&mut self, surface: SurfaceId, visible: bool) -> Result<(), String> {
        let s = self.layers.get_mut(&surface).ok_or(
            "Metal layer is not attached; fix: supply current visibility when attaching the layer",
        )?;
        s.visible = visible;
        Ok(())
    }
    /// Set the expected texture extent in pixels. A zero side suspends acquisition.
    pub fn resize_metal_layer(
        &mut self,
        surface: SurfaceId,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        self.check_extent(
            width,
            height,
            self.layers.get(&surface).is_some_and(|s| s.layer.hosted()),
        )?;
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        let keeps = self.seed == tests::Seed::PresentsStale;
        let s = self
            .layers
            .get_mut(&surface)
            .ok_or("Metal layer is not attached")?;
        let hosted_extent = s.layer.hosted().then_some([width, height]);
        let keep_held = match (&s.source, hosted_extent) {
            (NextDrawable::Paced(pending), Some(pixels)) => pending.matches(pixels)?,
            _ => false,
        };
        if let Some(raw) = s.layer.raw() {
            s.check_size()?;
            set_pixel_size(raw, [width, height])?;
        }
        if let Some(pacer) = s.pacing.pacer() {
            pacer.shared.retire(hosted_extent)?;
        }
        if let pacing::Paced::Frames(followed) = &s.pacing {
            followed.resized();
        }
        if s.window_size.is_some() {
            s.window_size = Some(window::WindowSize::request(&s.layer, [width, height])?);
        }
        if (s.config.width, s.config.height) != (width, height) {
            s.mismatches = 0;
        }
        s.config.width = width;
        s.config.height = height;
        let held = std::mem::take(&mut s.source);
        s.submitted();
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        let keep_held = {
            s.stale = keeps;
            keep_held || keeps
        };
        if keep_held {
            s.source = held;
        }
        s.snapshot = None;
        Ok(())
    }
    /// Supply the next drawable of a host's own display link, on the GPU
    /// thread. A missing drawable skips one present. Refused while the
    /// executor's link holds the layer.
    pub fn supply_next_drawable(
        &mut self,
        surface: SurfaceId,
        drawable: impl Into<Option<Obj<dyn CAMetalDrawable>>>,
    ) -> Result<(), String> {
        let s = self
            .layers
            .get_mut(&surface)
            .ok_or("Metal layer is not attached")?;
        s.pacing.unfollowed(surface)?;
        if !matches!(s.pacing, pacing::Paced::Off(_)) {
            return Err("Metal layer is paced by the executor's display link; fix: present the drawable next_display_update hands the frame".into());
        }
        s.source = NextDrawable::DisplayLink(drawable.into());
        Ok(())
    }
    pub(super) fn check_present_texture(
        &self,
        surface: SurfaceId,
        texture: Handle<Texture>,
        created: &BTreeMap<u32, &TextureDesc>,
    ) -> Result<(), String> {
        let Some(layer) = self.layers.get(&surface) else {
            return Ok(());
        };
        layer.check_size()?;
        let desc = created
            .get(&texture.index)
            .copied()
            .or_else(
                || match self.resources.get(&(Kind::Texture as u32, texture.index)) {
                    Some(Object::Texture(t)) => Some(&t.desc),
                    _ => None,
                },
            )
            .ok_or("unknown present texture; fix: create it before presenting")?;
        // An RGBA8 picture reaches a BGRA8 layer by the conversion.
        let converted = desc.format == Format::Rgba8Unorm
            && layer.config.format == Format::Bgra8Unorm
            && self.conversion.is_some();
        if layer.layer.hosted() && layer.config.width.min(layer.config.height) == 0 {
            return Ok(());
        }
        if desc.size.width != layer.config.width
            || desc.size.height != layer.config.height
            || (desc.format != layer.config.format && !converted)
        {
            return Err(
                "present texture differs from layer; fix: match drawable extent and format".into(),
            );
        }
        Ok(())
    }
}
