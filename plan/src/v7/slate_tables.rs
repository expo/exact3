//! Slate v1 optional side-table validators, constants, and lookup helpers
//! (`LLP 1229.005` D2.4).
//!
//! All four tables (`mutation_policies`, `load_settlements`, `persist_keys`,
//! `mount_hooks`) are `"abi": "optional"`, `"scope": "root_global"` with explicit
//! `owner_def: u32`, incurring `0 B` in core-only and non-Slate multi-def PIC plans.

use crate::pic::{build_imports_index, check_code_in_def, DefImportsTable, DefSlices};
use crate::{
    table_id, LoadSettlementsRow, MutationPoliciesRow, MutationsId, Plan, PlanError, ResourcesId,
    SlotsId,
};
use alloc::collections::BTreeSet;
use alloc::vec;

/// Slate send policy: single in-flight, reject concurrent sends (`LLP 1229.002` D1.4).
pub const POLICY_EXCLUSIVE: u8 = 0;
/// Slate send policy: one in-flight plus bounded FIFO/keyed waiting queue (`1..=16`).
pub const POLICY_QUEUE: u8 = 1;
/// Slate send policy: one in-flight plus one coalesced waiting slot (`cap == 0`).
pub const POLICY_LATEST: u8 = 2;
/// Slate send policy: bounded concurrent in-flight sends (`1..=64`).
pub const POLICY_PARALLEL: u8 = 3;

/// Maximum `queue(cap=N)` waiting queue capacity (`LLP 1229.002` D1.4).
pub const MAX_QUEUE_CAP: u8 = 16;
/// Maximum `parallel(cap=N)` concurrent in-flight capacity (`LLP 1229.002` D1.4).
pub const MAX_PARALLEL_CAP: u8 = 64;
/// Maximum static `on mount:` hooks per plan (`LLP 1229.005` D3.3).
pub const MAX_MOUNT_HOOKS: usize = 64;

/// `Opcode::ResourcePhase` operand: load is gated off (`.idle`).
pub const RES_PHASE_IDLE: u8 = 0;
/// `Opcode::ResourcePhase` operand: initial in-flight load with no payload (`.pending`).
pub const RES_PHASE_PENDING: u8 = 1;
/// `Opcode::ResourcePhase` operand: in-flight reload with prior payload (`.refreshing`).
pub const RES_PHASE_REFRESHING: u8 = 2;
/// `Opcode::ResourcePhase` operand: settled success with current payload (`.fresh`).
pub const RES_PHASE_FRESH: u8 = 3;
/// `Opcode::ResourcePhase` operand: settled failure with no payload (`.failed`).
pub const RES_PHASE_FAILED: u8 = 4;
/// `Opcode::ResourcePhase` operand: settled refresh failure keeping prior payload (`.stale`).
pub const RES_PHASE_STALE: u8 = 5;
/// `Opcode::ResourcePhase` operand: `.pending || .refreshing` (`.loading`).
pub const RES_PHASE_LOADING: u8 = 6;
/// `Opcode::ResourcePhase` operand: orthogonal L1 settlement handler fault (`.faulted`).
pub const RES_PHASE_FAULTED: u8 = 7;

/// `Opcode::MutationPhase` operand: no active send and no settled outcome (`.idle`).
pub const MUT_PHASE_IDLE: u8 = 0;
/// `Opcode::MutationPhase` operand: at least one active/waiting/held send (`.pending`).
pub const MUT_PHASE_PENDING: u8 = 1;
/// `Opcode::MutationPhase` operand: last L0 remote outcome succeeded (`.ok`).
pub const MUT_PHASE_OK: u8 = 2;
/// `Opcode::MutationPhase` operand: last L0 remote outcome failed (`.failed`).
pub const MUT_PHASE_FAILED: u8 = 3;
/// `Opcode::MutationPhase` operand: L1 settlement handler faulted (`.faulted`).
pub const MUT_PHASE_FAULTED: u8 = 4;
/// `Opcode::MutationPhase` operand: send admission is currently full (`.at_capacity`).
pub const MUT_PHASE_AT_CAPACITY: u8 = 5;

/// `Opcode::MutationPhaseKeyed` operand: key `k` is in-flight, waiting, or held (`.pending(k)`).
pub const MUT_KEYED_PENDING: u8 = 0;
/// `Opcode::MutationPhaseKeyed` operand: last settled L0 ok key equals `k` (`.ok(k)`).
pub const MUT_KEYED_OK: u8 = 1;
/// `Opcode::MutationPhaseKeyed` operand: admitting key `k` would exceed capacity (`.at_capacity(k)`).
pub const MUT_KEYED_AT_CAPACITY: u8 = 2;

/// `Opcode::StringScalarCompare` operand: Unicode scalar `<`.
pub const STR_CMP_LT: u8 = 0;
/// `Opcode::StringScalarCompare` operand: Unicode scalar `<=`.
pub const STR_CMP_LE: u8 = 1;
/// `Opcode::StringScalarCompare` operand: Unicode scalar `>`.
pub const STR_CMP_GT: u8 = 2;
/// `Opcode::StringScalarCompare` operand: Unicode scalar `>=`.
pub const STR_CMP_GE: u8 = 3;

impl Plan {
    /// Look up the Slate policy row for `(def_id, mutation)` if declared.
    pub fn mutation_policy_for(&self, def_id: u32, m: MutationsId) -> Option<&MutationPoliciesRow> {
        self.mutation_policies
            .iter()
            .find(|r| r.owner_def == def_id && r.mutation == m)
    }

    /// Look up the Slate load settlement row for `(def_id, resource)` if declared.
    pub fn load_settlement_for(&self, def_id: u32, r: ResourcesId) -> Option<&LoadSettlementsRow> {
        self.load_settlements
            .iter()
            .find(|row| row.owner_def == def_id && row.resource == r)
    }

    /// Look up the explicit persistence key for root `slot`, if declared in `persist_keys`.
    pub fn persist_key_for(&self, slot: SlotsId) -> Option<&str> {
        self.persist_keys
            .iter()
            .find(|r| r.owner_def == 0 && r.slot == slot)
            .map(|r| self.str(r.key))
    }

    /// Validate all four Slate optional `owner_def`-scoped side tables (`LLP 1229.005` D2.4).
    pub(crate) fn validate_slate_side_tables_admitted<const ADMITTED: u128>(
        &self,
    ) -> Result<(), PlanError> {
        const fn has<const ADMITTED: u128>(id: u8) -> bool {
            (ADMITTED & (1u128 << id)) != 0
        }
        let check_mp =
            has::<ADMITTED>(table_id::MUTATION_POLICIES) && !self.mutation_policies.is_empty();
        let check_ls =
            has::<ADMITTED>(table_id::LOAD_SETTLEMENTS) && !self.load_settlements.is_empty();
        let check_pk = has::<ADMITTED>(table_id::PERSIST_KEYS) && !self.persist_keys.is_empty();
        let check_mh = has::<ADMITTED>(table_id::MOUNT_HOOKS) && !self.mount_hooks.is_empty();
        if !check_mp && !check_ls && !check_pk && !check_mh {
            return Ok(());
        }

        let def_count = self.def_count();
        let imports = if !self.pic_defs.is_empty() {
            build_imports_index(self)?
        } else {
            vec![DefImportsTable::default()]
        };

        if check_mp {
            let mut seen: BTreeSet<(u32, u32)> = BTreeSet::new();
            for (i, r) in self.mutation_policies.iter().enumerate() {
                let row = i as u32;
                let bad = |field: &'static str| PlanError::BadReference {
                    table: "mutation_policies",
                    row,
                    field,
                };
                if r.owner_def >= def_count {
                    return Err(bad("owner_def"));
                }
                let s = DefSlices::of(self, r.owner_def).ok_or_else(|| bad("owner_def"))?;
                if (r.mutation.0 as usize) >= DefSlices::len(s.mutations) {
                    return Err(bad("mutation"));
                }
                if !seen.insert((r.owner_def, r.mutation.0)) {
                    return Err(bad("mutation"));
                }
                let mut_row = &self.mutations[s.mutations.0 + r.mutation.0 as usize];
                if mut_row.then.is_some() {
                    return Err(bad("mutation"));
                }
                match r.policy {
                    POLICY_EXCLUSIVE | POLICY_LATEST => {
                        if r.cap != 0 {
                            return Err(bad("cap"));
                        }
                        if r.key.offset != 0 || r.key.len != 0 {
                            return Err(bad("key"));
                        }
                    }
                    POLICY_QUEUE => {
                        if !(1..=MAX_QUEUE_CAP).contains(&r.cap) {
                            return Err(bad("cap"));
                        }
                        if r.key.len > 0 {
                            let pool_len = DefSlices::len(s.code) as u64;
                            if (r.key.offset as u64) + (r.key.len as u64) > pool_len {
                                return Err(bad("key"));
                            }
                            check_code_in_def(
                                self,
                                r.owner_def,
                                &s,
                                &imports[r.owner_def as usize],
                                r.key,
                            )
                            .map_err(|e| e.at("mutation_policies", row, "key"))?;
                        } else if r.key.offset != 0 {
                            return Err(bad("key"));
                        }
                    }
                    POLICY_PARALLEL => {
                        if !(1..=MAX_PARALLEL_CAP).contains(&r.cap) {
                            return Err(bad("cap"));
                        }
                        if r.key.offset != 0 || r.key.len != 0 {
                            return Err(bad("key"));
                        }
                    }
                    _ => return Err(bad("policy")),
                }
                let n_actions = DefSlices::len(s.actions);
                if let Some(a) = r.on_ok {
                    if (a.0 as usize) >= n_actions {
                        return Err(bad("on_ok"));
                    }
                }
                if let Some(a) = r.on_err {
                    if (a.0 as usize) >= n_actions {
                        return Err(bad("on_err"));
                    }
                }
                if let Some(a) = r.on_settled {
                    if (a.0 as usize) >= n_actions {
                        return Err(bad("on_settled"));
                    }
                }
            }
        }

        if check_ls {
            let mut seen: BTreeSet<(u32, u32)> = BTreeSet::new();
            for (i, r) in self.load_settlements.iter().enumerate() {
                let row = i as u32;
                let bad = |field: &'static str| PlanError::BadReference {
                    table: "load_settlements",
                    row,
                    field,
                };
                if r.owner_def >= def_count {
                    return Err(bad("owner_def"));
                }
                let s = DefSlices::of(self, r.owner_def).ok_or_else(|| bad("owner_def"))?;
                if (r.resource.0 as usize) >= DefSlices::len(s.resources) {
                    return Err(bad("resource"));
                }
                if !seen.insert((r.owner_def, r.resource.0)) {
                    return Err(bad("resource"));
                }
                let n_actions = DefSlices::len(s.actions);
                if let Some(a) = r.on_ok {
                    if (a.0 as usize) >= n_actions {
                        return Err(bad("on_ok"));
                    }
                }
                if let Some(a) = r.on_err {
                    if (a.0 as usize) >= n_actions {
                        return Err(bad("on_err"));
                    }
                }
                if let Some(a) = r.on_settled {
                    if (a.0 as usize) >= n_actions {
                        return Err(bad("on_settled"));
                    }
                }
            }
        }

        if check_pk {
            let root_s = DefSlices::of(self, 0).expect("root slice");
            let n_root_slots = DefSlices::len(root_s.slots);
            let mut seen_slots: BTreeSet<u32> = BTreeSet::new();
            let mut seen_keys: BTreeSet<&str> = BTreeSet::new();
            for (i, r) in self.persist_keys.iter().enumerate() {
                let row = i as u32;
                let bad = |field: &'static str| PlanError::BadReference {
                    table: "persist_keys",
                    row,
                    field,
                };
                if r.owner_def != 0 {
                    return Err(bad("owner_def"));
                }
                if (r.slot.0 as usize) >= n_root_slots {
                    return Err(bad("slot"));
                }
                if !self.slots[root_s.slots.0 + r.slot.0 as usize].persist {
                    return Err(bad("slot"));
                }
                if !seen_slots.insert(r.slot.0) {
                    return Err(bad("slot"));
                }
                if (r.key.0 as usize) >= self.strings.len() {
                    return Err(bad("key"));
                }
                let key = self.str(r.key);
                if key.is_empty() || !seen_keys.insert(key) {
                    return Err(bad("key"));
                }
            }
        }

        if check_mh {
            if self.mount_hooks.len() > MAX_MOUNT_HOOKS {
                return Err(PlanError::BadReference {
                    table: "mount_hooks",
                    row: MAX_MOUNT_HOOKS as u32,
                    field: "action",
                });
            }
            for (i, r) in self.mount_hooks.iter().enumerate() {
                let row = i as u32;
                let bad = |field: &'static str| PlanError::BadReference {
                    table: "mount_hooks",
                    row,
                    field,
                };
                if r.owner_def >= def_count {
                    return Err(bad("owner_def"));
                }
                let s = DefSlices::of(self, r.owner_def).ok_or_else(|| bad("owner_def"))?;
                if let Some(arm) = r.owner {
                    if (arm.0 as usize) >= DefSlices::len(s.arms) {
                        return Err(bad("owner"));
                    }
                }
                if (r.action.0 as usize) >= DefSlices::len(s.actions) {
                    return Err(bad("action"));
                }
            }
        }

        Ok(())
    }
}
