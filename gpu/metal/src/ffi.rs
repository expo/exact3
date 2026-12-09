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

mod compute;
mod encode;
mod link;
mod present;
mod timestamps;
pub(super) use compute::*;
use encode::contents;
pub(super) use encode::{
    TextureCopy, bind, bind_buffer, copy_buffer, copy_image, copy_region, draw, pass_color,
    pass_depth, pipeline_color, read, sizes, texture, write, zero,
};
pub(super) use link::{LinkConfig, LinkControl, LinkThread, SendDrawable};
pub(super) use present::*;
pub(super) use timestamps::*;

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
    /// The shim's weak import of `CADisplayLink` (`availability.c`).
    safe fn exact_gpu_metal_ca_display_link_class() -> bool;
}
/// Whether `CAMetalDisplayLink` exists here: the weak import is bound only
/// on a system that has the class, with no version lookup.
pub(super) fn display_link_class_available() -> bool {
    exact_gpu_metal_display_link_class()
}
/// Whether `CADisplayLink` exists here (iOS 16 / tvOS 16 fallback when
/// `CAMetalDisplayLink` is absent; on macOS `CADisplayLink` has no class constructor).
pub(super) fn ca_display_link_class_available() -> bool {
    cfg!(any(target_os = "ios", target_os = "tvos")) && exact_gpu_metal_ca_display_link_class()
}
/// Current host monotonic time in nanoseconds on `CACurrentMediaTime`'s clock
/// (the clock of `CAMetalDisplayLinkUpdate`, `CADisplayLink`, `UITouch`, and `MTLDrawable`).
pub(super) fn host_time_ns() -> u64 {
    let secs = objc2_quartz_core::CACurrentMediaTime();
    std::time::Duration::try_from_secs_f64(secs)
        .ok()
        .and_then(|d| u64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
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
use std::ptr::NonNull;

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

/// Darwin/POSIX `ENOENT`, which Foundation attaches under `NSUnderlyingErrorKey` on
/// `NSCocoaErrorDomain` code 4 (`NSFileNoSuchFileError`).
const POSIX_ENOENT: isize = 2;

/// Whether Foundation names `error`, or any underlying error in its chain, a failed write:
/// a POSIX error (other than `ENOENT` under a missing-payload refusal) or a Cocoa file-write
/// error (`512..=767`).
fn write_failed_depth(error: &NSError, depth: usize, allow_enoent: bool) -> bool {
    // SAFETY: domains and userInfo keys are process-lifetime Foundation constants.
    let (posix, cocoa, underlying_key, multiple_key) = unsafe {
        (
            objc2_foundation::NSPOSIXErrorDomain,
            objc2_foundation::NSCocoaErrorDomain,
            objc2_foundation::NSUnderlyingErrorKey,
            objc2_foundation::NSMultipleUnderlyingErrorsKey,
        )
    };
    let domain = error.domain();
    let is_posix_write =
        domain.isEqualToString(posix) && !(allow_enoent && error.code() == POSIX_ENOENT);
    if is_posix_write || (domain.isEqualToString(cocoa) && (512..=767).contains(&error.code())) {
        return true;
    }
    let info = error.userInfo();
    if depth >= 8 {
        return info.objectForKey(underlying_key).is_some()
            || info.objectForKey(multiple_key).is_some();
    }
    if let Some(obj) = info.objectForKey(underlying_key)
        && let Ok(inner) = obj.downcast::<NSError>()
        && write_failed_depth(&inner, depth + 1, allow_enoent)
    {
        return true;
    }
    if let Some(obj) = info.objectForKey(multiple_key)
        && let Ok(list) = obj.downcast::<objc2_foundation::NSArray>()
    {
        for item in list.iter() {
            if let Ok(inner) = item.downcast::<NSError>()
                && write_failed_depth(&inner, depth + 1, allow_enoent)
            {
                return true;
            }
        }
    }
    false
}

/// Whether `error` is Metal's recognized consumed-payload refusal (`NSCocoaErrorDomain`
/// code 4, `NSFileNoSuchFileError`, whose native underlying cause is POSIX `ENOENT`) with no
/// underlying file-write failure.
pub(super) fn consumed_payload_refusal(error: &NSError) -> bool {
    // SAFETY: `NSCocoaErrorDomain` is a process-lifetime Foundation constant.
    let cocoa = unsafe { objc2_foundation::NSCocoaErrorDomain };
    error.domain().isEqualToString(cocoa)
        && error.code() == 4
        && !write_failed_depth(error, 0, true)
}

/// An error with `code` in Foundation's POSIX domain, or else its Cocoa domain.
#[cfg(test)]
pub(super) fn foundation_error(posix: bool, code: isize) -> Retained<NSError> {
    // SAFETY: both domains are process-lifetime Foundation constants.
    let domain = unsafe {
        if posix {
            objc2_foundation::NSPOSIXErrorDomain
        } else {
            objc2_foundation::NSCocoaErrorDomain
        }
    };
    NSError::new(code, domain)
}

/// A Foundation error carrying `underlying` under `NSUnderlyingErrorKey`.
#[cfg(test)]
pub(super) fn foundation_error_with_underlying(
    posix: bool,
    code: isize,
    underlying: &NSError,
) -> Retained<NSError> {
    // SAFETY: domain and key are process-lifetime Foundation constants.
    let (domain, key) = unsafe {
        (
            if posix {
                objc2_foundation::NSPOSIXErrorDomain
            } else {
                objc2_foundation::NSCocoaErrorDomain
            },
            objc2_foundation::NSUnderlyingErrorKey,
        )
    };
    let info = objc2_foundation::NSDictionary::from_slices(
        &[key],
        &[underlying as &objc2::runtime::AnyObject],
    );
    unsafe { NSError::errorWithDomain_code_userInfo(domain, code, Some(&*info)) }
}

/// Classification of a failed `MTLCommandBuffer` completion error (LLP 1187.000 A9 / M4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CommandBufferFailure {
    /// Command buffer submitted after the app left the foreground
    /// (`MTLCommandBufferErrorDomain`, `MTLCommandBufferError::NotPermitted`).
    BackgroundNotPermitted(String),
    Other(String),
}

pub(super) fn command_buffer_error(error: Option<&NSError>) -> CommandBufferFailure {
    let text = error_text(error);
    if let Some(err) = error {
        // SAFETY: `MTLCommandBufferErrorDomain` is a process-lifetime SDK constant.
        let domain = unsafe { MTLCommandBufferErrorDomain };
        if err.domain().isEqualToString(domain)
            && err.code() as usize == MTLCommandBufferError::NotPermitted.0
        {
            return CommandBufferFailure::BackgroundNotPermitted(text);
        }
    }
    CommandBufferFailure::Other(text)
}

/// An `NSError` as a command buffer's completion carries it, with no user info.
#[cfg(debug_assertions)]
pub(super) fn completion_error(domain: &NSString, code: isize) -> Retained<NSError> {
    NSError::new(code, domain)
}

/// Metal's domain of command buffer errors.
#[cfg(debug_assertions)]
pub(super) fn command_buffer_domain() -> &'static NSString {
    // SAFETY: `MTLCommandBufferErrorDomain` is a process-lifetime SDK constant.
    unsafe { MTLCommandBufferErrorDomain }
}

/// The error Metal gives a buffer submitted after the app left the foreground.
#[cfg(debug_assertions)]
pub(super) fn background_refusal() -> Retained<NSError> {
    let code = MTLCommandBufferError::NotPermitted.0 as isize;
    completion_error(command_buffer_domain(), code)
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

#[cfg(all(test, any(target_os = "macos", target_env = "sim")))]
#[path = "../tests/support/ffi_faults.rs"]
mod tests;

#[cfg(test)]
mod presentation_tests;
