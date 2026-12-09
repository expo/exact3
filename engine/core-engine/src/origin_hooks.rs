//! Origin collection hooks, account mode, host-driven clock/reply/typing entries, and
//! read-only session inspection on [`CoreEngine`] (non-`no_std` builds only).
#![cfg(not(exact_core_no_std))]

use super::*;
use exact_core_plan::{
    CollectionPort, HeldBarrierCompletion, ReconcileCapability, ReconcileVerdict, MAX_CLOCK,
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
        use exact_core_plan::{tabs, TABS};
        let plan = plan.into_plan();
        let base = exact_core_link::dynamic(host.column);
        static ACCOUNT_SOURCES: exact_core_plan::SourceLinks = exact_core_plan::SOURCES
            .with_viewport()
            .with_host_facts()
            .with_members()
            .with_accounts();
        let property_mask = base.property_mask & !TABS | tabs(&plan);
        let links = Links {
            data: Some(&ACCOUNT_SOURCES),
            property_mask,
            ..base
        };
        Self::selected(plan, id, host, links)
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

    /// The decoded plan this engine runs.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Current committed elapsed session clock in milliseconds.
    pub fn now_ms(&self) -> f64 {
        self.session.as_ref().map_or(0., Session::now)
    }

    /// Current wall-clock host facts (`epoch_at_zero`, `utc_offset`), if configured.
    pub fn wall_time(&self) -> (f64, f64) {
        self.host_facts
            .as_deref()
            .or_else(|| self.session.as_ref().and_then(Session::host_facts))
            .map_or((0., 0.), |f| (f.epoch_at_zero, f.utc_offset))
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
        let Some(slot) = session.target(test_id) else {
            return Ok(None);
        };
        let Some((exact_scene::Kind::Field, site)) = self.sites.site(session.core(), slot) else {
            return Ok(None);
        };
        let Some(node) = session.reader().number(slot) else {
            return Ok(None);
        };
        let secure = input::is_secure_control(self.sites.control(site));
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
