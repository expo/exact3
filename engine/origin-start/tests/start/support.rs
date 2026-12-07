//! What the checks share: the Notes fixture's envelope as a device build bakes it, the origin
//! engine behind the crate's trait, a store directory that records every call with its
//! thread, and a host that pumps once for each burst of wakes.

use exact_collection_door::{CollectionReply, CollectionWork};
use exact_engine_api::{Metrics, Platform, Verdict};
use exact_engine_interim::{Calling, Links, DEFAULT_VIEWPORT};
use exact_engine_origin::{
    Collecting, CollectionCapability, CollectionLinks, Origin, SelectedCollection,
};
use exact_origin_start::{Collection, Launched, Progress, Starting};
use exact_partition_writer::{Refused, Report, Start, Worker};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_runner::runner::Draws;
use exact_store_api::{Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory};
use exact_store_file_host::{collection_partition, NativeDirectory};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// A bound that only ends a hung check.
pub const BOUND: Duration = Duration::from_secs(120);

/// The fixture's envelope, compiled once.
pub fn envelope() -> &'static [u8] {
    static BAKED: OnceLock<Vec<u8>> = OnceLock::new();
    BAKED.get_or_init(|| {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../session/tests/fixtures/origin-notes/app.contract");
        match contract::compile_path_ported(&fixture).unwrap() {
            contract::PortCompiled::Collection(app) => app.envelope,
            contract::PortCompiled::Ordinary(..) => panic!("the fixture declares a collection"),
        }
    })
}

/// A fresh partition directory, absolute.
pub fn directory() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("data");
    (dir, path)
}

/// The host's measure.
struct Fixed;

impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

/// The origin engine, as a device opens it from the envelope alone.
pub struct Engine(pub Collecting);

impl Collection for Engine {
    type Capability = CollectionCapability;
    fn opening(&mut self) -> Option<CollectionWork<CollectionCapability>> {
        self.0.opening()
    }
    fn take_collection_work(&mut self) -> Vec<CollectionWork<CollectionCapability>> {
        exact_collection_door::Collections::take_collection_work(&mut self.0)
    }
    fn deliver_collection(&mut self, c: &CollectionCapability, reply: CollectionReply) -> Verdict {
        exact_collection_door::Collections::deliver_collection(&mut self.0, c, reply)
    }
    fn close_served(&mut self) {
        self.0.close_served()
    }
    fn unsaved(&self) -> usize {
        self.0.unsaved()
    }
    fn unconfirmed(&self) -> usize {
        self.0.unconfirmed()
    }
    fn rollbacks_owed(&self) -> usize {
        self.0.rollbacks_owed()
    }
    fn unstored_replies(&self) -> usize {
        self.0.unstored_replies()
    }
    fn unshown_refusals(&self) -> usize {
        self.0.unshown_refusals()
    }
    fn paged_worker<D, F>(
        launch: Start<F>,
        reply: impl Fn(Report<CollectionCapability>) -> Result<(), Report<CollectionCapability>>
            + Send
            + Sync
            + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Result<Worker<CollectionCapability>, Refused>>
    where
        D: StoreDirectory,
        F: FnOnce() -> D + Send + 'static,
    {
        Some(Worker::start_paged(launch, reply, wake))
    }
}

/// Open the default-order fixture at the writer's epoch.
pub fn open(launched: Launched, selection: SelectedCollection) -> Result<Engine, String> {
    let Launched { app_id, epoch } = launched;
    let mut next = u128::from_be_bytes([7; 16]);
    let draws = Draws::Live(Box::new(move || {
        let bytes = next.to_be_bytes();
        next += 1;
        bytes
    }));
    let origin = Origin {
        app_id,
        epoch,
        draws,
    };
    let opened = Collecting::opened_selected(selection, 7, DEFAULT_VIEWPORT, origin, |plan, _| {
        Calling::new(
            &plan.encode(),
            7,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            Links::ALL,
        )
    });
    opened.map(Engine)
}

/// One store call, with the thread that made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub what: &'static str,
    pub thread: ThreadId,
}

/// The calls a directory and its handles made, in order.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<Call>>>);

impl Log {
    pub fn push(&self, what: &'static str) {
        let thread = std::thread::current().id();
        self.0.lock().unwrap().push(Call { what, thread });
    }
    pub fn calls(&self) -> Vec<Call> {
        self.0.lock().unwrap().clone()
    }
    pub fn whats(&self) -> Vec<&'static str> {
        self.calls().into_iter().map(|c| c.what).collect()
    }
    /// Wait until a call `what` is logged.
    pub fn until(&self, what: &str) {
        let since = Instant::now();
        while !self.whats().contains(&what) {
            assert!(since.elapsed() < BOUND, "no {what} within {BOUND:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Whether a handle was released: closed, or dropped without a close.
    pub fn released(&self) -> bool {
        self.whats()
            .iter()
            .any(|what| matches!(*what, "close" | "drop"))
    }

    /// Wait until a handle is released.
    pub fn until_released(&self) {
        let since = Instant::now();
        while !self.released() {
            assert!(since.elapsed() < BOUND, "no release within {BOUND:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// A gate an open waits on until the check opens it.
#[derive(Default)]
pub struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    pub fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.changed.notify_all();
    }
    fn wait(&self) {
        let open = self.open.lock().unwrap();
        let waited = self.changed.wait_timeout_while(open, STALL, |open| !*open);
        assert!(
            *waited.unwrap().0,
            "the gate was not opened within {STALL:?}"
        );
    }
}

/// How a recorded directory behaves.
#[derive(Clone, Default)]
pub struct Plan {
    /// `open_next` waits on this gate before it opens.
    pub hold: Option<Arc<Gate>>,
    /// The seed: a handle's close or drop forgets the store it holds, so its lease outlives
    /// it.
    pub forget: bool,
    /// The seed: the directory opens and closes the store once more before its writer's open.
    pub extra_open: bool,
    /// A handle's close or drop waits on this gate before it releases its store.
    pub hold_drop: Option<Arc<Gate>>,
    /// Once a check sets it, a commit, its batch in the store, waits on this gate before
    /// it returns.
    pub hold_commit: Arc<Mutex<Option<Arc<Gate>>>>,
    pub committing: Option<std::sync::mpsc::Sender<()>>,
    pub unwind_after_held_commit: bool,
}

/// The native directory of the fixture's partition, the one the development session passes,
/// with every call logged.
pub struct Recorded {
    inner: NativeDirectory,
    log: Log,
    plan: Plan,
}

/// The factory a host passes: it builds the directory, logging where it ran.
pub fn factory(log: &Log, plan: Plan) -> impl FnOnce() -> Recorded + Send + 'static {
    recorded(native, log, plan)
}

pub fn recorded(
    inner: impl FnOnce() -> NativeDirectory + Send,
    log: &Log,
    plan: Plan,
) -> impl FnOnce() -> Recorded + Send {
    let log = log.clone();
    move || {
        log.push("factory");
        Recorded {
            inner: inner(),
            log,
            plan,
        }
    }
}

/// The fixture's partition in the native directory.
pub fn native() -> NativeDirectory {
    let plan = CollectionPlan::decode(envelope(), Admission::Open).unwrap();
    let (app_id, name) = (&plan.plan().app_id, &plan.declaration().name);
    NativeDirectory::new(collection_partition(app_id, name), Default::default())
}

type Sqlite = <NativeDirectory as StoreDirectory>::Handle;

/// A logged handle.
pub struct Handle {
    inner: Option<Sqlite>,
    log: Log,
    forget: bool,
    hold: Option<Arc<Gate>>,
    hold_commit: Arc<Mutex<Option<Arc<Gate>>>>,
    committing: Option<std::sync::mpsc::Sender<()>>,
    unwind_after_held_commit: bool,
}

impl Recorded {
    fn handle(&self, inner: Sqlite) -> Handle {
        let (log, forget) = (self.log.clone(), self.plan.forget);
        let (inner, hold) = (Some(inner), self.plan.hold_drop.clone());
        let hold_commit = self.plan.hold_commit.clone();
        Handle {
            inner,
            log,
            forget,
            hold,
            hold_commit,
            committing: self.plan.committing.clone(),
            unwind_after_held_commit: self.plan.unwind_after_held_commit,
        }
    }

    fn before_next(&self, dir: &Path) -> Result<(), Refusal> {
        self.log.push("open_next");
        if let Some(gate) = &self.plan.hold {
            gate.wait();
        }
        if self.plan.extra_open {
            self.log.push("open_next");
            let (extra, _) = self.inner.open_next(dir)?;
            self.inner.close(extra)?;
        }
        Ok(())
    }
}

impl StoreDirectory for Recorded {
    type Handle = Handle;
    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Handle, Refusal> {
        self.log.push("open");
        self.inner.open(dir, epoch).map(|h| self.handle(h))
    }
    fn open_next(&self, dir: &Path) -> Result<(Handle, Epoch), Refusal> {
        self.before_next(dir)?;
        let (handle, epoch) = self.inner.open_next(dir)?;
        Ok((self.handle(handle), epoch))
    }
    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        self.before_next(dir)?;
        Ok(self
            .inner
            .open_next_when(dir, admit)?
            .map(|(handle, epoch)| (self.handle(handle), epoch)))
    }

    fn close(&self, mut store: Handle) -> Result<(), Refusal> {
        let inner = store.inner.take().expect("an open handle");
        store.release(inner, "close", |inner| self.inner.close(inner))
    }
    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        self.log.push("destroy");
        self.inner.destroy(dir)
    }
}

impl Handle {
    /// Release `inner` by `how`, or forget it (the seed), after the hold; then log `what`,
    /// so a check that waits for it may open the directory again at once.
    fn release<T>(
        &self,
        inner: Sqlite,
        what: &'static str,
        how: impl FnOnce(Sqlite) -> Result<(), T>,
    ) -> Result<(), T> {
        if let Some(gate) = &self.hold {
            gate.wait();
        }
        let released = match self.forget {
            true => Ok(std::mem::forget(inner)),
            false => how(inner),
        };
        self.log.push(what);
        released
    }

    fn inner(&self, what: &'static str) -> &Sqlite {
        self.log.push(what);
        self.inner.as_ref().expect("an open handle")
    }
}

impl Store for Handle {
    fn opened_durable(&self) -> bool {
        self.inner("opened_durable").opened_durable()
    }
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
        self.inner("get").get(key)
    }
    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, Refusal> {
        self.inner("get_many").get_many(keys)
    }
    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.inner("range").range(range, visit)
    }
    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.log.push("commit");
        let inner = self.inner.as_mut().expect("an open handle");
        let committed = inner.commit(batch, durability);
        let hold = self.hold_commit.lock().unwrap().clone();
        if let Some(gate) = hold {
            self.log.push("committed");
            if let Some(committing) = &self.committing {
                committing.send(()).unwrap();
            }
            gate.wait();
            assert!(
                !self.unwind_after_held_commit,
                "the held commit lost its reply"
            );
        }
        committed
    }
    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.log.push("maintain");
        self.inner.as_mut().expect("an open handle").maintain()
    }
    fn space(&self) -> Result<Space, Refusal> {
        self.inner("space").space()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            let dropped = self.release(inner, "drop", |inner| Ok::<_, ()>(drop(inner)));
            dropped.expect("a drop is not refused");
        }
    }
}

/// The host's wake: a count, the threads it came on, and a condition the host waits on.
#[derive(Default)]
pub struct Signal {
    wakes: Mutex<u64>,
    changed: Condvar,
}

impl Signal {
    pub fn wake(&self) {
        *self.wakes.lock().unwrap() += 1;
        self.changed.notify_all();
    }
    pub fn wakes(&self) -> u64 {
        *self.wakes.lock().unwrap()
    }
    /// Wait until the count passes `seen` or `deadline` comes; the count.
    pub fn after(&self, seen: u64, deadline: Instant) -> u64 {
        let wakes = self.wakes.lock().unwrap();
        let left = deadline.saturating_duration_since(Instant::now());
        let waited = self.changed.wait_timeout_while(wakes, left, |w| *w == seen);
        *waited.unwrap().0
    }
}

/// The wake a start is given.
pub fn waker(signal: &Arc<Signal>) -> impl Fn() + Send + Sync + 'static {
    let signal = signal.clone();
    move || signal.wake()
}

/// How long a host waits for a wake before the start is taken as stranded.
pub const STALL: Duration = Duration::from_secs(20);

/// A host's loop: wait for a burst of wakes (or the start's deadline), pump once, until
/// the start is not waiting; the outcome and the pumps it took. A start that no wake moves
/// before its deadline is stranded, and fails the check.
pub fn drive<E: Collection>(mut starting: Starting<E>, signal: &Signal) -> (Progress<E>, usize) {
    let (mut seen, mut pumps) = (0, 0);
    loop {
        let deadline = starting.deadline();
        let wakes = signal.after(seen, deadline.min(Instant::now() + STALL));
        let woken = wakes > seen || Instant::now() >= deadline;
        assert!(woken, "no wake within {STALL:?}: the start is stranded");
        seen = wakes;
        pumps += 1;
        match starting.pump() {
            Progress::Waiting(again) => starting = again,
            done => return (done, pumps),
        }
    }
}

/// Start the fixture over `path` with `factory`'s directory, waking `signal`.
pub fn begin<D: StoreDirectory>(
    path: &Path,
    factory: impl FnOnce() -> D + Send + 'static,
    signal: &Arc<Signal>,
) -> Starting<Engine> {
    let catalog = exact_engine_origin::descriptor;
    let started = exact_origin_start::start(
        CollectionLinks::FLAT,
        envelope(),
        path.to_owned(),
        factory,
        catalog,
        BOUND,
        waker(signal),
        open,
    );
    started.unwrap_or_else(|why| panic!("{}", why.message()))
}

/// A start of the fixture over `path`, driven to its end.
pub fn started(
    path: &Path,
    factory: impl FnOnce() -> Recorded + Send + 'static,
) -> Progress<Engine> {
    let signal = Arc::new(Signal::default());
    drive(begin(path, factory, &signal), &signal).0
}
