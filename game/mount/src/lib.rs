//! The calling thread owns one world, its device and its presentation ledger.
#![forbid(unsafe_code)]

mod channel;
mod forecast;
pub use exact_gpu_device::pacing::{FrameExecutor, NoticeWake, TargetKind, Wait};
mod host;
mod ledger;
mod record;
mod windows;
pub use channel::{channel, channel_with_wake, Handle, Notices, Posted, Unsent};
pub use forecast::Forecast;
pub use host::*;
pub use ledger::{Outcomes, Reading, MAX_PICTURES, MAX_STAMPS};
pub use record::Snapshot;
pub use windows::{WindowEnd, WindowId, WindowWait};

use channel::Notice;
use exact_game_host::{
    Event, Failed, Format, Frame, FrameAnswer, HostTime, Input, Made, Next, Occupancy, Refusal,
    ViewFacts, WallTime, World, MAX_POST_BYTES,
};
use exact_gpu_device::{
    Command, Device, PresentTarget, Presentation, Reply, ReplyBody, SubmissionId, Submissions,
    SurfaceId,
};
use ledger::Ledger;
use std::{num::NonZeroU32, sync::mpsc::TryRecvError, thread, time::Duration};

/// Arguments and envelope are borrowed only while constructing the world.
pub struct Launch<'a, M, W> {
    pub make: M,
    pub args: &'a str,
    /// Wall time sampled by the caller at the mount notification.
    pub at: WallTime,
    pub kept: Option<&'a [u8]>,
    pub window: W,
    pub facts: ViewFacts,
}

/// A turn either took a frame, reached a wait, or released the mount.
#[derive(Debug)]
pub enum Turn {
    Frame(FrameAnswer),
    Wait(Next),
    Ended,
}

pub struct Mount<E, D: Device, H: FrameHost<D>> {
    host: H,
    device: Option<D>,
    world: Option<Box<dyn World<E>>>,
    notices: Notices<E, H::Window>,
    window: Option<H::Window>,
    surface: SurfaceId,
    window_id: Option<WindowId>,
    asking: bool,
    viewed: bool,
    closed: Option<lifecycle::ClosedWindow>,
    format: Format,
    pixels: [u32; 2],
    shown: bool,
    hidden: bool,
    active: bool,
    lost: bool,
    generation: u32,
    hz: Option<NonZeroU32>,
    next: Next,
    occupancy: Occupancy,
    back: usize,
    serial: Submissions,
    ledger: Ledger,
}

impl<E, D: Device, H: FrameHost<D>> Mount<E, D, H> {
    /// Construct and attach on this thread, returning None for a cancelled launch.
    pub fn open<M>(
        mut host: H,
        mut device: D,
        notices: Notices<E, H::Window>,
        launch: Launch<'_, M, H::Window>,
    ) -> Result<Option<Self>, Refusal>
    where
        M: FnOnce(&str, Option<&[u8]>, WallTime) -> Result<Made<E>, Refusal>,
    {
        let Launch {
            make,
            at,
            args,
            kept,
            window,
            facts,
        } = launch;
        notices.bind();
        notices.windows.lock().unwrap().launch(window, facts, at);
        if notices.shared.ended() {
            return Ok(None);
        }
        let generation = device.generation();
        let format = host.format();
        let setup = (|| {
            let (mut world, occupancy) = match make(args, kept, at)? {
                Made::Ready { world, occupancy } => (world, occupancy),
                Made::SetAside {
                    fresh,
                    occupancy,
                    why,
                } => {
                    let bytes = kept.ok_or_else(|| {
                        Refusal("supply the refused envelope to set aside".into())
                    })?;
                    host.envelope(bytes, Some(&why))?;
                    (fresh, occupancy)
                }
            };
            if occupancy.entries > exact_game_host::MAX_INPUTS_WITH_LOSS
                || occupancy.post_bytes > MAX_POST_BYTES
            {
                return Err(Refusal("restore a world within its input bounds".into()));
            }
            world.shaders(format, generation, &mut |bytes| {
                host.executor().register(&mut device, bytes)
            })?;
            Ok((world, occupancy))
        })();
        let (world, occupancy) = match setup {
            Err(_) if notices.shared.ended() => return Ok(None),
            other => other?,
        };
        let mut mount = Self {
            host,
            device: Some(device),
            world: Some(world),
            notices,
            window: None,
            surface: SurfaceId(0),
            window_id: None,
            asking: false,
            viewed: false,
            closed: None,
            format,
            pixels: [0, 0],
            shown: true,
            hidden: false,
            active: true,
            lost: false,
            generation,
            hz: None,
            next: Next::Frame,
            occupancy,
            back: 0,
            serial: Submissions::default(),
            ledger: Ledger::default(),
        };
        let attached = if mount.notices.shared.ended() {
            Ok(())
        } else {
            mount.windows(0)
        };
        if mount.notices.shared.ended() {
            let _ = mount.close(at, false);
            return Ok(None);
        }
        attached?;
        if !mount.notices.shared.init(occupancy) {
            let _ = mount.close(at, false);
            return Ok(None);
        }
        mount.host.output(Output::FreshPresses);
        Ok(Some(mount))
    }
    /// Read the adapter's destinations and observations on the frame thread.
    pub fn host(&self) -> &H {
        &self.host
    }
    /// Cumulative terminal picture outcomes for this mount, across generations.
    pub fn counts(&self) -> Outcomes {
        self.ledger.counts
    }

    /// Timing observations accepted by the world and still owed.
    pub fn retained_stamps(&self) -> usize {
        self.ledger.retained()
    }

    /// Drive the executor wait until the mount retires.
    pub fn run(&mut self, bound: Duration) -> Result<(), Failed> {
        while !matches!(self.advance(bound, true)?, Turn::Ended) {}
        Ok(())
    }
    /// A dispatcher's turn returns its next absolute idle deadline. The continuous
    /// driver parks through the executor with exactly that schedule.
    pub fn turn(&mut self, bound: Duration) -> Result<Turn, Failed> {
        self.advance(bound, false)
    }

    fn advance(&mut self, bound: Duration, park: bool) -> Result<Turn, Failed> {
        if self.world.is_none() {
            return Ok(Turn::Ended);
        }
        let result = self.step(bound, park);
        if let Err(failure) = &result {
            self.host.output(Output::Refused(failure.why.clone()));
            let at = self.host.wall();
            if self.world.is_some() {
                let _ = self.close(at, false);
            }
        }
        result
    }

    fn updates(&mut self, enabled: bool) -> Result<(), Refusal> {
        if self.asking != enabled {
            self.host.executor().updates(enabled).map_err(Refusal)?;
            self.asking = enabled;
        }
        Ok(())
    }
    fn poll_by(&mut self) -> Option<u64> {
        self.device
            .as_ref()
            .filter(|_| !self.lost)
            .and_then(|d| self.host.executor().poll_by(d))
    }
    fn check_replies(&mut self, feedback: bool) -> Result<(), Refusal> {
        let now = self.host.monotonic().0;
        let due = |at: u64| at <= now;
        if feedback || self.ledger.expiry().is_some_and(due) || self.poll_by().is_some_and(due) {
            self.poll()?;
            if self.ledger.expiry().is_some_and(due) {
                return Err(Refusal(
                    "executor missed its presentation expiry; supply a terminal reply".into(),
                ));
            }
            if self.poll_by().is_some_and(due) {
                return Err(Refusal(
                    "advance the executor poll deadline after draining ready replies".into(),
                ));
            }
        }
        Ok(())
    }
    fn schedule(&mut self) -> (Next, Option<u64>) {
        let now = self.host.monotonic();
        let schedule = if self.hidden || !self.active || self.window.is_none() || self.ledger.full()
        {
            Next::Rest
        } else {
            self.next
        };
        let asking = matches!(schedule, Next::Frame) || matches!(schedule,Next::Sleep(t) if t<=now);
        let sleep = match schedule {
            Next::Sleep(t) if t > now => Some(t.0),
            _ => None,
        };
        let deadline = sleep
            .into_iter()
            .chain(self.poll_by())
            .chain(self.ledger.expiry())
            .min();
        let idle = if asking {
            Next::Frame
        } else {
            deadline.map_or(Next::Rest, |d| Next::Sleep(HostTime(d)))
        };
        (idle, deadline)
    }
    fn step(&mut self, bound: Duration, park: bool) -> Result<Turn, Failed> {
        let wake = self.notices.wake();
        self.drain()?;
        if self.world.is_none() {
            return Ok(Turn::Ended);
        }
        let feedback = self.notices.feedback();
        self.check_replies(feedback)?;
        let visible = !self.hidden && self.active && self.window.is_some();
        if visible && self.lost && !feedback {
            self.recover()?;
        }
        let (idle, deadline) = self.schedule();
        let asking = idle == Next::Frame;
        self.updates(asking && !self.lost)?;
        if feedback || (!asking && !park) {
            return Ok(Turn::Wait(idle));
        }
        let result = self
            .host
            .executor()
            .wait(
                &wake,
                deadline,
                bound.as_nanos().try_into().unwrap_or(u64::MAX),
            )
            .map_err(Refusal)?;
        let began = self.host.monotonic();
        if matches!(result, Wait::Rest) && asking {
            self.next = Next::Rest;
            self.updates(false)?;
        }
        // This check takes the frame. An end published afterwards waits for submit.
        // Release an unused drawable before draining an end that can acknowledge it.
        if wake.interrupted()
            || self.notices.pending() != 0
            || self.notices.windows.lock().unwrap().pending()
        {
            drop(result);
            self.drain()?;
            return Ok(if self.world.is_none() {
                Turn::Ended
            } else {
                Turn::Wait(self.schedule().0)
            });
        }
        if !asking {
            return Ok(Turn::Wait(idle));
        }
        let Wait::Update {
            target,
            period,
            kind,
            binding,
        } = result
        else {
            return Ok(Turn::Wait(self.schedule().0));
        };
        let update = FrameTiming {
            kind,
            clock: exact_game_host::FrameClock {
                began,
                target: HostTime(target),
                period,
            },
        };
        self.draw(update, binding)
    }

    fn draw(
        &mut self,
        update: FrameTiming,
        binding: <H::Executor as FrameExecutor<D>>::Binding,
    ) -> Result<Turn, Failed> {
        let d = self.device.as_mut().unwrap();
        let fits = self.host.fits(d, self.pixels);
        let mut frame = Frame {
            commands: Vec::new(),
            bytes: Vec::new(),
        };
        let world = self.world.as_mut().unwrap();
        let answer = world.frame(update.clock, &mut frame)?;
        if let Some(texture) = answer.picture.filter(|_| fits) {
            frame.commands.push(Command::Present {
                target: PresentTarget::Surface {
                    surface: self.surface,
                    texture,
                },
            });
        }
        let restored = self.occupancy.entries - self.ledger.accepted.len();
        let consumed = self
            .occupancy
            .entries
            .saturating_sub(answer.occupancy.entries);
        if answer.inputs.admitted != consumed.saturating_sub(restored)
            || answer.inputs.clamped > answer.inputs.admitted
            || answer.occupancy.entries > self.occupancy.entries
            || answer.occupancy.post_bytes > self.occupancy.post_bytes
        {
            return Err(Refusal(
                "return the live input count and the remaining queue occupancy".into(),
            )
            .into());
        }
        let id = (!frame.commands.is_empty() || answer.picture.is_some())
            .then(|| self.serial.submit(d, &frame));
        drop(binding);
        self.notices.shared.consumed(
            self.occupancy.entries - answer.occupancy.entries,
            self.occupancy.post_bytes - answer.occupancy.post_bytes,
        );
        self.occupancy = answer.occupancy;
        self.ledger.admitted(answer.inputs.admitted);
        self.next = answer.next;
        if answer.picture.is_some() {
            let id = id.unwrap();
            self.ledger.picture(id, update, !fits);
        }
        self.poll()?;
        if !self.lost && self.hz != Some(answer.max_hz) {
            self.host
                .executor()
                .rate(self.device.as_mut().unwrap(), answer.max_hz)
                .map_err(Refusal)?;
            self.hz = Some(answer.max_hz);
        }
        let mut text = String::new();
        match self.world.as_mut().unwrap().record(&mut text) {
            Ok(record) => {
                for why in record.refused {
                    self.host.output(Output::Refused(why));
                }
                if let Some(sequence) = record.sequence {
                    if self
                        .notices
                        .shared
                        .records
                        .publish(&mut self.back, Snapshot { sequence, text })
                    {
                        self.host.output(Output::RecordReady);
                    }
                }
            }
            Err(why) => self.host.output(Output::Refused(why)),
        }
        if self.next != Next::Frame || self.ledger.full() {
            self.updates(false)?;
        }
        Ok(Turn::Frame(answer))
    }

    fn tell_presentation(&mut self, id: SubmissionId, outcome: Presentation) {
        let body = match outcome {
            #[cfg(not(target_arch = "wasm32"))]
            Presentation::PresentSkipped => ReplyBody::PresentSkipped {
                surface: self.surface,
            },
            other => ReplyBody::Presentation(other),
        };
        self.world.as_mut().unwrap().replies(&[Reply {
            submission: id,
            generation: self.generation,
            body,
        }]);
    }
    fn presentation(&mut self, id: SubmissionId, outcome: Presentation) {
        if let Some(owed) = self.ledger.answer(id, outcome.clone(), |r| {
            self.host.output(Output::Reading(r))
        }) {
            self.tell_presentation(id, outcome);
            if owed {
                self.next = Next::Frame;
            }
        }
    }
    fn poll(&mut self) -> Result<(), Refusal> {
        if self.drain_replies() {
            self.lose()?;
        }
        Ok(())
    }
    fn drain_replies(&mut self) -> bool {
        if self.lost || self.device.is_none() {
            return false;
        }
        let batch = self.device.as_mut().unwrap().poll();
        let mut lost = false;
        // A refusal or backend fault invalidates its submission, even when its
        // acknowledgement or display callback is earlier in this poll.
        for r in &batch {
            if r.generation == self.generation
                && matches!(r.body, ReplyBody::Refused(_) | ReplyBody::Fault { .. })
            {
                let owed = self
                    .ledger
                    .withdraw(r.submission, |v| self.host.output(Output::Reading(v)));
                if owed && matches!(r.body, ReplyBody::Fault { .. }) {
                    self.next = Next::Frame;
                }
            }
        }
        for reply in batch {
            if reply.generation != self.generation {
                continue;
            }
            let id = reply.submission;
            match reply.body {
                ReplyBody::Presentation(outcome) => self.presentation(id, outcome),
                #[cfg(not(target_arch = "wasm32"))]
                ReplyBody::PresentSkipped { .. } => {
                    self.presentation(id, Presentation::PresentSkipped)
                }
                ReplyBody::Committed => {
                    self.world.as_mut().unwrap().replies(&[reply]);
                    if let Some((missed, early)) = self.ledger.commit(id, |began| {
                        self.host
                            .executor()
                            .expires(self.device.as_ref().unwrap(), id, began)
                    }) {
                        if missed {
                            if self
                                .ledger
                                .withdraw(id, |v| self.host.output(Output::Reading(v)))
                            {
                                self.tell_presentation(id, Presentation::PresentSkipped);
                                self.next = Next::Frame;
                            }
                        } else if let Some(outcome) = early {
                            self.presentation(id, outcome);
                        }
                    }
                }
                _ => {
                    match &reply.body {
                        ReplyBody::DeviceLost { generation } => {
                            lost |= *generation == self.generation
                        }
                        ReplyBody::Refused(why) => {
                            self.host
                                .output(Output::Refused(Refusal(why.reason.clone())));
                            lost = true;
                        }
                        ReplyBody::Fault { reason, .. } => {
                            self.host.output(Output::Refused(Refusal(reason.clone())))
                        }
                        _ => {}
                    }
                    self.world.as_mut().unwrap().replies(&[reply]);
                }
            }
        }
        lost
    }
    fn lose(&mut self) -> Result<(), Refusal> {
        self.lost = true;
        while let Some((id, shown)) = self.ledger.shown_before_loss() {
            self.presentation(id, shown);
        }
        self.ledger.lose();
        self.updates(false)?;
        self.hz = None;
        self.next = Next::Frame;
        self.world
            .as_mut()
            .unwrap()
            .state(Event::Lose, self.host.wall())
    }
    fn recover(&mut self) -> Result<(), Refusal> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Refusal("device generation exhausted; remount".into()))?;
        let mut d = self
            .host
            .executor()
            .recover(self.device.take(), generation)
            .map_err(Refusal)?;
        if d.generation() != generation {
            return Err(Refusal(
                "open the replacement device at the requested generation".into(),
            ));
        }
        let surface = self
            .host
            .attach(&mut d, self.window.as_ref().unwrap(), self.pixels)?;
        let world = self.world.as_mut().unwrap();
        world.state(Event::Recover, self.host.wall())?;
        world.shaders(self.format, generation, &mut |b| {
            self.host.executor().register(&mut d, b)
        })?;
        self.device = Some(d);
        self.generation = generation;
        self.surface = surface;
        self.lost = false;
        self.next = Next::Frame;
        Ok(())
    }
}

mod lifecycle;
