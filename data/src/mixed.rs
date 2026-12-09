//! Explicit source ownership across two executors, without depending on either engine.
//! @ref LLP 1027 D8 / LLP 1027.001 / LLP 1029.000 — paired replacement.
//! @ref LLP 1027.002 D3 — the ordered set: every child that shares a
//! `secret.keep` name with a worker child takes its turns one at a time,
//! each against the store as committed at dispatch.

#[cfg(test)]
mod delivery_tests;
mod turns;

use crate::envelope;
use exact_data_seam::{
    Answer, DataError, DataSource, Dispatch, InFlight, Interrupt, Outcome, Placement, Request,
    Store, Target, Work,
};
use exact_plan::{Plan, Value};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

type Retain<R> = fn(&R) -> Result<R, DataError>;

/// A call an ordered member recorded, to run at dispatch.
enum Recorded {
    /// The worker already recorded its resume while parsing a timer yield.
    WorkerTurn { key: Key, child: u64 },
    Answer {
        rust: bool,
        target: Option<Target>,
        source: String,
        args: Vec<Value>,
    },
    Resume {
        continuation: Option<u64>,
        fetch: Option<u64>,
        rust: bool,
        target: Option<Target>,
        source: String,
        args: Vec<Value>,
        outcome: Outcome,
    },
}

/// What a parked ordered call waits for: its turn's envelope, or the host's
/// outcome for the request its turn yielded.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Turn(u64),
    Yielded(Option<u64>),
}

/// A call's stages are keyed by the runner's target when it named one,
/// then by owner, source and arguments: two targets asking one source with
/// equal arguments are two calls.
type Key = (bool, Option<Target>, String, Vec<u8>);

fn key(rust: bool, target: Option<Target>, source: &str, args: &[Value]) -> Key {
    let mut bytes = Vec::new();
    for a in args {
        bytes.extend(a.to_bytes());
    }
    (rust, target, source.to_string(), bytes)
}

fn recorded_key(recorded: &Recorded) -> Key {
    match recorded {
        Recorded::WorkerTurn { key, .. } => key.clone(),
        Recorded::Answer {
            rust,
            target,
            source,
            args,
        }
        | Recorded::Resume {
            rust,
            target,
            source,
            args,
            ..
        } => key(*rust, *target, source, args),
    }
}

/// One ordered set (LLP 1027.002 D3, change 2): its members, the turn it
/// has reserved, and the calls waiting behind it, in order.
struct Set {
    held: VecDeque<u64>,
    /// What the set is reserved for. Whatever ends it frees the set: a reply
    /// the runner drops (its request let go) would otherwise leave the set
    /// waiting forever.
    running: Option<Running>,
}

impl Set {
    fn busy(&self) -> bool {
        self.running.is_some()
    }
}

/// What reserves a set: a recorded call's turn, or a kept reply's delivery,
/// from its first module turn until its last outcome is delivered.
enum Running {
    Turn(Turn),
    /// The JavaScript child's delivery of the kept request `kept`.
    Delivery {
        kept: u64,
    },
}

impl Running {
    fn rust(&self) -> bool {
        match self {
            Running::Turn(turn) => turn.key.0,
            Running::Delivery { .. } => false,
        }
    }

    fn turn(&self) -> Option<&Turn> {
        match self {
            Running::Turn(turn) => Some(turn),
            Running::Delivery { .. } => None,
        }
    }
}

/// A set's reserved turn: the token this composer handed out for it, its
/// call's key, and the child's own token once the child hands one out.
struct Turn {
    token: u64,
    key: Key,
    child: Option<u64>,
}

/// A delivery's next turn, under a token of this composer's: the child's
/// continuation and the kept request. It stays until that turn's outcome is
/// delivered, or the delivery ends.
#[derive(Clone, Copy)]
struct Route {
    child: u64,
    kept: u64,
    /// The child has run its continuation: a second dispatch is missing.
    /// The child still holds its delivery until the outcome is delivered
    /// or the route is discarded.
    dispatched: bool,
}

/// Two data executors with disjoint, declared source names and one app identity.
/// Each child retains its own grants; hosts receive their union. Construction
/// never probes an answer to discover ownership, so writes cannot happen twice.
pub struct Mixed<J, R> {
    javascript: J,
    rust: R,
    generations: [Option<exact_data_seam::ModuleInstance>; 2],
    sources: BTreeMap<String, bool>,
    javascript_reached: bool,
    app_id: String,
    grants: String,
    revision: String,
    retain_rust: Option<Retain<R>>,
    // The last bit keeps a tool reply's child token through dispatch.
    continuations: BTreeMap<u64, (bool, u64, bool)>,
    next_continuation: u64,
    /// The ordered sets a worker child makes (none when both children are
    /// on `main`), and which set each child belongs to.
    sets: Vec<Set>,
    set_of: [Option<usize>; 2],
    recorded: BTreeMap<u64, (usize, Recorded)>,
    /// A delivery's first module turn, under a token of this composer's:
    /// the kept request and the outcome handed over, taken when the turn
    /// starts. The token stays until the turn's outcome is delivered, so a
    /// discard of it can still end the delivery.
    deliveries: BTreeMap<u64, (u64, Option<Outcome>)>,
    /// The child's continuation a delivery's first turn yielded, by kept
    /// request, until its envelope is routed: the envelope alone carries
    /// it, so a delivery ending first lets it go here.
    delivery_children: BTreeMap<u64, u64>,
    delivery_waiters: HashSet<u64>,
    delivery_phases: BTreeMap<u64, bool>,
    delivery_routes: BTreeMap<u64, Route>,
    stages: HashMap<(Key, Option<u64>), VecDeque<Stage>>,
    logs: Vec<String>,
    more: HashMap<Target, Vec<Request>>,
    /// The sources whose overlay a worker owns, said once each.
    told_overlay: BTreeSet<String>,
}

fn unavailable(message: impl Into<String>) -> DataError {
    DataError::Unavailable(message.into())
}

fn kept_names(grants: &str) -> BTreeSet<String> {
    Store::new(grants, []).granted().iter().cloned().collect()
}

impl<J: DataSource, R: DataSource> Mixed<J, R> {
    #[cfg(test)]
    pub(crate) fn staged_keys(&self) -> usize {
        self.stages.len()
    }

    /// Require a complete JavaScript/Rust pair for every replacement.
    pub fn new(
        javascript: J,
        rust: R,
        javascript_sources: &[&str],
        rust_sources: &[&str],
    ) -> Result<Self, DataError> {
        let mut sources = BTreeMap::new();
        for (names, owner) in [(javascript_sources, false), (rust_sources, true)] {
            for name in names {
                if name.is_empty() || sources.insert((*name).into(), owner).is_some() {
                    return Err(unavailable(format!(
                        "duplicate or empty data source: {name}"
                    )));
                }
            }
        }
        Self::construct(javascript, rust, sources, None)
    }

    /// Disable Rust replacement and explicitly preserve its state when replacing
    /// JavaScript. `retain` must make an isolated candidate (for example a clone);
    /// it must not reset live state or share mutable state with validation.
    pub fn with_embedded_rust(mut self, retain: Retain<R>) -> Self {
        self.retain_rust = Some(retain);
        self
    }

    fn construct(
        javascript: J,
        rust: R,
        sources: BTreeMap<String, bool>,
        retain_rust: Option<Retain<R>>,
    ) -> Result<Self, DataError> {
        if javascript.app_id() != rust.app_id() {
            return Err(unavailable(
                "mixed executors must declare the same app identity",
            ));
        }
        let app_id = javascript.app_id().into();
        let grants = [javascript.grants(), rust.grants()]
            .into_iter()
            .flat_map(str::lines)
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join("\n");
        // If Rust adds no capabilities, retain the existing JS receipt spelling.
        // Otherwise the union is deterministic; each child keeps its own spelling.
        let grants = if grants.lines().all(|line| {
            javascript
                .grants()
                .lines()
                .map(str::trim)
                .any(|grant| grant == line)
        }) {
            javascript.grants().to_owned()
        } else {
            grants
        };
        let revision = format!(
            "mixed:{}",
            serde_json::to_string(&(javascript.revision(), rust.revision())).unwrap()
        );
        // The ordered sets (LLP 1027.002 D3, change 2): a worker child is a
        // set; a main child joins it when their `secret.keep` names overlap,
        // since the Store is the only state the ordering protects. Two
        // workers with disjoint names are two sets that run concurrently.
        let workers = [
            javascript.placement() == Placement::Worker,
            rust.placement() == Placement::Worker,
        ];
        let overlap = !kept_names(javascript.grants()).is_disjoint(&kept_names(rust.grants()));
        let mut sets = Vec::new();
        let mut set_of = [None, None];
        if workers.iter().any(|w| *w) {
            if overlap {
                sets.push(Set {
                    held: VecDeque::new(),
                    running: None,
                });
                set_of = [Some(0), Some(0)];
            } else {
                for (i, worker) in workers.iter().enumerate() {
                    if *worker {
                        set_of[i] = Some(sets.len());
                        sets.push(Set {
                            held: VecDeque::new(),
                            running: None,
                        });
                    }
                }
            }
        }
        let generations = [&javascript as &dyn DataSource, &rust as &dyn DataSource]
            .map(|s| s.module_identity("").map(|m| m.instance()));
        Ok(Self {
            generations,
            javascript,
            rust,
            sources,
            javascript_reached: true,
            app_id,
            grants,
            revision,
            retain_rust,
            continuations: BTreeMap::new(),
            next_continuation: 1,
            sets,
            set_of,
            recorded: BTreeMap::new(),
            deliveries: BTreeMap::new(),
            delivery_children: BTreeMap::new(),
            delivery_waiters: HashSet::new(),
            delivery_phases: BTreeMap::new(),
            delivery_routes: BTreeMap::new(),
            stages: HashMap::new(),
            logs: Vec::new(),
            more: HashMap::new(),
            told_overlay: BTreeSet::new(),
        })
    }

    fn owner(&self, source: &str) -> Result<bool, DataError> {
        self.sources
            .get(source)
            .copied()
            .ok_or_else(|| DataError::UnknownSource(source.into()))
    }

    fn canvas_source(&mut self, surface: &str) -> &mut dyn DataSource {
        if self
            .javascript
            .canvas_surfaces()
            .iter()
            .any(|(name, _)| name == surface)
        {
            &mut self.javascript
        } else {
            &mut self.rust
        }
    }

    fn token(&mut self) -> Result<u64, DataError> {
        let token = self.next_continuation;
        self.next_continuation = token
            .checked_add(1)
            .ok_or_else(|| unavailable("mixed continuation tokens exhausted"))?;
        Ok(token)
    }

    fn child_grants(&self, rust: bool) -> String {
        if rust {
            self.rust.grants().to_owned()
        } else {
            self.javascript.grants().to_owned()
        }
    }

    fn child_placement(&self, rust: bool) -> Placement {
        if rust {
            self.rust.placement()
        } else {
            self.javascript.placement()
        }
    }

    fn route_answer(
        &mut self,
        rust: bool,
        mut answer: Answer,
        tool: bool,
    ) -> Result<Answer, DataError> {
        if let Answer::Later(request) = &mut answer {
            let grants = if rust {
                self.rust.grants()
            } else {
                self.javascript.grants()
            };
            if let Some(scope) = &request.grants {
                if scope.lines().map(str::trim).any(|line| {
                    !line.is_empty() && !grants.lines().map(str::trim).any(|grant| grant == line)
                }) {
                    return Err(unavailable("nested request exceeds its executor's grants"));
                }
            } else {
                request.grants = Some(grants.into());
            }
            if let Some(child) = request.continuation {
                let token = self.token()?;
                self.continuations.insert(token, (rust, child, tool));
                request.continuation = Some(token);
            }
        }
        Ok(answer)
    }

    fn route_set(
        &mut self,
        rust: bool,
        target: Option<Target>,
        answer: Answer,
        tool: bool,
    ) -> Result<Answer, DataError> {
        let answer = self.route_answer(rust, answer, tool)?;
        if let (Some(target), Answer::Later(_)) = (target, &answer) {
            let requests = if rust {
                self.rust.more_for(target)
            } else {
                self.javascript.more_for(target)
            };
            let mut more = Vec::new();
            for request in requests {
                if let Answer::Later(request) =
                    self.route_answer(rust, Answer::Later(request), tool)?
                {
                    more.push(request);
                }
            }
            if !more.is_empty() {
                self.more.insert(target, more);
            }
        }
        Ok(answer)
    }

    /// Record an ordered member's call; it runs at dispatch, one turn at a
    /// time per set, against the store as committed then.
    fn record(&mut self, set: usize, k: Key, recorded: Recorded) -> Result<Answer, DataError> {
        let instance = self.generations[k.0 as usize].clone();
        let token = self.token()?;
        let fetch = match &recorded {
            Recorded::Resume { fetch, .. } => *fetch,
            _ => None,
        };
        self.recorded.insert(token, (set, recorded));
        self.stages
            .entry((k, fetch))
            .or_default()
            .push_back(Stage::Turn(token));
        let mut request = Request::continuation(token);
        request.fetch = fetch;
        request.module = instance;
        Ok(Answer::Later(request))
    }

    /// Start a recorded turn: a worker child records and dispatches its own
    /// job; a main child computes here, now, against a snapshot, and its
    /// envelope goes round through the host like any other reply.
    fn start(&mut self, set: usize, token: u64, store: &Store) -> Dispatch {
        let Some((_, recorded)) = self.recorded.remove(&token) else {
            return Dispatch::Missing;
        };
        let rust = match &recorded {
            Recorded::WorkerTurn { key, .. } => key.0,
            Recorded::Answer { rust, .. } | Recorded::Resume { rust, .. } => *rust,
        };
        self.sets[set].running = Some(Running::Turn(Turn {
            token,
            key: recorded_key(&recorded),
            child: None,
        }));
        let grants = self.child_grants(rust);
        if self.child_placement(rust) == Placement::Worker {
            let mut scratch = Store::new(&grants, []);
            let answer = match recorded {
                Recorded::WorkerTurn { child, .. } => {
                    Ok(Answer::Later(Request::continuation(child)))
                }
                Recorded::Answer {
                    target,
                    source,
                    args,
                    ..
                } => self.child_answer(rust, target, &mut scratch, &source, &args),
                Recorded::Resume {
                    target,
                    source,
                    args,
                    outcome,
                    fetch,
                    continuation,
                    ..
                } => self
                    .child_parse_fetch(
                        rust,
                        target,
                        (fetch, continuation),
                        &mut scratch,
                        &source,
                        &args,
                        outcome,
                    )
                    .and_then(|answer| {
                        answer.ok_or_else(|| unavailable("a worker turn was expected"))
                    }),
            };
            return match answer {
                // A long poll on a member's own work (LLP 1016.000 D8): no request a host could run, so the
                // answer fails as the member's own refusal would.
                Ok(Answer::Later(request)) if request.long_poll_refusal().is_some() => {
                    let why = request.long_poll_refusal().unwrap_or_default();
                    if let Some(child) = request.continuation {
                        if rust {
                            self.rust.discard(child);
                        } else {
                            self.javascript.discard(child);
                        }
                    }
                    let outcome = envelope::encode(
                        Err(DataError::Unavailable(why.into())),
                        &mut scratch,
                        Vec::new(),
                    );
                    Dispatch::Run(Work::Now(Box::new(move || outcome)))
                }
                Ok(Answer::Later(request)) if request.continuation.is_some() => {
                    let child = request.continuation.expect("checked");
                    if let Some(Running::Turn(turn)) = self.sets[set].running.as_mut() {
                        turn.child = Some(child);
                    }
                    let dispatch = if rust {
                        self.rust.dispatch(child, store)
                    } else {
                        self.javascript.dispatch(child, store)
                    };
                    if matches!(dispatch, Dispatch::Missing | Dispatch::Held) {
                        self.sets[set].running = None;
                    }
                    dispatch
                }
                // A worker child that answered at once (or refused): its
                // reply still goes round as an envelope, so the turn ends
                // where every turn ends.
                other => {
                    let outcome = envelope::encode(other, &mut scratch, Vec::new());
                    Dispatch::Run(Work::Now(Box::new(move || outcome)))
                }
            };
        }
        let mut local = Store::new(&grants, envelope::snapshot(store, &grants));
        local.set_clock_ms(store.clock_ms());
        let result = match recorded {
            Recorded::WorkerTurn { .. } => unreachable!("a worker turn belongs to a worker"),
            Recorded::Answer {
                target,
                source,
                args,
                ..
            } => self
                .child_answer(rust, target, &mut local, &source, &args)
                .map(Some),
            Recorded::Resume {
                target,
                source,
                args,
                outcome,
                fetch,
                continuation,
                ..
            } => self.child_parse_fetch(
                rust,
                target,
                (fetch, continuation),
                &mut local,
                &source,
                &args,
                outcome,
            ),
        };
        let outcome = envelope::encode_optional(result, vec![], &mut local, Vec::new());
        Dispatch::Run(Work::Now(Box::new(move || outcome)))
    }

    /// Envelope lines plus each member's journal (LLP 1012, LLP 1097 D8).
    /// The JavaScript child's trait path carries its storage journal; a
    /// worker child keeps its own and is not a member here.
    pub fn take_logs(&mut self) -> Vec<String> {
        let mut lines = std::mem::take(&mut self.logs);
        lines.extend(DataSource::take_logs(&mut self.javascript));
        lines.extend(DataSource::take_logs(&mut self.rust));
        lines
    }
}

impl<J: DataSource, R: DataSource> exact_data_seam::DataSourceWrapper for Mixed<J, R> {
    fn prepare_snapshot(
        &mut self,
        module: Option<exact_data_seam::SnapshotModule<'_>>,
        deadline: std::time::Instant,
    ) -> Result<(), DataError> {
        self.javascript.prepare_snapshot(module, deadline)?;
        self.rust.prepare_snapshot(None, deadline)
    }

    fn take_storage_changed(&mut self) -> bool {
        self.javascript.take_storage_changed() | self.rust.take_storage_changed()
    }

    fn note_storage_changed(&mut self) {
        self.javascript.note_storage_changed();
        self.rust.note_storage_changed();
    }

    fn set_document_owner(&mut self, owner: u64) {
        self.javascript.set_document_owner(owner);
        self.rust.set_document_owner(owner);
    }

    fn render_web(&mut self) {
        self.javascript.render_web();
        self.rust.render_web();
    }

    fn take_logs(&mut self) -> Vec<String> {
        Mixed::take_logs(self)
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
        let rust = self.owner(source)?;
        if self.set_of[rust as usize].is_some() {
            return self
                .parse_with_request(None, (fetch, continuation), store, source, args, outcome)?
                .ok_or_else(|| unavailable("the tool still has requests in flight"));
        }
        let child = continuation
            .and_then(|token| self.continuations.remove(&token).map(|(_, child, _)| child));
        if continuation.is_some() && child.is_none() {
            return Err(unavailable("the tool continuation is no longer in flight"));
        }
        let grants = self.child_grants(rust);
        let answer = store.with_grants(&grants, |store| {
            if rust {
                self.rust
                    .parse_tool(fetch, child, store, source, args, outcome)
            } else {
                self.javascript
                    .parse_tool(fetch, child, store, source, args, outcome)
            }
        })?;
        self.route_set(rust, None, answer, true)
    }

    fn module_identity(&self, source: &str) -> Option<exact_data_seam::ModuleIdentity> {
        if source.is_empty() || !self.owner(source).ok()? {
            self.javascript.module_identity(source)
        } else {
            self.rust.module_identity(source)
        }
    }

    fn take_aborted(&mut self) -> Vec<u64> {
        let mut aborted = DataSource::take_aborted(&mut self.javascript);
        aborted.extend(DataSource::take_aborted(&mut self.rust));
        self.sync_generations();
        aborted
    }
    fn abort_wake(&mut self, wake: std::sync::Arc<dyn Fn() + Send + Sync>) {
        DataSource::abort_wake(&mut self.javascript, wake.clone());
        DataSource::abort_wake(&mut self.rust, wake);
    }

    fn placement(&self) -> Placement {
        if self.sets.is_empty() {
            Placement::Main
        } else {
            Placement::Worker
        }
    }

    fn preload(&self) -> Result<bool, DataError> {
        let javascript = !self.javascript_reached || self.javascript.preload()?;
        let rust = self.rust.preload()?;
        Ok(javascript && rust)
    }
    /// Wakes when either loading half finishes, so a failure in one is seen
    /// while the other still loads.
    fn when_preloaded(&self, wake: Box<dyn FnOnce() + Send>) {
        if !self.javascript_reached {
            return self.rust.when_preloaded(wake);
        }
        match (self.javascript.preload(), self.rust.preload()) {
            (Ok(false), Ok(false)) => {
                type Wake = Box<dyn FnOnce() + Send>;
                let once = std::sync::Arc::new(std::sync::Mutex::new(Some(wake)));
                let fire = |once: std::sync::Arc<std::sync::Mutex<Option<Wake>>>| -> Wake {
                    Box::new(move || {
                        let wake = once.lock().unwrap_or_else(|e| e.into_inner()).take();
                        if let Some(wake) = wake {
                            wake()
                        }
                    })
                };
                self.javascript.when_preloaded(fire(once.clone()));
                self.rust.when_preloaded(fire(once));
            }
            (Ok(false), Ok(true)) => self.javascript.when_preloaded(wake),
            (Ok(true), Ok(false)) => self.rust.when_preloaded(wake),
            _ => wake(),
        }
    }
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        if self.owner(source)? {
            self.rust.query(source, args)
        } else {
            self.javascript.query(source, args)
        }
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

    /// The owning child's overlay, called synchronously: one in an ordered set (a
    /// worker's) cannot be, and shows the answer.
    fn overlay(
        &mut self,
        source: &str,
        args: &[Value],
        answer: &Value,
        writes: &[exact_data_seam::Write<'_>],
    ) -> Result<Option<exact_data_seam::Overlaid>, DataError> {
        let rust = self.owner(source)?;
        // A child on another thread can't be called synchronously; one on main that
        // only shares ordering with a worker can.
        if self.set_of[rust as usize].is_some() && self.child_placement(rust) != Placement::Main {
            if self.told_overlay.insert(source.to_string()) {
                self.logs.push(format!(
                    "overlay: {source} runs on its owner thread, so its writes show when answered"
                ));
            }
            return Ok(None);
        }
        if rust {
            self.rust.overlay(source, args, answer, writes)
        } else {
            self.javascript.overlay(source, args, answer, writes)
        }
    }

    fn more_for(&mut self, target: Target) -> Vec<Request> {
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

    fn host_continuation(&self, token: u64) -> bool {
        self.continuations
            .get(&token)
            .is_some_and(|(rust, child, _)| {
                if *rust {
                    self.rust.host_continuation(*child)
                } else {
                    self.javascript.host_continuation(*child)
                }
            })
    }

    fn dispatch(&mut self, token: u64, store: &Store) -> Dispatch {
        if self.deliveries.contains_key(&token) {
            return self.start_delivery(token, store);
        }
        if let Some(route) = self.delivery_routes.get(&token).copied() {
            // A turn runs once; its route stays until its outcome lands.
            if route.dispatched {
                return Dispatch::Missing;
            }
            let dispatch = self.javascript.dispatch(route.child, store);
            self.routed(token, &dispatch);
            return dispatch;
        }
        // Background work is the JavaScript child's (LLP 1097 D5).
        if token == exact_data_seam::BACKGROUND {
            return self.javascript.dispatch(token, store);
        }
        if let Some((set, _)) = self.recorded.get(&token) {
            let set = *set;
            if self.sets[set].busy() {
                self.sets[set].held.push_back(token);
                return Dispatch::Held;
            }
            return self.start(set, token, store);
        }
        let Some((rust, child, tool)) = self.continuations.get(&token).copied() else {
            return Dispatch::Missing;
        };
        let dispatch = if rust {
            self.rust.dispatch(child, store)
        } else {
            self.javascript.dispatch(child, store)
        };
        if !tool && !matches!(dispatch, Dispatch::Held) {
            self.continuations.remove(&token);
        }
        dispatch
    }

    fn release(&mut self, store: &Store) -> Vec<(u64, Dispatch)> {
        let mut released = Vec::new();
        self.release_sets(store, &mut released);
        // A child's own held work, under the tokens this composer handed out.
        for rust in [false, true] {
            let inner = if rust {
                self.rust.release(store)
            } else {
                self.javascript.release(store)
            };
            for (child, dispatch) in inner {
                if !rust {
                    if let Some(outer) = self
                        .delivery_routes
                        .iter()
                        .find(|(_, route)| route.child == child && !route.dispatched)
                        .map(|(outer, _)| *outer)
                    {
                        self.routed(outer, &dispatch);
                        released.push((outer, dispatch));
                        continue;
                    }
                }
                let outer = self
                    .continuations
                    .iter()
                    .find(|(_, (r, c, _))| *r == rust && *c == child)
                    .map(|(outer, _)| *outer);
                if let Some(outer) = outer {
                    if !self.continuations[&outer].2 && !matches!(dispatch, Dispatch::Held) {
                        self.continuations.remove(&outer);
                    }
                    released.push((outer, dispatch));
                }
            }
        }
        released
    }

    /// What the runner still has in flight, after a commit that let
    /// requests go (LLP 1016 D5). A recorded call, held turn or routed
    /// continuation whose token isn't in flight was replaced or let go, and
    /// is dropped. A key no longer in flight loses its stages; one whose
    /// in-flight request is a newer call recorded here keeps that call's
    /// stage alone. A set whose reserved turn was let go — its key gone, or
    /// its request replaced by a newer call (a refresh with equal arguments)
    /// — is free: the runner drops that turn's reply, so nothing else would
    /// end it. The running turn is judged by key and by the calls recorded
    /// here, never by its own token, which a forwarder above can't translate
    /// once dispatched. Each child hears what is in flight in its own tokens.
    fn forgotten(&mut self, store: &exact_data_seam::Store, in_flight: &[InFlight<'_>]) {
        let tokens: HashSet<u64> = in_flight.iter().filter_map(|f| f.continuation).collect();
        self.recorded
            .retain(|token, (_, call)| recorded_key(call).1.is_none() || tokens.contains(token));
        self.continuations
            .retain(|token, (_, _, tool)| *tool || tokens.contains(token));
        let recorded: HashSet<u64> = self
            .recorded
            .iter()
            .filter(|(_, (_, call))| matches!(call, Recorded::Answer { .. }))
            .map(|(token, _)| *token)
            .collect();
        let live: HashMap<Key, Option<u64>> = in_flight
            .iter()
            .filter_map(|f| {
                let rust = self.owner(f.source).ok()?;
                Some((key(rust, Some(f.target), f.source, f.args), f.continuation))
            })
            .collect();
        let newer = |k: &Key| matches!(live.get(k), Some(Some(t)) if recorded.contains(t));
        self.stages.retain(|(k, fetch), _| {
            k.1.is_none() || live.contains_key(k) && (!newer(k) || fetch.is_none())
        });
        for ((k, _), stages) in self.stages.iter_mut() {
            if k.1.is_some() && newer(k) {
                stages.clear();
                stages.push_back(Stage::Turn(live[k].expect("a recorded call")));
            }
        }
        for set in &mut self.sets {
            set.held
                .retain(|token| tokens.contains(token) || self.recorded.contains_key(token));
            let let_go = set
                .running
                .as_ref()
                .and_then(Running::turn)
                .is_some_and(|turn| {
                    turn.key.1.is_some()
                        && match live.get(&turn.key) {
                            None => true,
                            Some(Some(t)) => *t != turn.token && recorded.contains(t),
                            Some(None) => false,
                        }
                });
            if let_go {
                set.running = None;
            }
        }
        let running: HashMap<u64, Option<u64>> = self
            .sets
            .iter()
            .filter_map(|set| set.running.as_ref()?.turn())
            .map(|turn| (turn.token, turn.child))
            .collect();
        for rust in [false, true] {
            let view: Vec<InFlight<'_>> = in_flight
                .iter()
                .filter(|f| self.owner(f.source).ok() == Some(rust))
                .filter_map(|f| {
                    let continuation = match f.continuation {
                        None => None,
                        Some(t) => match (
                            self.continuations.get(&t),
                            self.recorded.get(&t),
                            running.get(&t),
                        ) {
                            (Some((owner, child, _)), _, _) => (*owner == rust).then_some(*child),
                            (_, Some((_, Recorded::WorkerTurn { child, .. })), _) => Some(*child),
                            // A call recorded here that the child hasn't seen:
                            // what the child still holds for its key is stale.
                            (_, Some((_, Recorded::Answer { .. })), _) => return None,
                            (_, _, Some(child)) => *child,
                            _ => None,
                        },
                    };
                    Some(InFlight { continuation, ..*f })
                })
                .collect();
            let grants = self.child_grants(rust);
            let mut local = store.clone();
            local.with_grants(&grants, |scoped| {
                if rust {
                    self.rust.forgotten(scoped, &view);
                } else {
                    self.javascript.forgotten(scoped, &view);
                }
            });
        }
    }

    fn discard(&mut self, token: u64) {
        // A delivery let go, waiting or under way, ends.
        if let Some((kept, _)) = self.deliveries.get(&token) {
            let kept = *kept;
            self.end_delivery(kept);
            return;
        }
        // The child holds a routed turn until its outcome is delivered, run
        // or not: ending the delivery lets it go.
        if let Some(route) = self.delivery_routes.get(&token).copied() {
            self.end_delivery(route.kept);
            return;
        }
        for set in &mut self.sets {
            set.held.retain(|t| *t != token);
            if set
                .running
                .as_ref()
                .and_then(Running::turn)
                .is_some_and(|turn| turn.token == token)
            {
                let Some(Running::Turn(running)) = set.running.take() else {
                    unreachable!("checked")
                };
                self.stages.retain(|(key, _), _| *key != running.key);
                if let Some(child) = running.child {
                    if running.key.0 {
                        self.rust.discard(child);
                    } else {
                        self.javascript.discard(child);
                    }
                }
            }
        }
        match self.recorded.remove(&token) {
            Some((_, recorded)) => {
                if let Recorded::WorkerTurn { key, child } = &recorded {
                    if key.0 {
                        self.rust.discard(*child);
                    } else {
                        self.javascript.discard(*child);
                    }
                }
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
                if let Some((rust, child, _)) = self.continuations.remove(&token) {
                    if rust {
                        self.rust.discard(child);
                    } else {
                        self.javascript.discard(child);
                    }
                }
            }
        }
    }

    fn app_id(&self) -> &str {
        &self.app_id
    }
    fn launch(&self) -> Option<exact_data_seam::request::Launch> {
        self.rust.launch()
    }
    fn preloads(&self) -> &[exact_data_seam::request::Preload] {
        if self.javascript.preloads().is_empty() {
            self.rust.preloads()
        } else {
            self.javascript.preloads()
        }
    }

    fn grants(&self) -> &str {
        &self.grants
    }
    fn revision(&self) -> Option<&str> {
        Some(&self.revision)
    }
    fn ready(&self) -> bool {
        (!self.javascript_reached || self.javascript.ready()) && self.rust.ready()
    }

    /// Both halves' rosters (LLP 1056 D1); a name in both is the bake's
    /// refusal, and the TypeScript half's here.
    fn canvas_surfaces(&self) -> Vec<(String, usize)> {
        let mut all = self.javascript.canvas_surfaces();
        for s in self.rust.canvas_surfaces() {
            if !all.iter().any(|(n, _)| *n == s.0) {
                all.push(s);
            }
        }
        all
    }

    fn draw_2d(
        &mut self,
        surface: &str,
        args: &[Value],
        ctx: &exact_data_seam::exact_canvas::Context2d,
        frame: &exact_data_seam::exact_canvas::Frame,
    ) -> Result<bool, exact_data_seam::exact_canvas::DrawError> {
        self.canvas_source(surface)
            .draw_2d(surface, args, ctx, frame)
    }

    fn draw(
        &mut self,
        request: &exact_data_seam::DrawRequest<'_>,
        ctx: &exact_data_seam::exact_canvas::Context2d,
    ) -> exact_data_seam::Drawn {
        self.canvas_source(request.surface).draw(request, ctx)
    }

    fn canvases_retired(&mut self, retired: &[(u64, u32)]) {
        self.javascript.canvases_retired(retired);
        self.rust.canvases_retired(retired);
    }

    /// Stops whichever child is running a call.
    /// Only TypeScript calls `native.later`; a Rust source calls its own code.
    fn native(&self) -> Option<exact_data_seam::Native> {
        self.javascript.native()
    }

    fn interrupt(&self) -> Option<Interrupt> {
        match (self.javascript.interrupt(), self.rust.interrupt()) {
            (Some(javascript), Some(rust)) => Some(Interrupt::new(move || {
                javascript.trigger();
                rust.trigger();
            })),
            (javascript, rust) => javascript.or(rust),
        }
    }

    fn bind(&mut self, plan: &Plan) {
        self.javascript_reached = plan
            .sources
            .iter()
            .any(|row| self.sources.get(plan.str(row.name)) == Some(&false))
            || plan.surfaces.iter().any(|row| {
                self.javascript
                    .canvas_surfaces()
                    .iter()
                    .any(|(name, _)| name == plan.str(row.name))
            });
        self.javascript.bind(plan);
        self.rust.bind(plan);
    }

    fn adopt(&mut self, source: &str, args: &[Value], value: &Value) {
        match self.owner(source) {
            Ok(true) => self.rust.adopt(source, args, value),
            Ok(false) => self.javascript.adopt(source, args, value),
            Err(_) => {}
        }
    }

    fn activate(&mut self) -> Result<(), DataError> {
        if self.javascript_reached {
            self.javascript.activate()?;
        }
        self.rust.activate()
    }

    fn activate_for_validation(&mut self) -> Result<(), DataError> {
        if self.javascript_reached {
            self.javascript.activate_for_validation()?;
        }
        self.rust.activate_for_validation()
    }

    fn configure_secrets(
        &mut self,
        secrets: std::sync::Arc<dyn exact_data_seam::SharedSecrets>,
    ) -> Result<(), DataError> {
        self.javascript.configure_secrets(secrets.clone())?;
        self.rust.configure_secrets(secrets)
    }

    fn configure_storage(
        &mut self,
        data: std::path::PathBuf,
        cache: std::path::PathBuf,
        temporary: std::path::PathBuf,
    ) -> Result<(), DataError> {
        self.javascript
            .configure_storage(data.clone(), cache.clone(), temporary.clone())?;
        self.rust.configure_storage(data, cache, temporary)
    }

    fn background(&mut self, store: &Store) -> Option<exact_data_seam::Request> {
        self.javascript.background(store)
    }

    fn background_landed(
        &mut self,
        store: &Store,
        outcome: Outcome,
    ) -> Result<Option<exact_data_seam::Request>, DataError> {
        self.javascript.background_landed(store, outcome)
    }

    fn background_state(&self) -> Option<exact_data_seam::BackgroundState> {
        self.javascript.background_state()
    }

    fn keeps_sent(&self, fetch: u64) -> bool {
        self.javascript.keeps_sent(fetch)
    }

    // Each let-go request goes to the child that asked it, and each child
    // hears, as after every `forgotten`, even with none of its own.
    // JavaScript kept replies reserve a turn in their ordered set through
    // module_delivery, just as a live answer does (LLP 1027.002 D3).
    fn keep_sent(
        &mut self,
        store: &Store,
        let_go: &[InFlight<'_>],
        refused: bool,
    ) -> Vec<Option<u64>> {
        let mut kept = vec![None; let_go.len()];
        for rust in [false, true] {
            let mine: Vec<usize> = (0..let_go.len())
                .filter(|&i| self.owner(let_go[i].source).ok() == Some(rust))
                .collect();
            let view: Vec<InFlight<'_>> = mine
                .iter()
                .map(|&i| InFlight {
                    continuation: None,
                    ..let_go[i]
                })
                .collect();
            let tokens = if rust {
                self.rust.keep_sent(store, &view, refused)
            } else {
                // Its calls take their turns in the set, outside any commit.
                self.javascript
                    .keep_sent(store, &view, refused && self.set_of[0].is_none())
            };
            // Only the JavaScript child's tokens reach `module_landed`.
            for (&i, token) in mine.iter().zip(tokens) {
                kept[i] = token.filter(|_| !rust);
            }
        }
        kept
    }

    fn module_delivery(
        &mut self,
        store: &mut Store,
        token: u64,
        outcome: Outcome,
    ) -> Result<Option<Request>, DataError> {
        let grants = self.javascript.grants().to_string();
        if self.set_of[0].is_none() {
            // The routed turn this outcome ends is over, whatever the child
            // makes of it.
            self.settle_turn(token);
            let request = store.with_grants(&grants, |store| {
                self.javascript.module_delivery(store, token, outcome)
            })?;
            return self.route_delivery(token, request);
        }
        let phase = self.delivery_phases.remove(&token);
        if phase.is_some() {
            // The turn this outcome ends is over: its token is let go.
            self.settle_turn(token);
        }
        let result = match phase {
            None => {
                let next = self.token()?;
                self.deliveries.insert(next, (token, Some(outcome)));
                self.delivery_phases.insert(token, false);
                return Ok(Some(Request::continuation(next)));
            }
            Some(false) => {
                let mut logs = Vec::new();
                let answer =
                    store.with_grants(&grants, |store| envelope::apply(outcome, store, &mut logs));
                self.logs.extend(logs);
                answer.map(|answer| match answer {
                    Answer::Now(_) => None,
                    Answer::Later(request) => Some(request),
                })
            }
            Some(true) => store.with_grants(&grants, |store| {
                self.javascript.module_delivery(store, token, outcome)
            }),
        };
        let routed = match result {
            Ok(Some(request)) => self.route_delivery(token, Some(request)),
            other => other,
        };
        match routed {
            Ok(Some(request)) => {
                self.delivery_phases.insert(token, true);
                Ok(Some(request))
            }
            // Delivered, refused or unroutable: the delivery is over.
            other => {
                self.end_delivery(token);
                other
            }
        }
    }

    // An answer's timer outran its own request (LLP 1027.000 D1): the
    // JavaScript child's, outside an ordered set, whose turns are the set's.
    // Its continuation goes out under a token of this composer's.
    fn timer_before_reply(
        &mut self,
        store: &Store,
        in_flight: InFlight<'_>,
        fetch: Option<u64>,
    ) -> Option<(u64, Request)> {
        if self.set_of[0].is_some() || self.owner(in_flight.source).ok() != Some(false) {
            return None;
        }
        let (token, request) = self
            .javascript
            .timer_before_reply(store, in_flight, fetch)?;
        match self.route_answer(false, Answer::Later(request), false) {
            Ok(Answer::Later(request)) => Some((token, request)),
            _ => None,
        }
    }

    // A kept request is the JavaScript child's (LLP 1146 D2): its module
    // turn sees the store through the child's grants, as an answer does.
    fn module_landed(
        &mut self,
        store: &mut Store,
        token: u64,
        outcome: Outcome,
    ) -> Result<(), DataError> {
        let grants = self.javascript.grants().to_string();
        store.with_grants(&grants, |store| {
            self.javascript.module_landed(store, token, outcome)
        })
    }

    fn continuation(&mut self, token: u64) -> Option<Box<dyn FnOnce() -> Outcome + Send>> {
        if token == exact_data_seam::BACKGROUND {
            return self.javascript.continuation(token);
        }
        let (rust, child, tool) = *self.continuations.get(&token)?;
        if !tool {
            self.continuations.remove(&token);
        }
        if rust {
            self.rust.continuation(child)
        } else {
            self.javascript.continuation(child)
        }
    }

    fn replacement(&self, plan: &[u8], receipt: &str, module: Vec<u8>) -> Result<Self, DataError> {
        if receipt.len() > 1024 * 1024
            || module.len() > 32 * 1024 * 1024
            || plan.len() > 32 * 1024 * 1024
        {
            return Err(unavailable("mixed replacement exceeds its byte limit"));
        }
        let metadata: Json = serde_json::from_str(receipt)
            .map_err(|error| unavailable(format!("invalid mixed receipt: {error}")))?;
        let (javascript, rust) = if metadata["kind"] != "mixed" {
            let retain = self.retain_rust.ok_or_else(|| {
                unavailable("mixed replacement requires a paired JavaScript and Rust generation")
            })?;
            if metadata["kind"] == "rust" {
                return Err(unavailable("Rust replacement is disabled for this host"));
            }
            (
                self.javascript.replacement(plan, receipt, module)?,
                retain(&self.rust)?,
            )
        } else {
            if self.retain_rust.is_some() {
                return Err(unavailable("Rust replacement is disabled for this host"));
            }
            if metadata["version"] != 1
                || !metadata["javascript"].is_object()
                || !metadata["rust"].is_object()
                || metadata["rust"]["kind"] != "rust"
            {
                return Err(unavailable("invalid paired mixed receipt"));
            }
            let split = metadata["javascriptBytes"]
                .as_u64()
                .and_then(|length| usize::try_from(length).ok())
                .filter(|length| *length > 0 && *length < module.len())
                .ok_or_else(|| unavailable("invalid paired mixed module boundary"))?;
            (
                self.javascript.replacement(
                    plan,
                    &metadata["javascript"].to_string(),
                    module[..split].to_vec(),
                )?,
                self.rust.replacement(
                    plan,
                    &metadata["rust"].to_string(),
                    module[split..].to_vec(),
                )?,
            )
        };
        if javascript.app_id() != self.javascript.app_id()
            || rust.app_id() != self.rust.app_id()
            || javascript.grants().trim() != self.javascript.grants().trim()
            || rust.grants().trim() != self.rust.grants().trim()
        {
            return Err(unavailable(
                "mixed replacement changes admitted identity or grants",
            ));
        }
        // Placement is carried, never changed by a replacement (LLP
        // 1027.002 §6): the children's placements decide the sets again.
        Self::construct(javascript, rust, self.sources.clone(), self.retain_rust)
    }
}
