//! Presentation handlers, window layer attachment, MPS conversion/scaling, and session queries.
#![allow(unsafe_code)]
use super::*;

pub(crate) fn srgb_space()
-> Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGColorSpace>> {
    // SAFETY: D2 uses the public, process-lifetime CoreGraphics color space name.
    objc2_core_graphics::CGColorSpace::with_name(Some(unsafe {
        objc2_core_graphics::kCGColorSpaceSRGB
    }))
}

/// Set `flag` when the drawable is shown. The iOS Simulator's drawable has no
/// presented handler; there [`presenting_completion`] stands for it.
pub(crate) fn on_presented(
    cmd: &ProtocolObject<dyn MTLCommandBuffer>,
    drawable: &ProtocolObject<dyn MTLDrawable>,
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    if !objc2::runtime::NSObjectProtocol::respondsToSelector(
        drawable,
        objc2::sel!(addPresentedHandler:),
    ) {
        let block = presenting_completion(flag);
        // SAFETY: D2 keeps executor tables on the GPU thread. Metal copies the live block
        // before the buffer commits; its only capture is the owned, thread-safe flag.
        unsafe { cmd.addCompletedHandler(block2::RcBlock::as_ptr(&block)) };
        return;
    }
    let block = block2::RcBlock::new(move |_: NonNull<ProtocolObject<dyn MTLDrawable>>| {
        flag.store(true, std::sync::atomic::Ordering::Release);
    });
    // SAFETY: D2 keeps executor tables on the GPU thread. Metal copies the live block,
    // whose only capture is an owned, thread-safe first-picture flag.
    unsafe { drawable.addPresentedHandler(block2::RcBlock::as_ptr(&block)) }
}

/// Read the drawable once it leaves the screen queue.
pub(crate) fn record_presented(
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
    // SAFETY: Metal copies the live block. Its owned callback and captures are thread-safe.
    unsafe { drawable.addPresentedHandler(block2::RcBlock::as_ptr(&block)) }
}

pub(crate) type PresentedHandler =
    block2::RcBlock<dyn Fn(NonNull<ProtocolObject<dyn MTLDrawable>>)>;

/// A callback with its own exception boundary on the delivery thread.
pub(crate) fn presented_handler(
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
        finish(shown);
    })
}

/// A command buffer's completed handler.
pub(crate) type CompletedHandler =
    block2::RcBlock<dyn Fn(NonNull<ProtocolObject<dyn MTLCommandBuffer>>)>;

/// The completed handler of the command buffer that presents a drawable without a
/// presented handler. It sets `flag` only when that buffer's status is completed, so
/// there the flag means the presenting command buffer completed without error;
/// whether the picture was shown cannot be observed on such a drawable.
pub(crate) fn presenting_completion(
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> CompletedHandler {
    block2::RcBlock::new(move |cmd: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
        // SAFETY: Metal calls the handler with the live command buffer it was added to.
        if unsafe { cmd.as_ref() }.status() == MTLCommandBufferStatus::Completed {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
    })
}

/// Registers a completion callback invoked when `cmd` finishes on the GPU (`LLP 1258.000` D3).
#[cfg(exact_world_snapshot)]
pub(crate) fn on_completed(
    cmd: &ProtocolObject<dyn MTLCommandBuffer>,
    finish: impl Fn(bool) + Send + Sync + 'static,
) {
    let block = block2::RcBlock::new(move |buf: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
        // SAFETY: Metal invokes the block with the live command buffer it was registered on.
        let ok = unsafe { buf.as_ref() }.status() == MTLCommandBufferStatus::Completed;
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| finish(ok)));
    });
    // SAFETY: Metal copies the live block before `commit()`; all captures are `Send + Sync + 'static`.
    unsafe { cmd.addCompletedHandler(block2::RcBlock::as_ptr(&block)) }
}

/// A window's layer: the view's own `CAMetalLayer`, or one made as a sublayer of
/// the view's layer that follows its bounds and scale. On the main thread only.
#[cfg(target_os = "macos")]
pub(crate) fn layer_in_view(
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
pub(crate) fn metal_layer(layer: &raw_window_metal::Layer) -> Retained<CAMetalLayer> {
    // SAFETY: `Layer::as_ptr` is the live `CAMetalLayer` the layer retains.
    unsafe { Retained::retain(layer.as_ptr().cast::<CAMetalLayer>().as_ptr()) }
        .expect("a window's layer is never null")
}

/// Main owns the window layer's contents gravity and opacity. Pinning the old
/// picture to its corner keeps a bounds change from stretching it.
#[cfg(target_os = "macos")]
pub(crate) fn pin_contents(layer: &CAMetalLayer) {
    // SAFETY: the gravity constant is an immutable NSString Core Animation exports.
    layer.setContentsGravity(unsafe { objc2_quartz_core::kCAGravityTopLeft });
    layer.setOpaque(true);
}

/// Apple's precompiled conversion between pixel formats, with no colour space
/// conversion and alpha kept as it is; none where the device has no such kernels.
pub(crate) fn conversion(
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
pub(crate) fn convert_image(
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

/// Apple's precompiled bilinear upsampler for scaled presentation into a full
/// main-owned drawable (`LLP 1226.002 D1`); none where MPS is unavailable.
pub(crate) fn bilinear_scale(
    device: &ProtocolObject<dyn MTLDevice>,
) -> Option<Retained<objc2_metal_performance_shaders::MPSImageBilinearScale>> {
    use objc2_metal_performance_shaders::{MPSImageBilinearScale, MPSImageEdgeMode};
    // SAFETY: the device is live; the call only reads it.
    if !unsafe { objc2_metal_performance_shaders::MPSSupportsMTLDevice(Some(device)) } {
        return None;
    }
    // SAFETY: `device` is a live `MTLDevice` supporting MPS.
    let scaler =
        unsafe { MPSImageBilinearScale::initWithDevice(MPSImageBilinearScale::alloc(), device) };
    // Clamp-to-edge prevents dark border vignettes when upsampling at corner texels.
    unsafe { scaler.setEdgeMode(MPSImageEdgeMode::Clamp) };
    Some(scaler)
}

/// Bilinearly upsamples `src` (`0 < src.size <= dst.size`) into `dst` on its own
/// MPS encoder of `cmd` without touching `CAMetalLayer.drawableSize`.
pub(crate) fn scale_image(
    scaler: &objc2_metal_performance_shaders::MPSImageBilinearScale,
    cmd: &ProtocolObject<dyn MTLCommandBuffer>,
    src: &ProtocolObject<dyn MTLTexture>,
    dst: &ProtocolObject<dyn MTLTexture>,
) {
    // SAFETY: no other encoder of `cmd` is open; both textures are live and distinct,
    // `src` is readable and `dst` is writable (the layer is not framebuffer-only).
    unsafe { scaler.encodeToCommandBuffer_sourceTexture_destinationTexture(cmd, src, dst) }
}

/// Runs `work` on the main thread: now when this is it, else on the main queue,
/// which the window's event loop drains.
pub(crate) fn on_main(work: impl FnOnce(objc2::MainThreadMarker) + Send + 'static) {
    match objc2::MainThreadMarker::new() {
        Some(main) => work(main),
        None => dispatch2::DispatchQueue::main()
            .exec_async(move || work(objc2::MainThreadMarker::new().expect("main queue"))),
    }
}

/// Takes a window's layer out of its view, on the main thread alone.
pub(crate) fn remove_from_view(layer: &CAMetalLayer) {
    debug_assert!(
        objc2::MainThreadMarker::new().is_some(),
        "a window's layer is taken out of its view on the main thread"
    );
    layer.removeFromSuperlayer();
}

/// How many `CAMetalLayer`s the layer's superlayer holds, on the main thread.
pub(crate) fn metal_layers_beside(layer: &Layer) -> Result<usize, String> {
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
pub(crate) fn shown_as(layer: &Layer) -> Result<Vec<crate::window::ShownAs>, String> {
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
pub(crate) fn session_state() -> Result<crate::window::Session, String> {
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
