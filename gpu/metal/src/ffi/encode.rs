//! Buffer, texture, pass attachment, blit, and render draw FFI helpers.
#![allow(unsafe_code)]
use super::*;

pub(crate) fn texture(
    device: &ProtocolObject<dyn MTLDevice>,
    d: &TextureDesc,
    levels: u32,
) -> Option<Obj<dyn MTLTexture>> {
    let t = texture_descriptor().ok()?;
    t.setPixelFormat(pixel_format(d.format));
    t.setTextureType(if d.layers > 0 {
        MTLTextureType::Type2DArray
    } else if d.samples != SampleCount::One {
        MTLTextureType::Type2DMultisample
    } else {
        MTLTextureType::Type2D
    });
    // SAFETY: D2 validation bounds the mip chain, sample count and array dimensions.
    unsafe {
        t.setWidth(d.size.width as usize);
        t.setHeight(d.size.height as usize);
        t.setArrayLength(d.layers.max(1) as usize);
        t.setMipmapLevelCount(levels as usize);
        t.setSampleCount(samples(d.samples));
    }
    let mut usage = MTLTextureUsage::empty();
    if d.usage.contains(TextureUsage::TEXTURE_BINDING) {
        usage |= MTLTextureUsage::ShaderRead;
    }
    if d.usage.contains(TextureUsage::STORAGE_BINDING) {
        usage |= MTLTextureUsage::ShaderWrite;
    }
    if d.usage.contains(TextureUsage::RENDER_ATTACHMENT) || d.samples != SampleCount::One {
        usage |= MTLTextureUsage::RenderTarget;
    }
    t.setUsage(usage);
    t.setStorageMode(if d.usage.contains(TextureUsage::TRANSIENT) {
        MTLStorageMode::Memoryless
    } else {
        MTLStorageMode::Private
    });
    device.newTextureWithDescriptor(&t)
}

pub(super) fn contents(
    buffer: &ProtocolObject<dyn MTLBuffer>,
) -> Result<NonNull<u8>, &'static str> {
    // SAFETY: The SDK selector returns a CPU pointer or NULL.
    let ptr: *mut std::ffi::c_void = unsafe { msg_send![buffer, contents] };
    NonNull::new(ptr.cast()).ok_or("Metal shared buffer contents unavailable")
}

pub(crate) fn zero(buffer: &ProtocolObject<dyn MTLBuffer>) -> Result<(), &'static str> {
    let len = buffer.length();
    // SAFETY: D2 eager initialization owns this new shared buffer before publication.
    unsafe { contents(buffer)?.as_ptr().write_bytes(0, len) };
    Ok(())
}

pub(crate) fn write(
    buffer: &ProtocolObject<dyn MTLBuffer>,
    offset: usize,
    bytes: &[u8],
) -> Result<(), &'static str> {
    let len = buffer.length();
    assert!(offset <= len && bytes.len() <= len - offset);
    // SAFETY: D2 belt ownership gives the CPU this disjoint range until commit.
    unsafe {
        contents(buffer)?
            .as_ptr()
            .add(offset)
            .copy_from_nonoverlapping(bytes.as_ptr(), bytes.len())
    }
    Ok(())
}

pub(crate) fn read(
    buffer: &ProtocolObject<dyn MTLBuffer>,
    row: usize,
    pitch: usize,
    height: usize,
) -> Result<Vec<u8>, &'static str> {
    assert!(row <= pitch && height <= buffer.length() / pitch);
    let base = contents(buffer)?.as_ptr();
    let mut bytes = Vec::with_capacity(row * height);
    for y in 0..height {
        // SAFETY: D2 completion covers each initialized row in this retained buffer. Padding is never read.
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(base.add(y * pitch), row) });
    }
    Ok(bytes)
}

macro_rules! color_slots {
    ($($name:ident: $desc:ident, $array:ident, $slot:ident);+ $(;)?) => {$(
        pub(crate) fn $name(d: &$desc, i: usize) -> Result<Retained<$slot>, &'static str> {
            assert!(i < 8);
            // SAFETY: SDK selectors, with the index bounded by Metal's eight slots.
            let colors: Option<Retained<$array>> = unsafe { msg_send![d, colorAttachments] };
            let slot: Option<Retained<$slot>> = unsafe {
                msg_send![&*colors.ok_or("Metal color attachment array unavailable")?, objectAtIndexedSubscript: i]
            };
            slot.ok_or("Metal color attachment unavailable")
        }
    )+};
}
color_slots! {
    pipeline_color: MTLRenderPipelineDescriptor, MTLRenderPipelineColorAttachmentDescriptorArray, MTLRenderPipelineColorAttachmentDescriptor;
    pass_color: MTLRenderPassDescriptor, MTLRenderPassColorAttachmentDescriptorArray, MTLRenderPassColorAttachmentDescriptor;
}

pub(crate) fn pass_depth(
    d: &MTLRenderPassDescriptor,
) -> Result<Retained<MTLRenderPassDepthAttachmentDescriptor>, &'static str> {
    // SAFETY: The SDK selector returns a depth attachment; receive it as nullable.
    let depth: Option<Retained<MTLRenderPassDepthAttachmentDescriptor>> =
        unsafe { msg_send![d, depthAttachment] };
    depth.ok_or("Metal depth attachment unavailable")
}

pub(crate) fn copy_buffer(
    blit: &ProtocolObject<dyn MTLBlitCommandEncoder>,
    src: &ProtocolObject<dyn MTLBuffer>,
    offset: usize,
    dst: &ProtocolObject<dyn MTLBuffer>,
    dest: usize,
    size: usize,
) {
    // SAFETY: D2 validates the destination and the belt reserves size bytes at offset.
    unsafe {
        blit.copyFromBuffer_sourceOffset_toBuffer_destinationOffset_size(
            src, offset, dst, dest, size,
        )
    }
}

pub(crate) struct TextureCopy<'a> {
    pub buffer: &'a ProtocolObject<dyn MTLBuffer>,
    pub offset: usize,
    pub pitch: usize,
    pub texture: &'a ProtocolObject<dyn MTLTexture>,
    pub rect: Rect,
    pub layer: u32,
    pub level: u32,
}

impl TextureCopy<'_> {
    pub fn encode(&self, blit: &ProtocolObject<dyn MTLBlitCommandEncoder>, read: bool) {
        let size = MTLSize {
            width: self.rect.width as usize,
            height: self.rect.height as usize,
            depth: 1,
        };
        let origin = MTLOrigin {
            x: self.rect.x as usize,
            y: self.rect.y as usize,
            z: 0,
        };
        // SAFETY: D2 validates subresources and rectangles; staging covers aligned rows.
        unsafe {
            if read {
                blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                    self.texture,
                    self.layer as usize,
                    self.level as usize,
                    origin,
                    size,
                    self.buffer,
                    self.offset,
                    self.pitch,
                    0,
                );
            } else {
                blit.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                    self.buffer,
                    self.offset,
                    self.pitch,
                    0,
                    size,
                    self.texture,
                    self.layer as usize,
                    self.level as usize,
                    origin,
                );
            }
        }
    }
}

pub(crate) fn bind(enc: &Encoder, vertex: bool, slot: u8, b: &Bound) {
    let s = slot as usize;
    // SAFETY: D2's verified stage map bounds each typed slot; binding creation retains the validated range or object.
    unsafe {
        match (b, vertex) {
            (Bound::Buffer(b, o, _), true) => enc.setVertexBuffer_offset_atIndex(Some(b), *o, s),
            (Bound::Buffer(b, o, _), false) => enc.setFragmentBuffer_offset_atIndex(Some(b), *o, s),
            (Bound::Texture(t), true) => enc.setVertexTexture_atIndex(Some(t), s),
            (Bound::Texture(t), false) => enc.setFragmentTexture_atIndex(Some(t), s),
            (Bound::Sampler(t), true) => enc.setVertexSamplerState_atIndex(Some(t), s),
            (Bound::Sampler(t), false) => enc.setFragmentSamplerState_atIndex(Some(t), s),
        }
    }
}

pub(crate) fn bind_buffer(
    enc: &Encoder,
    vertex: bool,
    slot: u8,
    b: &ProtocolObject<dyn MTLBuffer>,
    offset: usize,
) {
    let s = slot as usize;
    // SAFETY: D2's frame validation checks the vertex range and offset alignment. The
    // verified stage map bounds the Metal slot, and the executor retains the buffer through completion.
    unsafe {
        if vertex {
            enc.setVertexBuffer_offset_atIndex(Some(b), offset, s);
        } else {
            enc.setFragmentBuffer_offset_atIndex(Some(b), offset, s);
        }
    }
}

pub(crate) fn sizes(enc: &Encoder, vertex: bool, slot: u8, words: &[u32]) {
    let bytes = std::mem::size_of_val(words);
    assert!(bytes > 0 && bytes <= 4096);
    let ptr = NonNull::from(&words[0]).cast();
    // SAFETY: D2 verification reserves this slot; Metal copies the live slice immediately.
    unsafe {
        if vertex {
            enc.setVertexBytes_length_atIndex(ptr, bytes, slot as usize)
        } else {
            enc.setFragmentBytes_length_atIndex(ptr, bytes, slot as usize)
        }
    }
}

pub(crate) fn draw(
    enc: &Encoder,
    primitive: MTLPrimitiveType,
    c: &Command,
    index: Option<(&ProtocolObject<dyn MTLBuffer>, IndexFormat, usize)>,
    indirect_clamped: Option<(&ProtocolObject<dyn MTLBuffer>, usize)>,
    resources: &Resources,
) {
    // SAFETY: D2 validates direct index spans and indirect argument ranges; the baked vertex fetch checks effective lengths.
    unsafe {
        match c {
            Command::Draw(v, i) if i.start == 0 => enc
                .drawPrimitives_vertexStart_vertexCount_instanceCount(
                    primitive,
                    v.start as usize,
                    (v.end - v.start) as usize,
                    i.end as usize,
                ),
            Command::Draw(v, i) => enc
                .drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
                    primitive,
                    v.start as usize,
                    (v.end - v.start) as usize,
                    (i.end - i.start) as usize,
                    i.start as usize,
                ),
            Command::DrawIndexed(v, base, i) => {
                let (b, f, o) = index.expect("validated index buffer");
                let (ty, width) = match f {
                    IndexFormat::Uint16 => (MTLIndexType::UInt16, 2),
                    IndexFormat::Uint32 => (MTLIndexType::UInt32, 4),
                };
                // A zero-instance draw never fetches indices; its unused wire span can exceed the slice.
                let count = if i.start == i.end {
                    0
                } else {
                    (v.end - v.start) as usize
                };
                let offset = if count == 0 {
                    o
                } else {
                    o + v.start as usize * width
                };
                if *base == 0 && i.start == 0 {
                    enc.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset_instanceCount(
                        primitive,
                        count,
                        ty,
                        b,
                        offset,
                        i.end as usize,
                    );
                } else {
                    enc.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset_instanceCount_baseVertex_baseInstance(
                        primitive,
                        count,
                        ty,
                        b,
                        offset,
                        (i.end - i.start) as usize,
                        *base as isize,
                        i.start as usize,
                    );
                }
            }
            Command::DrawIndirect(h, o) => enc.drawPrimitives_indirectBuffer_indirectBufferOffset(
                primitive,
                resources.buffer(h.index),
                *o as usize,
            ),
            Command::DrawIndexedIndirect(h, o) => {
                let (idx_buf, f, idx_off) = index.expect("validated index buffer");
                let ty = match f {
                    IndexFormat::Uint16 => MTLIndexType::UInt16,
                    IndexFormat::Uint32 => MTLIndexType::UInt32,
                };
                let (ind_buf, ind_off) = match indirect_clamped {
                    Some((buf, off)) => (buf, off),
                    None => (&**resources.buffer(h.index), *o as usize),
                };
                enc.drawIndexedPrimitives_indexType_indexBuffer_indexBufferOffset_indirectBuffer_indirectBufferOffset(
                    primitive, ty, idx_buf, idx_off, ind_buf, ind_off,
                );
            }
            _ => unreachable!("validated draw"),
        }
    }
}

pub(crate) fn copy_image(
    blit: &ProtocolObject<dyn MTLBlitCommandEncoder>,
    src: &ProtocolObject<dyn MTLTexture>,
    dst: &ProtocolObject<dyn MTLTexture>,
) {
    let origin = MTLOrigin { x: 0, y: 0, z: 0 };
    let size = MTLSize {
        width: src.width(),
        height: src.height(),
        depth: 1,
    };
    // SAFETY: D2 checks equal extents and formats, a single sample and slice,
    // and blit-capable textures on the same device. Only mip zero is copied.
    unsafe {
        blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(src, 0, 0, origin, size, dst, 0, 0, origin)
    }
}

pub(crate) fn copy_region(
    blit: &ProtocolObject<dyn MTLBlitCommandEncoder>,
    src: &ProtocolObject<dyn MTLTexture>,
    region: &Rect,
    dst: &ProtocolObject<dyn MTLTexture>,
    [x, y]: [u32; 2],
) {
    let origin = |x: u32, y: u32| MTLOrigin {
        x: x as usize,
        y: y as usize,
        z: 0,
    };
    let size = MTLSize {
        width: region.width as usize,
        height: region.height as usize,
        depth: 1,
    };
    // SAFETY: Shared validation checks that both textures are live, distinct, of one
    // format, single sample and slice, blit-capable, and that the region fits both.
    unsafe {
        blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
            src,
            0,
            0,
            origin(region.x, region.y),
            size,
            dst,
            0,
            0,
            origin(x, y),
        )
    }
}
