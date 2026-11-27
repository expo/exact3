use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Seed {
    None,
    ExtraBuffer,
    ReuseBeforeCompletion,
    SkipBufferZero,
    KeepStagedBuffer,
}

pub(super) fn extra_buffer(d: &mut MetalDevice) {
    let cmd = d.queue.commandBuffer().unwrap();
    d.count.command_buffers_created(1);
    cmd.commit();
    d.count.command_buffers_committed(1);
    cmd.waitUntilCompleted();
    assert_eq!(cmd.status(), MTLCommandBufferStatus::Completed);
}

pub(super) fn poison_new_buffer(buffer: &ProtocolObject<dyn MTLBuffer>) {
    // Do not depend on the driver handing out dirty memory.
    ffi::write(buffer, 0, &[0xA5; 4][..buffer.length().min(4)]);
}

fn frame(commands: Vec<Command>) -> Frame {
    Frame {
        commands,
        bytes: vec![],
    }
}

fn create(i: u32) -> Command {
    Command::CreateBuffer(
        Handle::new(i, 1),
        BufferDesc {
            size: 4,
            usage: BufferUsage::COPY_DST,
        },
    )
}

fn upload(i: u32) -> Frame {
    Frame {
        commands: vec![Command::WriteBuffer {
            buffer: Handle::new(i, 1),
            offset: 0,
            bytes: ByteRange {
                offset: 0,
                length: 4,
            },
        }],
        bytes: vec![42; 4],
    }
}

fn device() -> MetalDevice {
    MetalDevice::new(Capabilities::default()).unwrap()
}

fn submit(d: &mut MetalDevice, number: u64, f: &Frame) -> ReplyBody {
    let id = SubmissionId(number);
    d.submit(id, f);
    let mut replies = d.poll();
    assert_eq!(replies.len(), 1, "{replies:?}");
    let reply = replies.pop().unwrap();
    assert_eq!((reply.submission, reply.generation), (id, 1));
    reply.body
}

fn commit(d: &mut MetalDevice, n: u64, f: &Frame) {
    assert_eq!(submit(d, n, f), ReplyBody::Committed);
}

#[test]
fn empty_frame_commits_nothing() {
    let mut d = device();
    let empty = frame(vec![]);
    for id in 1..=600 {
        commit(&mut d, id, &empty);
    }
    commit(
        &mut d,
        601,
        &frame(vec![Command::CreatePipelineLayout(
            Handle::new(0, 1),
            vec![],
        )]),
    );
    commit(&mut d, 602, &frame(vec![create(0)]));
    commit(
        &mut d,
        603,
        &frame(vec![Command::Destroy(Kind::Buffer, Handle::new(0, 1))]),
    );
    let calls = d.counters();
    assert_eq!(
        (
            calls.command_buffers_created,
            calls.command_buffers_committed,
            calls.events_signaled
        ),
        (0, 0, 0)
    );
}

fn check_command_buffers(seed: Seed, work: bool) -> Result<(), (u64, u64, u64)> {
    let mut d = device();
    commit(&mut d, 1, &frame(vec![create(0)]));
    d.seed = seed;
    let f = if work { upload(0) } else { frame(vec![]) };
    commit(&mut d, 2, &f);
    let c = d.frame_record().calls;
    let actual = (
        c.command_buffers_created,
        c.command_buffers_committed,
        c.events_signaled,
    );
    let n = u64::from(work);
    (actual == (n, n, n)).then_some(()).ok_or(actual)
}

#[test]
fn seeded_extra_native_command_buffer_is_refused() {
    for work in [false, true] {
        let n = u64::from(work);
        assert_eq!(check_command_buffers(Seed::None, work), Ok(()));
        let actual = check_command_buffers(Seed::ExtraBuffer, work);
        assert_eq!(actual, Err((n + 1, n + 1, n)));
        eprintln!("command-buffer law ({n} expected) refused {actual:?}");
    }
}

fn check_held_completion(seed: Seed) -> Result<(), (u64, u64)> {
    let mut d = device();
    commit(&mut d, 1, &frame(vec![create(0), create(1)]));
    d.hold_completion_at(Some(0));
    commit(&mut d, 2, &upload(0));
    // The test advances the native event but not the value the executor may reap.
    // The seed must not depend on races or recycle memory still in use by the GPU.
    assert!(d.event.waitUntilSignaledValue_timeoutMS(d.serial, 5000));
    d.seed = seed;
    commit(
        &mut d,
        3,
        &frame(vec![Command::Destroy(Kind::Buffer, Handle::new(0, 1))]),
    );
    commit(&mut d, 4, &upload(1));
    let c = d.counters();
    let actual = (c.objects_retired, c.staging_allocations);
    (actual == (0, 2)).then_some(()).ok_or(actual)
}

#[test]
fn seeded_reuse_before_held_completion_is_refused() {
    assert_eq!(check_held_completion(Seed::None), Ok(()));
    let actual = check_held_completion(Seed::ReuseBeforeCompletion);
    assert_eq!(actual, Err((1, 1)));
    eprintln!("held completion refused (retired objects, staging allocations) {actual:?}");
}

fn check_zero(seed: Seed) -> Result<(), Vec<u8>> {
    let mut d = device();
    d.seed = seed;
    commit(&mut d, 1, &frame(vec![create(0)]));
    let Object::Buffer(buffer) = &d.resources[&(Kind::Buffer as u32, 0)] else {
        panic!("committed buffer is missing");
    };
    let bytes = ffi::read(buffer, 4, 4, 1);
    (bytes == [0; 4]).then_some(()).ok_or(bytes)
}

#[test]
fn seeded_skipped_buffer_zero_is_refused() {
    assert_eq!(check_zero(Seed::None), Ok(()));
    let Err(bytes) = check_zero(Seed::SkipBufferZero) else {
        panic!("uninitialized native buffer passed");
    };
    assert_eq!(bytes, [0xA5; 4]);
    eprintln!("zero initialization refused {bytes:?}");
}

fn check_allocation_refusal(seed: Seed) -> Result<(), &'static str> {
    let mut d = device();
    d.seed = seed;
    d.fail_nth_allocation(2);
    assert!(
        matches!(submit(&mut d, 1, &frame(vec![create(0), create(1)])),
            ReplyBody::Refused(r) if r.command_index == 1 && r.reason == "injected allocation failure")
    );
    assert_eq!(d.frame_record().calls.command_buffers_created, 0);
    assert!(matches!(submit(&mut d, 2, &upload(0)),
        ReplyBody::Refused(r) if r.reason.contains("unknown")));
    if !d.failed_buffer_released() {
        return Err("the aborted frame kept a staged native buffer");
    }
    commit(&mut d, 3, &frame(vec![create(0), create(1)]));
    commit(&mut d, 4, &upload(1));
    Ok(())
}

#[test]
fn seeded_retained_creation_after_abort_is_refused() {
    assert_eq!(check_allocation_refusal(Seed::None), Ok(()));
    let actual = check_allocation_refusal(Seed::KeepStagedBuffer);
    assert_eq!(actual, Err("the aborted frame kept a staged native buffer"));
    eprintln!("creation rollback refused {actual:?}");
}
