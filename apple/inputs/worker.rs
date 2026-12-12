//! Off-main `CoreEngine` worker adapter for Apple (`LLP 1250.001` D2/D3, `P2`, `P9`, `P12`).
//!
//! Owns the `!Send` `CoreEngine` and `SessionLoader` exclusively on its dedicated high-QoS
//! `exact.engine` thread. Transport exchanges stay on the worker thread keyed by `Ticket` so
//! the cross-thread capability type is `Send + 'static` (`WorkerCapability`).
//!
//! Main thread never runs engine turns or blocks waiting on the worker during scrolling:
//! - Scroll observations post non-blockingly and coalesce contiguous tail entries.
//! - The worker proactively refreshes every mounted scroll container's quiet interval and
//!   cached `ShownIdentity` into a lock-protected snapshot on each revision publication.
//! - Main thread reads `take_revision()`, `scroll_quiet()`, and `shown_identity()` lock-fast
//!   with zero synchronous round-trips into the worker thread.
use exact_apple_session::{
    core_engine, core_styled_engine, CoreEngine, Measure, PlatformMeasure, PlatformStyledMeasure,
    SessionLoader, StyledMeasure, BODY_CEILING,
};
use exact_engine_api::*;
use exact_engine_worker::{Notification, Worker};
use exact_loader::{faults::Faults, Exchange, Loaded};
use exact_scene::{Observation, Observed, Phase, Revision, Target};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::ptr;
use std::slice;
use std::sync::{Arc, Condvar, Mutex};

const WORKER_QUEUE_CAPACITY: usize = 64;

/// `Send + 'static` capability token crossing between the worker thread and main transport host.
#[derive(Clone, Debug)]
struct WorkerCapability {
    ticket: Ticket,
    info: CapabilityInfo,
    #[cfg(exact_mac_calls)]
    app_call: Option<<CoreEngine as Engine>::Capability>,
}

/// C wake callback (`ctx`, `wake_fn`, `drop_fn`), invoked off-main when the worker publishes.
struct HostWake {
    ctx: usize,
    wake: Option<unsafe extern "C" fn(*mut c_void)>,
    drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
}

impl HostWake {
    fn call(&self) {
        if let Some(f) = self.wake {
            unsafe { f(self.ctx as *mut c_void) };
        }
    }
}

impl Drop for HostWake {
    fn drop(&mut self) {
        if let Some(d) = self.drop_fn {
            unsafe { d(self.ctx as *mut c_void) };
        }
    }
}

/// Metadata published atomically alongside each revision so main never blocks on the worker.
#[derive(Default)]
struct PublishedMeta {
    #[cfg(any(test, feature = "worker-haptics"))]
    haptics: Vec<u8>,
    #[cfg(not(exact_host_appkit))]
    quiet: BTreeMap<u32, (f64, f64)>,
    #[cfg(any(exact_host_appkit, test))]
    appkit: mac::Projection,
    #[cfg(not(exact_host_appkit))]
    shown_identity: Option<ShownIdentity>,
    armed_deadline: Option<ArmedDeadline>,
    kept_bytes: Option<Vec<u8>>,
    url: String,
    error: Option<String>,
    closed: bool,
    wake: Option<Arc<HostWake>>,
    ready_cond: bool,
    publish_seq: u64,
}

/// Shared clock state between the main thread and worker thread.
/// Keeps the worker on one monotonic epoch before and after `exact_worker_live_clock`
/// so switching to `hostNow()` never produces an epoch jump.
struct SharedClock {
    now_fn: Option<unsafe extern "C" fn() -> f64>,
    boot: std::time::Instant,
    host_origin: Option<f64>,
    last_ms: f64,
}

impl SharedClock {
    fn new() -> Self {
        Self {
            now_fn: None,
            boot: std::time::Instant::now(),
            host_origin: None,
            last_ms: 0.0,
        }
    }

    fn set_host(&mut self, now: unsafe extern "C" fn() -> f64) {
        self.now_fn = Some(now);
        // Align host uptime samples back to the worker's boot epoch so deadlines
        // scheduled before `exact_worker_live_clock` and wakes after it share one epoch,
        // unless no samples were taken yet (in which case adopt the host epoch directly).
        if self.last_ms > 0.0 {
            let host_now = unsafe { now() };
            let local_now = self.boot.elapsed().as_secs_f64() * 1000.0;
            self.host_origin = host_now.is_finite().then_some(host_now - local_now);
        } else {
            self.host_origin = None;
        }
    }

    fn sample(&mut self) -> f64 {
        let raw = if let Some(f) = self.now_fn {
            let host = unsafe { f() };
            match self.host_origin {
                Some(origin) => host - origin,
                None => host,
            }
        } else {
            self.boot.elapsed().as_secs_f64() * 1000.0
        };
        let value = if raw.is_finite() {
            raw.max(self.last_ms)
        } else {
            self.last_ms
        };
        self.last_ms = value;
        value
    }

    fn to_host_ms(&self, engine_ms: f64) -> f64 {
        match self.host_origin {
            Some(origin) => engine_ms + origin,
            None => engine_ms,
        }
    }

    fn to_engine_ms(&self, host_ms: f64) -> f64 {
        match self.host_origin {
            Some(origin) => host_ms - origin,
            None => host_ms,
        }
    }
}

/// Worker-owned `Engine` wrapper around `SessionLoader<CoreEngine>`.
struct WorkerCore {
    loaded: SessionLoader<CoreEngine>,
    meta: Arc<(Mutex<PublishedMeta>, Condvar)>,
    fixtures_rx: Arc<Mutex<Option<Vec<u8>>>>,
    clock: Arc<Mutex<SharedClock>>,
    pending_wakes: Arc<Mutex<VecDeque<(ArmedDeadline, f64)>>>,
    pending_shown: Arc<Mutex<VecDeque<ShownIdentity>>>,
    pending_kept_seed: Arc<Mutex<Option<Vec<u8>>>>,
    #[cfg(exact_canvas_images)]
    pending_image_sizes: Arc<Mutex<VecDeque<Vec<exact_apple_session::ImageSize>>>>,
    live_scroll_nodes: Vec<u32>,
    live_exchanges: BTreeMap<Ticket, Exchange>,
}

impl WorkerCore {
    #[cfg(any(test, feature = "worker-haptics"))]
    fn publish_haptics(&mut self) -> bool {
        let mut cues = Vec::new();
        self.loaded.engine.take_haptics(|code| cues.push(code));
        if cues.is_empty() {
            return false;
        }
        let mut m = self.meta.0.lock().unwrap();
        if m.closed {
            return false;
        }
        if m.haptics.is_empty() {
            m.haptics = cues;
            true
        } else {
            m.haptics.extend(cues);
            false
        }
    }

    fn quiet_intervals(&self) -> BTreeMap<u32, (f64, f64)> {
        let mut quiet = BTreeMap::new();
        for &node in &self.live_scroll_nodes {
            if let Some(iv) = self.loaded.engine.scroll_quiet_interval(node) {
                quiet.insert(node, iv);
            }
        }
        quiet
    }

    fn refresh_meta(&mut self) {
        #[cfg(not(exact_host_appkit))]
        let (shown, quiet) = (self.loaded.engine.shown_identity(), self.quiet_intervals());
        let armed = self.loaded.engine.armed_deadline();
        let kept = self.loaded.take_kept();
        let url = self.loaded.url();
        let mut m = self.meta.0.lock().unwrap();
        #[cfg(not(exact_host_appkit))]
        {
            m.shown_identity = Some(shown);
            m.quiet = quiet;
        }
        m.armed_deadline = armed;
        if let Some(bytes) = kept {
            m.kept_bytes = Some(bytes);
        }
        m.url = url;
    }

    fn advance_loader_clock(&mut self) {
        let now = self.clock.lock().unwrap().sample();
        if now.is_finite() && now >= 0.0 {
            self.loaded.set_now(now as u64);
        }
    }

    fn apply_pending_fixtures(&mut self) {
        let maybe_bytes = self.fixtures_rx.lock().unwrap().take();
        let Some(bytes) = maybe_bytes else { return };
        if let Ok(text) = core::str::from_utf8(&bytes) {
            if let Ok(rows) = parse_fixture_rows(text) {
                if let Ok(faults) = Faults::new(rows) {
                    self.loaded.faults = faults;
                    let now = self.loaded.now();
                    self.loaded.settle(now);
                }
            }
        }
    }

    #[cfg(exact_canvas_images)]
    fn apply_pending_image_sizes(&mut self) -> Verdict {
        let mut out = Verdict::Idle;
        loop {
            let next = self.pending_image_sizes.lock().unwrap().pop_front();
            let Some(batch) = next else { break };
            let v = CoreEngine::image_sizes(&mut self.loaded.engine, &batch);
            if v == Verdict::Accepted {
                out = Verdict::Accepted;
            }
        }
        out
    }

    fn post_event(&mut self, event: Event) -> Verdict {
        self.apply_pending_fixtures();
        self.advance_loader_clock();
        match event {
            Event::Clock { by_ms: None } => {
                if let Some((arm, now_ms)) = self.pending_wakes.lock().unwrap().pop_front() {
                    return self.loaded.engine.post_deadline(arm, now_ms);
                }
                #[cfg(exact_canvas_images)]
                {
                    let v = self.apply_pending_image_sizes();
                    if v == Verdict::Accepted {
                        return v;
                    }
                }
                return Verdict::Dropped;
            }
            Event::Shown {
                revision,
                generation,
                input,
            } => {
                let Some(identity) = self.pending_shown.lock().unwrap().pop_front() else {
                    return Verdict::WrongSession;
                };
                return self
                    .loaded
                    .engine
                    .post_shown(identity, revision, generation, *input);
            }
            other => self.loaded.post(other),
        }
    }

    fn record_scroll_nodes_from(&mut self, rev: &Revision) {
        if rev.header.whole != 0 {
            self.live_scroll_nodes.clear();
        }
        for n in &rev.nodes {
            if n.flags & exact_scene::flag::SCROLLS != 0
                && !self.live_scroll_nodes.contains(&n.node)
            {
                self.live_scroll_nodes.push(n.node);
            }
        }
        for rem in &rev.removals {
            if rem.table == exact_scene::Table::Node as u32 {
                let id = rem.key as u32;
                self.live_scroll_nodes.retain(|&n| n != id);
            }
        }
    }
}

fn parse_fixture_rows(text: &str) -> Result<Vec<exact_loader::faults::Row>, String> {
    use exact_loader::faults::{Action, Row};
    let rows: Vec<serde_json::Value> = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let field = |v: &serde_json::Value, key: &str| {
        v[key]
            .as_str()
            .map(String::from)
            .ok_or_else(|| format!("fixture needs {key}"))
    };
    rows.iter()
        .map(|v| {
            Ok(Row {
                prefix: field(v, "prefix")?,
                method: Some(field(v, "method")?),
                action: Action::Answer(Reply::Response {
                    status: 200,
                    headers: vec![],
                    body: field(v, "body")?.into_bytes(),
                }),
                after: 0,
                park: false,
                times: None,
            })
        })
        .collect()
}

impl Engine for WorkerCore {
    type Capability = WorkerCapability;

    fn info(c: &Self::Capability) -> CapabilityInfo {
        c.info.clone()
    }

    fn post(&mut self, event: Event) -> Verdict {
        let v = self.post_event(event);
        self.refresh_meta();
        v
    }

    fn post_worker(&mut self, event: Event, _arrival: Option<Arrival>) -> Result<Verdict, Event> {
        let v = self.post_event(event);
        self.refresh_meta();
        Ok(v)
    }

    fn run(&mut self) -> Verdict {
        self.apply_pending_fixtures();
        self.advance_loader_clock();
        let v = self.loaded.run();
        let now = self.loaded.now();
        self.loaded.settle(now);
        self.loaded.forget_turns(self.loaded.next_turn_index());
        self.refresh_meta();
        v
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.apply_pending_fixtures();
        self.loaded.sync(question)
    }

    fn deliver(&mut self, capability: &Self::Capability, reply: Reply) -> Verdict {
        self.advance_loader_clock();
        #[cfg(exact_mac_calls)]
        if let Some(ticket) = &capability.app_call {
            let verdict = self.loaded.engine.deliver(ticket, reply);
            let now = self.loaded.now();
            self.loaded.settle(now);
            self.loaded.forget_turns(self.loaded.next_turn_index());
            self.refresh_meta();
            return verdict;
        }
        let Some(exchange) = self.live_exchanges.remove(&capability.ticket) else {
            return Verdict::Dropped;
        };
        let v = self.loaded.deliver(&exchange, reply);
        let now = self.loaded.now();
        self.loaded.settle(now);
        self.refresh_meta();
        v
    }

    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.apply_pending_fixtures();
        self.advance_loader_clock();
        let v = self.loaded.resize(viewport);
        let now = self.loaded.now();
        self.loaded.settle(now);
        self.refresh_meta();
        v
    }

    fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        let v = self.loaded.acknowledge(a);
        self.refresh_meta();
        v
    }

    fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        let v = self.loaded.refuse(a);
        self.refresh_meta();
        v
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.apply_pending_fixtures();
        self.advance_loader_clock();
        let kept_seed = self.pending_kept_seed.lock().unwrap().take();
        let res = match kept_seed {
            Some(bytes) => self.loaded.open_kept(url, &bytes),
            None => self.loaded.open(url),
        };
        if res.is_ok() {
            let now = self.loaded.now();
            self.loaded.settle(now);
            self.loaded.forget_turns(self.loaded.next_turn_index());
        }
        self.refresh_meta();
        res
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        #[cfg(exact_host_appkit)]
        self.loaded
            .engine
            .prepare_list_viewports()
            .map_err(|v| format!("initial list measurement: {v:?}"))?;
        let rev = self.loaded.take_revision()?;
        if let Some(ref r) = rev {
            self.record_scroll_nodes_from(r);
            #[cfg(any(exact_host_appkit, test))]
            self.prepare_frame();
        }
        self.refresh_meta();
        Ok(rev)
    }

    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.apply_pending_fixtures();
        self.advance_loader_clock();
        let mut out = Vec::new();
        #[cfg(exact_mac_calls)]
        self.publish_calls();
        for work in self.loaded.take_work() {
            let info = work.capability.info();
            let ticket = info.ticket;
            self.live_exchanges.insert(ticket, work.capability);
            out.push(Work {
                capability: WorkerCapability {
                    ticket,
                    info,
                    #[cfg(exact_mac_calls)]
                    app_call: None,
                },
                target: work.target,
                method: work.method,
                url: work.url,
                headers: work.headers,
                body: work.body,
                forced: work.forced,
                cacheable: work.cacheable,
            });
        }
        out
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.advance_loader_clock();
        let cancelled = self.loaded.take_cancelled();
        for t in &cancelled {
            self.live_exchanges.remove(t);
        }
        cancelled
    }

    fn url(&self) -> String {
        self.loaded.url()
    }

    fn turns(&self, from: u64) -> Vec<Turn> {
        self.loaded.turns(from)
    }

    fn forget_turns(&mut self, before: u64) {
        self.loaded.forget_turns(before);
    }

    fn next_turn_index(&self) -> u64 {
        self.loaded.next_turn_index()
    }
}

/// Main-thread handle to an off-main `CoreEngine` session (`LLP 1250.001`).
pub struct WorkerSession {
    worker: Option<Worker<WorkerCore>>,
    meta: Arc<(Mutex<PublishedMeta>, Condvar)>,
    fixtures_rx: Arc<Mutex<Option<Vec<u8>>>>,
    clock: Arc<Mutex<SharedClock>>,
    pending_wakes: Arc<Mutex<VecDeque<(ArmedDeadline, f64)>>>,
    pending_shown: Arc<Mutex<VecDeque<ShownIdentity>>>,
    pending_kept_seed: Arc<Mutex<Option<Vec<u8>>>>,
    #[cfg(exact_canvas_images)]
    pending_image_sizes: Arc<Mutex<VecDeque<Vec<exact_apple_session::ImageSize>>>>,
    output: String,
    error: String,
    work_queue: VecDeque<Work<WorkerCapability>>,
    cancelled_queue: VecDeque<Ticket>,
    wait_next_take_ms: u64,
    last_scroll_offset: BTreeMap<u32, f64>,
    viewport_height: f64,
}

impl WorkerSession {
    fn failed(error: String) -> Self {
        Self {
            worker: None,
            meta: Arc::new((Mutex::new(PublishedMeta::default()), Condvar::new())),
            fixtures_rx: Arc::new(Mutex::new(None)),
            clock: Arc::new(Mutex::new(SharedClock::new())),
            pending_wakes: Arc::new(Mutex::new(VecDeque::new())),
            pending_shown: Arc::new(Mutex::new(VecDeque::new())),
            pending_kept_seed: Arc::new(Mutex::new(None)),
            #[cfg(exact_canvas_images)]
            pending_image_sizes: Arc::new(Mutex::new(VecDeque::new())),
            output: String::new(),
            error,
            work_queue: VecDeque::new(),
            cancelled_queue: VecDeque::new(),
            wait_next_take_ms: 0,
            last_scroll_offset: BTreeMap::new(),
            viewport_height: 844.0,
        }
    }

    fn start(
        construct: impl FnOnce() -> Result<CoreEngine, String> + Send + 'static,
        open_at_creation: bool,
        viewport_height: f64,
    ) -> Self {
        let meta = Arc::new((Mutex::new(PublishedMeta::default()), Condvar::new()));
        let fixtures_rx: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let clock = Arc::new(Mutex::new(SharedClock::new()));
        let pending_wakes: Arc<Mutex<VecDeque<(ArmedDeadline, f64)>>> =
            Arc::new(Mutex::new(VecDeque::new()));
        let pending_shown: Arc<Mutex<VecDeque<ShownIdentity>>> =
            Arc::new(Mutex::new(VecDeque::new()));
        let pending_kept_seed: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        #[cfg(exact_canvas_images)]
        let pending_image_sizes: Arc<Mutex<VecDeque<Vec<exact_apple_session::ImageSize>>>> =
            Arc::new(Mutex::new(VecDeque::new()));
        let meta_construct = meta.clone();
        let fixtures_construct = fixtures_rx.clone();
        let clock_construct = clock.clone();
        let clock_core = clock.clone();
        let wakes_construct = pending_wakes.clone();
        let shown_construct = pending_shown.clone();
        let kept_construct = pending_kept_seed.clone();
        #[cfg(exact_canvas_images)]
        let image_sizes_construct = pending_image_sizes.clone();
        let meta_wake = meta.clone();

        let started = Worker::start_with_output(
            WORKER_QUEUE_CAPACITY,
            move || {
                // Run the dedicated engine thread at QOS_CLASS_USER_INTERACTIVE (0x21)
                // on Apple silicon so scroll layout executes on P-cores immediately.
                #[cfg(any(target_os = "ios", target_os = "macos"))]
                unsafe {
                    extern "C" {
                        fn pthread_set_qos_class_self_np(qos: u32, rel_prio: i32) -> i32;
                    }
                    let _ = pthread_set_qos_class_self_np(0x21, 0);
                }
                let engine = match construct() {
                    Ok(mut e) => {
                        let _ = e
                            .live_clock(Box::new(move || clock_construct.lock().unwrap().sample()));
                        e
                    }
                    Err(err) => {
                        let mut m = meta_construct.0.lock().unwrap();
                        m.error = Some(err);
                        m.ready_cond = true;
                        meta_construct.1.notify_all();
                        panic!("worker core construction failed");
                    }
                };
                #[cfg(all(exact_host_appkit, exact_native))]
                let engine = mac::install_inputs(engine, &meta_construct);
                let mut loaded: SessionLoader<CoreEngine> =
                    Loaded::with_turn_count(engine, Faults::default(), BODY_CEILING, |e| {
                        e.next_turn_index() as usize
                    });
                if let Some(bytes) = fixtures_construct.lock().unwrap().take() {
                    if let Ok(text) = core::str::from_utf8(&bytes) {
                        if let Ok(rows) = parse_fixture_rows(text) {
                            if let Ok(faults) = Faults::new(rows) {
                                loaded.faults = faults;
                            }
                        }
                    }
                }
                if open_at_creation {
                    let _ = loaded.open("/");
                    loaded.settle(0);
                    loaded.forget_turns(loaded.next_turn_index());
                }
                let mut core = WorkerCore {
                    loaded,
                    meta: meta_construct.clone(),
                    fixtures_rx: fixtures_construct,
                    clock: clock_core,
                    pending_wakes: wakes_construct,
                    pending_shown: shown_construct,
                    pending_kept_seed: kept_construct,
                    #[cfg(exact_canvas_images)]
                    pending_image_sizes: image_sizes_construct,
                    live_scroll_nodes: Vec::new(),
                    live_exchanges: BTreeMap::new(),
                };
                core.refresh_meta();
                {
                    let mut m = meta_construct.0.lock().unwrap();
                    m.ready_cond = true;
                    meta_construct.1.notify_all();
                }
                core
            },
            move || {
                let wake = {
                    let mut m = meta_wake.0.lock().unwrap();
                    m.publish_seq = m.publish_seq.wrapping_add(1);
                    meta_wake.1.notify_all();
                    if m.closed {
                        None
                    } else {
                        m.wake.clone()
                    }
                };
                if let Some(w) = wake {
                    w.call();
                }
            },
            #[cfg(any(test, feature = "worker-haptics"))]
            WorkerCore::publish_haptics,
            #[cfg(not(any(test, feature = "worker-haptics")))]
            |_| false,
        );

        match started {
            Ok(worker) => Self {
                worker: Some(worker),
                meta,
                fixtures_rx,
                clock,
                pending_wakes,
                pending_shown,
                pending_kept_seed,
                #[cfg(exact_canvas_images)]
                pending_image_sizes,
                output: String::new(),
                error: String::new(),
                work_queue: VecDeque::new(),
                cancelled_queue: VecDeque::new(),
                wait_next_take_ms: 0,
                last_scroll_offset: BTreeMap::new(),
                viewport_height,
            },
            Err(e) => Self::failed(format!("start Apple worker thread: {e}")),
        }
    }

    fn set_wake(
        &mut self,
        ctx: *mut c_void,
        wake_fn: Option<unsafe extern "C" fn(*mut c_void)>,
        drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    ) {
        let host_wake = Arc::new(HostWake {
            ctx: ctx as usize,
            wake: wake_fn,
            drop_fn,
        });
        let (old_wake, trigger_wake) = {
            let mut m = self.meta.0.lock().unwrap();
            let old = m.wake.replace(host_wake.clone());
            let trigger = (m.ready_cond && !m.closed).then_some(host_wake);
            (old, trigger)
        };
        drop(old_wake);
        if let Some(w) = trigger_wake {
            w.call();
        }
    }

    /// Wait up to `timeout_ms` for the worker to publish a revision (bounded non-deadlocking
    /// synchronous fast-path for discontinuous teleports/jumps so landing completes in < 12 ms).
    fn take_waiting_ms(&mut self, timeout_ms: u64) -> Option<Revision> {
        if let Some(rev) = self.drain_mailbox() {
            return Some(rev);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        let mut seen_seq = self.meta.0.lock().unwrap().publish_seq;
        loop {
            if let Some(rev) = self.drain_mailbox() {
                return Some(rev);
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            let m = self.meta.0.lock().unwrap();
            if m.closed {
                break;
            }
            if m.publish_seq != seen_seq {
                seen_seq = m.publish_seq;
                drop(m);
                continue;
            }
            let (guard, res) = self.meta.1.wait_timeout(m, deadline - now).unwrap();
            seen_seq = guard.publish_seq;
            drop(guard);
            if res.timed_out() {
                break;
            }
        }
        self.drain_mailbox()
    }

    fn drain_mailbox(&mut self) -> Option<Revision> {
        let Some(ref worker) = self.worker else {
            return None;
        };
        let published = worker.drain();
        for w in published.work {
            self.work_queue.push_back(w);
        }
        for c in published.cancelled {
            self.cancelled_queue.push_back(c);
        }
        for n in published.notifications {
            match n {
                Notification::Verdict { verdict, .. } => match verdict {
                    Verdict::Accepted
                    | Verdict::Queued
                    | Verdict::Idle
                    | Verdict::Dropped
                    | Verdict::StaleGeneration
                    | Verdict::OwnerGone => {}
                    v => {
                        self.error = format!("worker turn {v:?}");
                    }
                },
                Notification::Opened { result: Err(r), .. } => {
                    self.error = format!("open refused: {r:?}");
                }
                Notification::Stopped { panicked: true, .. } => {
                    if let Some(err) = self.meta.0.lock().unwrap().error.take() {
                        self.error = err;
                    }
                }
                _ => {}
            }
        }
        match published.revision {
            Ok(rev) => {
                #[cfg(any(exact_host_appkit, test))]
                if rev.is_some() {
                    self.meta.0.lock().unwrap().appkit.take();
                }
                rev
            }
            Err(err) => {
                self.error = err;
                None
            }
        }
    }
}

impl Drop for WorkerSession {
    fn drop(&mut self) {
        let old_wake = {
            let mut m = self.meta.0.lock().unwrap();
            m.closed = true;
            self.meta.1.notify_all();
            m.wake.take()
        };
        // Dropping the handle signals stop. The AppKit worker owns every
        // callback context, so the window never needs to wait for the join.
        #[cfg(not(exact_host_appkit))]
        if let Some(worker) = self.worker.take() {
            worker.stop_and_join();
        }
        drop(old_wake);
    }
}

/// Session-owned styled text measurement callback carrying an opaque context pointer
/// (allocated and freed strictly on the worker thread — zero global state, `P12`).
pub type WorkerStyledMeasure = unsafe extern "C" fn(
    *mut c_void,
    *const exact_scene::MeasureRun,
    usize,
    *const exact_scene::MeasureParagraph,
    *const u8,
    usize,
    f32,
    *mut Metrics,
);
pub type WorkerPlainMeasure =
    unsafe extern "C" fn(*mut c_void, *const u8, usize, f32, f32, *mut Metrics);
pub type WorkerCtxCreate = unsafe extern "C" fn() -> *mut c_void;
pub type WorkerCtxDrop = unsafe extern "C" fn(*mut c_void);

struct ContextStyledMeasure {
    ctx: *mut c_void,
    measure: WorkerStyledMeasure,
    drop_fn: WorkerCtxDrop,
}

impl Drop for ContextStyledMeasure {
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            unsafe { (self.drop_fn)(self.ctx) };
            self.ctx = ptr::null_mut();
        }
    }
}

impl StyledPlatform for ContextStyledMeasure {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let mut arena = Vec::new();
        let push = |arena: &mut Vec<u8>, text: &str| -> (u32, u32) {
            let off = arena.len() as u32;
            let len = text.len() as u32;
            arena.extend_from_slice(text.as_bytes());
            (off, len)
        };
        let to_style = |s: exact_scene::text::ResolvedStyle, arena: &mut Vec<u8>| {
            let (vo, vc) = push(arena, &s.font_variations.css());
            let (fo, fc) = push(arena, &s.font_features.css());
            exact_scene::ResolvedStyle {
                size: s.font_size,
                weight: s.font_weight.into(),
                slant: s.font_style as u32,
                stretch: s.font_stretch,
                optical: s.font_optical_sizing as u32,
                family: s.font_family.into(),
                line_height_set: u32::from(s.line_height.is_some()),
                line_height: s.line_height.unwrap_or(0.),
                spacing: s.letter_spacing,
                numeric: s.font_variant_numeric.into(),
                ligatures: s.font_variant_ligatures.into(),
                bold: u32::from(s.bold_text),
                variations_offset: vo,
                variations_count: vc,
                features_offset: fo,
                features_count: fc,
            }
        };
        let runs: Vec<_> = r
            .runs
            .iter()
            .map(|run| {
                let (to, tc) = push(&mut arena, &run.text);
                exact_scene::MeasureRun {
                    style: to_style(run.style, &mut arena),
                    text_offset: to,
                    text_count: tc,
                }
            })
            .collect();
        let p = r.paragraph;
        let paragraph = exact_scene::MeasureParagraph {
            strut: to_style(p.strut, &mut arena),
            markup: p.markup as u32,
            direction: p.direction as u32,
            alignment: p.text_align as u32,
            clamp: p.line_clamp,
            overflow: p.text_overflow as u32,
            wrap: p.overflow_wrap as u32,
            whitespace: p.white_space as u32,
            wrap_style: p.text_wrap_style as u32,
            indent: p.text_indent,
            hyphens: p.hyphens as u32,
            trim: p.text_box_trim as u32,
            edge: p.text_box_edge as u32,
        };
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let mut result = Metrics {
            width: f32::NAN,
            height: f32::NAN,
            baseline: f32::NAN,
        };
        unsafe {
            (self.measure)(
                self.ctx,
                runs.as_ptr(),
                runs.len(),
                &paragraph,
                arena.as_ptr(),
                arena.len(),
                width,
                &mut result,
            )
        };
        result
    }
}

struct SendCtxStyled {
    create: WorkerCtxCreate,
    drop_fn: WorkerCtxDrop,
    measure: WorkerStyledMeasure,
}
unsafe impl Send for SendCtxStyled {}

/// # Safety
/// Plan bytes are copied before spawning the worker thread. `create_ctx`/`measure`/`drop_ctx`
/// execute exclusively on the worker thread (zero global state, `P12`).
#[no_mangle]
pub unsafe extern "C" fn exact_worker_create_styled_ctx_inputs(
    bytes: *const u8,
    len: usize,
    id: u64,
    width: f32,
    height: f32,
    font: f32,
    create_ctx: WorkerCtxCreate,
    drop_ctx: WorkerCtxDrop,
    measure: WorkerStyledMeasure,
    links: *mut c_void,
) -> *mut c_void {
    if bytes.is_null() || len == 0 {
        return Box::into_raw(Box::new(WorkerSession::failed(
            "empty plan; embed a compiled plan".into(),
        )))
        .cast();
    }
    let plan_bytes = slice::from_raw_parts(bytes, len).to_vec();
    let viewport = Viewport {
        width,
        height,
        font,
    };
    let open = links.is_null();
    let fns = SendCtxStyled {
        create: create_ctx,
        drop_fn: drop_ctx,
        measure,
    };
    let session = WorkerSession::start(
        move || {
            let ctx = unsafe { (fns.create)() };
            let platform = ContextStyledMeasure {
                ctx,
                measure: fns.measure,
                drop_fn: fns.drop_fn,
            };
            core_styled_engine(&plan_bytes, id, Box::new(platform), viewport)
        },
        open,
        f64::from(height).max(200.0),
    );
    Box::into_raw(Box::new(session)).cast()
}

// SAFETY: Measure / StyledMeasure are function pointers passed from Swift that use pure
// thread-safe CoreText off-main (LLP 1250.001 D1).
struct SendMeasure(Measure);
unsafe impl Send for SendMeasure {}

struct SendStyledMeasure(StyledMeasure);
unsafe impl Send for SendStyledMeasure {}

/// # Safety
/// Plan bytes are copied before spawning the worker thread. `measure` must be thread-safe.
#[no_mangle]
pub unsafe extern "C" fn exact_worker_create_inputs(
    bytes: *const u8,
    len: usize,
    id: u64,
    width: f32,
    height: f32,
    font: f32,
    measure: Option<Measure>,
    links: *mut c_void,
) -> *mut c_void {
    if bytes.is_null() || len == 0 {
        return Box::into_raw(Box::new(WorkerSession::failed(
            "empty plan; embed a compiled plan".into(),
        )))
        .cast();
    }
    let Some(measure) = measure else {
        return Box::into_raw(Box::new(WorkerSession::failed(
            "missing text measurer; supply the platform callback".into(),
        )))
        .cast();
    };
    let plan_bytes = slice::from_raw_parts(bytes, len).to_vec();
    let viewport = Viewport {
        width,
        height,
        font,
    };
    let open = links.is_null();
    let m = SendMeasure(measure);
    let session = WorkerSession::start(
        move || core_engine(&plan_bytes, id, Box::new(PlatformMeasure(m.0)), viewport),
        open,
        f64::from(height).max(200.0),
    );
    Box::into_raw(Box::new(session)).cast()
}

/// # Safety
/// Plan bytes are copied before spawning the worker thread. `measure` must be thread-safe.
#[no_mangle]
pub unsafe extern "C" fn exact_worker_create_styled_inputs(
    bytes: *const u8,
    len: usize,
    id: u64,
    width: f32,
    height: f32,
    font: f32,
    measure: StyledMeasure,
    links: *mut c_void,
) -> *mut c_void {
    if bytes.is_null() || len == 0 {
        return Box::into_raw(Box::new(WorkerSession::failed(
            "empty plan; embed a compiled plan".into(),
        )))
        .cast();
    }
    let plan_bytes = slice::from_raw_parts(bytes, len).to_vec();
    let viewport = Viewport {
        width,
        height,
        font,
    };
    let open = links.is_null();
    let m = SendStyledMeasure(measure);
    let session = WorkerSession::start(
        move || {
            core_styled_engine(
                &plan_bytes,
                id,
                Box::new(PlatformStyledMeasure(m.0)),
                viewport,
            )
        },
        open,
        f64::from(height).max(200.0),
    );
    Box::into_raw(Box::new(session)).cast()
}

/// # Safety
/// Install a host wake callback called from the worker thread when a revision or work lands.
#[no_mangle]
pub unsafe extern "C" fn exact_worker_set_wake(
    raw: *mut c_void,
    ctx: *mut c_void,
    wake_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    if raw.is_null() {
        return;
    }
    (*raw.cast::<WorkerSession>()).set_wake(ctx, wake_fn, drop_fn);
}

/// # Safety
/// The worker session is live. The receiver may write to its context and
/// must not reenter the session.
#[cfg(any(test, feature = "worker-haptics"))]
#[no_mangle]
pub unsafe extern "C" fn exact_worker_take_haptics(
    raw: *mut c_void,
    context: *mut c_void,
    emit: exact_apple_session::HapticEmit,
) {
    let (Some(session), Some(emit)) = (raw.cast::<WorkerSession>().as_ref(), emit) else {
        return;
    };
    let cues = std::mem::take(&mut session.meta.0.lock().unwrap().haptics);
    for code in cues {
        emit(context, code);
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_take(raw: *mut c_void) -> *mut c_void {
    let s = &mut *raw.cast::<WorkerSession>();
    let wait_ms = core::mem::take(&mut s.wait_next_take_ms);
    let rev = if wait_ms > 0 {
        s.take_waiting_ms(wait_ms)
    } else {
        s.drain_mailbox()
    };
    rev.map_or(ptr::null_mut(), |r| Box::into_raw(Box::new(r)).cast())
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_acknowledge(
    raw: *mut c_void,
    ack: *const Acknowledgement,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    let Some(ref worker) = s.worker else {
        return false;
    };
    match worker.acknowledge(*ack) {
        Ok(_) => true,
        Err(v) => {
            s.error = format!("worker acknowledge {v:?}");
            false
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_refuse(
    raw: *mut c_void,
    ack: *const Acknowledgement,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    let Some(ref worker) = s.worker else {
        return false;
    };
    match worker.refuse(*ack) {
        Ok(_) => true,
        Err(v) => {
            s.error = format!("worker refuse {v:?}");
            false
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_scrolled(
    raw: *mut c_void,
    session: u64,
    publication_generation: u32,
    target: *const Target,
    offset: f64,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    let Some(ref worker) = s.worker else {
        return false;
    };
    let t = *target;
    let prev = s.last_scroll_offset.insert(t.node, offset);
    let is_jump = prev.is_some_and(|p| (offset - p).abs() > s.viewport_height * 3.0);
    let value = offset.to_string().into_bytes();
    let record = Observation {
        session,
        revision: t.revision,
        generation: publication_generation,
        node: t.node,
        node_generation: t.generation,
        interaction: 0,
        kind: Observed::Scroll as u32,
        phase: Phase::Changed as u32,
        value_offset: 0,
        value_count: value.len() as u32,
    };
    match worker.post_scroll_coalesced(Event::Observed { record, value }) {
        Ok(_) => {
            if is_jump && !cfg!(exact_host_appkit) {
                // On a discontinuous teleport (> 2.5× viewport), allow the immediate
                // post-flush take() to wait up to 24 ms for the worker's landing revision
                // so the new rows mount in the very first frame (zero blank jump frames!).
                s.wait_next_take_ms = 24;
            }
            true
        }
        Err(Verdict::QueueFull) if !cfg!(exact_host_appkit) => true,
        Err(v) => {
            s.error = format!("worker scroll {v:?}");
            false
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_scroll_quiet(
    raw: *mut c_void,
    node: u32,
    min: *mut f64,
    max: *mut f64,
) -> bool {
    let s = &*raw.cast::<WorkerSession>();
    let m = s.meta.0.lock().unwrap();
    #[cfg(exact_host_appkit)]
    let interval = m
        .appkit
        .visible
        .as_ref()
        .and_then(|frame| frame.quiet.get(&node));
    #[cfg(not(exact_host_appkit))]
    let interval = m.quiet.get(&node);
    let Some(&(lo, hi)) = interval else {
        return false;
    };
    *min = lo;
    *max = hi;
    true
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_scroll_interactive(raw: *mut c_void, active: bool) {
    // Repurpose `active` when `!active` on a jump? No — keep `scroll_interactive` clean;
    // detect a discontinuous jump directly in `exact_worker_scrolled` via offset delta!
    let _ = (raw, active);
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_take_renewed(
    _raw: *mut c_void,
    _context: *mut c_void,
    _emit: extern "C" fn(*mut c_void, u32),
) {
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_fixtures(
    raw: *mut c_void,
    bytes: *const u8,
    len: usize,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    if bytes.is_null() || len == 0 {
        return false;
    }
    let data = slice::from_raw_parts(bytes, len).to_vec();
    *s.fixtures_rx.lock().unwrap() = Some(data);
    // Queue a non-blocking open("/") so the worker applies fixtures and settles all
    // resource fetches on the worker thread, then wakes main once the populated scene lands.
    if let Some(ref worker) = s.worker {
        let _ = worker.open("/");
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_open(raw: *mut c_void, url: *const u8, len: usize) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    let Some(ref worker) = s.worker else {
        return false;
    };
    let slice = if url.is_null() || len == 0 {
        b"/"
    } else {
        slice::from_raw_parts(url, len)
    };
    let Ok(u) = core::str::from_utf8(slice) else {
        return false;
    };
    let stripped = exact_apple_session::strip_app_scheme(u);
    worker.open(stripped).is_ok()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_resize(
    raw: *mut c_void,
    width: f32,
    height: f32,
    font: f32,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    s.viewport_height = f64::from(height).max(200.0);
    let Some(ref worker) = s.worker else {
        return false;
    };
    worker
        .resize(Viewport {
            width,
            height,
            font,
        })
        .is_ok()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_run(_raw: *mut c_void) -> bool {
    true
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_run_shown(_raw: *mut c_void, ran: *mut bool) -> bool {
    if !ran.is_null() {
        *ran = false;
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_shown_identity(raw: *mut c_void) -> *mut ShownIdentity {
    let s = &*raw.cast::<WorkerSession>();
    s.shown()
        .map_or(ptr::null_mut(), |id| Box::into_raw(Box::new(id)))
}

impl WorkerSession {
    fn shown(&self) -> Option<ShownIdentity> {
        let m = self.meta.0.lock().unwrap();
        #[cfg(exact_host_appkit)]
        {
            m.appkit.visible.as_ref().and_then(|frame| frame.shown)
        }
        #[cfg(not(exact_host_appkit))]
        {
            m.shown_identity
        }
    }

    unsafe fn queue_input(
        &mut self,
        target: Target,
        identity: ShownIdentity,
        input: Event,
        queued: *mut bool,
    ) -> bool {
        if let Some(q) = queued.as_mut() {
            *q = false
        }
        let Some(worker) = &self.worker else {
            return false;
        };
        let event = Event::Shown {
            revision: target.revision,
            generation: target.generation,
            input: Box::new(input),
        };
        let mut identities = self.pending_shown.lock().unwrap();
        identities.push_back(identity);
        match worker.post_reserving_slot(event) {
            Ok(_) => {
                if let Some(q) = queued.as_mut() {
                    *q = true
                }
                true
            }
            Err(v) => {
                identities.pop_back();
                self.error = format!("worker input {v:?}");
                false
            }
        }
    }

    unsafe fn post_input(
        &mut self,
        t: Target,
        identity: *const ShownIdentity,
        input: Event,
        queued: *mut bool,
    ) -> bool {
        if let Some(q) = queued.as_mut() {
            *q = false
        }
        let shown = if !identity.is_null() {
            *identity
        } else if let Some(id) = self.shown() {
            id
        } else {
            self.error = "missing shown identity; query shown_identity first".into();
            return false;
        };
        self.queue_input(t, shown, input, queued)
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_press(
    raw: *mut c_void,
    target: *const Target,
    identity: *const ShownIdentity,
    queued: *mut bool,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    s.post_input(
        *target,
        identity,
        Event::Press {
            node: (*target).node,
        },
        queued,
    )
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_text(
    raw: *mut c_void,
    target: *const Target,
    identity: *const ShownIdentity,
    bytes: *const u8,
    len: usize,
    queued: *mut bool,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    if !queued.is_null() {
        *queued = false;
    }
    if bytes.is_null() && len > 0 {
        return false;
    }
    let slice = if len == 0 {
        &[]
    } else {
        slice::from_raw_parts(bytes, len)
    };
    let Ok(text) = core::str::from_utf8(slice) else {
        return false;
    };
    s.post_input(
        *target,
        identity,
        Event::Text {
            node: (*target).node,
            text: text.into(),
        },
        queued,
    )
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_back(raw: *mut c_void) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    s.worker
        .as_ref()
        .is_some_and(|w| w.post_reserving_slot(Event::Back).is_ok())
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_dismiss_modal(
    raw: *mut c_void,
    modal_root_visit: u64,
    _count: u32,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    s.worker.as_ref().is_some_and(|w| {
        w.post_reserving_slot(Event::DismissModal { modal_root_visit })
            .is_ok()
    })
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_error(raw: *mut c_void, len: *mut usize) -> *const u8 {
    let s = &mut *raw.cast::<WorkerSession>();
    s.output = core::mem::take(&mut s.error);
    *len = s.output.len();
    s.output.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_url(raw: *mut c_void, len: *mut usize) -> *const u8 {
    let s = &mut *raw.cast::<WorkerSession>();
    s.output = s.meta.0.lock().unwrap().url.clone();
    *len = s.output.len();
    s.output.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_free(raw: *mut c_void) {
    if !raw.is_null() {
        drop(Box::from_raw(raw.cast::<WorkerSession>()));
    }
}

#[cfg(any(exact_host_appkit, test))]
#[path = "worker_mac.rs"]
mod mac;
#[cfg(any(exact_host_appkit, test))]
pub use mac::*;

#[path = "worker_carrier.rs"]
mod carrier_ffi;
pub use carrier_ffi::*;

#[cfg(all(test, not(feature = "shown-archive"), not(exact_core_product)))]
#[path = "worker_tests.rs"]
mod worker_tests;
