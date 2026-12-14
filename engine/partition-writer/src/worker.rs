//! The partition's writer on its own named thread (LLP 1172.026.006 §9, "Native dispatch").
//!
//! The thread `exact.partition` builds the directory, launches the writer over it and the
//! catalog, and runs one unit at a time. The owner posts work without blocking; each
//! answer, with its capability, goes to the reply closure, which then wakes the owner
//! once for every answer the owner has not yet pumped. The owner delivers each on the
//! engine's thread.

use crate::{Answer, OriginLinks, Partition, PostRefused, Posted, Refused, Step, Writer};
use exact_collection_api::Descriptor;
use exact_collection_door::{CollectionKind, CollectionOp};
use exact_store_api::{Epoch, Refusal, StoreDirectory};
use std::marker::PhantomData;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

/// Consecutive steps that report more owed before the thread rests.
const RESTLESS: usize = 16;

/// How long the thread rests, unless it can take a post or is stopped first.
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
    /// The entries selected for this partition's origin, if it projects an order.
    pub origin_links: OriginLinks,
    pub app_id: String,
    pub name: String,
}

/// The kinds of work a worker can hold. Reads replace and requests coalesce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    Open,
    Edit,
    Read,
    Install,
    Dismiss,
    Request,
}

const SLOT_COUNT: usize = SlotKind::Request as usize + 1;

impl SlotKind {
    /// Validate a collection operation and identify its slot.
    pub fn collection(op: &CollectionOp) -> Result<Self, Refused> {
        match op {
            // A paged collection's pages go to its paged writer, never a flat one.
            CollectionOp::CommitPage(_) => Err(Refused::MigrationRequired),
            CollectionOp::Read { limit, .. } if *limit > crate::READ_LIMIT => {
                Err(Refused::ReadLimit(*limit))
            }
            _ => Ok(op.kind().into()),
        }
    }
}

impl From<CollectionKind> for SlotKind {
    fn from(kind: CollectionKind) -> Self {
        match kind {
            CollectionKind::Open => Self::Open,
            CollectionKind::Edit | CollectionKind::Replace | CollectionKind::Page => Self::Edit,
            CollectionKind::Read => Self::Read,
        }
    }
}

/// Owned work and reports that can cross the worker's thread boundary.
pub trait ServedWork: Send + 'static {
    type Answer: Send + 'static;
    type LaunchError: Send + 'static;

    /// Validate the work and select its slot before admission.
    fn kind(&self) -> Result<SlotKind, Refused>;

    /// Answer a read superseded in the worker's inbox.
    fn replace_read(self) -> Self::Answer;

    /// Identify the slot freed by this answer.
    fn answered(answer: &Self::Answer) -> SlotKind;
}

/// What the worker reports through its reply closure.
#[derive(Debug)]
pub enum ServedReport<A, E> {
    /// First, once: the launch's epoch, or the refusal that ended the thread.
    Launched(Result<Epoch, E>),
    /// One posted item's answer, in the order the worker ran it.
    Answered(A),
}

/// What the device-only worker reports through its reply closure.
#[derive(Debug)]
pub enum Report<C> {
    /// First, once: the launch's epoch, or the refusal that ended the thread.
    Launched(Result<Epoch, Refused>),
    /// An answer with its capability, in the order the worker ran it.
    Answered(Answer<C>),
}

/// The result of one served unit.
#[derive(Debug, PartialEq)]
pub enum Served<A> {
    Answered(A),
    /// A store call ran. Step again.
    Ran,
    /// A store call ran and more is owed. Rest after sixteen consecutive owed steps.
    Owed,
    /// The store refused for now. Rest, then retry the waiting unit.
    Waiting,
    /// Wait for a post.
    Idle,
}

/// A writer built and used only on the worker's thread. It may borrow its launch data.
/// Only the work and answers cross threads. No step returns `Ran` or `Owed` without
/// a store call. A transport sends request bytes from the owner, off this thread.
pub trait Serve {
    type Work: ServedWork;

    fn epoch(&self) -> Epoch;
    /// Whether a waiting open is offered before work posted ahead of it. The partition's
    /// writer admits a replace by the open posted before it, so it takes the open first; a
    /// writer that answers in posting order (LLP 1203.000 §6.1) leaves this false.
    const OPEN_FIRST: bool = false;
    /// Whether this kind can be handed to the writer before its next step.
    fn accepts(&self, kind: SlotKind) -> bool;
    /// Take admitted work. Return the answer of a read it replaced, if any.
    fn post(&mut self, work: Self::Work) -> Option<<Self::Work as ServedWork>::Answer>;
    fn step(&mut self) -> Served<<Self::Work as ServedWork>::Answer>;
    /// Work taken from the inbox and still awaiting an answer.
    fn unanswered(&self) -> usize;
    /// Close the store on its owning thread.
    fn close(self) -> Result<(), Refused>;
}

/// The thread's entry into the worker loop. The launch builds borrowed data before
/// handing its writer (or its launch refusal) here.
pub struct Run<'a, W: ServedWork, F, N> {
    inbox: &'a Inbox<W>,
    callbacks: &'a (F, N),
}

impl<W: ServedWork, F, N> Run<'_, W, F, N>
where
    F: Fn(Message<W>) -> Result<(), Message<W>>,
    N: Fn(),
{
    pub fn serve(self, launched: Result<impl Serve<Work = W>, W::LaunchError>) {
        self.inbox.run(launched, self.callbacks);
    }
}

/// The partition's one writer, running on the thread `exact.partition`.
///
/// Origin work waits in three slots, one a kind: open, edit and read. An open or an edit
/// posted while one of its kind is unanswered is given back [`Refused::Full`]; the door
/// opens once and releases the next edit only after the last one's answer is delivered,
/// so it never meets that. A read posted while another waits takes its place, and the
/// replaced read is answered at once, before anything the thread reports next; when the
/// thread has already taken the waiting read, it answers that read at its next take,
/// before the unit that take leads to. A read that is running is not replaced, and the
/// new one waits. So at most one open, one edit and two reads are unanswered, and a read
/// is never given back for want of room. Every accepted item is answered once, in the
/// order the thread ran them; a replaced read counts as run when it is replaced.
/// Served writers can also use one install, one dismissal and one request slot.
/// The thread offers waiting slots in posting order, for this writer a waiting open ahead
/// of them, and the writer decides which it can take before its next step.
/// Installs and dismissals are given back full while their kind is unanswered.
/// Another request due coalesces with the outstanding demand.
/// The thread rests after sixteen consecutive owed steps, until it can take a post,
/// it is stopped or a short wait elapses.
///
/// Admission opens when the launch has succeeded, under the lock that publishes the
/// `Launched(Ok)` report: a post the instant before the owner has read that report is
/// taken, and is answered after it, since reports are in order. Before a launch
/// succeeds, after one is refused and once the thread has ended for any reason, a post is
/// given back [`Refused::Ended`].
///
/// Each report goes to the reply closure under the worker's lock, on the worker's thread
/// or, for a replaced read, on the poster's; the reply closure and the wake must not
/// block or post. A report the reply closure gives back is dropped after releasing the
/// lock. At the start of a pump the host clears its own "turn scheduled" mark, then calls
/// [`Worker::pumped`], then drains the
/// reports to empty. A wake that arrives during the drain must schedule another turn,
/// even though one is running. A host that keeps its mark set until the turn ends strands
/// an answer: the wake for it came while the mark was set, and no other comes.
///
/// Dropping the attached worker on its owner's thread joins it after the running unit:
/// the store's handle is released before `drop` returns. Accepted work not yet answered is
/// discarded. That relies on one rule: a worker is dropped only together with the engine
/// whose capabilities it holds, so no one waits for those answers. A worker whose handle
/// a host failure fenced answers every item recovery required; the process launches a
/// new worker to recover.
pub struct Worker<C, W = Posted<C>> {
    inbox: Arc<Inbox<W>>,
    thread: Option<JoinHandle<()>>,
    poster: Box<Poster<W>>,
    /// Validates work and names its slot: [`ServedWork::kind`], or the paged writer's,
    /// which also takes a page.
    pub(crate) admit: fn(&W) -> Result<SlotKind, Refused>,
    marker: PhantomData<fn(C)>,
}

struct Inbox<W> {
    state: Mutex<Slots<W>>,
    changed: Condvar,
    /// One wake per outstanding burst of reports, suppressed after an async close request.
    wake: AtomicU8,
}

const READY: u8 = 0;
const UNPUMPED: u8 = 1;
const SUPPRESSED: u8 = 2;

type Message<W> = ServedReport<<W as ServedWork>::Answer, <W as ServedWork>::LaunchError>;
type CloseCallback = Box<dyn FnOnce(Result<usize, Refused>) + Send>;

// Close observers and terminal wakes can run while the worker is unwinding.
// External callback isolation applies under panic = "unwind". With panic = "abort"
// callbacks must return normally. Exact's callbacks tolerate a dropped receiver.
fn isolate_callback(callback: impl FnOnce()) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(callback)) {
        if let Err(during_drop) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
            // Dropping another payload here could start an unbounded chain of panics.
            std::mem::forget(during_drop);
        }
    }
}

#[derive(Default)]
enum Close {
    #[default]
    Idle,
    Blocking,
    Notify(Box<Notification>),
    Answered(Result<usize, Refused>),
}

struct Notification {
    waiting: usize,
    callback: CloseCallback,
    result: Result<usize, Refused>,
}

// The owner has a legacy concrete Worker<C> type. Only its immediate read replacement
// callback erases the closure type; the worker's thread uses the original closures.
type Poster<W> = dyn Fn(&Inbox<W>, MutexGuard<'_, Slots<W>>, W) + Send + Sync;

/// One kind's place: free, posted and not yet taken by the thread, or taken and not yet
/// answered. A read releases the slot when it is taken, so a newer demand can wait.
enum Slot<W> {
    Free,
    Posted(W),
    Taken,
}

struct Slots<W> {
    slots: [Slot<W>; SLOT_COUNT],
    /// Posted kinds in order, followed by empty entries.
    waiting: [Option<SlotKind>; SLOT_COUNT],
    /// Whether posts are taken: from a successful launch until the thread ends.
    admitting: bool,
    stop: bool,
    close: Close,
    /// The thread has ended and released the store's handle.
    ended: bool,
    /// Close callers waiting to be told the lease has been released.
    close_observers: Option<Box<Vec<CloseCallback>>>,
    #[cfg(test)]
    close_waiters: usize,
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

impl<W> Slots<W> {
    fn occupied(&self) -> bool {
        self.waiting[0].is_some()
    }

    /// The kind the thread offers the writer next: the earliest posted, or with
    /// `open_first` ([`Serve::OPEN_FIRST`]) a waiting open ahead of it.
    fn next(&self, open_first: bool) -> Option<SlotKind> {
        let open = Some(SlotKind::Open);
        if open_first && self.waiting.contains(&open) {
            open
        } else {
            self.waiting[0]
        }
    }

    fn slot(&mut self, kind: SlotKind) -> &mut Slot<W> {
        &mut self.slots[kind as usize]
    }

    fn place(&mut self, kind: SlotKind, work: W) -> Slot<W> {
        let previous = self.replace_slot(kind, Slot::Posted(work));
        let place = self
            .waiting
            .iter_mut()
            .find(|entry| entry.is_none())
            .expect("one waiting place per kind");
        *place = Some(kind);
        previous
    }

    fn replace_slot(&mut self, kind: SlotKind, slot: Slot<W>) -> Slot<W> {
        let previous = std::mem::replace(self.slot(kind), slot);
        if matches!(previous, Slot::Posted(_)) {
            let index = self
                .waiting
                .iter()
                .position(|entry| *entry == Some(kind))
                .expect("a posted kind is waiting");
            self.waiting.copy_within(index + 1.., index);
            self.waiting[SLOT_COUNT - 1] = None;
        }
        previous
    }

    /// Stop admission and take the inbox's waiting work.
    fn stop(&mut self) -> ([Slot<W>; SLOT_COUNT], [Option<SlotKind>; SLOT_COUNT]) {
        self.stop = true;
        self.admitting = false;
        let slots = std::mem::replace(&mut self.slots, std::array::from_fn(|_| Slot::Free));
        let waiting = std::mem::replace(&mut self.waiting, [None; SLOT_COUNT]);
        (slots, waiting)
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
        Self::start_reporting(
            launch,
            move |report| {
                reply(report);
                Ok(())
            },
            wake,
        )
    }

    /// Start a worker whose reply closure gives back a report it could not deliver.
    pub fn start_reporting<D, F>(
        launch: Start<F>,
        reply: impl Fn(Report<C>) -> Result<(), Report<C>> + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, Refused>
    where
        D: StoreDirectory,
        F: FnOnce() -> D + Send + 'static,
    {
        let Start {
            directory,
            path,
            schema,
            origin_links,
            app_id,
            name,
        } = launch;
        Self::start_serving(
            path,
            move |path, run| {
                let partition = Partition {
                    schema: &schema,
                    app_id: &app_id,
                    name: &name,
                    origin_links,
                };
                run.serve(Writer::launch(directory(), path, partition));
            },
            reporting(reply),
            wake,
        )
    }
}

/// The device reply closure as the served worker calls it.
pub(crate) fn reporting<C: Send + 'static>(
    reply: impl Fn(Report<C>) -> Result<(), Report<C>> + Send + Sync + 'static,
) -> impl Fn(Message<Posted<C>>) -> Result<(), Message<Posted<C>>> + Send + Sync + 'static {
    move |report| {
        reply(match report {
            ServedReport::Launched(outcome) => Report::Launched(outcome),
            ServedReport::Answered(answer) => Report::Answered(answer),
        })
        .map_err(|report| match report {
            Report::Launched(outcome) => ServedReport::Launched(outcome),
            Report::Answered(answer) => ServedReport::Answered(answer),
        })
    }
}

impl<C, W: ServedWork> Worker<C, W> {
    /// Start a writer built inside the launch closure on the worker's thread.
    /// The closure calls [`Run::serve`] with the launch outcome. The reply closure
    /// gives back a report it could not deliver.
    pub fn start_serving<F, N>(
        path: PathBuf,
        launch: impl FnOnce(&Path, Run<'_, W, F, N>) + Send + 'static,
        reply: F,
        wake: N,
    ) -> Result<Self, Refused>
    where
        F: Fn(Message<W>) -> Result<(), Message<W>> + Send + Sync + 'static,
        N: Fn() + Send + Sync + 'static,
    {
        if !path.is_absolute() {
            let why = format!("{} is not absolute", path.display());
            return Err(Refused::Store(Refusal::HostFailure(why)));
        }
        let inbox = Arc::new(Inbox {
            state: Mutex::new(Slots {
                slots: std::array::from_fn(|_| Slot::Free),
                waiting: [None; SLOT_COUNT],
                admitting: false,
                stop: false,
                close: Close::Idle,
                ended: false,
                close_observers: None,
                #[cfg(test)]
                close_waiters: 0,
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
            wake: AtomicU8::new(READY),
        });
        let callbacks = Arc::new((reply, wake));
        let shared = inbox.clone();
        let owner = callbacks.clone();
        let spawned = std::thread::Builder::new()
            .name("exact.partition".into())
            .spawn(move || {
                let _closing = Closing(&shared, &callbacks.1);
                launch(
                    &path,
                    Run {
                        inbox: &shared,
                        callbacks: &callbacks,
                    },
                );
            });
        let thread = spawned.map_err(|e| Refused::Store(Refusal::HostFailure(e.to_string())))?;
        Ok(Self {
            inbox,
            thread: Some(thread),
            poster: Box::new(move |inbox, state, read: W| {
                inbox.report(state, ServedReport::Answered(read.replace_read()), &owner);
            }),
            admit: W::kind,
            marker: PhantomData,
        })
    }

    /// Take `work` into its kind's slot without waiting on the store. It is given
    /// back with the reason if it is invalid, admission is closed or its slot is full.
    pub fn post(&self, work: W) -> Result<(), PostRefused<W>> {
        let mut state = self.inbox.lock();
        let why = match (self.admit)(&work) {
            Err(why) => why,
            Ok(_) if !state.admitting => Refused::Ended,
            Ok(kind) => match (kind, state.slot(kind)) {
                (_, Slot::Free) => {
                    state.place(kind, work);
                    self.inbox.changed.notify_all();
                    return Ok(());
                }
                (SlotKind::Read, _) => {
                    if let Slot::Posted(replaced) = state.place(kind, work) {
                        (self.poster)(&self.inbox, state, replaced);
                    }
                    self.inbox.changed.notify_all();
                    return Ok(());
                }
                (SlotKind::Request, _) => return Ok(()),
                _ => Refused::Full,
            },
        };
        Err(PostRefused { why, work })
    }
}

impl<C, W> Worker<C, W> {
    /// The owner calls this at the start of each pump, before it drains the answers its
    /// reply closure queued: the next answer after it wakes the owner again.
    pub fn pumped(&self) {
        let _ =
            self.inbox
                .wake
                .compare_exchange(UNPUMPED, READY, Ordering::Release, Ordering::Relaxed);
    }

    /// Whether the worker has released its handle, including after an unwind.
    pub fn worker_ended(&self) -> bool {
        self.inbox.lock().ended
    }

    /// The orderly close: the thread ends after the unit it is running, which is answered,
    /// then closes the store's handle on its own thread and releases it, whatever the close
    /// answers. The answer is the close's: on success, the accepted items it discarded
    /// unanswered, zero when every one was answered first (a discarded edit never
    /// committed); the store's refusal as [`Refused::Store`], a fenced writer's
    /// [`Refused::Origin`], or [`Refused::Ended`] when the thread had already ended
    /// without closing (its launch refused, a panic, or a close before). It waits for the
    /// thread as a drop does, so a store call that never returns holds it.
    pub fn close(&self) -> Result<usize, Refused> {
        let mut state = self.inbox.lock();
        if state.ended {
            return Err(Refused::Ended);
        }
        if !matches!(state.close, Close::Idle) {
            drop(self.inbox.wait_ended(state));
            return Err(Refused::Ended);
        }
        state.close = Close::Blocking;
        let (slots, waiting) = state.stop();
        #[cfg(test)]
        let counted = state.seed != crate::tests::Seed::Uncounted;
        drop(state);
        // Their capabilities' drops run outside the lock.
        drop(slots);
        let waiting = waiting.into_iter().flatten().count();
        #[cfg(test)]
        let waiting = waiting * usize::from(counted);
        self.inbox.changed.notify_all();
        let mut state = self.inbox.wait_ended(self.inbox.lock());
        match std::mem::take(&mut state.close) {
            Close::Answered(result) => result.map(|held| held + waiting),
            _ => Err(Refused::Ended),
        }
    }

    /// Ask for an orderly close without waiting for the store or joining the worker.
    /// The callback runs after the writer and its lease are released, outside the inbox
    /// lock. It replaces the wake for reports still being queued. A later caller gets
    /// `Refused::Ended` after the same lease release.
    pub fn begin_close(&self, on_closed: impl FnOnce(Result<usize, Refused>) + Send + 'static) {
        let mut state = self.inbox.lock();
        if state.ended {
            drop(state);
            isolate_callback(|| on_closed(Err(Refused::Ended)));
            return;
        }
        if !matches!(state.close, Close::Idle) {
            let observers = state.close_observers.get_or_insert_with(Default::default);
            observers.push(Box::new(on_closed));
            return;
        }
        let (slots, waiting) = state.stop();
        state.close = Close::Notify(Box::new(Notification {
            waiting: waiting.into_iter().flatten().count(),
            callback: Box::new(on_closed),
            result: Err(Refused::Ended),
        }));
        self.inbox.wake.store(SUPPRESSED, Ordering::Release);
        drop(state);
        self.inbox.changed.notify_all();
        drop(slots);
    }

    /// The orderly close for an owner that may not wait: as [`Worker::close`], the thread
    /// finishes the unit it is running, discards what is queued, closes the store's handle
    /// on its own thread and ends; this returns at once, without the close's answer, and
    /// the thread is not joined. It makes no thread.
    pub fn close_and_detach(mut self) {
        self.detach_on_drop();
    }

    /// When dropped, request an orderly close and leave the thread to finish by itself.
    /// Admission stays open until close or drop.
    pub fn detach_on_drop(&mut self) {
        drop(self.thread.take());
    }
}

impl<C, W> Drop for Worker<C, W> {
    fn drop(&mut self) {
        let mut state = self.inbox.lock();
        if self.thread.is_none() && !state.ended && matches!(state.close, Close::Idle) {
            state.close = Close::Blocking;
        }
        let waiting = state.stop();
        #[cfg(test)]
        let detach = state.seed == crate::tests::Seed::Detach;
        drop(state);
        // Their capabilities' drops run outside the lock.
        drop(waiting);
        self.inbox.changed.notify_all();
        #[cfg(test)]
        if detach {
            return;
        }
        if let Some(thread) = self.thread.take() {
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}

/// Closes admission when the thread ends, however it ends, unwinding included.
struct Closing<'a, W, N: Fn()>(&'a Inbox<W>, &'a N);

impl<W, N: Fn()> Drop for Closing<'_, W, N> {
    fn drop(&mut self) {
        // The launch has returned or unwound, so it no longer holds the writer or lease.
        let mut state = self.0.lock();
        state.ended = true;
        self.0.changed.notify_all();
        #[cfg(test)]
        if state.seed == crate::tests::Seed::Unguarded {
            return;
        }
        let terminal_wake = std::mem::replace(&mut state.admitting, false);
        let notification = match &mut state.close {
            Close::Notify(_) => {
                let Close::Notify(note) = std::mem::take(&mut state.close) else {
                    unreachable!("the close has a notification")
                };
                Some(note)
            }
            _ => None,
        };
        let observers = state.close_observers.take();
        drop(state);
        if let Some(note) = notification {
            isolate_callback(|| (note.callback)(note.result.map(|held| held + note.waiting)));
        } else if terminal_wake {
            isolate_callback(|| self.0.notify(self.1));
        }
        if let Some(observers) = observers {
            for observer in *observers {
                isolate_callback(|| observer(Err(Refused::Ended)));
            }
        }
    }
}

impl<W> Inbox<W> {
    fn lock(&self) -> MutexGuard<'_, Slots<W>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_ended<'a>(&self, state: MutexGuard<'a, Slots<W>>) -> MutexGuard<'a, Slots<W>> {
        #[cfg(test)]
        let state = {
            let mut state = state;
            state.close_waiters += 1;
            self.changed.notify_all();
            state
        };
        let state = self
            .changed
            .wait_while(state, |state| !state.ended)
            .unwrap_or_else(PoisonError::into_inner);
        #[cfg(test)]
        let state = {
            let mut state = state;
            state.close_waiters -= 1;
            state
        };
        state
    }

    fn notify(&self, wake: &impl Fn()) {
        if self
            .wake
            .compare_exchange(READY, UNPUMPED, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            wake();
        }
    }
}

impl<W: ServedWork> Inbox<W> {
    /// Deliver in order under the lock. A rejected report is released after the lock.
    fn report(
        &self,
        mut state: MutexGuard<'_, Slots<W>>,
        report: Message<W>,
        (reply, wake): &(impl Fn(Message<W>) -> Result<(), Message<W>>, impl Fn()),
    ) {
        #[cfg(test)]
        {
            state.answers += usize::from(matches!(report, ServedReport::Answered(_)));
        }
        #[cfg(not(test))]
        let _ = &mut state;
        let rejected = reply(report).err();
        if rejected.is_none() {
            self.notify(wake);
        }
        drop(state);
        drop(rejected);
    }

    fn run(
        &self,
        launched: Result<impl Serve<Work = W>, W::LaunchError>,
        callbacks: &(impl Fn(Message<W>) -> Result<(), Message<W>>, impl Fn()),
    ) {
        let mut state = self.lock();
        let mut writer = match launched {
            Ok(writer) => writer,
            Err(why) => return self.report(state, ServedReport::Launched(Err(why)), callbacks),
        };
        // A close asked during the launch keeps admission closed.
        state.admitting = !state.stop;
        self.report(state, ServedReport::Launched(Ok(writer.epoch())), callbacks);
        let (mut wait, mut owed) = (Wait::No, 0);
        while self.take(wait, &mut writer, callbacks) {
            let step = writer.step();
            // A store may keep reporting work owed without making progress. Rest
            // after RESTLESS of those units before trying again.
            owed = if let Served::Owed = step { owed + 1 } else { 0 };
            wait = match step {
                Served::Answered(answer) => {
                    self.answered(answer, callbacks);
                    Wait::No
                }
                Served::Ran => Wait::No,
                #[cfg(test)]
                Served::Waiting if self.lock().seed == crate::tests::Seed::BlockOwed => Wait::Post,
                Served::Waiting => Wait::Rest,
                #[cfg(test)]
                Served::Owed if self.lock().seed == crate::tests::Seed::BlockOwed => Wait::Post,
                #[cfg(test)]
                Served::Owed if self.lock().seed == crate::tests::Seed::Restless => Wait::No,
                Served::Owed if owed == RESTLESS => {
                    owed = 0;
                    Wait::Rest
                }
                Served::Owed => Wait::No,
                Served::Idle => Wait::Post,
            };
        }
        // After the last unit: an orderly close closes the handle here, on its owner's
        // thread; a drop without a close leaves the handle to drop with the writer.
        if !matches!(self.lock().close, Close::Idle) {
            let held = writer.unanswered();
            #[cfg(test)]
            let skip = self.lock().seed == crate::tests::Seed::NoClose;
            #[cfg(not(test))]
            let skip = false;
            let result = if skip {
                Ok(held)
            } else {
                writer.close().map(|()| held)
            };
            let mut state = self.lock();
            match &mut state.close {
                Close::Notify(note) => note.result = result,
                _ => state.close = Close::Answered(result),
            }
        }
    }

    /// Hand what is posted to `writer`, first waiting as `wait` says. A read that
    /// replaces one waiting in the writer has it answered after the handover and before
    /// the next step. False once the worker is dropped.
    fn take<S: Serve<Work = W>>(
        &self,
        wait: Wait,
        writer: &mut S,
        callbacks: &(impl Fn(Message<W>) -> Result<(), Message<W>>, impl Fn()),
    ) -> bool {
        let first = S::OPEN_FIRST;
        let mut state = self.lock();
        let idle = |s: &mut Slots<W>| !s.occupied() && !s.stop;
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
                let resting = |s: &mut Slots<W>| {
                    !s.stop && !s.next(first).is_some_and(|kind| writer.accepts(kind))
                };
                self.changed
                    .wait_timeout_while(state, REST, resting)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
        };
        if state.stop {
            return false;
        }
        let mut replaced = None;
        while let Some(kind) = state.next(first) {
            if !writer.accepts(kind) {
                break;
            }
            let taken = if kind == SlotKind::Read {
                Slot::Free
            } else {
                Slot::Taken
            };
            let Slot::Posted(work) = state.replace_slot(kind, taken) else {
                unreachable!("only posted slots are taken");
            };
            if let Some(answer) = writer.post(work) {
                debug_assert!(replaced.is_none(), "only one read can be replaced per take");
                replaced = Some(answer);
            }
        }
        if let Some(answer) = replaced {
            self.report(state, ServedReport::Answered(answer), callbacks);
        }
        true
    }

    /// Free the answered item's slot and report the answer, under one lock, so a post
    /// after the report is taken.
    fn answered(
        &self,
        answer: W::Answer,
        callbacks: &(impl Fn(Message<W>) -> Result<(), Message<W>>, impl Fn()),
    ) {
        let mut state = self.lock();
        let kind = W::answered(&answer);
        if kind != SlotKind::Read {
            state.replace_slot(kind, Slot::Free);
        }
        self.report(state, ServedReport::Answered(answer), callbacks);
    }
}

impl<C: Send + 'static> ServedWork for Posted<C> {
    type Answer = Answer<C>;
    type LaunchError = Refused;

    fn kind(&self) -> Result<SlotKind, Refused> {
        let Posted::Origin(work) = self;
        SlotKind::collection(&work.op)
    }

    fn replace_read(self) -> Self::Answer {
        let Posted::Origin(work) = self;
        crate::retired(work)
    }

    fn answered(answer: &Self::Answer) -> SlotKind {
        let Answer::Origin { reply, .. } = answer;
        reply.kind().into()
    }
}

impl<D: StoreDirectory, C: Send + 'static> Serve for Writer<'_, D, C> {
    type Work = Posted<C>;

    const OPEN_FIRST: bool = true;

    fn epoch(&self) -> Epoch {
        self.epoch()
    }

    fn accepts(&self, _kind: SlotKind) -> bool {
        true
    }

    fn post(&mut self, work: Self::Work) -> Option<Answer<C>> {
        match self.post(work) {
            Ok(replaced) => replaced,
            Err(_) => panic!("the writer's slot of this kind is free"),
        }
    }

    fn step(&mut self) -> Served<Answer<C>> {
        match self.settled_step() {
            Step::Answered(answer) => Served::Answered(answer),
            Step::Ran => Served::Ran,
            Step::Owed => Served::Owed,
            Step::Waiting => Served::Waiting,
            Step::Idle => Served::Idle,
        }
    }

    fn unanswered(&self) -> usize {
        self.unanswered()
    }

    fn close(self) -> Result<(), Refused> {
        self.close()
    }
}

#[cfg(test)]
#[path = "worker_probe_tests.rs"]
mod probe;
