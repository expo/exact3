//! The Metal frame source as one pure state machine (LLP 1187 D7, LLP 1187.001 B4).
//!
//! Everything the frame executor decides is decided here, by one type that
//! holds no thread, no clock and no object of Metal's. Every event is told on
//! the frame thread, with its instant in nanoseconds on the display's clock,
//! and each answer says what the glue in `frames.rs` does before its call
//! returns. The walk (`machine/tests/walk.rs`) drives every order of these
//! events against a second statement of the contract.
use std::fmt;

/// Names one drawable the glue holds. A token enters at an update and leaves
/// once: released, or taken by the present that shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Token(pub u64);

/// The number the rules turn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Limits {
    /// Updates in a row of another extent than the frame's that are no fault:
    /// a resize the drawable pool catches up with.
    pub stale: u8,
}

/// What of a surface belongs to another path: the calls that pace a layer with
/// no frame executor (`pace_metal_layer`, `acquire_drawable`), or another's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Older {
    /// Its link, running or not yet let go.
    Paced,
    /// A drawable acquired for its next present.
    Holding,
    /// The source of an executor, which may have been dropped since.
    Followed,
}

/// What the machine refuses, by name. Its text carries the fix.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Refusal {
    /// A wait made while a binding is outstanding.
    Bound,
    /// A look of a wait that has not begun, or has answered.
    Unwaited,
    /// The update source's own fault, in the platform's words.
    Source(String),
    /// A bound drawable whose extent could not be read.
    Unread(String),
    /// A bound drawable with no texture.
    Untextured,
    /// One update too many in a row whose drawable is not the frame's extent.
    Unfit { extent: [usize; 2], frame: [u32; 2] },
    /// A call that needs a surface, with none followed.
    Unfollowed,
    /// A surface offered while one is followed: one source at a time.
    Following,
    /// A surface offered while a binding is outstanding.
    Outstanding,
    /// A surface offered that another path has.
    Older(Older),
    /// An older call on the surface the executor follows.
    Followed,
    /// A wake that does not raise the executor's interrupt.
    Unwired,
    /// A recovery in place asked for a generation that is not the next.
    Generation { ended: u32, asked: u32 },
    /// The source before could not be ended, and holds its layer.
    Torn(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const AGAIN: &str = "fix: detach the layer and attach it again";
        match self {
            Self::Bound => f.write_str(
                "the update before is still bound, and one binding is outstanding at a time; fix: drop an update's binding before the next wait",
            ),
            Self::Unwaited => f.write_str(
                "the frame thread looked again in a wait that had answered; fix: begin each wait at its entry",
            ),
            Self::Source(why) | Self::Unread(why) if why.contains("fix: ") => f.write_str(why),
            Self::Source(why) | Self::Unread(why) => write!(f, "{why}; {AGAIN}"),
            Self::Untextured => write!(f, "Metal drawable texture unavailable; {AGAIN}"),
            Self::Unfit {
                extent: [width, height],
                frame,
            } => write!(
                f,
                "the layer's drawables are {width}×{height} and the frame is {}×{}; fix: call HostLayer::set_pixel_size on the main thread with the pixels you send, and turn off a view's automatic drawable resizing",
                frame[0], frame[1]
            ),
            Self::Unfollowed => f.write_str(
                "the frame executor follows no surface; fix: call follow where the layer is attached",
            ),
            Self::Following => f.write_str(
                "the frame executor follows a surface, and it follows one at a time; fix: detach the surface followed, or drop its device, before following another",
            ),
            Self::Outstanding => f.write_str(
                "an update's binding is outstanding, and its source is the one it was handed by; fix: drop the binding before following a surface",
            ),
            Self::Older(Older::Paced) => f.write_str(
                "the surface is paced by pace_metal_layer, and one path paces a surface; fix: detach the layer and attach it again without pacing it, then follow it",
            ),
            Self::Older(Older::Holding) => f.write_str(
                "the surface holds a drawable acquired for its next present, and one path paces a surface; fix: present it or call release_drawable, then follow the surface",
            ),
            Self::Older(Older::Followed) => f.write_str(
                "the surface is followed by another frame executor, and one path paces a surface; fix: detach the layer and attach it again, then follow it",
            ),
            Self::Followed => f.write_str(
                "the surface is followed by the frame executor, whose wait takes its updates and whose bindings present them; fix: wait on the executor, or detach the layer and attach it again to pace it otherwise",
            ),
            Self::Unwired => f.write_str(
                "the wake given to wait does not raise this executor's interrupt, so no signal would end its wait; fix: make the frame thread's wake with the signal of the MetalInterrupt the executor was made with",
            ),
            Self::Generation { ended, asked } => write!(
                f,
                "the Metal device of generation {ended} recovers in place as generation {:?}, and the frame thread asked for generation {asked}; fix: ask for the generation after the device's, or drop the device and recover with none",
                ended.checked_add(1)
            ),
            Self::Torn(why) => write!(
                f,
                "the display link followed before could not be ended and holds its layer ({why}); fix: end the frame thread, and mount again on another with another layer"
            ),
        }
    }
}

/// What the glue asks of the display link, on the frame thread that owns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Link {
    Pause,
    /// Set it running.
    Resume,
    /// Ask it for this many updates a second.
    Rate(u32),
}

/// What the glue does beside the answer, before its call returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Effects {
    /// Drawables to release.
    pub release: [Option<Token>; 2],
    pub link: Option<Link>,
}

/// How a look of a wait ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Step {
    Update {
        token: Token,
        target: u64,
        period: u64,
    },
    Wake,
    Deadline,
    Rest,
    /// Run the frame thread's run loop until the instant, or with none until
    /// something in it ends the run, and look again.
    Run(Option<u64>),
}

/// What a completed command buffer's status read gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Status {
    Completed,
    Failed,
    /// The read itself raised.
    Unread,
}

/// Whether a completed command buffer has a reply for a poll: a readback rode
/// on it, it failed, or its status could not be read, which the poll reads
/// again and reports. One that completed with nothing to reply announces
/// nothing.
pub(crate) fn announces(reads: bool, status: Status) -> bool {
    reads || status != Status::Completed
}

/// What reading a bound drawable's extent gave.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Extent {
    Is([usize; 2]),
    Unread(String),
    Untextured,
}

/// One step of a recovery, for the glue to make on the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Act {
    /// Lose the device: every surface leaves it, and the source followed ends.
    Lose,
    RecoverInPlace,
    /// Detach every surface: one attached with no layer outlives the device's
    /// own recovery, and the device returned has none.
    DetachAll,
    Open,
}

/// The device a recovery is handed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Ended {
    pub generation: u32,
    pub lost: bool,
    /// Whether the surface followed is attached to it.
    pub follows: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Update {
    token: Token,
    target: u64,
    /// When a present of it is too late to be shown then.
    due: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Waiting {
    entered: u64,
    deadline: Option<u64>,
    bound: u64,
}

/// The surface followed and its link.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Source {
    id: u32,
    surface: u32,
    /// Since when the link has run; none while the executor has it paused. A
    /// paused link holds no update and tells no interval.
    running: Option<u64>,
    /// When the display last updated since the link ran, handed or not.
    heard: Option<u64>,
    /// The last update's target since the link ran.
    target: Option<u64>,
    /// The distance from the target before to the last; zero where the last
    /// update is the first since the link ran, or its target did not increase.
    period: u64,
    /// The newest update no frame has taken.
    pending: Option<Update>,
    /// Updates in a row whose drawable was of another extent than one frame's:
    /// that frame, how many, and the last of them.
    unfit: Option<([u32; 2], u8, Token)>,
}

impl Source {
    /// The link pauses: it holds no update, and its next two tell the
    /// display's interval anew.
    fn pause(&mut self) -> Option<Token> {
        (self.running, self.heard, self.target, self.period) = (None, None, None, 0);
        self.pending.take().map(|update| update.token)
    }
}

/// The frame source: what the frame thread asked, the wait it is in, the
/// surface it follows with its link's updates, and the binding outstanding.
/// Each fact is kept once.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Machine {
    limits: Limits,
    /// Whether the frame thread asks for updates. It outlives a source.
    asking: bool,
    /// The generation of the device served: a completion of another is none
    /// of this frame thread's.
    generation: Option<u32>,
    waiting: Option<Waiting>,
    /// What the next wait or `updates` refuses, once.
    refusal: Option<Refusal>,
    source: Option<Source>,
    /// The binding outstanding, whichever source handed it: its update, and
    /// whether its drawable is still here for a present to take.
    bound: Option<(Token, bool)>,
    /// Why the source followed last could not be ended.
    torn: Option<String>,
    sources: u32,
}

impl Machine {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            asking: false,
            generation: None,
            waiting: None,
            refusal: None,
            source: None,
            bound: None,
            torn: None,
            sources: 0,
        }
    }

    /// A wait begins, at `now`. `interrupted` is the wake's own answer, read
    /// on the frame thread at this look. A refusal is read here before any
    /// answer, and a wait made while a binding is outstanding is refused.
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

    /// The frame thread looks again, at `now`: its run loop's run ended, for
    /// a signal, an update, its instant, or nothing at all. The first that
    /// holds answers: a refusal, the wake, the deadline, an update, a rest.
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
                return Ok((Step::Run(wait.deadline), effects));
            }
            // Silence runs from the latest of the wait's entry, the display's
            // last update and where the link was set running: stored instants.
            let mut silent = wait.entered;
            if let Some(source) = &mut self.source {
                // An update past its deadline is no frame's.
                let expired = source.pending.take_if(|update| update.due <= now);
                effects.release[0] = expired.map(|update| update.token);
                if source.period > 0
                    && let Some(update) = source.pending.take()
                {
                    self.bound = Some((update.token, true));
                    break 'answer Step::Update {
                        token: update.token,
                        target: update.target,
                        period: source.period,
                    };
                }
                // A link a fault paused runs again in the wait that finds it so.
                let since = *source.running.get_or_insert_with(|| {
                    effects.link = Some(Link::Resume);
                    now
                });
                silent = silent.max(since).max(source.heard.unwrap_or(0));
            }
            let rest = silent.saturating_add(wait.bound);
            if rest <= now {
                break 'answer Step::Rest;
            }
            let until = wait.deadline.map_or(rest, |at| at.min(rest));
            return Ok((Step::Run(Some(until)), effects));
        };
        self.waiting = None;
        Ok((step, effects))
    }

    /// The display link's update, in its delegate on the frame thread at
    /// `now`: `token` names its drawable and `at` is when the display will
    /// show it and when it must be presented by. An update with no target is
    /// the link's fault. One is handed with the distance from the target
    /// before it, so the first since the link ran, and one whose target does
    /// not increase, are not.
    pub fn update(
        &mut self,
        source: u32,
        now: u64,
        at: Option<(u64, u64)>,
        token: Token,
    ) -> Effects {
        let mut effects = Effects::default();
        let Some(s) = self.source.as_mut().filter(|s| s.id == source) else {
            // A link followed no longer: its update is no frame's.
            effects.release[0] = Some(token);
            return effects;
        };
        let Some((target, due)) = at else {
            effects = self.fault(
                source,
                "the display link's update has no target time".into(),
            );
            effects.release[1] = Some(token);
            return effects;
        };
        if s.running.is_none() {
            // A link the executor paused gives no update: this one is
            // released, and the link is paused again.
            effects.release[0] = Some(token);
            effects.link = Some(Link::Pause);
            return effects;
        }
        s.heard = Some(now);
        s.period = match s.target.replace(target) {
            Some(before) if target > before => target - before,
            _ => 0,
        };
        effects.release[0] = s
            .pending
            .replace(Update { token, target, due })
            .map(|update| update.token);
        effects
    }

    /// Starts or stops the display's updates, once the link has been paused or
    /// set running for it. Stopped, the update no frame took is released. A
    /// refusal is read here, and leaves the state as it was.
    pub fn updates(&mut self, now: u64, on: bool) -> Result<Effects, Refusal> {
        if let Some(refusal) = self.refusal.take() {
            return Err(refusal);
        }
        self.asking = on;
        let mut effects = Effects::default();
        if let Some(source) = &mut self.source {
            if on {
                source.running.get_or_insert(now);
            } else {
                effects.release[0] = source.pause();
            }
        }
        Ok(effects)
    }

    /// The drawable of the binding outstanding, for `fits` to read and a
    /// present to find: none once a present has taken it or its source ended.
    pub fn held(&self) -> Option<Token> {
        let (token, here) = self.bound?;
        here.then_some(token)
    }

    /// A present takes the bound update's drawable, once. The binding stays
    /// outstanding until it is dropped.
    pub fn take(&mut self) -> Option<Token> {
        let held = self.bound.as_mut()?;
        std::mem::take(&mut held.1).then_some(held.0)
    }

    /// A binding was dropped: its drawable is released if no present took it,
    /// and the next wait may hand another.
    pub fn dropped(&mut self, token: Token) -> Effects {
        let mut effects = Effects::default();
        if let Some((_, here)) = self.bound.take_if(|held| held.0 == token) {
            effects.release[0] = here.then_some(token);
        }
        effects
    }

    /// Whether the bound update's drawable has the frame's extent. False with
    /// no drawable held, and for a frame with a zero side, which is no fault.
    /// An extent that cannot be read, a drawable with no texture, and one
    /// update more than `stale` in a row of another extent than one frame's
    /// are refused: the next wait or `updates` reads it. An update asked about
    /// twice counts once.
    pub fn fits(&mut self, extent: Extent, frame: [u32; 2]) -> bool {
        let (Some(token), Some(source)) = (self.held(), self.source.as_mut()) else {
            return false;
        };
        if frame.contains(&0) {
            return false;
        }
        let refusal = match extent {
            Extent::Is(extent) if extent == frame.map(|side| side as usize) => {
                source.unfit = None;
                return true;
            }
            Extent::Is(extent) => {
                let run = match source.unfit {
                    Some((of, run, last)) if of == frame && last == token => run,
                    Some((of, run, _)) if of == frame => run.saturating_add(1),
                    _ => 1,
                };
                source.unfit = Some((frame, run, token));
                if run <= self.limits.stale {
                    return false;
                }
                Refusal::Unfit { extent, frame }
            }
            Extent::Unread(why) => Refusal::Unread(why),
            Extent::Untextured => Refusal::Untextured,
        };
        self.refusal.get_or_insert(refusal);
        false
    }

    /// The surface followed, for a call that reaches it on the device.
    pub fn surface(&self) -> Result<u32, Refusal> {
        self.source
            .as_ref()
            .map(|source| source.surface)
            .ok_or(Refusal::Unfollowed)
    }

    /// The source followed, by its id.
    pub fn followed(&self) -> Option<u32> {
        self.source.as_ref().map(|source| source.id)
    }

    /// A rate is a request passed to the link (LLP 1187.001 B4). The source
    /// withholds no update for it.
    pub fn rate(&self, hz: u32) -> Result<Effects, Refusal> {
        self.surface().map(|_| Effects {
            link: Some(Link::Rate(hz)),
            ..Effects::default()
        })
    }

    /// The device of `generation` is the one the frame thread drives.
    pub fn serve(&mut self, generation: u32) {
        self.generation = Some(generation);
    }

    /// The generation served: a completion of another wakes nothing.
    pub fn serves(&self) -> Option<u32> {
        self.generation
    }

    /// Whether a refusal is owed: a wait that came to owe one in its own look
    /// looks again at once, and reads it.
    pub fn owes(&self) -> bool {
        self.refusal.is_some()
    }

    /// The link faulted. It is paused and holds nothing, and the next wait
    /// or `updates` refuses with the reason.
    pub fn fault(&mut self, source: u32, why: String) -> Effects {
        let mut effects = Effects::default();
        if let Some(s) = self.source.as_mut().filter(|s| s.id == source) {
            effects.release[0] = s.pause();
            effects.link = Some(Link::Pause);
            self.refusal.get_or_insert(Refusal::Source(why));
        }
        effects
    }

    /// The frame thread attached `surface` and follows it: a link is made for
    /// it, running if updates are asked for. Refused, before anything is
    /// touched, while a source is followed, one could not be ended, a binding
    /// is outstanding, or another path has the surface, which `older` says.
    /// Returns the source's id, which its link's events carry.
    pub fn follow(&mut self, now: u64, surface: u32, older: Option<Older>) -> Result<u32, Refusal> {
        if let Some(why) = &self.torn {
            return Err(Refusal::Torn(why.clone()));
        }
        if self.source.is_some() {
            return Err(Refusal::Following);
        }
        if self.bound.is_some() {
            return Err(Refusal::Outstanding);
        }
        if let Some(older) = older {
            return Err(Refusal::Older(older));
        }
        self.sources += 1;
        self.source = Some(Source {
            id: self.sources,
            surface,
            running: self.asking.then_some(now),
            heard: None,
            target: None,
            period: 0,
            pending: None,
            unfit: None,
        });
        Ok(self.sources)
    }

    /// Whether the link of the source just followed starts paused.
    pub fn starts_paused(&self) -> bool {
        !self.asking
    }

    /// An older call (`pace_metal_layer`, `next_display_update`,
    /// `acquire_drawable`, a supplied drawable) on `surface`: refused where
    /// the executor follows it.
    pub fn older(&self, surface: u32) -> Result<(), Refusal> {
        match &self.source {
            Some(source) if source.surface == surface => Err(Refusal::Followed),
            _ => Ok(()),
        }
    }

    /// The followed surface was resized: the update no frame took was of the
    /// extent before, and is released.
    pub fn resized(&mut self, source: u32) -> Effects {
        let mut effects = Effects::default();
        if let Some(s) = self.source.as_mut().filter(|s| s.id == source) {
            effects.release[0] = s.pending.take().map(|update| update.token);
        }
        effects
    }

    /// The source ended: its surface was detached or its device lost, and its
    /// link was invalidated on the frame thread, in this call. Its drawables
    /// are released; a binding stays outstanding until it is dropped. `failed`
    /// is why the link could not be invalidated, where it could not: it holds
    /// its layer.
    pub fn stop(&mut self, source: u32, failed: Option<String>) -> Effects {
        let mut effects = Effects::default();
        if let Some(mut stopped) = self.source.take_if(|s| s.id == source) {
            effects.release[0] = stopped.pending.take().map(|update| update.token);
            if let Some(held) = self.bound.as_mut() {
                effects.release[1] = std::mem::take(&mut held.1).then_some(held.0);
            }
            self.torn = failed;
        }
        effects
    }

    /// Why the source followed last could not be ended, where it could not.
    pub fn torn(&self) -> Option<String> {
        self.torn.clone()
    }

    /// A recovery begins. `old` is the device recovered in place; none opens
    /// another. The generation served ends with a device handed over, whatever
    /// follows; one a refusal leaves the frame thread is served still. Refused
    /// before any step where the source followed last could not be ended,
    /// where the generation asked is not the next, and where a surface is
    /// followed that the device handed over does not hold.
    pub fn recover(&mut self, old: Option<Ended>, asked: u32) -> Result<&'static [Act], Refusal> {
        if self.source.is_some() && !old.is_some_and(|old| old.follows) {
            return Err(Refusal::Following);
        }
        if old.is_some() || self.torn.is_none() {
            self.generation = None;
        }
        if let Some(why) = &self.torn {
            return Err(Refusal::Torn(why.clone()));
        }
        match old {
            Some(Ended { generation, .. }) if generation.checked_add(1) != Some(asked) => {
                Err(Refusal::Generation {
                    ended: generation,
                    asked,
                })
            }
            Some(Ended { lost: true, .. }) => Ok(&[Act::RecoverInPlace, Act::DetachAll]),
            Some(Ended { lost: false, .. }) => {
                Ok(&[Act::Lose, Act::RecoverInPlace, Act::DetachAll])
            }
            None => Ok(&[Act::Open]),
        }
    }

    /// The recovery's steps are made: whether it returns its device. The
    /// source of the generation before ended inside them, on this thread; one
    /// that could not be ended refuses.
    pub fn recovered(&self) -> Result<(), Refusal> {
        match (&self.torn, &self.source) {
            (Some(why), _) => Err(Refusal::Torn(why.clone())),
            (None, Some(_)) => Err(Refusal::Following),
            (None, None) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
