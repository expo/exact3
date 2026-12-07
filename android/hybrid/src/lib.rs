//! Android hybrid host session over the shared Exact engine and scene (LLP 1207 D5, Q2).
//!
//! Draws layout boxes, borders, text, images, and lists through HWUI `RenderNode`s while
//! delegating text input, accessibility, scroll physics, and networking to native Android
//! platform primitives. Every mutable state hangs off [`Session`] (P12).

#[cfg(exact_native)]
use exact_engine_api::InsetViewport;
use exact_engine_api::{
    Acknowledgement, Engine, Event, FailureKind, Measurement, Metrics, Reply, SafeAreaInsets,
    ScrollMotion, ShownInputs, StyledPlatform, Verdict, Viewport,
};
#[cfg(not(exact_core_product))]
use exact_engine_images::Imaged;
#[cfg(not(exact_core_product))]
use exact_engine_interim::{CapturedInputs, Interim, Links};
#[cfg(not(exact_core_product))]
use exact_kernel::{generated::StyleId, AxisOffer, ColorValue, ObjectFit, PropId, TextAlign};
use exact_loader::{Exchange, Loader, Request, Transport};
use exact_plan::launch_set::LaunchSet;
use exact_plan::Plan;
#[cfg(exact_core_product)]
use exact_scene::text::AxisOffer;
#[cfg(exact_native)]
use exact_scene::Gesture;
#[cfg(exact_core_product)]
use exact_scene::TextStyle;
use exact_scene::{
    flag, ClipRect, Font, Heading, Kind, Label, Paint, Revision, Role, Snapshot, Table, Target,
    Text, TextColour,
};
#[cfg(all(exact_core_product, exact_native))]
use exact_scene::{Effect, FieldHints};
#[cfg(any(not(exact_core_product), exact_canvas_images))]
use exact_scene::{ImageSource, ImageStyle};
#[cfg(not(exact_core_product))]
use exact_scene_images as exact_scene;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[cfg(exact_core_product)]
mod core_engine;
pub mod entries_delta;
pub mod gestures;
#[cfg(target_os = "android")]
mod jni;
pub mod window;

/// Maximum accepted HTTP response body size (16 MiB).
pub const BODY_CEILING: usize = 16 * 1024 * 1024;

/// Maximum cached styled text measurement entries per session.
const MEASURE_CACHE_CAP: usize = 4096;

/// Platform text measurer passed from Android (or a hostless test double).
pub trait AndroidMeasure: 'static {
    fn measure(
        &self,
        text: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        tabular_nums: bool,
        max_width: f32,
    ) -> Metrics;
}

/// Deterministic fallback measurer for hostless unit tests.
pub struct FixedMeasure;

impl AndroidMeasure for FixedMeasure {
    fn measure(
        &self,
        text: &str,
        font_size: f32,
        _font_weight: u16,
        line_height: f32,
        _tabular_nums: bool,
        max_width: f32,
    ) -> Metrics {
        let natural = text.chars().count() as f32 * font_size * 0.55;
        let line_h = if line_height > 0.0 {
            line_height
        } else {
            font_size * 1.25
        };
        if max_width.is_finite() && max_width > 0.0 && natural > max_width {
            let lines = (natural / max_width).ceil().max(1.0);
            Metrics {
                width: max_width,
                height: lines * line_h,
                baseline: font_size,
            }
        } else {
            Metrics {
                width: if max_width.is_finite() {
                    natural.min(max_width.max(0.0))
                } else {
                    natural
                },
                height: line_h,
                baseline: font_size,
            }
        }
    }
}

#[derive(Hash, PartialEq, Eq)]
struct MeasureKey {
    text: String,
    size_bits: u32,
    weight: u16,
    line_bits: u32,
    tabular: bool,
    width_bits: u32,
}

struct CachedMeasure<M: AndroidMeasure> {
    inner: M,
    cache: RefCell<HashMap<MeasureKey, Metrics>>,
}

impl<M: AndroidMeasure> CachedMeasure<M> {
    fn new(inner: M) -> Self {
        Self {
            inner,
            cache: RefCell::new(HashMap::with_capacity(512)),
        }
    }
}

impl<M: AndroidMeasure> StyledPlatform for CachedMeasure<M> {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let mut combined = String::new();
        for run in r.runs {
            combined.push_str(&run.text);
        }
        let style = r.runs.first().map_or(r.paragraph.strut, |run| run.style);
        let font_size = style.font_size;
        let font_weight = style.font_weight;
        let line_height = style.line_height.unwrap_or(0.0);
        let tabular = u32::from(style.font_variant_numeric) & 1 != 0;
        let max_width = match r.width {
            AxisOffer::Definite(w) => w,
            AxisOffer::MinContent => 0.0,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        let key = MeasureKey {
            text: combined,
            size_bits: font_size.to_bits(),
            weight: font_weight,
            line_bits: line_height.to_bits(),
            tabular,
            width_bits: max_width.to_bits(),
        };
        if let Some(&cached) = self.cache.borrow().get(&key) {
            return cached;
        }
        let metrics = self.inner.measure(
            &key.text,
            font_size,
            font_weight,
            line_height,
            tabular,
            max_width,
        );
        let mut map = self.cache.borrow_mut();
        if map.len() >= MEASURE_CACHE_CAP {
            map.clear();
        }
        map.insert(key, metrics);
        metrics
    }
}

/// Outbound HTTP request emitted by the engine loader for Android's transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHttp {
    pub id: u64,
    pub method: String,
    pub url: String,
}

struct QueueTransport {
    next_id: u64,
    exchanges: BTreeMap<u64, Exchange>,
    started: Vec<PendingHttp>,
    aborted: Vec<u64>,
}

impl QueueTransport {
    fn new() -> Self {
        Self {
            next_id: 1,
            exchanges: BTreeMap::new(),
            started: Vec::new(),
            aborted: Vec::new(),
        }
    }
}

impl Transport for QueueTransport {
    fn start(&mut self, exchange: Exchange, request: &Request) {
        let id = self.next_id;
        self.next_id += 1;
        self.exchanges.insert(id, exchange);
        self.started.push(PendingHttp {
            id,
            method: request.method.clone(),
            url: request.url.clone(),
        });
    }

    fn abort(&mut self, exchange: &Exchange) {
        let ticket = exchange.info().ticket;
        if let Some((&id, _)) = self
            .exchanges
            .iter()
            .find(|(_, ex)| ex.info().ticket == ticket)
        {
            self.exchanges.remove(&id);
            self.aborted.push(id);
        }
    }
}

/// Derive unconditional launch `GET` URLs directly from a compiled plan before boot.
pub fn launch_urls(plan_bytes: &[u8], url: &str) -> Vec<String> {
    let Ok(plan) = Plan::decode(plan_bytes) else {
        return Vec::new();
    };
    let set = LaunchSet::derive(&plan);
    let mut out = Vec::new();
    for row in &set.rows {
        if let Some(req) = exact_loader::launch::resolve(&plan, row, url) {
            if req.method.eq_ignore_ascii_case("GET") && !out.contains(&req.url) {
                out.push(req.url);
            }
        }
    }
    out
}

const MASK_GEOM: u8 = 1 << 0;
const MASK_PAINT: u8 = 1 << 1;
const MASK_TEXT_STYLE: u8 = 1 << 2;
const MASK_CLIP: u8 = 1 << 3;
const MASK_SCROLL: u8 = 1 << 4;
const MASK_CHILDREN: u8 = 1 << 5;
const MASK_TEXT_STR: u8 = 1 << 6;
const MASK_META_STR: u8 = 1 << 7;
const MASK_ALL: u8 = 0xFF;

#[cfg(not(exact_core_product))]
type ActiveEngine = Interim<CapturedInputs<false, true>>;
#[cfg(exact_core_product)]
type ActiveEngine = core_engine::CoreEngine;

/// One owner-thread Android session holding the engine, loader, and retained scene snapshot.
pub struct Session {
    #[cfg(not(exact_core_product))]
    imaged: Imaged<CapturedInputs<false, true>>,
    #[cfg(exact_core_product)]
    engine: core_engine::CoreEngine,
    loader: Loader<<ActiveEngine as Engine>::Capability>,
    transport: QueueTransport,
    snapshot: Snapshot,
    roots: Vec<u32>,
    prev_inert: BTreeSet<u32>,
    prev_quiet: HashMap<u32, (u32, u32)>,
    sent_nodes: HashMap<u32, u32>,
    sent_children: HashMap<u32, Vec<u32>>,
    gesture_nodes: BTreeSet<u32>,
    prev_gesture_styles: HashMap<u32, (u8, [u32; 6])>,
    #[cfg(exact_core_product)]
    test_id_cursor: Option<(u64, u64)>,
    #[cfg(exact_core_product)]
    test_ids: HashMap<u32, String>,
    #[cfg(exact_core_product)]
    scrollables: BTreeSet<u32>,
    delta_buf: Vec<u8>,
    dark: bool,
    pending_theme_refresh: bool,
    error: String,
    #[cfg(test)]
    seed_drop_quiet_interval: bool,
    #[cfg(test)]
    seed_ignore_dark: bool,
    #[cfg(test)]
    seed_force_full_delta: bool,
}

impl Session {
    #[inline]
    fn engine(&self) -> &ActiveEngine {
        #[cfg(not(exact_core_product))]
        {
            &self.imaged.engine
        }
        #[cfg(exact_core_product)]
        {
            &self.engine
        }
    }

    #[inline]
    fn engine_mut(&mut self) -> &mut ActiveEngine {
        #[cfg(not(exact_core_product))]
        {
            &mut self.imaged.engine
        }
        #[cfg(exact_core_product)]
        {
            &mut self.engine
        }
    }

    #[inline]
    fn run_engine(&mut self) -> Verdict {
        #[cfg(not(exact_core_product))]
        {
            self.imaged.run()
        }
        #[cfg(exact_core_product)]
        {
            self.engine.run()
        }
    }

    /// Boot a compiled plan with the initial viewport, safe-area insets, and text measurer.
    pub fn boot<M: AndroidMeasure>(
        plan: &[u8],
        session_id: u64,
        viewport: Viewport,
        insets: SafeAreaInsets,
        measure: M,
    ) -> Result<Self, String> {
        #[cfg(not(exact_core_product))]
        let mut engine = {
            let links = Interim::required_links(plan).unwrap_or(Links::ALL);
            let mut engine = exact_engine_interim::Calling::<CapturedInputs<false, true>>::from_styled_plan_inputs::<true>(
                plan,
                session_id,
                Box::new(CachedMeasure::new(measure)),
                viewport,
                links,
            )?
            .into_interim();
            engine.set_row_reuse(true);
            #[cfg(exact_native)]
            engine.install_gesture_receiver();
            engine
        };
        #[cfg(exact_core_product)]
        let mut engine = core_engine::boot(
            plan,
            session_id,
            Box::new(CachedMeasure::new(measure)),
            viewport,
        )?;
        #[cfg(exact_native)]
        if insets != SafeAreaInsets::default() {
            let _ = engine.resize_with_insets(viewport, insets);
        }
        #[cfg(not(exact_native))]
        let _ = insets;
        engine
            .open("/")
            .map_err(|error| format!("open /: {error:?}"))?;
        #[cfg(not(exact_core_product))]
        let imaged = Imaged::new(engine, session_id)?;
        let mut out = Self {
            #[cfg(not(exact_core_product))]
            imaged,
            #[cfg(exact_core_product)]
            engine,
            loader: Loader::new(BODY_CEILING),
            transport: QueueTransport::new(),
            snapshot: Snapshot::default(),
            roots: Vec::new(),
            prev_inert: BTreeSet::new(),
            prev_quiet: HashMap::new(),
            sent_nodes: HashMap::with_capacity(512),
            sent_children: HashMap::with_capacity(256),
            gesture_nodes: BTreeSet::new(),
            prev_gesture_styles: HashMap::new(),
            #[cfg(exact_core_product)]
            test_id_cursor: None,
            #[cfg(exact_core_product)]
            test_ids: HashMap::with_capacity(256),
            #[cfg(exact_core_product)]
            scrollables: BTreeSet::new(),
            delta_buf: Vec::with_capacity(16 * 1024),
            dark: false,
            pending_theme_refresh: false,
            error: String::new(),
            #[cfg(test)]
            seed_drop_quiet_interval: false,
            #[cfg(test)]
            seed_ignore_dark: false,
            #[cfg(test)]
            seed_force_full_delta: false,
        };
        out.pump_loader(0);
        Ok(out)
    }

    pub fn last_error(&self) -> &str {
        &self.error
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn roots(&self) -> &[u32] {
        &self.roots
    }

    /// Update the active colour scheme (`true` = dark, `false` = light).
    /// Returns `true` when the colour scheme changed.
    pub fn set_dark(&mut self, dark: bool) -> bool {
        #[cfg(test)]
        if self.seed_ignore_dark {
            return false;
        }
        if self.dark == dark {
            return false;
        }
        self.dark = dark;
        if !self.roots.is_empty() {
            self.pending_theme_refresh = true;
        }
        true
    }

    fn pump_loader(&mut self, now_ms: u64) {
        #[cfg(not(exact_core_product))]
        {
            let _ = self
                .loader
                .pump(&mut self.imaged.engine, &mut self.transport, now_ms);
            let _ = self
                .imaged
                .engine
                .forget_turns(self.imaged.engine.next_turn_index());
        }
        #[cfg(exact_core_product)]
        {
            let _ = self
                .loader
                .pump(&mut self.engine, &mut self.transport, now_ms);
            let _ = self.engine.forget_turns(self.engine.next_turn_index());
        }
    }

    /// Take newly issued HTTP requests queued by the loader since the previous call.
    pub fn take_http_requests(&mut self) -> Vec<PendingHttp> {
        std::mem::take(&mut self.transport.started)
    }

    /// Deliver an HTTP response for a previously issued request.
    pub fn complete_http(
        &mut self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        now_ms: u64,
    ) -> bool {
        let Some(exchange) = self.transport.exchanges.remove(&id) else {
            return false;
        };
        let verdict = self.loader.complete(
            &exchange,
            Reply::Response {
                status,
                headers,
                body,
            },
            now_ms,
        );
        self.pump_loader(now_ms);
        matches!(verdict, Verdict::Queued | Verdict::Accepted)
    }

    /// Deliver an HTTP transport failure for a previously issued request.
    pub fn fail_http(&mut self, id: u64, now_ms: u64) -> bool {
        let Some(exchange) = self.transport.exchanges.remove(&id) else {
            return false;
        };
        let verdict = self.loader.complete(
            &exchange,
            Reply::Failed {
                kind: FailureKind::Network,
                message: "network error".into(),
            },
            now_ms,
        );
        self.pump_loader(now_ms);
        matches!(verdict, Verdict::Queued | Verdict::Accepted)
    }

    /// Post and run a press interaction against a displayed node.
    pub fn press(&mut self, revision: u64, node: u32, generation: u32, now_ms: u64) -> bool {
        if !self
            .snapshot
            .accepts_target(&Target::new(revision, node, generation))
        {
            return false;
        }
        #[cfg(not(exact_core_product))]
        let v = {
            let target = ::exact_scene::Target::new(revision, node, generation);
            let id = self.imaged.engine.shown_identity();
            self.imaged.scene.dispatch_shown(
                &mut self.imaged.engine,
                id,
                target,
                Event::Press { node },
            )
        };
        #[cfg(exact_core_product)]
        let v = {
            if self.engine_mut().post(Event::Press { node }) != Verdict::Queued {
                return false;
            }
            self.run_engine()
        };
        self.pump_loader(now_ms);
        matches!(v, Verdict::Accepted | Verdict::Idle | Verdict::Dropped)
    }

    /// Post and run a text edit against a displayed input node.
    pub fn text(
        &mut self,
        revision: u64,
        node: u32,
        generation: u32,
        value: String,
        now_ms: u64,
    ) -> bool {
        if !self
            .snapshot
            .accepts_target(&Target::new(revision, node, generation))
        {
            return false;
        }
        #[cfg(not(exact_core_product))]
        let v = {
            let target = ::exact_scene::Target::new(revision, node, generation);
            let id = self.imaged.engine.shown_identity();
            self.imaged.scene.dispatch_shown(
                &mut self.imaged.engine,
                id,
                target,
                Event::Text { node, text: value },
            )
        };
        #[cfg(exact_core_product)]
        let v = {
            if self.engine_mut().post(Event::Text { node, text: value }) != Verdict::Queued {
                return false;
            }
            self.run_engine()
        };
        self.pump_loader(now_ms);
        matches!(v, Verdict::Accepted | Verdict::Idle | Verdict::Dropped)
    }

    /// Post and run a captured-shown native event (including gesture commits, `LLP 1215.003` D3).
    pub fn native_event(
        &mut self,
        revision: u64,
        node: u32,
        generation: u32,
        wire_kind: u32,
        value: String,
        now_ms: u64,
    ) -> bool {
        #[cfg(all(exact_native, not(exact_core_product)))]
        {
            let target = ::exact_scene::Target::new(revision, node, generation);
            let Some(kind) = ::exact_scene::NativeEvent::of(wire_kind) else {
                return false;
            };
            let id = self.imaged.engine.shown_identity();
            let v = self.imaged.scene.dispatch_shown(
                &mut self.imaged.engine,
                id,
                target,
                Event::Native {
                    target,
                    kind,
                    request: 0,
                    value,
                },
            );
            self.pump_loader(now_ms);
            matches!(v, Verdict::Accepted | Verdict::Idle)
        }
        #[cfg(all(exact_native, exact_core_product))]
        {
            let target = Target::new(revision, node, generation);
            let Some(kind) = exact_scene::NativeEvent::of(wire_kind) else {
                return false;
            };
            let ev = Event::Native {
                target,
                kind,
                request: 0,
                value,
            };
            if self.engine_mut().post(ev) != Verdict::Queued {
                return false;
            }
            let v = self.run_engine();
            self.pump_loader(now_ms);
            matches!(v, Verdict::Accepted | Verdict::Idle)
        }
        #[cfg(not(exact_native))]
        {
            let _ = (revision, node, generation, wire_kind, value, now_ms);
            false
        }
    }

    /// Post and run a scroll offset update for a scroll or list container.
    pub fn scroll(&mut self, node: u32, offset_y: f64, now_ms: u64) -> bool {
        let event = Event::Scroll {
            node,
            motion: ScrollMotion::Offset(offset_y),
            position: None,
        };
        if self.engine_mut().post(event) != Verdict::Queued {
            return false;
        }
        let v = self.run_engine();
        self.pump_loader(now_ms);
        matches!(v, Verdict::Accepted | Verdict::Idle | Verdict::Dropped)
    }

    /// Post and run a back navigation event.
    pub fn back(&mut self, now_ms: u64) -> bool {
        if self.engine_mut().post(Event::Back) != Verdict::Queued {
            return false;
        }
        let v = self.run_engine();
        self.pump_loader(now_ms);
        matches!(v, Verdict::Accepted | Verdict::Idle | Verdict::Dropped)
    }

    /// Update viewport dimensions and safe-area insets.
    pub fn resize(&mut self, viewport: Viewport, insets: SafeAreaInsets, now_ms: u64) -> bool {
        #[cfg(exact_native)]
        let v = self.engine_mut().resize_with_insets(viewport, insets);
        #[cfg(not(exact_native))]
        let v = {
            let _ = insets;
            self.engine_mut().resize(viewport)
        };
        self.pump_loader(now_ms);
        v == Verdict::Accepted
    }

    /// Query the quiet scroll interval `[lo, hi]` where scroll reports need not wake the engine.
    pub fn quiet_interval(&self, node: u32) -> Option<(f32, f32)> {
        #[cfg(test)]
        if self.seed_drop_quiet_interval {
            return None;
        }
        self.engine()
            .scroll_quiet_interval(node)
            .map(|(lo, hi)| (lo as f32, hi as f32))
    }

    /// Take the next pending scene revision, apply it in place, acknowledge it, and encode the
    /// incremental binary delta for Android's HWUI canvas renderer.
    pub fn take_delta(&mut self) -> Option<&[u8]> {
        #[cfg(not(exact_core_product))]
        let taken = self.imaged.take_revision();
        #[cfg(exact_core_product)]
        let taken = self.engine.take_revision();
        let rev = match taken {
            Ok(Some(rev)) => rev,
            Ok(None) => {
                if self.pending_theme_refresh && !self.roots.is_empty() {
                    self.pending_theme_refresh = false;
                    let hdr = self.snapshot.header;
                    self.encode_whole_from_snapshot(hdr.revision, hdr.generation);
                    return Some(&self.delta_buf);
                }
                return None;
            }
            Err(err) => {
                self.error = err;
                return None;
            }
        };
        if let Err(err) = self.snapshot.apply(&rev) {
            self.error = err;
            let ack = Acknowledgement::new(
                rev.header.session,
                rev.header.revision,
                rev.header.generation,
            );
            #[cfg(not(exact_core_product))]
            let _ = self.imaged.scene.refuse(ack);
            #[cfg(exact_core_product)]
            let _ = self.engine.refuse(ack);
            return None;
        }
        let ack = Acknowledgement::new(
            rev.header.session,
            rev.header.revision,
            rev.header.generation,
        );
        #[cfg(not(exact_core_product))]
        let _ = self.imaged.acknowledge(ack);
        #[cfg(exact_core_product)]
        let _ = self.engine.acknowledge(ack);
        #[cfg(exact_core_product)]
        {
            let mut fresh = HashMap::new();
            let next = self
                .engine
                .test_identifiers(self.test_id_cursor, |_, id, name| {
                    fresh.insert(id, name.to_owned());
                });
            if let Some(cursor) = next {
                self.test_id_cursor = Some(cursor);
                self.test_ids = fresh;
            }
        }
        let renewed = self.engine_mut().take_renewed_views();
        let force_whole = self.pending_theme_refresh;
        self.pending_theme_refresh = false;
        self.encode_delta(&rev, &renewed, force_whole);
        Some(&self.delta_buf)
    }

    fn encode_whole_from_snapshot(&mut self, revision: u64, generation: u32) {
        self.sent_nodes.clear();
        self.sent_children.clear();
        let mut node_ids: Vec<(u32, u8)> = Vec::new();
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        let mut stack: Vec<u32> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                node_ids.push((id, MASK_ALL));
                if let Some(item) = self.snapshot.item(id) {
                    for &c in item.children.iter().rev() {
                        stack.push(c);
                    }
                }
            }
        }
        #[allow(unused_mut)]
        let mut gestures: Vec<(u32, String)> = Vec::new();
        #[cfg(exact_native)]
        for &(id, _) in &node_ids {
            if let Some((_, spec)) = self.snapshot.row::<Gesture>(id) {
                if !spec.is_empty() {
                    gestures.push((id, spec.clone()));
                }
            }
        }
        self.encode_nodes(
            revision,
            generation,
            true,
            &[],
            &[],
            &node_ids,
            &gestures,
            &[],
        );
    }

    fn encode_delta(&mut self, rev: &Revision, renewed: &[u32], force_whole: bool) {
        let whole = rev.header.whole != 0 || force_whole;
        let removed: Vec<u32> = rev
            .removals
            .iter()
            .filter(|r| r.table == Table::Node as u32)
            .map(|r| r.key as u32)
            .collect();
        if whole {
            self.sent_nodes.clear();
            self.sent_children.clear();
            #[cfg(exact_core_product)]
            {
                self.scrollables.clear();
                for id in self.snapshot.all_reading_order() {
                    if self
                        .snapshot
                        .item(id)
                        .is_some_and(|i| i.node.flags & flag::SCROLLS != 0)
                    {
                        self.scrollables.insert(id);
                    }
                }
            }
        } else {
            for &id in &removed {
                self.sent_nodes.remove(&id);
                self.sent_children.remove(&id);
                #[cfg(exact_core_product)]
                self.scrollables.remove(&id);
            }
            #[cfg(exact_core_product)]
            for n in &rev.nodes {
                if n.flags & flag::SCROLLS != 0 {
                    self.scrollables.insert(n.node);
                } else {
                    self.scrollables.remove(&n.node);
                }
            }
        }

        // Track inert entry roots whose covered state flipped so hidden routes never paint through.
        let mut now_inert = BTreeSet::new();
        for (entry, _) in self.snapshot.entries() {
            if entry.node != 0 && self.snapshot.inert(entry.node) {
                now_inert.insert(entry.node);
            }
        }
        let mut masks: HashMap<u32, u8> = HashMap::with_capacity(rev.nodes.len() + 16);
        let mut order: Vec<u32> = Vec::with_capacity(rev.nodes.len() + 16);
        let mut add_mask = |id: u32, bit: u8| {
            let entry = masks.entry(id).or_insert_with(|| {
                order.push(id);
                0
            });
            *entry |= bit;
        };

        if !whole {
            for &id in self.prev_inert.symmetric_difference(&now_inert) {
                if self.snapshot.item(id).is_some() {
                    add_mask(id, MASK_GEOM);
                }
            }
            for &id in renewed {
                if self.snapshot.item(id).is_some() {
                    add_mask(id, MASK_ALL);
                }
            }
            // Only re-encode scrollables whose descendants changed, after removals, or when quiet
            // intervals shifted; avoids walking unchanged subtrees on unrelated single-node edits.
            let mut touched_scrolls: BTreeSet<u32> = BTreeSet::new();
            if removed.is_empty() {
                for n in &rev.nodes {
                    let mut cur = n.node;
                    for _ in 0..64 {
                        if let Some(item) = self.snapshot.item(cur) {
                            if item.node.flags & flag::SCROLLS != 0 {
                                touched_scrolls.insert(cur);
                            }
                        }
                        let Some(p) = self.snapshot.parent(cur) else {
                            break;
                        };
                        if p == 0 {
                            break;
                        }
                        cur = p;
                    }
                }
            }
            #[cfg(not(exact_core_product))]
            let scrollable_ids = self.imaged.engine.scrollable();
            #[cfg(exact_core_product)]
            let scrollable_ids: Vec<u32> = self.scrollables.iter().copied().collect();
            for id in scrollable_ids {
                if self.snapshot.item(id).is_some() {
                    let q = self
                        .quiet_interval(id)
                        .unwrap_or((f32::INFINITY, f32::NEG_INFINITY));
                    let qbits = (q.0.to_bits(), q.1.to_bits());
                    let quiet_changed = self.prev_quiet.insert(id, qbits) != Some(qbits);
                    if !removed.is_empty() || quiet_changed || touched_scrolls.contains(&id) {
                        add_mask(id, MASK_SCROLL);
                    }
                }
            }
            for n in &rev.nodes {
                if self.snapshot.item(n.node).is_some() {
                    add_mask(n.node, MASK_GEOM | MASK_CHILDREN);
                }
            }
            for row in &rev.paints {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_PAINT);
                }
            }
            for row in &rev.colours {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_TEXT_STYLE);
                }
            }
            for row in &rev.fonts {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_TEXT_STYLE);
                }
            }
            for row in &rev.headings {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_TEXT_STYLE);
                }
            }
            #[cfg(exact_core_product)]
            for row in &rev.typography {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_TEXT_STYLE);
                }
            }
            #[cfg(all(exact_core_product, exact_native))]
            for row in &rev.effects {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_TEXT_STYLE);
                }
            }
            #[cfg(any(not(exact_core_product), exact_canvas_images))]
            for row in &rev.images {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_META_STR);
                }
            }
            for row in &rev.clips {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_CLIP);
                }
            }
            for row in &rev.texts {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_TEXT_STR);
                }
            }
            for row in &rev.labels {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_META_STR);
                }
            }
            #[cfg(all(exact_core_product, exact_native))]
            for row in &rev.fields {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_META_STR);
                }
            }
            #[cfg(any(not(exact_core_product), exact_canvas_images))]
            for row in &rev.imagery {
                if self.snapshot.item(row.node).is_some() {
                    add_mask(row.node, MASK_TEXT_STYLE);
                }
            }
            for r in &rev.removals {
                let id = r.key as u32;
                if self.snapshot.item(id).is_none() {
                    continue;
                }
                let bit = match r.table {
                    t if t == Table::Paint as u32 => MASK_PAINT,
                    t if t == Table::TextColour as u32
                        || t == Table::Font as u32
                        || t == Table::Heading as u32
                        || t == Table::TextStyle as u32 =>
                    {
                        MASK_TEXT_STYLE
                    }
                    #[cfg(all(exact_core_product, exact_native))]
                    t if t == Table::Effect as u32 => MASK_TEXT_STYLE,
                    #[cfg(any(not(exact_core_product), exact_canvas_images))]
                    t if t == Table::ImageStyle as u32 => MASK_TEXT_STYLE,
                    t if t == Table::ClipRect as u32 => MASK_CLIP,
                    t if t == Table::Text as u32 => MASK_TEXT_STR,
                    t if t == Table::Label as u32 => MASK_META_STR,
                    #[cfg(all(exact_core_product, exact_native))]
                    t if t == Table::FieldHints as u32 => MASK_META_STR,
                    #[cfg(any(not(exact_core_product), exact_canvas_images))]
                    t if t == Table::ImageSource as u32 => MASK_META_STR,
                    _ => 0,
                };
                if bit != 0 {
                    add_mask(id, bit);
                }
            }
        }
        self.prev_inert = now_inert;

        self.roots.clear();
        let root_count = (rev.header.roots as usize).min(rev.children.len());
        self.roots.extend_from_slice(&rev.children[..root_count]);

        let mut node_entries: Vec<(u32, u8)> = Vec::with_capacity(order.len().max(rev.nodes.len()));
        if whole {
            let mut seen: BTreeSet<u32> = BTreeSet::new();
            let mut stack: Vec<u32> = self.roots.iter().rev().copied().collect();
            while let Some(id) = stack.pop() {
                if seen.insert(id) {
                    node_entries.push((id, MASK_ALL));
                    if let Some(item) = self.snapshot.item(id) {
                        for &c in item.children.iter().rev() {
                            stack.push(c);
                        }
                    }
                }
            }
        } else {
            #[cfg(test)]
            let force_full = self.seed_force_full_delta;
            #[cfg(not(test))]
            let force_full = false;
            for id in order {
                let Some(item) = self.snapshot.item(id) else {
                    continue;
                };
                let mut mask = masks.get(&id).copied().unwrap_or(0);
                let is_new = self.sent_nodes.get(&id) != Some(&item.node.generation);
                if force_full || is_new {
                    mask = MASK_ALL;
                } else {
                    if mask & MASK_CHILDREN != 0
                        && self.sent_children.get(&id).map(Vec::as_slice)
                            == Some(item.children.as_slice())
                    {
                        mask &= !MASK_CHILDREN;
                    }
                    if item.node.flags & flag::SCROLLS != 0 {
                        mask |= MASK_SCROLL;
                    }
                }
                if mask != 0 {
                    node_entries.push((id, mask));
                }
            }
        }

        #[allow(unused_mut)]
        let mut gesture_updates: Vec<(u32, String)> = Vec::new();
        #[allow(unused_mut)]
        let mut removed_gestures: Vec<u32> = Vec::new();
        #[cfg(exact_native)]
        {
            if whole {
                for &(id, _) in &node_entries {
                    if let Some((_, spec)) = self.snapshot.row::<Gesture>(id) {
                        if !spec.is_empty() {
                            gesture_updates.push((id, spec.clone()));
                        }
                    }
                }
            } else {
                let mut g_seen: BTreeSet<u32> = BTreeSet::new();
                for row in &rev.gestures {
                    if g_seen.insert(row.node) {
                        if let Some((_, spec)) = self.snapshot.row::<Gesture>(row.node) {
                            gesture_updates.push((row.node, spec.clone()));
                        }
                    }
                }
                for &(id, mask) in &node_entries {
                    if mask == MASK_ALL && g_seen.insert(id) {
                        if let Some((_, spec)) = self.snapshot.row::<Gesture>(id) {
                            if !spec.is_empty() {
                                gesture_updates.push((id, spec.clone()));
                            }
                        }
                    }
                }
                for r in &rev.removals {
                    if r.table == Table::Gesture as u32 {
                        let id = r.key as u32;
                        if self.snapshot.row::<Gesture>(id).is_none() {
                            removed_gestures.push(id);
                        }
                    }
                }
            }
        }

        self.encode_nodes(
            rev.header.revision,
            rev.header.generation,
            whole,
            &removed,
            renewed,
            &node_entries,
            &gesture_updates,
            &removed_gestures,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_nodes(
        &mut self,
        revision: u64,
        generation: u32,
        whole: bool,
        removed: &[u32],
        renewed: &[u32],
        node_entries: &[(u32, u8)],
        gesture_updates: &[(u32, String)],
        removed_gestures: &[u32],
    ) {
        let dark = self.dark;
        let mut buf = std::mem::take(&mut self.delta_buf);
        buf.clear();
        push_u64(&mut buf, revision);
        push_u32(&mut buf, generation);
        buf.push(u8::from(whole));

        push_u32(&mut buf, self.roots.len() as u32);
        for &r in &self.roots {
            push_u32(&mut buf, r);
        }

        push_u32(&mut buf, removed.len() as u32);
        for &id in removed {
            push_u32(&mut buf, id);
        }

        push_u32(&mut buf, renewed.len() as u32);
        for &id in renewed {
            push_u32(&mut buf, id);
        }

        push_u32(&mut buf, node_entries.len() as u32);
        #[cfg(not(exact_core_product))]
        let kernel = self.imaged.engine.kernel();
        for &(id, mask) in node_entries {
            let Some(item) = self.snapshot.item(id) else {
                continue;
            };
            let n = &item.node;
            self.sent_nodes.insert(id, n.generation);
            if mask & MASK_CHILDREN != 0 {
                self.sent_children.insert(id, item.children.clone());
            }

            push_u32(&mut buf, id);
            buf.push(mask);

            if mask & MASK_GEOM != 0 {
                let role = self.snapshot.role(id).unwrap_or(Role::None) as u8;
                let parent = self.snapshot.parent(id).unwrap_or(0);
                push_u32(&mut buf, n.generation);
                buf.push(n.kind as u8);
                buf.push(role);
                push_u32(&mut buf, n.flags);
                push_u32(&mut buf, parent);
                push_f32(&mut buf, n.x);
                push_f32(&mut buf, n.y);
                push_f32(&mut buf, n.width);
                push_f32(&mut buf, n.height);
                buf.push(u8::from(self.snapshot.inert(id)));
            }

            if mask & MASK_PAINT != 0 {
                if let Some((p, _)) = self.snapshot.row::<Paint>(id) {
                    let bg = if dark {
                        p.background_dark
                    } else {
                        p.background_light
                    };
                    let bt = if dark { p.top_dark } else { p.top_light };
                    let br = if dark { p.right_dark } else { p.right_light };
                    let bb = if dark { p.bottom_dark } else { p.bottom_light };
                    let bl = if dark { p.left_dark } else { p.left_light };
                    push_u32(&mut buf, rgba_to_argb(bg));
                    push_f32(&mut buf, p.top);
                    push_f32(&mut buf, p.right);
                    push_f32(&mut buf, p.bottom);
                    push_f32(&mut buf, p.left);
                    push_u32(&mut buf, rgba_to_argb(bt));
                    push_u32(&mut buf, rgba_to_argb(br));
                    push_u32(&mut buf, rgba_to_argb(bb));
                    push_u32(&mut buf, rgba_to_argb(bl));
                    push_f32(&mut buf, p.top_left_x);
                    push_f32(&mut buf, p.top_right_x);
                    push_f32(&mut buf, p.bottom_right_x);
                    push_f32(&mut buf, p.bottom_left_x);
                } else {
                    push_u32(&mut buf, 0);
                    for _ in 0..4 {
                        push_f32(&mut buf, 0.0);
                    }
                    for _ in 0..4 {
                        push_u32(&mut buf, 0);
                    }
                    for _ in 0..4 {
                        push_f32(&mut buf, 0.0);
                    }
                }
            }

            #[cfg(not(exact_core_product))]
            let kn = if mask & (MASK_TEXT_STYLE | MASK_META_STR) != 0 {
                kernel.and_then(|k| k.node(id))
            } else {
                None
            };

            if mask & MASK_TEXT_STYLE != 0 {
                #[allow(unused_mut)]
                let mut text_color = self.snapshot.row::<TextColour>(id).map_or(0u32, |(c, _)| {
                    rgba_to_argb(if dark { c.dark } else { c.light })
                });
                #[allow(unused_mut)]
                let mut font_size = self
                    .snapshot
                    .row::<Font>(id)
                    .map(|(f, _)| f.size)
                    .or_else(|| self.snapshot.row::<Heading>(id).map(|(h, _)| h.size))
                    .unwrap_or(0.0);
                let mut font_weight: u16 = self
                    .snapshot
                    .row::<Heading>(id)
                    .map_or(400, |(h, _)| h.weight as u16);
                let mut line_height = 0.0f32;
                let mut text_align = 0u8;
                let mut tabular_nums = 0u8;
                let mut opacity = 1.0f32;
                #[cfg(any(not(exact_core_product), exact_canvas_images))]
                #[allow(unused_mut)]
                let mut object_fit = self
                    .snapshot
                    .row::<ImageStyle>(id)
                    .map_or(0u8, |(s, _)| s.fit.saturating_sub(1) as u8);
                #[cfg(all(exact_core_product, not(exact_canvas_images)))]
                let object_fit = 0u8;

                #[cfg(exact_core_product)]
                {
                    if let Some((ts, _)) = self.snapshot.row::<TextStyle>(id) {
                        if ts.weight != 0 {
                            font_weight = ts.weight as u16;
                        }
                        text_align = match ts.alignment {
                            2 => 1,
                            3 | 6 => 2,
                            _ => 0,
                        };
                        #[cfg(exact_typography)]
                        {
                            if ts.line_height_set != 0 {
                                line_height = ts.line_height;
                            }
                            if ts.numeric & 1 != 0 {
                                tabular_nums = 1;
                            }
                        }
                    }
                    #[cfg(exact_native)]
                    if let Some((ef, _)) = self.snapshot.row::<Effect>(id) {
                        opacity = ef.opacity;
                    }
                }

                #[cfg(not(exact_core_product))]
                if let Some(kn) = kn {
                    let s = kn.style;
                    if font_size <= 0.0 && s.font_size > 0.0 {
                        font_size = s.font_size;
                    }
                    if s.font_weight != 0 {
                        font_weight = s.font_weight;
                    }
                    if let Some(lh) =
                        s.line_height
                            .resolve(if font_size > 0.0 { font_size } else { 14.0 })
                    {
                        line_height = lh;
                    }
                    text_align = match s.text_align {
                        TextAlign::Center => 1,
                        TextAlign::Right | TextAlign::End => 2,
                        _ => 0,
                    };
                    if u32::from(s.font_variant_numeric) & 1 != 0 {
                        tabular_nums = 1;
                    }
                    if s.mask.has(StyleId::Opacity) {
                        opacity = s.opacity;
                    }
                    object_fit = match s.object_fit {
                        ObjectFit::Contain => 1,
                        ObjectFit::Cover => 2,
                        ObjectFit::None => 3,
                        ObjectFit::ScaleDown => 4,
                        ObjectFit::Fill => 0,
                    };
                    if text_color == 0 {
                        match kn.text_color() {
                            ColorValue::Fixed(c) => text_color = rgba_to_argb(c.0),
                            ColorValue::LightDark(l, d) => {
                                text_color = rgba_to_argb(if dark { d.0 } else { l.0 });
                            }
                            _ => {}
                        }
                    }
                }
                if text_color == 0 && (n.kind == Kind::Text as u32 || n.kind == Kind::Field as u32)
                {
                    text_color = if dark { 0xFFF8FAFC } else { 0xFF0F172A };
                }

                push_u32(&mut buf, text_color);
                push_f32(&mut buf, font_size);
                push_u16(&mut buf, font_weight);
                push_f32(&mut buf, line_height);
                buf.push(text_align);
                buf.push(tabular_nums);
                push_f32(&mut buf, opacity);
                buf.push(object_fit);
            }

            if mask & MASK_CLIP != 0 {
                if let Some((clip, _)) = self.snapshot.row::<ClipRect>(id) {
                    buf.push(1);
                    push_f32(&mut buf, clip.x);
                    push_f32(&mut buf, clip.y);
                    push_f32(&mut buf, clip.width);
                    push_f32(&mut buf, clip.height);
                } else {
                    buf.push(0);
                    for _ in 0..4 {
                        push_f32(&mut buf, 0.0);
                    }
                }
            }

            if mask & MASK_SCROLL != 0 {
                let (content_w, content_h, quiet_lo, quiet_hi) = if n.flags & flag::SCROLLS != 0 {
                    let (ew, eh) = scroll_extent(&self.snapshot, &item.children, 0.0, 0.0);
                    let (lo, hi) = self
                        .quiet_interval(id)
                        .unwrap_or((f32::INFINITY, f32::NEG_INFINITY));
                    (ew.max(n.width), eh.max(n.height), lo, hi)
                } else {
                    (0.0, 0.0, f32::INFINITY, f32::NEG_INFINITY)
                };
                push_f32(&mut buf, content_w);
                push_f32(&mut buf, content_h);
                push_f32(&mut buf, quiet_lo);
                push_f32(&mut buf, quiet_hi);
            }

            if mask & MASK_CHILDREN != 0 {
                push_u32(&mut buf, item.children.len() as u32);
                for &c in &item.children {
                    push_u32(&mut buf, c);
                }
            }

            if mask & MASK_TEXT_STR != 0 {
                let text = self
                    .snapshot
                    .row::<Text>(id)
                    .map_or("", |(_, s)| s.as_str());
                push_str(&mut buf, text);
            }

            if mask & MASK_META_STR != 0 {
                let label = self
                    .snapshot
                    .row::<Label>(id)
                    .map_or("", |(_, s)| s.as_str());
                #[cfg(not(exact_core_product))]
                let mut test_id = "";
                #[cfg(exact_core_product)]
                let test_id = self.test_ids.get(&id).map_or("", String::as_str);
                #[cfg(any(not(exact_core_product), exact_canvas_images))]
                #[allow(unused_mut)]
                let mut image_url = self
                    .snapshot
                    .row::<ImageSource>(id)
                    .map_or("", |(_, s)| s.as_str());
                #[cfg(all(exact_core_product, not(exact_canvas_images)))]
                let image_url = "";
                #[cfg(not(exact_core_product))]
                let mut placeholder = "";
                #[cfg(all(exact_core_product, exact_native))]
                let placeholder = self
                    .snapshot
                    .row::<FieldHints>(id)
                    .map_or("", |(_, s)| s.as_str());
                #[cfg(all(exact_core_product, not(exact_native)))]
                let placeholder = "";
                #[cfg(not(exact_core_product))]
                if let Some(kn) = kn {
                    if let Some(tid) = kn.props.str(PropId::TestId) {
                        test_id = tid;
                    }
                    if let Some(src) = kn.props.str(PropId::ImageSource) {
                        image_url = src;
                    }
                    if let Some(ph) = kn.props.str(PropId::Placeholder) {
                        placeholder = ph;
                    }
                }
                push_str(&mut buf, label);
                push_str(&mut buf, test_id);
                push_str(&mut buf, image_url);
                push_str(&mut buf, placeholder);
            }
        }

        crate::gestures::encode_gesture_tail(
            &mut buf,
            whole,
            removed,
            gesture_updates,
            removed_gestures,
            &mut self.gesture_nodes,
            &mut self.prev_gesture_styles,
            &self.snapshot,
        );
        #[cfg(exact_core_product)]
        let col_rects = self.column_rects();
        #[cfg(not(exact_core_product))]
        let col_rects: Vec<exact_route::ColumnRect> = Vec::new();
        let entry_rows = crate::entries_delta::extract_entries(&self.snapshot, &col_rects);
        crate::entries_delta::encode_entries_tail(&mut buf, &entry_rows);

        self.delta_buf = buf;
    }
}

fn scroll_extent(snap: &Snapshot, ids: &[u32], ox: f32, oy: f32) -> (f32, f32) {
    let mut mw = 0.0f32;
    let mut mh = 0.0f32;
    for &id in ids {
        let Some(item) = snap.item(id) else {
            continue;
        };
        let x = ox + item.node.x;
        let y = oy + item.node.y;
        mw = mw.max(x + item.node.width);
        mh = mh.max(y + item.node.height);
        if item.node.flags & flag::SCROLLS == 0 && !item.children.is_empty() {
            let (iw, ih) = scroll_extent(snap, &item.children, x, y);
            mw = mw.max(iw);
            mh = mh.max(ih);
        }
    }
    (mw, mh)
}

#[inline]
fn rgba_to_argb(rgba: u32) -> u32 {
    if rgba == 0 {
        0
    } else {
        ((rgba & 0xFF) << 24) | (rgba >> 8)
    }
}

#[inline]
fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_f32(buf: &mut Vec<u8>, v: f32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    push_u32(buf, bytes.len() as u32);
    buf.extend_from_slice(bytes);
}

#[cfg(test)]
mod tests;
