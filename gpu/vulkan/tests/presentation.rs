//! The blocking sample runs the production presentation and generation modules against
//! an in-memory queue. The hourly walk also exercises rendering and the physical WSI.
#![forbid(unsafe_code)]
#![allow(dead_code)]
use ash::vk;
use exact_gpu_device::*;
use std::{
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    time::{Duration, Instant},
};

#[path = "../src/convert.rs"]
mod convert;
#[path = "presentation/driver.rs"]
mod ffi;
#[path = "../src/generation.rs"]
mod generation;
#[path = "../src/native_result.rs"]
mod native_result;
#[path = "../src/present.rs"]
mod present;
#[path = "../src/rotation.rs"]
mod rotation;
#[path = "../src/timings.rs"]
mod timings;
use present::SurfacePlatform;
#[path = "support/presentation_model.rs"]
mod presentation_model;
mod resources {
    pub mod rotate {
        use crate::{Counters, ffi};
        use std::rc::Rc;

        pub struct RotateKit;

        impl RotateKit {
            pub fn ensure<'a>(
                kit: &'a mut Option<Self>,
                _: &Rc<ffi::Context>,
                _: exact_gpu_device::Format,
                _: &mut Counters,
            ) -> Result<&'a Self, ffi::Error> {
                Ok(kit.get_or_insert(RotateKit))
            }

            pub fn pass(&self, _: exact_gpu_device::Format) -> Option<ash::vk::RenderPass> {
                None
            }
        }
    }
}
#[derive(Default)]
struct Counters;
impl Counters {
    fn views(&mut self, _: u64) {}
    fn framebuffers(&mut self, _: u64) {}
}
mod surface_boundary {
    pub const TIMING_QUEUE_FULL: ash::vk::Result = ash::vk::Result::from_raw(-1_000_208_000);
}

mod trace {
    #[derive(Default, PartialEq)]
    pub enum Seed {
        #[default]
        None,
        WrongFault,
        ForgetSurface,
    }
    #[derive(Default)]
    pub struct Boundary {
        pub abandoned: bool,
    }
    #[derive(Default)]
    pub struct Trace {
        pub read_surface: bool,
        pub seed: Seed,
        pub boundary: Option<Boundary>,
    }
}

struct Flight {
    id: SubmissionId,
}
struct Hazards;
impl Hazards {
    fn remove_surface(&mut self, _: u32) {}
}

struct VulkanDevice {
    cx: Rc<ffi::Context>,
    surfaces: BTreeMap<u32, present::Surface>,
    offscreen: BTreeMap<u32, Size>,
    table: ResourceTable,
    serial: u64,
    completed: u64,
    loss: Option<String>,
    hazards: Hazards,
    faults: VecDeque<(u64, SubmissionId, ReplyBody)>,
    replies: Vec<Reply>,
    flight: VecDeque<Flight>,
    retired: Vec<()>,
    objects: (),
    shaders: (),
    passes: (),
    belt: (),
    launch: Launch,
    last_polled_ns: u64,
    rotate_kit: Option<resources::rotate::RotateKit>,
    counters: Counters,
}
/// The model keeps no compile thread and warms none.
struct Launch;
impl Launch {
    fn end(&mut self, _until: Instant) -> bool {
        true
    }
    fn abandon(&mut self) {}
}
impl VulkanDevice {
    fn new() -> Self {
        Self::with_context(ffi::Context::new(Default::default()))
    }
    fn with_context(cx: Rc<ffi::Context>) -> Self {
        Self {
            cx,
            surfaces: Default::default(),
            offscreen: Default::default(),
            table: ResourceTable::new(1, Capabilities::default()),
            serial: 0,
            completed: 0,
            loss: None,
            hazards: Hazards,
            faults: Default::default(),
            replies: vec![],
            flight: Default::default(),
            retired: vec![],
            objects: (),
            shaders: (),
            passes: (),
            belt: (),
            launch: Launch,
            last_polled_ns: 0,
            rotate_kit: None,
            counters: Counters,
        }
    }
    fn generation(&self) -> u32 {
        self.table.generation
    }
    fn replacement(&self) -> Result<Self, String> {
        Ok(Self::with_context(ffi::Context::new(
            self.cx.handles.clone(),
        )))
    }
    fn reap(&mut self) -> Result<(), vk::Result> {
        Ok(())
    }

    fn show(&mut self, id: u32) -> Result<(), String> {
        self.show_as(id, 1)
    }

    fn show_as(&mut self, id: u32, submission: u64) -> Result<(), String> {
        self.surface_live()?;
        if !self.surfaces.contains_key(&id) {
            return Err("unknown surface; fix: attach it first".into());
        }
        let frame = Frame {
            commands: vec![Command::Present {
                target: PresentTarget::Surface {
                    surface: SurfaceId(id),
                    texture: Handle::new(0, self.generation()),
                },
            }],
            bytes: vec![],
        };
        let mut batch = self.acquire_surfaces(&frame).map_err(|r| r.reason)?;
        let skipped = batch.skipped.contains(&id);
        if !batch.pictures.is_empty() {
            self.serial += 1;
            self.present(&mut batch);
            self.completed = self.serial;
        }
        let sub_id = SubmissionId(submission);
        self.reply(sub_id, ReplyBody::Committed);
        if batch.skipped.contains(&id) || skipped {
            self.reply(
                sub_id,
                ReplyBody::Presentation(exact_gpu_device::Presentation::PresentSkipped),
            );
        } else if let Some(&present_id) = batch.presented.get(&id) {
            self.record_present_timing(id, present_id, sub_id);
        } else {
            self.reply(
                sub_id,
                ReplyBody::Presentation(exact_gpu_device::Presentation::NotReported),
            );
        }
        self.answer_presents(sub_id, batch);
        Ok(())
    }

    fn poll(&mut self) -> Vec<Reply> {
        let _ = self.reap();
        self.poll_timings();
        std::mem::take(&mut self.replies)
    }

    fn next_poll_ns(&self) -> Option<u64> {
        if self.flight.is_empty() && !self.has_pending_timings() && self.replies.is_empty() {
            None
        } else {
            Some(self.last_polled_ns.saturating_add(4_000_000))
        }
    }

    fn lose_device(&mut self) {
        let lost = ffi::Error::Vulkan(vk::Result::ERROR_DEVICE_LOST).reason();
        self.lose(lost);
    }
}

const SIZE: Size = Size {
    width: 3,
    height: 2,
};

const RESIZED: Size = Size {
    width: 17,
    height: 13,
};

#[cfg(unix)]
#[test]
fn a_closed_diagnostic_pipe_preserves_the_unfinished_generation() {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    use std::process::Command;

    if std::env::var_os("EXACT_VULKAN_CLOSED_DIAGNOSTIC").is_some() {
        let mut device = VulkanDevice::new();
        device
            .attach_headless_surface(SurfaceId(0), SIZE, Format::Bgra8Unorm)
            .unwrap();
        device.show(0).unwrap();
        let old = device.cx.clone();
        let chains = old.ledger.borrow().chains.clone();
        old.ledger.borrow_mut().armed = Some((ffi::Point::Idle, vk::Result::TIMEOUT));
        drop(device);
        assert_eq!(old.ledger.borrow().chains, chains);
        return;
    }
    let (write, read) = UnixStream::pair().unwrap();
    drop(read);
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "a_closed_diagnostic_pipe_preserves_the_unfinished_generation",
            "--nocapture",
        ])
        .env("EXACT_VULKAN_CLOSED_DIAGNOSTIC", "1")
        .stderr(OwnedFd::from(write))
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
}

#[test]
fn blocking_presentation_sample() {
    use ffi::Point::*;
    use presentation_model::{Answer, Call, Event, State};
    use vk::Result as R;
    let calls = [
        (Call::Frame, 0, None),
        (Call::Detach, 1, None),
        (Call::Resize, 0, None),
        (Call::Present, 1, None),
        (Call::Present, 0, None),
        (
            Call::Present,
            0,
            Some((Present, R::ERROR_OUT_OF_HOST_MEMORY)),
        ),
        (Call::Detach, 0, Some((WaitPresent, R::TIMEOUT))),
        (Call::Detach, 0, Some((Idle, R::ERROR_DEVICE_LOST))),
        (
            Call::Present,
            1,
            Some((Present, R::ERROR_OUT_OF_HOST_MEMORY)),
        ),
        (Call::Present, 0, Some((Acquire, R::ERROR_OUT_OF_DATE_KHR))),
        (Call::Recover, 0, None),
        (Call::RecoverResized, 0, None),
        (Call::Attach, 1, None),
        (Call::Drop, 0, None),
        (Call::Drop, 0, Some((Idle, R::TIMEOUT))),
    ];
    let events: Vec<_> = calls
        .into_iter()
        .map(|(call, window, deal)| Event {
            call,
            window,
            first: None,
            deal,
            occurrence: 0,
        })
        .collect();
    let mut walked = 0;
    for &a in &events {
        if !State::start().events().contains(&a) {
            continue;
        }
        let mut after = State::start();
        after.step(a);
        let extensions = after.events();
        for b in std::iter::once(None).chain(
            events
                .iter()
                .filter(|e| extensions.contains(e))
                .copied()
                .map(Some),
        ) {
            let mut state = State::start();
            let mut d = Some(VulkanDevice::new());
            let device = d.as_mut().unwrap();
            for id in [0, 1] {
                device
                    .attach_headless_surface(SurfaceId(id), SIZE, Format::Bgra8Unorm)
                    .unwrap();
            }
            device.show(0).unwrap();
            walked += 1;
            for event in std::iter::once(a).chain(b) {
                let before = d.as_mut().unwrap();
                let old = before.cx.clone();
                let owners = [0, 1].map(|id| {
                    before
                        .surfaces
                        .get(&id)
                        .map(|s| before.cx.ledger.borrow().handles(s.native.id))
                });
                let previous = state;
                old.ledger.borrow_mut().armed = event.deal;
                old.ledger.borrow_mut().returned = None;
                let resized = state.windows[event.window].is_some_and(|s| s.resized);
                let expected = state.step(event);
                let id = SurfaceId(event.window as u32);
                before.replies.clear();
                let result = match event.call {
                    Call::Resize => before.resize_surface(id, if resized { SIZE } else { RESIZED }),
                    Call::Detach => before.detach_surface(id),
                    Call::Present => before.show(id.0),
                    Call::Recover => before.recover_device(),
                    Call::RecoverResized => {
                        before.surfaces[&id.0].native.extent.set(Some(if resized {
                            SIZE
                        } else {
                            RESIZED
                        }));
                        before.recover_device()
                    }
                    Call::Attach => before.attach_headless_surface(id, SIZE, Format::Bgra8Unorm),
                    Call::Drop => {
                        drop(d.take());
                        Ok(())
                    }
                    Call::Frame => before.surface_live(),
                };
                assert_eq!(old.ledger.borrow().returned, event.deal);
                if let Some(d) = &d {
                    let actual = if result.is_err() && d.loss.is_some() {
                        Answer::Recover
                    } else if result.is_err() {
                        Answer::Refuse
                    } else if d
                        .replies
                        .iter()
                        .any(|r| matches!(r.body, ReplyBody::Fault { .. }))
                    {
                        Answer::Fault
                    } else if d
                        .replies
                        .iter()
                        .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
                    {
                        Answer::Skip
                    } else {
                        Answer::Success
                    };
                    if let Err(reason) = &result {
                        assert!(reason.contains("fix: "), "{reason}");
                        if expected == Answer::Recover {
                            assert_eq!(d.loss.as_ref(), Some(reason));
                        }
                    }
                    assert_eq!(actual, expected, "{a:?} {event:?}");
                    assert_eq!(d.loss.is_some(), state.loss.is_some());
                    assert_eq!(d.generation(), state.generation);
                    for (id, s) in state.windows.into_iter().enumerate() {
                        let actual = d.surfaces.get(&(id as u32));
                        assert_eq!(actual.is_some(), s.is_some());
                        if let (Some(actual), Some(s)) = (actual, s) {
                            assert_eq!(
                                d.cx.ledger.borrow().fence_masks(actual.native.id),
                                s.chains().map(|c| c.map(|c| c.fences))
                            );
                            assert_eq!(actual.size, if s.resized { RESIZED } else { SIZE });
                            let handles = d.cx.ledger.borrow().handles(actual.native.id);
                            for (slot, chain) in s.chains().into_iter().enumerate() {
                                assert_eq!(handles[slot].is_some(), chain.is_some());
                                let Some(c) = chain else { continue };
                                let handle = handles[slot].unwrap();
                                assert_eq!(d.cx.ledger.borrow().covered(handle), c.idle);
                                if previous.generation == state.generation
                                    && let Some(prior) = previous.windows[id]
                                    && let Some(at) = prior
                                        .chains()
                                        .iter()
                                        .position(|p| p.is_some_and(|p| p.revision == c.revision))
                                {
                                    assert_eq!(owners[id].unwrap()[at], Some(handle));
                                }
                            }
                        }
                    }
                }
                if state.dropped
                    || matches!(event.call, Call::Recover | Call::RecoverResized)
                        && expected == Answer::Success
                {
                    assert_eq!(old.ledger.borrow().chains.is_empty(), !state.abandoned);
                }
            }
        }
    }
    eprintln!("{walked} blocking sequences");
}

#[test]
fn every_three_image_order_closes_each_given_fence() {
    use std::collections::BTreeSet;
    let mut paths = 0;
    // Each digit names one of three real image positions on either window.
    for word in 0..6usize.pow(3) {
        let frames = [word / 36, word / 6 % 6, word % 6].map(|n| ((n / 3) as u32, (n % 3) as u32));
        for window in 0..2 {
            let outstanding: BTreeSet<_> = frames
                .iter()
                .filter(|&&(w, _)| w == window)
                .map(|&(_, i)| i)
                .collect();
            for wait in 0..=outstanding.len() {
                let mut d = VulkanDevice::new();
                let old = d.cx.clone();
                for id in [0, 1] {
                    d.attach_headless_surface(SurfaceId(id), SIZE, Format::Bgra8Unorm)
                        .unwrap();
                }
                let mut queued = BTreeSet::new();
                for (w, i) in frames {
                    old.ledger.borrow_mut().next_image = Some(i);
                    d.show(w).unwrap();
                    queued.insert((d.surfaces[&w].native.id, i));
                    assert_eq!(old.ledger.borrow().unfinished_images(), queued);
                }
                let id = SurfaceId(window);
                d.resize_surface(id, RESIZED).unwrap();
                if wait < outstanding.len() {
                    let chains = old.ledger.borrow().chains.clone();
                    let deal = (ffi::Point::WaitPresent, vk::Result::TIMEOUT);
                    old.ledger.borrow_mut().armed = Some(deal);
                    old.ledger.borrow_mut().occurrence = wait;
                    let lost = d.resize_surface(id, SIZE).unwrap_err();
                    assert_eq!(old.ledger.borrow().returned, Some(deal));
                    assert_eq!(old.ledger.borrow().chains, chains);
                    assert_eq!(d.show(1 - window).unwrap_err(), lost);
                    d.recover_device().unwrap();
                    assert_eq!((d.generation(), d.surfaces.len()), (2, 2));
                    assert!(old.ledger.borrow().chains.is_empty());
                } else {
                    d.resize_surface(id, SIZE).unwrap();
                    queued.retain(|&(w, _)| w != d.surfaces[&window].native.id);
                    assert_eq!(old.ledger.borrow().unfinished_images(), queued);
                }
                drop(d);
                assert!(old.ledger.borrow().chains.is_empty());
                paths += 1;
            }
        }
    }
    eprintln!("{paths} image-order and fence-closure sequences");
}

#[test]
fn another_images_memory_error_keeps_the_previous_fence() {
    use presentation_model::{Call, Event, State};
    let mut d = VulkanDevice::new();
    d.attach_headless_surface(SurfaceId(0), SIZE, Format::Bgra8Unorm)
        .unwrap();
    d.show(0).unwrap();
    let deal = Some((ffi::Point::Present, vk::Result::ERROR_OUT_OF_HOST_MEMORY));
    d.cx.ledger.borrow_mut().armed = deal;
    d.show(0).unwrap();
    let mut state = State::start();
    state.step(Event {
        call: Call::Present,
        window: 0,
        deal,
        first: None,
        occurrence: 0,
    });
    let chain = state.windows[0].unwrap().current.unwrap();
    assert_eq!(chain.acquisitions, 2);
    let actual = d.cx.ledger.borrow().fence_masks(d.surfaces[&0].native.id)[0].unwrap();
    assert_eq!(actual, chain.fences);
    assert_eq!(actual, 1 << 0);
    // A chain-wide obligation cleared by the second image would lose the first wait.
    assert_ne!(actual, 0);
}

#[test]
fn a_window_resized_before_loss_can_be_repaired_after_recovery() {
    let mut d = VulkanDevice::new();
    for id in [0, 1] {
        d.attach_headless_surface(SurfaceId(id), SIZE, Format::Bgra8Unorm)
            .unwrap();
    }
    d.surfaces[&0].native.extent.set(Some(RESIZED));
    d.cx.ledger.borrow_mut().armed = Some((ffi::Point::Acquire, vk::Result::ERROR_OUT_OF_DATE_KHR));
    d.show(0).unwrap();
    d.show(0).unwrap();
    d.stopped(0, vk::Result::TIMEOUT.into());
    d.recover_device().unwrap();
    assert_eq!(
        d.cx.ledger.borrow().handles(d.surfaces[&0].native.id),
        [None, None]
    );
    assert!(d.cx.ledger.borrow().handles(d.surfaces[&1].native.id)[0].is_some());
    d.resize_surface(SurfaceId(0), RESIZED).unwrap();
    d.show(0).unwrap();
    assert!(d.cx.ledger.borrow().handles(d.surfaces[&0].native.id)[0].is_some());
}

/// An Android surface turned from the display's natural orientation has no chain until the
/// present can turn the picture (LLP 1187.001 B3). The present that meets the turn is suboptimal
/// and shown; each frame after it names the transform; a resize is refused by name, or
/// waits where the host follows its window; a recovery keeps the surface attached; and the
/// identity resumes.
fn turned(turn: vk::SurfaceTransformFlagsKHR, hidden: bool) {
    let id = SurfaceId(0);
    let named = |reason: &str| {
        reason.contains(&format!("unsupported surface transform {turn:?}:"))
            && reason.ends_with("fix: hold the display's natural orientation")
    };
    let refused = |d: &mut VulkanDevice| {
        d.replies.clear();
        d.show(0).unwrap();
        let faults: Vec<_> = d
            .replies
            .iter()
            .filter_map(|r| match &r.body {
                ReplyBody::Fault { reason, .. } => Some(reason.as_str()),
                _ => None,
            })
            .collect();
        let skipped = ReplyBody::PresentSkipped { surface: id };
        assert!(
            matches!(faults[..], [reason] if named(reason))
                && d.replies.iter().any(|r| r.body == skipped),
            "a frame on a turned surface names the transform: {:?}",
            d.replies
        );
    };
    let mut d = VulkanDevice::new();
    d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm)
        .unwrap();
    d.show(0).unwrap();
    let native = d.surfaces[&0].native.clone();
    native.hidden.set(hidden);
    native.turned.set(Some(turn));
    d.replies.clear();
    d.show(0).unwrap();
    assert!(
        !d.replies.iter().any(|r| matches!(
            r.body,
            ReplyBody::Fault { .. } | ReplyBody::PresentSkipped { .. }
        )),
        "{:?}",
        d.replies
    );
    let chains = d.cx.ledger.borrow().handles(native.id);
    for _ in 0..2 {
        refused(&mut d);
        assert_eq!(d.cx.ledger.borrow().handles(native.id), chains);
    }
    let reason = d.resize_surface(id, RESIZED).unwrap_err();
    assert!(named(&reason), "{reason}");
    assert_eq!(d.surfaces[&0].size, SIZE);
    d.resize_window(id, RESIZED).unwrap();
    assert_eq!(d.surfaces[&0].size, RESIZED);
    refused(&mut d);
    d.stopped(0, vk::Result::TIMEOUT.into());
    d.recover_device().unwrap();
    assert_eq!(d.cx.ledger.borrow().handles(native.id), [None, None]);
    refused(&mut d);
    native.turned.set(None);
    d.replies.clear();
    d.show(0).unwrap();
    assert!(
        !d.replies.iter().any(|r| matches!(
            r.body,
            ReplyBody::Fault { .. } | ReplyBody::PresentSkipped { .. }
        )),
        "{:?}",
        d.replies
    );
    assert!(d.cx.ledger.borrow().handles(native.id)[0].is_some());
}

#[test]
fn an_unsupported_turn_is_refused_by_name_until_identity() {
    use vk::SurfaceTransformFlagsKHR as Turn;
    for turn in [Turn::HORIZONTAL_MIRROR, Turn::HORIZONTAL_MIRROR_ROTATE_90] {
        turned(turn, false);
    }
}

/// The capability query hides the turn, as an executor that never read the transform sees
/// it: the chain is replaced at each suboptimal present and no frame is refused.
#[test]
#[should_panic(expected = "a frame on a turned surface names the transform")]
fn seeded_turn_the_executor_cannot_see_is_not_refused() {
    turned(vk::SurfaceTransformFlagsKHR::HORIZONTAL_MIRROR, true);
}

#[test]
fn unsupported_rotation_without_driver_support_is_refused_by_name() {
    let id = SurfaceId(0);
    let mut d = VulkanDevice::new();
    d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm)
        .unwrap();
    d.show(0).unwrap();
    let native = d.surfaces[&0].native.clone();
    native.unsupported_turn.set(true);
    native
        .turned
        .set(Some(vk::SurfaceTransformFlagsKHR::ROTATE_90));
    d.show(0).unwrap();
    d.replies.clear();
    d.show(0).unwrap();
    let fault = d.replies.iter().find_map(|r| match &r.body {
        ReplyBody::Fault { reason, .. } => Some(reason.as_str()),
        _ => None,
    });
    assert!(
        fault.is_some_and(|r| r.contains("unsupported surface transform ROTATE_90")),
        "{:?}",
        d.replies
    );
}

#[test]
fn absent_display_timing_answers_not_reported_and_hidden_skips() {
    let mut d = VulkanDevice::new();
    let id = SurfaceId(0);
    d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm)
        .unwrap();
    d.show_as(0, 1).unwrap();
    let replies = d.poll();
    assert!(replies.iter().any(|r| {
        r.submission == SubmissionId(1)
            && r.body == ReplyBody::Presentation(Presentation::NotReported)
    }));

    d.set_surface_visible(id, false).unwrap();
    d.show_as(0, 2).unwrap();
    let replies = d.poll();
    assert!(replies.iter().any(|r| {
        r.submission == SubmissionId(2)
            && r.body == ReplyBody::Presentation(Presentation::PresentSkipped)
    }));
    assert!(replies.iter().any(|r| {
        r.submission == SubmissionId(2) && r.body == ReplyBody::PresentSkipped { surface: id }
    }));
    assert_eq!(d.next_poll_ns(), None);
}

#[test]
fn six_hundred_display_timing_submissions_answer_once_late_and_out_of_order() {
    use std::collections::BTreeSet;
    let mut d = VulkanDevice::new();
    d.cx.ledger.borrow_mut().display_timing = true;
    d.cx.ledger.borrow_mut().clock_ns = 1_000_000_000;
    let id = SurfaceId(0);
    d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm)
        .unwrap();

    let mut presented = BTreeMap::<u64, u64>::new();
    let mut pending = Vec::<(u64, u64, u32)>::new();
    let period = 16_666_667u64;

    for frame in 1..=600u64 {
        let now = 1_000_000_000 + frame * period;
        d.cx.ledger.borrow_mut().clock_ns = now;
        d.show_as(0, frame).unwrap();
        assert!(d.timing_expiry(SubmissionId(frame)).is_some());
        pending.push((
            frame,
            d.cx.ledger.borrow().submitted_timings.last().unwrap().0,
            d.cx.ledger.borrow().submitted_timings.last().unwrap().1,
        ));
        assert!(d.next_poll_ns().is_some());

        // Deliver in delayed, occasionally reversed out-of-order batches mimicking Android's lag.
        if pending.len() >= 6 {
            let drain_count = if frame % 7 == 0 { 2 } else { 1 };
            let mut batch: Vec<_> = pending.drain(..drain_count).collect();
            if batch.len() > 1 {
                batch.reverse();
            }
            let mut l = d.cx.ledger.borrow_mut();
            for (sub, chain, pid) in batch {
                l.past_timings
                    .entry(chain)
                    .or_default()
                    .push(timings::PastTiming {
                        present_id: pid,
                        actual_present_time: 1_000_000_000 + sub * period + 50_000_000,
                    });
            }
        }

        for r in d.poll() {
            if let ReplyBody::Presentation(Presentation::Presented { at }) = r.body {
                assert!(
                    presented.insert(r.submission.0, at).is_none(),
                    "duplicate presented answer for {:?}",
                    r.submission
                );
            }
        }
        assert!(
            d.surfaces[&0].awaiting_timings() <= timings::MAX_AWAITING,
            "awaiting record past 10 at frame {frame}"
        );
    }

    if !pending.is_empty() {
        {
            let mut l = d.cx.ledger.borrow_mut();
            for (sub, chain, pid) in pending.drain(..) {
                l.past_timings
                    .entry(chain)
                    .or_default()
                    .push(timings::PastTiming {
                        present_id: pid,
                        actual_present_time: 1_000_000_000 + sub * period + 50_000_000,
                    });
            }
        }
        for r in d.poll() {
            if let ReplyBody::Presentation(Presentation::Presented { at }) = r.body {
                assert!(presented.insert(r.submission.0, at).is_none());
            }
        }
    }

    assert_eq!(
        presented.keys().copied().collect::<BTreeSet<_>>(),
        (1..=600).collect::<BTreeSet<_>>()
    );
    for (sub, at) in presented {
        assert_eq!(at, 1_000_000_000 + sub * period + 50_000_000);
    }
    assert_eq!(d.next_poll_ns(), None);
}

#[test]
fn missing_zero_bounded_and_retired_display_timings_answer_not_reported() {
    let mut d = VulkanDevice::new();
    d.cx.ledger.borrow_mut().display_timing = true;
    d.cx.ledger.borrow_mut().clock_ns = 5_000_000_000;
    let id = SurfaceId(0);
    d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm)
        .unwrap();

    // Missing timing times out at 2 seconds with NotReported.
    d.show_as(0, 10).unwrap();
    assert_eq!(
        d.timing_expiry(SubmissionId(10)),
        Some(5_000_000_000 + timings::TIMING_TIMEOUT_NS)
    );
    d.cx.ledger.borrow_mut().clock_ns = 5_000_000_000 + timings::TIMING_TIMEOUT_NS - 1;
    assert!(
        !d.poll()
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Presentation(_)))
    );
    d.cx.ledger.borrow_mut().clock_ns = 5_000_000_000 + timings::TIMING_TIMEOUT_NS;
    assert!(d.poll().iter().any(|r| {
        r.submission == SubmissionId(10)
            && r.body == ReplyBody::Presentation(Presentation::NotReported)
    }));
    assert_eq!(d.next_poll_ns(), None);

    // Zero timestamp from driver becomes NotReported.
    d.show_as(0, 11).unwrap();
    let (chain, pid) = *d.cx.ledger.borrow().submitted_timings.last().unwrap();
    d.cx.ledger
        .borrow_mut()
        .past_timings
        .entry(chain)
        .or_default()
        .push(timings::PastTiming {
            present_id: pid,
            actual_present_time: 0,
        });
    assert!(d.poll().iter().any(|r| {
        r.submission == SubmissionId(11)
            && r.body == ReplyBody::Presentation(Presentation::NotReported)
    }));

    // Bounding at 10 evicts oldest 15 as NotReported when 25 arrive unacknowledged.
    let mut not_reported = Vec::new();
    for s in 100..125u64 {
        d.cx.ledger.borrow_mut().clock_ns += 16_000_000;
        d.show_as(0, s).unwrap();
        assert!(d.surfaces[&0].awaiting_timings() <= timings::MAX_AWAITING);
        for r in d.poll() {
            if r.body == ReplyBody::Presentation(Presentation::NotReported) {
                not_reported.push(r.submission.0);
            }
        }
    }
    assert_eq!(not_reported, (100..115).collect::<Vec<_>>());
    assert_eq!(d.surfaces[&0].awaiting_timings(), 10);

    // Chain replacement retires the remaining 10 as NotReported.
    d.resize_surface(id, RESIZED).unwrap();
    let retired_on_resize: Vec<u64> = d
        .poll()
        .into_iter()
        .filter(|r| r.body == ReplyBody::Presentation(Presentation::NotReported))
        .map(|r| r.submission.0)
        .collect();
    assert_eq!(retired_on_resize, (115..125).collect::<Vec<_>>());

    // Detach retires remaining awaiting entries as NotReported.
    for s in 200..205u64 {
        d.show_as(0, s).unwrap();
    }
    d.detach_surface(id).unwrap();
    let retired_on_detach: Vec<u64> = d
        .poll()
        .into_iter()
        .filter(|r| r.body == ReplyBody::Presentation(Presentation::NotReported))
        .map(|r| r.submission.0)
        .collect();
    assert_eq!(retired_on_detach, (200..205).collect::<Vec<_>>());

    // Device loss retires remaining awaiting entries as NotReported.
    d.attach_headless_surface(id, RESIZED, Format::Bgra8Unorm)
        .unwrap();
    for s in 300..304u64 {
        d.show_as(0, s).unwrap();
    }
    d.lose_device();
    let retired_on_loss: Vec<u64> = d
        .poll()
        .into_iter()
        .filter(|r| r.body == ReplyBody::Presentation(Presentation::NotReported))
        .map(|r| r.submission.0)
        .collect();
    assert_eq!(retired_on_loss, (300..304).collect::<Vec<_>>());
}

#[test]
fn android_180_rotation_rebuilds_via_suboptimal_without_resize() {
    let id = SurfaceId(0);
    let mut d = VulkanDevice::new();
    d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm)
        .unwrap();
    d.show_as(0, 1).unwrap();
    assert_eq!(
        d.surfaces[&0].chain_rotation(),
        Some(rotation::Rotation::Identity)
    );
    assert_eq!(d.surfaces[&0].chain_extent(), Some(SIZE));

    let native = d.surfaces[&0].native.clone();
    native
        .turned
        .set(Some(vk::SurfaceTransformFlagsKHR::ROTATE_180));
    d.replies.clear();
    d.show_as(0, 2).unwrap();
    assert!(d.surfaces[&0].needs_rebuild());

    // Next frame rebuilds automatically at 180 degrees with zero resize events.
    d.replies.clear();
    d.show_as(0, 3).unwrap();
    assert_eq!(
        d.surfaces[&0].chain_rotation(),
        Some(rotation::Rotation::Rotate180)
    );
    assert_eq!(d.surfaces[&0].chain_extent(), Some(SIZE));
    assert!(!d.surfaces[&0].needs_rebuild());
    assert!(!d.replies.iter().any(|r| {
        matches!(
            r.body,
            ReplyBody::Fault { .. } | ReplyBody::PresentSkipped { .. }
        )
    }));
}

#[test]
fn android_quarter_turns_skip_until_late_size_and_swap_chain_extent() {
    use vk::SurfaceTransformFlagsKHR as Turn;
    let swapped = Size {
        width: SIZE.height,
        height: SIZE.width,
    };
    for (turn, expected_rot) in [
        (Turn::ROTATE_90, rotation::Rotation::Rotate90),
        (Turn::ROTATE_270, rotation::Rotation::Rotate270),
    ] {
        let id = SurfaceId(0);
        let mut d = VulkanDevice::new();
        d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm)
            .unwrap();
        d.show_as(0, 1).unwrap();

        let native = d.surfaces[&0].native.clone();
        native.turned.set(Some(turn));
        native.extent.set(Some(swapped));
        d.show_as(0, 2).unwrap();
        assert!(d.surfaces[&0].needs_rebuild());

        // Before late resize_window arrives, frames skip cleanly with zero faults.
        for sub in 3..5 {
            d.replies.clear();
            d.show_as(0, sub).unwrap();
            assert!(
                !d.replies
                    .iter()
                    .any(|r| matches!(r.body, ReplyBody::Fault { .. }))
                    && d.replies
                        .iter()
                        .any(|r| r.body == ReplyBody::PresentSkipped { surface: id }),
                "{turn:?}: {:?}",
                d.replies
            );
        }

        // Late size event delivers swapped user extent; chain builds in natural orientation SIZE.
        d.resize_window(id, swapped).unwrap();
        assert_eq!(d.surfaces[&0].chain_rotation(), Some(expected_rot));
        assert_eq!(d.surfaces[&0].chain_extent(), Some(SIZE));
        assert!(!d.surfaces[&0].needs_rebuild());

        d.replies.clear();
        d.show_as(0, 5).unwrap();
        assert!(!d.surfaces[&0].needs_rebuild());
        assert!(!d.replies.iter().any(|r| {
            matches!(
                r.body,
                ReplyBody::Fault { .. } | ReplyBody::PresentSkipped { .. }
            )
        }));
    }
}

#[test]
fn abandoned_device_drop_and_failed_recover_unattached_stop_pacing() {
    use std::cell::Cell;
    let id = SurfaceId(0);

    // Timeout abandonment during Drop stops pacing before forgetting surfaces.
    let stopped_on_drop = Rc::new(Cell::new(false));
    {
        let mut d = VulkanDevice::new();
        d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm)
            .unwrap();
        d.show(0).unwrap();
        let flag = stopped_on_drop.clone();
        d.surfaces
            .get_mut(&0)
            .unwrap()
            .set_pacing(1, Box::new(move || flag.set(true)));
        d.cx.ledger.borrow_mut().armed = Some((ffi::Point::Idle, vk::Result::TIMEOUT));
    }
    assert!(
        stopped_on_drop.get(),
        "abandoned generation must stop pacing on drop"
    );

    // Failed recover_unattached drops old device cleanly and stops its pacing link.
    let stopped_on_recover_err = Rc::new(Cell::new(false));
    let mut d = VulkanDevice::new();
    d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm)
        .unwrap();
    d.show(0).unwrap();
    let flag = stopped_on_recover_err.clone();
    d.surfaces
        .get_mut(&0)
        .unwrap()
        .set_pacing(2, Box::new(move || flag.set(true)));
    d.cx.ledger.borrow_mut().armed = Some((ffi::Point::Idle, vk::Result::TIMEOUT));
    let err = d
        .recover_unattached(2)
        .err()
        .expect("idle timeout fails recover");
    assert!(err.contains("fix: "));
    drop(d);
    assert!(
        stopped_on_recover_err.get(),
        "dropping failed recover_unattached must stop pacing"
    );
}
