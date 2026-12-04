//! The contract of `gpu/device/src/pacing.rs`, said a second time: what an
//! observer of the interface saw happen, and what it is then promised. Each
//! function states one sentence of the contract, which its comment quotes; the
//! walk holds the machine to every one. The notebook keeps what was seen, not
//! what the machine keeps: the display's last two updates where the machine
//! keeps a period, and three instants where it keeps a sum.
use super::super::{Ended, Extent, Limits, Link, Older, Refusal, Token};

/// A promise of one look of a wait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Promise {
    Refuse(Refusal),
    Wake,
    Deadline,
    Update {
        token: Token,
        target: u64,
        period: u64,
    },
    Rest,
    /// Nothing holds yet: the wait runs until the instant, or with none until
    /// something ends its run.
    Run(Option<u64>),
}

/// What the glue is promised to be told to do, beside an answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Told {
    pub release: Vec<Token>,
    pub link: Option<Link>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Seen {
    pub limits: Limits,
    /// What `updates` was last told.
    pub asking: bool,
    /// The generation of the device the frame thread drives.
    pub serving: Option<u32>,
    /// An error the next `wait` or `updates` is owed.
    pub owed: Option<Refusal>,
    /// The wait in progress: when it was called, its deadline, its bound.
    pub wait: Option<(u64, Option<u64>, u64)>,
    /// Whether a surface is followed.
    pub following: bool,
    /// Where the executor last set its source running; none while it has the
    /// source paused.
    pub ran: Option<u64>,
    /// The display's last two updates since its source last ran, older first:
    /// when each came, its target, its deadline and its drawable.
    pub shown: Vec<(u64, u64, u64, Token)>,
    /// Whether the newest of them is still the source's to hand.
    pub fresh: bool,
    /// The binding outstanding, and whether its image is still to present.
    pub out: Option<(Token, bool)>,
    /// The frame the last updates did not fit, and each of them once.
    pub misfits: Option<([u32; 2], Vec<Token>)>,
    /// The source followed last could not be ended, and holds its surface.
    pub claimed: bool,
}

/// Why a source that could not be ended could not, in the walk's world.
pub(super) const STUCK: &str = "the link stayed";

impl Seen {
    /// "An executor begins with updates disabled and no update source."
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            asking: false,
            serving: None,
            owed: None,
            wait: None,
            following: false,
            ran: None,
            shown: Vec::new(),
            fresh: false,
            out: None,
            misfits: None,
            claimed: false,
        }
    }

    /// "Either is the error of the frame thread's next `wait` or `updates`,
    /// whichever it calls first, and of no call after that one."
    fn error(&self) -> Option<Promise> {
        self.owed.clone().map(Promise::Refuse)
    }

    /// "`Wait::Wake`: `wake` was signalled since it was armed. One signalled
    /// before the park is answered without parking, and one signalled at any
    /// instant after ends the park: none is lost between the check and the
    /// park." `signalled` is the wake's own answer at this instant, whenever
    /// since its arming the signal came.
    fn wake(signalled: bool) -> Option<Promise> {
        signalled.then_some(Promise::Wake)
    }

    /// "`Wait::Deadline`: the clock reached `deadline`. One already past is
    /// answered at once."
    fn deadline(&self, now: u64) -> Option<Promise> {
        let (_, deadline, _) = self.wait?;
        deadline
            .is_some_and(|at| at <= now)
            .then_some(Promise::Deadline)
    }

    /// "With updates disabled only a wake or the deadline ends the wait, and
    /// with no deadline only a wake."
    fn disabled(&self) -> Option<Promise> {
        let (_, deadline, _) = self.wait?;
        (!self.asking).then_some(Promise::Run(deadline))
    }

    /// "`Wait::Update`: updates are enabled and the display's next update
    /// came." "`period`: the display's interval at this update, the distance
    /// from the update before it. Never zero." So the first update since the
    /// source ran, and one whose target is no later than the one before it,
    /// tell no interval and are not handed. "The frame that takes it is owed
    /// to the display at its `target`", so one past its deadline is no frame's.
    fn update(&self, now: u64) -> Option<Promise> {
        let [before, newest] = self.shown[..] else {
            return None;
        };
        let due = self.fresh && now < newest.2;
        (due && newest.1 > before.1).then(|| Promise::Update {
            token: newest.3,
            target: newest.1,
            period: newest.1 - before.1,
        })
    }

    /// "Silence runs from the latest of three instants: the call, the
    /// display's last update, handed to the frame thread or not, and where the
    /// executor last set its source running." A source the executor has
    /// paused is set running in this look, so it runs from `now`: "neither is
    /// a pause the executor made itself" a rest.
    fn silent_since(&self, now: u64) -> u64 {
        let (called, ..) = self.wait.expect("a wait in progress");
        let heard = self.shown.last().map_or(0, |update| update.0);
        let ran = match self.following {
            true => self.ran.unwrap_or(now),
            false => 0,
        };
        called.max(heard).max(ran)
    }

    /// "`Wait::Rest`: updates are enabled and the display was silent for
    /// `bound_ns`."
    fn rest(&self, now: u64) -> Option<Promise> {
        let (.., bound) = self.wait?;
        (self.silent_since(now) + bound <= now).then_some(Promise::Rest)
    }

    /// What a look of the wait in progress is promised at `now`. "Where
    /// several hold on entry the answer is the first in that order": the
    /// error owed, the wake, the deadline, an update, a rest. Where none holds
    /// the wait runs to the first instant at which one will: its deadline or
    /// the end of the silence.
    pub fn promised(&self, now: u64, signalled: bool) -> Promise {
        let (_, deadline, bound) = self.wait.expect("a wait in progress");
        let first = self
            .error()
            .or_else(|| Self::wake(signalled))
            .or_else(|| self.deadline(now))
            .or_else(|| self.disabled())
            .or_else(|| self.update(now))
            .or_else(|| self.rest(now));
        first.unwrap_or_else(|| {
            let rest = self.silent_since(now) + bound;
            Promise::Run(Some(deadline.map_or(rest, |at| at.min(rest))))
        })
    }

    /// A wait begins. "One binding is outstanding at a time: ... an executor
    /// whose binding holds an image refuses a `wait` made while one is held,
    /// whether or not a present used the image." The error owed comes first.
    pub fn enter(
        &mut self,
        now: u64,
        signalled: bool,
        deadline: Option<u64>,
        bound: u64,
    ) -> (Promise, Told) {
        if let Some(refusal) = self.owed.take() {
            return (Promise::Refuse(refusal), Told::default());
        }
        if self.out.is_some() {
            return (Promise::Refuse(Refusal::Bound), Told::default());
        }
        self.wait = Some((now, deadline, bound));
        self.pass(now, signalled)
    }

    /// One look of the wait in progress, and what it leaves in the notebook.
    /// "A rest is no loss: the source stays": a rest, a wake and a deadline
    /// leave the source and what it holds as they were.
    pub fn pass(&mut self, now: u64, signalled: bool) -> (Promise, Told) {
        let mut told = Told::default();
        let promise = self.promised(now, signalled);
        match &promise {
            Promise::Refuse(_) => self.owed = None,
            Promise::Update { token, .. } => {
                self.fresh = false;
                self.out = Some((*token, true));
            }
            Promise::Run(_) | Promise::Rest => {
                if self.shown.last().is_some_and(|update| update.2 <= now) {
                    told.release.extend(self.unhand());
                }
                // "Enabled, the source runs again": a wait that asks and finds
                // its source paused sets it running.
                if self.asking && self.following && self.ran.is_none() {
                    self.ran = Some(now);
                    told.link = Some(Link::Resume);
                }
            }
            _ => {}
        }
        if !matches!(promise, Promise::Run(_)) {
            self.wait = None;
        }
        (promise, told)
    }

    /// The update no frame took is no longer the source's to hand.
    fn unhand(&mut self) -> Option<Token> {
        let newest = self.shown.last().map(|update| update.3);
        newest.filter(|_| std::mem::take(&mut self.fresh))
    }

    /// The source is paused: "Disabled, the source wakes nothing and holds no
    /// update." Its interval is told anew when it runs again.
    fn pause(&mut self, told: &mut Told) {
        told.release.extend(self.unhand());
        self.shown.clear();
        self.ran = None;
    }

    /// The followed link's update, with its target and its deadline. One that
    /// comes while the executor has the source paused is no update.
    pub fn display(&mut self, now: u64, target: u64, due: u64, token: Token) -> Told {
        let mut told = Told::default();
        if self.ran.is_none() {
            told.release.push(token);
            told.link = Some(Link::Pause);
            return told;
        }
        told.release.extend(self.unhand());
        self.shown.push((now, target, due, token));
        if self.shown.len() > 2 {
            self.shown.remove(0);
        }
        self.fresh = true;
        told
    }

    /// "Starts or stops the display's updates. ... Setting the state it has is
    /// no error. ... An error is one `wait` would have given, and leaves the
    /// state as it was." The link was asked before this, and is asked nothing
    /// more.
    pub fn updates(&mut self, now: u64, on: bool) -> Result<Told, Refusal> {
        if let Some(refusal) = self.owed.take() {
            return Err(refusal);
        }
        self.asking = on;
        let mut told = Told::default();
        if !self.following {
        } else if !on {
            self.pause(&mut told);
        } else {
            self.ran.get_or_insert(now);
        }
        Ok(told)
    }

    /// "A present of the update is made while it is held": it takes the
    /// image, once, and the binding stays outstanding.
    pub fn take(&mut self) -> Option<Token> {
        let (token, here) = self.out.as_mut()?;
        std::mem::take(here).then_some(*token)
    }

    /// "Dropping it releases the update whether or not a present used it."
    /// `live` says the binding dropped is the one outstanding.
    pub fn dropped(&mut self, live: bool) -> Told {
        let mut told = Told::default();
        if live && let Some((token, true)) = self.out.take() {
            told.release.push(token);
        }
        told
    }

    /// "An error is ... its refusal of what the frame thread did with the
    /// update before, with the fix": an image that cannot be read, one with no
    /// texture, and one update more than the pool's catching up allows, in a
    /// row, of another extent than one frame's. An update counts once.
    pub fn fits(&mut self, extent: &Extent, frame: [u32; 2]) -> bool {
        let Some((token, true)) = self.out else {
            return false;
        };
        if frame.contains(&0) {
            return false;
        }
        let refusal = match extent {
            Extent::Is(extent) if *extent == frame.map(|side| side as usize) => {
                self.misfits = None;
                return true;
            }
            Extent::Is(extent) => {
                let (of, misfits) = self.misfits.get_or_insert((frame, Vec::new()));
                if *of != frame {
                    (*of, *misfits) = (frame, Vec::new());
                }
                if !misfits.contains(&token) {
                    misfits.push(token);
                }
                if misfits.len() <= usize::from(self.limits.stale) {
                    return false;
                }
                Refusal::Unfit {
                    extent: *extent,
                    frame,
                }
            }
            Extent::Unread(why) => Refusal::Unread(why.clone()),
            Extent::Untextured => Refusal::Untextured,
        };
        self.owed.get_or_insert(refusal);
        false
    }

    /// "`None` promises that the executor calls `NoticeWake::replies_ready`
    /// itself whenever a poll would return a reply, from whichever thread
    /// learns of it." A poll of the device the frame thread drives returns the
    /// replies of that device's generation, and of no other.
    pub fn announced(&self, generation: u32) -> bool {
        self.serving == Some(generation)
    }

    /// "An error is the update source's fault": the source is paused, holds
    /// nothing, and the next `wait` or `updates` is owed the reason.
    pub fn fault(&mut self, why: &str) -> Told {
        let mut told = Told::default();
        if self.following {
            self.pause(&mut told);
            told.link = Some(Link::Pause);
            self.owed.get_or_insert(Refusal::Source(why.into()));
        }
        told
    }

    /// What the source holds as it ends: the update no frame took, and the
    /// image of the binding outstanding. The binding itself stays out.
    fn leave(&mut self) -> Vec<Token> {
        let fresh = self.unhand();
        let image = self
            .out
            .as_mut()
            .and_then(|held| std::mem::take(&mut held.1).then_some(held.0));
        self.shown.clear();
        (self.misfits, self.ran, self.following) = (None, None, false);
        fresh.into_iter().chain(image).collect()
    }

    /// A surface is offered to follow. One path paces a surface and one source
    /// is followed at a time, each ended before the next: refused, with
    /// nothing changed, while one could not be ended, while one is followed,
    /// while a binding is outstanding, and where another path has the
    /// surface. "The state outlives a device generation and a surface": what
    /// `updates` was last told is untouched by a source's end, a follow and a
    /// recovery, and the source followed runs if updates are asked for.
    pub fn follow(&mut self, now: u64, older: Option<Older>) -> Result<(), Refusal> {
        if self.claimed {
            return Err(Refusal::Torn(STUCK.into()));
        }
        if self.following {
            return Err(Refusal::Following);
        }
        if self.out.is_some() {
            return Err(Refusal::Outstanding);
        }
        if let Some(older) = older {
            return Err(Refusal::Older(older));
        }
        self.following = true;
        self.ran = self.asking.then_some(now);
        Ok(())
    }

    /// An older call on the surface followed is refused; on another it is none
    /// of the executor's.
    pub fn older(&self, followed: bool) -> Result<(), Refusal> {
        match self.following && followed {
            true => Err(Refusal::Followed),
            false => Ok(()),
        }
    }

    /// The followed surface is resized: the update no frame took is released.
    pub fn resized(&mut self) -> Told {
        Told {
            release: self.unhand().into_iter().collect(),
            link: None,
        }
    }

    /// The source ends, in the call that detaches its surface or loses its
    /// device: it "then holds nothing of the surface it paced", unless it
    /// could not be ended.
    pub fn stop(&mut self, failed: bool) -> Told {
        if !self.following {
            return Told::default();
        }
        self.claimed = failed;
        Told {
            release: self.leave(),
            link: None,
        }
    }

    /// "`rate` ... is a request": it reaches the link of the surface attached,
    /// and nothing else changes. With none followed it is refused.
    pub fn rate(&self, hz: u32) -> Result<Told, Refusal> {
        match self.following {
            true => Ok(Told {
                link: Some(Link::Rate(hz)),
                ..Told::default()
            }),
            false => Err(Refusal::Unfollowed),
        }
    }

    /// A recovery begins. "An executor that cannot give it refuses, naming
    /// both generations and the fix." "An executor that cannot end that source
    /// refuses, by name and with the fix, and returns no device": so does one
    /// asked to recover while it follows a surface of another device than the
    /// one handed over.
    pub fn recover(&mut self, old: Option<Ended>, asked: u32) -> Result<(), Refusal> {
        if self.following && !old.is_some_and(|old| old.follows) {
            return Err(Refusal::Following);
        }
        // "Ends the generation of `old`": its replies are no longer this
        // frame thread's to poll for. A refusal of a call handed no device,
        // or one that does not hold the surface followed, ends none: a device
        // of the frame thread's stays.
        if !self.claimed || old.is_some() {
            self.serving = None;
        }
        if self.claimed {
            return Err(Refusal::Torn(STUCK.into()));
        }
        match old {
            Some(old) if old.generation.checked_add(1) != Some(asked) => Err(Refusal::Generation {
                ended: old.generation,
                asked,
            }),
            _ => Ok(()),
        }
    }

    /// "A call that returns a device has ended the old generation's update
    /// source, which then holds nothing of the surface it paced."
    pub fn recovered(&self) -> Result<(), Refusal> {
        match (self.claimed, self.following) {
            (true, _) => Err(Refusal::Torn(STUCK.into())),
            (false, true) => Err(Refusal::Following),
            (false, false) => Ok(()),
        }
    }
}
