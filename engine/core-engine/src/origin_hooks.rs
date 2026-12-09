//! Origin collection hooks, account mode, host-driven clock/reply/typing entries, and
//! read-only session inspection on [`CoreEngine`] (non-`no_std` builds only).
#![cfg(not(exact_core_no_std))]

use super::*;
use exact_core_plan::{
    ActionHook, CollectionPort, HeldBarrierCompletion, ReconcileCapability, ReconcileVerdict,
    MAX_CLOCK,
};
use exact_plan::Value;
use std::cell::RefCell;
use std::rc::Rc;

impl CoreEngine {
    /// Open a dynamic [`CoreEngine`] with account sources (`exactAccount`, `exactSignIn`,
    /// `exactSignOut`) and sealed header handles admitted and enabled.
    #[cfg(not(exact_core_product))]
    pub fn new_with_accounts(
        plan: impl IntoPlan,
        id: u64,
        host: HostInputs,
    ) -> Result<Self, String> {
        Self::new_origin(plan, id, host, true)
    }

    /// Open a dynamic [`CoreEngine`] for an origin-collection or development host,
    /// admitting image nodes (including synthesized tab chrome) and optional account sources.
    #[cfg(not(exact_core_product))]
    pub fn new_origin(
        plan: impl IntoPlan,
        id: u64,
        host: HostInputs,
        accounts: bool,
    ) -> Result<Self, String> {
        use exact_core_plan::{tabs, IMAGES, TABS};
        let (plan, origin) = uses::expand(plan.into_plan());
        let base = exact_core_link::dynamic(host.column);
        static ACCOUNT_SOURCES: exact_core_plan::SourceLinks = exact_core_plan::SOURCES
            .with_viewport()
            .with_host_facts()
            .with_members()
            .with_accounts();
        let property_mask = (base.property_mask & !TABS) | tabs(&plan) | IMAGES;
        let links = Links {
            data: if accounts {
                Some(&ACCOUNT_SOURCES)
            } else {
                base.data
            },
            theme: Some(exact_core_plan::FULL_THEME),
            property_mask,
            ..base
        };
        let mut engine = Self::selected(plan, id, host, links)?;
        engine.origin = origin;
        Ok(engine)
    }

    /// Whether `plan` declares any app source rows needing a call carrier.
    pub fn has_app_sources(plan: &Plan) -> bool {
        exact_core_plan::has_app_sources(plan)
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// The session identifier this engine was constructed with.
    pub fn session(&self) -> u64 {
        self.scene.session()
    }

    /// Whether the engine has an open session.
    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }

    /// The decoded plan this engine runs (authored plan when shared components were expanded).
    pub fn plan(&self) -> &Plan {
        self.origin.as_ref().map_or(&self.plan, |o| &o.authored)
    }

    /// Names of app sources declared on this plan that need a host call carrier.
    pub fn own_app_sources(&self) -> Vec<String> {
        exact_core_plan::app_sources(&self.plan)
    }

    /// Current committed elapsed session clock in milliseconds.
    pub fn now_ms(&self) -> f64 {
        self.session.as_ref().map_or(0., Session::now)
    }

    /// Set the initial elapsed session clock reading applied when `open()` boots.
    pub fn set_boot_clock(&mut self, start_ms: f64) {
        self.boot_clock = start_ms;
    }

    /// Lend a live elapsed-time sampler without enabling captured-clock arrival settlement
    /// (origin hosts manage timer cutoffs explicitly via `clock_to` or `Event::Clock`).
    pub fn lend_uncaptured_clock(&mut self, clock: Box<dyn FnMut() -> f64>) -> Verdict {
        self.clock_arm.uncaptured_live = true;
        self.lend_clock(clock)
    }

    /// Current wall-clock host facts (`epoch_at_zero`, `utc_offset`), if configured.
    pub fn wall_time(&self) -> (f64, f64) {
        self.host_facts
            .as_deref()
            .or_else(|| self.session.as_ref().and_then(Session::host_facts))
            .map_or((0., 0.), |f| (f.epoch_at_zero, f.utc_offset))
    }

    /// Install or clear a marked-action hook on the open session (used by `exact-engine-origin`).
    pub fn set_action_hook(&mut self, hook: Option<Rc<RefCell<dyn ActionHook>>>) {
        if let Some(session) = self.session.as_mut() {
            session.set_action_hook(hook);
        }
    }

    /// Install or clear a first-class origin collection port on the open session (`LLP 1228.001` D2).
    pub fn set_collection_port(&mut self, port: Option<Rc<RefCell<dyn CollectionPort>>>) {
        if let Some(session) = self.session.as_mut() {
            session.set_collection_port(port);
        }
    }

    /// Whether a within-session origin `ReconcileBarrier` is currently active (`LLP 1229.002` D5.3).
    pub fn is_reconcile_barrier_active(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.is_reconcile_barrier_active())
    }

    /// Whether an uncertain origin collection edit `op` is holding L1 slot and `Send` publication.
    pub fn has_pending_reconcile(&self, op: u64) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.has_pending_reconcile(op))
    }

    /// Take the runner-minted one-shot `P14` [`ReconcileCapability`] for the active barrier (`LLP 1229.002` D5.3).
    pub fn take_reconcile_capability(&mut self) -> Option<ReconcileCapability> {
        self.session.as_mut()?.take_reconcile_capability()
    }

    /// Hold an unrelated transport completion losslessly behind the active `ReconcileBarrier`.
    pub fn enqueue_barrier_completion(&mut self, completion: HeldBarrierCompletion) -> bool {
        self.session
            .as_mut()
            .is_some_and(|s| s.enqueue_barrier_completion(completion))
    }

    /// Drain held completions FIFO once BOTH the barrier is clear AND their owning frame is `MountedVisible`.
    pub fn drain_barrier_completions_for_visible(
        &mut self,
        is_visible: impl Fn(exact_core_plan::frames::FrameId) -> bool,
    ) -> Result<usize, exact_core_plan::ActionError> {
        let Some(session) = self.session.as_mut() else {
            return Ok(0);
        };
        session.drain_barrier_completions_for_visible(is_visible)
    }

    /// Resolve a held `ReconcileBarrier` strictly through its runner-minted `P14` [`ReconcileCapability`]
    /// (`LLP 1229.002` D5.3). Retires forgeable raw `u64` reconciliation.
    pub fn deliver_reconcile(
        &mut self,
        ticket: Ticket,
        cap: ReconcileCapability,
        verdict: ReconcileVerdict,
    ) -> Verdict {
        let Some(session) = self.session.as_mut() else {
            return Verdict::Ended;
        };
        let index = self.forgotten + self.turns.len() as u64;
        let webpage_origin = self.webpage_origin.clone();
        match session.deliver_reconcile(cap, verdict) {
            Ok(changed) => {
                let routed = ROUTES && self.plan.router.is_some_and(|s| changed.contains(&s));
                if routed {
                    routing::reproject::<DATA, ROUTES, SELECT>(
                        &self.plan,
                        session,
                        self.viewport,
                        self.dual_screen,
                        self.hinge,
                        &mut self.url,
                        &mut self.entries,
                        &self.covered,
                    );
                }
                let (did_reset, opened) =
                    Self::collect_window_commit(session, webpage_origin.as_deref());
                self.publication.changed(routed);
                let recorded: Vec<Write> = changed
                    .into_iter()
                    .map(|id| {
                        journal::write(
                            &self.plan,
                            id,
                            session.slot(id).expect("reconciled origin slot"),
                        )
                    })
                    .collect();
                self.record(Cause::Deliver(ticket), Verdict::Accepted, recorded);
                self.apply_window_commit(routed, did_reset, opened);
                Verdict::Accepted
            }
            Err(error) => {
                let (reason, verdict) = refusal::Reason::delivery(None, error);
                self.refused.push((index, reason));
                self.record(Cause::Deliver(ticket), verdict, Vec::new());
                verdict
            }
        }
    }

    /// Snapshot root-relative laid-out border-box frames for mounted nodes carrying `id="..."`,
    /// so `measure(id)` / `frame(id)` read the current scene's geometry during action dispatch.
    pub(super) fn sync_geometry_frames(&mut self) {
        let (Some(projection), Some(session)) = (self.last.as_ref(), self.session.as_mut()) else {
            return;
        };
        let mut origins = alloc::collections::BTreeMap::new();
        let mut frames = alloc::collections::BTreeMap::new();
        let reader = session.reader();
        for item in &projection.tables.items {
            if let Some(slot) = self.numbers.resolve(&reader, item.node.node) {
                if let Some(row) = reader.get(slot) {
                    let parent = row
                        .layout
                        .and_then(|l| l.parent)
                        .and_then(|p| origins.get(&p).copied())
                        .unwrap_or((0.0, 0.0));
                    let abs_x = parent.0 + item.node.x as f64;
                    let abs_y = parent.1 + item.node.y as f64;
                    origins.insert(slot, (abs_x, abs_y));
                    if let Ok(Some(id)) = row
                        .properties
                        .owned(exact_core::scene_delta::StringProperty::Id)
                    {
                        if !id.is_empty() {
                            frames.insert(
                                id,
                                [
                                    abs_x,
                                    abs_y,
                                    item.node.width as f64,
                                    item.node.height as f64,
                                ],
                            );
                        }
                    }
                }
            }
        }
        session.set_geometry_frames(frames);
    }

    /// Enable account mode on the open session and return its 32-hex-digit header seal.
    pub fn enable_accounts(&mut self) -> Option<String> {
        self.session.as_mut()?.enable_accounts()
    }

    /// Return the active 32-hex-digit header seal when account mode is enabled.
    pub fn account_seal(&self) -> Option<&str> {
        self.session.as_ref()?.account_seal()
    }

    /// Read a root slot's committed value by its declared Contract name.
    pub fn slot_by_name(&self, name: &str) -> Option<&Value> {
        self.session.as_ref()?.slot_by_name(name)
    }

    /// Read a root derive's committed value by its declared Contract name.
    pub fn derive_by_name(&self, name: &str) -> Option<&Value> {
        self.session.as_ref()?.derive_by_name(name)
    }

    /// Read a scalar resource's settled value by its declared Contract name.
    pub fn resource_by_name(&self, name: &str) -> Option<&Value> {
        self.session.as_ref()?.resource_by_name(name)
    }

    /// Return `(resource_name, failure_message)` for every failed resource.
    pub fn failed_resources(&self) -> Vec<(String, String)> {
        self.session
            .as_ref()
            .map_or_else(Vec::new, Session::failed_resources)
    }

    /// Append a line to the open session's journal buffer.
    pub fn push_log(&mut self, line: String) {
        if let Some(session) = self.session.as_mut() {
            session.push_log(line);
        }
    }

    /// Apply explicit root-slot writes as a `Cause::Deliver(ticket)` turn (used by
    /// `exact-engine-origin` to publish port answers and owed window projections).
    /// On refusal, `fallback_facts` supplies any port-fact slot writes that must stand
    /// through rollback so immediate reads and the next settled turn observe them.
    pub fn apply_origin_writes(
        &mut self,
        ticket: Ticket,
        writes: Vec<(exact_plan::SlotsId, Value)>,
        journal_lines: Vec<String>,
        fallback_facts: impl FnOnce() -> Vec<(exact_plan::SlotsId, Value)>,
    ) -> Verdict {
        let Some(session) = self.session.as_mut() else {
            return Verdict::Ended;
        };
        let index = self.forgotten + self.turns.len() as u64;
        let webpage_origin = self.webpage_origin.clone();
        match session.write_slots(writes, journal_lines) {
            Ok(changed) => {
                let routed = ROUTES && self.plan.router.is_some_and(|s| changed.contains(&s));
                if routed {
                    routing::reproject::<DATA, ROUTES, SELECT>(
                        &self.plan,
                        session,
                        self.viewport,
                        self.dual_screen,
                        self.hinge,
                        &mut self.url,
                        &mut self.entries,
                        &self.covered,
                    );
                }
                let (did_reset, opened) =
                    Self::collect_window_commit(session, webpage_origin.as_deref());
                self.publication.changed(routed);
                let recorded: Vec<Write> = changed
                    .into_iter()
                    .map(|id| {
                        journal::write(
                            &self.plan,
                            id,
                            session.slot(id).expect("committed origin slot"),
                        )
                    })
                    .collect();
                self.record(Cause::Deliver(ticket), Verdict::Accepted, recorded);
                self.apply_window_commit(routed, did_reset, opened);
                Verdict::Accepted
            }
            Err(error) => {
                let facts = fallback_facts();
                if !facts.is_empty() {
                    session.set_slots_direct(&facts);
                }
                let (reason, verdict) = refusal::Reason::delivery(None, error);
                self.refused.push((index, reason));
                self.record(Cause::Deliver(ticket), verdict, Vec::new());
                verdict
            }
        }
    }

    /// Settle every timer/poll due by `cutoff_ms` independently of the live clock's current
    /// reading, continuing past refused firings while preserving the first refusal.
    pub fn clock_to(&mut self, cutoff_ms: f64) -> Verdict {
        if self.session.is_none() {
            return Verdict::Ended;
        }
        if !cutoff_ms.is_finite() || cutoff_ms < 0. || cutoff_ms > MAX_CLOCK {
            self.record(
                Cause::Event(Event::Clock {
                    by_ms: Some(cutoff_ms),
                }),
                Verdict::AppRefused,
                Vec::new(),
            );
            return Verdict::AppRefused;
        }
        let mut first_refusal: Option<Verdict> = None;
        for _ in 0..4096 {
            let Some((at, _)) = self.session.as_ref().and_then(Session::due) else {
                break;
            };
            if at > cutoff_ms {
                break;
            }
            let (verdict, halted) = self.drive_due_with_live(cutoff_ms, None, Some(cutoff_ms));
            if verdict != Verdict::Accepted {
                first_refusal.get_or_insert(verdict);
            }
            if !halted {
                break;
            }
            let next_at = self.session.as_ref().and_then(Session::due).map(|(t, _)| t);
            if next_at == Some(at) && verdict != Verdict::Accepted {
                break;
            }
        }
        if let Some(session) = self.session.as_mut() {
            let rem = (cutoff_ms - session.now()).max(0.);
            if rem > 0. {
                let _ = session.advance(rem);
            }
        }
        first_refusal.unwrap_or(Verdict::Accepted)
    }

    /// Whether a reply under `capability` is currently live and admitted.
    pub fn admits_reply(&self, capability: &Capability) -> Result<(), Verdict> {
        self.check_reply_admitted(capability)
    }

    /// Deliver a reply after checking admission, notifying `admitted` before landing it.
    pub fn deliver_recorded(
        &mut self,
        capability: &Capability,
        reply: Reply,
        admitted: impl FnOnce(&Reply),
    ) -> Result<Verdict, Verdict> {
        self.admits_reply(capability)?;
        admitted(&reply);
        Ok(self.deliver(capability, reply))
    }

    /// Dispatch a development carrier's text input to the active field matching `test_id`,
    /// draining queued inputs first and returning whether the field is secure (`Some(secure)`),
    /// or `Ok(None)` when no eligible text field has `test_id`.
    pub fn type_from_host(&mut self, test_id: &str, text: String) -> Result<Option<bool>, Verdict> {
        self.drain();
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
        let eligible = |slot: exact_core::SlotId| {
            let (exact_scene::Kind::Field, site) = self.sites.site(session.core(), slot)? else {
                return None;
            };
            let node = session.reader().number(slot)?;
            (!self.covers(slot, node)).then_some((slot, site, node))
        };
        let mut chosen = session.target(test_id).and_then(eligible);
        if chosen.is_none() {
            session.for_each_test_identifier(|slot, name| {
                if chosen.is_none() && name == test_id {
                    chosen = eligible(slot);
                }
            });
        }
        let Some((slot, site, node)) = chosen else {
            return Ok(None);
        };
        let secure = self.is_secure_slot(session, slot, site);
        let queued = self.post(Event::Text { node, text });
        let verdict = if queued == Verdict::Queued {
            self.run()
        } else {
            queued
        };
        if verdict == Verdict::Accepted {
            Ok(Some(secure))
        } else {
            Err(verdict)
        }
    }

    /// Return all currently mounted scrollable (`List` or `ScrollView`) host node IDs in preorder.
    pub fn scrollable(&self) -> Vec<u32> {
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        let core = session.core();
        let reader = session.reader();
        let mut stack: Vec<_> = self.sites.roots.iter().copied().rev().collect();
        let mut out = Vec::new();
        while let Some(slot) = stack.pop() {
            let is_scroll = self
                .sites
                .site(core, slot)
                .filter(|(_, s)| s.declaration != exact_core_plan::lists::VIEW)
                .is_some_and(|(_, s)| {
                    let kind = self.plan.node(exact_plan::NodesId(s.declaration)).node_type;
                    kind == exact_core_plan::vocab::NodeType::List as u8
                        || kind == exact_core_plan::vocab::NodeType::ScrollView as u8
                });
            if is_scroll {
                if let Some(host_id) = reader.number(slot) {
                    out.push(host_id);
                }
            }
            let order = reader.child_order(slot);
            for i in (0..order.len()).rev() {
                if let Some(child) = order.get(i) {
                    stack.push(child);
                }
            }
        }
        out
    }

    /// Return all currently mounted image (`NodeType::Image`) host node IDs in preorder.
    pub fn image_nodes(&self) -> Vec<u32> {
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        let core = session.core();
        let reader = session.reader();
        let mut stack: Vec<_> = self.sites.roots.iter().copied().rev().collect();
        let mut out = Vec::new();
        while let Some(slot) = stack.pop() {
            let is_image = self
                .sites
                .site(core, slot)
                .filter(|(_, s)| s.declaration != exact_core_plan::lists::VIEW)
                .is_some_and(|(_, s)| {
                    self.plan.node(exact_plan::NodesId(s.declaration)).node_type
                        == exact_core_plan::vocab::NodeType::Image as u8
                });
            if is_image {
                if let Some(host_id) = reader.number(slot) {
                    out.push(host_id);
                }
            }
            let order = reader.child_order(slot);
            for i in (0..order.len()).rev() {
                if let Some(child) = order.get(i) {
                    stack.push(child);
                }
            }
        }
        out
    }

    /// Replay a journaled event (preserving admitted observation generation mapping when active).
    #[doc(hidden)]
    pub fn replay_journal_event(
        &mut self,
        event: Event,
        arrival: Option<Arrival>,
        admitted_observation: bool,
    ) -> Verdict {
        #[cfg(exact_native)]
        let (event, original_generation) = {
            let mut event = event;
            let generation = match &mut event {
                Event::Observed { record, .. } if admitted_observation => Some(core::mem::replace(
                    &mut record.generation,
                    self.scene.snapshot().header.generation,
                )),
                _ => None,
            };
            (event, generation)
        };
        #[cfg(not(exact_native))]
        let _ = admitted_observation;
        let from = self.next_turn_index();
        let verdict = self.replay_event(event, arrival);
        #[cfg(exact_native)]
        if let Some(generation) = original_generation {
            for turn in self.turns_from_mut(from) {
                if let Cause::Event(Event::Observed { record, .. }) = &mut turn.cause {
                    record.generation = generation;
                }
            }
        }
        #[cfg(not(exact_native))]
        let _ = from;
        verdict
    }

    /// The scene document generation currently bound to this engine's publisher.
    #[doc(hidden)]
    pub fn scene_generation(&self) -> u32 {
        self.generation
    }

    /// Preserve a session's scene document generation across journal replay before any
    /// revision is published on the fresh engine.
    #[doc(hidden)]
    pub fn restore_scene_generation(&mut self, generation: u32) {
        if generation == 0 {
            return;
        }
        self.generation = generation;
        #[cfg(not(exact_native))]
        self.scene.set_generation(generation);
        #[cfg(exact_native)]
        if let Ok(scene) = Scene::new(self.scene.session(), generation) {
            self.scene = scene;
        }
    }

    /// Finalize journal replay, discarding any uncommitted dialog presentation state.
    #[doc(hidden)]
    pub fn finish_journal_replay(&mut self) -> bool {
        #[cfg(exact_native)]
        {
            if self.dialogs.discard_replay() {
                if let Ok(fresh) = self
                    .receiver
                    .epoch
                    .construction(self.scene.session())
                    .stamp
                    .scene_generation()
                {
                    self.generation = fresh;
                    if let Ok(scene) = Scene::new(self.scene.session(), fresh) {
                        self.scene = scene;
                    }
                }
                return true;
            }
            return false;
        }
        #[cfg(not(exact_native))]
        false
    }

    /// Install the delivered plan's development site table; release products omit this call.
    pub fn development_sites(&mut self, bytes: &[u8]) -> Result<(), String> {
        let encoded = self.plan().encode();
        let table = sites::DevelopmentSites::read(bytes, &encoded)?;
        self.development_sites = Some(table);
        #[cfg(all(feature = "development", not(exact_core_product)))]
        self.install_dev_table(bytes, &encoded)?;
        Ok(())
    }

    /// Visit each live node's `(slot, host_id, test_id)` when the session or epoch moved past
    /// `since`, returning the new `(session_id, epoch)`.
    pub fn test_identifiers(
        &self,
        since: Option<(u64, u64)>,
        mut f: impl FnMut(u32, u32, &str),
    ) -> Option<(u64, u64)> {
        let session = self.session.as_ref()?;
        let reader = session.reader();
        let state = (self.scene.session(), reader.epoch());
        if since == Some(state) {
            return None;
        }
        session.for_each_test_identifier(|id, name| {
            if let Some(number) = reader.number(id) {
                f(id.slot, number, name);
            }
        });
        Some(state)
    }

    /// Whether a text edit for this displayed field target is waiting in the input queue.
    pub fn field_edit_queued(&self, target: Target) -> bool {
        let live_matches = || {
            self.session.as_ref().is_none_or(|session| {
                self.numbers
                    .resolve(&session.reader(), target.node)
                    .is_none_or(|id| id.generation == target.generation)
            })
        };
        self.queue.iter().any(|item| match &item.event {
            Event::Shown {
                generation, input, ..
            } => matches!(
                input.as_ref(),
                Event::Text { node, .. } if *node == target.node && *generation == target.generation
            ),
            Event::Text { node, .. } => *node == target.node && live_matches(),
            Event::Observed { record, .. } => {
                record.node == target.node
                    && record.node_generation == target.generation
                    && matches!(
                        exact_scene::Observed::of(record.kind),
                        Some(exact_scene::Observed::Value | exact_scene::Observed::Composition)
                    )
            }
            _ => false,
        })
    }

    /// Post a field value or composition observation with capture-time privacy policy.
    #[cfg(exact_native)]
    pub fn post_observation(&mut self, input: ShownInput) -> Verdict {
        let (event, secure) = input.into_parts();
        let is_field = matches!(
            &event,
            Event::Observed { record, .. }
                if matches!(
                    exact_scene::Observed::of(record.kind),
                    Some(exact_scene::Observed::Composition | exact_scene::Observed::Value)
                )
        );
        if !is_field {
            return Verdict::AppRefused;
        }
        self.push_input(event, secure, false, None, clock_arm::PostedOrder::Arrival)
    }

    /// Kept turn records starting at `from` or the oldest record still kept.
    pub fn call_turn_heads(&self, from: u64) -> impl Iterator<Item = &Turn> + '_ {
        self.call_turns(from)
    }

    /// Kept turn records starting at `from` or the oldest record still kept.
    pub fn call_turns(&self, from: u64) -> impl Iterator<Item = &Turn> + '_ {
        let offset = usize::try_from(from.saturating_sub(self.forgotten)).unwrap_or(usize::MAX);
        self.turns.get(offset..).unwrap_or_default().iter()
    }

    /// The newest kept turn record, if any.
    pub fn latest_turn(&self) -> Option<&Turn> {
        self.turns.last()
    }

    /// Why an app-call reply to `ticket` was refused when its payload failed type checks.
    pub fn call_refusal(&self, ticket: Ticket) -> Option<&str> {
        self.call_refusals.get(&ticket).map(String::as_str)
    }

    /// Take the app-call ticket lookup counter (and arm the history-scan seed if requested).
    pub fn take_ticket_visits(&self, seed_scan: bool) -> usize {
        self.keep_finished.set(seed_scan);
        self.ticket_visits.take()
    }

    /// Record the host window's dark appearance preference for Canvas 2D draws.
    pub fn set_platform_dark(&mut self, dark: bool) -> bool {
        let changed = self.platform_dark != dark;
        self.platform_dark = dark;
        changed
    }

    /// Current host window dark appearance preference.
    pub fn platform_dark(&self) -> bool {
        self.platform_dark
    }

    /// Record an external delivery verdict (such as a Canvas 2D draw reply) in the turn log.
    pub fn record_external_delivery(&mut self, ticket: Ticket, verdict: Verdict) -> Verdict {
        self.record(Cause::Deliver(ticket), verdict, Vec::new());
        verdict
    }

    /// Drain all currently queued events (used by wrapper engines that drain before sync).
    pub fn take_posted_events(&mut self) -> Vec<Event> {
        self.queue.drain(..).map(|item| item.event).collect()
    }

    /// Restore drained events back onto the input queue.
    pub fn restore_posted_events(&mut self, events: Vec<Event>) {
        for event in events {
            let _ = self.enqueue(event, false, false);
        }
    }

    /// Pause Slate L1/Step 3/L2 settlement continuations (`HiddenPaused`, `LLP 1229.002` D4).
    pub fn pause_slate_session(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.pause_slate_session();
        }
    }

    /// Resume Slate settlement continuations and drain held `(L1, Step 3, L2)` entries FIFO
    /// when no `ReconcileBarrier` is active (`LLP 1229.002` D4/D5.3).
    pub fn resume_slate_session(&mut self) -> Verdict {
        let Some(session) = self.session.as_mut() else {
            return Verdict::Ended;
        };
        match session.resume_slate_session() {
            Ok(writes) => {
                let routed = ROUTES && self.plan.router.is_some_and(|slot| writes.contains(&slot));
                if routed {
                    routing::reproject::<DATA, ROUTES, SELECT>(
                        &self.plan,
                        session,
                        self.viewport,
                        self.dual_screen,
                        self.hinge,
                        &mut self.url,
                        &mut self.entries,
                        &self.covered,
                    );
                }
                self.publication.changed(routed);
                Verdict::Accepted
            }
            Err(_) => Verdict::CommitRefused,
        }
    }

    /// Retire this Slate session/frame, dropping held continuations and unsent waiting sends.
    pub fn retire_slate_session(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.retire_slate_session();
        }
    }

    /// Number of Slate `(L1, Step 3, L2)` continuations currently held behind `HiddenPaused`
    /// or `ReconcileBarrier`.
    pub fn slate_held_count(&self) -> usize {
        self.session.as_ref().map_or(0, Session::slate_held_count)
    }

    /// Read a Slate load phase (`0=idle, 1=pending, 2=refreshing, 3=fresh, 4=failed, 5=stale, 6=loading, 7=faulted`).
    pub fn slate_load_phase(&self, index: usize, kind: u8) -> Option<bool> {
        self.session
            .as_ref()
            .and_then(|s| s.slate_load_phase(index, kind))
    }

    /// Read a Slate load's `.current` (`Option<Value>`, never populated from `else F`).
    pub fn slate_load_current(&self, index: usize) -> Option<exact_plan::Value> {
        self.session
            .as_ref()
            .and_then(|s| s.slate_load_current(index))
    }

    /// Read a Slate send phase (`0=idle, 1=pending, 2=ok, 3=failed, 4=faulted, 5=at_capacity`).
    pub fn slate_send_phase(&self, index: usize, kind: u8) -> Option<bool> {
        self.session
            .as_ref()
            .and_then(|s| s.slate_send_phase(index, kind))
    }

    /// Read a keyed Slate send predicate (`0=pending(k), 1=ok(k), 2=at_capacity(k)`).
    pub fn slate_send_phase_keyed(&self, index: usize, kind: u8, key: &str) -> Option<bool> {
        self.session
            .as_ref()
            .and_then(|s| s.slate_send_phase_keyed(index, kind, key))
    }
}

#[cfg(test)]
#[path = "origin_hooks_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "store_local_tests.rs"]
mod store_local_tests;
