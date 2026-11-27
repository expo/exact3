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
