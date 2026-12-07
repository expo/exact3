//! Armed deadlines and arrival-stamped input admission for [`CoreEngine`].
use super::*;
use exact_core_plan::MAX_CLOCK;

#[derive(Clone, Copy, Default)]
pub(super) enum PostedOrder {
    #[default]
    Arrival,
    Worker(f64),
    Untimed,
}

#[derive(Default)]
pub(super) struct ClockArm {
    serial: u64,
    active: bool,
    pub(super) selected: bool,
    pub(super) before_open: Option<Box<dyn FnMut() -> f64>>,
    last_arrival: Option<f64>,
}

impl ClockArm {
    pub(super) fn retire(&mut self) {
        self.active = false;
    }

    pub(super) fn owner(&self) -> Option<u64> {
        self.active.then_some(self.serial)
    }

    fn lease(&mut self) -> u64 {
        if !self.active {
            self.serial = self
                .serial
                .checked_add(1)
                .expect("clock arm identities exhausted");
            self.active = true;
        }
        self.serial
    }
}

fn clamp_clock(sample: f64, floor: f64) -> f64 {
    if (floor..=MAX_CLOCK).contains(&sample) {
        sample
    } else {
        floor
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    pub(super) fn session_id(&self) -> u64 {
        self.scene.session()
    }

    pub(super) fn posted_len(&self) -> usize {
        self.queue.len()
    }

    pub(super) fn clock_selected(&self) -> bool {
        self.clock_arm.selected || self.clock.is_some()
    }

    pub(super) fn queued_wake_owner(&self) -> Option<u64> {
        self.queue
            .front()
            .and_then(|item| item.wake.map(|(arm, _)| arm.owner))
    }

    pub(super) fn turns_from_mut(&mut self, from: u64) -> &mut [Turn] {
        let start = usize::try_from(from.saturating_sub(self.forgotten)).unwrap_or(usize::MAX);
        self.turns.get_mut(start..).unwrap_or(&mut [])
    }

    pub(super) fn retire_clock_arm(&mut self) {
        self.clock_arm.retire();
    }

    pub(super) fn install_before_open_clock(&mut self) {
        if let Some(clock) = self.clock_arm.before_open.take() {
            self.clock = Some(clock);
            self.clock_arm.retire();
        }
    }

    pub(super) fn lend_clock(&mut self, clock: Box<dyn FnMut() -> f64>) -> Verdict {
        if self.session.is_none() {
            self.clock_arm.before_open = Some(clock);
            return Verdict::Accepted;
        }
        self.clock = Some(clock);
        self.clock_arm.retire();
        Verdict::Accepted
    }

    pub(super) fn refuses_raw_clock(&self, event: &Event) -> bool {
        matches!(event, Event::Clock { .. }) && self.clock_arm.selected && self.clock.is_some()
    }

    fn clock_floor(&self) -> f64 {
        let now = self.session.as_ref().map_or(0., Session::now);
        self.clock_arm
            .last_arrival
            .map_or(now, |last| last.max(now))
    }

    fn read_live_floor(&mut self) -> Option<f64> {
        let floor = self.clock_floor();
        let sample = self.clock.as_mut()?();
        let reading = clamp_clock(sample, floor);
        self.clock_arm.last_arrival = Some(reading);
        Some(reading)
    }

    pub(super) fn capture_arm(&mut self) -> Option<ArmedDeadline> {
        self.clock_arm.selected = true;
        let Some(time) = self.issued_deadline() else {
            self.clock_arm.retire();
            return None;
        };
        let construction = self.receiver.epoch.construction(self.scene.session());
        Some(ArmedDeadline {
            time,
            construction,
            owner: self.clock_arm.lease(),
        })
    }

    fn check_wake(&self, arm: &ArmedDeadline, end: f64) -> Result<(), Verdict> {
        self.receiver
            .epoch
            .check_construction(self.scene.session(), &arm.construction, |_| true)?;
        if self.clock_arm.owner() != Some(arm.owner) {
            return Err(Verdict::OwnerGone);
        }
        let now = self.session.as_ref().ok_or(Verdict::Ended)?.now();
        if !end.is_finite() || end < now || end < arm.time.at_ms || end > MAX_CLOCK {
            return Err(Verdict::AppRefused);
        }
        Ok(())
    }

    pub(super) fn queue_deadline(&mut self, arm: ArmedDeadline, now_ms: f64) -> Verdict {
        if let Err(verdict) = self.check_wake(&arm, now_ms) {
            return verdict;
        }
        if self.queue.len() >= QUEUE_BOUND {
            return Verdict::QueueFull;
        }
        let arrival = Arrival::try_from(now_ms).ok();
        self.clock_arm.last_arrival = Some(self.clock_floor().max(now_ms));
        self.queue.push_back(QueuedInput {
            arrival_ms: None,
            event: Event::Clock { by_ms: None },
            secure: false,
            captured: false,
            wake: Some((arm, now_ms)),
            arrival,
            order: PostedOrder::Arrival,
        });
        Verdict::Queued
    }

    pub(super) fn fire_deadline(&mut self, arm: ArmedDeadline, end: f64) -> Verdict {
        if let Err(verdict) = self.check_wake(&arm, end) {
            return verdict;
        }
        let arrival = Arrival::try_from(end).ok();
        let before = self.recorded();
        let (verdict, halted) = self.clock_due_armed(&arm, end, arrival);
        self.clock_arm.retire();
        if !halted && self.recorded() == before {
            let session = self.session.as_mut().expect("open session");
            let remaining = (end - session.now()).max(0.);
            let _ = session.advance(remaining);
            let now_ms = session.now();
            let firing = ClockFiring {
                arm,
                now_ms,
                step: Some(ClockStep {
                    scheduled_ms: None,
                    by_ms: remaining,
                }),
                live: None,
                arrival,
            };
            self.record_with_arrival(
                Cause::ClockFired(Box::new(firing)),
                Verdict::Accepted,
                Vec::new(),
                arrival,
            );
        } else if !halted {
            let session = self.session.as_mut().expect("open session");
            let remaining = (end - session.now()).max(0.);
            if remaining > 0. {
                let _ = session.advance(remaining);
            }
        }
        let _ = self.read_live_floor();
        verdict
    }

    /// Post a new event with the host's reading on the selected session clock.
    pub fn post_at(&mut self, event: Event, at_ms: f64) -> Verdict {
        self.sync_auth_fence();
        if !at_ms.is_finite() || at_ms < 0. || at_ms > MAX_CLOCK {
            return Verdict::AppRefused;
        }
        let floor = self.clock_floor();
        if at_ms < floor {
            return Verdict::AppRefused;
        }
        let Ok(arrival) = Arrival::try_from(at_ms) else {
            return Verdict::AppRefused;
        };
        if let Some(refused) = self.refuse_posted(&event) {
            return refused;
        }
        if self.queue.len() >= QUEUE_BOUND {
            return Verdict::QueueFull;
        }
        self.clock_arm.last_arrival = Some(at_ms);
        self.push_input(event, false, false, Some(arrival), PostedOrder::Arrival)
    }

    pub(super) fn post_worker_input(
        &mut self,
        event: Event,
        stamp: Option<Arrival>,
    ) -> Result<Verdict, Event> {
        self.sync_auth_fence();
        if self.queue.len() >= QUEUE_BOUND {
            return Err(event);
        }
        if let Some(refused) = self.refuse_posted(&event) {
            return Ok(refused);
        }
        let (arrival, order) = if self.clock.is_some() {
            let floor_ms = self.clock_floor();
            let floor = Arrival::try_from(floor_ms).ok();
            match stamp {
                None => (floor, PostedOrder::Untimed),
                Some(s) if s.ms() > MAX_CLOCK => return Ok(Verdict::AppRefused),
                Some(s) if s.ms() < floor_ms => (floor, PostedOrder::Worker(s.ms())),
                Some(s) => {
                    self.clock_arm.last_arrival = Some(s.ms());
                    (Some(s), PostedOrder::Arrival)
                }
            }
        } else {
            match stamp {
                None => (None, PostedOrder::Untimed),
                Some(s) if s.ms() > MAX_CLOCK => return Ok(Verdict::AppRefused),
                Some(s) => (Some(s), PostedOrder::Arrival),
            }
        };
        Ok(self.push_input(event, false, false, arrival, order))
    }

    pub(super) fn push_input(
        &mut self,
        event: Event,
        secure: bool,
        captured: bool,
        arrival: Option<Arrival>,
        order: PostedOrder,
    ) -> Verdict {
        if self.queue.len() == QUEUE_BOUND {
            return Verdict::QueueFull;
        }
        #[cfg(exact_native)]
        let secure = secure || self.secure(&event);
        let arrival_ms = if arrival.is_none()
            && DATA
            && self.links.data.is_some_and(|links| links.has_schedule())
            && !matches!(event, Event::Clock { .. })
        {
            self.clock.as_mut().map(|sample| sample())
        } else {
            None
        };
        self.queue.push_back(QueuedInput {
            arrival_ms,
            event,
            secure,
            captured,
            wake: None,
            arrival,
            order,
        });
        Verdict::Queued
    }

    pub(super) fn refuse_posted(&self, event: &Event) -> Option<Verdict> {
        let is_shown = matches!(event, Event::Shown { .. });
        #[cfg(exact_native)]
        let is_shown = is_shown || matches!(event, Event::Native { .. });
        if self.receiver.captured && is_shown {
            return Some(Verdict::WrongSession);
        }
        #[cfg(exact_native)]
        if self.sites.submit && matches!(event, Event::Submit { .. }) {
            return Some(Verdict::WrongSession);
        }
        if self.refuses_raw_clock(event) {
            return Some(Verdict::AppRefused);
        }
        input::refused_at_posting(event)
    }

    pub(super) fn settle_timed_arrival(
        &mut self,
        arrival: &mut Option<Arrival>,
        order: PostedOrder,
    ) {
        let Some(base) = *arrival else {
            return;
        };
        let Some(live) = self.read_live_floor() else {
            return;
        };
        if let Ok(observed) = base.with_observation(live) {
            *arrival = Some(observed);
        }
        let cutoff = match order {
            PostedOrder::Untimed => return,
            PostedOrder::Arrival => base.ms().min(live),
            PostedOrder::Worker(stamp_ms) => stamp_ms.min(live),
        };
        let Some(first) = self.issued_deadline() else {
            return;
        };
        if first.at_ms > cutoff {
            return;
        }
        let Some(arm) = self.capture_arm() else {
            return;
        };
        self.clock_due_armed(&arm, cutoff, *arrival);
        self.clock_arm.retire();
    }
}
