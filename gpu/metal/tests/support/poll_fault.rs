#![allow(unsafe_code)]
use super::*;
use objc2::{AnyThread, DefinedClass, define_class, msg_send, runtime::NSObject};
use objc2_quartz_core::CAMetalLayer;

define_class!(
    // SAFETY: A test-only NSObject supplying the one selector poll reads.
    #[unsafe(super = NSObject)]
    struct ThrowingEvent;
    impl ThrowingEvent {
        #[unsafe(method(signaledValue))]
        fn signaled_value(&self) -> u64 {
            CAMetalLayer::new().setMaximumDrawableCount(1);
            unreachable!("invalid drawable count must throw");
        }
    }
);

const TEXTURE: Handle<Texture> = Handle::new(0, 1);

fn recording() -> Frame {
    Frame {
        commands: vec![
            Command::CreateTexture(
                TEXTURE,
                TextureDesc {
                    size: Size {
                        width: 1,
                        height: 1,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::ReadTexture {
                texture: TEXTURE,
                into: 0,
            },
        ],
        bytes: vec![],
    }
}

#[test]
fn native_poll_exception_preserves_readback_and_handles() {
    let mut d = MetalDevice::new(Default::default()).unwrap();
    let frame = recording();
    let read = frame.commands[1].clone();
    d.submit(SubmissionId(1), &frame);
    assert_eq!(d.flight.len(), 1);
    // SAFETY: The superclass initializes the allocated test event. Its only
    // protocol message is signaledValue and has the SDK signature.
    let throws: Retained<ThrowingEvent> = unsafe { msg_send![ThrowingEvent::alloc(), init] };
    let throws = unsafe { Retained::cast_unchecked(throws) };
    let event = std::mem::replace(&mut d.event, throws);
    let replies = d.poll();
    assert!(matches!(&replies[..], [
        Reply { body: ReplyBody::Committed, .. },
        Reply { submission: SubmissionId(1), body: ReplyBody::Fault { reason, .. }, .. },
    ] if reason.contains("poll: Objective-C exception")));
    assert_eq!(d.flight.len(), 1);
    assert_eq!(d.generation(), 1);
    d.event = event;
    let finish = |d: &mut MetalDevice| {
        assert!(d.event.waitUntilSignaledValue_timeoutMS(d.serial, 5000));
        let replies = d.poll();
        assert!(
            replies
                .iter()
                .any(|r| matches!(&r.body, ReplyBody::Readback { bytes, .. } if bytes == &[0; 4]))
        );
    };
    finish(&mut d);
    d.submit(
        SubmissionId(2),
        &Frame {
            commands: vec![read],
            bytes: vec![],
        },
    );
    finish(&mut d);
}

define_class!(
    // SAFETY: The test double implements the two SDK selectors used during
    // inspection. The retained real command buffer still owns the GPU work.
    #[unsafe(super = NSObject)]
    #[ivars = bool]
    struct FailedInspection;
    impl FailedInspection {
        #[unsafe(method(status))]
        fn status(&self) -> MTLCommandBufferStatus {
            if *self.ivars() {
                CAMetalLayer::new().setMaximumDrawableCount(1);
            }
            MTLCommandBufferStatus::Error
        }

        #[unsafe(method_id(error))]
        fn error(&self) -> Option<Retained<objc2_foundation::NSError>> {
            None
        }
    }
);

#[test]
fn completed_prefix_precedes_the_younger_gpu_fault() {
    reap_two_frames(false);
}

#[test]
fn synchronous_inspection_fault_names_the_younger_frame_and_can_retry() {
    reap_two_frames(true);
}

fn reap_two_frames(throws: bool) {
    let mut d = MetalDevice::new(Default::default()).unwrap();
    d.submit(SubmissionId(1), &recording());
    let first = d.flight.pop_front().unwrap();
    d.submit(
        SubmissionId(2),
        &Frame {
            commands: vec![Command::ReadTexture {
                texture: TEXTURE,
                into: 1,
            }],
            bytes: vec![],
        },
    );
    assert!(d.event.waitUntilSignaledValue_timeoutMS(d.serial, 5000));
    d.flight.push_front(first);
    assert_eq!(d.flight.len(), 2);
    assert_eq!(
        d.replies.drain(..).map(|r| r.body).collect::<Vec<_>>(),
        [ReplyBody::Committed, ReplyBody::Committed]
    );

    let allocated = FailedInspection::alloc().set_ivars(throws);
    // SAFETY: Only the test double's two ABI-matched SDK selectors are called.
    let real = unsafe {
        let fake: Retained<FailedInspection> = msg_send![super(allocated), init];
        std::mem::replace(&mut d.flight[1].cmd, Retained::cast_unchecked(fake))
    };
    let replies = d.poll();
    assert!(
        matches!(&replies[0], Reply {
        submission: SubmissionId(1), body: ReplyBody::Readback { id: 0, bytes, .. }, ..
    } if bytes == &[0; 4]),
        "{replies:?}"
    );
    assert!(
        matches!(&replies[1], Reply {
        submission: SubmissionId(2), body: ReplyBody::Fault { reason, .. }, ..
    } if reason.contains(if throws { "Objective-C exception" } else { "command buffer failed" })),
        "{replies:?}"
    );
    if throws {
        assert_eq!(replies.len(), 2);
        assert_eq!(d.flight.len(), 1);
        assert!(!d.lost);
        d.flight[0].cmd = real;
        assert!(matches!(&d.poll()[..], [
            Reply { submission: SubmissionId(2), body: ReplyBody::Readback { id: 1, bytes, .. }, .. }
        ] if bytes == &[0; 4]));
        assert!(d.poll().is_empty());
    } else {
        assert!(matches!(
            &replies[2..],
            [Reply {
                body: ReplyBody::DeviceLost { generation: 1 },
                ..
            }]
        ));
        assert!(d.lost && d.flight.is_empty());
    }
}
