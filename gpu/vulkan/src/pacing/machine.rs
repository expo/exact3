//! Pure pacing state machine for Vulkan frame execution (LLP 1187.001 B4).
//!
//! Holds no OS primitives, Vulkan objects, threads, or clocks. All inputs are fed on the
//! frame thread in monotonic nanoseconds, and outputs describe the next wait/callback action.
use exact_gpu_device::TargetKind;
use std::fmt;

/// Consecutive eligible display updates discarded unconsumed before entering rest.
pub(crate) const IDLE_UPDATES: u32 = 4;

/// Polling cadence when GPU completions or display timings await polling (4 ms).
pub(crate) const UNANNOUNCED_POLL_NS: u64 = 4_000_000;

/// Token identifying one delivered display update held by a `Binding`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Token(pub u64);

/// Selects the preferred timeline if its deadline has not passed, else the first non-past
/// timeline, returning `(expected_ns, deadline_ns, optional_adjacent_period_ns)`.
pub(crate) fn select_timeline(
    now_ns: u64,
    timelines: &[(u64, u64)],
    preferred: usize,
) -> Option<(u64, u64, Option<u64>)> {
    if timelines.is_empty() {
        return None;
    }
    let idx = if preferred < timelines.len()
        && timelines[preferred].1 > now_ns
        && timelines[preferred].0 > 0
    {
        preferred
    } else if let Some(first) = timelines
        .iter()
        .position(|&(expected, deadline)| deadline > now_ns && expected > 0)
    {
        first
    } else if preferred < timelines.len() && timelines[preferred].0 > 0 {
        preferred
    } else {
        timelines.iter().position(|&(expected, _)| expected > 0)?
    };
    let (expected, deadline) = timelines[idx];
    let period_hint = timelines
        .get(idx + 1)
        .and_then(|&(next, _)| (next > expected).then_some(next - expected))
        .or_else(|| {
            idx.checked_sub(1)
                .and_then(|prev| timelines.get(prev))
                .and_then(|&(before, _)| (expected > before).then_some(expected - before))
        });
    Some((expected, deadline, period_hint))
}

/// Builds a strictly future forecast timeline for API 29-32 `frameCallback64` samples.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn frame64_timelines(
    now_ns: u64,
    prev_frame_ns: Option<u64>,
    frame_ns: u64,
) -> ([(u64, u64); 16], usize) {
    let mut out = [(0u64, 0u64); 16];
    let diff = prev_frame_ns
        .and_then(|p| frame_ns.checked_sub(p))
        .filter(|&d| d > 0 && d < 250_000_000);
    let base = frame_ns.max(now_ns);
    match diff {
        Some(period) => {
            let first = base.saturating_add(period);
            let second = first.saturating_add(period);
            out[0] = (first, first);
            out[1] = (second, second);
            (out, 2)
        }
        None => {
            let warm = base.saturating_add(16_666_667);
            out[0] = (warm, warm);
            (out, 1)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Bound,
    Unwaited,
    Unfollowed,
    Following,
    Outstanding,
    Unwired,
    Generation { ended: u32, asked: u32 },
    Source(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bound => f.write_str(
                "the update before is still bound, and one binding is outstanding at a time; fix: drop an update's binding before the next wait",
            ),
            Self::Unwaited => f.write_str(
                "the frame thread stepped a wait that had not begun; fix: enter wait from its start",
            ),
            Self::Unfollowed => f.write_str(
                "the frame executor follows no surface; fix: call follow where the surface is attached",
            ),
            Self::Following => f.write_str(
                "the frame executor follows a surface, and it follows one at a time; fix: detach or recover the surface followed before following another",
            ),
            Self::Outstanding => f.write_str(
                "an update's binding is outstanding; fix: drop the binding before following a surface",
            ),
            Self::Unwired => f.write_str(
                "the wake given to wait does not raise this executor's interrupt, so no signal would end its wait; fix: make NoticeWake with VulkanInterrupt::signal",
            ),
            Self::Generation { ended, asked } => write!(
                f,
                "the Vulkan device of generation {ended} recovers as generation {:?}, and generation {asked} was asked; fix: request the generation after the ended device, or recover with none",
                ended.checked_add(1)
            ),
            Self::Source(why) if why.contains("fix: ") => f.write_str(why),
            Self::Source(why) => {
                write!(f, "{why}; fix: detach the surface and attach it again")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Update {
        token: Token,
        target: u64,
        period: u64,
        kind: TargetKind,
    },
    Wake,
    Deadline,
    Rest,
    Park(Option<u64>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Effects {
    pub release: [Option<Token>; 2],
    pub request_callback: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Waiting {
    entered: u64,
    deadline: Option<u64>,
    bound: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UpdateInput {
    pub target: u64,
    pub due: u64,
    pub period_hint: Option<u64>,
    pub kind: TargetKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingUpdate {
    token: Token,
    target: u64,
    due: u64,
    period: u64,
    kind: TargetKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Source {
    id: u32,
    surface: u32,
    running: Option<u64>,
    heard: Option<u64>,
    raw_target: Option<u64>,
    period: u64,
    last_handed: Option<u64>,
    max_interval: Option<u64>,
    unused: u32,
    resting: bool,
    pending: Option<PendingUpdate>,
    callback_pending: bool,
}

impl Source {
    fn pause(&mut self) -> Option<Token> {
        self.running = None;
        self.heard = None;
        self.raw_target = None;
        self.period = 0;
        self.unused = 0;
        self.pending.take().map(|u| u.token)
    }

    fn can_hand(&self, target: u64) -> bool {
        match (self.last_handed, self.max_interval) {
            (Some(prev), Some(min_iv)) => target >= prev.saturating_add(min_iv),
            _ => true,
        }
    }
}

/// Pure pacing state shared across Android `ALooper`/`AChoreographer` and scripted test clocks.
#[derive(Clone, Debug)]
pub(crate) struct Machine {
    asking: bool,
    visible: bool,
    generation: Option<u32>,
    waiting: Option<Waiting>,
    refusal: Option<Refusal>,
    source: Option<Source>,
    bound: Option<Token>,
    sources: u32,
    rate_hz: Option<u32>,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self {
            asking: false,
            visible: true,
            generation: None,
            waiting: None,
            refusal: None,
            source: None,
            bound: None,
            sources: 0,
            rate_hz: None,
        }
    }

    pub fn followed(&self) -> Option<u32> {
        self.source.as_ref().map(|s| s.id)
    }

    pub fn followed_surface(&self) -> Result<(u32, u32), Refusal> {
        self.source
            .as_ref()
            .map(|s| (s.id, s.surface))
            .ok_or(Refusal::Unfollowed)
    }

    pub fn serve(&mut self, generation: u32) {
        self.generation = Some(generation);
    }

    pub fn set_callback_pending(&mut self, pending: bool) {
        if let Some(s) = &mut self.source {
            s.callback_pending = pending;
        }
    }

    pub fn cancel_wait(&mut self) {
        self.waiting = None;
    }

    pub fn follow(&mut self, now: u64, surface: u32) -> Result<u32, Refusal> {
        if self.source.is_some() {
            return Err(Refusal::Following);
        }
        if self.bound.is_some() {
            return Err(Refusal::Outstanding);
        }
        self.sources = self.sources.wrapping_add(1).max(1);
        self.rate_hz = None;
        self.source = Some(Source {
            id: self.sources,
            surface,
            running: (self.asking && self.visible).then_some(now),
            heard: None,
            raw_target: None,
            period: 0,
            last_handed: None,
            max_interval: None,
            unused: 0,
            resting: false,
            pending: None,
            callback_pending: false,
        });
        Ok(self.sources)
    }

    pub fn stop(&mut self, source: u32) -> Option<Token> {
        if let Some(mut stopped) = self.source.take_if(|s| s.id == source) {
            self.rate_hz = None;
            return stopped.pending.take().map(|u| u.token);
        }
        None
    }

    pub fn enter(
        &mut self,
        now: u64,
        interrupted: bool,
        deadline: Option<u64>,
        bound: u64,
    ) -> Result<(Step, Effects), Refusal> {
        if let Some(refusal) = self.refusal.take() {
            return Err(refusal);
        }
        if self.bound.is_some() {
            return Err(Refusal::Bound);
        }
        self.waiting = Some(Waiting {
            entered: now,
            deadline,
            bound,
        });
        self.pass(now, interrupted)
    }

    pub fn pass(&mut self, now: u64, interrupted: bool) -> Result<(Step, Effects), Refusal> {
        let mut effects = Effects::default();
        let Some(wait) = self.waiting else {
            return Err(Refusal::Unwaited);
        };
        if let Some(refusal) = self.refusal.take() {
            self.waiting = None;
            return Err(refusal);
        }
        let step = 'answer: {
            if interrupted {
                break 'answer Step::Wake;
            }
            if wait.deadline.is_some_and(|at| at <= now) {
                break 'answer Step::Deadline;
            }
            if !self.asking {
                return Ok((Step::Park(wait.deadline), effects));
            }
            let mut silent = wait.entered;
            if self.visible
                && let Some(source) = &mut self.source
            {
                if source.resting {
                    break 'answer Step::Rest;
                }
                if let Some(expired) = source.pending.take_if(|u| u.due <= now) {
                    effects.release[0] = Some(expired.token);
                    source.unused += 1;
                    if source.unused >= IDLE_UPDATES {
                        source.resting = true;
                        source.running = None;
                        break 'answer Step::Rest;
                    }
                }
                if let Some(pending) = source.pending.take() {
                    if source.can_hand(pending.target) && pending.period > 0 {
                        source.unused = 0;
                        source.last_handed = Some(pending.target);
                        self.bound = Some(pending.token);
                        break 'answer Step::Update {
                            token: pending.token,
                            target: pending.target,
                            period: pending.period,
                            kind: pending.kind,
                        };
                    }
                    effects.release[1] = Some(pending.token);
                }
                let since = *source.running.get_or_insert(now);
                silent = silent.max(since).max(source.heard.unwrap_or(0));
                effects.request_callback = !source.callback_pending;
            }
            let rest = silent.saturating_add(wait.bound);
            if rest <= now {
                if let Some(source) = &mut self.source {
                    source.resting = true;
                    source.running = None;
                }
                effects.request_callback = false;
                break 'answer Step::Rest;
            }
            let until = wait.deadline.map_or(rest, |d| d.min(rest));
            return Ok((Step::Park(Some(until)), effects));
        };
        self.waiting = None;
        Ok((step, effects))
    }

    /// Feeds one display update into the state machine.
    pub fn update(&mut self, source: u32, now: u64, input: UpdateInput, token: Token) -> Effects {
        let mut effects = Effects::default();
        let Some(s) = self.source.as_mut().filter(|s| s.id == source) else {
            effects.release[0] = Some(token);
            return effects;
        };
        s.callback_pending = false;
        if !self.asking || !self.visible || s.resting {
            effects.release[0] = Some(token);
            return effects;
        }
        s.heard = Some(now);
        let diff = match s.raw_target.replace(input.target) {
            Some(before) if input.target > before => input.target - before,
            _ => 0,
        };
        let period = if diff > 0 {
            diff
        } else {
            input.period_hint.unwrap_or(0)
        };
        if period == 0 {
            effects.release[0] = Some(token);
            effects.request_callback = true;
            return effects;
        }
        s.period = period;
        if !s.can_hand(input.target) {
            effects.release[0] = Some(token);
            effects.request_callback = true;
            return effects;
        }
        let candidate = PendingUpdate {
            token,
            target: input.target,
            due: input.due,
            period,
            kind: input.kind,
        };
        if let Some(prior) = s.pending.replace(candidate) {
            effects.release[0] = Some(prior.token);
            s.unused += 1;
            if s.unused >= IDLE_UPDATES {
                s.resting = true;
                s.running = None;
                // Drop the newest candidate as well once the fourth unconsumed update tripped rest.
                s.pending = None;
                effects.release[1] = Some(candidate.token);
                return effects;
            }
        }
        effects
    }

    pub fn updates(&mut self, now: u64, enabled: bool) -> Result<Effects, Refusal> {
        if let Some(refusal) = self.refusal.take() {
            return Err(refusal);
        }
        self.asking = enabled;
        let mut effects = Effects::default();
        if let Some(source) = &mut self.source {
            source.resting = false;
            source.unused = 0;
            if enabled && self.visible {
                source.running.get_or_insert(now);
                effects.request_callback = !source.callback_pending;
            } else {
                effects.release[0] = source.pause();
            }
        }
        Ok(effects)
    }

    pub fn visible(&mut self, now: u64, shown: bool) -> Result<Effects, Refusal> {
        if self.source.is_none() {
            return Err(Refusal::Unfollowed);
        }
        self.visible = shown;
        let mut effects = Effects::default();
        if let Some(source) = &mut self.source {
            source.resting = false;
            source.unused = 0;
            if shown && self.asking {
                source.running.get_or_insert(now);
                effects.request_callback = !source.callback_pending;
            } else {
                effects.release[0] = source.pause();
            }
        }
        Ok(effects)
    }

    pub fn rate(&mut self, hz: u32) -> Result<u64, Refusal> {
        if self.source.is_none() {
            return Err(Refusal::Unfollowed);
        }
        self.rate_hz = Some(hz);
        let interval = 1_000_000_000u64.div_ceil(u64::from(hz));
        if let Some(source) = &mut self.source {
            source.max_interval = Some(interval);
        }
        Ok(interval)
    }

    pub fn dropped(&mut self, token: Token) {
        if self.bound == Some(token) {
            self.bound = None;
        }
    }

    pub fn check_recovery(
        &mut self,
        old_generation: Option<u32>,
        asked: u32,
    ) -> Result<(), Refusal> {
        if let Some(ended) = old_generation
            && ended.checked_add(1) != Some(asked)
        {
            return Err(Refusal::Generation { ended, asked });
        }
        self.generation = None;
        Ok(())
    }
}
