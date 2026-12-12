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
use exact_scene::{FieldHints, Gesture};
use exact_scene::{Snapshot, Target};
use std::collections::{BTreeSet, HashMap};

mod core_engine;
#[cfg(any(not(exact_core_product), exact_clock))]
pub mod deadlines;
mod delta;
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

#[cfg(exact_native)]
pub(crate) use delta::rgba_to_argb;
#[cfg(all(feature = "tier2-text", exact_tier2_text))]
pub(crate) use delta::MASK_ALL;
pub(crate) use measure::CachedMeasure;
pub use measure::{AndroidMeasure, FixedMeasure};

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

/// Maximum scene depth traversed when tracking ancestors on the Android wire encoder,
/// matching the Contract parser's 256-level nesting bound (`contract/syntax/src/parser.rs`).
pub(crate) const MAX_SCENE_DEPTH: usize = 256;

/// The canvas skips this subtree. Descendants can outlive the cover without another
/// geometry update, so only its root carries this flag.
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
    pub(crate) cover_roots: BTreeSet<u32>,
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
        let engine = core_engine::boot(
            plan,
            session_id,
            Box::new(CachedMeasure::new(measure)),
            viewport,
        )?;
        Self::finish_boot(engine, viewport, insets, kept)
    }

    pub(crate) fn finish_boot(
        mut engine: core_engine::CoreEngine,
        viewport: Viewport,
        insets: SafeAreaInsets,
        kept: Option<&[u8]>,
    ) -> Result<Self, String> {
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
            cover_roots: BTreeSet::new(),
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
}

#[cfg(test)]
mod tests;
