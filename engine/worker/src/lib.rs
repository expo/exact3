//! A bounded host handle; only `sync` and `turns` wait for engine execution.
#![forbid(unsafe_code)]
use exact_engine_api::*;
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::sync::{mpsc, Arc, Condvar, Mutex};
/// The sequence returned by an accepted enqueue, scoped to this worker.
pub type Sequence = u64;
/// A posted call's result, or the terminal report after stop or panic.
#[derive(Debug)]
pub enum Notification {
    Verdict {
        sequence: Sequence,
        verdict: Verdict,
    },
    Opened {
        sequence: Sequence,
        result: Result<String, Refusal>,
    },
    /// Includes the call interrupted by a panic, if any. Keep a mailbox to read after drop.
    Stopped {
        unrun: Vec<Sequence>,
        panicked: bool,
    },
}
/// One atomic mailbox drain. A revision remains in flight until explicitly settled.
pub struct Published<C> {
    pub revision: Result<Option<Revision>, String>,
    pub work: Vec<Work<C>>,
    pub cancelled: Vec<Ticket>,
    pub notifications: Vec<Notification>,
}
impl<C> Default for Published<C> {
    fn default() -> Self {
        Self {
            revision: Ok(None),
            work: vec![],
            cancelled: vec![],
            notifications: vec![],
        }
    }
}
enum Call<C> {
    Post(Event, Option<Arrival>),
    Deliver(C, Reply),
    Resize(Viewport),
    Acknowledge(Acknowledgement),
    Refuse(Acknowledgement),
    Open(String),
    Sync(Question, mpsc::Sender<Result<Answered, Verdict>>),
    Turns(u64, mpsc::Sender<Vec<Turn>>),
}
struct State<C> {
    queue: VecDeque<(Sequence, Call<C>)>,
    capacity: usize,
    next: Sequence,
    active: Option<Sequence>,
    stopping: bool,
    notified: bool,
    pending_revision: bool,
    url: Option<String>,
    published: Published<C>,
    #[cfg(test)]
    seed: tests::Seed,
}
struct Shared<C> {
    state: Mutex<State<C>>,
    ready: Condvar,
}
/// Cloneable publication access, independent of the handle's lifetime.
/// Locks protect transfers only; engine calls and the wake never hold them.
pub struct Mailbox<C> {
    shared: Arc<Shared<C>>,
}
impl<C> Clone for Mailbox<C> {
    fn clone(&self) -> Self {
        Self {
            shared: self.shared.clone(),
        }
    }
}
impl<C> Mailbox<C> {
    /// Drain all availability and rearm the coalesced wake atomically.
    pub fn drain(&self) -> Published<C> {
        let mut s = self.shared.state.lock().unwrap();
        s.notified = false;
        #[cfg(test)]
        tests::after_drain(&mut s);
        let occupied = !matches!(s.published.revision, Ok(None));
        let published = std::mem::take(&mut s.published);
        if occupied && s.pending_revision && s.queue.is_empty() {
            self.shared.ready.notify_one();
        }
        published
    }
    /// Last canonical URL; `None` means construction has not published yet.
    pub fn url(&self) -> Option<String> {
        self.shared.state.lock().unwrap().url.clone()
    }
    /// Taking individual fields does not rearm the wake: finish each host turn with `drain`.
    pub fn take_revision(&self) -> Result<Option<Revision>, String> {
        let mut s = self.shared.state.lock().unwrap();
        let revision = std::mem::replace(&mut s.published.revision, Ok(None));
        if !matches!(revision, Ok(None)) && s.pending_revision && s.queue.is_empty() {
            self.shared.ready.notify_one();
        }
        revision
    }
    pub fn take_work(&self) -> Vec<Work<C>> {
        std::mem::take(&mut self.shared.state.lock().unwrap().published.work)
    }
    pub fn take_cancelled(&self) -> Vec<Ticket> {
        std::mem::take(&mut self.shared.state.lock().unwrap().published.cancelled)
    }
}
/// One engine and platform, constructed and destroyed on one owned thread.
/// Nothing that does not construct a worker links its scheduling code.
pub struct Worker<E: Engine> {
    mailbox: Mailbox<E::Capability>,
    engine: PhantomData<fn() -> E>,
    sample: Option<Box<dyn Fn() -> f64 + Send + Sync>>,
    handle: Option<std::thread::JoinHandle<()>>,
}
type PostAt<E> = fn(&mut E, Event, f64) -> Verdict;
impl<E: Engine> std::ops::Deref for Worker<E> {
    type Target = Mailbox<E::Capability>;
    fn deref(&self) -> &Self::Target {
        &self.mailbox
    }
}
impl<E: Engine + 'static> Worker<E>
where
    E::Capability: Send + 'static,
{
    /// Starts without waiting for construction. A zero capacity is refused.
    /// `wake` schedules a host turn; it must return promptly and must not wait for the host.
    pub fn start(
        capacity: usize,
        construct: impl FnOnce() -> E + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::start_with_output(capacity, construct, wake, |_| false)
    }

    /// Publish additional host output on the engine thread before each mailbox handover.
    /// Return true when the output needs a host turn. It shares the mailbox's coalesced wake.
    pub fn start_with_output(
        capacity: usize,
        construct: impl FnOnce() -> E + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
        output: impl Fn(&mut E) -> bool + Send + 'static,
    ) -> std::io::Result<Self> {
        Self::start_worker(capacity, construct, wake, None, None, output)
    }

    /// Start a worker whose posts carry the host's clock reading at admission.
    /// `sample` reads the same session clock as the engine and must return promptly.
    /// `post_at` adapts engines that do not provide their own worker receiver.
    pub fn start_with_clock(
        capacity: usize,
        construct: impl FnOnce() -> E + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
        sample: impl Fn() -> f64 + Send + Sync + 'static,
        post_at: PostAt<E>,
    ) -> std::io::Result<Self> {
        Self::start_worker(
            capacity,
            construct,
            wake,
            Some(Box::new(sample)),
            Some(post_at),
            |_| false,
        )
    }

    fn start_worker(
        capacity: usize,
        construct: impl FnOnce() -> E + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
        sample: Option<Box<dyn Fn() -> f64 + Send + Sync>>,
        post_at: Option<PostAt<E>>,
        output: impl Fn(&mut E) -> bool + Send + 'static,
    ) -> std::io::Result<Self> {
        if capacity == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "supply a positive queue capacity",
            ));
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                capacity,
                next: 0,
                active: None,
                stopping: false,
                notified: false,
                pending_revision: false,
                url: None,
                published: Published::default(),
                #[cfg(test)]
                seed: tests::Seed::None,
            }),
            ready: Condvar::new(),
        });
        let thread = shared.clone();
        let handle = std::thread::Builder::new()
            .name("exact.engine".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut e = construct();
                    let publish =
                        |e: &mut E, notification| publish(&thread, e, notification, &wake, &output);
                    publish(&mut e, None);
                    loop {
                        let next = {
                            let mut s = thread.state.lock().unwrap();
                            while s.queue.is_empty()
                                && !(s.pending_revision && matches!(s.published.revision, Ok(None)))
                                && !s.stopping
                            {
                                s = thread.ready.wait(s).unwrap();
                            }
                            if s.stopping {
                                break;
                            }
                            if let Some(item) = s.queue.pop_front() {
                                s.active = (item.0 != 0).then_some(item.0);
                                thread.ready.notify_all();
                                Some(item)
                            } else {
                                s.pending_revision = false;
                                None
                            }
                        };
                        let Some((sequence, call)) = next else {
                            publish(&mut e, None);
                            continue;
                        };
                        let verdict = match call {
                            Call::Post(event, arrival) => {
                                let v =
                                    e.post_worker(event, arrival).unwrap_or_else(|event| {
                                        match (arrival, post_at) {
                                            (Some(at), Some(post)) => post(&mut e, event, at.ms()),
                                            (None, _) => e.post(event),
                                            _ => {
                                                unreachable!("a stamped worker post has a receiver")
                                            }
                                        }
                                    });
                                if v == Verdict::Queued {
                                    e.run()
                                } else {
                                    v
                                }
                            }
                            Call::Deliver(c, r) => e.deliver(&c, r),
                            Call::Resize(v) => e.resize(v),
                            Call::Acknowledge(a) => e.acknowledge(a),
                            Call::Refuse(a) => e.refuse(a),
                            Call::Open(url) => {
                                let result = e.open(&url);
                                let opened = Notification::Opened { sequence, result };
                                publish(&mut e, Some(opened));
                                continue;
                            }
                            Call::Sync(q, answer) => {
                                let result = e.sync(q);
                                publish(&mut e, None);
                                let _ = answer.send(result);
                                continue;
                            }
                            Call::Turns(from, answer) => {
                                let result = e.turns(from);
                                publish(&mut e, None);
                                let _ = answer.send(result);
                                continue;
                            }
                        };
                        publish(&mut e, Some(Notification::Verdict { sequence, verdict }));
                    }
                    while !e.retire_step() {
                        std::thread::yield_now();
                    }
                }));
                let mut s = thread.state.lock().unwrap();
                s.stopping = true;
                let mut unrun: Vec<_> = s.active.take().into_iter().collect();
                let queued = std::mem::take(&mut s.queue);
                unrun.extend(queued.iter().filter_map(|(n, _)| (*n != 0).then_some(*n)));
                s.published.notifications.push(Notification::Stopped {
                    unrun,
                    panicked: result.is_err(),
                });
                let notify = !s.notified;
                s.notified = true;
                thread.ready.notify_all();
                drop(s);
                if notify {
                    wake();
                }
                // Payload destruction may call back into this mailbox.
                drop(queued);
            })?;
        Ok(Self {
            mailbox: Mailbox { shared },
            engine: PhantomData,
            sample,
            handle: Some(handle),
        })
    }
    pub fn mailbox(&self) -> Mailbox<E::Capability> {
        self.mailbox.clone()
    }
    fn enqueue(
        &self,
        mut call: Call<E::Capability>,
        synchronous: bool,
        reserve: bool,
    ) -> Result<Sequence, Verdict> {
        let mut s = self.mailbox.shared.state.lock().unwrap();
        while synchronous && s.queue.len() >= s.capacity && !s.stopping {
            s = self.mailbox.shared.ready.wait(s).unwrap();
        }
        if s.stopping {
            return Err(Verdict::Ended);
        }
        let reserved = usize::from(reserve) + usize::from(reserve && s.active.is_some());
        let full = s.queue.len() + reserved >= s.capacity;
        #[cfg(test)]
        let full = full && s.seed != tests::Seed::Unbounded;
        if !synchronous && full {
            return Err(Verdict::QueueFull);
        }
        if let Call::Post(_, arrival) = &mut call {
            if let Some(sample) = &self.sample {
                *arrival = Some(Arrival::try_from(sample()).map_err(|_| Verdict::AppRefused)?);
            }
        }
        let sequence = if synchronous {
            0
        } else {
            s.next += 1;
            s.next
        };
        #[cfg(test)]
        let seed = s.seed;
        s.queue.push_back((sequence, call));
        #[cfg(test)]
        tests::after_enqueue(&mut s);
        self.mailbox.shared.ready.notify_one();
        drop(s);
        #[cfg(test)]
        if seed == tests::Seed::Wait && !synchronous {
            self.turns(0)?;
        }
        Ok(sequence)
    }
    /// Nonblocking admission. `QueueFull` enqueues nothing; retry after a host drain.
    /// The notification carries the eventual turn verdict, rather than `Queued`.
    pub fn post(&self, event: Event) -> Result<Sequence, Verdict> {
        self.enqueue(Call::Post(event, None), false, false)
    }
    /// Admit input while reserving one queue slot for settlement, counting active work too.
    pub fn post_reserving_slot(&self, event: Event) -> Result<Sequence, Verdict> {
        self.enqueue(Call::Post(event, None), false, true)
    }
    /// Admit a scroll observation while reserving queue capacity for settlement and coalescing
    /// ONLY against a contiguous tail scroll observation for the same `(session, node, node_generation)`
    /// (`LLP 1250.001` D2). Never reorders across an intervening non-scroll call.
    pub fn post_scroll_coalesced(&self, event: Event) -> Result<Sequence, Verdict> {
        if let Event::Observed { record, .. } = &event {
            if record.kind == Observed::Scroll as u32 && record.phase == Phase::Changed as u32 {
                let mut s = self.mailbox.shared.state.lock().unwrap();
                if s.stopping {
                    return Err(Verdict::Ended);
                }
                if let Some((
                    seq,
                    Call::Post(
                        Event::Observed {
                            record: tail,
                            value: tail_val,
                        },
                        arrival,
                    ),
                )) = s.queue.back_mut()
                {
                    if tail.session == record.session
                        && tail.node == record.node
                        && tail.node_generation == record.node_generation
                        && tail.kind == record.kind
                        && tail.phase == record.phase
                    {
                        if let Event::Observed {
                            record: new_rec,
                            value: new_val,
                        } = event
                        {
                            *tail = new_rec;
                            *tail_val = new_val;
                            if let Some(sample) = &self.sample {
                                *arrival = Some(
                                    Arrival::try_from(sample()).map_err(|_| Verdict::AppRefused)?,
                                );
                            }
                            let seq = *seq;
                            self.mailbox.shared.ready.notify_one();
                            return Ok(seq);
                        }
                    }
                }
                drop(s);
                return self.enqueue(Call::Post(event, None), false, true);
            }
        }
        self.enqueue(Call::Post(event, None), false, true)
    }
    pub fn deliver(&self, capability: E::Capability, reply: Reply) -> Result<Sequence, Verdict> {
        self.enqueue(Call::Deliver(capability, reply), false, false)
    }
    pub fn resize(&self, viewport: Viewport) -> Result<Sequence, Verdict> {
        self.enqueue(Call::Resize(viewport), false, false)
    }
    pub fn acknowledge(&self, a: Acknowledgement) -> Result<Sequence, Verdict> {
        self.enqueue(Call::Acknowledge(a), false, false)
    }
    pub fn refuse(&self, a: Acknowledgement) -> Result<Sequence, Verdict> {
        self.enqueue(Call::Refuse(a), false, false)
    }
    pub fn open(&self, url: impl Into<String>) -> Result<Sequence, Verdict> {
        self.enqueue(Call::Open(url.into()), false, false)
    }
    /// Waits behind all earlier calls. Presenters must not call this on a thread that must stay live.
    pub fn sync(&self, question: Question) -> Result<Answered, Verdict> {
        let (tx, rx) = mpsc::channel();
        self.enqueue(Call::Sync(question, tx), true, false)?;
        rx.recv().unwrap_or(Err(Verdict::Ended))
    }
    /// Waits behind all earlier calls. Presenters must not call this on a thread that must stay live.
    pub fn turns(&self, from: u64) -> Result<Vec<Turn>, Verdict> {
        let (tx, rx) = mpsc::channel();
        self.enqueue(Call::Turns(from, tx), true, false)?;
        rx.recv().map_err(|_| Verdict::Ended)
    }
    /// Signal the worker thread to stop and wait until it has exited.
    pub fn stop_and_join(mut self) {
        {
            self.mailbox.shared.state.lock().unwrap().stopping = true;
            self.mailbox.shared.ready.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            if handle.thread().id() != std::thread::current().id() {
                let _ = handle.join();
            }
        }
    }
}
impl<E: Engine> Drop for Worker<E> {
    fn drop(&mut self) {
        self.mailbox.shared.state.lock().unwrap().stopping = true;
        self.mailbox.shared.ready.notify_all();
    }
}
fn publish<E: Engine>(
    shared: &Shared<E::Capability>,
    e: &mut E,
    notification: Option<Notification>,
    wake: &impl Fn(),
    output: &impl Fn(&mut E) -> bool,
) {
    // Queued calls coalesce before a take; an unread handover keeps its slot and
    // marks pending_revision so draining the occupied slot wakes a deferred take.
    let take = {
        let mut s = shared.state.lock().unwrap();
        if s.queue.is_empty() {
            if matches!(s.published.revision, Ok(None)) {
                s.pending_revision = false;
                true
            } else {
                s.pending_revision = true;
                false
            }
        } else {
            false
        }
    };
    let revision = if take { e.take_revision() } else { Ok(None) };
    let work = e.take_work();
    let cancelled = e.take_cancelled();
    let host_output = output(e);
    let url = e.url();
    let actionable = match notification.as_ref() {
        Some(Notification::Verdict { verdict, .. }) => !matches!(
            verdict,
            Verdict::Accepted | Verdict::Queued | Verdict::Idle | Verdict::Dropped
        ),
        Some(Notification::Opened { .. } | Notification::Stopped { .. }) => true,
        None => false,
    };
    let mut s = shared.state.lock().unwrap();
    #[cfg(test)]
    let actionable = actionable && !tests::quiet_delay(s.seed, notification.as_ref());
    let available = !matches!(revision, Ok(None))
        || !work.is_empty()
        || !cancelled.is_empty()
        || actionable
        || host_output;
    #[cfg(test)]
    let available = available || tests::wake_on_acceptance(s.seed, notification.as_ref());
    s.active = None;
    s.url = Some(url);
    if !matches!(revision, Ok(None)) {
        s.published.revision = revision;
    }
    s.published.work.extend(work);
    s.published.cancelled.extend(cancelled);
    s.published.notifications.extend(notification);
    let notify = available && !s.notified;
    #[cfg(test)]
    let notify = notify || (available && s.seed == tests::Seed::PerItem);
    s.notified |= available;
    drop(s);
    if notify {
        wake();
    }
}
#[cfg(test)]
mod tests;
