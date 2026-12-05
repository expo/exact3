//! A source on an owner of its own (LLP 1027.002 D1/D2). `Placed` runs its
//! source on a host-owned thread from activation on, answers every call
//! `Later`, runs each turn there against a scoped snapshot — staying on the
//! owner through the source's own continuation waits — and hands the turn's
//! envelope back for the runner to commit (D3). With `Placement::Main` it
//! is the source, inline, and costs nothing. The same proxy serves a Rust
//! source that can be moved to the thread and a TypeScript module that must
//! be built there.

mod worker;
use crate::envelope;
use exact_engine_api::host_seams::{
    Answer, DataError, DataSource, Dispatch, InFlight, Interrupt, Outcome, Placement, Reply,
    Request, Store, Target, Work,
};
use exact_plan::{Plan, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

fn unavailable(message: impl Into<String>) -> DataError {
    DataError::Unavailable(message.into())
}

/// How the owner thread obtains its instance: built there, or moved in.
pub type Obtain<D> = Box<dyn FnOnce() -> Result<D, DataError> + Send + 'static>;

/// One turn for the owner: a call, or a resumption after a yield. A plan
/// `Value` is not `Send`, so arguments cross as their canonical bytes.
enum Job {
    Answer {
        instance: Option<exact_engine_api::host_seams::ModuleInstance>,
        target: Option<Target>,
        source: String,
        args: Vec<Vec<u8>>,
        snapshot: Vec<(String, Vec<u8>)>,
        /// The runner's clock at dispatch (`Store::clock_ms`).
        clock: f64,
        reply: Reply,
    },
    Resume {
        instance: Option<exact_engine_api::host_seams::ModuleInstance>,
        fetch: Option<u64>,
        continuation: Option<u64>,
        target: Option<Target>,
        source: String,
        args: Vec<Vec<u8>>,
        outcome: Outcome,
        snapshot: Vec<(String, Vec<u8>)>,
        clock: f64,
        reply: Reply,
    },
    /// What is still in flight, after a commit that let requests go: the
    /// instance drops the calls it parked for the rest, in turn order.
    Forgotten(Arc<Mutex<Option<Retirement>>>),
    Keep {
        calls: Vec<Flight>,
        snapshot: Vec<(String, Vec<u8>)>,
        refused: bool,
    },
    KeptReply {
        token: u64,
        outcome: Outcome,
        snapshot: Vec<(String, Vec<u8>)>,
        clock: f64,
        reply: Reply,
    },
}

type Call = (Target, String, Vec<Vec<u8>>);
/// A request as the owner hears it: its call and fetch (LLP 1162 D2).
type Flight = (Call, Option<u64>);

type Retirement = (Vec<Flight>, Vec<(String, Vec<u8>)>);

struct OwnerQueue {
    sender: Sender<Job>,
    pending: Option<Arc<Mutex<Option<Retirement>>>>,
    /// Turns dispatched whose job the host has not handed over yet, by
    /// token, with their call's key (none for an untargeted call, which the
    /// instance never lets go). A retirement whose view leaves the key out
    /// takes it out, as the instance lets a parked call go, and its job is
    /// then never sent: it would begin after the marker that let it go, and
    /// park for good.
    unqueued: HashMap<u64, Option<Call>>,
}

/// A dispatched turn's entry in [`OwnerQueue::unqueued`], removed when its
/// closure is dropped (run or abandoned).
struct Unqueued(Arc<Mutex<OwnerQueue>>, u64);

impl Drop for Unqueued {
    fn drop(&mut self) {
        if let Ok(mut queue) = self.0.lock() {
            queue.unqueued.remove(&self.1);
        }
    }
}

impl OwnerQueue {
    fn forgotten(&mut self, retirement: Retirement) {
        if let Some(slot) = &self.pending {
            let mut current = slot.lock().unwrap();
            if let Some((was, _)) = current.as_ref() {
                // Coalesced with the one still waiting (no turn between them,
                // so the owner's calls are the same for both): a call either
                // lets go stays let go. What stays in flight is what both say
                // is; the newer storage snapshot stands.
                let (mut in_flight, snapshot) = retirement;
                in_flight.retain(|(call, _)| was.iter().any(|(prior, _)| prior == call));
                *current = Some((in_flight, snapshot));
                return;
            }
        }
        let slot = Arc::new(Mutex::new(Some(retirement)));
        if self.sender.send(Job::Forgotten(slot.clone())).is_ok() {
            self.pending = Some(slot);
        }
    }

    /// The job back if the owner is gone: its reply is the caller's to drop,
    /// outside this queue's lock.
    fn turn(&mut self, job: Job) -> Option<Job> {
        // A later view cannot pass this turn, even if its marker is still queued.
        self.pending = None;
        self.sender.send(job).err().map(|e| e.0)
    }
}

/// The host's wake for an abort heard on the owner ([`DataSource::abort_wake`]).
type AbortWake = Arc<dyn Fn() + Send + Sync>;

/// Hand the aborts an owner's turn heard to the host and wake it: the turn's
/// reply may be discarded (a forgotten one's), and a let-go has none.
fn publish_aborts(
    found: Vec<u64>,
    aborted: &std::sync::Mutex<Vec<u64>>,
    wake: &std::sync::Mutex<Option<AbortWake>>,
) {
    if found.is_empty() {
        return;
    }
    aborted
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend(found);
    let wake = wake.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(wake) = wake {
        wake();
    }
}

struct RetirementWake {
    instance: Option<exact_engine_api::host_seams::ModuleInstance>,
    wake: Arc<Mutex<Option<AbortWake>>>,
}

impl Drop for RetirementWake {
    fn drop(&mut self) {
        if self.instance.as_ref().and_then(|i| i.failure()).is_some() {
            let wake = self.wake.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(wake) = wake {
                wake();
            }
        }
    }
}

fn encode_args(args: &[Value]) -> Vec<Vec<u8>> {
    args.iter().map(Value::to_bytes).collect()
}

fn decode_args(args: &[Vec<u8>]) -> Result<Vec<Value>, DataError> {
    args.iter()
        .map(|bytes| {
            Value::from_bytes(bytes)
                .map_err(|e| unavailable(format!("an argument did not cross: {e:?}")))
        })
        .collect()
}

/// A call recorded at `answer` or `parse`, dispatched later.
enum Recorded {
    Answer {
        instance: Option<exact_engine_api::host_seams::ModuleInstance>,
        target: Option<Target>,
        source: String,
        args: Vec<Value>,
    },
    Resume {
        instance: Option<exact_engine_api::host_seams::ModuleInstance>,
        fetch: Option<u64>,
        continuation: Option<u64>,
        target: Option<Target>,
        source: String,
        args: Vec<Value>,
        outcome: Outcome,
    },
}

/// What a parked call is waiting for: its turn's envelope, or the host's
/// outcome for the request its turn yielded.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Turn(u64),
    Yielded {
        outer: Option<u64>,
        child: Option<u64>,
    },
}

/// A call's stages are keyed by the runner's target when it named one,
/// then by source and arguments: two targets asking one source with equal
/// arguments are two calls.
type Key = (Option<Target>, String, Vec<u8>);

fn key(target: Option<Target>, source: &str, args: &[Value]) -> Key {
    let mut bytes = Vec::new();
    for a in args {
        bytes.extend(a.to_bytes());
    }
    (target, source.to_string(), bytes)
}

fn recorded_key(recorded: &Recorded) -> Key {
    match recorded {
        Recorded::Answer {
            target,
            source,
            args,
            ..
        }
        | Recorded::Resume {
            target,
            source,
            args,
            ..
        } => key(*target, source, args),
    }
}

/// How a worker instance comes to exist on its thread.
enum Spawn<D> {
    /// The instance itself moves there, activated: the function was
    /// instantiated by `new`, where `D: Send` holds.
    Move(fn(D) -> Obtain<D>),
    /// The instance is built there from what the template on this thread
    /// knows (a TypeScript module: bytecode, identity, directories, plan).
    Build(fn(&D, Arc<AtomicBool>) -> Obtain<D>),
}

/// A source with a placement.
pub struct Placed<D> {
    /// The source (`Main`), the template (`Worker`, built there), or nothing
    /// once moved to its owner (`Worker`, moved there).
    inner: Option<D>,
    identity: Option<exact_engine_api::host_seams::ModuleIdentity>,
    generation: Option<exact_engine_api::host_seams::ModuleInstance>,
    placement: Placement,
    spawn: Spawn<D>,
    app_id: String,
    grants: String,
    preloads: Vec<exact_engine_api::host_seams::request::Preload>,
    launch: Option<exact_engine_api::host_seams::request::Launch>,
    revision: Option<String>,
    /// Taken at construction: a moved source's handle still reaches it on its
    /// owner, and a built instance shares its template's.
    interrupt: Option<Interrupt>,
    /// Taken at construction too: the instance on the owner fills it.
    native: Option<exact_engine_api::host_seams::Native>,
    /// The Canvas 2D roster, read at construction (LLP 1056 D1).
    canvas_surfaces: Vec<(String, usize)>,
    owner: Option<Arc<Mutex<OwnerQueue>>>,
    retired: Arc<AtomicBool>,
    recorded: BTreeMap<u64, Recorded>,
    hosted: HashMap<u64, u64>,
    sent: HashSet<(Key, u64)>,
    kept: HashMap<u64, Option<u64>>,
    deliveries: HashMap<u64, Arc<Mutex<Option<Outcome>>>>,
    delivery_waiters: HashSet<u64>,
    stages: HashMap<(Key, Option<u64>), VecDeque<Stage>>,
    more: HashMap<Target, Vec<Request>>,
    next: u64,
    validation: bool,
    logs: Vec<String>,
    /// The fetches the app aborted on the owner, as its turns hand them over:
    /// shared, so a turn whose reply is discarded still delivers them.
    aborted: Arc<std::sync::Mutex<Vec<u64>>>,
    /// The host's wake, which the owner calls when it hands an abort over
    /// with no reply to bring the host (a let-go's).
    abort_wake: Arc<std::sync::Mutex<Option<AbortWake>>>,
    storage_changed: Arc<std::sync::atomic::AtomicBool>,
    /// The sources the journal said don't overlay on the owner thread.
    told_overlay: std::collections::BTreeSet<String>,
}

impl<D: DataSource + Send + 'static> Placed<D> {
    /// `source`, placed; on `Worker` it moves to its owner at activation.
    /// Nothing thread-affine crosses: `D: Send` says so.
    pub fn new(source: D, placement: Placement) -> Self {
        Self::with_spawn(source, placement, Spawn::Move(moved))
    }
}

/// The moved instance, as the closure the owner runs to obtain it.
fn moved<D: DataSource + Send + 'static>(source: D) -> Obtain<D> {
    Box::new(move || Ok(source))
}

impl<D: DataSource + 'static> Placed<D> {
    /// `template`, placed; on `Worker` the owner thread builds its own
    /// instance from `build(&template, retired)` at activation. The template
    /// stays here for identity, configuration and replacement. For a source that
    /// cannot be sent — one that owns a VM. Its waits must observe `retired`,
    /// set when its owner retires, without waiting for another owner turn.
    pub fn built(
        template: D,
        placement: Placement,
        build: fn(&D, Arc<AtomicBool>) -> Obtain<D>,
    ) -> Self {
        Self::with_spawn(template, placement, Spawn::Build(build))
    }

    fn with_spawn(source: D, placement: Placement, spawn: Spawn<D>) -> Self {
        Self {
            storage_changed: Default::default(),
            app_id: source.app_id().to_string(),
            grants: source.grants().to_string(),
            preloads: source.preloads().to_vec(),
            launch: source.launch(),
            revision: source.revision().map(str::to_string),
            interrupt: source.interrupt(),
            native: source.native(),
            canvas_surfaces: source.canvas_surfaces(),
            generation: source.module_identity("").map(|m| m.instance()),
            identity: source.module_identity(""),
            inner: Some(source),
            placement,
            spawn,
            owner: None,
            retired: Arc::default(),
            recorded: BTreeMap::new(),
            hosted: HashMap::new(),
            sent: HashSet::new(),
            kept: HashMap::new(),
            deliveries: HashMap::new(),
            delivery_waiters: HashSet::new(),
            stages: HashMap::new(),
            more: HashMap::new(),
            next: 0,
            validation: false,
            logs: Vec::new(),
            aborted: Default::default(),
            abort_wake: Default::default(),
            told_overlay: Default::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn staged_keys(&self) -> usize {
        self.stages.len()
    }

    /// The placement this was given (what `placement()` reports outside
    /// validation).
    pub fn given_placement(&self) -> Placement {
        self.placement
    }

    fn here(&mut self) -> Result<&mut D, DataError> {
        self.inner
            .as_mut()
            .ok_or_else(|| unavailable("the source is on its owner thread"))
    }

    fn inline(&self) -> bool {
        self.owner.is_none()
    }

    fn token(&mut self) -> Result<u64, DataError> {
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| unavailable("placed tokens exhausted"))?;
        Ok(self.next)
    }

    fn record(&mut self, k: Key, recorded: Recorded) -> Result<Answer, DataError> {
        let token = self.token()?;
        let fetch = match &recorded {
            Recorded::Resume { fetch, .. } => *fetch,
            _ => None,
        };
        let instance = match &recorded {
            Recorded::Answer { instance, .. } | Recorded::Resume { instance, .. } => {
                instance.clone()
            }
        };
        self.recorded.insert(token, recorded);
        self.stages
            .entry((k, fetch))
            .or_default()
            .push_back(Stage::Turn(token));
        let mut request = Request::continuation(token);
        request.fetch = fetch;
        request.module = instance;
        Ok(Answer::Later(request))
    }

    fn answer_with(
        &mut self,
        target: Option<Target>,
        store: &mut Store,
        source: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        if self.inline() {
            return crate::answer(self.here()?, target, store, source, args);
        }
        self.sync_generation();
        self.record(
            key(target, source, args),
            Recorded::Answer {
                instance: self.generation.clone(),
                target,
                source: source.to_string(),
                args: args.to_vec(),
            },
        )
    }

    fn parse_with(
        &mut self,
        target: Option<Target>,
        store: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        if self.inline() {
            return crate::parse(self.here()?, target, store, source, args, outcome);
        }
        let call_key = key(target, source, args);
        // Without a fetch, only a single request can identify the reply (LLP 1162 D2).
        let mut requests = self.stages.keys().filter(|(k, _)| *k == call_key);
        let fetch = requests.next().and_then(|(_, fetch)| *fetch);
        if requests.next().is_some() {
            return Err(unavailable(format!(
                "`{source}`: more than one request is in flight; the reply must name its fetch"
            )));
        }
        self.parse_with_fetch(target, fetch, store, source, args, outcome)?
            .ok_or_else(|| unavailable("the answer still has requests in flight"))
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_with_fetch(
        &mut self,
        target: Option<Target>,
        fetch: Option<u64>,
        store: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Option<Answer>, DataError> {
        self.parse_with_request(target, (fetch, None), store, source, args, outcome)
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_with_request(
        &mut self,
        target: Option<Target>,
        request: (Option<u64>, Option<u64>),
        store: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Option<Answer>, DataError> {
        let (fetch, continuation) = request;
        let call_key = key(target, source, args);
        let k = (call_key.clone(), fetch);
        let stage = self.stages.get_mut(&k).and_then(|stages| {
            let pos = match continuation {
                Some(token) => stages.iter().position(|s| match s {
                    Stage::Turn(t) => *t == token,
                    Stage::Yielded { outer, .. } => *outer == Some(token),
                })?,
                None => 0,
            };
            stages.remove(pos)
        });
        if self.stages.get(&k).is_some_and(VecDeque::is_empty) {
            self.stages.remove(&k);
        }
        match stage {
            Some(Stage::Turn(_)) => {
                let mut more = Vec::new();
                let answer = envelope::apply_optional(outcome, store, &mut self.logs, &mut more)?;
                let Some(Answer::Later(request)) = answer else {
                    return Ok(answer);
                };
                let request = self.yield_request(call_key.clone(), args, request)?;
                if let Some(target) = target {
                    let more = more
                        .into_iter()
                        .map(|r| self.yield_request(call_key.clone(), args, r))
                        .collect::<Result<Vec<_>, _>>()?;
                    if !more.is_empty() {
                        self.more.insert(target, more);
                    }
                }
                Ok(Some(Answer::Later(request)))
            }
            Some(Stage::Yielded { child, .. }) => {
                if let Some(fetch) = fetch {
                    self.sent.remove(&(call_key.clone(), fetch));
                }
                self.record(
                    call_key,
                    Recorded::Resume {
                        instance: self.generation.clone(),
                        fetch,
                        continuation: child,
                        target,
                        source: source.to_string(),
                        args: args.to_vec(),
                        outcome,
                    },
                )
                .map(Some)
            }
            None => Ok(None),
        }
    }

    fn yield_request(
        &mut self,
        k: Key,
        args: &[Value],
        mut request: Request,
    ) -> Result<Request, DataError> {
        if let Some(fetch) = request.fetch.filter(|fetch| {
            request.has_effects() && self.inner.as_ref().is_some_and(|s| s.keeps_sent(*fetch))
        }) {
            self.sent.insert((k.clone(), fetch));
        }
        let child = request.continuation;
        if let Some(child) = child {
            if self
                .inner
                .as_ref()
                .is_some_and(|s| s.host_continuation(child))
            {
                let token = self.token()?;
                self.hosted.insert(token, child);
                request.continuation = Some(token);
            }
        }
        if let Some(due) = request.due_ms {
            let resume = Recorded::Resume {
                instance: self.generation.clone(),
                fetch: request.fetch,
                continuation: request.continuation,
                target: k.0,
                source: k.1.clone(),
                args: args.to_vec(),
                outcome: Dispatch::again_outcome(),
            };
            return self.record(k, resume).map(|answer| match answer {
                Answer::Later(request) => request.due(due),
                _ => unreachable!("a recorded turn"),
            });
        }
        self.stages
            .entry((k, request.fetch))
            .or_default()
            .push_back(Stage::Yielded {
                outer: request.continuation,
                child,
            });
        Ok(request)
    }
}

impl<D: DataSource + 'static> exact_engine_api::host_seams::DataSourceWrapper for Placed<D> {
    fn prepare_snapshot(
        &mut self,
        module: Option<exact_engine_api::host_seams::SnapshotModule<'_>>,
        deadline: std::time::Instant,
    ) -> Result<(), DataError> {
        self.here()?.prepare_snapshot(module, deadline)?;
        // The headless invocation already has an owner. Keep its disposable
        // source there, including its interrupt and read-only storage policy.
        self.placement = Placement::Main;
        self.interrupt = self.here()?.interrupt();
        Ok(())
    }

    fn take_storage_changed(&mut self) -> bool {
        let owner = self
            .storage_changed
            .swap(false, std::sync::atomic::Ordering::AcqRel);
        self.inner
            .as_mut()
            .is_some_and(DataSource::take_storage_changed)
            || owner
    }

    fn note_storage_changed(&mut self) {
        if self.owner.is_some() {
            self.storage_changed
                .store(true, std::sync::atomic::Ordering::Release);
        } else if let Some(inner) = &mut self.inner {
            inner.note_storage_changed();
        }
    }

    fn set_document_owner(&mut self, owner: u64) {
        if let Some(inner) = &mut self.inner {
            inner.set_document_owner(owner);
        }
    }

    /// On the template, which an owner's instance is built from.
    fn render_web(&mut self) {
        if let Some(inner) = &mut self.inner {
            inner.render_web();
        }
    }

    /// The wrapper's envelope lines, plus the inline module's journal.
    /// A worker owner keeps the module's journal (LLP 1097 D6): nothing of
    /// it is forwarded while the owner holds it.
    fn take_logs(&mut self) -> Vec<String> {
        if self.owner.is_none() {
            if let Some(source) = &mut self.inner {
                self.logs.extend(DataSource::take_logs(source));
            }
        }
        std::mem::take(&mut self.logs)
    }

    fn abort_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        if let Some(source) = &mut self.inner {
            DataSource::abort_wake(source, wake.clone());
        }
        *self.abort_wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }

    fn parse_tool(
        &mut self,
        fetch: Option<u64>,
        continuation: Option<u64>,
        store: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        if self.inline() {
            return self
                .here()?
                .parse_tool(fetch, continuation, store, source, args, outcome);
        }
        self.parse_with_request(None, (fetch, continuation), store, source, args, outcome)?
            .ok_or_else(|| unavailable("the tool has no reply in flight"))
    }

    fn module_identity(
        &self,
        source: &str,
    ) -> Option<exact_engine_api::host_seams::ModuleIdentity> {
        if self.inline() {
            self.inner.as_ref()?.module_identity(source)
        } else {
            self.identity.clone()
        }
    }

    fn take_aborted(&mut self) -> Vec<u64> {
        self.sync_generation();
        if self.owner.is_none() {
            if let Some(source) = &mut self.inner {
                return DataSource::take_aborted(source);
            }
        }
        std::mem::take(&mut *self.aborted.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn placement(&self) -> Placement {
        if self.validation {
            Placement::Main
        } else {
            self.placement
        }
    }

    fn app_id(&self) -> &str {
        &self.app_id
    }

    fn launch(&self) -> Option<exact_engine_api::host_seams::request::Launch> {
        self.launch.clone()
    }
    fn preloads(&self) -> &[exact_engine_api::host_seams::request::Preload] {
        &self.preloads
    }

    fn grants(&self) -> &str {
        &self.grants
    }

    fn revision(&self) -> Option<&str> {
        self.revision.as_deref()
    }

    fn interrupt(&self) -> Option<Interrupt> {
        self.interrupt.clone()
    }

    fn native(&self) -> Option<exact_engine_api::host_seams::Native> {
        self.native.clone()
    }

    fn ready(&self) -> bool {
        if self.owner.is_some() {
            return true;
        }
        self.inner.as_ref().is_some_and(D::ready)
    }

    fn canvas_surfaces(&self) -> Vec<(String, usize)> {
        self.canvas_surfaces.clone()
    }

    /// A worker-placed module does not draw yet (LLP 1056 stage 1):
    /// its canvases report the error through `state`.
    fn draw_2d(
        &mut self,
        surface: &str,
        args: &[Value],
        ctx: &exact_engine_api::host_seams::exact_canvas::Context2d,
        frame: &exact_engine_api::host_seams::exact_canvas::Frame,
    ) -> Result<bool, exact_engine_api::host_seams::exact_canvas::DrawError> {
        match (&self.owner, self.inner.as_mut()) {
            (None, Some(inner)) => inner.draw_2d(surface, args, ctx, frame),
            _ => Err("a worker-placed module does not draw Canvas 2D yet".into()),
        }
    }

    fn draw(
        &mut self,
        request: &exact_engine_api::host_seams::DrawRequest<'_>,
        ctx: &exact_engine_api::host_seams::exact_canvas::Context2d,
    ) -> exact_engine_api::host_seams::Drawn {
        match (&self.owner, self.inner.as_mut()) {
            (None, Some(inner)) => inner.draw(request, ctx),
            _ => {
                exact_engine_api::host_seams::Drawn::Now(exact_engine_api::host_seams::DrawReply {
                    error: Some("a worker-placed module does not draw Canvas 2D yet".into()),
                    ..Default::default()
                })
            }
        }
    }

    fn canvases_retired(&mut self, retired: &[(u64, u32)]) {
        if let (None, Some(inner)) = (&self.owner, self.inner.as_mut()) {
            inner.canvases_retired(retired);
        }
    }

    fn preload(&self) -> Result<bool, DataError> {
        match &self.inner {
            Some(inner) => inner.preload(),
            None => Ok(true),
        }
    }

    fn when_preloaded(&self, wake: Box<dyn FnOnce() + Send>) {
        match &self.inner {
            Some(inner) => inner.when_preloaded(wake),
            None => wake(),
        }
    }

    fn bind(&mut self, plan: &Plan) {
        if let Some(inner) = self.inner.as_mut() {
            inner.bind(plan);
        }
    }

    /// A source on a worker is not told: a value reaches it only as a copy,
    /// which is what adopting saves (LLP 1027 D11).
    fn adopt(&mut self, source: &str, args: &[Value], value: &Value) {
        if let Some(inner) = self.inner.as_mut() {
            inner.adopt(source, args, value);
        }
    }

    fn configure_secrets(
        &mut self,
        secrets: std::sync::Arc<dyn exact_engine_api::host_seams::SharedSecrets>,
    ) -> Result<(), DataError> {
        self.here()?.configure_secrets(secrets)
    }

    fn configure_storage(
        &mut self,
        data: std::path::PathBuf,
        cache: std::path::PathBuf,
        temporary: std::path::PathBuf,
    ) -> Result<(), DataError> {
        self.here()?.configure_storage(data, cache, temporary)
    }

    fn activate(&mut self) -> Result<(), DataError> {
        self.validation = false;
        if self.placement != Placement::Worker {
            return self.here()?.activate();
        }
        if self.owner.is_some() {
            return Ok(());
        }
        if cfg!(target_arch = "wasm32") {
            return Err(unavailable(
                "a worker placement is unavailable on this host",
            ));
        }
        let obtain: Obtain<D> = match self.spawn {
            Spawn::Build(build) => {
                let retired = self.retired.clone();
                build(self.here()?, retired)
            }
            Spawn::Move(moved) => {
                let mut source = self
                    .inner
                    .take()
                    .ok_or_else(|| unavailable("the source is on its owner thread"))?;
                if let Err(e) = source.activate() {
                    self.inner = Some(source);
                    return Err(e);
                }
                moved(source)
            }
        };
        self.spawn_owner(obtain)
    }

    /// Validation is disposable and runs inline, on this thread: a candidate
    /// is judged by its answers, not by where it would run. A built worker's
    /// template is what gets validated.
    fn activate_for_validation(&mut self) -> Result<(), DataError> {
        self.validation = true;
        self.retired.store(true, Ordering::Release);
        self.owner = None;
        self.retired = Arc::default();
        self.here()?.activate_for_validation()
    }

    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        self.here()?.query(source, args)
    }

    fn answer(
        &mut self,
        store: &mut Store,
        source: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        self.answer_with(None, store, source, args)
    }

    fn answer_for(
        &mut self,
        target: Target,
        store: &mut Store,
        source: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        self.answer_with(Some(target), store, source, args)
    }

    fn parse(
        &mut self,
        store: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        self.parse_with(None, store, source, args, outcome)
    }

    /// Inline, the source's own overlay. On its owner thread it can't be
    /// called synchronously, so the answer shows; the journal says so once.
    fn overlay(
        &mut self,
        source: &str,
        args: &[Value],
        answer: &Value,
        writes: &[exact_engine_api::host_seams::Write<'_>],
    ) -> Result<Option<exact_engine_api::host_seams::Overlaid>, DataError> {
        if self.inline() {
            return self.here()?.overlay(source, args, answer, writes);
        }
        if self.told_overlay.insert(source.to_string()) {
            self.logs.push(format!(
                "overlay: {source} runs on its owner thread, so its writes show when answered"
            ));
        }
        Ok(None)
    }

    fn more_for(&mut self, target: Target) -> Vec<Request> {
        if self.inline() {
            return self.here().map(|d| d.more_for(target)).unwrap_or_default();
        }
        self.more.remove(&target).unwrap_or_default()
    }
    fn parse_fetch_for(
        &mut self,
        target: Target,
        fetch: Option<u64>,
        store: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Option<Answer>, DataError> {
        if self.inline() {
            return self
                .here()?
                .parse_fetch_for(target, fetch, store, source, args, outcome);
        }
        self.parse_with_fetch(Some(target), fetch, store, source, args, outcome)
    }

    fn parse_for(
        &mut self,
        target: Target,
        store: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        self.parse_with(Some(target), store, source, args, outcome)
    }

    /// What the runner still has in flight, in this proxy's tokens (LLP 1016
    /// D5). A recorded call whose token isn't in flight was replaced or let
    /// go, and is dropped. A key no longer in flight loses its stages; one
    /// whose in-flight request is a newer recorded call (a refresh with
    /// equal arguments) keeps that call's stage alone. A turn already running
    /// on the owner ends there; the runner drops its reply. The source hears
    /// the same, in turn order on its owner, where it has no call yet for a
    /// key whose recorded call hasn't been dispatched.
    fn forgotten(
        &mut self,
        store: &exact_engine_api::host_seams::Store,
        in_flight: &[InFlight<'_>],
    ) {
        let tokens: HashSet<u64> = in_flight.iter().filter_map(|f| f.continuation).collect();
        self.recorded
            .retain(|token, call| recorded_key(call).0.is_none() || tokens.contains(token));
        self.hosted.retain(|token, _| tokens.contains(token));
        let live: HashMap<Key, Option<u64>> = in_flight
            .iter()
            .map(|f| (key(Some(f.target), f.source, f.args), f.continuation))
            .collect();
        let recorded = &self.recorded;
        let newer = |k: &Key| matches!(live.get(k), Some(Some(t)) if matches!(recorded.get(t), Some(Recorded::Answer { .. })));
        self.more
            .retain(|target, _| in_flight.iter().any(|f| f.target == *target));
        self.stages.retain(|(k, fetch), _| {
            k.0.is_none() || live.contains_key(k) && (!newer(k) || fetch.is_none())
        });
        for ((k, _), stages) in self.stages.iter_mut() {
            if k.0.is_some() && newer(k) {
                stages.clear();
                stages.push_back(Stage::Turn(live[k].expect("a recorded call")));
            }
        }
        if let Some(owner) = &self.owner {
            let view: Vec<Flight> = in_flight
                .iter()
                .filter(|f| {
                    !matches!(
                        f.continuation.and_then(|t| self.recorded.get(&t)),
                        Some(Recorded::Answer { .. })
                    )
                })
                .map(|f| {
                    (
                        (f.target, f.source.to_string(), encode_args(f.args)),
                        f.fetch,
                    )
                })
                .collect();
            let snapshot = envelope::snapshot(store, &self.grants);
            let mut queue = owner.lock().unwrap();
            // A dispatched turn not yet handed over whose call this view lets
            // go is never sent: under the same lock as the marker, so it is
            // either queued before the marker or not at all. By key, as the
            // instance lets parked calls go (a wrapper may not pass tokens).
            queue.unqueued.retain(|_, key| {
                key.as_ref()
                    .is_none_or(|key| view.iter().any(|(call, _)| call == key))
            });
            queue.forgotten((view, snapshot));
        } else if let Some(inner) = self.inner.as_mut() {
            inner.forgotten(store, in_flight);
        }
    }

    fn host_continuation(&self, token: u64) -> bool {
        self.hosted.contains_key(&token)
            || (self.owner.is_none()
                && self
                    .inner
                    .as_ref()
                    .is_some_and(|s| s.host_continuation(token)))
    }

    fn dispatch(&mut self, token: u64, store: &Store) -> Dispatch {
        if let Some(slot) = self.deliveries.get(&token) {
            let outcome = slot.lock().unwrap().take();
            let Some(outcome) = outcome else {
                self.delivery_waiters.insert(token);
                return Dispatch::Held;
            };
            self.delivery_waiters.remove(&token);
            self.deliveries.remove(&token);
            return Dispatch::Run(Work::Now(Box::new(move || outcome)));
        }
        if let Some(child) = self.hosted.get(&token).copied() {
            let dispatch = self
                .inner
                .as_mut()
                .map_or(Dispatch::Missing, |s| s.dispatch(child, store));
            if !matches!(dispatch, Dispatch::Held) {
                self.hosted.remove(&token);
            }
            return dispatch;
        }
        let Some(recorded) = self.recorded.remove(&token) else {
            return match self.inner.as_mut() {
                Some(inner) if self.owner.is_none() => inner.dispatch(token, store),
                _ => Dispatch::Missing,
            };
        };
        let Some(owner) = self.owner.clone() else {
            return Dispatch::Missing;
        };
        let snapshot = envelope::snapshot(store, &self.grants);
        // Everything the closure carries is `Send`: names, bytes, the
        // outcome, the snapshot. The reply arrives on the host's I/O worker.
        let (instance, target, source, args, outcome) = match recorded {
            Recorded::Answer {
                instance,
                target,
                source,
                args,
            } => (instance, target, source, encode_args(&args), None),
            Recorded::Resume {
                instance,
                fetch,
                continuation,
                target,
                source,
                args,
                outcome,
            } => (
                instance,
                target,
                source,
                encode_args(&args),
                Some((fetch, continuation, outcome)),
            ),
        };
        let clock = store.clock_ms();
        let key = target.map(|target| (target, source.clone(), args.clone()));
        owner.lock().unwrap().unqueued.insert(token, key);
        // An abandoned closure (the host drops it unrun) leaves no entry.
        let guard = Unqueued(owner.clone(), token);
        Dispatch::Run(Work::Later(Box::new(move |reply| {
            let _guard = guard;
            let job = match outcome {
                None => Job::Answer {
                    instance,
                    target,
                    source,
                    args,
                    snapshot,
                    clock,
                    reply,
                },
                Some((fetch, continuation, outcome)) => Job::Resume {
                    instance,
                    fetch,
                    continuation,
                    target,
                    source,
                    args,
                    outcome,
                    snapshot,
                    clock,
                    reply,
                },
            };
            // A closed channel drops the reply, which reports `Aborted`; so
            // does a call let go before its job was handed over. Either reply
            // reports to the host after the queue's lock is released.
            let mut queue = owner.lock().unwrap();
            let unsent = match queue.unqueued.remove(&token) {
                Some(_) => queue.turn(job),
                None => Some(job),
            };
            drop(queue);
            drop(unsent);
        })))
    }

    fn release(&mut self, store: &Store) -> Vec<(u64, Dispatch)> {
        let ready: Vec<_> = self
            .deliveries
            .iter()
            .filter_map(|(token, slot)| {
                (self.delivery_waiters.contains(token) && slot.lock().unwrap().is_some())
                    .then_some(*token)
            })
            .collect();
        let mut out: Vec<_> = ready
            .into_iter()
            .map(|token| (token, DataSource::dispatch(self, token, store)))
            .collect();
        let Some(inner) = self.inner.as_mut() else {
            return out;
        };
        let released = inner.release(store);
        if self.owner.is_none() {
            out.extend(released);
            return out;
        }
        out.extend(released.into_iter().filter_map(|(child, dispatch)| {
            let token = self
                .hosted
                .iter()
                .find(|(_, c)| **c == child)
                .map(|(t, _)| *t)?;
            self.hosted.remove(&token);
            Some((token, dispatch))
        }));
        out
    }

    fn discard(&mut self, token: u64) {
        if self.deliveries.remove(&token).is_some() {
            self.delivery_waiters.remove(&token);
            return;
        }
        if let Some(child) = self.hosted.remove(&token) {
            if let Some(inner) = self.inner.as_mut() {
                inner.discard(child);
            }
            return;
        }
        match self.recorded.remove(&token) {
            Some(recorded) => {
                let fetch = match &recorded {
                    Recorded::Resume { fetch, .. } => *fetch,
                    _ => None,
                };
                let k = (recorded_key(&recorded), fetch);
                if let Some(stages) = self.stages.get_mut(&k) {
                    stages.pop_back();
                    if stages.is_empty() {
                        self.stages.remove(&k);
                    }
                }
            }
            None => {
                if let Some(owner) = &self.owner {
                    owner.lock().unwrap().unqueued.remove(&token);
                }
                if let Some(inner) = self.inner.as_mut() {
                    inner.discard(token);
                }
            }
        }
    }

    fn continuation(&mut self, token: u64) -> Option<Box<dyn FnOnce() -> Outcome + Send>> {
        if self.owner.is_some() {
            return None;
        }
        self.inner.as_mut()?.continuation(token)
    }

    /// Background work is the inline module's alone (LLP 1097 D6): a
    /// worker's answers wait for their storage, so nothing is forwarded
    /// while an owner holds the module.
    fn background(&mut self, store: &Store) -> Option<Request> {
        match self.inner.as_mut() {
            Some(inner) if self.owner.is_none() => inner.background(store),
            _ => None,
        }
    }

    fn background_landed(
        &mut self,
        store: &Store,
        outcome: Outcome,
    ) -> Result<Option<Request>, DataError> {
        match self.inner.as_mut() {
            Some(inner) if self.owner.is_none() => inner.background_landed(store, outcome),
            _ => Ok(None),
        }
    }

    fn keeps_sent(&self, fetch: u64) -> bool {
        self.inner.as_ref().is_some_and(|s| s.keeps_sent(fetch))
    }

    // Inline only: an owner thread runs a turn to its end.
    fn timer_before_reply(
        &mut self,
        store: &Store,
        in_flight: InFlight<'_>,
        fetch: Option<u64>,
    ) -> Option<(u64, Request)> {
        match self.owner {
            Some(_) => None,
            None => self
                .inner
                .as_mut()?
                .timer_before_reply(store, in_flight, fetch),
        }
    }

    fn keep_sent(
        &mut self,
        store: &Store,
        let_go: &[InFlight<'_>],
        refused: bool,
    ) -> Vec<Option<u64>> {
        let Some(owner) = self.owner.clone() else {
            return self.inner.as_mut().map_or_else(
                || vec![None; let_go.len()],
                |s| s.keep_sent(store, let_go, refused),
            );
        };
        let kept = let_go
            .iter()
            .map(|f| {
                let child = f.fetch?;
                if !self
                    .sent
                    .remove(&(key(Some(f.target), f.source, f.args), child))
                {
                    return None;
                }
                let token = self.token().ok()?;
                self.kept.insert(token, Some(child));
                Some(token)
            })
            .collect();
        let calls = let_go
            .iter()
            .map(|f| {
                (
                    (f.target, f.source.to_owned(), encode_args(f.args)),
                    f.fetch,
                )
            })
            .collect();
        let unsent = owner.lock().unwrap().turn(Job::Keep {
            calls,
            snapshot: envelope::snapshot(store, &self.grants),
            refused,
        });
        drop(unsent);
        kept
    }

    fn module_delivery(
        &mut self,
        store: &mut Store,
        token: u64,
        outcome: Outcome,
    ) -> Result<Option<Request>, DataError> {
        let Some(owner) = self.owner.clone() else {
            return self.here()?.module_delivery(store, token, outcome);
        };
        let child = self
            .kept
            .remove(&token)
            .ok_or_else(|| unavailable("unknown kept worker reply"))?;
        let Some(child) = child else {
            envelope::apply(outcome, store, &mut self.logs)?;
            return Ok(None);
        };
        let continuation = self.token()?;
        let slot = Arc::new(Mutex::new(None));
        self.deliveries.insert(continuation, slot.clone());
        self.kept.insert(token, None);
        let wake = self.abort_wake.clone();
        let reply = Reply::new(move |outcome| {
            *slot.lock().unwrap() = Some(outcome);
            if let Some(wake) = wake.lock().unwrap().clone() {
                wake();
            }
        });
        let unsent = owner.lock().unwrap().turn(Job::KeptReply {
            token: child,
            outcome,
            snapshot: envelope::snapshot(store, &self.grants),
            clock: store.clock_ms(),
            reply,
        });
        drop(unsent);
        Ok(Some(Request::continuation(continuation)))
    }

    fn module_landed(
        &mut self,
        store: &mut Store,
        token: u64,
        outcome: Outcome,
    ) -> Result<(), DataError> {
        if self.owner.is_some() {
            return Err(unavailable("a worker reply needs module_delivery"));
        }
        self.here()?.module_landed(store, token, outcome)
    }

    fn background_state(&self) -> Option<exact_engine_api::host_seams::BackgroundState> {
        match self.inner.as_ref() {
            Some(inner) if self.owner.is_none() => inner.background_state(),
            _ => None,
        }
    }

    /// A replacement keeps its placement (LLP 1027.002 §6). A moved source
    /// has no `Self` left here to pair; a built one is replaced through its
    /// template.
    fn replacement(&self, plan: &[u8], receipt: &str, module: Vec<u8>) -> Result<Self, DataError> {
        match (&self.inner, &self.spawn) {
            (Some(inner), Spawn::Build(build)) => Ok(Self::with_spawn(
                inner.replacement(plan, receipt, module)?,
                self.placement,
                Spawn::Build(*build),
            )),
            (Some(inner), Spawn::Move(moved)) => Ok(Self::with_spawn(
                inner.replacement(plan, receipt, module)?,
                self.placement,
                Spawn::Move(*moved),
            )),
            (None, _) => Err(unavailable(
                "a placed source is binary-bound once on its owner; rebuild it",
            )),
        }
    }
}

impl<D> Drop for Placed<D> {
    fn drop(&mut self) {
        // A built source's waiter observes retirement without needing its
        // owner to return first. No queued turn starts after retirement.
        self.retired.store(true, Ordering::Release);
        self.owner.take();
    }
}

#[cfg(test)]
#[path = "placed_tests.rs"]
mod tests;
