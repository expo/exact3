//! Android hybrid host session over the shared Exact engine and scene (LLP 1207 D5, Q2).
//!
//! Draws layout boxes, borders, text, images, and lists through HWUI `RenderNode`s while
//! delegating text input, accessibility, scroll physics, and networking to native Android
//! platform primitives. Every mutable state hangs off [`Session`] (P12).

#[cfg(exact_native)]
use exact_engine_api::InsetViewport;
use exact_engine_api::{
    Engine, Event, FailureKind, KeptAnswers, Reply, SafeAreaInsets, ScrollMotion, Verdict, Viewport,
};
use exact_loader::Loader;
#[cfg(exact_native)]
use exact_scene::Gesture;
use exact_scene::TextStyle;
use exact_scene::{
    flag, state, Authored, ClipRect, Font, Heading, Kind, Label, Paint, Revision, Role, Snapshot,
    Table, Target, Text, TextColour,
};
#[cfg(all(exact_native, exact_scene_admission))]
use exact_scene::{ColourScope, ScopeScheme};
#[cfg(exact_native)]
use exact_scene::{Effect, FieldHints, Material};
#[cfg(exact_canvas_images)]
use exact_scene::{ImageSource, ImageStyle};
use std::collections::{BTreeSet, HashMap};

mod core_engine;
#[cfg(any(not(exact_core_product), exact_clock))]
pub mod deadlines;
#[cfg(all(exact_native, exact_dialogs))]
pub mod dialogs;
pub mod entries_delta;
pub mod fields;
pub mod flight;
pub mod gestures;
pub mod http;
#[cfg(target_os = "android")]
mod jni;
mod jni_measure;
#[cfg(exact_native)]
mod material;
mod measure;
#[cfg(exact_canvas_images)]
pub mod symbols;
#[cfg(all(feature = "tier2-text", exact_tier2_text))]
pub mod tier2_text;
#[cfg(all(exact_native, exact_video))]
pub mod video;
pub mod window;
mod wire_prim;

pub(crate) use measure::CachedMeasure;
pub use measure::{AndroidMeasure, FixedMeasure};
use wire_prim::{push_f32, push_str, push_u16, push_u32, push_u64, rgba_to_argb, scroll_extent};

#[cfg(any(not(exact_core_product), exact_clock))]
pub use deadlines::{ScheduledDeadline, WakeOutcome};
pub use flight::FlightState;
pub(crate) use http::QueueTransport;
pub use http::{
    decode_http_headers, encode_http_headers, encode_http_requests, failure_kind_from_wire,
    launch_requests, launch_urls, preload_stands_in, PendingHttp,
};

/// Maximum accepted HTTP API response body size (1 MiB, aligned with Apple per `LLP 1172.000` E16 / `LLP 1240.001` D4).
pub const BODY_CEILING: usize = 1_048_576;

const MASK_GEOM: u8 = 1 << 0;
const KIND_VIDEO: u8 = 7;
const MASK_PAINT: u8 = 1 << 1;
const MASK_TEXT_STYLE: u8 = 1 << 2;
const MASK_CLIP: u8 = 1 << 3;
const MASK_SCROLL: u8 = 1 << 4;
const MASK_CHILDREN: u8 = 1 << 5;
const MASK_TEXT_STR: u8 = 1 << 6;
const MASK_META_STR: u8 = 1 << 7;
const MASK_ALL: u8 = 0xFF;

/// Maximum scene depth traversed when tracking ancestors on the Android wire encoder,
/// matching the Contract parser's 256-level nesting bound (`contract/syntax/src/parser.rs`).
const MAX_SCENE_DEPTH: usize = 256;

/// Wire flag bit (`1 << 25`) carrying `Snapshot::navigation_covered(id)` so the Android
/// renderer hides covered route entries without hiding visible authored `inert=true` subtrees.
pub const FLAG_COVERED: u32 = 1 << 25;

/// Wire flag bit (`1 << 26`) marking a native `<dialog>` / `role="alertdialog"` root node so the
/// main page canvas skips painting/hitting/exposing it inline at `(0, 0)` while `ExactDialogHost`
/// presents open dialogs modally.
pub const FLAG_DIALOG_ROOT: u32 = 1 << 26;

type ActiveEngine = core_engine::CoreEngine;

/// One owner-thread Android session holding the engine, loader, and retained scene snapshot.
pub struct Session {
    pub(crate) engine: core_engine::CoreEngine,
    #[cfg(exact_native)]
    shown_identity: exact_engine_api::ShownIdentity,
    loader: Loader<<ActiveEngine as Engine>::Capability>,
    transport: QueueTransport,
    pub(crate) snapshot: Snapshot,
    pub(crate) roots: Vec<u32>,
    pub(crate) prev_inert: BTreeSet<u32>,
    pub(crate) prev_quiet: HashMap<u32, (u32, u32)>,
    pub(crate) sent_nodes: HashMap<u32, u32>,
    pub(crate) sent_children: HashMap<u32, Vec<u32>>,
    #[cfg(all(exact_native, exact_scene_admission))]
    pub(crate) sent_schemes: HashMap<u32, u32>,
    pub(crate) gesture_nodes: BTreeSet<u32>,
    pub(crate) prev_gesture_styles: HashMap<u32, (u8, [u32; 6])>,
    pub(crate) test_id_cursor: Option<(u64, u64)>,
    pub(crate) test_ids: HashMap<u32, String>,
    scrollables: BTreeSet<u32>,
    pub(crate) delta_buf: Vec<u8>,
    dark: bool,
    pub(crate) pending_theme_refresh: bool,
    pub(crate) flight: FlightState,
    pub(crate) next_flight_seq: u64,
    pub(crate) need_whole_delta: bool,
    #[cfg(any(not(exact_core_product), exact_clock))]
    pub(crate) deadline: deadlines::DeadlineState,
    pub(crate) error: String,
    #[cfg(all(feature = "tier2-text", exact_tier2_text))]
    pub(crate) tier2_delta: tier2_text::Tier2DeltaState,
    #[cfg(all(exact_native, exact_video))]
    pub(crate) live_videos: BTreeSet<u32>,
    #[cfg(feature = "ibex-carrier")]
    pub(crate) ibex: Option<exact_core_engine::ibex_carrier::IbexAppCarrier>,
    #[cfg(all(exact_native, exact_dialogs))]
    pub(crate) dialogs: dialogs::DialogHostState,
    #[cfg(test)]
    seed_drop_quiet_interval: bool,
    #[cfg(test)]
    seed_ignore_dark: bool,
    #[cfg(test)]
    seed_ignore_colour_scope: bool,
    #[cfg(test)]
    seed_force_full_delta: bool,
    pub(crate) seed_eager_ack: bool,
    pub(crate) seed_skip_encoder_reset_on_refuse: bool,
}

impl Session {
    #[inline]
    fn engine(&self) -> &ActiveEngine {
        &self.engine
    }

    #[inline]
    pub(crate) fn engine_mut(&mut self) -> &mut ActiveEngine {
        &mut self.engine
    }

    #[inline]
    fn run_engine(&mut self) -> Verdict {
        self.engine.run()
    }

    /// Run queued engine work until `Idle`, returning the last non-idle verdict (`LLP 1246.000` D3).
    pub(crate) fn drain_engine(&mut self) -> Verdict {
        let mut last = Verdict::Idle;
        loop {
            let v = self.engine.run();
            if v == Verdict::Idle {
                return last;
            }
            last = v;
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
        Self::boot_with_kept(plan, session_id, viewport, insets, measure, None)
    }

    /// Boot a compiled plan with an optional persisted `EXKP` kept-answers image (`LLP 1240.002` D4).
    pub fn boot_with_kept<M: AndroidMeasure>(
        plan: &[u8],
        session_id: u64,
        viewport: Viewport,
        insets: SafeAreaInsets,
        measure: M,
        kept: Option<&[u8]>,
    ) -> Result<Self, String> {
        Self::boot_with_kept_and_ibc(plan, session_id, viewport, insets, measure, kept, None)
    }

    /// Boot a compiled plan with optional persisted `EXKP` kept-answers and optional precompiled
    /// `app.ibc` `ibex3` bytecode (`LLP 1208`).
    pub fn boot_with_kept_and_ibc<M: AndroidMeasure>(
        plan: &[u8],
        session_id: u64,
        viewport: Viewport,
        insets: SafeAreaInsets,
        measure: M,
        kept: Option<&[u8]>,
        ibc: Option<Vec<u8>>,
    ) -> Result<Self, String> {
        let engine = core_engine::boot(
            plan,
            session_id,
            Box::new(CachedMeasure::new(measure)),
            viewport,
        )?;
        Self::finish_boot(engine, viewport, insets, kept, ibc)
    }

    pub(crate) fn finish_boot(
        mut engine: core_engine::CoreEngine,
        viewport: Viewport,
        insets: SafeAreaInsets,
        kept: Option<&[u8]>,
        ibc: Option<Vec<u8>>,
    ) -> Result<Self, String> {
        #[cfg(feature = "ibex-carrier")]
        let carrier = core_engine::open_ibc_carrier(&engine, ibc)?;
        #[cfg(not(feature = "ibex-carrier"))]
        core_engine::refuse_unlinked_ibc(&engine, ibc)?;
        #[cfg(exact_native)]
        if insets != SafeAreaInsets::default() {
            let _ = engine.resize_with_insets(viewport, insets);
        }
        #[cfg(not(exact_native))]
        let _ = (viewport, insets);
        match kept.filter(|b| !b.is_empty()) {
            Some(bytes) => engine
                .open_kept("/", bytes)
                .map_err(|error| format!("open_kept /: {error:?}"))?,
            None => engine
                .open("/")
                .map_err(|error| format!("open /: {error:?}"))?,
        };
        let mut out = Self::from_engine(engine);
        #[cfg(feature = "ibex-carrier")]
        {
            out.ibex = carrier;
        }
        out.pump_loader(0);
        Ok(out)
    }

    pub(crate) fn from_engine(#[allow(unused_mut)] mut engine: core_engine::CoreEngine) -> Self {
        #[cfg(exact_native)]
        let shown_identity = exact_engine_api::ShownInputs::shown_identity(&mut engine);
        #[cfg(all(exact_native, exact_dialogs))]
        let dialog_commands_enabled = engine.select_dialog_commands().unwrap_or(false);
        #[cfg(any(not(exact_core_product), exact_clock))]
        let deadline = {
            let mut d = deadlines::DeadlineState::default();
            let clock = std::rc::Rc::clone(&d.clock);
            if exact_engine_api::Deadlines::live_clock(
                &mut engine,
                Box::new(move || clock.now_ms()),
            ) == Verdict::Accepted
            {
                d.live_installed = true;
            }
            d
        };
        Self {
            engine,
            #[cfg(exact_native)]
            shown_identity,
            loader: Loader::new(BODY_CEILING),
            transport: QueueTransport::new(),
            snapshot: Snapshot::default(),
            roots: Vec::new(),
            prev_inert: BTreeSet::new(),
            prev_quiet: HashMap::new(),
            sent_nodes: HashMap::with_capacity(512),
            sent_children: HashMap::with_capacity(256),
            #[cfg(all(exact_native, exact_scene_admission))]
            sent_schemes: HashMap::new(),
            gesture_nodes: BTreeSet::new(),
            prev_gesture_styles: HashMap::new(),
            test_id_cursor: None,
            test_ids: HashMap::with_capacity(256),
            scrollables: BTreeSet::new(),
            delta_buf: Vec::with_capacity(16 * 1024),
            dark: false,
            pending_theme_refresh: false,
            flight: FlightState::Idle,
            next_flight_seq: 0,
            need_whole_delta: false,
            #[cfg(any(not(exact_core_product), exact_clock))]
            deadline,
            error: String::new(),
            #[cfg(all(feature = "tier2-text", exact_tier2_text))]
            tier2_delta: tier2_text::Tier2DeltaState::default(),
            #[cfg(all(exact_native, exact_video))]
            live_videos: BTreeSet::new(),
            #[cfg(feature = "ibex-carrier")]
            ibex: None,
            #[cfg(all(exact_native, exact_dialogs))]
            dialogs: dialogs::DialogHostState {
                dialog_commands_enabled,
                ..Default::default()
            },
            #[cfg(test)]
            seed_drop_quiet_interval: false,
            #[cfg(test)]
            seed_ignore_dark: false,
            #[cfg(test)]
            seed_ignore_colour_scope: false,
            #[cfg(test)]
            seed_force_full_delta: false,
            seed_eager_ack: false,
            seed_skip_encoder_reset_on_refuse: false,
        }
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

    pub(crate) fn pump_loader(&mut self, now_ms: u64) {
        #[cfg(all(exact_native, exact_dialogs))]
        {
            self.dialogs.last_now_ms = self.dialogs.last_now_ms.max(now_ms);
        }
        #[cfg(feature = "ibex-carrier")]
        core_engine::pump_loader_with_ibex(
            &mut self.engine,
            &mut self.loader,
            &mut self.transport,
            &mut self.ibex,
            now_ms,
        );
        #[cfg(not(feature = "ibex-carrier"))]
        let _ = self
            .loader
            .pump(&mut self.engine, &mut self.transport, now_ms);
        let _ = self.engine.forget_turns(self.engine.next_turn_index());
    }

    /// Take newly issued HTTP requests queued by the loader since the previous call.
    pub fn take_http_requests(&mut self) -> Vec<PendingHttp> {
        std::mem::take(&mut self.transport.started)
    }

    /// Take IDs of already-dispatched HTTP requests cancelled by the loader (`LLP 1240.001` D4).
    pub fn take_aborted_http(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.transport.aborted)
    }

    /// Take the updated `EXKP` kept-answers image when a committed turn changed a `keep` resource
    /// (`LLP 1240.002` D4); returns `None` on unrelated turns.
    pub fn take_kept(&mut self) -> Option<Vec<u8>> {
        self.engine.take_kept()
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
        self.fail_http_with(id, FailureKind::Network, "network error".into(), now_ms)
    }

    /// Deliver a typed HTTP transport failure (`Network`, `Refused`, or `Timeout`) with detail
    /// (`LLP 1240.001` D4).
    pub fn fail_http_with(
        &mut self,
        id: u64,
        kind: FailureKind,
        message: String,
        now_ms: u64,
    ) -> bool {
        let Some(exchange) = self.transport.exchanges.remove(&id) else {
            return false;
        };
        let verdict = self
            .loader
            .complete(&exchange, Reply::Failed { kind, message }, now_ms);
        self.pump_loader(now_ms);
        matches!(verdict, Verdict::Queued | Verdict::Accepted)
    }

    /// Post and run a press interaction against a displayed node.
    /// Routes declarative `<dialog>` invokers (`commandfor` / `command`) and dialog action buttons
    /// (`Table::DialogPart` `part == 4`) through native dialog semantics matching `Dialogs.swift`.
    pub fn press(&mut self, revision: u64, node: u32, generation: u32, now_ms: u64) -> bool {
        if !self
            .snapshot
            .accepts_target(&Target::new(revision, node, generation))
        {
            return false;
        }
        #[cfg(all(exact_native, exact_dialogs))]
        if let Some(handled) = self.try_press_dialog(revision, node, generation, now_ms) {
            return handled;
        }
        if self.engine_mut().post(Event::Press { node }) != Verdict::Queued {
            return false;
        }
        let v = self.run_engine();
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
        #[cfg(exact_native)]
        let secure = self
            .snapshot
            .row::<FieldHints>(node)
            .is_some_and(|(h, _)| h.secure != 0);
        #[cfg(not(exact_native))]
        let secure = false;
        self.text_with_capture(revision, node, generation, value, secure, now_ms)
    }

    /// Post and run a text edit with UI-captured password privacy (`LLP 1246.000` D3).
    pub fn text_with_capture(
        &mut self,
        revision: u64,
        node: u32,
        generation: u32,
        value: String,
        secure_at_capture: bool,
        now_ms: u64,
    ) -> bool {
        if !self
            .snapshot
            .accepts_target(&Target::new(revision, node, generation))
        {
            return false;
        }
        #[cfg(exact_native)]
        {
            let identity = self.shown_identity;
            let input = exact_engine_api::ShownInput::text(node, value, secure_at_capture);
            if exact_engine_api::ShownInputs::post_shown(
                &mut self.engine,
                identity,
                revision,
                generation,
                input,
            ) != Verdict::Queued
            {
                return false;
            }
            let v = self.drain_engine();
            self.pump_loader(now_ms);
            matches!(v, Verdict::Accepted | Verdict::Idle)
        }
        #[cfg(not(exact_native))]
        {
            let _ = secure_at_capture;
            if self.engine_mut().post(Event::Text { node, text: value }) != Verdict::Queued {
                return false;
            }
            let v = self.drain_engine();
            self.pump_loader(now_ms);
            matches!(v, Verdict::Accepted | Verdict::Idle | Verdict::Dropped)
        }
    }

    /// Post and run a field submit (`Event::Submit`) against a displayed submittable field
    /// (`LLP 1172.015` E9, `LLP 1246.000` D3).
    pub fn submit(&mut self, revision: u64, node: u32, generation: u32, now_ms: u64) -> bool {
        #[cfg(exact_native)]
        {
            let target = Target::new(revision, node, generation);
            if !self.snapshot.accepts_target(&target) || !self.snapshot.field_accepts_submit(node) {
                return false;
            }
            let identity = self.shown_identity;
            if exact_engine_api::ShownInputs::post_shown(
                &mut self.engine,
                identity,
                revision,
                generation,
                exact_engine_api::ShownInput::from(Event::Submit { target }),
            ) != Verdict::Queued
            {
                return false;
            }
            let v = self.drain_engine();
            self.pump_loader(now_ms);
            v == Verdict::Accepted
        }
        #[cfg(not(exact_native))]
        {
            let _ = (revision, node, generation, now_ms);
            false
        }
    }

    /// Whether a text edit for `(revision, node, generation)` is still waiting in the engine
    /// queue (`LLP 1172.015` E9, `LLP 1246.000` D3).
    pub fn field_edit_queued(&self, revision: u64, node: u32, generation: u32) -> bool {
        self.engine
            .field_edit_queued(Target::new(revision, node, generation))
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
        #[cfg(exact_native)]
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
            let identity = self.shown_identity;
            if exact_engine_api::ShownInputs::post_shown(
                &mut self.engine,
                identity,
                revision,
                generation,
                exact_engine_api::ShownInput::from(ev),
            ) != Verdict::Queued
            {
                return false;
            }
            let v = self.drain_engine();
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

    /// Whether the plan declares `viewport-fit="cover"`: its content then spans the whole
    /// window and pads itself with `env(safe-area-inset-*)`; otherwise the host lays it out
    /// inside the safe area, as every host does.
    pub fn viewport_cover(&self) -> bool {
        #[cfg(exact_native)]
        {
            self.engine().viewport_cover()
        }
        #[cfg(not(exact_native))]
        {
            true
        }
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

    /// Publish a newer bounded JSON snapshot for a named embedded surface
    /// (e.g. `exactSurface("world")` in `apps/plant-life`, LLP 1221.000 D4.3).
    pub fn set_surface_record(&mut self, name: &str, json: &str) -> bool {
        matches!(
            self.engine.set_surface_record(name, Some(json)),
            Verdict::Accepted
        )
    }

    /// Pop the next queued Contract `postMessage(text, target)` command in FIFO order.
    pub fn take_surface_message(&mut self) -> Option<(String, String)> {
        self.engine
            .pop_surface_message()
            .map(|msg| (msg.target, msg.text))
    }

    pub(crate) fn encode_whole_from_snapshot(&mut self, revision: u64, generation: u32) {
        self.sent_nodes.clear();
        self.sent_children.clear();
        #[cfg(all(exact_native, exact_scene_admission))]
        self.sent_schemes.clear();
        let mut node_ids: Vec<(u32, u8)> = Vec::new();
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        let mut stack: Vec<u32> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                node_ids.push((id, MASK_ALL));
                #[cfg(all(exact_native, exact_scene_admission))]
                if let Some((scope, _)) = self.snapshot.row::<ColourScope>(id) {
                    if scope.scheme != ScopeScheme::Inherit as u32 {
                        self.sent_schemes.insert(id, scope.scheme);
                    }
                }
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
        #[cfg(all(exact_native, exact_dialogs))]
        let _ = self.dialogs.update_hidden_roots(&self.snapshot, None, true);
        self.encode_nodes(
            revision,
            generation,
            true,
            None,
            &[],
            &[],
            &node_ids,
            &gestures,
            &[],
        );
    }

    #[cfg(all(exact_native, exact_dialogs))]
    pub(crate) fn encode_dialog_tail_only(&mut self, revision: u64, generation: u32) {
        self.encode_nodes(revision, generation, false, None, &[], &[], &[], &[], &[]);
    }

    pub(crate) fn encode_delta(&mut self, rev: &Revision, renewed: &[u32], force_whole: bool) {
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
            #[cfg(all(exact_native, exact_scene_admission))]
            self.sent_schemes.clear();
            self.scrollables.clear();
            for id in self.snapshot.all_reading_order() {
                if self
                    .snapshot
                    .item(id)
                    .is_some_and(|i| i.node.flags & flag::SCROLLS != 0)
                {
                    self.scrollables.insert(id);
                }
                #[cfg(all(exact_native, exact_scene_admission))]
                if let Some((scope, _)) = self.snapshot.row::<ColourScope>(id) {
                    if scope.scheme != ScopeScheme::Inherit as u32 {
                        self.sent_schemes.insert(id, scope.scheme);
                    }
                }
            }
        } else {
            for &id in &removed {
                self.sent_nodes.remove(&id);
                self.sent_children.remove(&id);
                #[cfg(all(exact_native, exact_scene_admission))]
                self.sent_schemes.remove(&id);
                self.scrollables.remove(&id);
            }
            for n in &rev.nodes {
                if n.flags & flag::SCROLLS != 0 {
                    self.scrollables.insert(n.node);
                } else {
                    self.scrollables.remove(&n.node);
                }
            }
        }

        // Track entry roots whose covered or inert state flipped so hidden routes and authored
        // inert changes update cleanly.
        let mut now_inert = BTreeSet::new();
        for (entry, _) in self.snapshot.entries() {
            if entry.node != 0
                && (self.snapshot.inert(entry.node) || self.snapshot.navigation_covered(entry.node))
            {
                now_inert.insert(entry.node);
            }
        }
        #[cfg(all(exact_native, exact_dialogs))]
        let flipped_dialogs = self
            .dialogs
            .update_hidden_roots(&self.snapshot, Some(rev), whole);
        let snapshot = &self.snapshot;
        let mut masks: HashMap<u32, u8> = HashMap::with_capacity(rev.nodes.len() + 16);
        let mut order: Vec<u32> = Vec::with_capacity(rev.nodes.len() + 16);
        let mut add_mask = |id: u32, bit: u8| {
            if snapshot.item(id).is_none() {
                return;
            }
            let entry = masks.entry(id).or_insert_with(|| {
                order.push(id);
                0
            });
            *entry |= bit;
        };

        if !whole {
            for &id in self.prev_inert.symmetric_difference(&now_inert) {
                add_mask(id, MASK_GEOM);
            }
            #[cfg(all(exact_native, exact_dialogs))]
            for id in flipped_dialogs {
                add_mask(id, MASK_GEOM);
            }
            for &id in renewed {
                add_mask(id, MASK_ALL);
            }
            // Only re-encode scrollables whose descendants changed, after removals, or when quiet
            // intervals shifted; avoids walking unchanged subtrees on unrelated single-node edits.
            let mut touched_scrolls: BTreeSet<u32> = BTreeSet::new();
            if removed.is_empty() {
                for n in &rev.nodes {
                    let mut cur = n.node;
                    for _ in 0..MAX_SCENE_DEPTH {
                        if let Some(item) = snapshot.item(cur) {
                            if item.node.flags & flag::SCROLLS != 0 {
                                touched_scrolls.insert(cur);
                            }
                        }
                        let Some(p) = snapshot.parent(cur) else {
                            break;
                        };
                        if p == 0 {
                            break;
                        }
                        cur = p;
                    }
                }
            }
            let scrollable_ids: Vec<u32> = self.scrollables.iter().copied().collect();
            for id in scrollable_ids {
                if snapshot.item(id).is_some() {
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
                add_mask(n.node, MASK_GEOM | MASK_CHILDREN);
            }
            for row in &rev.roles {
                add_mask(row.node, MASK_GEOM);
            }
            for row in &rev.paints {
                add_mask(row.node, MASK_PAINT);
            }
            for row in &rev.colours {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            for row in &rev.fonts {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            for row in &rev.headings {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            for row in &rev.typography {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            #[cfg(exact_native)]
            for row in &rev.effects {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            #[cfg(exact_native)]
            for row in &rev.materials {
                add_mask(row.node, MASK_PAINT);
            }
            #[cfg(all(exact_native, exact_scene_admission))]
            for id in material::collect_scope_invalidations(snapshot, rev, &mut self.sent_schemes) {
                add_mask(id, MASK_PAINT | MASK_TEXT_STYLE | MASK_META_STR);
            }
            #[cfg(exact_canvas_images)]
            for row in &rev.images {
                add_mask(row.node, MASK_META_STR);
            }
            for row in &rev.clips {
                add_mask(row.node, MASK_CLIP);
            }
            for row in &rev.texts {
                add_mask(row.node, MASK_TEXT_STR);
            }
            for row in &rev.labels {
                add_mask(row.node, MASK_META_STR);
            }
            #[cfg(exact_native)]
            for row in &rev.fields {
                add_mask(row.node, MASK_META_STR);
            }
            #[cfg(exact_canvas_images)]
            for row in &rev.imagery {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            for r in &rev.removals {
                let id = r.key as u32;
                let bit = match r.table {
                    t if t == Table::Authored as u32 => MASK_GEOM,
                    t if t == Table::Paint as u32 => MASK_PAINT,
                    t if t == Table::TextColour as u32
                        || t == Table::Font as u32
                        || t == Table::Heading as u32
                        || t == Table::TextStyle as u32 =>
                    {
                        MASK_TEXT_STYLE
                    }
                    #[cfg(exact_native)]
                    t if t == Table::Effect as u32 => MASK_TEXT_STYLE,
                    #[cfg(exact_native)]
                    t if t == Table::Material as u32 => MASK_PAINT,
                    #[cfg(exact_canvas_images)]
                    t if t == Table::ImageStyle as u32 => MASK_TEXT_STYLE,
                    t if t == Table::ClipRect as u32 => MASK_CLIP,
                    t if t == Table::Text as u32 => MASK_TEXT_STR,
                    t if t == Table::Label as u32 => MASK_META_STR,
                    #[cfg(exact_native)]
                    t if t == Table::FieldHints as u32 => MASK_META_STR,
                    #[cfg(exact_canvas_images)]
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
            Some(rev),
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
        _rev: Option<&Revision>,
        removed: &[u32],
        renewed: &[u32],
        node_entries: &[(u32, u8)],
        gesture_updates: &[(u32, String)],
        removed_gestures: &[u32],
    ) {
        // The engine reads every identifier in the scene, so ask only for a delta that writes one.
        let writes_ids = (node_entries.iter()).any(|&(_, mask)| mask & MASK_META_STR != 0);
        #[cfg(all(exact_native, exact_dialogs))]
        let writes_ids = writes_ids || !self.dialogs.hidden_roots.is_empty();
        if writes_ids {
            let mut fresh = HashMap::new();
            let next = (self.engine).test_identifiers(self.test_id_cursor, |_, id, name| {
                fresh.insert(id, name.to_owned());
            });
            if let Some(cursor) = next {
                (self.test_id_cursor, self.test_ids) = (Some(cursor), fresh);
            }
        }
        let host_dark = self.dark;
        #[cfg(test)]
        let ignore_colour_scope = self.seed_ignore_colour_scope;
        #[cfg(not(test))]
        let ignore_colour_scope = false;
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
            let dark = if mask & (MASK_PAINT | MASK_TEXT_STYLE | MASK_META_STR) != 0 {
                #[cfg(exact_native)]
                {
                    material::effective_dark(&self.snapshot, id, host_dark, ignore_colour_scope)
                }
                #[cfg(not(exact_native))]
                {
                    let _ = ignore_colour_scope;
                    host_dark
                }
            } else {
                host_dark
            };

            if mask & MASK_GEOM != 0 {
                let role = self.snapshot.role(id).unwrap_or(Role::None) as u8;
                let parent = self.snapshot.parent(id).unwrap_or(0);
                let ax = self
                    .snapshot
                    .row::<Authored>(id)
                    .map_or(0, |(a, _)| a.state);
                #[cfg(all(exact_native, exact_dialogs))]
                let is_dialog_root = self.dialogs.hidden_roots.contains(&id);
                #[cfg(not(all(exact_native, exact_dialogs)))]
                let is_dialog_root = false;
                let wire_flags = n.flags
                    | (u32::from(ax & state::SELECTED != 0) << 20)
                    | (u32::from(ax & state::CHECKED != 0) << 21)
                    | (u32::from(ax & state::PRESSED != 0) << 22)
                    | (u32::from(ax & state::EXPANDED != 0) << 23)
                    | (u32::from(ax & state::HIDDEN != 0) << 24)
                    | if self.snapshot.navigation_covered(id) {
                        FLAG_COVERED
                    } else {
                        0
                    }
                    | if is_dialog_root { FLAG_DIALOG_ROOT } else { 0 };
                let wire_kind = if n.kind == Kind::Video as u32 {
                    KIND_VIDEO
                } else {
                    match n.kind {
                        k if k == Kind::Box as u32 => 0,
                        k if k == Kind::Text as u32 => 1,
                        k if k == Kind::Pressable as u32 => 2,
                        k if k == Kind::Button as u32 => 3,
                        k if k == Kind::Field as u32 => 4,
                        k if k == Kind::Scroll as u32 => 5,
                        #[cfg(exact_canvas_images)]
                        k if k == Kind::Image as u32 => 6,
                        _ => 0,
                    }
                };
                push_u32(&mut buf, n.generation);
                buf.push(wire_kind);
                buf.push(role);
                push_u32(&mut buf, wire_flags);
                push_u32(&mut buf, parent);
                push_f32(&mut buf, n.x);
                push_f32(&mut buf, n.y);
                push_f32(&mut buf, n.width);
                push_f32(&mut buf, n.height);
                buf.push(u8::from(self.snapshot.inert(id)));
            }

            if mask & MASK_PAINT != 0 {
                #[allow(unused_mut)]
                let (
                    mut bg,
                    mut top,
                    mut right,
                    mut bottom,
                    mut left,
                    mut bt,
                    mut br,
                    mut bb,
                    mut bl,
                    tl_x,
                    tr_x,
                    br_x,
                    bl_x,
                ) = if let Some((p, _)) = self.snapshot.row::<Paint>(id) {
                    (
                        if dark {
                            p.background_dark
                        } else {
                            p.background_light
                        },
                        p.top,
                        p.right,
                        p.bottom,
                        p.left,
                        if dark { p.top_dark } else { p.top_light },
                        if dark { p.right_dark } else { p.right_light },
                        if dark { p.bottom_dark } else { p.bottom_light },
                        if dark { p.left_dark } else { p.left_light },
                        p.top_left_x,
                        p.top_right_x,
                        p.bottom_right_x,
                        p.bottom_left_x,
                    )
                } else {
                    (0, 0.0, 0.0, 0.0, 0.0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0)
                };
                #[cfg(exact_native)]
                if let Some((mat, _)) = self.snapshot.row::<Material>(id) {
                    material::apply_material_fallback(
                        mat,
                        dark,
                        &mut bg,
                        &mut top,
                        &mut right,
                        &mut bottom,
                        &mut left,
                        &mut bt,
                        &mut br,
                        &mut bb,
                        &mut bl,
                    );
                }
                if bg == 0 && n.kind == Kind::Field as u32 {
                    bg = if dark { 0x1E29_3BFF } else { 0xF1F5_F9FF };
                }
                push_u32(&mut buf, rgba_to_argb(bg));
                push_f32(&mut buf, top);
                push_f32(&mut buf, right);
                push_f32(&mut buf, bottom);
                push_f32(&mut buf, left);
                push_u32(&mut buf, rgba_to_argb(bt));
                push_u32(&mut buf, rgba_to_argb(br));
                push_u32(&mut buf, rgba_to_argb(bb));
                push_u32(&mut buf, rgba_to_argb(bl));
                push_f32(&mut buf, tl_x);
                push_f32(&mut buf, tr_x);
                push_f32(&mut buf, br_x);
                push_f32(&mut buf, bl_x);
            }

            if mask & MASK_TEXT_STYLE != 0 {
                let mut text_color = self.snapshot.row::<TextColour>(id).map_or(0u32, |(c, _)| {
                    rgba_to_argb(if dark { c.dark } else { c.light })
                });
                let font_size = self
                    .snapshot
                    .row::<Font>(id)
                    .map(|(f, _)| f.size)
                    .or_else(|| self.snapshot.row::<Heading>(id).map(|(h, _)| h.size))
                    .unwrap_or(0.0);
                let mut font_weight: u16 = self
                    .snapshot
                    .row::<Heading>(id)
                    .map_or(400, |(h, _)| h.weight as u16);
                #[allow(unused_mut)]
                let mut line_height = 0.0f32;
                let mut text_align = 0u8;
                #[allow(unused_mut)]
                let mut tabular_nums = 0u8;
                #[allow(unused_mut)]
                let mut font_family = 0u16;
                #[allow(unused_mut)]
                let mut italic = 0u8;
                #[allow(unused_mut)]
                let mut opacity = 1.0f32;
                #[cfg(exact_canvas_images)]
                let object_fit = self.snapshot.row::<ImageStyle>(id).map_or(0u8, |(s, _)| {
                    if s.tint != 0 {
                        text_color = rgba_to_argb(if dark { s.dark } else { s.light });
                    }
                    s.fit.saturating_sub(1) as u8
                });
                #[cfg(exact_canvas_images)]
                if text_color == 0
                    && n.kind == Kind::Image as u32
                    && self
                        .snapshot
                        .row::<ImageSource>(id)
                        .is_some_and(|(src, _)| src.kind == 2)
                {
                    text_color = if dark { 0xFFF8FAFC } else { 0xFF0F172A };
                }
                #[cfg(not(exact_canvas_images))]
                let object_fit = 0u8;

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
                        font_family = ts.family.min(u32::from(u16::MAX)) as u16;
                        if ts.slant != 0 {
                            italic = 1;
                        }
                    }
                }
                #[cfg(exact_native)]
                if let Some((ef, _)) = self.snapshot.row::<Effect>(id) {
                    opacity = ef.opacity;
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
                buf.push(tabular_nums | (italic << 1));
                push_f32(&mut buf, opacity);
                buf.push(object_fit);
                push_u16(&mut buf, font_family);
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
                let test_id = self.test_ids.get(&id).map_or("", String::as_str);
                #[cfg(exact_canvas_images)]
                let encoded_symbol: Option<String> =
                    self.snapshot.row::<ImageSource>(id).and_then(|(src, s)| {
                        if src.kind == 2 {
                            Some(crate::symbols::encode_symbol(s).unwrap_or_default())
                        } else {
                            None
                        }
                    });
                #[cfg(exact_canvas_images)]
                let image_url = match encoded_symbol.as_deref() {
                    Some(vec_spec) => vec_spec,
                    None => self
                        .snapshot
                        .row::<ImageSource>(id)
                        .map_or("", |(_, s)| s.as_str()),
                };
                #[cfg(not(exact_canvas_images))]
                let image_url = "";
                #[cfg(exact_native)]
                let placeholder = self
                    .snapshot
                    .row::<FieldHints>(id)
                    .map_or("", |(_, s)| s.as_str());
                #[cfg(not(exact_native))]
                let placeholder = "";
                push_str(&mut buf, label);
                push_str(&mut buf, test_id);
                push_str(&mut buf, image_url);
                push_str(&mut buf, placeholder);
                crate::fields::encode_field_hints(&mut buf, &self.snapshot, id, dark, false);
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
        let col_rects = self.column_rects();
        let entry_rows = crate::entries_delta::extract_entries(&self.snapshot, &col_rects);
        crate::entries_delta::encode_entries_tail(&mut buf, &entry_rows);
        #[cfg(all(feature = "tier2-text", exact_tier2_text))]
        crate::tier2_text::encode_glyph_lines_tail(
            &mut buf,
            whole,
            _rev,
            &self.snapshot,
            &self.engine,
            &node_entries,
            &mut self.tier2_delta,
        );
        #[cfg(all(exact_native, exact_video))]
        crate::video::encode_video_tail(
            &mut buf,
            whole,
            _rev,
            &self.snapshot,
            &node_entries,
            &mut self.live_videos,
        );
        #[cfg(all(exact_native, exact_dialogs))]
        {
            let force_emit = self.dialogs.pending_tail_sync;
            self.dialogs.pending_tail_sync = false;
            crate::dialogs::encode_dialog_tail(
                &mut buf,
                whole,
                force_emit,
                &self.snapshot,
                &self.test_ids,
                &mut self.dialogs,
            );
        }

        self.delta_buf = buf;
    }
}

#[cfg(test)]
mod tests;
