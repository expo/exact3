//! Fail each occurrence observed at the native boundary in a successful frame or host
//! operation, then require the next frame to use every acquisition and release every object.
use super::*;
use crate::{ffi::Point, surface_boundary::Event, trace::Seed};
use std::rc::Weak;

const TARGET: u32 = 9000;
const FAILING: u64 = 20;
const OOM: vk::Result = vk::Result::ERROR_OUT_OF_HOST_MEMORY;
const LOST: vk::Result = vk::Result::ERROR_DEVICE_LOST;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Frame,
    Attach,
    Resize,
    Detach,
    Recreate,
    #[cfg(feature = "corpus")]
    Register,
    Poll,
    Drop,
}

fn presents(ids: impl IntoIterator<Item = u32>, generation: u32) -> Vec<Command> {
    ids.into_iter()
        .map(|s| Command::Present {
            target: PresentTarget::Surface {
                surface: SurfaceId(s),
                texture: Handle::new(TARGET, generation),
            },
        })
        .collect()
}

struct Case {
    d: VulkanDevice,
    replies: Vec<Reply>,
    earlier: Vec<Weak<ffi::Buffer>>,
    count: u32,
    op: Op,
    frame: Frame,
}

impl Case {
    fn new(op: Op, count: u32, earlier: usize, seed: Seed) -> Self {
        Self::on(
            op,
            count,
            earlier,
            seed,
            surface_boundary::Profile::default(),
        )
    }

    fn on(
        op: Op,
        count: u32,
        earlier: usize,
        seed: Seed,
        profile: surface_boundary::Profile,
    ) -> Self {
        let mut d = open(false, false);
        d.cx.trace.borrow_mut().boundary.as_mut().unwrap().profile = profile;
        for s in 0..count {
            attach(&mut d, s);
        }
        let mut warm = setup(TARGET, SIZE, 1);
        warm.commands.extend(presents(0..count, 1));
        d.submit(SubmissionId(1), &warm);
        committed(&output(&mut d), 1);
        if op == Op::Attach {
            d.detach_surface(SurfaceId(count - 1)).unwrap();
        }
        if op == Op::Recreate {
            arm(&d, Point::Acquire, 0, vk::Result::SUBOPTIMAL_KHR);
            d.submit(SubmissionId(2), &frame(presents([0], 1)));
            committed(&output(&mut d), 2);
        }
        let mut f = frame(vec![]);
        if op == Op::Frame {
            #[cfg(feature = "corpus")]
            {
                let shaders = corpus::baked();
                f = corpus::rewrite(&exact_gpu_web_fixture::scene(1), &shaders);
                f.commands.pop().expect("scene ends with a surface present");
                d.register(shaders.into_iter().map(|(_, s)| s).collect())
                    .unwrap();
            }
            #[cfg(not(feature = "corpus"))]
            {
                f = setup(1, SIZE, 1);
            }
            f.commands.push(Command::CreateSampler(
                Handle::new(9950, 1),
                SamplerDesc {
                    address: AddressMode::ClampToEdge,
                    mag: Filter::Nearest,
                    min: Filter::Nearest,
                    mipmap: Filter::Nearest,
                    compare: None,
                },
            ));
            // Force a fresh recording-time staging allocation even after earlier uploads.
            f.commands.push(Command::CreateBuffer(
                Handle::new(9950, 1),
                BufferDesc {
                    size: 2 << 20,
                    usage: BufferUsage::COPY_DST,
                },
            ));
            let offset = f.bytes.len() as u32;
            f.bytes.resize(f.bytes.len() + (2 << 20), 61);
            f.commands.push(Command::WriteBuffer {
                buffer: Handle::new(9950, 1),
                offset: 0,
                bytes: ByteRange {
                    offset,
                    length: 2 << 20,
                },
            });
        }
        f.commands.extend(presents(0..count, 1));
        let mut replies = vec![];
        let mut held = vec![];
        d.cx.trace.borrow_mut().held = Some((d.completed, u32::MAX));
        for k in 0..earlier {
            let buffer = 10000 + k as u32;
            let mut commands = vec![Command::CreateBuffer(
                Handle::new(buffer, 1),
                BufferDesc {
                    size: 16,
                    usage: BufferUsage::COPY_DST,
                },
            )];
            if op != Op::Recreate && (op != Op::Attach || count > 1) {
                let n = if op == Op::Attach { count - 1 } else { count };
                commands.extend(presents([k as u32 % n], 1));
            }
            commands.push(Command::Destroy(Kind::Buffer, Handle::new(buffer, 1)));
            d.submit(SubmissionId(10 + k as u64), &frame(commands));
            replies.extend(d.poll());
            let Some((_, Object::Buffer(b))) = d.retired.back() else {
                panic!("missing earlier retirement")
            };
            held.push(Rc::downgrade(b));
        }
        assert_eq!(d.flight.len(), earlier);
        if matches!(op, Op::Resize | Op::Detach | Op::Recreate) {
            d.cx.trace.borrow_mut().held = Some((d.completed, 0));
        }
        d.cx.trace.borrow_mut().seed = seed;
        Self {
            d,
            replies,
            earlier: held,
            count,
            op,
            frame: f,
        }
    }

    fn operation(&mut self) -> Result<(), String> {
        match self.op {
            Op::Frame | Op::Recreate => {
                self.d.submit(SubmissionId(FAILING), &self.frame);
                Ok(())
            }
            Op::Attach => {
                self.d
                    .attach_headless_surface(SurfaceId(self.count - 1), SIZE, Format::Bgra8Unorm)
            }
            Op::Resize => self.d.resize_surface(SurfaceId(0), SIZE),
            Op::Detach => self.d.detach_surface(SurfaceId(0)).map(|_| ()),
            #[cfg(feature = "corpus")]
            Op::Register => self
                .d
                .register(vec![corpus::baked().into_iter().next().unwrap().1]),
            Op::Poll => {
                self.replies.extend(self.d.poll());
                Ok(())
            }
            Op::Drop => unreachable!("teardown runs in its own process"),
        }
    }

    fn exercise(mut self, injection: Option<(Point, usize, vk::Result)>) -> Vec<Point> {
        let cx = self.d.cx.clone();
        let created = |cx: &ffi::Context| {
            let t = cx.trace.borrow();
            let events = t.boundary.as_ref().unwrap().events.iter();
            events.filter(|e| matches!(e, Event::NewChain(..))).count()
        };
        let chains = created(&cx);
        let (start, submits, errors) = {
            let t = cx.trace.borrow();
            let b = t.boundary.as_ref().unwrap();
            (
                b.calls.len(),
                b.events
                    .iter()
                    .filter(|e| matches!(e, Event::Submit(..)))
                    .count(),
                b.fired.len(),
            )
        };
        if let Some((p, n, e)) = injection {
            arm(&self.d, p, n, e);
        }
        let result = self.operation();
        let (calls, executed) = {
            let t = cx.trace.borrow();
            let b = t.boundary.as_ref().unwrap();
            let expected = injection.map(|(p, _, r)| (p, r));
            assert_eq!(
                &b.fired[errors..],
                expected.as_slice(),
                "native return for {injection:?}"
            );
            (
                b.calls[start..].to_vec(),
                b.events
                    .iter()
                    .filter(|e| matches!(e, Event::Submit(..)))
                    .count()
                    > submits,
            )
        };
        if !matches!(self.op, Op::Frame | Op::Recreate | Op::Poll) {
            // A resize that replaced the chain stands, whatever a later reading of what
            // it retired meets, unless that reading is loss of the device.
            let stands = self.op == Op::Resize
                && created(&cx) > chains
                && injection.is_some_and(|(p, _, e)| p == Point::WaitWsi && e != LOST);
            assert_eq!(
                result.is_err(),
                injection.is_some() && !stands,
                "{result:?}"
            );
        }
        if matches!(self.op, Op::Frame | Op::Attach | Op::Poll) {
            assert_eq!(
                self.earlier.len(),
                self.d.flight.iter().filter(|f| f.id.0 < FAILING).count(),
                "held work reaped"
            );
            assert!(
                self.earlier.iter().all(|b| b.strong_count() > 0),
                "released an unfinished submission"
            );
        }
        account(&self.d);
        if self.d.loss.is_some() {
            self.replies.extend(self.d.poll());
            self.d.submit(SubmissionId(30), &frame(vec![]));
            assert!(matches!(
                &self.d.poll()[..],
                [Reply {
                    body: ReplyBody::Refused(_),
                    ..
                }]
            ));
        } else {
            self.replies.extend(output(&mut self.d));
            assert!(self.d.flight.is_empty() && self.earlier.iter().all(|b| b.strong_count() == 0));
        }
        let is_frame = matches!(self.op, Op::Frame | Op::Recreate);
        for id in (10..10 + self.earlier.len() as u64).chain(is_frame.then_some(FAILING)) {
            let of: Vec<_> = self
                .replies
                .iter()
                .filter(|r| r.submission.0 == id)
                .map(|r| &r.body)
                .collect();
            let commits = of
                .iter()
                .filter(|b| matches!(b, ReplyBody::Committed))
                .count();
            let refused = of
                .iter()
                .filter(|b| matches!(b, ReplyBody::Refused(_)))
                .count();
            let faults: Vec<_> = of
                .iter()
                .filter_map(|b| match b {
                    ReplyBody::Fault { reason, .. } => Some(reason),
                    _ => None,
                })
                .collect();
            assert_eq!(commits + refused, 1, "wrong outcome count on {id}: {of:?}");
            let commands: std::collections::BTreeSet<_> = of
                .iter()
                .filter_map(|body| match body {
                    ReplyBody::Fault { command_index, .. } => Some(command_index),
                    _ => None,
                })
                .collect();
            assert_eq!(
                commands.len(),
                faults.len(),
                "duplicate command fault on {id}"
            );
            if id < FAILING {
                assert_eq!(commits, 1);
                assert!(
                    faults
                        .iter()
                        .all(|s| !s.contains("present") && !s.contains("acquire")),
                    "fault attributed to another submission"
                );
            } else if executed {
                assert_eq!(commits, 1, "executed frame was refused");
            } else if self.op == Op::Frame || self.d.loss.is_some() {
                assert_eq!(refused, 1, "frame work disappeared: {of:?}");
            }
            if id == FAILING
                && let Some((point @ (Point::Present | Point::Acquire), nth, error)) = injection
                && (error == OOM
                    || error == vk::Result::ERROR_SURFACE_LOST_KHR
                    || (point == Point::Present && error == LOST))
            {
                let command = self
                    .frame
                    .commands
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| matches!(c, Command::Present { .. }))
                    .nth(nth)
                    .unwrap()
                    .0;
                assert!(of.iter().any(|r| matches!(r, ReplyBody::Fault {command_index: Some(index),..} if *index == command as u32)), "fault names the wrong surface command");
            }
            if refused > 0 {
                assert!(faults.is_empty());
            }
            if id == FAILING
                && injection
                    .is_some_and(|(p, _, r)| p == Point::Present && [OOM, LOST].contains(&r))
            {
                assert!(
                    faults.iter().any(|s| s.contains("present")),
                    "missing failing submission's present fault"
                );
            }
        }
        let lost = self.d.loss.is_some();
        assert_eq!(
            self.replies
                .iter()
                .filter(|r| matches!(r.body, ReplyBody::DeviceLost { .. }))
                .count(),
            usize::from(lost)
        );
        if injection.is_some_and(|(_, _, e)| e == LOST) {
            assert!(lost, "device loss was discarded");
        }
        if lost {
            self.d.recover_device().unwrap();
            assert_eq!(self.d.generation(), 2);
            assert!(self.d.surfaces.values().all(|s| s.account().is_some()));
            self.d.submit(SubmissionId(31), &setup(TARGET, SIZE, 2));
            committed(&output(&mut self.d), 31);
        }
        for s in 0..self.count {
            if self
                .d
                .surfaces
                .get(&s)
                .and_then(|s| s.account())
                .is_some_and(|s| s.lost)
            {
                self.d.detach_surface(SurfaceId(s)).unwrap();
            }
            if !self.d.surfaces.contains_key(&s) {
                attach(&mut self.d, s);
            }
        }
        let generation = self.d.generation();
        for k in 0..5 {
            self.d.submit(
                SubmissionId(40 + k),
                &frame(presents(0..self.count, generation)),
            );
            committed(&output(&mut self.d), 40 + k);
            account(&self.d);
        }
        let new_cx = self.d.cx.clone();
        clean(self.d);
        for c in [cx, new_cx] {
            let t = c.trace.borrow();
            assert_eq!(t.created, t.destroyed, "native object leaked");
            assert!(c.take_diagnostics().is_empty());
        }
        calls
    }
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_retries_after_acquiring_two_windows() {
    for profile in [
        surface_boundary::Profile::Immediate,
        surface_boundary::Profile::HeldFront,
        surface_boundary::Profile::Fenced,
    ] {
        for earlier in 0..=2 {
            for (point, occurrence) in [
                (Point::AllocateCommand, 0),
                (Point::Present, 0),
                (Point::Present, 1),
            ] {
                Case::on(Op::Frame, 2, earlier, Seed::None, profile)
                    .exercise(Some((point, occurrence, OOM)));
            }
        }
    }
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_surface_failure_sweep() {
    let mut cases = 0;
    let mut points = std::collections::BTreeSet::new();
    for count in 1..=2 {
        for earlier in 0..=2 {
            for op in [
                Op::Frame,
                Op::Attach,
                Op::Resize,
                Op::Detach,
                Op::Recreate,
                #[cfg(feature = "corpus")]
                Op::Register,
                Op::Poll,
            ] {
                let calls = Case::new(op, count, earlier, Seed::None).exercise(None);
                for (i, &p) in calls.iter().enumerate() {
                    let nth = calls[..i].iter().filter(|&&c| c == p).count();
                    let statuses = match p {
                        Point::Acquire | Point::Present => vec![
                            OOM,
                            LOST,
                            vk::Result::ERROR_SURFACE_LOST_KHR,
                            vk::Result::ERROR_OUT_OF_DATE_KHR,
                            vk::Result::SUBOPTIMAL_KHR,
                        ],
                        _ => vec![OOM, LOST],
                    };
                    for status in statuses {
                        let injection = (p, nth, status);
                        let result = std::panic::catch_unwind(|| {
                            Case::new(op, count, earlier, Seed::None).exercise(Some(injection))
                        });
                        assert!(
                            result.is_ok(),
                            "{op:?}, {count} surfaces, {earlier} earlier, {injection:?}"
                        );
                        cases += 1;
                    }
                    points.insert(format!("{p:?}"));
                }
            }
        }
    }
    let mut required = vec![
        "Acquire",
        "Allocate",
        "AllocateCommand",
        "Begin",
        "Binary",
        "BindBuffer",
        "BindImage",
        "Capabilities",
        "Completed",
        "CreateBuffer",
        "CreateChain",
        "CreateImage",
        "End",
        "Fence",
        "Formats",
        "Headless",
        "Idle",
        "ImageView",
        "Images",
        "Modes",
        "Present",
        "ResetFence",
        "Sampler",
        "Submit",
        "Support",
        "WaitWsi",
    ];
    // A suboptimal acquire replaces the chain, so that profile never reuses an acquire slot.
    if surface_boundary::Profile::default() != surface_boundary::Profile::Suboptimal {
        required.push("ResetWsi");
    }
    if cfg!(feature = "corpus") {
        required.extend([
            "DescriptorPool",
            "DescriptorSet",
            "DescriptorSetLayout",
            "Pipeline",
            "PipelineLayout",
            "ShaderModule",
        ]);
    }
    let d = open(false, true);
    if d.profile().rendering == Path::Legacy {
        required.extend(["Framebuffer", "RenderPass"]);
    }
    clean(d);
    for p in required {
        assert!(points.contains(p), "unexercised native call {p}");
    }
    assert!(cases >= 300);
    eprintln!(
        "{cases} single-call failures across {} boundary points {points:?}",
        points.len()
    );
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "lost acquisition credit")]
fn validated_seeded_failure_sweep_lost_credit() {
    Case::new(Op::Frame, 1, 1, Seed::ForgetCredit).exercise(Some((Point::End, 0, OOM)));
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "fault attributed to another submission")]
fn validated_seeded_failure_sweep_wrong_submission() {
    Case::new(Op::Frame, 2, 1, Seed::WrongFault).exercise(Some((Point::Present, 1, OOM)));
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "executed frame was refused")]
fn validated_seeded_failure_sweep_refused_execution() {
    Case::new(Op::Frame, 1, 0, Seed::RefuseExecuted).exercise(Some((Point::Present, 0, OOM)));
}

/// A final closure that fails keeps native state. Run each such destructor in a
/// short-lived process, and require a marker after the destructor's ownership checks.
fn teardown(
    count: u32,
    earlier: usize,
    present_only: bool,
    injection: Option<(Point, usize, vk::Result)>,
    seed: Seed,
) -> Vec<Point> {
    let mut c = Case::new(Op::Drop, count, earlier, seed);
    if present_only {
        c.d.submit(SubmissionId(FAILING), &frame(presents([0], 1)));
        c.d.cx.trace.borrow_mut().held = None;
        c.d.cx.wait(c.d.serial).unwrap();
        c.d.poll();
        assert!(
            c.d.flight.is_empty(),
            "the renderer has completed the pending present"
        );
    }
    // The destructive seed discards a surface even while the logical queue is busy.
    if seed == Seed::ForgetSurface {
        c.d.cx.queue_idle().unwrap();
    }
    let cx = c.d.cx.clone();
    let watched: Vec<_> =
        c.d.surfaces
            .iter()
            .map(|(&id, s)| {
                let a = s.account().unwrap();
                (id, Rc::downgrade(&s.native), a.last, a.chain)
            })
            .collect();
    let (outstanding, start) = {
        let t = cx.trace.borrow();
        let b = t.boundary.as_ref().unwrap();
        (b.outstanding_fences(), b.events.len())
    };
    assert!(
        !outstanding.is_empty(),
        "teardown needs an unwitnessed native fence"
    );
    let first = cx.trace.borrow().boundary.as_ref().unwrap().calls.len();
    if let Some((p, n, e)) = injection {
        arm(&c.d, p, n, e);
    }
    drop(c.d);
    let t = cx.trace.borrow();
    let b = t.boundary.as_ref().unwrap();
    let expected = injection.map(|(p, _, r)| (p, r));
    assert_eq!(b.fired, expected.as_slice(), "teardown native return");
    let abandoned = injection.is_some_and(|(_, _, r)| r == vk::Result::TIMEOUT);
    for (id, weak, _, _) in watched {
        assert_eq!(
            weak.strong_count() > 0,
            abandoned,
            "teardown forgot or retained the wrong surface {id}"
        );
    }
    b.check_releases().unwrap();
    let calls = b.calls[first..].to_vec();
    if injection.is_none() {
        // Remove precisely the evidence the real destructor produced, preserving the
        // prefix and every release. A measuring pass that waited first masks this seed.
        let ending = b.events[start..]
            .iter()
            .filter(|e| !matches!(e, Event::FenceSignalled(_)));
        let missing_proof = b.release_rules(b.events[..start].iter().chain(ending));
        // Without its signal a present fence leaves the present pending, and an acquire
        // fence leaves the chain's own fence pending.
        let refusal = missing_proof.unwrap_err();
        assert!(
            refusal == "destroyed a chain with a pending native fence"
                || refusal.contains("present fence before")
                || refusal.starts_with("released a swapchain under"),
            "{refusal}"
        );
    }
    drop(t);
    let log = cx.diagnostic_log();
    drop(cx);
    assert!(
        log.lock().unwrap().is_empty(),
        "teardown validation: {log:?}"
    );
    calls
}

const LEG: &str = "surfaces::failures::validated_teardown_leg";

fn leg(
    count: u32,
    earlier: usize,
    drained: bool,
    p: Point,
    n: usize,
    lost: bool,
    seed: bool,
) -> std::process::Output {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", LEG, "--ignored", "--nocapture"])
        .env(
            "EXACT_VULKAN_TEARDOWN",
            format!("{count} {earlier} {drained} {p:?} {n} {lost} {seed}"),
        )
        .output()
        .unwrap()
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_teardown_leg() {
    let Ok(s) = std::env::var("EXACT_VULKAN_TEARDOWN") else {
        // An individually invoked leg still exercises a destructor.
        teardown(1, 1, false, None, Seed::None);
        return;
    };
    let args: Vec<_> = s.split_whitespace().collect();
    let p = match args[3] {
        "Idle" => Point::Idle,
        "WaitWsi" => Point::WaitWsi,
        "ResetWsi" => Point::ResetWsi,
        _ => panic!("unknown teardown call"),
    };
    let e = if args[6] == "true" {
        vk::Result::TIMEOUT
    } else if args[5] == "true" {
        LOST
    } else {
        OOM
    };
    let seed = if args[6] == "true" {
        Seed::ForgetSurface
    } else {
        Seed::None
    };
    teardown(
        args[0].parse().unwrap(),
        args[1].parse().unwrap(),
        args[2] == "true",
        Some((p, args[4].parse().unwrap(), e)),
        seed,
    );
    eprintln!("surface destructor checked");
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_surface_teardown_sweep() {
    let mut cases = 0;
    for count in 1..=2 {
        for (earlier, drained) in [(0, false), (1, false), (2, false), (0, true)] {
            let calls = teardown(count, earlier, drained, None, Seed::None);
            for (i, &p) in calls.iter().enumerate() {
                let nth = calls[..i].iter().filter(|&&o| o == p).count();
                for lost in [false, true] {
                    let child = leg(count, earlier, drained, p, nth, lost, false);
                    let log = String::from_utf8_lossy(&child.stderr);
                    assert!(
                        child.status.success() && log.contains("surface destructor checked"),
                        "{count} surfaces, {earlier} earlier, drained {drained}, {p:?} {nth}, lost {lost}: {log}"
                    );
                    cases += 1;
                }
            }
        }
    }
    eprintln!("{cases} single-call teardown failures");
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_seeded_failure_sweep_forgotten_surface() {
    let child = leg(2, 1, false, Point::Idle, 0, false, true);
    let log = String::from_utf8_lossy(&child.stderr);
    assert!(
        !child.status.success() && log.contains("teardown forgot or retained the wrong surface"),
        "{log}"
    );
}
