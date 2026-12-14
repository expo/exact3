//! One start for an app with an origin collection, for every host (LLP 1172.026.006 §9).
//!
//! [`start`] decodes the envelope, builds the partition's catalog and starts the partition's
//! writer on its own thread, `exact.partition`. It does no file or store work on the caller's
//! thread: the host's directory factory, the store's open and every later store call run on
//! the writer's thread. [`Starting::pump`] reads what the writer reported and never waits: on
//! the launch it opens the host's engine at the writer's epoch and posts the engine's
//! opening; on that open's answer the start is [`Progress::Ready`]. A host pumps after each
//! wake, on its own thread, until the start is not [`Progress::Waiting`]; the development
//! session pumps on its thread, a device on main.
//!
//! The wake may come on any thread, any number of times: before [`start`] returns, after the
//! start is ready, and after it is dropped. A host coalesces wakes and follows the writer's
//! wake rule ([`Worker`]): clear its own mark, then pump.
//!
//! By default, dropping a [`Starting`] or a [`Started`] blocks nothing and makes no thread.
//! The writer closes the store's handle after its running unit, releases the lease and
//! ends by itself ([`Writer`]).
#![forbid(unsafe_code)]

use exact_collection_api::origin::StoreWhy;
use exact_collection_api::Descriptor;
use exact_collection_door::{
    CollectionOp, CollectionReply, CollectionWork, EditDelivery, EditReply, OriginRefusal,
    ReplaceRefusal,
};
use exact_engine_api::Verdict;
use exact_partition_writer::{
    Answer, NotPosted, OriginLinks, Posted, Refused, Report, Start, Worker,
};
use exact_plan::collection::{Admission, CollectionPlan, Declaration, SelectCollection};
use exact_store_api::{Epoch, StoreDirectory};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{borrow::Borrow, fmt::Debug};

mod refused;
pub use refused::{Retry, StartRefused, Why};

/// Derive `<base>/Accounts/<account_key>/Origin` without touching the filesystem.
/// The base is absolute and the key is 64 lowercase hexadecimal digits.
pub fn account_directory(base: &Path, account_key: &str) -> Result<PathBuf, StartRefused> {
    let why = if !base.is_absolute() {
        Why::Relative
    } else if account_key.len() == 64
        && account_key
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Ok(base.join("Accounts").join(account_key).join("Origin"));
    } else {
        Why::AccountKey
    };
    Err(StartRefused {
        name: "origin".into(),
        path: base.into(),
        why,
    })
}

/// The engine a start opens and a started collection drives: the origin engine, or a
/// check's. Each method is the origin engine's of the same name.
pub trait Collection {
    type Capability: Debug + Send + 'static;
    /// The collection's opening work, once; none once it was taken.
    fn opening(&mut self) -> Option<CollectionWork<Self::Capability>>;
    fn take_collection_work(&mut self) -> Vec<CollectionWork<Self::Capability>>;
    fn deliver_collection(
        &mut self,
        capability: &Self::Capability,
        reply: CollectionReply,
    ) -> Verdict;
    /// Cancel a served collection's request still out.
    fn close_served(&mut self);
    fn unsaved(&self) -> usize;
    fn unconfirmed(&self) -> usize;
    fn rollbacks_owed(&self) -> usize;
    /// Served replies released and unanswered, or converted and not yet released.
    fn unstored_replies(&self) -> usize;
    /// Served replaces refused before now whose failure no turn that stood has shown.
    fn unshown_refusals(&self) -> usize;

    /// The partition's worker for a plan that loads page by page: an engine that pages
    /// answers `Some(Worker::start_paged(..))`, and only it links the paged writer. The
    /// default answers none, and the start of a paged plan is then refused by name.
    fn paged_worker<D, F>(
        launch: Start<F>,
        reply: impl Fn(Report<Self::Capability>) -> Result<(), Report<Self::Capability>>
            + Send
            + Sync
            + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Result<Worker<Self::Capability>, Refused>>
    where
        D: StoreDirectory,
        F: FnOnce() -> D + Send + 'static,
    {
        drop((launch, reply, wake));
        None
    }
}

/// Where a started collection's work goes: the partition's writer, or a host's wrapper of it.
pub trait Door<C> {
    fn post(&self, work: Posted<C>) -> Result<(), Box<NotPosted<C>>>;
    /// The wake rule's mark: the next answer after it wakes the host again.
    fn pumped(&self);
    /// The writer's orderly close at the end ([`Worker::close`]): it waits for the
    /// writer's thread, which closes the store's handle.
    fn close(&self) -> Result<usize, Refused>;
}

/// A door that supports orderly close without waiting on the store thread.
pub trait AsyncClose {
    /// Make a later drop request close without joining, while still admitting work.
    fn detach_on_drop(&mut self);
    /// Whether the worker has released its handle, including after an unwind.
    fn worker_ended(&self) -> bool;
    /// Stop admission and answer once the store has released its lease.
    fn begin_close(&mut self, closed: impl FnOnce(Result<usize, Refused>) + Send + 'static);
}

impl<C, W> AsyncClose for Worker<C, W> {
    fn detach_on_drop(&mut self) {
        Worker::detach_on_drop(self);
    }

    fn worker_ended(&self) -> bool {
        Worker::worker_ended(self)
    }

    fn begin_close(&mut self, closed: impl FnOnce(Result<usize, Refused>) + Send + 'static) {
        Worker::begin_close(self, closed);
    }
}

/// The partition's catalog for a plan under an app's id: the origin engine's
/// `descriptor`, which every host passes.
pub type Catalog = fn(&CollectionPlan, &str) -> Result<Descriptor<'static>, String>;

/// The collection and writer entries selected by one product.
pub struct ProductLinks<S> {
    /// Entries the plan's engine opens with.
    pub collection: S,
    /// Entries the writer keeps through reopen.
    pub writer: OriginLinks,
}

/// What the host's engine is opened with once the writer has launched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launched {
    pub app_id: String,
    pub epoch: Epoch,
}

/// The partition's worker, closed by its own thread. Dropping it closes the worker without
/// waiting ([`Worker::close_and_detach`]): the worker's thread finishes the store call it
/// is in, closes the store's handle there, on the thread that owns it, so the next start
/// finds the store clean, and ends by itself. The drop makes no thread and joins none,
/// unless the host's thread may wait ([`Starting::joining`]): then it closes and joins
/// ([`Worker::close`]).
pub struct Writer<C: Send + 'static> {
    worker: Option<Worker<C>>,
    /// The dropping thread may wait for the worker's end.
    joins: bool,
}

impl<C: Send + 'static> Writer<C> {
    /// The worker itself, for a host whose own thread waits for its end: dropping it joins.
    pub fn into_worker(mut self) -> Worker<C> {
        let worker = self.worker.take();
        worker.expect("a writer holds its worker until it is dropped")
    }

    fn worker(&self) -> &Worker<C> {
        let worker = self.worker.as_ref();
        worker.expect("a writer holds its worker until it is dropped")
    }
}

impl<C: Send + 'static> AsyncClose for Writer<C> {
    fn detach_on_drop(&mut self) {
        self.joins = false;
    }

    fn worker_ended(&self) -> bool {
        self.worker().worker_ended()
    }

    fn begin_close(&mut self, closed: impl FnOnce(Result<usize, Refused>) + Send + 'static) {
        self.worker().begin_close(closed);
    }
}

impl<C: Send + 'static> Door<C> for Writer<C> {
    fn post(&self, work: Posted<C>) -> Result<(), Box<NotPosted<C>>> {
        self.worker().post(work).map_err(Box::new)
    }
    fn pumped(&self) {
        self.worker().pumped()
    }
    fn close(&self) -> Result<usize, Refused> {
        self.worker().close()
    }
}

impl<C: Send + 'static> Drop for Writer<C> {
    fn drop(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        // What the close answers (units discarded, or why the store's close refused) has no
        // one to hear it: the engine whose capabilities they were is dropped with it.
        match self.joins {
            true => drop(worker.close()),
            false => worker.close_and_detach(),
        }
    }
}

/// Start the partition's writer over the directory `directory` builds at `path`, on the
/// writer's thread, with the catalog `catalog` builds from the envelope's plan; `wake` is
/// called whenever an answer waits. Never blocks: the caller pumps the start after each
/// wake. `silent` bounds each wait for the store: from the start to the launch's report,
/// then from the opening's post to its answer; with none in it, the start is refused
/// [`Why::Silent`]. `open`, which builds the engine at the writer's epoch on the pumping
/// thread, runs between the two and is not bounded. A `silent` of zero is never
/// [`Progress::Waiting`]: a pump that does not finish the start refuses it.
///
/// A path's directory is opened by one writer at a time: a start while another holds it,
/// or while a dropped start's writer still closes it, is refused busy ([`Retry::Later`]).
/// A host retries such a start on its next wake, or after a short time.
///
/// The flat start uses [`CollectionPlan::decode_flat`] and no projected writer
/// entries. The opener receives the checked collection selection.
/// [`start_reading`] takes the product's reader for other envelope forms.
///
/// A plan that loads page by page starts the engine's paged worker
/// ([`Collection::paged_worker`]); every other plan, the flat writer's.
#[allow(clippy::too_many_arguments)]
pub fn start<D, F, E, S: SelectCollection>(
    collection: S,
    envelope: &[u8],
    path: PathBuf,
    directory: F,
    catalog: Catalog,
    silent: Duration,
    wake: impl Fn() + Send + Sync + 'static,
    open: impl FnOnce(Launched, S::Checked) -> Result<E, String> + 'static,
) -> Result<Starting<E>, StartRefused>
where
    D: StoreDirectory,
    F: FnOnce() -> D + Send + 'static,
    E: Collection,
    S::Checked: 'static,
{
    start_reading(
        CollectionPlan::decode_flat,
        |_| ProductLinks {
            collection,
            writer: None,
        },
        envelope,
        path,
        directory,
        catalog,
        silent,
        wake,
        open,
    )
}

/// [`start`], with the product's envelope reader and collection selection.
/// Development hosts can supply an account-aware reader and resolve the entries from
/// the admitted inner declaration. The engine opener receives the
/// checked selection that supplied the writer's entries.
#[allow(clippy::too_many_arguments)]
pub fn start_reading<D, F, E, S: SelectCollection>(
    read: fn(&[u8], Admission) -> Result<CollectionPlan, exact_plan::collection::Error>,
    links: impl FnOnce(&Declaration) -> ProductLinks<S>,
    envelope: &[u8],
    path: PathBuf,
    directory: F,
    catalog: Catalog,
    silent: Duration,
    wake: impl Fn() + Send + Sync + 'static,
    open: impl FnOnce(Launched, S::Checked) -> Result<E, String> + 'static,
) -> Result<Starting<E>, StartRefused>
where
    D: StoreDirectory,
    F: FnOnce() -> D + Send + 'static,
    E: Collection,
    S::Checked: 'static,
{
    let plan =
        read(envelope, Admission::Open).map_err(|error| StartRefused::envelope(&path, error))?;
    let links = links(plan.declaration());
    start_admitted(plan, links, path, directory, catalog, silent, wake, open)
}

/// Start with an admitted envelope and the product's links for its inner declaration.
/// Check the partition requirements of the installation-directory entry before opening a store.
pub fn check_installation_directory(
    plan: &CollectionPlan,
    path: &Path,
) -> Result<(), StartRefused> {
    let why = if plan.account_partition().is_some() {
        Why::AccountDirectory
    } else if let Some(source) = plan.plan().account_call() {
        Why::AccountSource(source.into())
    } else {
        return Ok(());
    };
    Err(StartRefused {
        name: plan.declaration().name.clone(),
        path: path.into(),
        why,
    })
}

/// This entry accepts an installation directory. Account origins require an
/// account-capable directory and are refused before any directory or writer work.
#[allow(clippy::too_many_arguments)]
pub fn start_admitted<D, F, E, S: SelectCollection>(
    plan: CollectionPlan,
    links: ProductLinks<S>,
    path: PathBuf,
    directory: F,
    catalog: Catalog,
    silent: Duration,
    wake: impl Fn() + Send + Sync + 'static,
    open: impl FnOnce(Launched, S::Checked) -> Result<E, String> + 'static,
) -> Result<Starting<E>, StartRefused>
where
    D: StoreDirectory,
    F: FnOnce() -> D + Send + 'static,
    E: Collection,
    S::Checked: 'static,
{
    let refused = |name: &str, why| StartRefused {
        name: name.into(),
        path: path.clone(),
        why,
    };
    let name = plan.declaration().name.clone();
    let app_id = plan.plan().app_id.clone();
    if app_id.is_empty() {
        return Err(refused(&name, Why::NoAppId));
    }
    if !path.is_absolute() {
        return Err(refused(&name, Why::Relative));
    }
    let projected = plan.projected_order().is_some();
    let pages = plan.paging().is_some();
    let ProductLinks {
        collection,
        writer: origin_links,
    } = links;
    if projected != origin_links.is_some() {
        return Err(refused(&name, Why::product_links(&name)));
    }
    let selection = collection
        .select(plan)
        .map_err(|_| refused(&name, Why::product_links(&name)))?;
    check_installation_directory(selection.borrow(), &path)?;
    let schema =
        catalog(selection.borrow(), &app_id).map_err(|e| refused(&name, Why::Catalog(e)))?;
    let (send, reports) = mpsc::channel();
    let answers = send.clone();
    let launch = Start {
        directory,
        path: path.clone(),
        schema,
        origin_links,
        app_id: app_id.clone(),
        name: name.clone(),
    };
    // A report the owner no longer receives goes back to the worker, which drops it
    // outside its inbox's lock.
    let reply = move |report| send.send(report).map_err(|error| error.0);
    let worker = match pages {
        true => E::paged_worker(launch, reply, wake)
            .ok_or_else(|| refused(&name, Why::product_links(&name)))?,
        false => Worker::start_reporting(launch, reply, wake),
    };
    let worker = worker.map_err(|why| refused(&name, Why::Store(why)))?;
    Ok(Starting {
        phase: Some(Phase::Launching(Box::new(move |launched| {
            open(launched, selection)
        }))),
        writer: Writer {
            worker: Some(worker),
            joins: false,
        },
        reports,
        answers,
        name,
        path,
        app_id,
        silent,
        since: Instant::now(),
    })
}

/// What a start awaits: the launch, with the engine's builder, or the open's answer.
enum Phase<E> {
    Launching(Box<dyn FnOnce(Launched) -> Result<E, String>>),
    Opening(E),
}

/// A start that has not yet answered. The engine drops before the writer: a writer is
/// dropped only together with the engine whose capabilities it holds.
pub struct Starting<E: Collection> {
    /// None only while a pump moves it.
    phase: Option<Phase<E>>,
    writer: Writer<E::Capability>,
    reports: mpsc::Receiver<Report<E::Capability>>,
    answers: mpsc::Sender<Report<E::Capability>>,
    name: String,
    path: PathBuf,
    app_id: String,
    silent: Duration,
    /// When the start began or posted the opening: the wait `silent` bounds.
    since: Instant,
}

/// A start's state after a pump.
pub enum Progress<E: Collection> {
    Waiting(Starting<E>),
    /// Opened: the host posts what its engine releases after each call into it
    /// ([`Started::post_released`]) and pumps the collection after each wake.
    Ready(Started<E>),
    Refused(StartRefused),
}

impl<E: Collection> Starting<E> {
    /// Read every report the writer queued, without waiting: on the launch, build the
    /// engine and post its opening; on the open's answer, the started collection. A pump
    /// with nothing queued before the bound changes nothing.
    pub fn pump(mut self) -> Progress<E> {
        self.writer.pumped();
        while let Ok(report) = self.reports.try_recv() {
            let phase = self.phase.take().expect("a start's phase between pumps");
            let phase = match (phase, report) {
                (Phase::Launching(open), Report::Launched(Ok(epoch))) => {
                    let app_id = self.app_id.clone();
                    let mut engine = match open(Launched { app_id, epoch }) {
                        Ok(engine) => engine,
                        Err(why) => return self.refused(Why::Engine(why)),
                    };
                    let Some(opening) = engine.opening() else {
                        let why = "the engine was opened before its start";
                        return self.refused(Why::Engine(why.into()));
                    };
                    if let Err(not) = self.writer.post(Posted::Origin(opening)) {
                        return self.refused(Why::Store(not.why));
                    }
                    // The store's bound starts when it has the opening: the engine's build
                    // is the host's time, not the store's.
                    self.since = Instant::now();
                    Phase::Opening(engine)
                }
                (Phase::Launching(_), Report::Launched(Err(why))) => {
                    return self.refused(Why::Store(why))
                }
                (Phase::Opening(engine), Report::Answered(Answer::Origin { reply, .. })) => {
                    // The start opens the collection once, so a store that refuses it refuses
                    // the start and nothing is shown; the engine's door opens it again when
                    // the app opens.
                    let why = match reply {
                        CollectionReply::Opened(Ok(_)) => return self.ready(engine),
                        CollectionReply::Opened(Err(OriginRefusal::Descriptor)) => Why::Descriptor,
                        CollectionReply::Opened(Err(OriginRefusal::OtherApp { app, name })) => {
                            Why::OtherApp { app, name }
                        }
                        CollectionReply::Opened(Err(why)) => {
                            Why::Store(exact_partition_writer::Refused::Origin(why))
                        }
                        other => unreachable!("the start's open answered {other:?}"),
                    };
                    return self.refused(why);
                }
                (_, report) => unreachable!("the writer reported {report:?} out of order"),
            };
            self.phase = Some(phase);
        }
        if self.since.elapsed() >= self.silent {
            return self.refused(Why::Silent);
        }
        Progress::Waiting(self)
    }

    /// The same start, for a host whose thread may wait for the writer's end: a refused
    /// start's writer, and a started collection's when its door is dropped, is joined on
    /// the dropping thread, so its store's lease is free when the drop returns.
    pub fn joining(mut self) -> Self {
        self.writer.joins = true;
        self
    }

    /// The latest a host pumps a start with no wake: then it is refused [`Why::Silent`].
    pub fn deadline(&self) -> Instant {
        self.since + self.silent
    }

    fn refused(self, why: Why) -> Progress<E> {
        let Starting { name, path, .. } = self;
        Progress::Refused(StartRefused { name, path, why })
    }

    fn ready(self, engine: E) -> Progress<E> {
        Progress::Ready(Started {
            engine,
            door: self.writer,
            reports: self.reports,
            answers: self.answers,
            outstanding: 0,
            refused: 0,
            replies_refused: 0,
            ended: false,
        })
    }
}

/// What closing a collection left of the edits, served replies and store close.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ended {
    /// Edits without an outcome or refused: `refused` and the engine's unsaved.
    pub unsaved: usize,
    /// Edits refused or given back while the end ran, and those refused before it whose
    /// rollback no turn that stood had published.
    pub refused: usize,
    /// Edits the writer answered without an outcome, which the port may have applied.
    pub unconfirmed: usize,
    /// How long the end waited for the writer.
    pub waited: Duration,
    /// Served replies not known stored when the end stopped: released and unanswered,
    /// refused by the writer while the end ran, or refused before it with a failure no turn
    /// that stood had shown when it began. A reply is not an edit the app took, so it
    /// is not part of `unsaved`.
    pub unstored_replies: usize,
    /// The writer's refusal of its orderly close, when it refused: what it answered as
    /// saved stays saved, and the next launch recovers the store.
    pub store_close: Option<Refused>,
}

/// A started collection: its engine, the door its work is posted to, and the writer's
/// queued answers. The engine drops first, then the door.
pub struct Started<E: Collection, D = Writer<<E as Collection>::Capability>> {
    pub engine: E,
    door: D,
    reports: mpsc::Receiver<Report<E::Capability>>,
    answers: mpsc::Sender<Report<E::Capability>>,
    /// Posted and not yet answered.
    pub outstanding: usize,
    /// Edits refused by the writer, or given back by it, so far.
    pub refused: usize,
    /// Served replaces refused by the writer, or given back by it, so far.
    replies_refused: usize,
    /// The end ran: nothing is left to wait for.
    ended: bool,
}

/// The partition's orderly close, ready to pump again after the wake.
pub struct Closing<E: Collection, D = Writer<<E as Collection>::Capability>> {
    started: Started<E, D>,
    ending: Option<Ending>,
    notify: Option<Box<dyn FnOnce(Result<usize, Refused>) + Send>>,
    closed: mpsc::Receiver<Result<usize, Refused>>,
}

/// Whether the worker still owns its partition or has released it and answered.
pub enum CloseProgress<E: Collection, D = Writer<<E as Collection>::Capability>> {
    Closing(Closing<E, D>),
    Closed(Ended),
}

struct Ending {
    refused: usize,
    replies_refused: usize,
    owed: usize,
    unshown: usize,
}

impl<E: Collection, D: Door<E::Capability> + AsyncClose> Started<E, D> {
    /// Cancel the served request and settle admitted work without waiting. Pump on the
    /// usual report wakes until the drain finishes. `on_closed` runs once the lease is
    /// released and wakes the host for its final pump. Dropping detaches a joining door
    /// and disconnects the result receiver, so a later close skips the wake. Hosts must
    /// provide panic-free callbacks under `panic = "abort"`.
    pub fn begin_close(mut self, on_closed: impl FnOnce() + Send + 'static) -> Closing<E, D> {
        self.door.detach_on_drop();
        let ending = (!self.ended).then(|| self.ending());
        let (send, closed) = mpsc::channel();
        let notify = Box::new(move |result| {
            if send.send(result).is_ok() {
                on_closed();
            }
        });
        let mut closing = Closing {
            started: self,
            ending,
            notify: Some(notify),
            closed,
        };
        closing.advance();
        closing
    }
}

impl<E: Collection, D: Door<E::Capability> + AsyncClose> Closing<E, D> {
    fn advance(&mut self) {
        if self.notify.is_some() {
            self.started.door.pumped();
            let worker_ended = self.started.door.worker_ended();
            if self.ending.is_some() {
                self.started.drain_and_post();
            }
            if worker_ended || self.started.outstanding == 0 || self.ending.is_none() {
                self.started.door.begin_close(self.notify.take().unwrap());
            }
        }
    }

    /// Deliver answers and post work they release, then close when all are settled.
    /// Closed means a fresh writer can acquire the lease. No caller wait is recorded.
    pub fn pump(mut self) -> CloseProgress<E, D> {
        self.advance();
        let store_close = match self.closed.try_recv() {
            Ok(result) => result.err(),
            Err(mpsc::TryRecvError::Disconnected) => Some(Refused::Ended),
            Err(mpsc::TryRecvError::Empty) => return CloseProgress::Closing(self),
        };
        let ended = self.ending.map_or_else(Ended::default, |ending| Ended {
            store_close,
            ..self.started.end_counts(ending, Duration::ZERO)
        });
        CloseProgress::Closed(ended)
    }
}

impl<E: Collection, D: Door<E::Capability>> Started<E, D> {
    /// The same collection, its work posted through the door `door` makes of this one.
    pub fn with_door<W: Door<E::Capability>>(self, door: impl FnOnce(D) -> W) -> Started<E, W> {
        let Started {
            engine,
            door: inner,
            reports,
            answers,
            outstanding,
            refused,
            replies_refused,
            ended,
        } = self;
        Started {
            engine,
            door: door(inner),
            reports,
            answers,
            outstanding,
            refused,
            replies_refused,
            ended,
        }
    }

    /// The door the collection's work is posted through.
    pub fn door(&self) -> &D {
        &self.door
    }

    /// Where a door that answers a post itself queues its answer; it then wakes the host.
    pub fn answers(&self) -> mpsc::Sender<Report<E::Capability>> {
        self.answers.clone()
    }

    /// The wake rule: mark the writer pumped, drain its answers to empty, deliver each, then
    /// post what the deliveries released. A wake during the drain asks for another pump.
    /// The count of answers delivered.
    pub fn pump(&mut self) -> usize {
        self.door.pumped();
        self.drain_and_post()
    }

    fn drain_and_post(&mut self) -> usize {
        let delivered = self.drain_answers();
        self.post_released();
        delivered
    }

    fn drain_answers(&mut self) -> usize {
        let mut delivered = 0;
        while let Ok(report) = self.reports.try_recv() {
            let Report::Answered(answer) = report else {
                unreachable!("a second launch report");
            };
            self.deliver(answer);
            delivered += 1;
        }
        delivered
    }

    /// Post what the engine released. The door opens once and releases an edit only after
    /// the last one's answer, so a running writer never gives a post back for want of
    /// room: that is a defect, asserted in a development build. A post given back, for any
    /// reason, is answered at once with a refusal for its capability, so nothing waits on
    /// an answer that cannot come: a read is to be retried when the store is available,
    /// and an open or an edit fails as a writer that must recover fails it. That refusal can
    /// release the next edit, and nothing else would wake the host for it, so the pass
    /// repeats until one releases nothing.
    pub fn post_released(&mut self) {
        loop {
            let released = self.engine.take_collection_work();
            if released.is_empty() {
                return;
            }
            released.into_iter().for_each(|work| self.post_work(work));
        }
    }

    /// Post `work`, or answer it at once with a refusal for its capability.
    fn post_work(&mut self, work: CollectionWork<E::Capability>) {
        let Err(not) = self.door.post(Posted::Origin(work)) else {
            self.outstanding += 1;
            return;
        };
        let stopped = matches!(not.why, exact_partition_writer::Refused::Ended);
        debug_assert!(stopped, "the writer gave back a post: {not:?}");
        let Posted::Origin(work) = not.work else {
            unreachable!("a started collection posts only an origin's work");
        };
        let recover = OriginRefusal::RecoveryRequired;
        let reply = match work.op {
            CollectionOp::Replace { .. } => {
                CollectionReply::Replaced(Err(ReplaceRefusal::Port(recover)))
            }
            CollectionOp::CommitPage(_) => CollectionReply::Paged(Box::new(Err(
                exact_collection_door::PageRefused::Replace(ReplaceRefusal::Port(recover)),
            ))),
            CollectionOp::Read { .. } => {
                CollectionReply::Read(Err(OriginRefusal::Store(StoreWhy::RetryWhenAvailable)))
            }
            CollectionOp::Open { .. } => CollectionReply::Opened(Err(recover)),
            CollectionOp::Edit(edit) => {
                let refused = EditReply::Refused {
                    op: edit.op,
                    why: recover,
                };
                CollectionReply::Edited(EditDelivery::Answer(refused))
            }
        };
        self.hand(&work.capability, reply);
    }

    /// Deliver `reply` to the engine. An edit's refusal, and a served replace's or page's,
    /// is counted unless the engine refused the answer before spending its capability
    /// (another session's or construction's, unknown, spent, owned elsewhere, or a reply
    /// that does not fit), whatever the verdict of the turn that shows the rollback.
    pub fn hand(&mut self, capability: &E::Capability, reply: CollectionReply) {
        let refusal = matches!(
            reply,
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { .. }))
        );
        let reply_refused = match &reply {
            CollectionReply::Replaced(result) => result.is_err(),
            CollectionReply::Paged(result) => result.is_err(),
            _ => false,
        };
        let verdict = self.engine.deliver_collection(capability, reply);
        let untaken = matches!(
            verdict,
            Verdict::WrongSession
                | Verdict::StaleGeneration
                | Verdict::UnknownCapability
                | Verdict::OwnerGone
                | Verdict::Consumed
                | Verdict::Cancelled
                | Verdict::ReplyRefused
        );
        self.refused += usize::from(refusal && !untaken);
        self.replies_refused += usize::from(reply_refused && !untaken);
    }

    fn deliver(&mut self, answer: Answer<E::Capability>) {
        match answer {
            Answer::Origin { capability, reply } => {
                self.outstanding -= 1;
                self.hand(&capability, reply);
            }
            _ => unreachable!("the writer answers only an origin's work"),
        }
    }

    /// The end, once: wait, up to `wait`, for the writer to answer what was posted,
    /// delivering each answer and posting what it releases, so an edit the screen showed
    /// is committed before the writer is dropped and its unanswered work discarded. What it
    /// leaves of the edits taken when it began: those with no outcome when it stops, those
    /// refused or given back while it ran, and those refused before it whose rollback no
    /// turn that stood had published when it began. Of the served replies: those unanswered
    /// when it stops, those refused while it ran, and those refused before it whose failure
    /// no turn that stood had shown when it began. A publication during the end shows
    /// nothing to the user who closed, so the last of each are read as it begins, and a
    /// refusal while it runs is counted once, by [`Started::hand`]. Then, whether or not the wait
    /// ran out, the writer's orderly close through the door: the store's handle is closed
    /// on the writer's thread. A host whose thread may not wait can use [`Started::begin_close`].
    pub fn end(&mut self, wait: Duration) -> Ended {
        if std::mem::replace(&mut self.ended, true) {
            return Ended::default();
        }
        let ending = self.ending();
        let began = Instant::now();
        let (waits, mut timed_out) = (self.outstanding > 0, false);
        while self.outstanding > 0 {
            self.door.pumped();
            let left = (began + wait).saturating_duration_since(Instant::now());
            match self.reports.recv_timeout(left) {
                Ok(Report::Answered(answer)) => self.deliver(answer),
                Ok(Report::Launched(_)) => unreachable!("a second launch report"),
                Err(_) => {
                    timed_out = true;
                    break;
                }
            }
            self.post_released();
        }
        let waited = match (waits, timed_out) {
            (false, _) => Duration::ZERO,
            (true, true) => wait,
            (true, false) => began.elapsed(),
        };
        let mut ended = self.end_counts(ending, waited);
        ended.store_close = self.door.close().err();
        ended
    }

    fn ending(&mut self) -> Ending {
        self.engine.close_served();
        Ending {
            refused: self.refused,
            replies_refused: self.replies_refused,
            owed: self.engine.rollbacks_owed(),
            unshown: self.engine.unshown_refusals(),
        }
    }

    fn end_counts(&self, ending: Ending, waited: Duration) -> Ended {
        let refused = self.refused - ending.refused + ending.owed;
        let unstored_replies = self.engine.unstored_replies()
            + (self.replies_refused - ending.replies_refused)
            + ending.unshown;
        Ended {
            unsaved: self.engine.unsaved() + refused,
            refused,
            unconfirmed: self.engine.unconfirmed(),
            waited,
            unstored_replies,
            store_close: None,
        }
    }
}

// Declared last, so that nothing above moves: a product with no account partition links
// the same start, byte for byte, as before the account entry existed.
mod account;
pub use account::{start_account, AccountDirectory};
