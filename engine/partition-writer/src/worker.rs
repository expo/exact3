//! The partition's writer on its own named thread (LLP 1172.026.006 §9, "Native dispatch").
//!
//! The thread `exact.partition` builds the directory, launches the writer over it and the
//! catalog, and runs one unit at a time. The owner posts work without blocking; each
//! answer, with its capability, goes to the reply closure, which then wakes the owner
//! once for every answer the owner has not yet pumped. The owner delivers each on the
//! engine's thread.

use crate::{Answer, NotPosted, Partition, Posted, Refused, Step, Writer};
use exact_collection_api::Descriptor;
use exact_collection_door::{CollectionKind, CollectionWork};
use exact_store_api::{Epoch, Refusal, StoreDirectory};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

/// Consecutive idle slices that each report more owed before the thread rests.
const RESTLESS: usize = 16;

/// How long the thread rests, unless a post or a stop comes first.
const REST: Duration = Duration::from_millis(50);

/// What a launch needs, moved to the worker's thread: the writer's partition borrows it.
pub struct Start<F> {
    /// Builds the partition's directory on the worker's thread, so neither the directory
    /// nor its handles need be `Send`.
    pub directory: F,
    /// The partition's directory, absolute: a relative path is refused before the thread
    /// starts.
    pub path: PathBuf,
    pub schema: Descriptor<'static>,
    pub app_id: String,
    pub name: String,
}

/// What the worker reports through its reply closure.
#[derive(Debug)]
pub enum Report<C> {
    /// First, once: the launch's epoch, or why the store refused it, after which the
    /// worker has ended.
    Launched(Result<Epoch, Refused>),
    /// One posted item's answer, with its capability, in the order the worker ran them.
    Answered(Answer<C>),
}

/// The partition's one writer, running on the thread `exact.partition`.
///
/// Posted work waits in three slots, one a kind: open, edit and read. An open or an edit
/// posted while one of its kind is unanswered is given back [`Refused::Full`]; the door
/// opens once and releases the next edit only after the last one's answer is delivered,
/// so it never meets that. A read posted while another waits takes its place, and the
/// replaced read is answered at once, before anything the thread reports next; when the
/// thread has already taken the waiting read, it answers that read at its next take,
/// before the unit that take leads to. A read that is running is not replaced, and the
/// new one waits. So at most one open, one edit and two reads are unanswered, and a read
/// is never given back for want of room. Every accepted item is answered once, in the
/// order the thread ran them; a replaced read counts as run when it is replaced.
///
/// Admission opens when the launch has succeeded, under the lock that publishes the
/// `Launched(Ok)` report: a post the instant before the owner has read that report is
/// taken, and is answered after it, since reports are in order. Before a launch
/// succeeds, after one is refused and once the thread has ended for any reason, a post is
/// given back [`Refused::Ended`].
///
/// Each report goes to the reply closure under the worker's lock, on the worker's thread
/// or, for a replaced read, on the poster's; the reply closure and the wake must not
/// block or post. The wake rule a host is built against: at the start of a pump the host
/// clears its own "turn scheduled" mark, then calls [`Worker::pumped`], then drains the
/// reports to empty. A wake that arrives during the drain must schedule another turn,
/// even though one is running. A host that keeps its mark set until the turn ends strands
/// an answer: the wake for it came while the mark was set, and no other comes.
///
/// Dropping the worker ends the thread after the unit it is running and joins it: the
/// store's handle is released before `drop` returns. Accepted work not yet answered is
/// discarded. That relies on one rule: a worker is dropped only together with the engine
/// whose capabilities it holds, so no one waits for those answers. A worker whose handle
/// a host failure fenced answers every item recovery required; the process launches a
/// new worker to recover.
pub struct Worker<C> {
    inbox: Arc<Inbox<C>>,
    thread: Option<JoinHandle<()>>,
}

struct Inbox<C> {
    state: Mutex<State<C>>,
    changed: Condvar,
    /// Set when a report wakes the owner; cleared by [`Worker::pumped`].
    unpumped: AtomicBool,
    reply: Box<dyn Fn(Report<C>) + Send + Sync>,
    wake: Box<dyn Fn() + Send + Sync>,
}

/// One kind's place: free, posted and not yet taken by the thread, or taken and not yet
/// answered.
enum Slot<C> {
    Free,
    Posted(Posted<C>),
    Taken,
}

struct State<C> {
    open: Slot<C>,
    edit: Slot<C>,
    /// The read posted and not yet taken. One the thread took and has not run waits in
    /// the writer, which a newer one replaces when it is taken.
    read: Option<Posted<C>>,
    /// Whether posts are taken: from a successful launch until the thread ends.
    admitting: bool,
    stop: bool,
    #[cfg(test)]
    seed: crate::tests::Seed,
    /// The answers reported before each time the thread waited for a post.
    #[cfg(test)]
    parks: Vec<usize>,
    #[cfg(test)]
    answers: usize,
    /// How many times the thread rested.
    #[cfg(test)]
    rests: usize,
}

impl<C> State<C> {
    fn occupied(&self) -> bool {
        let waiting = |slot: &Slot<C>| matches!(slot, Slot::Posted(_));
        waiting(&self.open) || waiting(&self.edit) || self.read.is_some()
    }
}

/// How the thread waits before it takes what is posted.
#[derive(Clone, Copy)]
enum Wait {
    No,
    /// Until a post or a stop.
    Post,
    /// Until a post or a stop, or [`REST`].
    Rest,
}

impl<C: Send + 'static> Worker<C> {
    /// Start the thread, build the directory and launch the writer on it. The launch's
    /// result is the first report.
    pub fn start<D, F>(
        launch: Start<F>,
        reply: impl Fn(Report<C>) + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, Refused>
    where
        D: StoreDirectory,
        F: FnOnce() -> D + Send + 'static,
    {
        if !launch.path.is_absolute() {
            let why = format!("{} is not absolute", launch.path.display());
            return Err(Refused::Store(Refusal::HostFailure(why)));
        }
        let inbox = Arc::new(Inbox {
            state: Mutex::new(State {
                open: Slot::Free,
                edit: Slot::Free,
                read: None,
                admitting: false,
                stop: false,
                #[cfg(test)]
                seed: Default::default(),
                #[cfg(test)]
                parks: Vec::new(),
                #[cfg(test)]
                answers: 0,
                #[cfg(test)]
                rests: 0,
            }),
            changed: Condvar::new(),
            unpumped: AtomicBool::new(false),
            reply: Box::new(reply),
            wake: Box::new(wake),
        });
        let shared = inbox.clone();
        let spawned = std::thread::Builder::new()
            .name("exact.partition".into())
            .spawn(move || shared.run(launch));
        let thread = spawned.map_err(|e| Refused::Store(Refusal::HostFailure(e.to_string())))?;
        Ok(Self {
            inbox,
            thread: Some(thread),
        })
    }

    /// Take `work` into its kind's slot (see [`Worker`]) without waiting on the store:
    /// the call waits at most for one report's reply closure and wake, which run under
    /// the same lock. It is given back with the reason when the worker is not admitting,
    /// when an open or an edit of its kind is unanswered, or for a read of more than
    /// [`crate::READ_LIMIT`] rows.
    pub fn post(&self, work: Posted<C>) -> Result<(), NotPosted<C>> {
        let mut state = self.inbox.lock();
        let why = match crate::admissible(&work) {
            Err(why) => why,
            Ok(()) if !state.admitting => Refused::Ended,
            Ok(()) => {
                let Posted::Origin(CollectionWork { op, .. }) = &work;
                let slot = match op.kind() {
                    CollectionKind::Open => &mut state.open,
                    CollectionKind::Edit => &mut state.edit,
                    CollectionKind::Read => {
                        if let Some(Posted::Origin(replaced)) = state.read.replace(work) {
                            let answer = crate::retired(replaced);
                            self.inbox.report(&mut state, Report::Answered(answer));
                        }
                        self.inbox.changed.notify_all();
                        return Ok(());
                    }
                };
                if let Slot::Free = slot {
                    *slot = Slot::Posted(work);
                    self.inbox.changed.notify_all();
                    return Ok(());
                }
                Refused::Full
            }
        };
        Err(NotPosted { why, work })
    }

    /// The owner calls this at the start of each pump, before it drains the answers its
    /// reply closure queued: the next answer after it wakes the owner again.
    pub fn pumped(&self) {
        self.inbox.unpumped.store(false, Ordering::Release);
    }
}

impl<C> Drop for Worker<C> {
    fn drop(&mut self) {
        let mut state = self.inbox.lock();
        state.stop = true;
        state.admitting = false;
        let open = std::mem::replace(&mut state.open, Slot::Free);
        let edit = std::mem::replace(&mut state.edit, Slot::Free);
        let read = state.read.take();
        #[cfg(test)]
        let detach = state.seed == crate::tests::Seed::Detach;
        drop(state);
        // Their capabilities' drops run outside the lock.
        drop((open, edit, read));
        self.inbox.changed.notify_all();
        #[cfg(test)]
        if detach {
            return;
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Closes admission when the thread ends, however it ends, unwinding included.
struct Closing<'a, C>(&'a Inbox<C>);

impl<C> Drop for Closing<'_, C> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        #[cfg(test)]
        if state.seed == crate::tests::Seed::Unguarded {
            return;
        }
        state.admitting = false;
    }
}

impl<C> Inbox<C> {
    fn lock(&self) -> MutexGuard<'_, State<C>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hand `report` to the owner, and wake it unless a wake it has not pumped covers it.
    /// The caller holds the lock, so reports keep the order of the units they answer.
    fn report(&self, state: &mut State<C>, report: Report<C>) {
        #[cfg(test)]
        {
            state.answers += usize::from(matches!(report, Report::Answered(_)));
        }
        #[cfg(not(test))]
        let _ = state;
        (self.reply)(report);
        if !self.unpumped.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }

    /// The thread: build the directory, launch, then take, step and report until the
    /// worker is dropped.
    fn run<D: StoreDirectory, F: FnOnce() -> D>(&self, launch: Start<F>) {
        let _closing = Closing(self);
        let Start {
            directory,
            path,
            schema,
            app_id,
            name,
        } = launch;
        let partition = Partition {
            schema: &schema,
            app_id: &app_id,
            name: &name,
        };
        let launched = Writer::launch(directory(), &path, partition);
        let mut state = self.lock();
        let mut writer = match launched {
            Ok(writer) => writer,
            Err(why) => return self.report(&mut state, Report::Launched(Err(why))),
        };
        state.admitting = true;
        self.report(&mut state, Report::Launched(Ok(writer.epoch())));
        drop(state);
        let (mut wait, mut owed) = (Wait::No, 0);
        while self.take(wait, &mut writer) {
            let step = writer.step();
            // An idle slice that reports more owed without progress (another process
            // holding a read on the SQLite file) would spin: the store contract has no
            // answer for "owed, call later" yet, so after RESTLESS of them the thread
            // rests before the next.
            owed = if let Step::Owed = step { owed + 1 } else { 0 };
            wait = match step {
                Step::Answered(answer) => {
                    self.answered(answer);
                    Wait::No
                }
                Step::Ran => Wait::No,
                #[cfg(test)]
                Step::Owed if self.lock().seed == crate::tests::Seed::BlockOwed => Wait::Post,
                #[cfg(test)]
                Step::Owed if self.lock().seed == crate::tests::Seed::Restless => Wait::No,
                Step::Owed if owed == RESTLESS => {
                    owed = 0;
                    Wait::Rest
                }
                Step::Owed => Wait::No,
                Step::Idle => Wait::Post,
            };
        }
    }

    /// Hand what is posted to `writer`, first waiting as `wait` says. A read that
    /// replaces one waiting in the writer has the replaced one answered first. False once
    /// the worker is dropped.
    fn take<D: StoreDirectory>(&self, wait: Wait, writer: &mut Writer<'_, D, C>) -> bool {
        let mut state = self.lock();
        let idle = |s: &mut State<C>| !s.occupied() && !s.stop;
        state = match wait {
            Wait::No => state,
            Wait::Post => {
                #[cfg(test)]
                {
                    let answers = state.answers;
                    state.parks.push(answers);
                    self.changed.notify_all();
                }
                self.changed
                    .wait_while(state, idle)
                    .unwrap_or_else(PoisonError::into_inner)
            }
            Wait::Rest => {
                #[cfg(test)]
                {
                    state.rests += 1;
                }
                self.changed
                    .wait_timeout_while(state, REST, idle)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
        };
        let State { open, edit, .. } = &mut *state;
        for slot in [open, edit] {
            match std::mem::replace(slot, Slot::Taken) {
                Slot::Posted(work) => {
                    let taken = writer.post(work);
                    assert!(taken.is_ok(), "the writer's slot of this kind is free");
                }
                Slot::Taken => {}
                Slot::Free => *slot = Slot::Free,
            }
        }
        if let Some(read) = state.read.take() {
            if let Ok(Some(replaced)) = writer.post(read) {
                self.report(&mut state, Report::Answered(replaced));
            }
        }
        !state.stop
    }

    /// Free the answered item's slot and report the answer, under one lock, so a post
    /// after the report is taken.
    fn answered(&self, answer: Answer<C>) {
        let mut state = self.lock();
        let Answer::Origin { reply, .. } = &answer;
        match reply.kind() {
            CollectionKind::Open => state.open = Slot::Free,
            CollectionKind::Edit => state.edit = Slot::Free,
            CollectionKind::Read => {}
        }
        self.report(&mut state, Report::Answered(answer));
    }
}

#[cfg(test)]
#[path = "worker_probe_tests.rs"]
mod probe;
