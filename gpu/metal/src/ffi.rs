//! Public SDK calls with pointer, range or slot preconditions (LLP 1187 D2).
#![allow(unsafe_code)]
use super::*;

pub(super) fn native<T>(operation: &str, run: impl FnOnce() -> T) -> Result<T, String> {
    autoreleasepool(|_| {
        objc2::exception::catch(AssertUnwindSafe(run)).map_err(|_| {
            format!(
                "Metal {operation}: Objective-C exception; fix: retry with a valid device or layer"
            )
        })
    })
}

use objc2::{AnyThread, ClassType, msg_send};
use objc2_foundation::{NSError, NSString};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};

macro_rules! descriptors {
    ($($name:ident: $ty:ident),+ $(,)?) => {$(
        pub(super) fn $name() -> Result<Retained<$ty>, &'static str> {
            // SAFETY: SDK class constructor; a missing retain is a refusal.
            let result: Option<Retained<$ty>> = unsafe { msg_send![$ty::class(), new] };
            result.ok_or(concat!("Metal missing ", stringify!($ty)))
        }
    )+};
}
descriptors! {
    texture_descriptor: MTLTextureDescriptor,
    sampler_descriptor: MTLSamplerDescriptor,
    pipeline_descriptor: MTLRenderPipelineDescriptor,
    pass_descriptor: MTLRenderPassDescriptor,
    depth_descriptor: MTLDepthStencilDescriptor,
    archive_descriptor: MTLBinaryArchiveDescriptor,
}

pub(super) fn shader_name(name: &str) -> Result<Retained<NSString>, &'static str> {
    let bytes = name.as_bytes();
    // SAFETY: The UTF-8 bytes remain live during the copying initializer.
    let name: Option<Retained<NSString>> = unsafe {
        msg_send![NSString::alloc(), initWithBytes: bytes.as_ptr().cast::<std::ffi::c_void>(),
            length: bytes.len(), encoding: objc2_foundation::NSUTF8StringEncoding]
    };
    name.ok_or("Metal function name unavailable")
}

pub(super) fn error_text(error: Option<&NSError>) -> String {
    // SAFETY: NSError's selector returns an NSString or nil.
    let desc: Option<Retained<NSString>> =
        error.and_then(|error| unsafe { msg_send![error, localizedDescription] });
    desc.map_or_else(
        || "Metal returned neither a result nor an error description".into(),
        |d| d.to_string(),
    )
}

pub(super) fn device_name(device: &ProtocolObject<dyn MTLDevice>) -> Result<String, &'static str> {
    // SAFETY: The SDK selector returns NSString; receive it as nullable.
    let name: Option<Retained<NSString>> = unsafe { msg_send![device, name] };
    Ok(name.ok_or("Metal device name unavailable")?.to_string())
}

pub(super) fn drawable_texture(
    drawable: &ProtocolObject<dyn CAMetalDrawable>,
) -> Option<Obj<dyn MTLTexture>> {
    // SAFETY: The SDK selector returns a texture; receive it as nullable.
    unsafe { msg_send![drawable, texture] }
}
pub(super) fn drawable_layer(
    drawable: &ProtocolObject<dyn CAMetalDrawable>,
) -> Option<Retained<CAMetalLayer>> {
    // SAFETY: The SDK selector returns a layer; receive it as nullable.
    unsafe { msg_send![drawable, layer] }
}
pub(super) fn texture_device(
    texture: &ProtocolObject<dyn MTLTexture>,
) -> Option<Obj<dyn MTLDevice>> {
    // SAFETY: The SDK selector returns the texture's device; receive it as nullable.
    unsafe { msg_send![texture, device] }
}

pub(super) type Cleanup = std::cell::Cell<Option<FailedEncoding>>;

pub(super) struct EncoderScope<'a> {
    pub cmd: &'a Obj<dyn MTLCommandBuffer>,
    pub cleanup: &'a Cleanup,
}

impl EncoderScope<'_> {
    pub fn open<E: ?Sized + 'static>(&self, encoder: Obj<E>) -> Encoding<'_, E>
    where
        ProtocolObject<E>: MTLCommandEncoder,
    {
        Encoding {
            encoder: Some(encoder),
            scope: self,
            end_attempted: false,
        }
    }
}

// Keep encoder ownership until endEncoding, including foreign unwind.
pub(super) struct Encoding<'a, E: ?Sized + 'static>
where
    ProtocolObject<E>: MTLCommandEncoder,
{
    encoder: Option<Obj<E>>,
    scope: &'a EncoderScope<'a>,
    end_attempted: bool,
}

impl<E: ?Sized + 'static> Encoding<'_, E>
where
    ProtocolObject<E>: MTLCommandEncoder,
{
    pub fn end(mut self) {
        self.end_attempted = true;
        self.endEncoding();
        self.encoder = None;
    }
}

impl<E: ?Sized + 'static> std::ops::Deref for Encoding<'_, E>
where
    ProtocolObject<E>: MTLCommandEncoder,
{
    type Target = ProtocolObject<E>;
    fn deref(&self) -> &Self::Target {
        self.encoder.as_deref().expect("open encoder")
    }
}

impl<E: ?Sized + 'static> Drop for Encoding<'_, E>
where
    ProtocolObject<E>: MTLCommandEncoder,
{
    fn drop(&mut self) {
        if let Some(encoder) = self.encoder.take()
            && native("close refused encoder", || encoder.endEncoding()).is_err()
            && (self.end_attempted
                || native("retry encoder close", || encoder.endEncoding()).is_err())
        {
            self.scope.cleanup.set(Some(FailedEncoding(Some((
                ProtocolObject::from_retained(encoder),
                self.scope.cmd.clone(),
            )))));
        }
    }
}

type EncodingOwners = (Obj<dyn MTLCommandEncoder>, Obj<dyn MTLCommandBuffer>);
pub(super) struct FailedEncoding(Option<EncodingOwners>);

impl FailedEncoding {
    pub fn close(&mut self) -> Result<(), String> {
        if let Some((encoder, _)) = &self.0 {
            native("close faulted encoder", || encoder.endEncoding())?;
            self.0 = None;
        }
        Ok(())
    }
}

impl Drop for FailedEncoding {
    fn drop(&mut self) {
        if self.close().is_err() {
            // The SDK cannot release an open encoder. Quarantine one pair at
            // most for this terminal device if its final close was refused.
            std::mem::forget(self.0.take());
        }
    }
}

pub(super) fn os_build() -> Result<Vec<u8>, String> {
    use std::ffi::{c_char, c_int, c_void};
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            output: *mut c_void,
            size: *mut usize,
            input: *mut c_void,
            input_size: usize,
        ) -> c_int;
    }
    let mut output = [0u8; 128];
    let mut len = output.len();
    // SAFETY: the public system query receives a C string and writable storage
    // bounded by len. No input storage is supplied for this read.
    let status = unsafe {
        sysctlbyname(
            c"kern.osversion".as_ptr(),
            output.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return Err(format!(
            "read OS build for Metal archive: {}",
            std::io::Error::last_os_error()
        ));
    }
    output
        .get(..len)
        .and_then(|s| s.strip_suffix(&[0]))
        .filter(|s| !s.is_empty())
        .map(<[u8]>::to_vec)
        .ok_or_else(|| "invalid OS build for Metal archive".into())
}

use std::sync::mpsc;

type PipelineResult = Result<Obj<dyn MTLRenderPipelineState>, String>;

pub(super) fn start_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    descriptor: &MTLRenderPipelineDescriptor,
) -> mpsc::Receiver<PipelineResult> {
    let (send, receive) = mpsc::channel();
    compile_pipeline(device, descriptor, move |result| {
        send_pipeline_result(&send, result);
    });
    receive
}

fn send_pipeline_result(send: &mpsc::Sender<PipelineResult>, result: PipelineResult) -> bool {
    // D7: when the receiver is gone this drops only the callback's retain.
    send.send(result).is_ok()
}

fn pipeline_result(
    state: *mut ProtocolObject<dyn MTLRenderPipelineState>,
    error: *mut NSError,
) -> PipelineResult {
    native("complete pipeline", || {
        // SAFETY: The callback lends nullable objects through the duration of the call.
        unsafe { Retained::retain(state).ok_or_else(|| error_text(error.as_ref())) }
    })?
}

fn compile_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    descriptor: &MTLRenderPipelineDescriptor,
    deliver: impl Fn(PipelineResult) + Send + Sync + 'static,
) {
    let complete = block2::RcBlock::new(
        move |state: *mut ProtocolObject<dyn MTLRenderPipelineState>,
              error: *mut objc2_foundation::NSError| {
            let result = pipeline_result(state, error);
            deliver(result);
        },
    );
    // SAFETY: D2 staging gives Metal a validated descriptor and a live block it
    // copies. The block has no access to the session, its retire queue or its belt.
    unsafe {
        device.newRenderPipelineStateWithDescriptor_completionHandler(
            descriptor,
            block2::RcBlock::as_ptr(&complete),
        )
    };
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn pipeline_callback_releases_unclaimed_result() {
    autoreleasepool(|_| {
        let device = MTLCreateSystemDefaultDevice().expect("Metal device");
        let source = objc2_foundation::NSString::from_str(
            "#include <metal_stdlib>\nvertex float4 vert() { return float4(0.0); }",
        );
        let library = device
            .newLibraryWithSource_options_error(&source, None)
            .unwrap();
        let vertex = library
            .newFunctionWithName(&objc2_foundation::NSString::from_str("vert"))
            .unwrap();
        let desc = MTLRenderPipelineDescriptor::new();
        desc.setVertexFunction(Some(&vertex));
        desc.setDepthAttachmentPixelFormat(MTLPixelFormat::Depth32Float);
        let (send, receive) = mpsc::channel();
        drop(receive);
        let (observed, report) = mpsc::channel();
        compile_pipeline(&device, &desc, move |result| {
            let compiled = result.is_ok();
            let delivered = send_pipeline_result(&send, result);
            let _ = observed.send((compiled, delivered));
        });
        assert_eq!(
            report
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap(),
            (true, false)
        );
    });
}

use std::ptr::NonNull;

pub(super) fn texture(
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
fn contents(buffer: &ProtocolObject<dyn MTLBuffer>) -> Result<NonNull<u8>, &'static str> {
    // SAFETY: The SDK selector returns a CPU pointer or NULL.
    let ptr: *mut std::ffi::c_void = unsafe { msg_send![buffer, contents] };
    NonNull::new(ptr.cast()).ok_or("Metal shared buffer contents unavailable")
}
pub(super) fn zero(buffer: &ProtocolObject<dyn MTLBuffer>) -> Result<(), &'static str> {
    let len = buffer.length();
    // SAFETY: D2 eager initialization owns this new shared buffer before publication.
    unsafe { contents(buffer)?.as_ptr().write_bytes(0, len) };
    Ok(())
}
pub(super) fn write(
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
pub(super) fn read(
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
        pub(super) fn $name(d: &$desc, i: usize) -> Result<Retained<$slot>, &'static str> {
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
pub(super) fn pass_depth(
    d: &MTLRenderPassDescriptor,
) -> Result<Retained<MTLRenderPassDepthAttachmentDescriptor>, &'static str> {
    // SAFETY: The SDK selector returns a depth attachment; receive it as nullable.
    let depth: Option<Retained<MTLRenderPassDepthAttachmentDescriptor>> =
        unsafe { msg_send![d, depthAttachment] };
    depth.ok_or("Metal depth attachment unavailable")
}
pub(super) fn copy_buffer(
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
pub(super) struct TextureCopy<'a> {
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
pub(super) fn bind(enc: &Encoder, vertex: bool, slot: u8, b: &Bound) {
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
pub(super) fn sizes(enc: &Encoder, vertex: bool, slot: u8, words: &[u32]) {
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
pub(super) fn draw(
    enc: &Encoder,
    primitive: MTLPrimitiveType,
    c: &Command,
    index: Option<(&ProtocolObject<dyn MTLBuffer>, IndexFormat, usize)>,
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
                        (i.end-i.start) as usize,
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
            _ => unreachable!("validated draw"),
        }
    }
}

pub(super) fn srgb_space()
-> Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGColorSpace>> {
    // SAFETY: D2 uses the public, process-lifetime CoreGraphics color space name.
    objc2_core_graphics::CGColorSpace::with_name(Some(unsafe {
        objc2_core_graphics::kCGColorSpaceSRGB
    }))
}
pub(super) fn on_presented(
    drawable: &ProtocolObject<dyn MTLDrawable>,
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let block = block2::RcBlock::new(move |_: NonNull<ProtocolObject<dyn MTLDrawable>>| {
        flag.store(true, std::sync::atomic::Ordering::Release);
    });
    // SAFETY: D2 keeps executor tables on the GPU thread. Metal copies the live block,
    // whose only capture is an owned, thread-safe first-picture flag.
    unsafe { drawable.addPresentedHandler(block2::RcBlock::as_ptr(&block)) }
}
pub(super) fn copy_image(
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

#[cfg(all(test, target_os = "macos"))]
#[path = "../tests/support/ffi_faults.rs"]
mod tests;
