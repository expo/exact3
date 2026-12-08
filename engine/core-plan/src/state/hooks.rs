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

/// Delivery outcome for a single sealed origin collection edit (`LLP 1228.001` D2.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionEditDelivery {
    /// Durable commit confirmed; publish L1 slot writes and release staged `Send`s once.
    Committed,
    /// Durable commit refused; roll back L1 slot writes, discard `Send`s, and reset draw cursors.
    Refused {
        /// Human-readable refusal reason.
        reason: String,
    },
    /// Uncertain durable outcome; hold L1 slot publication and staged `Send`s until reconciled.
    Reconcile {
        /// Stable operation identifier for [`Session::reconcile_collection_edit`].
        op: u64,
    },
}

/// First-class host port serving [`Opcode::CollectionWrite`] and [`Opcode::CollectionStatus`]
/// on [`Session`] without marked-offset interception (`LLP 1228.001` D2).
pub trait CollectionPort {
    /// Draw 16 deterministic key bytes for an `Add` intent in execution order.
    fn next_add_key(&mut self, turn_id: u64, site_group: u16, draw_order: u16) -> [u8; 16];

    /// Reset any uncommitted `Add` key draws recorded during `turn_id` on trap or refusal.
    fn rollback_draws(&mut self, turn_id: u64);

    /// Read a packed [`Opcode::CollectionStatus`] facet (`(is_write_site:1, facet:3, target_id:12)`).
    fn status(&self, packed: u16) -> Value;

    /// Submit one sealed origin edit (`1..=8` intents on one origin collection) before L1 publish.
    fn submit_edit(
        &mut self,
        turn_id: u64,
        collection: u32,
        intents: &[CollectionWriteIntent],
    ) -> CollectionEditDelivery;

    /// Invoked once per `settle` commit boundary (`refused == true` when rolled back).
    fn commit_concluded(&mut self, refused: bool);
}

/// Staged L1 turn intents held across an uncertain `Reconcile { op }` barrier until resolved.
pub(super) struct PendingReconcile {
    pub(super) op: u64,
    pub(super) turn_id: u64,
    pub(super) context: Context<Value>,
    pub(super) intents: ActionIntents,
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

impl<const DATA: bool, const SELECT: u32> Session<DATA, SELECT> {
    /// Install an optional first-class origin collection port (`LLP 1228.001` D2).
    pub fn set_collection_port(&mut self, port: Option<Rc<RefCell<dyn CollectionPort>>>) {
        if let Some(state) = self.state.as_mut() {
            state.collection_port = port;
        }
    }

    /// Whether an uncertain origin collection edit `op` is currently holding L1 publication.
    pub fn has_pending_reconcile(&self, op: u64) -> bool {
        self.state
            .as_ref()
            .and_then(|s| s.pending_reconcile.as_deref())
            .is_some_and(|p| p.op == op)
    }

    /// Resolve a held `Reconcile { op }` origin collection edit (`LLP 1228.001` D2.3).
    ///
    /// On `Ok(())` (late `Committed`), publishes the held L1 slot writes and releases
    /// staged outbound `Send`s exactly once. On `Err(reason)` (late `Refused`), rolls
    /// back uncommitted `Add` draw cursors, discards held slot writes and `Send`s, and
    /// returns `Err(ActionError::Trap(Trap::CollectionRefused { reason }))`.
    pub fn reconcile_collection_edit(
        &mut self,
        op: u64,
        outcome: Result<(), String>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let state = self.state.as_mut().ok_or(ActionError::MissingRouter)?;
        let matches = state
            .pending_reconcile
            .as_deref()
            .is_some_and(|p| p.op == op);
        if !matches {
            return Err(ActionError::Trap(Trap::CollectionRefused {
                reason: format!("no pending collection reconcile for op {op}"),
            }));
        }
        let pending = *state
            .pending_reconcile
            .take()
            .expect("pending_reconcile checked");
        match outcome {
            Ok(()) => {
                let PendingReconcile {
                    context, intents, ..
                } = pending;
                self.settle(&context, |_, _| Ok(intents), |_, _| Ok(()))
            }
            Err(reason) => {
                if let Some(port) = &state.collection_port {
                    let mut p = port.borrow_mut();
                    p.rollback_draws(pending.turn_id);
                    p.commit_concluded(true);
                }
                Err(ActionError::Trap(Trap::CollectionRefused { reason }))
            }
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
            if let Some(cell) = state.graph.slots.get_mut(slot.0 as usize) {
                cell.value = value.clone();
            }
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
                .unwrap_or("failed")
                .to_owned();
            out.push((self.plan.str(row.name).to_owned(), message));
        }
        out
    }
}
