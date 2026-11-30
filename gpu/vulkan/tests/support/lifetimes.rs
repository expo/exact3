//! Failures injected at the FFI boundary. No object is released while the queue may still use
//! it: the counts of Vulkan objects, memory blocks and command buffers released stay put from
//! the failure until completion or lost-device teardown, and validation stays clean.
use crate::{corpus::replay, ffi::Point, tests::clear, *};

const LOST: vk::Result = vk::Result::ERROR_DEVICE_LOST;

fn open() -> VulkanDevice {
    let validation = std::env::var_os("EXACT_VULKAN_VALIDATION").is_some();
    let mut d = VulkanDevice::open(Capabilities::default(), validation, true).unwrap();
    replay(&mut d, SubmissionId(1), &clear([1., 0., 0., 1.]));
    d
}

fn frame(commands: Vec<Command>, bytes: Vec<u8>) -> Frame {
    Frame { commands, bytes }
}

fn read(into: u64) -> Frame {
    frame(
        vec![Command::ReadTexture {
            texture: Handle::new(0, 1),
            into,
        }],
        vec![],
    )
}

/// A frame that stages a new buffer, uploads to it and reads the texture back.
fn staged(index: u32) -> Frame {
    frame(
        vec![
            Command::CreateBuffer(
                Handle::new(index, 1),
                BufferDesc {
                    size: 64,
                    usage: BufferUsage::COPY_DST,
                },
            ),
            Command::WriteBuffer {
                buffer: Handle::new(index, 1),
                offset: 0,
                bytes: ByteRange {
                    offset: 0,
                    length: 16,
                },
            },
            Command::ReadTexture {
                texture: Handle::new(0, 1),
                into: 9,
            },
        ],
        vec![7; 16],
    )
}

fn counts(d: &VulkanDevice) -> (u64, u64) {
    let trace = d.cx.trace.borrow();
    (trace.created, trace.destroyed)
}

/// Asserts that whatever was released since `before` was made since then, by the refused
/// frame, so nothing older that the queue may use was released.
fn released_only_new(d: &VulkanDevice, before: (u64, u64)) {
    let (created, destroyed) = counts(d);
    assert!(
        destroyed - before.1 <= created - before.0,
        "released {} objects, made {}",
        destroyed - before.1,
        created - before.0
    );
}

/// A lost device stays lost: every later completion query and wait reports it.
fn lost(at: Point) -> Vec<(Point, vk::Result, u32)> {
    vec![
        (at, LOST, 1),
        (Point::Completed, LOST, u32::MAX),
        (Point::Wait, LOST, u32::MAX),
    ]
}

fn bodies(d: &mut VulkanDevice) -> Vec<(u64, ReplyBody)> {
    d.poll()
        .into_iter()
        .map(|r| (r.submission.0, r.body))
        .collect()
}

/// Drops the device and returns the release count after it and the retained diagnostics.
fn teardown(d: VulkanDevice) -> (u64, Vec<String>) {
    let cx = d.cx.clone();
    let log = cx.diagnostic_log();
    drop(d);
    let released = cx.trace.borrow().destroyed;
    let messages = log.lock().unwrap().clone();
    (released, messages)
}

fn lost_then_refused(replies: &[(u64, ReplyBody)], faulted: Option<u64>, refused: u64) {
    let fault = replies
        .iter()
        .filter(|(_, b)| matches!(b, ReplyBody::Fault { .. }))
        .map(|(s, _)| *s)
        .collect::<Vec<_>>();
    assert_eq!(
        fault,
        faulted.into_iter().collect::<Vec<_>>(),
        "{replies:?}"
    );
    assert!(
        replies
            .iter()
            .any(|(s, b)| *s == 0 && matches!(b, ReplyBody::DeviceLost { generation: 1 })),
        "{replies:?}"
    );
    assert!(
        replies
            .iter()
            .any(|(s, b)| *s == refused && matches!(b, ReplyBody::Refused(_))),
        "{replies:?}"
    );
    assert!(
        !replies
            .iter()
            .any(|(s, b)| *s == refused && matches!(b, ReplyBody::Fault { .. })),
        "the new submission is refused, not faulted: {replies:?}"
    );
}

#[test]
fn a_submit_that_reports_loss_keeps_its_work_until_teardown() {
    let mut d = open();
    d.cx.trace.borrow_mut().faults = lost(Point::Submit);
    let before = counts(&d);
    d.submit(SubmissionId(2), &staged(1));
    let replies = bodies(&mut d);
    assert_eq!(
        counts(&d).1,
        before.1,
        "nothing is released at a lost submit"
    );
    lost_then_refused(&replies, None, 2);
    assert_eq!((d.flight.len(), d.retired.len()), (1, 1));
    d.cx.trace.borrow_mut().faults.clear();
    let (released, messages) = teardown(d);
    assert!(released > before.1, "teardown releases the work");
    assert!(messages.is_empty(), "{}", messages.join("\n"));
}

#[test]
fn a_submit_that_fails_otherwise_releases_its_unsubmitted_work() {
    let mut d = open();
    d.cx.trace.borrow_mut().faults = vec![(Point::Begin, vk::Result::ERROR_OUT_OF_HOST_MEMORY, 1)];
    let before = counts(&d);
    d.submit(SubmissionId(2), &staged(1));
    let replies = bodies(&mut d);
    assert!(counts(&d).1 > before.1, "the staged buffer is released");
    assert!(
        matches!(&replies[..], [(2, ReplyBody::Refused(_))]),
        "{replies:?}"
    );
    replay(&mut d, SubmissionId(3), &staged(1));
    let (_, messages) = teardown(d);
    assert!(messages.is_empty(), "{}", messages.join("\n"));
}

#[test]
fn a_failed_wait_at_teardown_keeps_everything_the_queue_may_use() {
    for fail in [
        None,
        Some(vk::Result::ERROR_OUT_OF_HOST_MEMORY),
        Some(vk::Result::TIMEOUT),
    ] {
        let mut d = open();
        d.cx.trace.borrow_mut().held = Some((d.serial, u32::MAX));
        d.submit(SubmissionId(2), &staged(1));
        if let Some(result) = fail {
            d.cx.trace.borrow_mut().faults = vec![(Point::Idle, result, 1)];
        }
        let before = counts(&d).1;
        let (released, _) = teardown(d);
        if fail == Some(vk::Result::TIMEOUT) {
            assert_eq!(released, before, "a missed bound releases nothing");
        } else {
            assert!(released > before, "a completed wait releases the work");
        }
    }
}

fn loss_while_recording(point: Point, completed_first: bool) {
    let mut d = open();
    if !completed_first {
        d.cx.trace.borrow_mut().held = Some((d.serial, u32::MAX));
    }
    d.submit(SubmissionId(2), &read(2));
    if completed_first {
        d.cx.wait(d.serial).unwrap();
    }
    // Completion read before the loss is still published; otherwise the loss is sticky.
    d.cx.trace.borrow_mut().faults = if completed_first {
        vec![(point, LOST, 1)]
    } else {
        lost(point)
    };
    let before = counts(&d);
    d.submit(SubmissionId(3), &staged(1));
    let replies = bodies(&mut d);
    assert!(d.loss.is_some());
    if completed_first {
        assert!(
            replies
                .iter()
                .any(|(s, b)| *s == 2 && matches!(b, ReplyBody::Readback { .. })),
            "what completed is published: {replies:?}"
        );
        lost_then_refused(&replies, None, 3);
    } else {
        released_only_new(&d, before);
        lost_then_refused(&replies, Some(2), 3);
    }
    d.cx.trace.borrow_mut().held = None;
    d.cx.trace.borrow_mut().faults.clear();
    d.recover_device().unwrap();
    assert_eq!(d.generation(), 2);
    let messages = d.take_validation_messages();
    assert!(messages.is_empty(), "{}", messages.join("\n"));
}

#[test]
fn loss_while_staging_faults_the_oldest_and_recovers() {
    loss_while_recording(Point::Allocate, false);
    loss_while_recording(Point::Allocate, true);
}

#[test]
fn loss_while_encoding_faults_the_oldest_and_recovers() {
    loss_while_recording(Point::Begin, false);
    loss_while_recording(Point::Begin, true);
}

fn fourth_frame(
    faults: Vec<(Point, vk::Result, u32)>,
    waits: u32,
) -> (VulkanDevice, Vec<(u64, ReplyBody)>) {
    let mut d = open();
    d.cx.trace.borrow_mut().held = Some((d.serial, waits));
    for id in 2..5 {
        d.submit(SubmissionId(id), &read(id));
    }
    assert_eq!(d.flight.len(), 3);
    d.cx.trace.borrow_mut().faults = faults;
    let before = counts(&d);
    d.submit(SubmissionId(5), &read(5));
    let replies = bodies(&mut d);
    if d.loss.is_some() {
        assert_eq!(counts(&d).1, before.1, "nothing in flight is released");
        let mut trace = d.cx.trace.borrow_mut();
        trace.faults.clear();
        trace.held = None;
    }
    (d, replies)
}

#[test]
fn loss_while_waiting_for_the_fourth_frame_faults_the_oldest() {
    let (d, replies) = fourth_frame(lost(Point::Wait), u32::MAX);
    lost_then_refused(&replies, Some(2), 5);
    let (_, messages) = teardown(d);
    assert!(messages.is_empty(), "{}", messages.join("\n"));
}

/// The fourth frame waits for the oldest and is committed. The four readbacks then arrive
/// under their own submissions, in submission order, whenever each completes: the wait
/// establishes only that the oldest finished.
#[test]
fn a_slow_oldest_frame_is_waited_for() {
    let (mut d, mut replies) = fourth_frame(vec![], 0);
    assert!(d.loss.is_none(), "{replies:?}");
    assert!(
        replies
            .iter()
            .any(|(s, b)| *s == 5 && matches!(b, ReplyBody::Committed)),
        "{replies:?}"
    );
    let readbacks = |replies: &[(u64, ReplyBody)]| {
        replies
            .iter()
            .filter(|(_, b)| matches!(b, ReplyBody::Readback { .. }))
            .map(|(s, _)| *s)
            .collect::<Vec<_>>()
    };
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while readbacks(&replies).len() < 4 && std::time::Instant::now() < end {
        replies.extend(bodies(&mut d));
    }
    assert_eq!(readbacks(&replies), [2, 3, 4, 5], "{replies:?}");
    let mut order = crate::corpus::Order::default();
    replies.iter().for_each(|(s, b)| order.check(*s, b));
    replay(&mut d, SubmissionId(6), &read(6));
}

#[test]
fn an_oldest_frame_past_the_limit_is_faulted_and_the_device_lost() {
    let (d, replies) = fourth_frame(vec![], u32::MAX);
    lost_then_refused(&replies, Some(2), 5);
    assert!(
        replies.iter().any(
            |(_, b)| matches!(b, ReplyBody::Fault { reason, .. } if reason.contains("timed out"))
        ),
        "{replies:?}"
    );
    let (_, messages) = teardown(d);
    assert!(messages.is_empty(), "{}", messages.join("\n"));
}

/// The order check refuses a completion reply delivered after a younger submission's.
#[test]
#[should_panic(expected = "2 completed before its commit or after a younger one")]
fn seeded_completion_out_of_submission_order_is_refused() {
    let done = || ReplyBody::Fault {
        command_index: None,
        reason: String::new(),
    };
    let mut order = crate::corpus::Order::default();
    for (id, body) in [
        (2, ReplyBody::Committed),
        (3, ReplyBody::Committed),
        (3, done()),
        (2, done()),
    ] {
        order.check(id, &body);
    }
}

#[path = "second_frame.rs"]
mod second_frame;
