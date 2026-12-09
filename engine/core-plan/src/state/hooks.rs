//! First-class origin collection port, `Reconcile { op }`-safe L1 commit barrier,
//! direct slot settlement, and state inspection helpers on [`Session`]
//! (`alloc`-only across `std` and `no_std` builds; zero cost when unused;
//! `LLP 1228.001` D2, `LLP 1229.002` D5).

use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use alloc::rc::Rc;
use core::cell::RefCell;
use exact_core_eval::CollectionWriteIntent;

/// Observed durable head of an origin collection store (`LLP 1229.002` D5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OriginHead {
    /// Monotonic durable store commit sequence number.
    pub seq: u64,
    /// Last durable operation identifier committed at `seq`.
    pub last_op: u64,
}

/// Outcome of dropping a fenced origin handle and reopening a fresh origin store engine
/// to inspect post-reconcile truth (`LLP 1229.002` D5.3, `store/collection-api/src/origin.rs:53-58`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReopenOutcome {
    /// Fresh handle opened cleanly and reported `head`; `empty_strict_batch_ok` is `true` iff
    /// a confirming empty strict batch succeeded proving durable flush (`LLP 1172.026.006` §6).
    Confirmed {
        head: OriginHead,
        empty_strict_batch_ok: bool,
    },
    /// Store reported `RecoveryRequired`; barrier must stay up and retain draws.
    RecoveryRequired,
    /// Reopen timed out; barrier must stay up and retain draws.
    Timeout,
    /// Transient I/O failure; barrier must stay up and retain draws.
    IoError,
}

/// Resolved durable outcome delivered through the runner-minted `P14` [`ReconcileCapability`] door.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileVerdict {
    /// Reopened store confirmed `H'.seq == H.seq + 1 && H'.last_op == op` with confirming empty strict batch.
    Applied,
    /// Reopened store confirmed `H' == H` (the uncertain edit did not commit).
    Unapplied {
        /// Diagnostic refusal reason surfaced to callers.
        reason: String,
    },
}

/// Evaluate a reopened origin store head against pre-edit head `pre_head` and uncertain `op`
/// (`LLP 1229.002` D5.3). Returns `None` whenever the edit remains unresolved (keeping
/// `ReconcileBarrier` active and retaining provisional draws).
pub fn evaluate_reopen_verdict(
    pre_head: OriginHead,
    op: u64,
    reopen: ReopenOutcome,
) -> Option<ReconcileVerdict> {
    match reopen {
        ReopenOutcome::Confirmed {
            head,
            empty_strict_batch_ok: true,
        } if head.seq == pre_head.seq.saturating_add(1) && head.last_op == op => {
            Some(ReconcileVerdict::Applied)
        }
        ReopenOutcome::Confirmed { head, .. } if head == pre_head => {
            Some(ReconcileVerdict::Unapplied {
                reason: "origin collection edit was not applied on reopen".into(),
            })
        }
        _ => None,
    }
}

/// Runner-minted one-shot `P14` capability authorizing delivery of a resolved [`ReconcileVerdict`]
/// (`LLP 1229.002` D5.3). Non-`Copy`, non-`Clone`, with private fields so raw `u64` op ids cannot
/// forge reconciliation delivery.
#[derive(Debug, PartialEq, Eq)]
pub struct ReconcileCapability {
    session_nonce: usize,
    cap_id: u64,
    op: u64,
}

impl ReconcileCapability {
    /// Correlation metadata only: the uncertain origin `op` identifier.
    #[inline]
    pub fn op(&self) -> u64 {
        self.op
    }
}

/// Unrelated transport completion held losslessly while a within-session `ReconcileBarrier` is active,
/// drained FIFO only when BOTH the barrier is clear AND `owner_frame` is `MountedVisible`
/// (`LLP 1229.002` D5.3).
#[derive(Debug, Clone)]
pub struct HeldBarrierCompletion {
    pub owner_frame: crate::frames::FrameId,
    pub action: ActionsId,
    pub args: Vec<Value>,
}

/// Delivery outcome for a single sealed origin collection edit (`LLP 1228.001` D2.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionEditDelivery {
    /// Durable commit confirmed; publish L1 slot writes, apply post-commit `persist`, and release staged `Send`s once.
    Committed,
    /// Durable commit refused; roll back L1 slot writes, discard `Send`s, and reset draw cursors.
    Refused {
        /// Human-readable refusal reason.
        reason: String,
    },
    /// Uncertain durable outcome; activate within-session `ReconcileBarrier` holding L1 publication
    /// and staged `Send`s until resolved via [`ReconcileCapability`].
    Reconcile {
        /// Stable operation identifier carried as correlation metadata on [`ReconcileCapability`].
        op: u64,
    },
}

/// First-class host port serving [`Opcode::CollectionWrite`] and [`Opcode::CollectionStatus`]
/// on [`Session`] and [`crate::frames::FrameArena`] (`LLP 1228.001` D2, `LLP 1229.002` D5).
pub trait CollectionPort {
    /// Draw 16 deterministic key bytes for an `Add` intent in execution order.
    fn next_add_key(&mut self, turn_id: u64, site_group: u16, draw_order: u16) -> [u8; 16];

    /// Reset any uncommitted `Add` key draws recorded during `turn_id` on trap or refusal.
    fn rollback_draws(&mut self, turn_id: u64);

    /// Read a packed [`Opcode::CollectionStatus`] facet (`(is_write_site:1, facet:3, target_id:12)`).
    fn status(&self, packed: u16) -> Value;

    /// Submit one sealed origin edit (`1..=8` intents on one origin collection) AFTER all fallible
    /// pre-commit checks succeed and BEFORE L1/persist publish.
    fn submit_edit(
        &mut self,
        turn_id: u64,
        collection: u32,
        intents: &[CollectionWriteIntent],
    ) -> CollectionEditDelivery;

    /// Invoked once per `settle` commit boundary (`refused == true` when rolled back).
    fn commit_concluded(&mut self, refused: bool);

    /// Apply same-turn `persist` slot writes strictly AFTER `submit_edit` commits (`LLP 1229.002` D5.2).
    fn apply_post_commit_persist(&mut self, _writes: &[(SlotsId, Value)]) {}
}

/// Staged origin edit validated inside `CoreSession::turn_with_commit_gate` (`LLP 1229.002` D5.2).
pub(super) struct StagedCollectionEdit {
    pub(super) turn_id: u64,
    pub(super) collection: u32,
    pub(super) writes: Vec<CollectionWriteIntent>,
    pub(super) persist_writes: Vec<(SlotsId, Value)>,
    pub(super) fallback_intents: ActionIntents,
}

/// Staged L1 turn intents held across an uncertain `Reconcile { op }` barrier until resolved.
pub(super) struct PendingReconcile {
    pub(super) cap_id: u64,
    pub(super) cap_taken: bool,
    pub(super) op: u64,
    pub(super) turn_id: u64,
    pub(super) context: Context<Value>,
    pub(super) intents: ActionIntents,
    pub(super) persist_writes: Vec<(SlotsId, Value)>,
}

fn hex_key(bytes: &[u8; 16]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_collection_write_in_def(
    plan: &Plan,
    def_id: u32,
    resolve_collection: impl Fn(u32) -> Option<u32>,
    resolve_type: impl Fn(u32) -> Option<exact_plan::TypesId>,
    port: &Option<Rc<RefCell<dyn CollectionPort>>>,
    turn_id: u64,
    draw_order: &mut u16,
    intents: &mut Vec<CollectionWriteIntent>,
    site: u16,
    payload: Value,
    pc: usize,
) -> Result<Value, Trap> {
    use exact_plan::collection_v7::MAX_COLLECTION_WRITES_PER_TURN;
    use exact_plan::pic::DefSlices;
    use exact_plan::{CollectionAuthority, CollectionWriteVerb};
    let s = DefSlices::of(plan, def_id).ok_or(Trap::Malformed { pc })?;
    if (site as usize) >= DefSlices::len(s.collection_writes) {
        return Err(Trap::Malformed { pc });
    }
    let Some(row) = plan
        .collection_writes
        .get(s.collection_writes.0 + site as usize)
    else {
        return Err(Trap::Malformed { pc });
    };
    let col_global = resolve_collection(row.collection.0).ok_or(Trap::Malformed { pc })?;
    let Some(col) = plan.collections.get(col_global as usize) else {
        return Err(Trap::Malformed { pc });
    };
    if col.authority != CollectionAuthority::Origin {
        return Err(Trap::Malformed { pc });
    }
    if intents.len() >= MAX_COLLECTION_WRITES_PER_TURN {
        return Err(Trap::CollectionRefused {
            reason: "at most 8 collection writes may run in one turn".into(),
        });
    }
    if intents.first().is_some_and(|w| w.collection != col_global) {
        return Err(Trap::CollectionRefused {
            reason: "at most one origin collection may be written per turn".into(),
        });
    }
    let arg_type = resolve_type(row.arg_type.0).ok_or(Trap::Malformed { pc })?;
    check_value(plan, arg_type, &payload, false).map_err(|_| Trap::TypeMismatch {
        pc,
        op: Opcode::CollectionWrite,
    })?;
    let (drawn_key, result) = if row.verb == CollectionWriteVerb::Add {
        let Some(port) = port else {
            return Err(Trap::MissingCapability {
                pc,
                capability: "collection.write",
            });
        };
        let order = *draw_order;
        *draw_order = order.saturating_add(1);
        let bytes = port
            .borrow_mut()
            .next_add_key(turn_id, row.site_group, order);
        let hex = hex_key(&bytes);
        (Some(hex.clone()), Value::str(&hex))
    } else {
        (None, Value::Unit)
    };
    intents.push(CollectionWriteIntent {
        write_site: site,
        collection: col_global,
        site_group: row.site_group,
        verb: row.verb,
        payload,
        drawn_key,
    });
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn eval_collection_write(
    plan: Option<&Plan>,
    port: &Option<Rc<RefCell<dyn CollectionPort>>>,
    turn_id: u64,
    draw_order: &mut u16,
    intents: &mut Vec<CollectionWriteIntent>,
    site: u16,
    payload: Value,
    pc: usize,
) -> Result<Value, Trap> {
    let Some(plan) = plan else {
        return Err(Trap::Malformed { pc });
    };
    eval_collection_write_in_def(
        plan,
        0,
        Some,
        |t| Some(exact_plan::TypesId(t)),
        port,
        turn_id,
        draw_order,
        intents,
        site,
        payload,
        pc,
    )
}

pub(crate) fn eval_collection_status(
    port: &Option<Rc<RefCell<dyn CollectionPort>>>,
    packed: u16,
    pc: usize,
) -> Result<Value, Trap> {
    let Some(target) = exact_plan::collection_v7::unpack_collection_status(packed) else {
        return Err(Trap::Malformed { pc });
    };
    if let Some(port) = port {
        return Ok(port.borrow().status(packed));
    }
    use exact_plan::collection_v7::{
        CollectionFacet, CollectionStatusTarget, CollectionWriteFacet,
    };
    Ok(match target {
        CollectionStatusTarget::Collection {
            facet: CollectionFacet::Opening,
            ..
        } => Value::Bool(true),
        CollectionStatusTarget::Collection {
            facet: CollectionFacet::Usable,
            ..
        } => Value::Bool(false),
        CollectionStatusTarget::Collection {
            facet: CollectionFacet::Failure,
            ..
        }
        | CollectionStatusTarget::WriteSite {
            facet: CollectionWriteFacet::Failure,
            ..
        } => Value::Option(None),
        CollectionStatusTarget::WriteSite {
            facet: CollectionWriteFacet::Pending | CollectionWriteFacet::Failed,
            ..
        } => Value::Bool(false),
    })
}

/// Hook registered by an origin collection engine to observe marked action write sites
/// and receive per-commit conclusion notifications.
#[cfg(not(exact_core_no_std))]
pub trait ActionHook {
    /// Byte offsets (ascending) of marked write sites in `action`, or `None` for plain eval.
    fn markers(&self, action: ActionsId) -> Option<&[u32]>;

    /// Evaluate a marked action with `exact_core_eval::run_marked`, pushing any staged
    /// collection writes (`window`, `pending`, `result`) into `writes` and log lines into `journal`.
    #[allow(clippy::too_many_arguments)]
    fn eval_marked(
        &mut self,
        plan: &Plan,
        action: ActionsId,
        steps: &[Step],
        scope: &mut dyn Scope,
        slot_values: &[Value],
        writes: &mut Vec<(SlotsId, Value)>,
        journal: &mut Vec<String>,
    ) -> Result<(), Trap>;

    /// Invoked once per `settle` commit boundary (`refused == true` when rolled back).
    fn commit_concluded(&mut self, refused: bool);
}

impl<const DATA: bool, const SELECT: u32> Session<DATA, SELECT> {
    /// Install an optional marked-action hook (used by `exact-engine-origin`).
    #[cfg(not(exact_core_no_std))]
    pub fn set_action_hook(&mut self, hook: Option<Rc<RefCell<dyn ActionHook>>>) {
        if let Some(state) = self.state.as_mut() {
            state.action_hook = hook;
        }
    }

    /// Install an optional first-class origin collection port (`LLP 1228.001` D2).
    pub fn set_collection_port(&mut self, port: Option<Rc<RefCell<dyn CollectionPort>>>) {
        if let Some(state) = self.state.as_mut() {
            state.collection_port = port;
        }
    }

    /// Whether a within-session origin `ReconcileBarrier` is currently active.
    pub fn is_reconcile_barrier_active(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| s.pending_reconcile.is_some())
    }

    /// Whether an uncertain origin collection edit `op` is currently holding L1 publication.
    pub fn has_pending_reconcile(&self, op: u64) -> bool {
        self.state
            .as_ref()
            .and_then(|s| s.pending_reconcile.as_deref())
            .is_some_and(|p| p.op == op)
    }

    /// Mint the one-shot `P14` [`ReconcileCapability`] for the active `ReconcileBarrier`
    /// (`LLP 1229.002` D5.3). Returns `None` if no barrier is active or the capability was
    /// already taken.
    pub fn take_reconcile_capability(&mut self) -> Option<ReconcileCapability> {
        let session_nonce = self as *const Self as usize;
        let pending = self.state.as_mut()?.pending_reconcile.as_deref_mut()?;
        if pending.cap_taken {
            return None;
        }
        pending.cap_taken = true;
        Some(ReconcileCapability {
            session_nonce,
            cap_id: pending.cap_id,
            op: pending.op,
        })
    }

    /// Resolve a held `ReconcileBarrier` strictly via its runner-minted one-shot `P14`
    /// [`ReconcileCapability`] (`LLP 1229.002` D5.3). Refuses wrong-session or stale
    /// capabilities without clearing the barrier.
    pub fn deliver_reconcile(
        &mut self,
        cap: ReconcileCapability,
        verdict: ReconcileVerdict,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let session_nonce = self as *const Self as usize;
        let state = self.state.as_mut().ok_or(ActionError::MissingRouter)?;
        let matches = state
            .pending_reconcile
            .as_deref()
            .is_some_and(|p| p.cap_id == cap.cap_id && p.op == cap.op)
            && cap.session_nonce == session_nonce;
        if !matches {
            return Err(ActionError::Trap(Trap::CollectionRefused {
                reason: "invalid or mismatched reconcile capability".into(),
            }));
        }
        let pending = *state
            .pending_reconcile
            .take()
            .expect("pending_reconcile checked");
        match verdict {
            ReconcileVerdict::Applied => {
                let PendingReconcile {
                    context,
                    intents,
                    persist_writes,
                    ..
                } = pending;
                let fallback_writes = intents.writes.clone();
                let res = self.settle(&context, |_, _| Ok(intents), |_, _| Ok(()));
                match res {
                    Ok(changed) => {
                        if let Some(port) = self
                            .state
                            .as_ref()
                            .and_then(|s| s.collection_port.as_ref())
                            .cloned()
                        {
                            if !persist_writes.is_empty() {
                                port.borrow_mut().apply_post_commit_persist(&persist_writes);
                            }
                        }
                        let mut changed = changed;
                        if let Ok(drained) = self.drain_held_slate_continuations() {
                            changed.extend(drained);
                            changed.sort_unstable();
                            changed.dedup();
                        }
                        Ok(changed)
                    }
                    Err(_) => {
                        // Revalidation disposition (`LLP 1229.002` D5.3): store already committed,
                        // so apply store-aligned confirmed slot writes + post-commit persist writes
                        // while dropping invalidated route/focus/send transitions cleanly.
                        self.set_slots_direct(&fallback_writes);
                        if let Some(port) = self
                            .state
                            .as_ref()
                            .and_then(|s| s.collection_port.as_ref())
                            .cloned()
                        {
                            if !persist_writes.is_empty() {
                                port.borrow_mut().apply_post_commit_persist(&persist_writes);
                            }
                            port.borrow_mut().commit_concluded(false);
                        }
                        let mut changed: Vec<SlotsId> =
                            fallback_writes.into_iter().map(|(s, _)| s).collect();
                        if let Ok(drained) = self.drain_held_slate_continuations() {
                            changed.extend(drained);
                            changed.sort_unstable();
                            changed.dedup();
                        }
                        Ok(changed)
                    }
                }
            }
            ReconcileVerdict::Unapplied { reason } => {
                if let Some(port) = &state.collection_port {
                    let mut p = port.borrow_mut();
                    p.rollback_draws(pending.turn_id);
                    p.commit_concluded(true);
                }
                let _ = self.drain_held_slate_continuations();
                Err(ActionError::Trap(Trap::CollectionRefused { reason }))
            }
        }
    }

    /// Hold an unrelated transport completion losslessly while `ReconcileBarrier` is active
    /// (`LLP 1229.002` D5.3). Returns `true` if held, `false` if the barrier is clear.
    pub fn enqueue_barrier_completion(&mut self, completion: HeldBarrierCompletion) -> bool {
        let Some(state) = self.state.as_mut() else {
            return false;
        };
        if state.pending_reconcile.is_none() {
            return false;
        }
        state.held_barrier_completions.push(completion);
        true
    }

    /// Number of unrelated completions currently queued behind the reconcile barrier.
    pub fn held_barrier_completion_count(&self) -> usize {
        self.state
            .as_ref()
            .map_or(0, |s| s.held_barrier_completions.len())
    }

    /// Drain held completions in FIFO order **only** when BOTH the reconcile barrier is clear
    /// AND `is_visible(entry.owner_frame)` is `true` (`LLP 1229.002` D5.3). Entries belonging
    /// to `HiddenPaused` frames remain held until those frames resume.
    pub fn drain_barrier_completions_for_visible(
        &mut self,
        is_visible: impl Fn(crate::frames::FrameId) -> bool,
    ) -> Result<usize, ActionError> {
        if self.is_reconcile_barrier_active() {
            return Ok(0);
        }
        let queued = {
            let Some(state) = self.state.as_mut() else {
                return Ok(0);
            };
            core::mem::take(&mut state.held_barrier_completions)
        };
        let mut ran = 0usize;
        let mut deferred = Vec::new();
        let mut iter = queued.into_iter();
        while let Some(entry) = iter.next() {
            if !is_visible(entry.owner_frame) {
                deferred.push(entry);
                continue;
            }
            if let Err(err) = self.action(entry.action, &entry.args) {
                // Retain remaining unprocessed entries on error!
                deferred.extend(iter);
                if let Some(state) = self.state.as_mut() {
                    state.held_barrier_completions = deferred;
                }
                return Err(err);
            }
            ran += 1;
        }
        if let Some(state) = self.state.as_mut() {
            state.held_barrier_completions = deferred;
        }
        Ok(ran)
    }
    /// Update the laid-out border-box frames (`[x, y, width, height]`) indexed by element `id`,
    /// used to answer `measure(id)` and `frame(id)` calls during action evaluation.
    pub fn set_geometry_frames(&mut self, frames: BTreeMap<String, [f64; 4]>) {
        if let Some(state) = self.state.as_mut() {
            state.geometry_frames = frames;
        }
    }

    /// Enable account mode (`exactAccount` caching and sealed header handles) on this session.
    #[cfg(not(exact_core_no_std))]
    pub fn enable_accounts(&mut self) -> Option<String> {
        if !DATA {
            return None;
        }
        self.state
            .as_mut()?
            .data
            .as_mut()
            .map(|d| d.enable_accounts())
    }

    /// Return the 32-hex-digit account header seal when account mode is active.
    #[cfg(not(exact_core_no_std))]
    pub fn account_seal(&self) -> Option<&str> {
        if !DATA {
            return None;
        }
        self.state.as_ref()?.data.as_ref()?.account_seal()
    }

    /// Settle explicit root-slot writes and journal lines as one transactional turn.
    pub fn write_slots(
        &mut self,
        writes: Vec<(SlotsId, Value)>,
        journal: Vec<String>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        self.settle(
            &Context::default(),
            |_, _| {
                Ok(ActionIntents {
                    writes,
                    journal,
                    ..Default::default()
                })
            },
            |_, _| Ok(()),
        )
    }

    /// Write port facts that stand through a refused publication rollback: immediate reads
    /// observe the new values and the next settled turn propagates them through the graph.
    pub fn set_slots_direct(&mut self, writes: &[(SlotsId, Value)]) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        for (slot, value) in writes {
            if let Some(existing) = state
                .pending_direct_slots
                .iter_mut()
                .find(|(id, _)| id == slot)
            {
                existing.1 = value.clone();
            } else {
                state.pending_direct_slots.push((*slot, value.clone()));
            }
        }
    }

    /// Append a line to the session's journal buffer.
    pub fn push_log(&mut self, line: String) {
        self.journal.push(line);
    }

    /// All journal lines recorded so far on this session.
    pub fn journal_lines(&self) -> &[String] {
        &self.journal
    }

    /// Read a root slot's committed value by its declared Contract name.
    pub fn slot_by_name(&self, name: &str) -> Option<&Value> {
        let (index, _) = self
            .plan
            .slots
            .iter()
            .enumerate()
            .find(|(_, row)| row.owner.is_none() && self.plan.str(row.name) == name)?;
        self.slot(SlotsId(index as u32))
    }

    /// Read a root derive's committed value by its declared Contract name.
    pub fn derive_by_name(&self, name: &str) -> Option<&Value> {
        let (index, _) = self
            .plan
            .derives
            .iter()
            .enumerate()
            .find(|(_, row)| row.owner.is_none() && self.plan.str(row.name) == name)?;
        self.derive(exact_plan::DerivesId(index as u32))
    }

    /// Read a scalar resource's settled value by its declared Contract name.
    pub fn resource_by_name(&self, name: &str) -> Option<&Value> {
        if !DATA {
            return None;
        }
        let state = self.state.as_ref()?;
        let data = state.data.as_ref()?;
        let (index, _) = self
            .plan
            .resources
            .iter()
            .enumerate()
            .find(|(_, row)| self.plan.str(row.name) == name)?;
        let cell = data.cell(index, exact_core_eval::ResourcePart::Value);
        Some(&state.graph.slots.get(cell)?.value)
    }

    /// Read a scalar resource's settled value (excluding failed or never-loaded resources).
    pub fn resource_settled_value(&self, name: &str) -> Option<&Value> {
        if !DATA {
            return None;
        }
        let state = self.state.as_ref()?;
        let data = state.data.as_ref()?;
        let (index, _) = self
            .plan
            .resources
            .iter()
            .enumerate()
            .find(|(_, row)| self.plan.str(row.name) == name)?;
        let failed = state
            .graph
            .slots
            .get(data.cell(index, exact_core_eval::ResourcePart::Failed))
            .is_some_and(|s| s.value == Value::Bool(true));
        if failed {
            return None;
        }
        let pending = state
            .graph
            .slots
            .get(data.cell(index, exact_core_eval::ResourcePart::Pending))
            .is_some_and(|s| s.value == Value::Bool(true));
        let cell = data.cell(index, exact_core_eval::ResourcePart::Value);
        let value = &state.graph.slots.get(cell)?.value;
        if pending && value == data.stand_in(index) {
            return None;
        }
        Some(value)
    }

    /// Return the encoded `(action_id << 32) | pc` of the last `StoreSlot` that wrote `slot`
    /// during the most recent action invocation.
    pub fn last_write_pc(&self, slot: SlotsId) -> Option<u64> {
        self.state
            .as_ref()?
            .last_write_pcs
            .borrow()
            .iter()
            .rev()
            .find(|(s, _)| *s == slot)
            .map(|(_, pc)| *pc)
    }

    /// Clear recorded action write PCs so non-action turns do not inherit them.
    pub fn clear_last_write_pcs(&self) {
        if let Some(state) = self.state.as_ref() {
            state.last_write_pcs.borrow_mut().clear();
        }
    }

    /// Return `(resource_name, failure_message)` for every resource currently in a failed state.
    pub fn failed_resources(&self) -> Vec<(String, String)> {
        if !DATA {
            return Vec::new();
        }
        let Some(state) = self.state.as_ref() else {
            return Vec::new();
        };
        let Some(data) = state.data.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (index, row) in self.plan.resources.iter().enumerate() {
            let failed_cell = data.cell(index, exact_core_eval::ResourcePart::Failed);
            let is_failed = state
                .graph
                .slots
                .get(failed_cell)
                .is_some_and(|slot| slot.value == Value::Bool(true));
            if !is_failed {
                continue;
            }
            let message = data
                .failure_cell(index)
                .and_then(|cell| state.graph.slots.get(cell))
                .and_then(|slot| match &slot.value {
                    Value::Option(Some(inner)) => match inner.as_ref() {
                        Value::Record(fields) => fields.get(1).and_then(Value::as_str),
                        _ => None,
                    },
                    _ => None,
                })
                .or_else(|| data.failure_message(index))
                .unwrap_or("failed")
                .to_owned();
            out.push((self.plan.str(row.name).to_owned(), message));
        }
        out
    }

    /// Return the authored plan node ID mounted at `slot`, whether static or inside a region.
    pub fn node_site(&self, slot: SlotId) -> Option<exact_plan::NodesId> {
        self.occurrence(slot)
            .map(|(id, _)| exact_plan::NodesId(*id))
            .or_else(|| self.mounted.node(slot))
            .or_else(|| self.core.declaration(slot).map(exact_plan::NodesId))
    }

    /// Evaluate all currently mounted `Canvas` nodes whose declared surface is in `drawers`,
    /// returning `(slot_id, surface_name, arg_names, arg_values)` in document preorder.
    pub fn evaluate_canvas_surfaces(
        &self,
        roots: &[SlotId],
        drawers: &alloc::collections::BTreeSet<String>,
    ) -> Vec<(SlotId, String, Vec<String>, Vec<Value>)> {
        let p = &*self.plan;
        if p.surfaces.is_empty() || drawers.is_empty() {
            return Vec::new();
        }
        let reader = self.core.reader();
        let changes = BTreeMap::new();
        let mut out = Vec::new();
        let mut stack: Vec<SlotId> = roots.iter().copied().rev().collect();
        while let Some(slot) = stack.pop() {
            let (node_id, ctx) = if let Some((id, ctx)) = self.occurrence(slot) {
                (Some(exact_plan::NodesId(*id)), Some(ctx))
            } else {
                (
                    self.mounted
                        .node(slot)
                        .or_else(|| self.core.declaration(slot).map(exact_plan::NodesId)),
                    None,
                )
            };
            if let Some(id) = node_id {
                let row = p.node(id);
                if row.node_type == crate::vocab::NodeType::Canvas as u8 {
                    if let Some(sid) = row.surface {
                        let surface = p.surface(sid);
                        let name = p.str(surface.name);
                        if drawers.contains(name) {
                            let mut names = Vec::with_capacity(surface.args.len as usize);
                            let mut values = Vec::with_capacity(surface.args.len as usize);
                            let mut ok = true;
                            for arg_id in surface.args.iter() {
                                let arg = p.surface_arg(arg_id);
                                names.push(p.str(arg.name).to_owned());
                                let evaluated = if let Some(state) = self.state.as_ref() {
                                    exact_core_eval::lower(p.code(arg.expr)).ok().and_then(
                                        |steps| {
                                            let mut image = Image::<DATA>::new(state, &changes);
                                            if let Some(ctx) = ctx {
                                                image.context = ctx.clone();
                                            }
                                            exact_core_eval::run(&steps, p, &mut image).ok()
                                        },
                                    )
                                } else {
                                    crate::code::Scan::default()
                                        .literal(p.code(arg.expr))
                                        .ok()
                                        .map(|lit| match lit {
                                            crate::code::Value::Bool(b) => Value::Bool(b),
                                            crate::code::Value::Number(n) => Value::Number(n),
                                            crate::code::Value::Str(s) => Value::str(p.str(s)),
                                        })
                                };
                                match evaluated {
                                    Some(val) => values.push(val),
                                    None => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if ok {
                                out.push((slot, name.to_owned(), names, values));
                            }
                        }
                    }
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

    /// Replace only the design/theme publication of the running plan while preserving all
    /// live state, pending work, and mounted node identities. Refuses any structural change.
    pub fn replace_design_plan(
        &mut self,
        plan: crate::PlanRef,
        links: crate::Links,
        roots: &[SlotId],
    ) -> Result<(), String> {
        if self.plan.structure() != plan.structure() {
            return Err("the app structure changed; reload before editing a token".into());
        }
        let stateful = self.state.as_ref().is_some();
        self.plan = plan;
        if SELECT & crate::MOUNTED_STYLE != 0 {
            self.styles = crate::baked::mount_operands(&self.plan, links, stateful);
        }
        let mut mounted_slots: Vec<(SlotId, exact_plan::NodesId, Option<Context<Value>>)> =
            Vec::new();
        {
            let reader = self.core.reader();
            let mut stack: Vec<SlotId> = roots.iter().copied().rev().collect();
            while let Some(slot) = stack.pop() {
                if let Some((id, ctx)) = self.occurrence(slot) {
                    mounted_slots.push((slot, exact_plan::NodesId(*id), Some(ctx.clone())));
                } else if let Some(id) = self.mounted.node(slot) {
                    mounted_slots.push((slot, id, None));
                } else if let Some(id) = self
                    .core
                    .declaration(slot)
                    .filter(|&id| id != crate::lists::VIEW)
                {
                    mounted_slots.push((slot, exact_plan::NodesId(id), None));
                }
                let order = reader.child_order(slot);
                for i in (0..order.len()).rev() {
                    if let Some(child) = order.get(i) {
                        stack.push(child);
                    }
                }
            }
        }
        let p = &*self.plan;
        let lower = links.body;
        let run = links.run;
        let changes = BTreeMap::new();
        let mut updates: Vec<(
            SlotId,
            exact_core::style_ir::StylePropId,
            Option<exact_core::style_ir::StyleOperand>,
        )> = Vec::new();
        let mut dynamic: Vec<(SlotId, Field, Option<Value>)> = Vec::new();
        let mut style_updates: Vec<(usize, Vec<Step>)> = Vec::new();
        for (slot, node_id, ctx) in &mounted_slots {
            let node = p.node(*node_id);
            for b_id in node.bindings.iter() {
                let b = p.binding(b_id);
                if b.kind != exact_plan::BindingKind::Style {
                    continue;
                }
                let Some(rule) =
                    crate::rule_of(&b, links.selected_columns::<SELECT>()).or_else(|| {
                        (p.surface == "terminal")
                            .then(|| crate::terminal::lookup(&crate::binding_name(&b)))
                            .flatten()
                    })
                else {
                    continue;
                };
                if let Ok(lit) = crate::code::Scan::default().literal(p.code(b.expr)) {
                    if let Some(translated) = translate::binding::<SELECT>(p, &b, rule, lit, links)
                    {
                        match translated {
                            translate::Binding::Style(id, v)
                            | translate::Binding::Linked(id, v) => {
                                updates.push((
                                    *slot,
                                    id,
                                    Some(exact_core::style_ir::StyleOperand::Value(v)),
                                ));
                            }
                            translate::Binding::Clear(id) => {
                                updates.push((*slot, id, None));
                            }
                            _ => {}
                        }
                    }
                } else if let (Some(field), Some(eval), Some(state)) =
                    (rule.field(b.written), run, self.state.as_ref())
                {
                    let body = lower(p.code(b.expr))?;
                    let mut image = Image::<DATA>::new(state, &changes);
                    if let Some(ctx) = ctx {
                        image.context = ctx.clone();
                    }
                    let value = match eval(&body, p, &mut image) {
                        Err(e) if e.refused() && field.unsets_on_refusal() => None,
                        v => Some(v.map_err(|e| format!("binding {}: {e:?}", b_id.0))?),
                    };
                    let value = match links.theme {
                        Some(t) => value.map(|v| (t.themed)(p, field, v)),
                        None => value,
                    };
                    dynamic.push((*slot, field, value));
                }
            }
        }
        if let Some(state) = self.state.as_ref() {
            for (idx, binding) in state.graph.bindings.iter().enumerate() {
                let b_id = match binding.target {
                    Destination::Property(_, field, id)
                        if matches!(field, Field::Style(..) | Field::HostStyle(..)) =>
                    {
                        Some(id)
                    }
                    Destination::Style(_, _, _, _, id) => Some(id),
                    _ => None,
                };
                if let Some(id) = b_id {
                    let b = p.binding(id);
                    style_updates.push((idx, lower(p.code(b.expr))?));
                }
            }
        }
        let baked = self.styles.as_ref().and_then(|s| s.values());
        let columns = links.selected_columns::<SELECT>();
        let mounted = &mut self.mounted;
        self.core
            .turn(|turn| {
                turn.with_baked_styles(baked, |turn| {
                    for (slot, prop, val) in updates {
                        turn.set_style_value(slot, prop, val)?;
                    }
                    for (slot, field, val) in dynamic {
                        crate::field::publish::<SELECT>(
                            columns,
                            field,
                            turn,
                            &mut mounted.names,
                            slot,
                            val.as_ref(),
                            None,
                        )?;
                    }
                    Ok(())
                })
            })
            .map_err(|verdict| format!("replace_design_plan refused: {verdict:?}"))?;
        if let Some(state) = self.state.as_mut() {
            state.theme = links.theme;
            for (idx, body) in style_updates {
                if let Some(binding) = state.graph.bindings.get_mut(idx) {
                    binding.body = body;
                }
            }
        }
        Ok(())
    }

    /// Observe whether any visible mounted node evaluates `FailedResource`/`FailureResource`
    /// (for `resource`) or `FailedMutation`/`FailureMutation` (for `mutation`) while failed.
    pub fn failure_read_target(
        &self,
        slots: &[SlotId],
        resource: Option<usize>,
        mutation: Option<usize>,
    ) -> Result<bool, String> {
        let Some(state) = self.state.as_ref() else {
            return Ok(false);
        };
        let p = &*self.plan;
        let is_failed = if let Some(r) = resource {
            DATA && state.data.as_ref().is_some_and(|data| {
                let cell = data.cell(r, exact_core_eval::ResourcePart::Failed);
                state
                    .graph
                    .slots
                    .get(cell)
                    .is_some_and(|s| s.value == Value::Bool(true))
            })
        } else if let Some(m) = mutation {
            DATA && state
                .graph
                .slots
                .get(state.mutation_start + m * 2 + 1)
                .is_some_and(|s| s.value == Value::Bool(true))
        } else {
            false
        };
        if !is_failed {
            return Ok(false);
        }
        let changes = BTreeMap::new();
        let view = exact_plan::PlanView::new(p);
        for &slot in slots {
            let (node_id, ctx) = if let Some((id, ctx)) = self.occurrence(slot) {
                (exact_plan::NodesId(*id), Some(ctx))
            } else if let Some(id) = self
                .mounted
                .node(slot)
                .or_else(|| self.core.declaration(slot).map(exact_plan::NodesId))
            {
                (id, None)
            } else {
                continue;
            };
            let node = p.node(node_id);
            for b_id in node.bindings.iter() {
                let b = p.binding(b_id);
                if b.kind == exact_plan::BindingKind::Prop
                    && b.id == crate::vocab::PropId::TestId as u16
                {
                    continue;
                }
                if eval_reads_failure::<DATA>(p, state, &changes, ctx, b.expr, resource, mutation)?
                {
                    return Ok(true);
                }
            }
            let (mut cur_node, mut cur_arm) = (view.node_parent(node_id), view.node_arm(node_id));
            while cur_node.is_some() || cur_arm.is_some() {
                if let Some(arm_id) = cur_arm {
                    let region_id = p.arm(arm_id).region;
                    let region = p.region(region_id);
                    if eval_reads_failure::<DATA>(
                        p,
                        state,
                        &changes,
                        ctx,
                        region.subject,
                        resource,
                        mutation,
                    )? {
                        return Ok(true);
                    }
                    cur_node = view.region_parent(region_id);
                    cur_arm = view.region_arm(region_id);
                } else if let Some(parent_id) = cur_node {
                    cur_node = view.node_parent(parent_id);
                    cur_arm = view.node_arm(parent_id);
                }
            }
        }
        Ok(false)
    }

    /// Encode this session's canonical future-relevant state for exact-state deduplication.
    /// Returns `(visit_map, ticket_map)` normalizing raw visit IDs and tickets to dense indices.
    pub fn canonical_encode(
        &self,
        roots: &[SlotId],
        options: CanonicalPlanOptions,
        out: &mut Vec<u8>,
        opaque: &mut Vec<&'static str>,
        _boundary_violations: &mut Vec<&'static str>,
        work_items: &mut usize,
    ) -> (BTreeMap<u64, u64>, BTreeMap<u64, u64>) {
        if options.force_opaque_seed {
            opaque.push("Core.seed_opaque");
        }
        out.extend_from_slice(b"EXC1");
        out.extend_from_slice(&self.now_ms.to_bits().to_le_bytes());
        let mut visit_map = BTreeMap::new();
        let mut ticket_map = BTreeMap::new();
        match self.state.as_ref() {
            None => out.push(0),
            Some(state) => {
                out.push(1);
                out.extend_from_slice(&state.settled_ms.to_bits().to_le_bytes());
                let p = &*self.plan;
                let slot_count = p.slots.len();
                out.extend_from_slice(&(slot_count as u64).to_le_bytes());
                if options.quadratic_rescan_seed {
                    for _ in 0..slot_count.max(1) {
                        for _ in 0..slot_count.max(1) {
                            *work_items += 1;
                        }
                    }
                }
                let router_slot = p.router.map(|s| s.0 as usize);
                for i in 0..slot_count {
                    *work_items += 1;
                    if options.omit_first_slot_seed && i == 0 {
                        continue;
                    }
                    if Some(i) == router_slot {
                        continue;
                    }
                    let val = &state.graph.slots[i].value;
                    let bytes = val.to_bytes();
                    out.extend_from_slice(&(i as u32).to_le_bytes());
                    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                    out.extend_from_slice(&bytes);
                }
                if let (Some(routes), Some(r_slot)) = (&state.routes, router_slot) {
                    if let Some(router) = routes.router(&state.graph.slots[r_slot].value) {
                        out.push(1);
                        out.extend_from_slice(&(router.tab.len() as u64).to_le_bytes());
                        out.extend_from_slice(router.tab.as_bytes());
                        if options.include_raw_epoch_seed {
                            out.extend_from_slice(&router.next.to_le_bytes());
                        }
                        out.extend_from_slice(&(router.tabs.len() as u64).to_le_bytes());
                        for tab in &router.tabs {
                            out.extend_from_slice(&(tab.name.len() as u64).to_le_bytes());
                            out.extend_from_slice(tab.name.as_bytes());
                            out.extend_from_slice(&(tab.stack.len() as u64).to_le_bytes());
                            for entry in &tab.stack {
                                let next = visit_map.len() as u64;
                                let mapped = *visit_map.entry(entry.id).or_insert(next);
                                out.extend_from_slice(&mapped.to_le_bytes());
                                out.extend_from_slice(&(entry.url.len() as u64).to_le_bytes());
                                out.extend_from_slice(entry.url.as_bytes());
                                out.extend_from_slice(&(entry.fragment.len() as u64).to_le_bytes());
                                out.extend_from_slice(entry.fragment.as_bytes());
                            }
                        }
                    } else {
                        out.push(0);
                    }
                } else {
                    out.push(0);
                }
                if DATA {
                    if let Some(data) = &state.data {
                        out.push(1);
                        let res_count = p.resources.len();
                        out.extend_from_slice(&(res_count as u64).to_le_bytes());
                        for i in 0..res_count {
                            *work_items += 1;
                            if !options.omit_cached_resources_seed {
                                let v_cell = data.cell(i, exact_core_eval::ResourcePart::Value);
                                let bytes = state.graph.slots[v_cell].value.to_bytes();
                                out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                                out.extend_from_slice(&bytes);
                            }
                            for part in [
                                exact_core_eval::ResourcePart::Pending,
                                exact_core_eval::ResourcePart::Failed,
                                exact_core_eval::ResourcePart::Current,
                            ] {
                                let cell = data.cell(i, part);
                                out.push(u8::from(
                                    state.graph.slots[cell].value == Value::Bool(true),
                                ));
                            }
                        }
                        let mut_count = p.mutations.len();
                        out.extend_from_slice(&(mut_count as u64).to_le_bytes());
                        for i in 0..mut_count {
                            *work_items += 1;
                            let base = state.mutation_start + i * 2;
                            out.push(u8::from(state.graph.slots[base].value == Value::Bool(true)));
                            out.push(u8::from(
                                state.graph.slots[base + 1].value == Value::Bool(true),
                            ));
                        }
                        ticket_map = data.canonical_encode(options.omit_cached_resources_seed, out);
                    } else {
                        out.push(0);
                    }
                } else {
                    out.push(0);
                }
                out.extend_from_slice(&(state.open_modals.len() as u64).to_le_bytes());
                for id in &state.open_modals {
                    out.extend_from_slice(&(id.len() as u64).to_le_bytes());
                    out.extend_from_slice(id.as_bytes());
                }
                out.extend_from_slice(&(state.timers.len() as u64).to_le_bytes());
                for t in &state.timers {
                    out.push(u8::from(t.armed));
                    if t.armed {
                        out.extend_from_slice(&t.next_ms.to_bits().to_le_bytes());
                    }
                }
            }
        }
        let reader = self.core.reader();
        let mut stack: Vec<(usize, SlotId)> = roots.iter().copied().rev().map(|s| (0, s)).collect();
        while let Some((depth, slot)) = stack.pop() {
            *work_items += 1;
            out.extend_from_slice(&(depth as u32).to_le_bytes());
            if let Some(node_id) = self.node_site(slot) {
                out.extend_from_slice(&node_id.0.to_le_bytes());
            } else {
                out.extend_from_slice(&u32::MAX.to_le_bytes());
            }
            if let Some(row) = reader.get(slot) {
                if let Ok(text) = row.text.try_string() {
                    if !text.is_empty() {
                        out.push(1);
                        out.extend_from_slice(&(text.len() as u64).to_le_bytes());
                        out.extend_from_slice(text.as_bytes());
                    } else {
                        out.push(0);
                    }
                } else {
                    out.push(0);
                }
            } else {
                out.push(0);
            }
            let order = reader.child_order(slot);
            for i in (0..order.len()).rev() {
                if let Some(c) = order.get(i) {
                    stack.push((depth + 1, c));
                }
            }
        }
        (visit_map, ticket_map)
    }
}

pub(super) fn eval_geometry(
    frames: &BTreeMap<String, [f64; 4]>,
    op: exact_plan::Stdlib,
    args: &[Value],
    pc: usize,
) -> Result<Value, Trap> {
    if matches!(op, exact_plan::Stdlib::Frame | exact_plan::Stdlib::Measure) {
        let Some(id) = args.first().and_then(Value::as_str) else {
            return Err(Trap::TypeMismatch {
                pc,
                op: Opcode::Call,
            });
        };
        let answer = match frames.get(id) {
            Some(&[x, y, w, h]) => alloc::vec![
                Value::Number(x),
                Value::Number(y),
                Value::Number(w),
                Value::Number(h),
                Value::Bool(false),
                Value::Bool(false),
            ],
            None => alloc::vec![
                Value::Number(0.0),
                Value::Number(0.0),
                Value::Number(0.0),
                Value::Number(0.0),
                Value::Bool(false),
                Value::Bool(true),
            ],
        };
        return Ok(Value::record(answer));
    }
    Err(Trap::MissingCapability {
        pc,
        capability: "geometry",
    })
}

/// Seed options passed through [`Session::canonical_encode`].
#[derive(Clone, Copy, Debug, Default)]
pub struct CanonicalPlanOptions {
    pub include_raw_epoch_seed: bool,
    pub omit_first_slot_seed: bool,
    pub omit_cached_resources_seed: bool,
    pub force_opaque_seed: bool,
    pub quadratic_rescan_seed: bool,
}

struct FailureObserver<'a, S: Scope> {
    plan: &'a Plan,
    inner: &'a mut S,
    resource: Option<usize>,
    mutation: Option<usize>,
    hit: bool,
    depth: u8,
    remaining: u32,
}

impl<S: Scope> Scope for FailureObserver<'_, S> {
    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.inner.routes()
    }
    fn clock(&mut self) -> Option<f64> {
        self.inner.clock()
    }
    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        self.inner.slot(slot, pc)
    }
    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        if self.depth == 64 {
            return Err(Trap::CallDepth { pc });
        }
        let Some(row) = self.plan.derives.get(index as usize) else {
            return Err(Trap::Malformed { pc });
        };
        let Some(next) = self.remaining.checked_sub(1) else {
            return Err(Trap::IterationLimit { pc });
        };
        self.remaining = next;
        let Ok(steps) = exact_core_eval::lower(self.plan.code(row.body)) else {
            return self.inner.derive(index, pc);
        };
        self.depth += 1;
        let evaluated = exact_core_eval::run(&steps, self.plan, self);
        self.depth -= 1;
        let val = evaluated?;
        if !row.unsettled {
            return self.inner.derive(index, pc).or(Ok(val));
        }
        Ok(val)
    }
    fn resource(
        &mut self,
        index: u32,
        part: exact_core_eval::ResourcePart,
        pc: usize,
    ) -> Result<Value, Trap> {
        if self.resource == Some(index as usize)
            && matches!(part, exact_core_eval::ResourcePart::Failed)
        {
            self.hit = true;
        }
        self.inner.resource(index, part, pc)
    }
    fn resource_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        if self.resource == Some(index) {
            self.hit = true;
        }
        self.inner.resource_failure(index, pc)
    }
    fn mutation(&mut self, index: usize, failed: bool, pc: usize) -> Result<Value, Trap> {
        if failed && self.mutation == Some(index) {
            self.hit = true;
        }
        self.inner.mutation(index, failed, pc)
    }
    fn mutation_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        if self.mutation == Some(index) {
            self.hit = true;
        }
        self.inner.mutation_failure(index, pc)
    }
    fn executable(&self, id: u32) -> Option<alloc::rc::Rc<[Step]>> {
        self.inner.executable(id)
    }
    fn cut(&self, region: Option<u32>) -> Option<u16> {
        self.inner.cut(region)
    }
    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.inner.param(index, pc)
    }
    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.inner.index(depth, pc)
    }
    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.inner.bound(depth, pc)
    }
    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.inner.item(depth, pc)
    }
}

fn eval_reads_failure<const DATA: bool>(
    plan: &Plan,
    state: &State,
    changes: &BTreeMap<usize, Value>,
    ctx: Option<&Context<Value>>,
    code: exact_plan::Code,
    resource: Option<usize>,
    mutation: Option<usize>,
) -> Result<bool, String> {
    let Ok(steps) = exact_core_eval::lower(plan.code(code)) else {
        return Ok(false);
    };
    let mut image = Image::<DATA>::new(state, changes);
    if let Some(ctx) = ctx {
        image.context = ctx.clone();
    }
    let mut obs = FailureObserver {
        plan,
        inner: &mut image,
        resource,
        mutation,
        hit: false,
        depth: 0,
        remaining: 65_536,
    };
    match exact_core_eval::run(&steps, plan, &mut obs) {
        Ok(_) => Ok(obs.hit),
        Err(Trap::CallDepth { .. } | Trap::IterationLimit { .. }) => {
            Err("a failure view exceeds the verifier's derive-read bound".into())
        }
        Err(_) => Ok(false),
    }
}
