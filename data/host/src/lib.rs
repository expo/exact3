//! Optional app storage executor. The runner and portable Rust module own no I/O.
//! @ref LLP 1027.001 D2 — requests travel as values; native work stays on workers.
use exact_engine_api::host_seams::{
    Answer, DataError, DataSource, Dispatch, InFlight, Interrupt, Outcome, Placement, Store, Target,
};
use exact_plan::{Plan, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
};
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(all(test, windows))]
mod windows_native_tests;

/// Host-configured app directories; recorded without opening them.
#[derive(Clone)]
pub struct Directories {
    /// Durable app data.
    pub data: PathBuf,
    /// Evictable cache.
    pub cache: PathBuf,
    /// App temporary files.
    pub temporary: PathBuf,
}

enum Pending {
    /// An answer's continuation, under the token its child handed out.
    Child(u64),
    /// A kept reply's delivery continuation, under its child's token. The
    /// runner holds it as module work, outside what `forgotten` names.
    Delivery(u64),
    #[cfg(not(target_arch = "wasm32"))]
    Storage(Vec<u8>, String),
}

/// A source with optional host-owned storage. Native storage uses the existing
/// host worker. On the web the dedicated request is executed by browser storage.
pub struct Storage<D> {
    source: D,
    document_owner: u64,
    directories: Option<Directories>,
    active: bool,
    effects: bool,
    next: u64,
    pending: BTreeMap<u64, Pending>,
    more: HashMap<Target, Vec<exact_engine_api::host_seams::Request>>,
    alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    storage_changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// A scripted drive (`EXACT_AGENT=1`): storage is the scratch store it
    /// names, else none.
    agent: bool,
    /// Lines for the journal beside the source's own: the first write such a
    /// drive refuses, as a TypeScript source's prelude says it (LLP 1102 §3.17).
    logs: Vec<String>,
    #[cfg(not(target_arch = "wasm32"))]
    told_agent: bool,
}
impl<D> Storage<D> {
    /// Wrap a source without creating storage or starting any thread.
    /// Production default is fail-closed (`agent: false`, LLP 1193 D3).
    pub fn new(source: D) -> Self {
        Self {
            source,
            document_owner: 0,
            directories: None,
            active: false,
            effects: false,
            next: 0,
            pending: BTreeMap::new(),
            more: HashMap::new(),
            alive: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            #[cfg(not(target_arch = "wasm32"))]
            storage_changed: Default::default(),
            agent: false,
            logs: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            told_agent: false,
        }
    }

    /// Explicitly opt this host handle into deterministic agent scratch storage
    /// for development/test drives rather than reading process environment globals.
    pub fn with_agent_mode(mut self, enabled: bool) -> Self {
        self.agent = enabled;
        self
    }
}
impl<D: Default> Default for Storage<D> {
    fn default() -> Self {
        Self::new(D::default())
    }
}
impl<D: DataSource> Storage<D> {
    /// Keeps `pending` under a new token of this executor's.
    fn token(&mut self, pending: Pending) -> Result<u64, DataError> {
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| unavailable("storage token space exhausted"))?;
        self.pending.insert(self.next, pending);
        Ok(self.next)
    }

    fn step_set(
        &mut self,
        target: Target,
        store: &mut Store,
        result: Result<Answer, DataError>,
    ) -> Result<Answer, DataError> {
        let answer = self.step(store, result)?;
        if matches!(answer, Answer::Later(_)) {
            let mut more = Vec::new();
            for request in self.source.more_for(target) {
                if let Answer::Later(request) = self.step(store, Ok(Answer::Later(request)))? {
                    more.push(request);
                }
            }
            self.more.insert(target, more);
        }
        Ok(answer)
    }

    fn step(
        &mut self,
        store: &mut Store,
        result: Result<Answer, DataError>,
    ) -> Result<Answer, DataError> {
        let mut answer = result?;
        if let Answer::Later(request) = &mut answer {
            // Storage becomes a continuation below: a deadline on it is
            // refused, not dropped.
            if let Some(why) = request.timeout_refusal().or(request.long_poll_refusal()) {
                return Err(unavailable(why));
            }
            if request.http != exact_engine_api::host_seams::HttpScheduling::Ordered
                && (request.storage.is_some() || request.continuation.is_some())
            {
                return Err(unavailable("independent scheduling is HTTP-only"));
            }
            if let Some(payload) = &request.storage {
                store.observe_external_read();
                if !self.effects {
                    return Err(unavailable(
                        "storage is unavailable during bake or validation",
                    ));
                }
                exact_data::storage::scope(self.grants(), request.grants.as_deref())
                    .map_err(unavailable)?;
                if payload.len() > exact_data::storage::MAX_BYTES {
                    return Err(unavailable("storage request exceeds its byte limit"));
                }
                std::str::from_utf8(payload)
                    .map_err(|_| unavailable("storage request must be UTF-8"))?;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    // A chosen document or a Windows disk path is not app
                    // storage: it needs no app directories (LLP 1069.010 D1).
                    // A drive that names no scratch store has no directories
                    // either: its request is answered with the web's refusal,
                    // which the module can handle (`native::agent_refusal`).
                    if self.directories.is_none()
                        && !native::independent_storage(payload)
                        && !self.agent
                    {
                        return Err(unavailable(
                            "storage is unavailable in an unconfigured host",
                        ));
                    }
                    let scope = request
                        .grants
                        .clone()
                        .unwrap_or_else(|| self.grants().into());
                    let token = self.token(Pending::Storage(payload.clone(), scope))?;
                    *request = exact_engine_api::host_seams::Request::continuation(token);
                    return Ok(answer);
                }
            }
            if let Some(child) = request.continuation {
                request.continuation = Some(self.token(Pending::Child(child))?);
            }
        }
        Ok(answer)
    }
}
fn unavailable(s: impl Into<String>) -> DataError {
    DataError::Unavailable(s.into())
}
impl<D: DataSource> exact_engine_api::host_seams::DataSourceWrapper for Storage<D> {
    fn prepare_snapshot(
        &mut self,
        module: Option<exact_engine_api::host_seams::SnapshotModule<'_>>,
        deadline: std::time::Instant,
    ) -> Result<(), DataError> {
        self.source.prepare_snapshot(module, deadline)
    }
    fn take_storage_changed(&mut self) -> bool {
        let changed = self.source.take_storage_changed();
        #[cfg(not(target_arch = "wasm32"))]
        let changed = self
            .storage_changed
            .swap(false, std::sync::atomic::Ordering::AcqRel)
            || changed;
        changed
    }

    fn note_storage_changed(&mut self) {
        self.source.note_storage_changed();
    }

    fn set_document_owner(&mut self, owner: u64) {
        self.document_owner = owner;
        self.source.set_document_owner(owner);
    }

    fn render_web(&mut self) {
        self.source.render_web();
    }

    fn preload(&self) -> Result<bool, DataError> {
        self.source.preload()
    }
    fn when_preloaded(&self, wake: Box<dyn FnOnce() + Send>) {
        self.source.when_preloaded(wake)
    }
    fn query(&mut self, name: &str, args: &[Value]) -> Result<Value, DataError> {
        self.source.query(name, args)
    }
    fn answer(
        &mut self,
        store: &mut Store,
        name: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        let answer = self.source.answer(store, name, args);
        self.step(store, answer)
    }
    fn parse(
        &mut self,
        store: &mut Store,
        name: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        let answer = self.source.parse(store, name, args, outcome);
        self.step(store, answer)
    }
    fn answer_for(
        &mut self,
        target: Target,
        store: &mut Store,
        name: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        let answer = self.source.answer_for(target, store, name, args);
        self.step_set(target, store, answer)
    }
    fn more_for(&mut self, target: Target) -> Vec<exact_engine_api::host_seams::Request> {
        self.more.remove(&target).unwrap_or_default()
    }
    fn parse_fetch_for(
        &mut self,
        target: Target,
        fetch: Option<u64>,
        store: &mut Store,
        name: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Option<Answer>, DataError> {
        let answer = self
            .source
            .parse_fetch_for(target, fetch, store, name, args, outcome)?;
        answer
            .map(|a| self.step_set(target, store, Ok(a)))
            .transpose()
    }
    fn parse_for(
        &mut self,
        target: Target,
        store: &mut Store,
        name: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        let answer = self.source.parse_for(target, store, name, args, outcome);
        self.step_set(target, store, answer)
    }
    fn app_id(&self) -> &str {
        self.source.app_id()
    }
    fn launch(&self) -> Option<exact_engine_api::host_seams::request::Launch> {
        self.source.launch()
    }
    fn preloads(&self) -> &[exact_engine_api::host_seams::request::Preload] {
        self.source.preloads()
    }

    fn grants(&self) -> &str {
        self.source.grants()
    }
    fn revision(&self) -> Option<&str> {
        self.source.revision()
    }
    fn bind(&mut self, plan: &Plan) {
        self.source.bind(plan)
    }
    fn adopt(&mut self, source: &str, args: &[Value], value: &Value) {
        self.source.adopt(source, args, value)
    }
    fn ready(&self) -> bool {
        self.active && self.source.ready()
    }
    fn canvas_surfaces(&self) -> Vec<(String, usize)> {
        self.source.canvas_surfaces()
    }
    fn draw_2d(
        &mut self,
        surface: &str,
        args: &[Value],
        ctx: &exact_engine_api::host_seams::exact_canvas::Context2d,
        frame: &exact_engine_api::host_seams::exact_canvas::Frame,
    ) -> Result<bool, exact_engine_api::host_seams::exact_canvas::DrawError> {
        self.source.draw_2d(surface, args, ctx, frame)
    }

    fn draw(
        &mut self,
        request: &exact_engine_api::host_seams::DrawRequest<'_>,
        ctx: &exact_engine_api::host_seams::exact_canvas::Context2d,
    ) -> exact_engine_api::host_seams::Drawn {
        self.source.draw(request, ctx)
    }
    fn canvases_retired(&mut self, retired: &[(u64, u32)]) {
        self.source.canvases_retired(retired)
    }
    fn host_continuation(&self, token: u64) -> bool {
        if token == exact_engine_api::host_seams::BACKGROUND {
            return self.source.host_continuation(token);
        }
        match self.pending.get(&token) {
            Some(Pending::Child(child) | Pending::Delivery(child)) => {
                self.source.host_continuation(*child)
            }
            _ => false,
        }
    }

    fn configure_secrets(
        &mut self,
        secrets: std::sync::Arc<dyn exact_engine_api::host_seams::SharedSecrets>,
    ) -> Result<(), DataError> {
        self.source.configure_secrets(secrets)
    }

    fn configure_storage(
        &mut self,
        data: PathBuf,
        cache: PathBuf,
        temporary: PathBuf,
    ) -> Result<(), DataError> {
        if self.active {
            return Err(unavailable("configure storage before activation"));
        }
        self.source
            .configure_storage(data.clone(), cache.clone(), temporary.clone())?;
        self.directories = Some(Directories {
            data,
            cache,
            temporary,
        });
        Ok(())
    }
    fn activate(&mut self) -> Result<(), DataError> {
        self.source.activate()?;
        self.active = true;
        self.effects = true;
        Ok(())
    }
    fn activate_for_validation(&mut self) -> Result<(), DataError> {
        self.source.activate_for_validation()?;
        self.directories = None;
        self.active = true;
        self.effects = false;
        Ok(())
    }
    fn replacement(&self, plan: &[u8], receipt: &str, module: Vec<u8>) -> Result<Self, DataError> {
        let mut next = Self::new(self.source.replacement(plan, receipt, module)?);
        next.directories = self.directories.clone();
        next.document_owner = self.document_owner;
        next.agent = self.agent;
        Ok(next)
    }
    fn placement(&self) -> Placement {
        self.source.placement()
    }
    fn interrupt(&self) -> Option<Interrupt> {
        self.source.interrupt()
    }
    fn native(&self) -> Option<exact_engine_api::host_seams::Native> {
        self.source.native()
    }
    fn overlay(
        &mut self,
        source: &str,
        args: &[Value],
        answer: &Value,
        writes: &[exact_engine_api::host_seams::Write<'_>],
    ) -> Result<Option<exact_engine_api::host_seams::Overlaid>, DataError> {
        self.source.overlay(source, args, answer, writes)
    }
    /// Continuation tokens are this source's own: each goes back to its
    /// child's where the child handed one out (a storage request's never
    /// did, and one already dispatched can't be told any more), and an entry
    /// the runner no longer has in flight is let go, apart from a delivery's.
    fn forgotten(
        &mut self,
        store: &exact_engine_api::host_seams::Store,
        in_flight: &[InFlight<'_>],
    ) {
        let view: Vec<InFlight<'_>> = in_flight
            .iter()
            .map(|f| InFlight {
                continuation: f
                    .continuation
                    .and_then(|outer| match self.pending.get(&outer) {
                        Some(Pending::Child(child)) => Some(*child),
                        _ => None,
                    }),
                ..*f
            })
            .collect();
        let tokens: HashSet<u64> = in_flight.iter().filter_map(|f| f.continuation).collect();
        self.pending
            .retain(|outer, p| matches!(p, Pending::Delivery(_)) || tokens.contains(outer));
        self.source.forgotten(store, &view);
    }

    fn dispatch(&mut self, token: u64, store: &Store) -> Dispatch {
        // The module's background round passes through (LLP 1097 D5).
        if token == exact_engine_api::host_seams::BACKGROUND {
            return self.source.dispatch(token, store);
        }
        match self.pending.get(&token) {
            Some(Pending::Child(child) | Pending::Delivery(child)) => {
                let child = *child;
                let dispatch = self.source.dispatch(child, store);
                if !matches!(dispatch, Dispatch::Held) {
                    self.pending.remove(&token);
                }
                dispatch
            }
            #[cfg(not(target_arch = "wasm32"))]
            Some(Pending::Storage(..)) => match DataSource::continuation(self, token) {
                Some(work) => Dispatch::Run(exact_engine_api::host_seams::Work::Now(work)),
                None => Dispatch::Missing,
            },
            None => Dispatch::Missing,
        }
    }

    fn release(&mut self, store: &Store) -> Vec<(u64, Dispatch)> {
        let mut released = Vec::new();
        for (child, dispatch) in self.source.release(store) {
            let outer = self
                .pending
                .iter()
                .find(|(_, p)| matches!(p, Pending::Child(c) | Pending::Delivery(c) if *c == child))
                .map(|(outer, _)| *outer);
            let Some(outer) = outer else {
                continue;
            };
            if !matches!(dispatch, Dispatch::Held) {
                self.pending.remove(&outer);
            }
            released.push((outer, dispatch));
        }
        released
    }

    fn discard(&mut self, token: u64) {
        if let Some(Pending::Child(child) | Pending::Delivery(child)) = self.pending.remove(&token)
        {
            self.source.discard(child);
        }
    }

    fn background(&mut self, store: &Store) -> Option<exact_engine_api::host_seams::Request> {
        self.source.background(store)
    }

    fn background_landed(
        &mut self,
        store: &Store,
        outcome: Outcome,
    ) -> Result<Option<exact_engine_api::host_seams::Request>, DataError> {
        self.source.background_landed(store, outcome)
    }

    fn background_state(&self) -> Option<exact_engine_api::host_seams::BackgroundState> {
        self.source.background_state()
    }

    // Work that outlives its answer (LLP 1146 D2): its tokens are the
    // source's own, which the runner keeps beside its tickets, so they are
    // not remapped. A delivery's continuation is dispatched like any other,
    // so it goes out under one of this executor's.
    fn keeps_sent(&self, fetch: u64) -> bool {
        self.source.keeps_sent(fetch)
    }

    fn keep_sent(
        &mut self,
        store: &Store,
        let_go: &[exact_engine_api::host_seams::InFlight<'_>],
        refused: bool,
    ) -> Vec<Option<u64>> {
        self.source.keep_sent(store, let_go, refused)
    }

    fn module_delivery(
        &mut self,
        store: &mut Store,
        token: u64,
        outcome: Outcome,
    ) -> Result<Option<exact_engine_api::host_seams::Request>, DataError> {
        let Some(mut request) = self.source.module_delivery(store, token, outcome)? else {
            return Ok(None);
        };
        if let Some(child) = request.continuation {
            request.continuation = Some(self.token(Pending::Delivery(child))?);
        }
        Ok(Some(request))
    }

    // The kept request's token is the source's own, as above; the
    // continuation goes out under one of this executor's.
    fn timer_before_reply(
        &mut self,
        store: &Store,
        in_flight: exact_engine_api::host_seams::InFlight<'_>,
        fetch: Option<u64>,
    ) -> Option<(u64, exact_engine_api::host_seams::Request)> {
        let (token, mut request) = self.source.timer_before_reply(store, in_flight, fetch)?;
        let child = request.continuation?;
        request.continuation = Some(self.token(Pending::Child(child)).ok()?);
        Some((token, request))
    }

    fn module_landed(
        &mut self,
        store: &mut Store,
        token: u64,
        outcome: Outcome,
    ) -> Result<(), DataError> {
        self.source.module_landed(store, token, outcome)
    }

    fn take_logs(&mut self) -> Vec<String> {
        let mut lines = std::mem::take(&mut self.logs);
        lines.extend(self.source.take_logs());
        lines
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
        self.source
            .parse_tool(fetch, continuation, store, source, args, outcome)
    }

    fn module_identity(
        &self,
        source: &str,
    ) -> Option<exact_engine_api::host_seams::ModuleIdentity> {
        self.source.module_identity(source)
    }

    fn take_aborted(&mut self) -> Vec<u64> {
        self.source.take_aborted()
    }

    fn abort_wake(&mut self, wake: std::sync::Arc<dyn Fn() + Send + Sync>) {
        self.source.abort_wake(wake);
    }

    fn continuation(&mut self, token: u64) -> Option<Box<dyn FnOnce() -> Outcome + Send>> {
        if token == exact_engine_api::host_seams::BACKGROUND {
            return self.source.continuation(token);
        }
        match self.pending.remove(&token)? {
            Pending::Child(token) | Pending::Delivery(token) => self.source.continuation(token),
            #[cfg(not(target_arch = "wasm32"))]
            Pending::Storage(payload, grants) => {
                let paths = self.directories.clone();
                let owner = self.document_owner;
                let alive = self.alive.clone();
                let storage_changed = self.storage_changed.clone();
                let app_grants = self.source.grants().to_owned();
                let refused =
                    paths.is_none() && self.agent && !native::independent_storage(&payload);
                if refused && !self.told_agent {
                    self.told_agent = true;
                    self.logs.push(format!(
                        "storage refused (agent): {}",
                        native::AGENT_REFUSAL
                    ));
                }
                Some(Box::new(move || {
                    if !alive.load(std::sync::atomic::Ordering::Acquire) {
                        return Outcome::Failed {
                            kind: exact_engine_api::host_seams::FailureKind::Aborted,
                            message: "storage source unloaded".into(),
                        };
                    }
                    if refused {
                        return native::agent_refusal();
                    }
                    native::run(
                        paths.as_ref(),
                        &grants,
                        &app_grants,
                        &payload,
                        owner,
                        &storage_changed,
                    )
                }))
            }
        }
    }
}
impl<D> Drop for Storage<D> {
    fn drop(&mut self) {
        self.alive
            .store(false, std::sync::atomic::Ordering::Release)
    }
}
