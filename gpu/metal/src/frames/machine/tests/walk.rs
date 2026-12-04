//! The walk: every order of the machine's events to a stated depth, from every
//! state those orders reach, each state compared with the contract's second
//! statement (`model.rs`) and held to the laws below. It fails with the
//! shortest sequence at which the two differ or a law breaks. `seeds.rs` puts
//! faults into the machine and into the world, and the walk refuses every one.
//!
//! The world is the design's: every event is the frame thread's own but a
//! signal of its wake, a completion on a thread of Metal's, a fault a delegate
//! reports, and time. A link's update comes only inside a run of the frame
//! thread's run loop, and a call on the link has happened when it returns.
//!
//! It walks no more than its alphabet. One surface stands for every surface,
//! so which of two an executor follows is not told apart; a target that does
//! not increase is one equal to the target before, and none goes back; one
//! frame thread has one wake, known from the start; and a link's own start,
//! the drawables' extents and the platform's refusals are the glue's, which
//! the checks on a real link hold.
//!
//! The walk's numbers are small: instants are single steps, a wait's bound is
//! two of them, and the second update in a row of another extent is refused.
//! The rules are the machine's own; only the numbers they turn on are smaller.
use super::super::*;
use super::model::{Promise, STUCK, Seen, Told};
use super::seeds::{self, Seed, Subject};
use std::collections::HashMap;
use std::hash::BuildHasher;

pub(super) const LIMITS: Limits = Limits { stale: 1 };
/// A wait's bound.
const BOUND: u64 = 2;
/// How far ahead a wait's deadline is set, and an update's: inside the bound.
const AHEAD: u64 = 1;
/// An update's target is its instant times this, plus its place among all the
/// updates: two in one instant are one apart, and an instant between adds this.
pub(super) const SPREAD: u64 = 4;
const FRAME: [u32; 2] = [8, 8];
const HZ: u32 = 30;
const SURFACE: u32 = 7;
const BROKEN: &str = "the link broke";
const UNTIMED: &str = "the display link's update has no target time";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Due {
    Never,
    Now,
    Ahead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Read {
    Fit,
    Unfit,
    Unread,
    Untextured,
    /// A frame with a zero side.
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Old {
    /// The device recovered in place, as the generation after its own.
    Next,
    /// The device recovered in place, asked for another generation.
    Other,
    /// A device the frame thread already dropped.
    Dropped,
    /// A device that does not hold the surface followed.
    Another,
}

/// What an update's target is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Target {
    /// Later than the one before.
    Later,
    /// The one before again: it does not increase.
    Same,
    /// None.
    Untimed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Event {
    // The frame thread's calls, made while it is in no wait.
    /// Arms a copy of its wake: the next wait is given that copy.
    Arm,
    /// Follows a surface, of which another path has this.
    Follow(Option<Older>),
    /// An older call on the surface the frame thread last attached.
    Call,
    /// Detaches the surface followed.
    Detach,
    Updates(bool),
    Enter(Due),
    Take,
    /// Drops the nth binding the frame thread holds.
    Drop(usize),
    Fits(Read),
    Rate,
    Resize,
    Recover(Old),
    // The frame thread, inside a wait.
    /// Its look answered a run, and it enters its run loop.
    Run,
    /// The run ended, for a signal, an update, its instant or nothing, and it
    /// looks again.
    Pass,
    /// The followed link's update, in its delegate, inside the run.
    Display(Target),
    /// An update of a link that could not be ended, inside the run.
    Late,
    // Other threads, at any instant.
    /// A signal of the frame thread's wake.
    Wake,
    /// Time passes.
    Tick,
    /// A command buffer completed on a thread of Metal's: whether a readback
    /// rode on it, its status, and whether its generation was lost.
    Completed(bool, Status, bool),
    /// A link's delegate reported a fault from where it was called.
    Faulted,
    /// The link raises at every call from now on.
    Breaks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Thread {
    Free,
    /// A look answered a run until this instant, and the run has not begun.
    Looked(Option<u64>),
    /// In its run loop until this instant.
    Running(Option<u64>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Place {
    /// The source's: the update no frame took, or the bound one's.
    Held,
    Presented,
    Released,
}

/// How far a sequence may go: instants with no timer set, drawables, sources
/// followed and device generations. Every other event leaves the state as it
/// was when it has nothing to change, so it needs no count.
const INSTANTS: u64 = 3;
const DRAWABLES: usize = 5;
const SOURCES: u32 = 2;
const GENERATIONS: u32 = 2;

/// What is so outside the machine: the frame thread and its run loop's wake
/// source, its wake, the fault another thread latched, the link as it is, each
/// drawable, and the device.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World {
    now: u64,
    thread: Thread,
    /// The run loop's wake source is signalled, or a delegate ended the run:
    /// the run in progress ends, or the next ends as it begins.
    ended: bool,
    /// The wake was signalled since the frame thread armed its copy.
    signalled: bool,
    /// A fault a delegate latched, by its source.
    fault: Option<u32>,
    /// The followed link: its source's id, and whether it runs.
    link: Option<(u32, bool)>,
    /// The link raises at every call.
    broken: bool,
    /// When the link was last set running, and when it last gave an update.
    ran: Option<u64>,
    heard: Option<u64>,
    places: Vec<Place>,
    /// The bindings the frame thread holds.
    bindings: Vec<Token>,
    /// The device's generation, whether a surface with no layer is attached
    /// to it, and whether its completions are announced to the executor.
    device: (u32, bool, bool),
    /// A generation a recovery ended whose device announced: its completions
    /// may still come.
    ended_generation: Option<u32>,
    /// Whether the frame thread last asked for updates.
    asking: bool,
    /// A link that could not be ended holds its layer, and may still call.
    claimed: bool,
    /// The target of the followed link's last update.
    target: u64,
}

/// How often the walk saw each answer: a walk that never reaches one holds
/// nothing of it.
#[derive(Debug, Default)]
pub(super) struct Tally {
    pub updates: usize,
    pub wakes: usize,
    pub deadlines: usize,
    pub rests: usize,
    pub runs: usize,
    pub refusals: usize,
    pub recoveries: usize,
    /// Refusals of the two narrowings: a surface not followed, a call refused.
    pub narrowed: usize,
    /// Replies told to the wake, and completions of a lost generation dropped.
    pub replies: usize,
    pub lost: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct State {
    subject: Subject,
    seen: Seen,
    world: World,
}

impl State {
    fn start(seed: Option<Seed>) -> Self {
        Self {
            subject: Subject::new(seed),
            seen: Seen::new(LIMITS),
            world: World {
                now: 0,
                thread: Thread::Free,
                ended: false,
                signalled: false,
                fault: None,
                link: None,
                broken: false,
                ran: None,
                heard: None,
                places: Vec::new(),
                bindings: Vec::new(),
                device: (1, true, false),
                ended_generation: None,
                asking: false,
                claimed: false,
                target: 0,
            },
        }
    }

    /// Every event that can come next.
    fn events(&self) -> Vec<Event> {
        use Event::*;
        let w = &self.world;
        let mut all = Vec::new();
        // Time passes while it is early, and always toward an instant a run
        // was set to end at: a finite deadline is reached.
        let timer = match w.thread {
            Thread::Looked(until) | Thread::Running(until) => until,
            Thread::Free => None,
        };
        if w.now < INSTANTS || timer.is_some_and(|until| w.now < until) {
            all.push(Tick);
        }
        all.push(Wake);
        if w.device.2 {
            all.extend([
                Completed(false, Status::Completed, false),
                Completed(true, Status::Completed, false),
                Completed(false, Status::Failed, false),
                Completed(false, Status::Unread, false),
            ]);
        }
        if w.ended_generation.is_some() {
            all.push(Completed(true, Status::Completed, true));
        }
        if w.link.is_some() {
            all.extend((!w.broken).then_some(Breaks));
            all.extend(w.fault.is_none().then_some(Faulted));
        }
        match w.thread {
            Thread::Looked(_) => {
                all.push(Run);
                return all;
            }
            Thread::Running(_) => {
                if w.places.len() < DRAWABLES {
                    if matches!(w.link, Some((_, true))) {
                        all.extend([Target::Later, Target::Same, Target::Untimed].map(Display));
                    }
                    all.extend(w.claimed.then_some(Late));
                }
                all.push(Pass);
                return all;
            }
            Thread::Free => {}
        }
        all.push(Arm);
        if self.subject.machine.sources < SOURCES {
            all.push(Follow(None));
            all.extend(
                [Older::Paced, Older::Holding, Older::Followed].map(|has| Follow(Some(has))),
            );
        }
        all.push(Call);
        all.extend(w.link.map(|_| Detach));
        all.extend([true, false].map(Updates));
        all.extend([Due::Never, Due::Now, Due::Ahead].map(Enter));
        if !w.bindings.is_empty() {
            all.push(Take);
            all.extend((0..w.bindings.len()).map(Drop));
            all.extend(
                [
                    Read::Fit,
                    Read::Unfit,
                    Read::Unread,
                    Read::Untextured,
                    Read::Empty,
                ]
                .map(Fits),
            );
        }
        all.extend([Rate, Resize]);
        if w.device.0 < GENERATIONS {
            all.extend([Old::Next, Old::Other, Old::Dropped, Old::Another].map(Recover));
        }
        all
    }
}

/// A law broken or a difference from the model, in words.
type Broken = String;

fn differ<T: std::fmt::Debug + PartialEq>(what: &str, machine: T, model: T) -> Result<(), Broken> {
    match machine == model {
        true => Ok(()),
        false => Err(format!(
            "{what}: the machine gives {machine:?} and the contract {model:?}"
        )),
    }
}

impl State {
    /// Releases the drawables the machine named, held to what the contract
    /// says is released.
    fn release(&mut self, effects: Effects, promised: Vec<Token>) -> Result<(), Broken> {
        let mut released: Vec<Token> = effects.release.into_iter().flatten().collect();
        let mut promised = promised;
        released.sort();
        promised.sort();
        differ("drawables released", &released, &promised)?;
        for token in released {
            let place = &mut self.world.places[token.0 as usize];
            if *place != Place::Held {
                return Err(format!("{token:?} is released from {place:?}"));
            }
            *place = Place::Released;
        }
        Ok(())
    }

    /// Carries out what the machine told the glue, held to what the contract
    /// says it is told, in the call that told it. A link that raises is its
    /// source's fault, told at once.
    fn carry(&mut self, effects: Effects, told: Told) -> Result<(), Broken> {
        differ("the link is asked", effects.link, told.link)?;
        self.release(effects, told.release)?;
        let now = self.world.now;
        let Some(asked) = effects.link else {
            return Ok(());
        };
        let Some(link) = &mut self.world.link else {
            return Err(format!("{asked:?} is asked of no link"));
        };
        if self.world.broken {
            let id = link.0;
            let effects = self.subject.fault(id, BROKEN.into());
            let told = self.seen.fault(BROKEN);
            // The glue pauses a link whose call it refused, and the pause of
            // a link that raises is refused again: nothing more is asked.
            differ("a refused link is paused", effects.link, told.link)?;
            return self.release(effects, told.release);
        }
        match asked {
            Link::Pause => link.1 = false,
            Link::Resume => (link.1, self.world.ran) = (true, Some(now)),
            Link::Rate(_) => {}
        }
        Ok(())
    }

    /// A signal of the frame thread's wake: the wake counts it, then signals
    /// the run loop's source, which stays signalled until a run handles it.
    fn signal(&mut self) {
        self.world.signalled = true;
        let looked = matches!(self.world.thread, Thread::Looked(_));
        self.world.ended |= self.subject.signal_reaches(looked);
    }

    /// A completion of `generation` has a reply: it tells the frame thread's
    /// wake where that is the generation served, and nothing where it is not.
    fn replied(&mut self, generation: u32, tally: &mut Tally) -> Result<(), Broken> {
        let tells = self.subject.replied(generation);
        differ(
            "a reply is told to the wake",
            tells,
            self.seen.announced(generation),
        )?;
        if self.world.device != (generation, self.world.device.1, true) {
            if tells {
                return Err("a completion of a lost generation wakes the frame thread".into());
            }
            tally.lost += 1;
        }
        if tells {
            self.signal();
            tally.replies += 1;
        }
        Ok(())
    }

    fn faults(&mut self) -> Result<(), Broken> {
        if let Some(source) = self.world.fault.take() {
            let effects = self.subject.fault(source, BROKEN.into());
            let live = self.world.link.is_some_and(|link| link.0 == source);
            let told = match live {
                true => self.seen.fault(BROKEN),
                false => Told::default(),
            };
            self.carry(effects, told)?;
        }
        Ok(())
    }

    /// One look of a wait: its entry with `entering`, or a look after a run.
    /// A fault the look's own decision met is read by looking again, at once.
    fn look(&mut self, entering: Option<Option<u64>>, tally: &mut Tally) -> Result<(), Broken> {
        let now = self.world.now;
        self.faults()?;
        let signalled = self.world.signalled;
        let called = match entering {
            Some(_) => now,
            None => self.seen.wait.map_or(now, |wait| wait.0),
        };
        let (machine, promise) = match entering {
            Some(deadline) => (
                self.subject.enter(now, signalled, deadline, BOUND),
                self.seen.enter(now, signalled, deadline, BOUND),
            ),
            None => (
                self.subject.pass(now, signalled),
                self.seen.pass(now, signalled),
            ),
        };
        self.answer(machine, promise, called, tally)?;
        if matches!(self.world.thread, Thread::Looked(_)) && self.seen.owed.is_some() {
            let machine = self.subject.pass(now, signalled);
            let promise = self.seen.pass(now, signalled);
            self.answer(machine, promise, called, tally)?;
        }
        Ok(())
    }

    /// One answer of a wait, the machine's against the contract's.
    fn answer(
        &mut self,
        machine: Result<(Step, Effects), Refusal>,
        (promise, told): (Promise, Told),
        called: u64,
        tally: &mut Tally,
    ) -> Result<(), Broken> {
        let (step, effects) = match (machine, &promise) {
            (Err(refusal), Promise::Refuse(owed)) if refusal == *owed => {
                return self.refused(&refusal, tally);
            }
            (Ok(answer), _) => answer,
            (machine, _) => {
                return differ(
                    "a wait's answer",
                    format!("{machine:?}"),
                    format!("{promise:?}"),
                );
            }
        };
        let same = match (step, &promise) {
            (Step::Wake, Promise::Wake)
            | (Step::Deadline, Promise::Deadline)
            | (Step::Rest, Promise::Rest) => true,
            (Step::Run(until), Promise::Run(promised)) => until == *promised,
            (
                Step::Update {
                    token,
                    target,
                    period,
                },
                Promise::Update {
                    token: t,
                    target: at,
                    period: p,
                },
            ) => (token, target, period) == (*t, *at, *p),
            _ => false,
        };
        if !same {
            return differ(
                "a wait's answer",
                format!("{step:?}"),
                format!("{promise:?}"),
            );
        }
        let deadline = self.seen.wait.and_then(|wait| wait.1);
        self.carry(effects, told)?;
        let w = &mut self.world;
        w.thread = Thread::Free;
        match step {
            Step::Run(until) => {
                // A wait with a deadline is answered by then.
                if deadline.is_some_and(|at| at <= w.now || until.is_none_or(|until| until > at)) {
                    return Err(format!("a wait due at {deadline:?} runs until {until:?}"));
                }
                w.thread = Thread::Looked(until);
                tally.runs += 1;
            }
            Step::Wake => tally.wakes += 1,
            Step::Update { token, period, .. } => {
                if let Some(held) = w.bindings.first() {
                    return Err(format!("an update is handed while {held:?} is bound"));
                }
                if period == 0 {
                    return Err("an update is handed with no interval".into());
                }
                // The update handed is the display's last.
                if w.heard.is_none_or(|at| at + AHEAD <= w.now) {
                    return Err("an update is handed past its deadline".into());
                }
                w.bindings.push(token);
                tally.updates += 1;
            }
            Step::Rest => {
                // A display that updates is never a rest, and neither is a
                // pause the executor made itself.
                let inside = |at: Option<u64>| at.is_some_and(|at| w.now - at < BOUND);
                if inside(w.heard) && w.link.is_some() {
                    return Err("a rest, and the display updated inside the bound".into());
                }
                if w.link.is_some_and(|link| !link.1 || inside(w.ran)) && !w.broken {
                    return Err("a rest, and the source has not run for the bound".into());
                }
                if inside(Some(called)) {
                    return Err("a rest inside the bound of its call".into());
                }
                tally.rests += 1;
            }
            Step::Deadline => tally.deadlines += 1,
        }
        Ok(())
    }

    /// A refusal the frame thread read: it carries its fix.
    fn refused(&mut self, refusal: &Refusal, tally: &mut Tally) -> Result<(), Broken> {
        self.world.thread = Thread::Free;
        tally.refusals += 1;
        match refusal.to_string().contains("fix: ") {
            true => Ok(()),
            false => Err(format!("{refusal:?} names no fix: {refusal}")),
        }
    }

    /// The source ends, in the call that detaches its surface or loses its
    /// device: its link is invalidated there. One that raises holds its layer.
    fn stopped(&mut self) -> Result<(), Broken> {
        let Some((id, _)) = self.world.link.take() else {
            return Ok(());
        };
        let failed = self.world.broken;
        let effects = self.subject.stop(id, failed.then(|| STUCK.into()));
        let told = self.seen.stop(failed);
        (self.world.claimed, self.world.broken) = (failed, false);
        (self.world.heard, self.world.ran) = (None, None);
        differ("a source's end asks its link", effects.link, None)?;
        self.release(effects, told.release)
    }

    /// One event. With `inner`, every fact the machine keeps is also compared
    /// with the contract's notebook; without, what the machine answers and
    /// tells, as a frame thread and a link would see it. The laws hold either
    /// way.
    fn step(&mut self, event: Event, inner: bool, tally: &mut Tally) -> Result<(), Broken> {
        let now = self.world.now;
        match event {
            Event::Tick => self.world.now += 1,
            Event::Wake => self.signal(),
            Event::Arm => self.world.signalled = false,
            Event::Completed(reads, status, lost) => {
                let announces = self.subject.announces(reads, status);
                differ(
                    "a completion announces a reply",
                    announces,
                    reads || status != Status::Completed,
                )?;
                if announces {
                    let generation = match lost {
                        true => self.world.ended_generation.expect("an ended generation"),
                        false => self.world.device.0,
                    };
                    self.replied(generation, tally)?;
                }
            }
            Event::Faulted => {
                self.world.fault = self.world.link.map(|link| link.0);
                self.world.ended = true;
            }
            Event::Breaks => self.world.broken = true,
            Event::Run => {
                let Thread::Looked(until) = self.world.thread else {
                    unreachable!("no run to enter")
                };
                self.world.thread = Thread::Running(until);
            }
            Event::Pass => {
                // The run handled what ended it.
                self.world.ended = false;
                self.look(None, tally)?;
            }
            Event::Display(_) | Event::Late => {
                let token = Token(self.world.places.len() as u64);
                self.world.places.push(Place::Held);
                // A delegate's call ends the run it was made in.
                self.world.ended = true;
                if event == Event::Late {
                    // The link that could not be ended is the last followed:
                    // none is followed after it.
                    let id = self.subject.machine.sources;
                    let at = (now * SPREAD, now + AHEAD);
                    let effects = self.subject.update(id, now, Some(at), token);
                    differ("a late update asks the link", effects.link, None)?;
                    self.release(effects, vec![token])?;
                } else {
                    let id = self.world.link.expect("a link").0;
                    let target = match event {
                        Event::Display(Target::Later) => {
                            self.world.target = now * SPREAD + token.0 + 1;
                            Some(self.world.target)
                        }
                        Event::Display(Target::Same) => Some(self.world.target),
                        _ => None,
                    };
                    let told = match target {
                        Some(target) => {
                            self.world.heard = Some(now);
                            self.seen.display(now, target, now + AHEAD, token)
                        }
                        None => {
                            let mut told = self.seen.fault(UNTIMED);
                            told.release.push(token);
                            told
                        }
                    };
                    let at = target.map(|target| (target, now + AHEAD));
                    let effects = self.subject.update(id, now, at, token);
                    self.carry(effects, told)?;
                }
            }
            Event::Follow(older) => {
                let generation = self.world.device.0;
                let before = self.subject.machine.clone();
                let machine = self.subject.follow(now, SURFACE, older);
                match (machine, self.seen.follow(now, older)) {
                    (Ok(id), Ok(())) => {
                        // The link is made paused where no update is asked
                        // for, and its device is adopted.
                        let running = !self.subject.starts_paused();
                        differ("the link made runs", running, self.seen.asking)?;
                        self.world.link = Some((id, running));
                        self.world.ran = running.then_some(now);
                        (self.world.heard, self.world.target) = (None, 0);
                        self.subject.serve(generation);
                        (self.seen.serving, self.world.device.2) = (Some(generation), true);
                    }
                    (Err(refusal), Err(owed)) if refusal == owed => {
                        differ("a refused follow changes", &self.subject.machine, &before)?;
                        tally.narrowed += 1;
                        self.refused(&refusal, tally)?;
                    }
                    (machine, model) => {
                        differ("follow", format!("{machine:?}"), format!("{model:?}"))?
                    }
                }
            }
            Event::Call => {
                let before = self.subject.machine.clone();
                let machine = self.subject.older(SURFACE);
                let model = self.seen.older(self.world.link.is_some());
                differ("an older call on the surface", &machine, &model)?;
                differ("an older call changes", &self.subject.machine, &before)?;
                if let Err(refusal) = machine {
                    tally.narrowed += 1;
                    self.refused(&refusal, tally)?;
                }
            }
            Event::Detach => self.stopped()?,
            Event::Updates(on) => {
                self.faults()?;
                // The link is asked first, and one that raises is the call's
                // error: nothing is told the machine.
                let owes = self.subject.machine.owes();
                let link = self.world.link.as_mut().filter(|_| !owes);
                if link.is_some() && self.world.broken {
                    self.subject.refused(now, on);
                    return self.refused(&Refusal::Source(BROKEN.into()), tally);
                }
                if let Some((_, runs)) = link
                    && std::mem::replace(runs, on) != on
                    && on
                {
                    self.world.ran = Some(now);
                }
                let machine = self.subject.updates(now, on);
                match (machine, self.seen.updates(now, on)) {
                    (Ok(effects), Ok(told)) => {
                        self.world.asking = on;
                        self.carry(effects, told)?
                    }
                    (Err(refusal), Err(owed)) if refusal == owed => {
                        self.refused(&refusal, tally)?
                    }
                    (machine, model) => {
                        differ("updates", format!("{machine:?}"), format!("{model:?}"))?
                    }
                }
            }
            Event::Enter(due) => {
                let deadline = match due {
                    Due::Never => None,
                    Due::Now => Some(now),
                    Due::Ahead => Some(now + AHEAD),
                };
                self.look(Some(deadline), tally)?;
            }
            Event::Take => {
                let (machine, model) = (self.subject.take(), self.seen.take());
                differ("the drawable a present takes", machine, model)?;
                if let Some(token) = machine {
                    self.world.places[token.0 as usize] = Place::Presented;
                }
            }
            Event::Drop(nth) => {
                let token = self.world.bindings.remove(nth);
                let live = self.seen.out.is_some_and(|held| held.0 == token);
                let effects = self.subject.dropped(token);
                let told = self.seen.dropped(live);
                self.carry(effects, told)?;
            }
            Event::Fits(read) => {
                // The glue reads an extent only of a drawable the machine holds.
                differ(
                    "the drawable whose extent is read",
                    self.subject.held(),
                    self.seen.out.filter(|held| held.1).map(|held| held.0),
                )?;
                if self.subject.held().is_some() {
                    let fit = FRAME.map(|side| side as usize);
                    let (extent, frame) = match read {
                        Read::Fit => (Extent::Is(fit), FRAME),
                        Read::Unfit => (Extent::Is([fit[0] + 1, fit[1]]), FRAME),
                        Read::Unread => (Extent::Unread(BROKEN.into()), FRAME),
                        Read::Untextured => (Extent::Untextured, FRAME),
                        Read::Empty => (Extent::Is(fit), [FRAME[0], 0]),
                    };
                    let model = self.seen.fits(&extent, frame);
                    differ("fits", self.subject.fits(extent, frame), model)?;
                }
            }
            Event::Rate => {
                let before = self.subject.machine.clone();
                let machine = self.subject.rate(HZ);
                differ("a rate changes the source", &self.subject.machine, &before)?;
                match (machine, self.seen.rate(HZ)) {
                    // A link that refuses the rate is the call's own error.
                    (Ok(effects), Ok(told)) => differ("a rate asks", effects.link, told.link)?,
                    (Err(refusal), Err(owed)) if refusal == owed => {
                        self.refused(&refusal, tally)?
                    }
                    (machine, model) => {
                        return Err(format!(
                            "a rate gives {machine:?}, and the contract {model:?}"
                        ));
                    }
                }
            }
            Event::Resize => {
                if let Some((id, _)) = self.world.link {
                    let effects = self.subject.resized(id);
                    let told = self.seen.resized();
                    self.carry(effects, told)?;
                }
            }
            Event::Recover(old) => self.recover(old, tally)?,
        }
        if inner {
            self.agrees()?;
        }
        self.laws()
    }

    fn recover(&mut self, old: Old, tally: &mut Tally) -> Result<(), Broken> {
        let (generation, ..) = self.world.device;
        let follows = self.world.link.is_some();
        let held = |follows| Ended {
            generation,
            lost: false,
            follows,
        };
        let (device, asked) = match old {
            Old::Next => (Some(held(follows)), generation + 1),
            Old::Other => (Some(held(follows)), generation + 2),
            Old::Dropped => (None, generation + 1),
            Old::Another => (Some(held(false)), generation + 1),
        };
        // The device handed over is the recovery's from here, and what it
        // had in flight may still complete. One that stays the frame thread's,
        // since it is not handed over and the call is refused, announces still.
        let stays = match device {
            Some(device) => follows && !device.follows,
            None => follows || self.world.claimed,
        };
        if !stays && std::mem::take(&mut self.world.device.2) {
            self.world.ended_generation = Some(generation);
        }
        let machine = self.subject.recover(device, asked);
        let acts = match (machine, self.seen.recover(device, asked)) {
            (Ok(acts), Ok(())) => acts,
            (Err(refusal), Err(owed)) if refusal == owed => {
                if let Refusal::Generation { .. } = refusal {
                    let (ended, wanted) = (generation.to_string(), asked.to_string());
                    let text = refusal.to_string();
                    if !text.contains(&ended) || !text.contains(&wanted) {
                        return Err(format!("{text} names neither generation"));
                    }
                }
                // The device handed over is dropped with the refusal, and a
                // surface it holds leaves it.
                if device.is_some_and(|device| device.follows) {
                    self.stopped()?;
                }
                return self.refused(&refusal, tally);
            }
            (machine, model) => {
                return differ("a recovery", format!("{machine:?}"), format!("{model:?}"));
            }
        };
        for act in acts {
            match act {
                Act::Lose => self.stopped()?,
                Act::RecoverInPlace => self.world.device = (asked, self.world.device.1, false),
                Act::Open => self.world.device = (asked, false, false),
                Act::DetachAll => self.world.device.1 = false,
            }
        }
        if self.world.device.0 != asked {
            return Err(format!("a recovery's steps leave {:?}", self.world.device));
        }
        let (machine, model) = (self.subject.recovered(), self.seen.recovered());
        match (machine, model) {
            (Ok(()), Ok(())) => {
                if self.world.claimed {
                    return Err("a recovery returns with its layer still claimed".into());
                }
                if self.world.link.is_some() {
                    return Err("a recovery returns with the source before still followed".into());
                }
                if self.world.device.1 {
                    return Err("a recovery returns a device with a surface attached".into());
                }
                // The device returned is adopted: it announces from now on.
                self.subject.serve(asked);
                (self.seen.serving, self.world.device.2) = (Some(asked), true);
                tally.recoveries += 1;
                Ok(())
            }
            (Err(refusal), Err(owed)) if refusal == owed => self.refused(&refusal, tally),
            (machine, model) => differ(
                "a recovery's return",
                format!("{machine:?}"),
                format!("{model:?}"),
            ),
        }
    }

    /// Every state is the model's: each fact the machine keeps is the one the
    /// contract's notebook holds, and the drawables it holds are the ones
    /// neither released nor presented.
    fn agrees(&self) -> Result<(), Broken> {
        let (w, seen, machine) = (&self.world, &self.seen, &self.subject.machine);
        differ("asking", machine.asking, seen.asking)?;
        differ("the generation served", machine.generation, seen.serving)?;
        differ("the refusal owed", &machine.refusal, &seen.owed)?;
        let waiting = machine
            .waiting
            .map(|wait| (wait.entered, wait.deadline, wait.bound));
        differ("the wait in progress", waiting, seen.wait)?;
        let source = machine.source.as_ref();
        differ("a surface is followed", source.is_some(), seen.following)?;
        differ("the link's run", source.and_then(|s| s.running), seen.ran)?;
        let pending = source.and_then(|s| s.pending).map(|update| update.token);
        let fresh = seen
            .shown
            .last()
            .filter(|_| seen.fresh)
            .map(|update| update.3);
        differ("the update no frame took", pending, fresh)?;
        differ("the binding outstanding", machine.bound, seen.out)?;
        let period = match seen.shown[..] {
            [before, newest] if newest.1 > before.1 => newest.1 - before.1,
            _ => 0,
        };
        differ("the interval told", source.map_or(0, |s| s.period), period)?;
        differ(
            "when the display was last heard",
            source.and_then(|s| s.heard),
            seen.shown.last().map(|update| update.0),
        )?;
        differ(
            "a source that could not be ended",
            machine.torn.is_some(),
            seen.claimed,
        )?;
        // Every drawable is released once: the source holds exactly the ones
        // that are neither released nor presented.
        let mut held: Vec<Token> = pending.into_iter().collect();
        held.extend(machine.bound.filter(|b| b.1).map(|b| b.0));
        held.sort();
        let places = w.places.iter().enumerate();
        let unreleased: Vec<Token> = places
            .filter(|(_, place)| **place == Place::Held)
            .map(|(token, _)| Token(token as u64))
            .collect();
        differ("the drawables held", held, unreleased)?;
        // A link the machine takes to run does run.
        let believed = source.is_some_and(|s| s.running.is_some());
        if believed != w.link.is_some_and(|link| link.1) && !w.broken {
            return Err(format!(
                "the machine takes its link to run: {believed}, and the link is {:?}",
                w.link
            ));
        }
        Ok(())
    }

    /// What holds after every event, of what can be seen from outside.
    fn laws(&self) -> Result<(), Broken> {
        let (w, seen) = (&self.world, &self.seen);
        // Every drawable is released: a source that ended holds none, and one
        // whose updates are disabled holds none but a bound one.
        let bound = |token: usize| w.bindings.contains(&Token(token as u64));
        let held = w.places.iter().enumerate();
        let mut held = held.filter(|(_, place)| **place == Place::Held);
        if let Some((token, _)) =
            held.find(|(token, _)| w.link.is_none() || !(w.asking || bound(*token)))
        {
            return Err(format!(
                "Token({token}) is held with {:?} followed and updates asked: {}",
                w.link, w.asking
            ));
        }
        // Disabled, the source wakes nothing: its link is paused.
        if !w.asking && w.link.is_some_and(|link| link.1) && !w.broken {
            return Err("updates are disabled and the link runs".into());
        }
        let (waiting, until) = match w.thread {
            Thread::Looked(until) | Thread::Running(until) => (true, until),
            Thread::Free => (false, None),
        };
        // A wait that asks and is left to run has its link running.
        if waiting && w.asking && w.link.is_some_and(|link| !link.1) && !w.ended {
            return Err("a wait runs for updates and its link is paused".into());
        }
        // No wake is lost between the look and the run or inside it, and no
        // wait oversleeps: a wait whose run nothing is ending is promised
        // nothing before the instant its run ends at.
        let due = until.is_some_and(|at| at <= w.now);
        if waiting && !w.ended && !due {
            match seen.promised(w.now, w.signalled) {
                Promise::Run(None) => {}
                Promise::Run(Some(at)) if until.is_some_and(|until| until <= at) => {}
                promise => {
                    return Err(format!(
                        "the frame thread runs until {until:?} with nothing to end its run, and its wait is promised {promise:?}"
                    ));
                }
            }
        }
        // The same, of the world alone: a wake signalled since it was armed
        // is ending the run.
        if waiting && w.signalled && !w.ended {
            return Err("a wake is signalled and nothing ends the run".into());
        }
        Ok(())
    }
}

/// What a walk found.
#[derive(Debug)]
pub(super) struct Walked {
    pub states: usize,
    pub steps: usize,
    /// How many sequences of events, of every length to the depth, the steps
    /// stand for.
    pub sequences: f64,
    /// The shortest sequence refused, and why.
    pub refused: Option<(Vec<Event>, Broken)>,
    pub tally: Tally,
}

/// Walks every sequence of at most `depth` events from the state `prefix`
/// leads to, breadth first, so the first refusal is a shortest one. A state
/// reached again is not walked again: what follows it was walked from where
/// it was first reached, which was no deeper.
pub(super) fn walk(seed: Option<Seed>, prefix: &[Event], depth: usize, inner: bool) -> Walked {
    let mut tally = Tally::default();
    let mut root = State::start(seed);
    let mut refused = None;
    for (at, event) in prefix.iter().enumerate() {
        if let Err(broken) = root.step(*event, inner, &mut tally) {
            refused = Some((prefix[..=at].to_vec(), broken));
            break;
        }
    }
    // The states in the order they were first reached, which is the order
    // they are walked from. `index` finds a state by its hash, and by the
    // next number where two states share one.
    let mut states = vec![root];
    let mut reached = vec![Reached {
        from: None,
        depth: 0,
        to: Vec::new(),
    }];
    let hasher = std::hash::RandomState::new();
    let mut index = HashMap::from([(hasher.hash_one(&states[0]), 0usize)]);
    let (mut steps, mut at) = (0, 0);
    'walk: while refused.is_none() && at < states.len() && reached[at].depth < depth {
        for event in states[at].events() {
            let mut next = states[at].clone();
            steps += 1;
            if let Err(broken) = next.step(event, inner, &mut tally) {
                let mut sequence = vec![event];
                let mut back = at;
                while let Some((before, event)) = reached[back].from {
                    sequence.push(event);
                    back = before;
                }
                sequence.reverse();
                refused = Some((sequence, broken));
                break 'walk;
            }
            let mut key = hasher.hash_one(&next);
            let to = loop {
                match index.get(&key) {
                    Some(&known) if states[known] == next => break known,
                    Some(_) => key = key.wrapping_add(1),
                    None => {
                        index.insert(key, states.len());
                        reached.push(Reached {
                            from: Some((at, event)),
                            depth: reached[at].depth + 1,
                            to: Vec::new(),
                        });
                        states.push(next);
                        break states.len() - 1;
                    }
                }
            };
            reached[at].to.push(to);
        }
        at += 1;
    }
    // Sequences of each length that end at each state, summed over lengths.
    let mut ending = vec![0f64; reached.len()];
    ending[0] = 1.0;
    let mut sequences = 0.0;
    for _ in 0..depth {
        let mut longer = vec![0f64; reached.len()];
        for (from, count) in ending.iter().enumerate().filter(|(_, count)| **count > 0.0) {
            for to in &reached[from].to {
                longer[*to] += count;
            }
        }
        sequences += longer.iter().sum::<f64>();
        ending = longer;
    }
    Walked {
        states: reached.len(),
        steps,
        sequences,
        refused,
        tally,
    }
}

/// How a state was first reached: from which state by which event, at what
/// depth, and the states its own events lead to.
struct Reached {
    from: Option<(usize, Event)>,
    depth: usize,
    to: Vec<usize>,
}

/// The depth of the whole walk.
const DEPTH: usize = 12;

#[test]
fn every_sequence_of_events_holds_the_contract() {
    let began = std::time::Instant::now();
    let walked = walk(None, &[], DEPTH, true);
    if let Some((sequence, broken)) = &walked.refused {
        panic!("{broken}\nafter {sequence:?}");
    }
    println!(
        "the walk: {} states, {} steps, {:e} sequences to depth {DEPTH}, in {:?}; {:?}",
        walked.states,
        walked.steps,
        walked.sequences,
        began.elapsed(),
        walked.tally
    );
    // The walk reached every answer, many times over.
    let Tally {
        updates,
        wakes,
        deadlines,
        rests,
        runs,
        refusals,
        recoveries,
        narrowed,
        replies,
        lost,
    } = walked.tally;
    let least = [
        updates, wakes, deadlines, rests, runs, refusals, recoveries, narrowed, replies, lost,
    ];
    assert!(least.iter().all(|seen| *seen > 1000), "{least:?}");
    assert!(walked.states > 100_000, "{} states", walked.states);
}

/// The walk refuses every fault of `seeds.rs`, with the shortest sequence that
/// shows each. A seeded machine is held to what it answers and tells and to
/// the laws, not to what it keeps, so each sequence is one a frame thread or a
/// link would see.
#[test]
fn seeded_each_fault_put_into_the_machine_is_refused() {
    let mut unrefused = Vec::new();
    for (seed, fault) in seeds::SEEDS {
        let prefix = seeds::prefix(*seed);
        match walk(Some(*seed), prefix, DEPTH, false).refused {
            Some((sequence, broken)) => println!(
                "SEED {seed:?} | {fault} | {} after {} | {prefix:?} + {sequence:?} | {broken}",
                sequence.len(),
                prefix.len()
            ),
            None => unrefused.push(seed),
        }
    }
    assert!(
        unrefused.is_empty(),
        "walked to depth {DEPTH} unrefused: {unrefused:?}"
    );
}

/// The prefixes the seeded walks start after are themselves sequences the
/// machine holds the contract through.
#[test]
fn a_seeds_prefix_is_a_sequence_the_contract_holds() {
    for (seed, _) in seeds::SEEDS {
        let prefix = seeds::prefix(*seed);
        let walked = walk(None, prefix, 0, true);
        assert!(walked.refused.is_none(), "{seed:?}: {:?}", walked.refused);
    }
}
