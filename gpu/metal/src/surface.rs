//! Host-owned layer configuration and late drawable acquisition (LLP 1187 D4.2).
use super::*;
use objc2_core_foundation::CGSize;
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
enum NextDrawable {
    #[default]
    NextFromLayer,
    DisplayLink(Option<Obj<dyn CAMetalDrawable>>),
}
pub(super) trait DrawableSource {
    fn next_drawable(&mut self) -> Option<Obj<dyn CAMetalDrawable>>;
}

pub struct MetalSurface {
    layer: Retained<CAMetalLayer>,
    config: MetalSurfaceConfig,
    source: NextDrawable,
    first_picture_presented: Arc<AtomicBool>,
}

impl DrawableSource for MetalSurface {
    fn next_drawable(&mut self) -> Option<Obj<dyn CAMetalDrawable>> {
        match std::mem::take(&mut self.source) {
            NextDrawable::NextFromLayer => self.layer.nextDrawable(),
            NextDrawable::DisplayLink(update) => update,
        }
    }
}

impl MetalSurface {
    pub fn first_picture_presented(&self) -> bool {
        self.first_picture_presented.load(Ordering::Acquire)
    }
    pub(super) fn acquire(&mut self) -> Option<(Obj<dyn CAMetalDrawable>, Obj<dyn MTLTexture>)> {
        let drawable = self.next_drawable()?;
        let texture = drawable.texture();
        // A host update may still carry a drawable from before a resize or reattachment.
        if !std::ptr::eq(&*drawable.layer(), &*self.layer)
            || texture.width() != self.config.width as usize
            || texture.height() != self.config.height as usize
            || texture.pixelFormat() != pixel_format(self.config.format)
            || texture.textureType() != MTLTextureType::Type2D
            || texture.sampleCount() != 1
            || texture.isFramebufferOnly()
        {
            return None;
        }
        Some((drawable, texture))
    }
    pub(super) fn present(
        &self,
        cmd: &ProtocolObject<dyn MTLCommandBuffer>,
        drawable: &ProtocolObject<dyn CAMetalDrawable>,
    ) {
        let drawable = ProtocolObject::from_ref(drawable);
        if !self.first_picture_presented() {
            ffi::on_presented(drawable, self.first_picture_presented.clone());
        }
        cmd.presentDrawable(drawable);
    }
}
impl MetalDevice {
    pub fn metal_surface(&self, surface: SurfaceId) -> Option<&MetalSurface> {
        self.layers.get(&surface)
    }
    /// QuartzCore's 8-bit drawable formats are BGRA. The producer must render the matching format.
    pub fn attach_metal_layer(
        &mut self,
        surface: SurfaceId,
        layer: Retained<CAMetalLayer>,
        config: MetalSurfaceConfig,
    ) -> Result<(), String> {
        if self.layers.contains_key(&surface)
            || self
                .layers
                .values()
                .any(|s| std::ptr::eq(&*s.layer, &*layer))
        {
            return Err("Metal layer already attached; fix: detach before attaching".into());
        }
        self.check_extent(config.width, config.height)?;
        if !matches!(
            config.format,
            Format::Bgra8Unorm | Format::Bgra8UnormSrgb | Format::Rgba16Float
        ) {
            return Err(
                "unsupported layer format; fix: render into a BGRA8 or RGBA16Float target".into(),
            );
        }
        let colorspace = if config.format == Format::Bgra8UnormSrgb {
            Some(ffi::srgb_space().ok_or("sRGB color space unavailable")?)
        } else {
            None
        };
        layer.setDevice(Some(&self.raw));
        layer.setPixelFormat(pixel_format(config.format));
        layer.setColorspace(colorspace.as_deref());
        layer.setFramebufferOnly(false);
        layer.setAllowsNextDrawableTimeout(config.allows_next_drawable_timeout);
        layer.setDrawableSize(CGSize::new(config.width.into(), config.height.into()));
        self.layers.insert(
            surface,
            MetalSurface {
                layer,
                config,
                source: Default::default(),
                first_picture_presented: Default::default(),
            },
        );
        self.table.attach(surface);
        Ok(())
    }
    fn check_extent(&self, width: u32, height: u32) -> Result<(), String> {
        if width.min(height) == 0 || width.max(height) > self.max_dimension {
            Err("invalid drawable extent; fix: supply supported nonzero dimensions".into())
        } else {
            Ok(())
        }
    }
    pub fn resize_metal_layer(
        &mut self,
        surface: SurfaceId,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        self.check_extent(width, height)?;
        let s = self
            .layers
            .get_mut(&surface)
            .ok_or("Metal layer is not attached")?;
        s.layer
            .setDrawableSize(CGSize::new(width.into(), height.into()));
        s.config.width = width;
        s.config.height = height;
        s.source = NextDrawable::default();
        Ok(())
    }
    /// Supply the next display-link update on the GPU thread. A missing drawable skips one present.
    pub fn supply_next_drawable(
        &mut self,
        surface: SurfaceId,
        drawable: impl Into<Option<Obj<dyn CAMetalDrawable>>>,
    ) -> Result<(), String> {
        self.layers
            .get_mut(&surface)
            .ok_or("Metal layer is not attached")?
            .source = NextDrawable::DisplayLink(drawable.into());
        Ok(())
    }
    pub(super) fn check_present_texture(
        &self,
        surface: SurfaceId,
        texture: Handle<Texture>,
        created: &BTreeMap<u32, &TextureDesc>,
    ) -> Result<(), &'static str> {
        let Some(layer) = self.layers.get(&surface) else {
            return Ok(());
        };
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
        if desc.size.width != layer.config.width
            || desc.size.height != layer.config.height
            || desc.format != layer.config.format
        {
            return Err(
                "present texture differs from layer; fix: match drawable extent and format",
            );
        }
        Ok(())
    }
}
