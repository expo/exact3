//! The faults the walk must refuse, each put into the machine from outside. A
//! seed changes what the machine is given, what it kept or what it answered
//! around one of its events, or what the world does with a signal; the
//! machine's own text holds no seeded branch. The walk refuses every one, with
//! the shortest sequence that shows it.
use super::super::*;
use super::walk::{Due, Event, LIMITS, Read, SPREAD, Target};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum Seed {
    UnreadStatusSilent,
    FailedCompletionSilent,
    ReplyNotTold,
    AnyGenerationReplies,
    ReplyToldInWaitAlone,
    RefusedRecoveryEnds,
    PausedLinkLeftInWait,
    RecoveryIgnoresTorn,
    BadTeardownEnds,
    FollowForgetsTorn,
    HandsWhileBound,
    RateAsksNothing,
    IntervalKeptThroughPause,
    FitsRefusesNothing,
    RecoveryKeepsSurfaces,
    RestOnlyAfterAnUpdate,
    SpuriousPassWakes,
    AnyGenerationRecovers,
    SilenceFromEntryAlone,
    CapWithholds,
    PresentEndsBinding,
    UntexturedIsNoUpdate,
    MisfitCountsAsks,
    MisfitRunOutlivesSource,
    RefusalReadByWaitAlone,
    NominalInterval,
    AbsentSourceIsNoRefusal,
    FaultLeavesRunning,
    FollowsTwo,
    FollowsBound,
    FollowsPaced,
    FollowsAnothers,
    OlderCallAllowed,
    BindingForgottenAtStop,
    PeriodKeptAtSameTarget,
    RunsPastDeadline,
    ResizeKeepsPending,
    SignalBeforeRunLost,
    LateUpdateKept,
    RecoversWhileFollowing,
    ExpiredUpdateHanded,
    RefusedUpdatesKept,
}

/// Every seed with its fault in words. Each is a fault of a kind that reading
/// the code can miss: an order of events nobody tried, a count of the wrong
/// thing, one fact kept twice, an end reported before it came.
pub(in super::super) const SEEDS: &[(Seed, &str)] = &[
    (
        Seed::UnreadStatusSilent,
        "a completion whose status cannot be read announces nothing",
    ),
    (
        Seed::FailedCompletionSilent,
        "a reply form read by default as none: a failed completion announces nothing",
    ),
    (
        Seed::ReplyNotTold,
        "a reply of the generation served is not told to the wake",
    ),
    (
        Seed::AnyGenerationReplies,
        "a completion of a lost generation wakes the frame thread",
    ),
    (
        Seed::ReplyToldInWaitAlone,
        "a reply of the generation served is told to the wake in a wait alone",
    ),
    (
        Seed::RefusedRecoveryEnds,
        "a recovery refused ends the generation of the device that stays the frame thread's",
    ),
    (
        Seed::PausedLinkLeftInWait,
        "a link found paused inside a wait is not set running in it",
    ),
    (
        Seed::RecoveryIgnoresTorn,
        "a recovery returns while the link before it holds its layer",
    ),
    (
        Seed::BadTeardownEnds,
        "a link that could not be ended counts as ended",
    ),
    (
        Seed::FollowForgetsTorn,
        "a surface is followed while the source before it could not be ended, and its claim is forgotten",
    ),
    (
        Seed::HandsWhileBound,
        "a wait made while a binding is out is not refused",
    ),
    (Seed::RateAsksNothing, "a rate never reaches the link"),
    (
        Seed::IntervalKeptThroughPause,
        "a paused link keeps the interval told before its pause",
    ),
    (
        Seed::FitsRefusesNothing,
        "an extent unread or never fitting is false for ever, with no refusal",
    ),
    (
        Seed::RecoveryKeepsSurfaces,
        "a recovery in place detaches no surface",
    ),
    (
        Seed::RestOnlyAfterAnUpdate,
        "a wait on a link that gives no first update never ends",
    ),
    (
        Seed::SpuriousPassWakes,
        "a run that ends for nothing is answered as a wake",
    ),
    (
        Seed::AnyGenerationRecovers,
        "a recovery in place for a generation that is not the next is not refused",
    ),
    (
        Seed::SilenceFromEntryAlone,
        "silence is counted from the wait's entry, whatever the display gave since",
    ),
    (
        Seed::CapWithholds,
        "the source withholds updates by a cap of its own",
    ),
    (
        Seed::PresentEndsBinding,
        "a present that takes the drawable ends the binding",
    ),
    (
        Seed::UntexturedIsNoUpdate,
        "a drawable with no texture reads as no update held",
    ),
    (
        Seed::MisfitCountsAsks,
        "the run of misfits counts asks, not updates",
    ),
    (
        Seed::MisfitRunOutlivesSource,
        "the run of misfits outlives its source",
    ),
    (
        Seed::RefusalReadByWaitAlone,
        "a refusal is read by a wait alone, so a thread that stops asking never reads it",
    ),
    (
        Seed::NominalInterval,
        "an update's period is a nominal interval, not the distance between its link's two targets",
    ),
    (
        Seed::AbsentSourceIsNoRefusal,
        "what is absent passes: a rate with no surface followed is no refusal",
    ),
    (
        Seed::FaultLeavesRunning,
        "a link that refused its call is taken to have made it",
    ),
    (
        Seed::FollowsTwo,
        "a source is followed while one is, and the one before is forgotten",
    ),
    (
        Seed::FollowsBound,
        "a surface is followed while a binding is outstanding",
    ),
    (
        Seed::FollowsPaced,
        "a surface the older calls pace, or hold a drawable of, is followed",
    ),
    (
        Seed::FollowsAnothers,
        "a surface another executor follows is followed",
    ),
    (
        Seed::OlderCallAllowed,
        "an older call on the surface followed is not refused",
    ),
    (
        Seed::BindingForgottenAtStop,
        "a source's end forgets the binding outstanding, and the next wait hands another",
    ),
    (
        Seed::PeriodKeptAtSameTarget,
        "an update whose target does not increase is handed with the interval before",
    ),
    (
        Seed::RunsPastDeadline,
        "a wait with a deadline runs one instant past it",
    ),
    (
        Seed::ResizeKeepsPending,
        "a resize keeps the update no frame took, of the extent before",
    ),
    (
        Seed::SignalBeforeRunLost,
        "a wake signalled between a wait's look and its run ends nothing",
    ),
    (
        Seed::LateUpdateKept,
        "an update of a link that could not be ended is kept",
    ),
    (
        Seed::RecoversWhileFollowing,
        "a recovery with no device is made while a surface is followed",
    ),
    (
        Seed::ExpiredUpdateHanded,
        "an update is handed past its deadline",
    ),
    (
        Seed::RefusedUpdatesKept,
        "a pause or a start the link refused is kept as made",
    ),
];

/// A source followed and asked for updates, in a wait whose run has two
/// updates of its link: the look after it hands the second.
const HANDED: &[Event] = &[
    Event::Follow(None),
    Event::Updates(true),
    Event::Enter(Due::Never),
    Event::Run,
    Event::Display(Target::Later),
    Event::Display(Target::Later),
    Event::Pass,
];

/// As [`HANDED`], then the update found of another extent, its binding dropped
/// and its surface detached.
const MISFIT_THEN_DETACHED: &[Event] = &[
    Event::Follow(None),
    Event::Updates(true),
    Event::Enter(Due::Never),
    Event::Run,
    Event::Display(Target::Later),
    Event::Display(Target::Later),
    Event::Pass,
    Event::Fits(Read::Unfit),
    Event::Drop(0),
    Event::Detach,
];

/// As [`HANDED`], then a rate asked, and one more update handed and dropped.
const RATED: &[Event] = &[
    Event::Follow(None),
    Event::Updates(true),
    Event::Enter(Due::Never),
    Event::Run,
    Event::Display(Target::Later),
    Event::Display(Target::Later),
    Event::Pass,
    Event::Drop(0),
    Event::Rate,
    Event::Enter(Due::Never),
    Event::Run,
    Event::Display(Target::Later),
    Event::Pass,
    Event::Drop(0),
];

/// The sequence a seed's walk starts after: one the unseeded machine holds
/// the contract through, which brings the walk near the fault.
pub(super) fn prefix(seed: Seed) -> &'static [Event] {
    match seed {
        Seed::MisfitCountsAsks
        | Seed::PresentEndsBinding
        | Seed::IntervalKeptThroughPause
        | Seed::FitsRefusesNothing
        | Seed::UntexturedIsNoUpdate
        | Seed::HandsWhileBound
        | Seed::FollowsBound
        | Seed::BindingForgottenAtStop => HANDED,
        Seed::CapWithholds => RATED,
        Seed::MisfitRunOutlivesSource => MISFIT_THEN_DETACHED,
        _ => &[],
    }
}

/// The machine, with one seed's fault around it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Subject {
    pub machine: Machine,
    seed: Option<Seed>,
    /// What a seed keeps between events: a cap's last handed target.
    kept: Option<u64>,
    capped: bool,
    /// The run of misfits of a source that ended.
    run: Option<([u32; 2], u8, Token)>,
}

type Looked = Result<(Step, Effects), Refusal>;

impl Subject {
    pub fn new(seed: Option<Seed>) -> Self {
        Self {
            machine: Machine::new(LIMITS),
            seed,
            kept: None,
            capped: false,
            run: None,
        }
    }
    fn is(&self, seed: Seed) -> bool {
        self.seed == Some(seed)
    }

    pub fn enter(
        &mut self,
        now: u64,
        interrupted: bool,
        deadline: Option<u64>,
        bound: u64,
    ) -> Looked {
        let out = self
            .machine
            .bound
            .take_if(|_| self.seed == Some(Seed::HandsWhileBound));
        let answer = self.looked(|machine| machine.enter(now, interrupted, deadline, bound));
        if let Some(out) = out {
            self.machine.bound.get_or_insert(out);
        }
        answer
    }

    pub fn pass(&mut self, now: u64, interrupted: bool) -> Looked {
        let mut answer = self.looked(|machine| machine.pass(now, interrupted));
        if self.is(Seed::SpuriousPassWakes)
            && let Ok((step @ Step::Run(_), _)) = &mut answer
        {
            *step = Step::Wake;
            self.machine.waiting = None;
        }
        answer
    }

    /// One look of a wait, with the faults that both its entry and a pass share.
    fn looked(&mut self, look: impl FnOnce(&mut Machine) -> Looked) -> Looked {
        // The cap a rate once set: an update whose target is within its
        // distance of the one handed before is withheld.
        let withheld = self.machine.source.as_mut().and_then(|source| {
            let near = |update: &Update| self.kept.is_some_and(|at| update.target - at < SPREAD);
            source.pending.take_if(|update| self.capped && near(update))
        });
        let source = self.machine.source.as_mut();
        let heard = source
            .as_ref()
            .filter(|_| self.seed == Some(Seed::SilenceFromEntryAlone))
            .and_then(|s| s.heard);
        let paused = self.seed == Some(Seed::PausedLinkLeftInWait)
            && source.as_ref().is_some_and(|s| s.running.is_none());
        if let Some(source) = source {
            if heard.is_some() {
                source.heard = None;
            }
            if paused {
                source.running = Some(0);
            }
        }
        let waiting = self.machine.waiting;
        let unheard = self.seed == Some(Seed::RestOnlyAfterAnUpdate)
            && self
                .machine
                .source
                .as_ref()
                .is_some_and(|s| s.heard.is_none());
        let mut answer = look(&mut self.machine);
        if let Some(source) = self.machine.source.as_mut() {
            if heard.is_some() {
                source.heard = heard;
            }
            if paused {
                source.running = None;
            }
            if let Some(update) = withheld {
                source.pending = Some(update);
            }
        }
        // A link that has given no update yet never rests: its wait runs to
        // its deadline, whatever its bound.
        if unheard && let Ok((step @ (Step::Rest | Step::Run(_)), _)) = &mut answer {
            self.machine.waiting = self.machine.waiting.or(waiting);
            *step = Step::Run(self.machine.waiting.and_then(|wait| wait.deadline));
        }
        let due = self.machine.waiting.and_then(|wait| wait.deadline);
        match &mut answer {
            Ok((Step::Update { target, period, .. }, _)) => {
                if self.capped {
                    self.kept = Some(*target);
                }
                if self.seed == Some(Seed::NominalInterval) {
                    *period = SPREAD;
                }
            }
            Ok((Step::Run(Some(until)), _))
                if self.seed == Some(Seed::RunsPastDeadline) && due.is_some() =>
            {
                *until += 1;
            }
            _ => {}
        }
        answer
    }

    pub fn update(
        &mut self,
        source: u32,
        now: u64,
        at: Option<(u64, u64)>,
        token: Token,
    ) -> Effects {
        let told = self.machine.source.as_ref().map(|s| s.period);
        let followed = self.machine.followed();
        let at = match self.is(Seed::ExpiredUpdateHanded) {
            true => at.map(|(target, _)| (target, u64::MAX)),
            false => at,
        };
        let mut effects = self.machine.update(source, now, at, token);
        if self.is(Seed::PeriodKeptAtSameTarget)
            && let (Some(s), Some(told)) = (self.machine.source.as_mut(), told)
            && s.period == 0
        {
            s.period = told;
        }
        if self.is(Seed::LateUpdateKept) && followed != Some(source) {
            effects.release = [None; 2];
        }
        effects
    }

    pub fn updates(&mut self, now: u64, on: bool) -> Result<Effects, Refusal> {
        let unread = self
            .machine
            .refusal
            .take_if(|_| self.seed == Some(Seed::RefusalReadByWaitAlone));
        let told = self.machine.source.as_ref().map(|s| (s.target, s.period));
        let answer = self.machine.updates(now, on);
        if unread.is_some() {
            self.machine.refusal = unread;
        }
        if self.is(Seed::IntervalKeptThroughPause)
            && let (Some(s), Some((target, period))) = (self.machine.source.as_mut(), told)
        {
            // What the link told before its pause is told still.
            (s.target, s.period) = (target, period);
        }
        answer
    }

    /// The link refused what `updates` asked of it first.
    pub fn refused(&mut self, now: u64, on: bool) {
        if self.is(Seed::RefusedUpdatesKept) {
            let _ = self.machine.updates(now, on);
        }
    }

    pub fn held(&self) -> Option<Token> {
        self.machine.held()
    }

    pub fn take(&mut self) -> Option<Token> {
        let taken = self.machine.take();
        if self.is(Seed::PresentEndsBinding) && taken.is_some() {
            self.machine.bound = None;
        }
        taken
    }

    pub fn dropped(&mut self, token: Token) -> Effects {
        self.machine.dropped(token)
    }

    pub fn fits(&mut self, extent: Extent, frame: [u32; 2]) -> bool {
        if self.is(Seed::UntexturedIsNoUpdate) && extent == Extent::Untextured {
            return false;
        }
        if self.is(Seed::MisfitCountsAsks)
            && let Some(source) = self.machine.source.as_mut()
            && let Some(run) = source.unfit.as_mut()
        {
            run.2 = Token(u64::MAX);
        }
        let owed = self.machine.refusal.clone();
        let fits = self.machine.fits(extent, frame);
        if self.is(Seed::FitsRefusesNothing) {
            self.machine.refusal = owed;
        }
        fits
    }

    pub fn rate(&mut self, hz: u32) -> Result<Effects, Refusal> {
        self.capped = self.is(Seed::CapWithholds);
        match self.machine.rate(hz) {
            Ok(_) if self.is(Seed::RateAsksNothing) => Ok(Effects::default()),
            Err(_) if self.is(Seed::AbsentSourceIsNoRefusal) => Ok(Effects::default()),
            answer => answer,
        }
    }

    pub fn serve(&mut self, generation: u32) {
        self.machine.serve(generation);
    }

    pub fn replied(&self, generation: u32) -> bool {
        let serves = self.machine.serves() == Some(generation);
        match self.seed {
            Some(Seed::ReplyNotTold) => false,
            Some(Seed::AnyGenerationReplies) => true,
            Some(Seed::ReplyToldInWaitAlone) => serves && self.machine.waiting.is_some(),
            _ => serves,
        }
    }

    pub fn announces(&self, reads: bool, status: Status) -> bool {
        let silent = match status {
            Status::Unread => self.is(Seed::UnreadStatusSilent),
            Status::Failed => self.is(Seed::FailedCompletionSilent),
            Status::Completed => false,
        };
        !(silent && !reads) && announces(reads, status)
    }

    /// Whether a signal of the wake ends the run: the run loop's source stays
    /// signalled until a run handles it. `looked` says the wait has looked and
    /// its run has not begun.
    pub fn signal_reaches(&self, looked: bool) -> bool {
        !(looked && self.is(Seed::SignalBeforeRunLost))
    }

    pub fn fault(&mut self, source: u32, why: String) -> Effects {
        match self.is(Seed::FaultLeavesRunning) {
            true => Effects::default(),
            false => self.machine.fault(source, why),
        }
    }

    pub fn follow(&mut self, now: u64, surface: u32, older: Option<Older>) -> Result<u32, Refusal> {
        if self.is(Seed::FollowForgetsTorn) {
            self.machine.torn = None;
        }
        if self.is(Seed::FollowsTwo) {
            self.machine.source = None;
        }
        let out = self
            .machine
            .bound
            .take_if(|_| self.seed == Some(Seed::FollowsBound));
        let older = older.filter(|has| match has {
            Older::Followed => !self.is(Seed::FollowsAnothers),
            _ => !self.is(Seed::FollowsPaced),
        });
        let followed = self.machine.follow(now, surface, older);
        if let Some(out) = out {
            self.machine.bound = Some(out);
        }
        if followed.is_ok()
            && self.is(Seed::MisfitRunOutlivesSource)
            && let Some(source) = self.machine.source.as_mut()
        {
            source.unfit = self.run;
        }
        followed
    }

    pub fn starts_paused(&self) -> bool {
        self.machine.starts_paused()
    }

    pub fn older(&self, surface: u32) -> Result<(), Refusal> {
        match self.is(Seed::OlderCallAllowed) {
            true => Ok(()),
            false => self.machine.older(surface),
        }
    }

    pub fn resized(&mut self, source: u32) -> Effects {
        match self.is(Seed::ResizeKeepsPending) {
            true => Effects::default(),
            false => self.machine.resized(source),
        }
    }

    pub fn stop(&mut self, source: u32, failed: Option<String>) -> Effects {
        self.run = self.machine.source.as_ref().and_then(|s| s.unfit);
        let failed = failed.filter(|_| !self.is(Seed::BadTeardownEnds));
        let effects = self.machine.stop(source, failed);
        if self.is(Seed::BindingForgottenAtStop) {
            self.machine.bound = None;
        }
        effects
    }

    pub fn recover(&mut self, old: Option<Ended>, asked: u32) -> Result<&'static [Act], Refusal> {
        self.kept = None;
        let old = match self.is(Seed::AnyGenerationRecovers) {
            true => old.map(|old| Ended {
                generation: asked - 1,
                ..old
            }),
            false => old,
        };
        let followed = self
            .machine
            .source
            .take_if(|_| self.seed == Some(Seed::RecoversWhileFollowing));
        let acts = self.machine.recover(old, asked);
        self.machine.source = self.machine.source.take().or(followed);
        if acts.is_err() && self.is(Seed::RefusedRecoveryEnds) {
            self.machine.generation = None;
        }
        let acts = acts?;
        if self.is(Seed::RecoveryKeepsSurfaces) && acts.contains(&Act::DetachAll) {
            return Ok(match acts.contains(&Act::Lose) {
                true => &[Act::Lose, Act::RecoverInPlace],
                false => &[Act::RecoverInPlace],
            });
        }
        Ok(acts)
    }

    pub fn recovered(&self) -> Result<(), Refusal> {
        match self.is(Seed::RecoveryIgnoresTorn) {
            true => Ok(()),
            false => self.machine.recovered(),
        }
    }
}
