//! The calling thread owns one world, its device and its presentation ledger.
#![forbid(unsafe_code)]

mod channel;
mod forecast;
mod host;
mod ledger;
mod record;
mod windows;
#[cfg(exact_game_two_contacts)]
pub use channel::ContactEdge;
pub use channel::{channel, channel_with_wake, Handle, Notices, Posted, Unsent, UnsentKind};
pub use exact_gpu_device::{FrameExecutor, NoticeWake, TargetKind, Wait};
pub use forecast::Forecast;
pub use host::*;
pub use ledger::{Outcomes, Reading, MAX_PICTURES, MAX_STAMPS};
pub use record::Snapshot;
pub use windows::{WindowEnd, WindowId, WindowWait};

pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

use channel::Notice;
use exact_game_host::{
    Event, Failed, Format, Frame, FrameAnswer, HostTime, Input, Made, Next, Occupancy, Refusal,
    ViewFacts, WallTime, World, MAX_POST_BYTES,
};
use exact_gpu_device::{
    Command, Device, PresentTarget, Presentation, Reply, ReplyBody, SubmissionId, Submissions,
    SurfaceId,
};
use ledger::{prefer, Ledger};
use std::{
    cmp::Ordering, collections::HashMap, num::NonZeroU32, sync::mpsc::TryRecvError, thread,
    time::Duration,
};

/// Each reply's receipt kind, the preferred outcome per submission, and failure positions.
type Receipts = (Vec<bool>, HashMap<u64, Presentation>, Vec<usize>);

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
    /// Polls that built a receipt index, counted in development builds.
    #[cfg(debug_assertions)]
    indexed: usize,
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
        crate::lock(&notices.windows).launch(window, facts, at);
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
            #[cfg(debug_assertions)]
            indexed: 0,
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

    /// The earliest picture submitted and not yet settled, by an outcome, a
    /// withdrawal or a loss. A picture's outcome is the first one only once
    /// every picture before it has settled: readings can come out of order.
    pub fn unsettled_picture(&self) -> Option<SubmissionId> {
        self.ledger.earliest()
    }

    /// Timing observations accepted by the world and still owed.
    pub fn retained_stamps(&self) -> usize {
        self.ledger.retained()
    }

    /// Polls that indexed their replies' receipts: only those with a picture pending.
    #[cfg(debug_assertions)]
    pub fn receipt_indexes(&self) -> usize {
        self.indexed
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
        if self.lost {
            return Ok(());
        }
        let now = self.host.monotonic().0;
        let due = |at: u64| at <= now;
        if feedback || self.ledger.expiry().is_some_and(due) || self.poll_by().is_some_and(due) {
            self.poll()?;
            if !self.lost && self.ledger.expiry().is_some_and(due) {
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
            .chain(self.ledger.expiry().filter(|_| !self.lost))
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
            || crate::lock(&self.notices.windows).pending()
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
        let present = answer.picture.filter(|_| fits).map(|texture| {
            let index = frame.commands.len() as u32;
            frame.commands.push(Command::Present {
                target: PresentTarget::Surface {
                    surface: self.surface,
                    texture,
                },
            });
            index
        });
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
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(id) = id {
            self.ledger.submitted(id, self.surface);
        }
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
            self.ledger.picture(id, update, present, self.surface);
        }
        self.poll()?;
        if !self.lost && self.hz != Some(answer.max_hz) {
            self.host
                .executor()
                .rate(self.device.as_mut().unwrap(), self.surface, answer.max_hz)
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

    /// A skip names the surface its picture was drawn for, which a later window may replace.
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
    fn tell_presentation(&mut self, id: SubmissionId, outcome: Presentation, surface: SurfaceId) {
        let body = match outcome {
            #[cfg(not(target_arch = "wasm32"))]
            Presentation::PresentSkipped => ReplyBody::PresentSkipped { surface },
            other => ReplyBody::Presentation(other),
        };
        self.world.as_mut().unwrap().replies(&[Reply {
            submission: id,
            generation: self.generation,
            body,
        }]);
    }
    fn presentation(&mut self, id: SubmissionId, outcome: Presentation) {
        if let Some((owed, outcome, surface)) = self
            .ledger
            .answer(id, outcome, |r| self.host.output(Output::Reading(r)))
        {
            self.tell_presentation(id, outcome, surface);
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
        self.apply_replies(batch)
    }
    fn receipt(&self, reply: &Reply) -> Option<Presentation> {
        if reply.generation != self.generation {
            return None;
        }
        match &reply.body {
            ReplyBody::Presentation(outcome) => Some(outcome.clone()),
            // A typed skip answers the picture drawn for that surface.
            #[cfg(not(target_arch = "wasm32"))]
            ReplyBody::PresentSkipped { surface }
                if *surface == self.ledger.drawn_for(reply.submission, self.surface) =>
            {
                Some(Presentation::PresentSkipped)
            }
            _ => None,
        }
    }
    /// Which replies are picture receipts, read once before any of them settles a picture,
    /// the preferred outcome for each submission, and in the same pass the positions of
    /// this generation's failures.
    fn receipts(&self, batch: &[Reply]) -> Receipts {
        let mut best = HashMap::new();
        let mut failures = Vec::new();
        let kinds = batch
            .iter()
            .enumerate()
            .map(|(i, reply)| {
                let outcome = self.receipt(reply);
                if let Some(outcome) = &outcome {
                    let kept = best
                        .entry(reply.submission.0)
                        .or_insert_with(|| outcome.clone());
                    if prefer(outcome, kept) {
                        *kept = outcome.clone();
                    }
                } else if reply.generation == self.generation
                    && matches!(reply.body, ReplyBody::Refused(_) | ReplyBody::Fault { .. })
                {
                    failures.push(i);
                }
                outcome.is_some()
            })
            .collect();
        (kinds, best, failures)
    }
    /// A fault can leave the mounted present intact or accompany its receipt.
    fn withdraw_failed(&mut self, r: &Reply, receipts: &HashMap<u64, Presentation>) {
        if let ReplyBody::Fault { command_index, .. } = r.body {
            let at = command_index.and_then(|index| self.ledger.fault_at(r.submission, index));
            if at == Some(Ordering::Less) {
                return;
            }
            let in_batch = receipts.contains_key(&r.submission.0);
            if self.ledger.confirm_presentation(r.submission, in_batch) {
                return;
            }
            // A fault at the mounted present acknowledges it. Its own receipt
            // settles it once, by the expiry the acknowledgement starts.
            if at == Some(Ordering::Equal) {
                self.ledger.commit(r.submission, |began| {
                    self.host
                        .executor()
                        .expires(self.device.as_ref().unwrap(), r.submission, began)
                });
                return;
            }
        }
        let owed = self
            .ledger
            .withdraw(r.submission, |v| self.host.output(Output::Reading(v)));
        if owed && matches!(r.body, ReplyBody::Fault { .. }) {
            self.next = Next::Frame;
        }
    }
    fn apply_replies(&mut self, batch: Vec<Reply>) -> bool {
        let mut lost = false;
        // With no picture pending, no reply can settle one: each is classified where it
        // is met, and nothing is indexed.
        let (kinds, mut receipts) = if self.ledger.is_empty() {
            (None, HashMap::new())
        } else {
            #[cfg(debug_assertions)]
            {
                self.indexed += 1;
            }
            let (kinds, receipts, failures) = self.receipts(&batch);
            for i in failures {
                self.withdraw_failed(&batch[i], &receipts);
            }
            (Some(kinds), receipts)
        };
        for (i, reply) in batch.into_iter().enumerate() {
            if reply.generation != self.generation {
                continue;
            }
            let receipt = match &kinds {
                Some(kinds) => kinds[i],
                None => self.receipt(&reply).is_some(),
            };
            let id = reply.submission;
            if receipt {
                if let Some(outcome) = receipts.remove(&id.0) {
                    self.presentation(id, outcome);
                }
                continue;
            }
            match reply.body {
                ReplyBody::Committed => {
                    self.world.as_mut().unwrap().replies(&[reply]);
                    if let Some((missed, early)) = self.ledger.commit(id, |began| {
                        self.host
                            .executor()
                            .expires(self.device.as_ref().unwrap(), id, began)
                    }) {
                        if let Some(surface) = missed {
                            if self
                                .ledger
                                .withdraw(id, |v| self.host.output(Output::Reading(v)))
                            {
                                self.tell_presentation(id, Presentation::PresentSkipped, surface);
                                self.next = Next::Frame;
                            }
                        } else if let Some(early) = early {
                            // A receipt later in this batch can supersede the buffered one.
                            let outcome = match receipts.remove(&id.0) {
                                Some(polled) if prefer(&polled, &early) => polled,
                                _ => early,
                            };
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
                            if !receipts.contains_key(&id.0) {
                                if let Some(outcome) = self.ledger.take_confirmed(id) {
                                    self.presentation(id, outcome);
                                }
                            }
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
    fn settle_buffered_presentations(&mut self, fallbacks: bool) {
        while let Some((id, shown)) = self.ledger.confirmed_before_close(fallbacks) {
            self.presentation(id, shown);
        }
    }
    fn lose(&mut self) -> Result<(), Refusal> {
        self.lost = true;
        // A fallback waits for the retiring replies, which can carry a shown time.
        self.settle_buffered_presentations(false);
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
        let mut batch = d.poll();
        self.settle_retired_replies(&mut batch);
        // The retiring generation settles before the replacement can refuse.
        self.settle_buffered_presentations(true);
        self.ledger.lose(|r| self.host.output(Output::Reading(r)));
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
        if self.apply_replies(batch) {
            self.lose()?;
        }
        Ok(())
    }

    /// Receipts, readbacks and failures of the retiring generation reach the world and
    /// host before the generation advances past them.
    fn settle_retired_replies(&mut self, batch: &mut Vec<Reply>) {
        let (kinds, mut receipts, _) = self.receipts(batch);
        let mut kinds = kinds.into_iter();
        batch.retain(|reply| {
            let answered = kinds.next() == Some(true);
            if answered {
                if let Some(outcome) = receipts.remove(&reply.submission.0) {
                    if self.ledger.confirm_presentation(reply.submission, true) {
                        self.presentation(reply.submission, outcome);
                    }
                }
                return false;
            }
            if reply.generation != self.generation {
                return true;
            }
            match &reply.body {
                ReplyBody::Readback { .. } => {}
                ReplyBody::Fault { reason, .. }
                | ReplyBody::Refused(exact_gpu_device::Refusal { reason, .. }) => {
                    self.host.output(Output::Refused(Refusal(reason.clone())))
                }
                _ => return true,
            }
            // A refused submission showed nothing. Its stamps go to its successor, whose
            // receipt can be in this batch or already settled.
            if matches!(reply.body, ReplyBody::Refused(_)) {
                self.ledger
                    .withdraw(reply.submission, |v| self.host.output(Output::Reading(v)));
            }
            self.world
                .as_mut()
                .unwrap()
                .replies(std::slice::from_ref(reply));
            false
        });
    }
}

mod lifecycle;
