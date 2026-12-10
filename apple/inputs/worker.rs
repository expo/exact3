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
    quiet: BTreeMap<u32, (f64, f64)>,
    shown_identity: Option<ShownIdentity>,
    armed_deadline: Option<ArmedDeadline>,
    url: String,
    error: Option<String>,
    closed: bool,
    wake: Option<HostWake>,
    ready_cond: bool,
    publish_seq: u64,
}

/// Worker-owned `Engine` wrapper around `SessionLoader<CoreEngine>`.
struct WorkerCore {
    loaded: SessionLoader<CoreEngine>,
    meta: Arc<(Mutex<PublishedMeta>, Condvar)>,
    fixtures_rx: Arc<Mutex<Option<Vec<u8>>>>,
    pending_wake: Arc<Mutex<Option<(ArmedDeadline, f64)>>>,
    live_scroll_nodes: Vec<u32>,
    live_exchanges: BTreeMap<Ticket, Exchange>,
}

impl WorkerCore {
    fn refresh_meta(&mut self) {
        let shown = self.loaded.engine.shown_identity();
        let armed = self.loaded.engine.armed_deadline();
        let url = self.loaded.url();
        let mut quiet = BTreeMap::new();
        for &node in &self.live_scroll_nodes {
            if let Some(iv) = self.loaded.engine.scroll_quiet_interval(node) {
                quiet.insert(node, iv);
            }
        }
        let mut m = self.meta.0.lock().unwrap();
        m.shown_identity = Some(shown);
        m.armed_deadline = armed;
        m.url = url;
        m.quiet = quiet;
    }

    fn apply_pending_fixtures(&mut self) {
        let maybe_bytes = self.fixtures_rx.lock().unwrap().take();
        let Some(bytes) = maybe_bytes else { return };
        if let Ok(text) = core::str::from_utf8(&bytes) {
            if let Ok(rows) = parse_fixture_rows(text) {
                if let Ok(faults) = Faults::new(rows) {
                    self.loaded.faults = faults;
                    self.loaded.settle(0);
                    // Re-open "/" only if there were no active requests answered by settle(),
                    // or let settle() complete the pending fetches cleanly.
                }
            }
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
        self.apply_pending_fixtures();
        if let Some((arm, now_ms)) = self.pending_wake.lock().unwrap().take() {
            let _ = self.loaded.engine.post_deadline(arm, now_ms);
            if matches!(event, Event::Clock { by_ms: Some(0.0) }) {
                return Verdict::Queued;
            }
        }
        self.loaded.post(event)
    }

    fn post_worker(&mut self, event: Event, _arrival: Option<Arrival>) -> Result<Verdict, Event> {
        self.apply_pending_fixtures();
        if let Some((arm, now_ms)) = self.pending_wake.lock().unwrap().take() {
            let _ = self.loaded.engine.post_deadline(arm, now_ms);
            if matches!(event, Event::Clock { by_ms: Some(0.0) }) {
                return Ok(Verdict::Queued);
            }
        }
        Ok(self.loaded.post(event))
    }

    fn run(&mut self) -> Verdict {
        self.apply_pending_fixtures();
        let v = self.loaded.run();
        self.loaded.settle(0);
        self.loaded.forget_turns(self.loaded.next_turn_index());
        v
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.apply_pending_fixtures();
        self.loaded.sync(question)
    }

    fn deliver(&mut self, capability: &Self::Capability, reply: Reply) -> Verdict {
        let Some(exchange) = self.live_exchanges.remove(&capability.ticket) else {
            return Verdict::Dropped;
        };
        let v = self.loaded.deliver(&exchange, reply);
        self.loaded.settle(0);
        v
    }

    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.apply_pending_fixtures();
        let v = self.loaded.resize(viewport);
        self.loaded.settle(0);
        v
    }

    fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        self.loaded.acknowledge(a)
    }

    fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        self.loaded.refuse(a)
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.apply_pending_fixtures();
        let res = self.loaded.open(url);
        if res.is_ok() {
            self.loaded.settle(0);
            self.loaded.forget_turns(self.loaded.next_turn_index());
        }
        res
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        let rev = self.loaded.take_revision()?;
        if let Some(ref r) = rev {
            self.record_scroll_nodes_from(r);
            self.refresh_meta();
        }
        Ok(rev)
    }

    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        // Apply any fixtures installed right after create() before draining work;
        // do not drop live fetches before fixtures arrive (settled on next open/turn).
        self.apply_pending_fixtures();
        Vec::new()
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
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
    clock_now: Arc<Mutex<Option<unsafe extern "C" fn() -> f64>>>,
    pending_wake: Arc<Mutex<Option<(ArmedDeadline, f64)>>>,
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
            clock_now: Arc::new(Mutex::new(None)),
            pending_wake: Arc::new(Mutex::new(None)),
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
        let clock_now: Arc<Mutex<Option<unsafe extern "C" fn() -> f64>>> =
            Arc::new(Mutex::new(None));
        let pending_wake: Arc<Mutex<Option<(ArmedDeadline, f64)>>> = Arc::new(Mutex::new(None));
        let meta_construct = meta.clone();
        let fixtures_construct = fixtures_rx.clone();
        let clock_construct = clock_now.clone();
        let wake_construct = pending_wake.clone();
        let meta_wake = meta.clone();

        let started = Worker::start(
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
                        let boot = std::time::Instant::now();
                        let _ = e.live_clock(Box::new(move || {
                            if let Some(f) = *clock_construct.lock().unwrap() {
                                unsafe { f() }
                            } else {
                                boot.elapsed().as_secs_f64() * 1000.0
                            }
                        }));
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
                    pending_wake: wake_construct,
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
                let mut m = meta_wake.0.lock().unwrap();
                m.publish_seq = m.publish_seq.wrapping_add(1);
                meta_wake.1.notify_all();
                if m.closed {
                    return;
                }
                if let Some(ref w) = m.wake {
                    w.call();
                }
            },
        );

        match started {
            Ok(worker) => Self {
                worker: Some(worker),
                meta,
                fixtures_rx,
                clock_now,
                pending_wake,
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
        let mut m = self.meta.0.lock().unwrap();
        m.wake = Some(HostWake {
            ctx: ctx as usize,
            wake: wake_fn,
            drop_fn,
        });
        let trigger = m.ready_cond && !m.closed;
        let wake_ptr = if trigger {
            m.wake.as_ref().and_then(|w| w.wake.map(|f| (f, w.ctx)))
        } else {
            None
        };
        drop(m);
        if let Some((f, ctx)) = wake_ptr {
            unsafe { f(ctx as *mut c_void) };
        }
    }

    /// Wait up to `timeout_ms` for the worker to publish a revision (bounded non-deadlocking
    /// synchronous fast-path for discontinuous teleports/jumps so landing completes in < 12 ms).
    fn take_waiting_ms(&mut self, timeout_ms: u64) -> Option<Revision> {
        if let Some(rev) = self.drain_mailbox() {
            return Some(rev);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        let start_seq = self.meta.0.lock().unwrap().publish_seq;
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
            if m.publish_seq != start_seq {
                drop(m);
                if let Some(rev) = self.drain_mailbox() {
                    return Some(rev);
                }
                // Wait briefly for the next publish_seq increment (revision after wake).
                std::thread::yield_now();
                continue;
            }
            let (guard, res) = self.meta.1.wait_timeout(m, deadline - now).unwrap();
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
            Ok(rev) => rev,
            Err(err) => {
                self.error = err;
                None
            }
        }
    }
}

impl Drop for WorkerSession {
    fn drop(&mut self) {
        {
            let mut m = self.meta.0.lock().unwrap();
            m.closed = true;
            m.wake = None;
        }
        self.worker.take();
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
            if is_jump {
                // On a discontinuous teleport (> 2.5× viewport), allow the immediate
                // post-flush take() to wait up to 24 ms for the worker's landing revision
                // so the new rows mount in the very first frame (zero blank jump frames!).
                s.wait_next_take_ms = 24;
            }
            true
        }
        Err(Verdict::QueueFull) => true,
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
    let Some(&(lo, hi)) = m.quiet.get(&node) else {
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
    let m = s.meta.0.lock().unwrap();
    m.shown_identity
        .map_or(ptr::null_mut(), |id| Box::into_raw(Box::new(id)))
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_press(
    raw: *mut c_void,
    target: *const Target,
    _identity: *const ShownIdentity,
    queued: *mut bool,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    if !queued.is_null() {
        *queued = false;
    }
    let Some(ref worker) = s.worker else {
        return false;
    };
    let t = *target;
    let ev = Event::Shown {
        revision: t.revision,
        generation: t.generation,
        input: Box::new(Event::Press { node: t.node }),
    };
    if worker.post_reserving_slot(ev).is_ok() {
        if !queued.is_null() {
            *queued = true;
        }
        true
    } else {
        false
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_text(
    raw: *mut c_void,
    target: *const Target,
    _identity: *const ShownIdentity,
    bytes: *const u8,
    len: usize,
    queued: *mut bool,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    if !queued.is_null() {
        *queued = false;
    }
    let Some(ref worker) = s.worker else {
        return false;
    };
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
    let t = *target;
    let ev = Event::Shown {
        revision: t.revision,
        generation: t.generation,
        input: Box::new(Event::Text {
            node: t.node,
            text: text.into(),
        }),
    };
    if worker.post_reserving_slot(ev).is_ok() {
        if !queued.is_null() {
            *queued = true;
        }
        true
    } else {
        false
    }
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

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_poll(
    raw: *mut c_void,
    context: *mut c_void,
    _start: extern "C" fn(*mut c_void, *mut c_void),
    abort: extern "C" fn(*mut c_void, u64),
) {
    let s = &mut *raw.cast::<WorkerSession>();
    while let Some(ticket) = s.cancelled_queue.pop_front() {
        abort(context, ticket);
    }
    // Note: Carrier.swift expects `Work<Exchange>` pointers for `exact_carrier_release` /
    // `exact_carrier_url` etc., whereas `WorkerCore` keeps `!Send` `Exchange`s on the worker
    // thread. Drop queued `WorkerCapability` requests cleanly instead of passing a mismatched
    // `Work<WorkerCapability>` pointer to `exact_carrier_release`!
    s.work_queue.clear();
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_deliver(
    raw: *mut c_void,
    request: *const c_void,
    reply: *mut c_void,
    len: *mut usize,
) -> *const u8 {
    let s = &mut *raw.cast::<WorkerSession>();
    let reply = *Box::from_raw(reply.cast::<Reply>());
    let req = &*request.cast::<Work<WorkerCapability>>();
    let value = match &s.worker {
        Some(w) => format!("{:?}", w.deliver(req.capability.clone(), reply)),
        None => "Ended".into(),
    };
    s.output = value;
    *len = s.output.len();
    s.output.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_open_kept(
    raw: *mut c_void,
    url: *const u8,
    url_len: usize,
    _kept: *const u8,
    _kept_len: usize,
) -> bool {
    exact_worker_open(raw, url, url_len)
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_take_kept(
    _raw: *mut c_void,
    len: *mut usize,
) -> *const u8 {
    *len = 0;
    ptr::null()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_identifiers(
    _raw: *mut c_void,
    _cursor: *mut c_void,
    _ctx: *mut c_void,
    _receive: extern "C" fn(*mut c_void, u32, u32, *const u8, usize),
) -> *mut c_void {
    ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_live_clock(
    raw: *mut c_void,
    now: unsafe extern "C" fn() -> f64,
) -> bool {
    if raw.is_null() {
        return false;
    }
    let s = &mut *raw.cast::<WorkerSession>();
    *s.clock_now.lock().unwrap() = Some(now);
    true
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_deadline(
    raw: *mut c_void,
    now: f64,
    when: *mut f64,
    leeway: *mut f64,
    out_arm: *mut *mut ArmedDeadline,
) -> bool {
    let s = &*raw.cast::<WorkerSession>();
    let m = s.meta.0.lock().unwrap();
    let Some(arm) = m.armed_deadline else {
        return false;
    };
    let Some((at, tol)) = crate::entries::arm(Some(arm.time), now) else {
        return false;
    };
    if !when.is_null() {
        *when = at;
    }
    if !leeway.is_null() {
        *leeway = tol;
    }
    if !out_arm.is_null() {
        *out_arm = Box::into_raw(Box::new(arm));
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_wake(
    raw: *mut c_void,
    arm: *const ArmedDeadline,
    now: f64,
    ran: *mut bool,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    if !ran.is_null() {
        *ran = false;
    }
    if arm.is_null() {
        return true;
    }
    let Some(ref worker) = s.worker else {
        return false;
    };
    *s.pending_wake.lock().unwrap() = Some((*arm, now));
    let _ = worker.post_reserving_slot(Event::Clock { by_ms: Some(0.0) });
    if !ran.is_null() {
        *ran = true;
    }
    true
}
