use super::*;
use objc2::{AnyThread, DefinedClass, define_class, msg_send, runtime::NSObject};
use objc2_foundation::{NSError, NSString};
use objc2_quartz_core::CAMetalLayer;

define_class!(
    // SAFETY: This double is only sent localizedDescription, with its SDK ABI.
    #[unsafe(super = NSObject)]
    struct ThrowingDescription;
    impl ThrowingDescription {
        #[unsafe(method_id(localizedDescription))]
        fn description(&self) -> Option<Retained<NSString>> {
            CAMetalLayer::new().setMaximumDrawableCount(1);
            unreachable!("invalid drawable count must throw");
        }
    }
);

#[test]
fn seeded_pipeline_callback_delivers_one_error_when_error_description_throws() {
    let fake: Retained<ThrowingDescription> =
        unsafe { msg_send![ThrowingDescription::alloc(), init] };
    let (tx, rx) = mpsc::channel();
    let callback = native("outer test boundary", || {
        send_pipeline_result(
            &tx,
            pipeline_result(
                std::ptr::null_mut(),
                Retained::as_ptr(&fake).cast_mut().cast::<NSError>(),
            ),
        )
    });
    assert_eq!(callback, Ok(true));
    assert!(
        rx.try_recv()
            .unwrap()
            .unwrap_err()
            .contains("Objective-C exception")
    );
    assert!(rx.try_recv().is_err());
}

define_class!(
    // SAFETY: This double is only sent endEncoding, with its SDK ABI.
    #[unsafe(super = NSObject)]
    #[ivars = std::rc::Rc<std::cell::Cell<u8>>]
    struct TwiceRefusingEncoder;
    impl TwiceRefusingEncoder {
        #[unsafe(method(endEncoding))]
        fn end(&self) {
            let count = self.ivars();
            count.set(count.get() + 1);
            if count.get() <= 2 {
                CAMetalLayer::new().setMaximumDrawableCount(1);
            }
        }
    }
);

#[test]
fn seeded_two_close_failures_end_the_session_without_repeated_retains() {
    let attempts = std::rc::Rc::new(std::cell::Cell::new(0));
    let allocated = TwiceRefusingEncoder::alloc().set_ivars(attempts.clone());
    // SAFETY: Only the single simulated selector is used on this encoder.
    let (encoder, weak) = unsafe {
        let fake: Retained<TwiceRefusingEncoder> = msg_send![super(allocated), init];
        let weak = objc2::rc::Weak::from_retained(&fake);
        (
            Retained::cast_unchecked::<ProtocolObject<dyn MTLRenderCommandEncoder>>(fake),
            weak,
        )
    };
    let mut d = MetalDevice::new(Default::default()).unwrap();
    let cmd = d.queue.commandBuffer().unwrap();
    let cleanup = Cleanup::default();
    let scope = EncoderScope {
        cmd: &cmd,
        cleanup: &cleanup,
    };
    let outcome = native("close encoder", || scope.open(encoder).end()).map_err(|reason| Refusal {
        command_index: 0,
        reason,
    });
    assert!(outcome.is_err());
    assert_eq!(attempts.get(), 2);
    d.submit_outcome(SubmissionId(3), cleanup.into_inner(), outcome);
    assert!(matches!(&d.poll()[..], [
        Reply { submission: SubmissionId(3), body: ReplyBody::Fault { reason, .. }, .. },
        Reply { body: ReplyBody::DeviceLost { .. }, .. },
    ] if reason.contains("encoder could not close")));
    d.submit(
        SubmissionId(4),
        &Frame {
            commands: vec![],
            bytes: vec![],
        },
    );
    assert!(matches!(
        &d.poll()[..],
        [Reply {
            body: ReplyBody::Refused(_),
            ..
        }]
    ));
    assert_eq!(attempts.get(), 2);
    d.recover_device().unwrap();
    assert_eq!(attempts.get(), 3);
    assert!(weak.load().is_none());

    // No quarantine on the real SDK path.
    let cmd = d.queue.commandBuffer().unwrap();
    let cleanup = Cleanup::default();
    let scope = EncoderScope {
        cmd: &cmd,
        cleanup: &cleanup,
    };
    native("close real encoder", || {
        scope.open(cmd.blitCommandEncoder().unwrap()).end()
    })
    .unwrap();
    assert!(cleanup.into_inner().is_none());
}

define_class!(
    // SAFETY: This double is only sent status, with its SDK ABI.
    #[unsafe(super = NSObject)]
    #[ivars = Option<bool>]
    struct StatusDouble;
    impl StatusDouble {
        /// Completed, failed, or with none a status whose read raises.
        #[unsafe(method(status))]
        fn status(&self) -> MTLCommandBufferStatus {
            match *self.ivars() {
                Some(true) => MTLCommandBufferStatus::Completed,
                Some(false) => MTLCommandBufferStatus::Error,
                None => {
                    CAMetalLayer::new().setMaximumDrawableCount(1);
                    unreachable!("invalid drawable count must throw");
                }
            }
        }
    }
);

/// A command buffer double of that status, as a completed handler is given it.
fn buffer_of(status: Option<bool>) -> Retained<StatusDouble> {
    let double = StatusDouble::alloc().set_ivars(status);
    unsafe { msg_send![super(double), init] }
}

/// What a completed handler is made from: what it tells its buffer's status to.
type Told = Box<dyn Fn(Option<MTLCommandBufferStatus>) + Send + Sync>;

/// Nothing leaves a completed handler, which Metal calls on a thread of its
/// own: a status whose read raises is told as none, once, and neither a panic
/// nor an exception in what the handler tells stays outside it. `handler`
/// makes the handler from what it tells.
fn nothing_leaves_a_completed_handler(handler: fn(Told) -> CompletedHandler) -> Result<(), String> {
    let called = |buffer: &StatusDouble, handler: &CompletedHandler| {
        let cmd = NonNull::from(buffer).cast::<ProtocolObject<dyn MTLCommandBuffer>>();
        match std::panic::catch_unwind(AssertUnwindSafe(|| {
            native("stand for Metal's thread", || handler.call((cmd,)))
        })) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err("an exception left the completed handler".to_string()),
            Err(_) => Err("a panic left the completed handler".to_string()),
        }
    };
    let unread = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counts = unread.clone();
    let counting = handler(Box::new(move |status| {
        counts.fetch_add(
            usize::from(status.is_none()),
            std::sync::atomic::Ordering::SeqCst,
        );
    }));
    called(&buffer_of(None), &counting)?;
    match unread.load(std::sync::atomic::Ordering::SeqCst) {
        1 => {}
        other => {
            return Err(format!(
                "a status that raised was told as none {other} times"
            ));
        }
    }
    let panics = handler(Box::new(|_| panic!("seeded: what is told panics")));
    called(&buffer_of(Some(false)), &panics)?;
    let raises = handler(Box::new(|_| {
        CAMetalLayer::new().setMaximumDrawableCount(1);
    }));
    called(&buffer_of(Some(true)), &raises)
}

#[test]
fn an_exception_or_a_panic_stays_inside_a_completed_handler() {
    nothing_leaves_a_completed_handler(at_completion).unwrap();
}

/// The wrong handlers: one whose own read raises outside a boundary, and one
/// that tells with no boundary for a panic. One with no boundary for an
/// exception in what it tells ends the process, where no check can refuse it.
#[test]
fn seeded_a_completed_handler_without_a_boundary_is_refused() {
    type Cmd = NonNull<ProtocolObject<dyn MTLCommandBuffer>>;
    let raises = |_: Told| -> CompletedHandler {
        block2::RcBlock::new(|_: Cmd| CAMetalLayer::new().setMaximumDrawableCount(1))
    };
    let refusal = nothing_leaves_a_completed_handler(raises).unwrap_err();
    assert!(refusal.contains("an exception left"), "{refusal}");
    let unwinds = |told: Told| -> CompletedHandler {
        block2::RcBlock::new(move |cmd: Cmd| {
            // SAFETY: the double the check calls the handler with is live.
            let status = native("read", || unsafe { cmd.as_ref() }.status()).ok();
            let _ = native("tell", || told(status));
        })
    };
    let refusal = nothing_leaves_a_completed_handler(unwinds).unwrap_err();
    assert!(refusal.contains("a panic left"), "{refusal}");
}

/// Where a drawable has no presented handler, a presenting command buffer that
/// failed does not set the first-picture flag and one that completed does; and
/// on a real buffer the handler sets it once the buffer completes. The seed, a
/// handler that ignores the status, sets it for the failed buffer.
#[test]
fn a_failed_presenting_buffer_sets_no_first_picture() {
    type Flag = std::sync::Arc<std::sync::atomic::AtomicBool>;
    let called = |completed: bool, handler: &dyn Fn(Flag) -> CompletedHandler| {
        let flag = Flag::default();
        let double = buffer_of(Some(completed));
        let cmd = NonNull::from(&*double).cast::<ProtocolObject<dyn MTLCommandBuffer>>();
        handler(flag.clone()).call((cmd,));
        flag.load(std::sync::atomic::Ordering::Acquire)
    };
    assert!(!called(false, &presenting_completion));
    assert!(called(true, &presenting_completion));
    let seed = |flag: Flag| -> CompletedHandler {
        block2::RcBlock::new(move |_: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
            flag.store(true, std::sync::atomic::Ordering::Release);
        })
    };
    assert!(
        called(false, &seed),
        "the seed sets the flag for a failed buffer"
    );
    let device = MTLCreateSystemDefaultDevice().unwrap();
    let cmd = device.newCommandQueue().unwrap().commandBuffer().unwrap();
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let block = presenting_completion(flag.clone());
    unsafe { cmd.addCompletedHandler(block2::RcBlock::as_ptr(&block)) };
    cmd.commit();
    cmd.waitUntilCompleted();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !flag.load(std::sync::atomic::Ordering::Acquire) {
        assert!(
            std::time::Instant::now() < deadline,
            "a completed buffer sets the flag"
        );
        std::thread::yield_now();
    }
}
