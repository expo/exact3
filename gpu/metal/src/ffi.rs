//! Public SDK calls with pointer, range or slot preconditions (LLP 1187 D2).
#![allow(unsafe_code)]
use super::*;

pub(super) fn native<T>(operation: &str, run: impl FnOnce() -> T) -> Result<T, String> {
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    let run = frames::tests::raising(operation, run);
    autoreleasepool(|_| {
        objc2::exception::catch(AssertUnwindSafe(run)).map_err(|_| {
            format!(
                "Metal {operation}: Objective-C exception; fix: retry with a valid device or layer"
            )
        })
    })
}

/// Runs the whole body of a callback another thread's owner calls, inside both
/// boundaries: neither an Objective-C exception nor a panic leaves it. What
/// failed is told to `failed`, inside the same two boundaries.
pub(super) fn bounded(
    operation: &str,
    body: impl FnOnce() -> Result<(), String>,
    failed: impl FnOnce(String),
) {
    let whole = std::panic::catch_unwind(AssertUnwindSafe(|| native(operation, body)));
    let why = match whole {
        Ok(Ok(Ok(()))) => return,
        Ok(Ok(Err(why)) | Err(why)) => why,
        Err(_) => format!("Metal {operation} panicked"),
    };
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| native(operation, || failed(why))));
}

mod frame;
mod link;
pub(super) use frame::{FrameLink, Interrupt, end_run};
pub(super) use link::{LinkThread, SendDrawable, Updates};

#[derive(Clone)]
struct SendLayer(Retained<CAMetalLayer>);
// SAFETY: Main owns hosted layer properties and releases. Other threads only acquire
// drawables, create a display link and manage the monitored association. A raw layer’s
// properties belong to its exclusive owner. Objective-C retains are thread-safe.
unsafe impl Send for SendLayer {}

/// A hosted layer exposes its properties only with proof of the main thread.
/// The frame thread can request a drawable, compare identity and manage the claim.
#[derive(Clone)]
pub(super) struct Layer {
    retain: Option<SendLayer>,
    hosted: bool,
}

impl Layer {
    pub fn new(layer: Retained<CAMetalLayer>, hosted: bool) -> Self {
        Self {
            retain: Some(SendLayer(layer)),
            hosted,
        }
    }

    fn native(&self) -> &Retained<CAMetalLayer> {
        &self.retain.as_ref().expect("live layer").0
    }

    pub fn hosted(&self) -> bool {
        self.hosted
    }

    pub fn raw(&self) -> Option<&Retained<CAMetalLayer>> {
        (!self.hosted).then(|| self.native())
    }

    pub fn on_main(&self, _: objc2::MainThreadMarker) -> &CAMetalLayer {
        self.native()
    }

    pub fn pointer(&self) -> NonNull<CAMetalLayer> {
        NonNull::from(&**self.native())
    }

    pub fn next_drawable(&self) -> Option<Obj<dyn CAMetalDrawable>> {
        self.native().nextDrawable()
    }

    pub fn claim(&self) -> Result<Claim, String> {
        native("claim layer", || claim_layer(self.native()))?
    }

    pub fn release_claim(&self, claim: &Claim) -> Result<(), String> {
        native("release layer", || release_layer(self.native(), claim))
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        if self.hosted
            && let Some(layer) = self.retain.take()
        {
            on_main(move |_| drop(layer));
        }
    }
}

unsafe extern "C" {
    /// The shim's weak import of `CAMetalDisplayLink` (`availability.c`).
    safe fn exact_gpu_metal_display_link_class() -> bool;
}
/// Whether `CAMetalDisplayLink` exists here: the weak import is bound only
/// on a system that has the class, with no version lookup.
pub(super) fn display_link_class_available() -> bool {
    exact_gpu_metal_display_link_class()
}

/// A private address identifies the association. It bypasses layer setters, so
/// claiming a layer cannot run actions, observers or the view's delegate.
static CLAIM_KEY: u8 = 0;

/// A weak reference to a drawable, which a test's callback on the pacing thread loads.
#[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
pub(super) struct WatchDrawable(objc2::rc::Weak<ProtocolObject<dyn CAMetalDrawable>>);
// SAFETY: loading a weak reference is atomic in the Objective-C runtime.
#[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
unsafe impl Send for WatchDrawable {}
#[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
impl WatchDrawable {
    pub fn new(drawable: &Retained<ProtocolObject<dyn CAMetalDrawable>>) -> Self {
        Self(objc2::rc::Weak::from_retained(drawable))
    }
    pub fn alive(&self) -> bool {
        self.0.load().is_some()
    }
}

/// The token a surface sets on its layer while it holds it.
pub(super) struct Claim(Retained<objc2::runtime::NSObject>);
// SAFETY: the token is a stateless NSObject compared only by address, and
// retain and release are atomic.
unsafe impl Send for Claim {}

/// Replace the association only if its value is the one the caller expects.
fn swap_claim(layer: &CAMetalLayer, expected: Option<&Claim>, replacement: Option<&Claim>) -> bool {
    struct Lock<'a>(&'a CAMetalLayer);
    impl Drop for Lock<'_> {
        fn drop(&mut self) {
            // SAFETY: this thread entered the same live object's monitor before constructing the guard.
            unsafe { objc2::ffi::objc_sync_exit(NonNull::from(self.0).cast().as_ptr()) };
        }
    }
    let object = NonNull::from(layer).cast().as_ptr();
    let key = std::ptr::addr_of!(CLAIM_KEY).cast();
    let pointer = |claim: Option<&Claim>| {
        claim.map_or(std::ptr::null_mut(), |c| {
            NonNull::from(&*c.0).cast().as_ptr()
        })
    };
    // SAFETY: the borrowed layer lives until the guard exits its recursive Objective-C monitor.
    unsafe { objc2::ffi::objc_sync_enter(object) };
    let _guard = Lock(layer);
    // SAFETY: the layer is live, the key is unique and permanent, and all accesses hold this monitor.
    unsafe {
        if objc2::ffi::objc_getAssociatedObject(object, key) != pointer(expected) {
            return false;
        }
        // Both tokens are plain NSObjects held by their callers throughout the swap.
        objc2::ffi::objc_setAssociatedObject(
            object,
            key,
            pointer(replacement),
            objc2::ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
    }
    true
}
pub(super) fn claim_layer(layer: &CAMetalLayer) -> Result<Claim, String> {
    let claim = Claim(objc2::runtime::NSObject::new());
    if swap_claim(layer, None, Some(&claim)) {
        Ok(claim)
    } else {
        Err("Metal layer already attached to a device, or its display link has not let go; fix: detach it there or retry after the link stops".into())
    }
}
pub(super) fn release_layer(layer: &CAMetalLayer, claim: &Claim) {
    swap_claim(layer, Some(claim), None);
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

/// Returns `true` when `error` is `MTLCommandBufferError.Code.notPermitted` (code 7),
/// which iOS/macOS reports for a command buffer submitted after entering the background
/// (LLP 1187.000 A9, M4).
pub(super) fn error_is_not_permitted(error: Option<&NSError>) -> bool {
    let Some(error) = error else {
        return false;
    };
    error.code() == objc2_metal::MTLCommandBufferError::NotPermitted.0 as isize
        && error.domain().to_string() == "MTLCommandBufferErrorDomain"
}

#[cfg(test)]
mod not_permitted_tests {
    use super::error_is_not_permitted;
    use objc2_foundation::{NSError, NSString};

    #[test]
    fn classifies_metal_not_permitted_error_code_only() {
        let metal_domain = NSString::from_str("MTLCommandBufferErrorDomain");
        let other_domain = NSString::from_str("NSOSStatusErrorDomain");
        // SAFETY: Passing valid NSStrings and nil userInfo dictionary.
        let not_permitted = unsafe {
            NSError::errorWithDomain_code_userInfo(
                &metal_domain,
                objc2_metal::MTLCommandBufferError::NotPermitted.0 as isize,
                None,
            )
        };
        let internal = unsafe {
            NSError::errorWithDomain_code_userInfo(
                &metal_domain,
                objc2_metal::MTLCommandBufferError::Internal.0 as isize,
                None,
            )
        };
        let wrong_domain = unsafe {
            NSError::errorWithDomain_code_userInfo(
                &other_domain,
                objc2_metal::MTLCommandBufferError::NotPermitted.0 as isize,
                None,
            )
        };
        assert!(error_is_not_permitted(Some(&not_permitted)));
        assert!(!error_is_not_permitted(Some(&internal)));
        assert!(!error_is_not_permitted(Some(&wrong_domain)));
        assert!(!error_is_not_permitted(None));
    }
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
) -> Option<NonNull<CAMetalLayer>> {
    // SAFETY: only the identity of the drawable's borrowed layer is compared while the drawable is live.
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

#[cfg(all(test, any(target_os = "macos", target_env = "sim")))]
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
pub(super) fn bind_buffer(
    enc: &Encoder,
    vertex: bool,
    slot: u8,
    b: &ProtocolObject<dyn MTLBuffer>,
    offset: usize,
) {
    let s = slot as usize;
    // SAFETY: D2's verified stage map bounds each typed slot; the live buffer outlives the pass.
    unsafe {
        if vertex {
            enc.setVertexBuffer_offset_atIndex(Some(b), offset, s);
        } else {
            enc.setFragmentBuffer_offset_atIndex(Some(b), offset, s);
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
/// Set `flag` when the drawable is shown. The iOS Simulator's drawable has no
/// presented handler; there [`presenting_completion`] stands for it.
pub(super) fn on_presented(
    cmd: &ProtocolObject<dyn MTLCommandBuffer>,
    drawable: &ProtocolObject<dyn MTLDrawable>,
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    if !objc2::runtime::NSObjectProtocol::respondsToSelector(
        drawable,
        objc2::sel!(addPresentedHandler:),
    ) {
        add_completed(cmd, &presenting_completion(flag));
        return;
    }
    let block = block2::RcBlock::new(move |_: NonNull<ProtocolObject<dyn MTLDrawable>>| {
        let shown = || {
            flag.store(true, std::sync::atomic::Ordering::Release);
            Ok(())
        };
        bounded("first picture presented", shown, drop);
    });
    add_presented(drawable, &block);
}
/// Adds `handler` to a drawable that has not been presented.
fn add_presented(drawable: &ProtocolObject<dyn MTLDrawable>, handler: &PresentedHandler) {
    // SAFETY: D2 keeps executor tables on the GPU thread. Metal copies the live block;
    // what it captures is owned and thread-safe.
    unsafe { drawable.addPresentedHandler(block2::RcBlock::as_ptr(handler)) }
}
/// Read the drawable once it leaves the screen queue.
pub(super) fn record_presented(
    drawable: &ProtocolObject<dyn MTLDrawable>,
    finish: impl Fn(Result<(usize, f64), String>) + Send + Sync + 'static,
) {
    if !objc2::runtime::NSObjectProtocol::respondsToSelector(
        drawable,
        objc2::sel!(addPresentedHandler:),
    ) {
        finish(Err("drawable has no presented handler".into()));
        return;
    }
    let block = presented_handler(
        finish,
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        false,
    );
    add_presented(drawable, &block);
}
pub(super) type PresentedHandler =
    block2::RcBlock<dyn Fn(NonNull<ProtocolObject<dyn MTLDrawable>>)>;
/// A callback with its own exception boundary on the delivery thread.
pub(super) fn presented_handler(
    finish: impl Fn(Result<(usize, f64), String>) + Send + Sync + 'static,
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))] throw: bool,
) -> PresentedHandler {
    block2::RcBlock::new(move |shown: NonNull<ProtocolObject<dyn MTLDrawable>>| {
        // SAFETY: Metal calls the handler with the live drawable it was added to.
        let shown = unsafe { shown.as_ref() };
        // The handler runs after submit's boundary has returned, on a thread
        // of Metal's: it has its own, and nothing unwinds out of it.
        let read = std::panic::catch_unwind(AssertUnwindSafe(|| {
            native("read presented drawable", || {
                #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
                if throw {
                    objc2_quartz_core::CAMetalLayer::new().setMaximumDrawableCount(1);
                }
                (shown.drawableID(), shown.presentedTime())
            })
        }));
        let shown = read.unwrap_or_else(|_| Err("Metal presented handler panicked".into()));
        // What is told the answer may post to a wake of its maker's.
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            native("tell the presented drawable", || finish(shown))
        }));
    })
}
/// A command buffer's completed handler.
pub(super) type CompletedHandler =
    block2::RcBlock<dyn Fn(NonNull<ProtocolObject<dyn MTLCommandBuffer>>)>;
/// A completed handler that reads its buffer's status, on a thread of Metal's.
/// The handler has its own boundary there, as a presented handler has: an
/// exception in the read is a status of none, and neither an exception nor a
/// panic of what reads the status leaves it.
fn at_completion(
    read: impl Fn(Option<MTLCommandBufferStatus>) + Send + Sync + 'static,
) -> CompletedHandler {
    block2::RcBlock::new(move |cmd: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
        // SAFETY: Metal calls the handler with the live command buffer it was added to.
        let cmd = unsafe { cmd.as_ref() };
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let status = native("read command buffer status", || cmd.status()).ok();
            native("command buffer completed", || read(status))
        }));
    })
}
/// Adds `handler` to a command buffer that has not committed.
fn add_completed(cmd: &ProtocolObject<dyn MTLCommandBuffer>, handler: &CompletedHandler) {
    // SAFETY: D2 keeps executor tables on the GPU thread. Metal copies the live block
    // before the buffer commits; what it captures is owned and thread-safe.
    unsafe { cmd.addCompletedHandler(block2::RcBlock::as_ptr(handler)) };
}
/// The completed handler of the command buffer that presents a drawable without a
/// presented handler. It sets `flag` only when that buffer's status is completed, so
/// there the flag means the presenting command buffer completed without error;
/// whether the picture was shown cannot be observed on such a drawable.
pub(super) fn presenting_completion(
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> CompletedHandler {
    at_completion(move |status| {
        if status == Some(MTLCommandBufferStatus::Completed) {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
    })
}
/// Calls `completed` with the status of `cmd` when it completes, none where
/// the status could not be read. Added before the commit.
pub(super) fn on_completed(
    cmd: &ProtocolObject<dyn MTLCommandBuffer>,
    completed: impl Fn(Option<MTLCommandBufferStatus>) + Send + Sync + 'static,
) {
    add_completed(cmd, &at_completion(completed));
}
/// The display's clock, the one update targets and presented times are on, in seconds.
pub(super) fn media_time() -> f64 {
    objc2_quartz_core::CACurrentMediaTime()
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

pub(super) fn copy_region(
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

#[cfg(all(test, any(target_os = "macos", target_env = "sim")))]
#[path = "../tests/support/ffi_faults.rs"]
mod tests;

/// A window's layer: the view's own `CAMetalLayer`, or one made as a sublayer of
/// the view's layer that follows its bounds and scale. On the main thread only.
#[cfg(target_os = "macos")]
pub(super) fn layer_in_view(
    view: std::ptr::NonNull<std::ffi::c_void>,
) -> Result<raw_window_metal::Layer, &'static str> {
    if objc2::MainThreadMarker::new().is_none() {
        return Err(
            "a window's layer is made on the main thread; fix: make it where the window is",
        );
    }
    // SAFETY: the pointer is the `NSView` of a window handle the caller borrows
    // for this call, on the main thread, as AppKit requires.
    Ok(unsafe { raw_window_metal::Layer::from_ns_view(view) })
}

/// The `CAMetalLayer` a window's layer holds, retained once more.
#[cfg(target_os = "macos")]
pub(super) fn metal_layer(layer: &raw_window_metal::Layer) -> Retained<CAMetalLayer> {
    // SAFETY: `Layer::as_ptr` is the live `CAMetalLayer` the layer retains.
    unsafe { Retained::retain(layer.as_ptr().cast::<CAMetalLayer>().as_ptr()) }
        .expect("a window's layer is never null")
}

/// Main owns the window layer's contents gravity and opacity. Pinning the old
/// picture to its corner keeps a bounds change from stretching it.
#[cfg(target_os = "macos")]
pub(super) fn pin_contents(layer: &CAMetalLayer) {
    // SAFETY: the gravity constant is an immutable NSString Core Animation exports.
    layer.setContentsGravity(unsafe { objc2_quartz_core::kCAGravityTopLeft });
    layer.setOpaque(true);
}

/// Apple's precompiled conversion between pixel formats, with no colour space
/// conversion and alpha kept as it is; none where the device has no such kernels.
pub(super) fn conversion(
    device: &ProtocolObject<dyn MTLDevice>,
) -> Option<Retained<objc2_metal_performance_shaders::MPSImageConversion>> {
    use objc2_metal_performance_shaders::{MPSAlphaType, MPSImageConversion};
    // SAFETY: the device is live; the call only reads it.
    if !unsafe { objc2_metal_performance_shaders::MPSSupportsMTLDevice(Some(device)) } {
        return None;
    }
    let alpha = MPSAlphaType::NonPremultiplied;
    // SAFETY: a null background colour is documented (zero), as is a null conversion.
    Some(unsafe {
        MPSImageConversion::initWithDevice_srcAlpha_destAlpha_backgroundColor_conversionInfo(
            MPSImageConversion::alloc(),
            device,
            alpha,
            alpha,
            std::ptr::null_mut(),
            None,
        )
    })
}

/// Encodes `src` into `dst` in `dst`'s format on its own encoder of `cmd`.
pub(super) fn convert_image(
    conversion: &objc2_metal_performance_shaders::MPSImageConversion,
    cmd: &ProtocolObject<dyn MTLCommandBuffer>,
    src: &ProtocolObject<dyn MTLTexture>,
    dst: &ProtocolObject<dyn MTLTexture>,
) {
    // SAFETY: no other encoder of `cmd` is open; both textures are live, distinct,
    // of one extent and on the conversion's device, the source readable and the
    // drawable writable (its layer is not framebuffer-only). The command buffer
    // retains both until it completes.
    unsafe { conversion.encodeToCommandBuffer_sourceTexture_destinationTexture(cmd, src, dst) }
}

/// Runs `work` on the main thread: now when this is it, else on the main queue,
/// which the window's event loop drains.
pub(super) fn on_main(work: impl FnOnce(objc2::MainThreadMarker) + Send + 'static) {
    match objc2::MainThreadMarker::new() {
        Some(main) => work(main),
        None => dispatch2::DispatchQueue::main()
            .exec_async(move || work(objc2::MainThreadMarker::new().expect("main queue"))),
    }
}

/// Takes a window's layer out of its view, on the main thread alone.
pub(super) fn remove_from_view(layer: &CAMetalLayer) {
    debug_assert!(
        objc2::MainThreadMarker::new().is_some(),
        "a window's layer is taken out of its view on the main thread"
    );
    layer.removeFromSuperlayer();
}

/// How many `CAMetalLayer`s the layer's superlayer holds, on the main thread.
pub(super) fn metal_layers_beside(layer: &Layer) -> Result<usize, String> {
    let main = objc2::MainThreadMarker::new()
        .ok_or("a window's view is read on the main thread; fix: count its layers there")?;
    let layer = layer.on_main(main);
    let Some(superlayer) = layer.superlayer() else {
        return Ok(0);
    };
    // SAFETY: the array is the superlayer's, read once on the main thread, which
    // alone changes the view's layers.
    let sublayers = unsafe { superlayer.sublayers() };
    Ok(sublayers.map_or(0, |all| {
        all.iter()
            .filter(|l| {
                objc2_foundation::NSObjectProtocol::isKindOfClass(&**l, CAMetalLayer::class())
            })
            .count()
    }))
}

/// How each `CAMetalLayer` beside `layer` in its view is shown: its pixel
/// format, its colour space's name (none: the display's own, unmatched) and
/// whether it is opaque. On the main thread.
#[cfg(target_os = "macos")]
pub(super) fn shown_as(layer: &Layer) -> Result<Vec<crate::window::ShownAs>, String> {
    let main = objc2::MainThreadMarker::new()
        .ok_or("a window's view is read on the main thread; fix: read it there")?;
    let layer = layer.on_main(main);
    let Some(superlayer) = layer.superlayer() else {
        return Ok(vec![]);
    };
    // SAFETY: the array is the superlayer's, read once on the main thread, which
    // alone changes the view's layers.
    let sublayers = unsafe { superlayer.sublayers() };
    let mut shown = vec![];
    for l in sublayers.iter().flatten() {
        let Some(metal) = (&*l as &objc2::runtime::AnyObject).downcast_ref::<CAMetalLayer>() else {
            continue;
        };
        shown.push(crate::window::ShownAs {
            ours: std::ptr::eq(metal, layer),
            format: format!("{:?}", metal.pixelFormat()),
            colour_space: metal
                .colorspace()
                .and_then(|space| objc2_core_graphics::CGColorSpace::name(Some(&space)))
                .map(|name| name.to_string()),
            opaque: metal.isOpaque(),
        });
    }
    Ok(shown)
}

/// The window server session this process is in, as public CoreGraphics gives
/// it: none, or whether it is on the console (`kCGSessionOnConsoleKey`, whose
/// value CGSession.h declares), and whether the main display sleeps. Refuses a
/// session dictionary whose on-console entry is absent or not a boolean.
#[cfg(target_os = "macos")]
pub(super) fn session_state() -> Result<crate::window::Session, String> {
    use objc2_core_foundation::{CFBoolean, CFString, CFType};
    let asleep = objc2_core_graphics::CGDisplayIsAsleep(objc2_core_graphics::CGMainDisplayID());
    let Some(session) = objc2_core_graphics::CGSessionCopyCurrentDictionary() else {
        return Ok(crate::window::Session {
            present: false,
            on_console: false,
            asleep,
        });
    };
    let key = CFString::from_static_str("kCGSSessionOnConsoleKey");
    // SAFETY: the dictionary is the session's own, its keys CFStrings; a value is
    // a CF object owned by the dictionary, which outlives this read.
    let value = unsafe { session.value((&*key as *const CFString).cast()) };
    // SAFETY: a non-null value of the dictionary is a CF object.
    let value = unsafe { value.cast::<CFType>().as_ref() };
    let on_console = value
        .and_then(|v| v.downcast_ref::<CFBoolean>())
        .map(CFBoolean::as_bool)
        .ok_or("the session's kCGSessionOnConsoleKey is absent or not a boolean; fix: run in a logged-in graphical session")?;
    Ok(crate::window::Session {
        present: true,
        on_console,
        asleep,
    })
}

#[cfg(test)]
mod presentation_tests;
