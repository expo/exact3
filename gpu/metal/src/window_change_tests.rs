//! A window's layer as its state changes (LLP 1187 D4.2): a stopped link that
//! has let go leaves an acquire on `nextDrawable`, never refused; a drawable
//! held before a resize is not presented after it; a surface's snapshot serves
//! only a source of its own format; and a command buffer the GPU could not run
//! replies its fault and then the lost device, in one poll.
use super::pacing_tests::{self, PacingSeed};
use super::tests::Seed;
use super::window_tests::wait;
use super::*;
use objc2_quartz_core::CAMetalLayer;
use std::time::{Duration, Instant};

const SURFACE: SurfaceId = pacing_tests::SURFACE;
const SIDE: u32 = 8;

fn frame(commands: Vec<Command>, bytes: Vec<u8>) -> Frame {
    Frame { commands, bytes }
}

/// Each pixel's bytes: a gradient no two pixels share, `side` pixels a side.
fn picture(side: u32) -> Vec<u8> {
    (0..side * side)
        .flat_map(|i| {
            [
                (i * 4) as u8,
                255u32.wrapping_sub(i * 3) as u8,
                (i * 7 % 256) as u8,
                255,
            ]
        })
        .collect()
}

/// A window's device and its layer, `SIDE` pixels a side, not paced.
fn window(seed: Seed) -> Result<MetalDevice, String> {
    let mut d = MetalDevice::new(Capabilities::default())?;
    d.seed = seed;
    d.convert_presents()?;
    let config = MetalSurfaceConfig {
        width: SIDE,
        height: SIDE,
        format: crate::WINDOW_FORMAT,
        allows_next_drawable_timeout: true,
    };
    d.attach_metal_layer(SURFACE, CAMetalLayer::new(), config)?;
    Ok(d)
}

/// Creates texture `index` of `format`, `side` pixels a side, holding `bytes`.
fn create(index: u32, format: Format, side: u32, bytes: ByteRange) -> [Command; 2] {
    let texture = Handle::new(index, 1);
    let desc = TextureDesc {
        size: Size {
            width: side,
            height: side,
        },
        samples: SampleCount::One,
        usage: TextureUsage::COPY_DST | TextureUsage::COPY_SRC | TextureUsage::RENDER_ATTACHMENT,
        format,
        layers: 0,
    };
    let rect = Rect {
        x: 0,
        y: 0,
        width: side,
        height: side,
    };
    [
        Command::CreateTexture(texture, desc),
        Command::WriteTexture(texture, rect, bytes, side * 4, 0),
    ]
}

fn present(index: u32) -> Command {
    Command::Present {
        target: PresentTarget::Surface {
            surface: SURFACE,
            texture: Handle::new(index, 1),
        },
    }
}

/// A link stopped while its first update's callback is held has not let go: an acquire then
/// holds nothing and refuses nothing, and a restart is refused. Once it has
/// let go, while the stored state still says stopping, an acquire takes the
/// layer's `nextDrawable` and the present shows it.
fn a_stopped_link_settles(seed: Seed) -> Result<(), String> {
    let Some(mut d) = pacing_tests::paced(PacingSeed::HoldUpdate) else {
        return Ok(());
    };
    d.seed = seed;
    let shared = d.pacer(SURFACE)?.shared.clone();
    if pacing_tests::first_update(&shared)?.is_none() {
        return Ok(());
    }
    if d.next_display_update(SURFACE, Duration::from_millis(20))?
        .is_some()
    {
        return Err("a held link delivered an update".into());
    }
    if !matches!(d.metal_pacing(SURFACE), Some(Pacing::Stopping(_))) {
        return Err(format!(
            "a held link was not left stopping: {:?}",
            d.metal_pacing(SURFACE)
        ));
    }
    if d.acquire_drawable(SURFACE, Duration::from_millis(250))? {
        return Err("a drawable was acquired while the link held the layer".into());
    }
    match d.pace_metal_layer(SURFACE, None) {
        Err(reason) if reason.contains("has not let go") => {}
        other => {
            return Err(format!(
                "a restart while the link holds the layer: {other:?}"
            ));
        }
    }
    shared.hold.open();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !matches!(d.metal_pacing(SURFACE), Some(Pacing::NextDrawable(_))) {
        if Instant::now() > deadline {
            return Err("the stopped link never let go".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    if !matches!(d.layers[&SURFACE].pacing, pacing::Paced::Stopping(..)) {
        return Err("the stored state settled before the acquire".into());
    }
    if !d.acquire_drawable(SURFACE, Duration::from_millis(250))? {
        return Err("no drawable after the link let go".into());
    }
    if !matches!(d.layers[&SURFACE].pacing, pacing::Paced::Off(_)) {
        return Err("the acquire left the stored state stopping".into());
    }
    let id = SubmissionId(d.serial + 1);
    let replies = pacing_tests::submit_and_wait(&mut d, &pacing_tests::frame_presenting());
    presented_once(&replies, id, d.generation())
        .map_err(|why| format!("the present after the link let go: {why}"))
}

/// What answers a frame that presented one picture on a drawable: its
/// commit, and at most one answer for the picture, which may come with the
/// commit. The answer is whatever the drawable's handler says: shown, not
/// reported (at once in the Simulator, whose drawable gives no presented
/// time), or presented and never shown, as on a layer in no window. Each is
/// of that submission in that generation. The surface form of a skip is no
/// answer: it says the present found no drawable.
fn presented_once(replies: &[Reply], id: SubmissionId, generation: u32) -> Result<(), String> {
    let (mut commits, mut answers) = (0, 0);
    for reply in replies {
        let count = match &reply.body {
            ReplyBody::Committed => &mut commits,
            ReplyBody::Presentation(_) => &mut answers,
            _ => return Err(format!("{reply:?} is no answer to a picture")),
        };
        if (reply.submission, reply.generation) != (id, generation) {
            return Err(format!(
                "{reply:?} is not of {id:?} in generation {generation}"
            ));
        }
        *count += 1;
    }
    match (commits, answers) {
        (1, 0 | 1) => Ok(()),
        other => Err(format!("(commits, answers) {other:?} in {replies:?}")),
    }
}

/// The wrong answers: a second one for the picture, one of another frame or
/// generation, a picture with no commit, and a present that found no drawable.
#[test]
fn seeded_a_second_answer_or_one_of_another_frame_is_refused() {
    let reply = |submission: u64, generation: u32, body: ReplyBody| Reply {
        submission: SubmissionId(submission),
        generation,
        body,
    };
    let unreported = || ReplyBody::Presentation(Presentation::NotReported);
    let shown = || ReplyBody::Presentation(Presentation::Presented { at: 9 });
    let unseen = || ReplyBody::Presentation(Presentation::PresentSkipped);
    let commit = || reply(4, 1, ReplyBody::Committed);
    let judged = |replies: &[Reply]| presented_once(replies, SubmissionId(4), 1);
    judged(&[commit()]).unwrap();
    judged(&[commit(), reply(4, 1, unreported())]).unwrap();
    judged(&[reply(4, 1, shown()), commit()]).unwrap();
    judged(&[commit(), reply(4, 1, unseen())]).unwrap();
    for wrong in [
        vec![commit(), reply(4, 1, shown()), reply(4, 1, unreported())],
        vec![commit(), reply(3, 1, shown())],
        vec![commit(), reply(4, 2, shown())],
        vec![commit(), reply(3, 1, ReplyBody::Committed)],
        vec![reply(4, 1, shown())],
        vec![commit(), reply(4, 1, unseen()), reply(4, 1, unseen())],
        vec![
            commit(),
            reply(4, 1, ReplyBody::PresentSkipped { surface: SURFACE }),
        ],
    ] {
        assert!(judged(&wrong).is_err(), "taken as one answer: {wrong:?}");
    }
}

#[test]
fn an_acquire_after_a_stopped_link_let_go_takes_next_drawable() {
    a_stopped_link_settles(Seed::None).unwrap();
}

#[test]
fn seeded_an_acquire_that_leaves_the_state_stopping_is_refused() {
    // The check it seeds does not run where no display link runs: nor does this.
    if !pacing_tests::runs_here() {
        return;
    }
    let refusal = a_stopped_link_settles(Seed::LeavesStopping).unwrap_err();
    assert!(
        refusal.contains("paced by the executor's display link"),
        "{refusal}"
    );
}

/// A drawable acquired before a resize to twice the side is not presented: the
/// present after the resize reads back a drawable of the new extent.
fn a_resize_presents_no_stale_drawable(seed: Seed) -> Result<(), String> {
    let mut d = window(seed)?;
    let small = picture(SIDE);
    let bytes = ByteRange {
        offset: 0,
        length: small.len() as u32,
    };
    let made = create(1, Format::Rgba8Unorm, SIDE, bytes);
    d.submit(SubmissionId(1), &frame(made.to_vec(), small));
    wait(&mut d, 1, None)?;
    if !d.acquire_drawable(SURFACE, Duration::from_secs(1))? {
        return Err("no drawable before the resize".into());
    }
    d.resize_metal_layer(SURFACE, SIDE * 2, SIDE * 2)?;
    let large = picture(SIDE * 2);
    let bytes = ByteRange {
        offset: 0,
        length: large.len() as u32,
    };
    let mut commands = create(2, Format::Rgba8Unorm, SIDE * 2, bytes).to_vec();
    commands.push(present(2));
    d.read_window(SURFACE, 9)?;
    d.submit(SubmissionId(2), &frame(commands, large.clone()));
    let (skipped, read) = wait(&mut d, 2, Some(9))?;
    let read = read
        .filter(|_| !skipped)
        .ok_or("the present after the resize showed nothing")?;
    match read.len() == large.len() {
        true => Ok(()),
        false => Err(format!(
            "the drawable presented after the resize holds {} pixels, not the new extent's {}",
            read.len() / 4,
            large.len() / 4
        )),
    }
}

#[test]
fn a_drawable_held_across_a_resize_is_not_presented() {
    a_resize_presents_no_stale_drawable(Seed::None).unwrap();
}

#[test]
fn seeded_a_resize_that_presents_the_drawable_held_before_it_is_refused() {
    let refusal = a_resize_presents_no_stale_drawable(Seed::PresentsStale).unwrap_err();
    assert!(refusal.contains("not the new extent's"), "{refusal}");
}

/// Presents sources of `formats` in turn to one layer, each in a frame that
/// writes the source again after its present, so the present takes the
/// surface's snapshot; each drawable read back is its source's picture.
fn snapshots_follow_the_source(formats: [Format; 2], seed: Seed) -> Result<(), String> {
    let mut d = window(seed)?;
    for (at, format) in formats.into_iter().enumerate() {
        let index = 10 + at as u32;
        let shown = picture(SIDE);
        let length = shown.len() as u32;
        let bytes = [shown.clone(), vec![0; shown.len()]].concat();
        let mut commands = create(index, format, SIDE, ByteRange { offset: 0, length }).to_vec();
        commands.push(present(index));
        let again = create(
            index,
            format,
            SIDE,
            ByteRange {
                offset: length,
                length,
            },
        )[1]
        .clone();
        commands.push(again);
        let id = 1 + at as u64;
        d.read_window(SURFACE, 9)?;
        d.submit(SubmissionId(id), &frame(commands, bytes));
        let (skipped, read) = wait(&mut d, id, Some(9))?;
        let read = read
            .filter(|_| !skipped)
            .ok_or(format!("the {format:?} present showed nothing"))?;
        let expected: Vec<u8> = match format {
            Format::Rgba8Unorm => shown
                .chunks_exact(4)
                .flat_map(|p| [p[2], p[1], p[0], p[3]])
                .collect(),
            _ => shown,
        };
        if read != expected {
            return Err(format!(
                "the drawable after a {format:?} present following {:?} is not its picture",
                formats[0]
            ));
        }
    }
    Ok(())
}

#[test]
fn a_snapshot_serves_only_a_source_of_its_own_format() {
    for formats in [
        [Format::Rgba8Unorm, Format::Bgra8Unorm],
        [Format::Bgra8Unorm, Format::Rgba8Unorm],
    ] {
        snapshots_follow_the_source(formats, Seed::None).unwrap();
    }
}

/// Without the validation layer, which stops the process at the copy between
/// formats this seed makes.
#[test]
fn seeded_a_snapshot_serving_another_format_is_refused() {
    if std::env::var_os("MTL_DEBUG_LAYER").is_some() {
        return;
    }
    let formats = [Format::Rgba8Unorm, Format::Bgra8Unorm];
    let refusal = snapshots_follow_the_source(formats, Seed::SnapshotAnyFormat).unwrap_err();
    assert!(refusal.contains("is not its picture"), "{refusal}");
}

/// A command buffer the GPU could not run replies its fault and the lost
/// device in one poll, the fault first: the order a host must read past.
#[test]
fn a_failed_command_buffer_replies_its_fault_then_the_lost_device() {
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    let bytes = ByteRange {
        offset: 0,
        length: (SIDE * SIDE * 4),
    };
    let made = create(1, Format::Rgba8Unorm, SIDE, bytes);
    d.fail_next_command_buffer();
    d.submit(SubmissionId(1), &frame(made.to_vec(), picture(SIDE)));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut replies = vec![];
    while !replies
        .iter()
        .any(|r: &Reply| matches!(r.body, ReplyBody::DeviceLost { .. }))
    {
        assert!(Instant::now() < deadline, "{replies:?}");
        replies = d.poll();
    }
    let bodies: Vec<_> = replies.iter().map(|r| &r.body).collect();
    assert!(
        matches!(
            bodies[..],
            [.., ReplyBody::Fault { .. }, ReplyBody::DeviceLost { .. }]
        ),
        "{bodies:?}"
    );
}

/// What a converted present costs the GPU a frame, at the windowed check's
/// extent and at Wharf's (960 by 540 points at twice the density): the copy of
/// the picture into the snapshot, the conversion into the drawable's format,
/// and, for comparison, the one copy a picture already in that format takes.
/// The median of 30 command buffers each; a measurement on the Mac, run by name.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "a measurement"]
fn the_present_conversion_is_timed() {
    let d = window(Seed::None).unwrap();
    let conversion = d.conversion.clone().expect("the conversion");
    let queue = d.raw.newCommandQueue().unwrap();
    let texture = |format, width, height| {
        let desc = TextureDesc {
            size: Size { width, height },
            samples: SampleCount::One,
            usage: TextureUsage::COPY_DST
                | TextureUsage::COPY_SRC
                | TextureUsage::RENDER_ATTACHMENT
                | TextureUsage::TEXTURE_BINDING,
            format,
            layers: 0,
        };
        ffi::texture(&d.raw, &desc, 1).unwrap()
    };
    let gpu_ms = |encode: &dyn Fn(&ProtocolObject<dyn MTLCommandBuffer>)| {
        let mut times: Vec<f64> = (0..30)
            .map(|_| {
                let cmd = queue.commandBuffer().unwrap();
                encode(&cmd);
                cmd.commit();
                cmd.waitUntilCompleted();
                (cmd.GPUEndTime() - cmd.GPUStartTime()) * 1e3
            })
            .collect();
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    };
    for [width, height] in [[544, 544], [1920, 1080]] {
        let picture = texture(Format::Rgba8Unorm, width, height);
        let snapshot = texture(Format::Rgba8Unorm, width, height);
        let drawable = texture(Format::Bgra8Unorm, width, height);
        let bgra = texture(Format::Bgra8Unorm, width, height);
        let copy = |cmd: &ProtocolObject<dyn MTLCommandBuffer>,
                    src: &ProtocolObject<dyn MTLTexture>,
                    dst: &ProtocolObject<dyn MTLTexture>| {
            let blit = cmd.blitCommandEncoder().unwrap();
            ffi::copy_image(&blit, src, dst);
            blit.endEncoding();
        };
        let copied = gpu_ms(&|cmd| copy(cmd, &picture, &snapshot));
        let converted = gpu_ms(&|cmd| ffi::convert_image(&conversion, cmd, &snapshot, &drawable));
        let both = gpu_ms(&|cmd| {
            copy(cmd, &picture, &snapshot);
            ffi::convert_image(&conversion, cmd, &snapshot, &drawable);
        });
        let direct = gpu_ms(&|cmd| copy(cmd, &bgra, &drawable));
        println!(
            "present at {width}x{height}: snapshot copy {copied:.3} ms, conversion {converted:.3} ms, both {both:.3} ms; a BGRA picture's one copy {direct:.3} ms"
        );
    }
}
