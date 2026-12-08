//! `#![no_std]` structural, effect, stack/locals, callback-purity, and SCNF
//! verifier generated from `plan/tables/format.json` (`LLP 1228.000` D2 / D3.2, `LLP 1229.003` D2).
//!
//! Mode-1 / baked products (including `apps/hello`) verify at build time and
//! construct [`aot_link::from_build_verified_aot`] without linking this verifier on
//! device (`0 B` in `apps/hello.so`). Mode-2 OTA products call
//! [`VerifiedPlan::verify`] on every downloaded plan before activation.

use crate::bytes::Reader;
use crate::pic::{build_imports_index, DefImportsTable, DefSlices};
use crate::scnf::{check_scnf_bytes_with, ScnfError};
use crate::{
    BodyKind, CodeError, CodeSite, DeriveKind, EnvKey, ImportKind, LocalsEffect, Opcode, Operand,
    Plan, PlanError, ResultArity, StackEffect, Stdlib, TypeKind,
};
use alloc::{collections::BTreeMap, vec, vec::Vec};

/// SCNF enforcement mode during the Format-7 cutover (`LLP 1228.000` D2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyMode {
    /// Strict Mode-2 / Slate verification: every body must pass prefix-preserving SCNF.
    Strict,
    /// Cutover mode permitting legacy non-SCNF bodies while still recording `is_scnf`.
    LegacyScnfExempt,
}

/// Derived static summary for one verified `CodeSite` (never stored on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodySummary {
    /// Whether the body contains any `LoadSlot` instruction.
    pub reads_slots: bool,
    /// Whether the body contains any operation that can trap at runtime.
    pub may_trap: bool,
    /// Whether the body contains any `Send` instruction.
    pub has_send: bool,
    /// Whether the body is a single literal or direct load (`sdui/server` fast path).
    pub is_trivial_literal_or_load: bool,
    /// Whether the body passes strict prefix-preserving SCNF (`plan::scnf`).
    pub is_scnf: bool,
    /// Maximum operand stack height observed on any reachable instruction.
    pub max_stack: u16,
    /// Maximum lexical locals depth observed on any reachable instruction.
    pub max_locals: u16,
}

/// One verified reference site paired with its derived [`BodySummary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedSite {
    /// Reference site in the plan.
    pub site: CodeSite,
    /// Derived summary computed at verification time.
    pub summary: BodySummary,
}

/// A [`Plan`] that has passed structural, effect, stack/locals, and callback verification.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedPlan {
    plan: Plan,
    sites: Vec<VerifiedSite>,
}

/// Why a plan failed `plan::verify` (`LLP 1228.000` D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    /// Underlying bytecode framing / bounds error.
    Code {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Framing error detail.
        error: CodeError,
    },
    /// Opcode is forbidden in this `CodeSite`'s [`BodyKind`].
    DisallowedOpcode {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset within the body.
        pc: usize,
        /// Offending opcode.
        op: Opcode,
        /// Required body kind declared by the column.
        kind: BodyKind,
    },
    /// Turn effect opcode appeared inside a `Map`/`Filter` callback body.
    EffectInCallback {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset within the body.
        pc: usize,
        /// Offending opcode.
        op: Opcode,
    },
    /// `Return` appeared inside a `Map`/`Filter` callback body.
    ReturnInCallback {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset within the body.
        pc: usize,
    },
    /// `slots[slot].init` read `LoadSlot(read)` with `read >= slot`.
    InitForwardSlot {
        /// Initializer slot index.
        slot: u32,
        /// Disallowed target slot index (`>= slot`).
        read: u32,
        /// Byte offset within the body.
        pc: usize,
    },
    /// `LoadParam(index)` exceeded the site's declared parameter arity.
    BadParamIndex {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset within the body.
        pc: usize,
        /// Operand parameter index.
        index: u32,
        /// Site parameter count.
        arity: u32,
    },
    /// `StoreSlot` or `Send` targeted a slot absent from the action's `writes` range.
    UndeclaredWrite {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset within the body.
        pc: usize,
        /// Slot index not in `actions[row].writes`.
        slot: u32,
    },
    /// `Record(ty)` referenced a non-Record type.
    NonRecordType {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset within the body.
        pc: usize,
        /// Referenced type id.
        ty: u32,
    },
    /// Operand stack had fewer values than required.
    StackUnderflow {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset within the body.
        pc: usize,
        /// Needed items.
        needed: usize,
        /// Available items.
        available: usize,
    },
    /// Two CFG edges reached the same PC with different `(stack, locals)` depths.
    JoinMismatch {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Target byte offset.
        pc: usize,
        /// Expected `(stack, locals)`.
        expected: (usize, usize),
        /// Incoming `(stack, locals)`.
        actual: (usize, usize),
    },
    /// `LoadLocal(index)` read at or past the current locals depth.
    BadLocal {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset within the body.
        pc: usize,
        /// Local index operand.
        index: u32,
        /// Current locals depth.
        depth: usize,
    },
    /// `DropLocal` attempted to drop below the active frame base.
    LocalsUnderflow {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset within the body.
        pc: usize,
    },
    /// Callback body exited without `(stack == 1, locals == base + 2)`.
    CallbackExit {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// End byte offset of the callback.
        pc: usize,
    },
    /// `Return` exited with non-zero lexical locals.
    UnbalancedLocalsAtReturn {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset of `Return`.
        pc: usize,
        /// Remaining locals depth.
        depth: usize,
    },
    /// `Return` exited with wrong operand stack depth for `ResultArity`.
    ReturnStack {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset of `Return`.
        pc: usize,
        /// Expected arity.
        expected: ResultArity,
        /// Actual stack depth.
        actual: usize,
    },
    /// Body violated strict prefix-preserving SCNF under [`VerifyMode::Strict`].
    NonScnf {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Underlying SCNF error.
        error: ScnfError,
    },
    /// First-class Format-7 `collections` or `collection_writes` row failed structural checks.
    BadCollection {
        /// Row index in `collections` or `collection_writes`.
        index: u32,
        /// Human-readable reason.
        reason: &'static str,
    },
    /// `CollectionWrite(site)` referenced an out-of-range site or a `Served` collection.
    BadCollectionWrite {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset.
        pc: usize,
        /// Write site operand.
        site: u16,
    },
    /// `CollectionStatus(packed)` referenced an invalid facet or out-of-range target.
    BadCollectionStatus {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset.
        pc: usize,
        /// Packed status operand.
        packed: u16,
    },
    /// PIC def-local structural, DAG, isolation, or import verification failure (`LLP 1228.002` D1).
    Pic(PlanError),
    /// `Emit` executed with non-empty operand stack after popping its arguments (`LLP 1229.003` D3.2).
    EmitNotStatementBoundary {
        /// Owning table name.
        table: &'static str,
        /// Owning row index.
        row: u32,
        /// Owning field name.
        field: &'static str,
        /// Byte offset.
        pc: usize,
        /// Remaining stack height after popping event arguments.
        stack: usize,
    },
    /// Cyclic `(def, slot / derive / context_default)` initialization dependency (`LLP 1229.003` D3.3).
    InitCycle {
        /// Definition id where the cycle occurs.
        def_id: u32,
        /// Node kind (`"slot"` or `"derive"`).
        node_kind: &'static str,
        /// Def-local row index.
        index: u32,
    },
    /// Slot initializer transitively read a `DeriveKind::SlotParam` binder (`LLP 1229.003` D3.3).
    InitReadsSlotParam {
        /// Definition id.
        def_id: u32,
        /// Initializing slot index.
        slot: u32,
        /// Disallowed slot-parameter derive index.
        derive: u32,
        /// Byte offset.
        pc: usize,
    },
}

/// Build-link-only constructor module for baked AOT plans (`LLP 1229.003` D2.1).
///
/// Obeys `#![forbid(unsafe_code)]`; a blocking gate test refuses any caller outside
/// generated product `Links` and `engine/core-plan/src/codec.rs`'s AOT boot link.
pub mod aot_link {
    use super::VerifiedPlan;
    use crate::Plan;
    use alloc::vec::Vec;

    /// Wrap a build-time-verified AOT plan without linking the on-device bytecode
    /// verifier (`0 B` of `plan::verify` in `apps/hello`). NEVER call on OTA plans!
    #[inline]
    pub const fn from_build_verified_aot(plan: Plan) -> VerifiedPlan {
        VerifiedPlan {
            plan,
            sites: Vec::new(),
        }
    }
}

impl VerifiedPlan {
    /// Run full generated-contract verification over every `CodeSite` in `plan`
    /// (both root-only and Format-7 PIC plans, `LLP 1229.003` D2.2).
    pub fn verify(plan: Plan, mode: VerifyMode) -> Result<Self, VerifyError> {
        let imports = if !plan.pic_defs.is_empty() {
            crate::pic::validate_pic_admitted::<{ crate::table_id::ALL_MASK }, true>(&plan)
                .map_err(VerifyError::Pic)?;
            build_imports_index(&plan).map_err(VerifyError::Pic)?
        } else {
            plan.validate_slate_side_tables_admitted::<{ crate::table_id::ALL_MASK }>()
                .map_err(VerifyError::Pic)?;
            vec![DefImportsTable::default()]
        };
        crate::collection_v7::validate_collections(&plan)?;
        verify_init_dag(&plan)?;

        let mut sites = Vec::new();
        let mut cache: BTreeMap<SiteKey, BodySummary> = BTreeMap::new();
        let mut first_err: Option<VerifyError> = None;

        for def_id in 0..plan.def_count() {
            let Some(s) = DefSlices::of(&plan, def_id) else {
                continue;
            };
            let imp = &imports[def_id as usize];
            plan.each_code_site_in_def(def_id, &s, &mut |site| {
                if first_err.is_some() {
                    return;
                }
                let key = SiteKey::from_def(def_id, site);
                let summary = if let Some(&cached) = cache.get(&key) {
                    cached
                } else {
                    match verify_site_in_def(&plan, def_id, &s, imp, site, mode) {
                        Ok(summary) => {
                            cache.insert(key, summary);
                            summary
                        }
                        Err(err) => {
                            first_err = Some(err);
                            return;
                        }
                    }
                };
                sites.push(VerifiedSite { site, summary });
            });
            if let Some(err) = first_err {
                return Err(err);
            }
        }
        Ok(Self { plan, sites })
    }

    /// Borrow the verified plan.
    #[inline]
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Consume the wrapper and return the verified plan.
    #[inline]
    pub fn into_plan(self) -> Plan {
        self.plan
    }

    /// Derived per-site summaries computed during [`VerifiedPlan::verify`]
    /// (empty for [`aot_link::from_build_verified_aot`]).
    #[inline]
    pub fn sites(&self) -> &[VerifiedSite] {
        &self.sites
    }
}

/// Deduplication key preserving full def + reference-site context (never raw `Code` alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SiteKey {
    def_id: u32,
    offset: u32,
    len: u32,
    kind: BodyKind,
    param_arity: u32,
    result_arity: ResultArity,
    owner_slot: Option<u32>,
    writes: Option<(u32, u32)>,
}

impl SiteKey {
    fn from_def(def_id: u32, site: CodeSite) -> Self {
        Self {
            def_id,
            offset: site.code.offset,
            len: site.code.len,
            kind: site.kind,
            param_arity: site.param_arity,
            result_arity: site.result_arity,
            owner_slot: site.owner_slot,
            writes: site.writes.map(|w| (w.start, w.len)),
        }
    }
}

#[derive(Clone, Copy)]
struct DecodedInstr {
    pc: usize,
    op: Opcode,
    args: [u32; 3],
}

#[derive(Clone, Copy)]
struct CallbackFrame {
    end_idx: usize,
    caller_stack: usize,
    base_locals: usize,
    exit_state: Option<(usize, usize)>,
}

/// Verify a single root `CodeSite` against `plan` and `mode`.
pub fn verify_site(
    plan: &Plan,
    site: CodeSite,
    mode: VerifyMode,
) -> Result<BodySummary, VerifyError> {
    let s = DefSlices::of(plan, 0).ok_or_else(|| VerifyError::Code {
        table: site.table,
        row: site.row,
        field: site.field,
        error: CodeError::Empty,
    })?;
    let empty_imp = DefImportsTable::default();
    verify_site_in_def(plan, 0, &s, &empty_imp, site, mode)
}

/// Unified def-aware Pass-2 bytecode verifier covering both root (`def_id == 0`)
/// and PIC (`def_id >= 1`) definitions (`LLP 1229.003` D2.2).
pub fn verify_site_in_def(
    plan: &Plan,
    def_id: u32,
    s: &DefSlices,
    imp: &DefImportsTable,
    site: CodeSite,
    mode: VerifyMode,
) -> Result<BodySummary, VerifyError> {
    let code_err = |error: CodeError| VerifyError::Code {
        table: site.table,
        row: site.row,
        field: site.field,
        error,
    };
    let pool = &plan.code[s.code.0..s.code.1];
    let start = site.code.offset as usize;
    let end = start
        .checked_add(site.code.len as usize)
        .filter(|&e| e <= pool.len())
        .ok_or_else(|| code_err(CodeError::Truncated { pc: 0 }))?;
    let bytes = &pool[start..end];
    if bytes.is_empty() {
        return Err(code_err(CodeError::Empty));
    }

    let root_slots_len = plan
        .pic_defs
        .first()
        .map_or(plan.slots.len(), |d| d.slots_end as usize);

    // Pass 1: decode instructions, validate framing + def-local/import operand bounds,
    // and record instruction boundaries (NEVER pushing `bytes.len()`, closing past-Return jumps).
    let mut r = Reader::new(bytes);
    let mut instrs = Vec::new();
    let mut pcs = Vec::new();
    while !r.is_empty() {
        let pc = r.position();
        pcs.push(pc);
        let b = r.u8().map_err(|_| code_err(CodeError::Truncated { pc }))?;
        let op = Opcode::from_wire(b)
            .ok_or_else(|| code_err(CodeError::UnknownOpcode { pc, byte: b }))?;
        let mut args = [0u32; 3];
        for (slot, operand) in op.operands().iter().enumerate() {
            match operand {
                Operand::U8 => {
                    let v = r.u8().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    if let Some((name, max)) = match op {
                        Opcode::FloatToInt => Some(("FloatToIntMode", 2)),
                        Opcode::ResourcePhase => Some(("ResourcePhase", 7)),
                        Opcode::MutationPhase => Some(("MutationPhase", 5)),
                        Opcode::MutationPhaseKeyed => Some(("MutationPhaseKeyed", 2)),
                        Opcode::StringScalarCompare => Some(("StringScalarCompare", 3)),
                        _ => None,
                    } {
                        if v > max {
                            return Err(code_err(CodeError::BadEnum { pc, name, value: v }));
                        }
                    }
                    args[slot] = u32::from(v);
                }
                Operand::U16 => {
                    let v = r.u16().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    if op == Opcode::CollectionWrite
                        && (v as usize) >= DefSlices::len(s.collection_writes)
                    {
                        return Err(code_err(CodeError::BadIndex {
                            pc,
                            table: "collection_writes",
                            index: u32::from(v),
                        }));
                    }
                    if op == Opcode::Emit {
                        let events_cap = plan
                            .pic_defs
                            .get(def_id as usize)
                            .map_or(DefSlices::len(s.actions) as u32, |d| d.events_end);
                        if u32::from(v) >= events_cap {
                            return Err(code_err(CodeError::BadIndex {
                                pc,
                                table: "actions",
                                index: u32::from(v),
                            }));
                        }
                    }
                    args[slot] = u32::from(v);
                }
                Operand::U32 => {
                    let v = r.u32().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    if matches!(op, Opcode::LoadSessionSlot | Opcode::StoreSessionSlot) {
                        let cap = if def_id == 0 {
                            root_slots_len
                        } else {
                            imp.count(ImportKind::SessionSlot)
                        };
                        if (v as usize) >= cap {
                            return Err(code_err(CodeError::BadIndex {
                                pc,
                                table: "slots",
                                index: v,
                            }));
                        }
                    }
                    args[slot] = v;
                }
                Operand::F64 => {
                    let v = r.f64().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    if !v.is_finite() {
                        return Err(code_err(CodeError::NonFinite { pc }));
                    }
                    if op == Opcode::Int
                        && (crate::numeric::trunc_f64(v) != v
                            || v < crate::numeric::I53_MIN as f64
                            || v > crate::numeric::I53_MAX as f64)
                    {
                        return Err(code_err(CodeError::NonFinite { pc }));
                    }
                }
                Operand::Str => {
                    let v = r.u32().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    let cap = if def_id == 0 {
                        plan.strings.len()
                    } else {
                        imp.count(ImportKind::Str)
                    };
                    if (v as usize) >= cap {
                        return Err(code_err(CodeError::BadIndex {
                            pc,
                            table: "strings",
                            index: v,
                        }));
                    }
                    args[slot] = v;
                }
                Operand::Enum(name) => {
                    let v = r.u8().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    let ok = match *name {
                        "Stdlib" => Stdlib::from_wire(v).is_some(),
                        "EnvKey" => EnvKey::from_wire(v).is_some(),
                        _ => false,
                    };
                    if !ok {
                        return Err(code_err(CodeError::BadEnum { pc, name, value: v }));
                    }
                    args[slot] = u32::from(v);
                }
                Operand::Idx(table) => {
                    let v = r.u32().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    let cap = match *table {
                        "slots" => DefSlices::len(s.slots),
                        "derives" => DefSlices::len(s.derives),
                        "resources" => DefSlices::len(s.resources),
                        "mutations" => DefSlices::len(s.mutations),
                        "types" => {
                            if def_id == 0 {
                                plan.types.len()
                            } else {
                                imp.count(ImportKind::Type)
                            }
                        }
                        _ => 0,
                    };
                    if (v as usize) >= cap {
                        return Err(code_err(CodeError::BadIndex {
                            pc,
                            table,
                            index: v,
                        }));
                    }
                    args[slot] = v;
                }
            }
        }
        instrs.push(DecodedInstr { pc, op, args });
    }
    if instrs.last().map(|i| i.op) != Some(Opcode::Return) {
        return Err(code_err(CodeError::NoReturn));
    }

    let resolve_target = |pc: usize, target: u32| -> Result<usize, VerifyError> {
        let t = target as usize;
        if t <= pc {
            return Err(code_err(CodeError::BadJump { pc, target }));
        }
        pcs.binary_search(&t)
            .map_err(|_| code_err(CodeError::BadJump { pc, target }))
    };

    let resolve_type_idx = |local_ty: u32| -> Option<usize> {
        if def_id == 0 {
            Some(local_ty as usize)
        } else {
            imp.resolve(plan, ImportKind::Type, local_ty)
                .map(|g| g as usize)
        }
    };

    // Pass 2: single forward abstract-interpretation pass over stack, locals, effects, and callbacks.
    let mut states: Vec<Option<(usize, usize)>> = vec![None; instrs.len()];
    states[0] = Some((0, 0));
    let mut cbs: Vec<CallbackFrame> = Vec::new();
    let mut fallthrough: Option<(usize, usize)> = None;
    let mut reads_slots = false;
    let mut may_trap = false;
    let mut has_send = false;
    let mut max_stack = 0usize;
    let mut max_locals = 0usize;

    let merge_slot = |slot: &mut Option<(usize, usize)>,
                      incoming: (usize, usize),
                      target_pc: usize|
     -> Result<(), VerifyError> {
        match *slot {
            None => {
                *slot = Some(incoming);
                Ok(())
            }
            Some(expected) if expected == incoming => Ok(()),
            Some(expected) => Err(VerifyError::JoinMismatch {
                table: site.table,
                row: site.row,
                field: site.field,
                pc: target_pc,
                expected,
                actual: incoming,
            }),
        }
    };

    for (idx, ins) in instrs.iter().enumerate() {
        while cbs.last().is_some_and(|c| c.end_idx == idx) {
            let mut cb = cbs.pop().unwrap();
            if let Some(ft) = fallthrough.take() {
                merge_slot(&mut cb.exit_state, ft, ins.pc)?;
            }
            if cb.exit_state != Some((1, cb.base_locals + 2)) {
                return Err(VerifyError::CallbackExit {
                    table: site.table,
                    row: site.row,
                    field: site.field,
                    pc: ins.pc,
                });
            }
            fallthrough = Some((cb.caller_stack + 1, cb.base_locals));
        }
        if let Some(ft) = fallthrough.take() {
            merge_slot(&mut states[idx], ft, ins.pc)?;
        }
        let Some((mut stack, mut locals)) = states[idx] else {
            continue;
        };
        max_stack = max_stack.max(stack);
        max_locals = max_locals.max(locals);

        let op = ins.op;
        if (op.allowed_kinds() & site.kind.bit()) == 0 {
            return Err(VerifyError::DisallowedOpcode {
                table: site.table,
                row: site.row,
                field: site.field,
                pc: ins.pc,
                op,
                kind: site.kind,
            });
        }
        if !cbs.is_empty() {
            if op == Opcode::Return {
                return Err(VerifyError::ReturnInCallback {
                    table: site.table,
                    row: site.row,
                    field: site.field,
                    pc: ins.pc,
                });
            }
            if op.allowed_kinds() == BodyKind::Turn.bit() {
                return Err(VerifyError::EffectInCallback {
                    table: site.table,
                    row: site.row,
                    field: site.field,
                    pc: ins.pc,
                    op,
                });
            }
        }

        // Semantic operand checks.
        match op {
            Opcode::LoadSlot => {
                reads_slots = true;
                if site.kind == BodyKind::Init {
                    if let Some(self_slot) = site.owner_slot {
                        if ins.args[0] >= self_slot {
                            return Err(VerifyError::InitForwardSlot {
                                slot: self_slot,
                                read: ins.args[0],
                                pc: ins.pc,
                            });
                        }
                    }
                }
            }
            Opcode::LoadSessionSlot => {
                reads_slots = true;
            }
            Opcode::LoadParam => {
                if ins.args[0] >= site.param_arity {
                    return Err(VerifyError::BadParamIndex {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc: ins.pc,
                        index: ins.args[0],
                        arity: site.param_arity,
                    });
                }
            }
            Opcode::StoreSlot => {
                may_trap = true;
                check_writable_in_def(plan, s, site, ins.pc, ins.args[0])?;
            }
            Opcode::StoreSessionSlot => {
                may_trap = true;
            }
            Opcode::Emit => {
                may_trap = true;
            }
            Opcode::Send => {
                has_send = true;
                may_trap = true;
                let local_slot = plan.mutations[s.mutations.0 + ins.args[0] as usize].slot.0;
                check_writable_in_def(plan, s, site, ins.pc, local_slot)?;
            }
            Opcode::Command
            | Opcode::Div
            | Opcode::Rem
            | Opcode::I53Add
            | Opcode::I53Sub
            | Opcode::I53Mul
            | Opcode::I53Div
            | Opcode::I53Rem
            | Opcode::FloatToInt
            | Opcode::Unwrap
            | Opcode::Field
            | Opcode::Call
            | Opcode::LoadResource
            | Opcode::LoadDerive
            | Opcode::LoadItem
            | Opcode::LoadIndex
            | Opcode::LoadBound
            | Opcode::Map
            | Opcode::Filter => {
                may_trap = true;
            }
            Opcode::LoadLocal | Opcode::StoreLocal => {
                if op == Opcode::StoreLocal {
                    may_trap = true;
                }
                if (ins.args[0] as usize) >= locals {
                    return Err(VerifyError::BadLocal {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc: ins.pc,
                        index: ins.args[0],
                        depth: locals,
                    });
                }
            }
            Opcode::AbortTurn => {
                may_trap = true;
            }
            Opcode::CollectionWrite => {
                may_trap = true;
                let cw = &plan.collection_writes[s.collection_writes.0 + ins.args[0] as usize];
                let col_global = if def_id == 0 {
                    Some(cw.collection.0)
                } else {
                    imp.resolve(plan, ImportKind::Collection, cw.collection.0)
                };
                let ok = col_global.is_some_and(|cid| {
                    plan.collections
                        .get(cid as usize)
                        .is_some_and(|c| c.authority == crate::CollectionAuthority::Origin)
                });
                if !ok {
                    return Err(VerifyError::BadCollectionWrite {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc: ins.pc,
                        site: ins.args[0] as u16,
                    });
                }
            }
            Opcode::CollectionStatus => {
                let packed = ins.args[0] as u16;
                if !crate::collection_v7::check_status_operand_in_def(plan, def_id, s, imp, packed)
                {
                    return Err(VerifyError::BadCollectionStatus {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc: ins.pc,
                        packed,
                    });
                }
            }
            _ => {}
        }

        let need_stack = |avail: usize, needed: usize| -> Result<(), VerifyError> {
            if avail < needed {
                Err(VerifyError::StackUnderflow {
                    table: site.table,
                    row: site.row,
                    field: site.field,
                    pc: ins.pc,
                    needed,
                    available: avail,
                })
            } else {
                Ok(())
            }
        };

        // Stack transfer from format.json metadata.
        match op.stack_effect() {
            StackEffect::Fixed { pop, push } => {
                let pop = usize::from(pop);
                need_stack(stack, pop)?;
                stack = stack - pop + usize::from(push);
            }
            StackEffect::JumpIfNonePeek => {
                need_stack(stack, 1)?;
            }
            StackEffect::RecordFields => {
                let global_ty = resolve_type_idx(ins.args[0]).ok_or_else(|| {
                    code_err(CodeError::BadIndex {
                        pc: ins.pc,
                        table: "types",
                        index: ins.args[0],
                    })
                })?;
                let ty = &plan.types[global_ty];
                if ty.kind != TypeKind::Record {
                    return Err(VerifyError::NonRecordType {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc: ins.pc,
                        ty: ins.args[0],
                    });
                }
                let n = ty.fields.len as usize;
                need_stack(stack, n)?;
                stack = stack - n + 1;
            }
            StackEffect::ListItems => {
                let n = ins.args[0] as usize;
                need_stack(stack, n)?;
                stack = stack - n + 1;
            }
            StackEffect::NativeProps => {
                let n = (ins.args[0] as usize)
                    .checked_mul(2)
                    .ok_or_else(|| code_err(CodeError::Truncated { pc: ins.pc }))?;
                need_stack(stack, n)?;
                stack = stack - n + 1;
            }
            StackEffect::CallArity => {
                let f = Stdlib::from_wire(ins.args[0] as u8).expect("validated stdlib");
                let n = f.arity();
                need_stack(stack, n)?;
                stack = stack - n + 1;
            }
            StackEffect::Op1Pop0 => {
                let n = ins.args[1] as usize;
                need_stack(stack, n)?;
                stack -= n;
                if op == Opcode::Emit && stack != 0 {
                    return Err(VerifyError::EmitNotStatementBoundary {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc: ins.pc,
                        stack,
                    });
                }
            }
            StackEffect::Op2Pop0 => {
                let n = ins.args[2] as usize;
                need_stack(stack, n)?;
                stack -= n;
            }
            StackEffect::CallbackList => {
                need_stack(stack, 1)?;
            }
            StackEffect::AbortTurn => {}
            StackEffect::Return => {
                if locals != 0 {
                    return Err(VerifyError::UnbalancedLocalsAtReturn {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc: ins.pc,
                        depth: locals,
                    });
                }
                let ok = match site.result_arity {
                    ResultArity::One => stack == 1,
                    ResultArity::Zero => stack <= 1,
                };
                if !ok {
                    return Err(VerifyError::ReturnStack {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc: ins.pc,
                        expected: site.result_arity,
                        actual: stack,
                    });
                }
            }
        }

        // Locals transfer from format.json metadata.
        match op.locals_effect() {
            LocalsEffect::None
            | LocalsEffect::Load
            | LocalsEffect::Store
            | LocalsEffect::Callback => {}
            LocalsEffect::Bind => {
                locals += 1;
            }
            LocalsEffect::Drop => {
                let min_locals = cbs.last().map_or(0, |c| c.base_locals + 2);
                if locals <= min_locals {
                    return Err(VerifyError::LocalsUnderflow {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc: ins.pc,
                    });
                }
                locals -= 1;
            }
        }

        max_stack = max_stack.max(stack);
        max_locals = max_locals.max(locals);

        // Control-flow edge propagation.
        match op {
            Opcode::Return | Opcode::AbortTurn => {
                fallthrough = None;
            }
            Opcode::Jump => {
                let target_idx = resolve_target(ins.pc, ins.args[0])?;
                merge_jump(
                    target_idx,
                    (stack, locals),
                    &pcs,
                    &mut states,
                    &mut cbs,
                    site,
                    ins.pc,
                    ins.args[0],
                )?;
                fallthrough = None;
            }
            Opcode::JumpIfFalse | Opcode::JumpIfNone => {
                let target_idx = resolve_target(ins.pc, ins.args[0])?;
                merge_jump(
                    target_idx,
                    (stack, locals),
                    &pcs,
                    &mut states,
                    &mut cbs,
                    site,
                    ins.pc,
                    ins.args[0],
                )?;
                fallthrough = Some((stack, locals));
            }
            Opcode::Map | Opcode::Filter => {
                let end_idx = resolve_target(ins.pc, ins.args[0])?;
                if cbs.last().is_some_and(|c| end_idx > c.end_idx) {
                    return Err(code_err(CodeError::BadJump {
                        pc: ins.pc,
                        target: ins.args[0],
                    }));
                }
                merge_jump(
                    end_idx,
                    (stack, locals),
                    &pcs,
                    &mut states,
                    &mut cbs,
                    site,
                    ins.pc,
                    ins.args[0],
                )?;
                cbs.push(CallbackFrame {
                    end_idx,
                    caller_stack: stack - 1,
                    base_locals: locals,
                    exit_state: None,
                });
                max_locals = max_locals.max(locals + 2);
                fallthrough = Some((0, locals + 2));
            }
            _ => {
                fallthrough = Some((stack, locals));
            }
        }
    }

    if !cbs.is_empty() {
        return Err(VerifyError::CallbackExit {
            table: site.table,
            row: site.row,
            field: site.field,
            pc: bytes.len(),
        });
    }

    let resolve_record_arity = |local_ty: u32| -> Option<usize> {
        let g = resolve_type_idx(local_ty)?;
        plan.types
            .get(g)
            .filter(|t| t.kind == TypeKind::Record)
            .map(|t| t.fields.len as usize)
    };
    let scnf = check_scnf_bytes_with(bytes, Some(site.result_arity), &resolve_record_arity);
    let is_scnf = match scnf {
        Ok(_) => true,
        Err(error) => {
            if mode == VerifyMode::Strict {
                return Err(VerifyError::NonScnf {
                    table: site.table,
                    row: site.row,
                    field: site.field,
                    error,
                });
            }
            false
        }
    };

    let is_trivial_literal_or_load = instrs.len() == 2
        && matches!(
            instrs[0].op,
            Opcode::Str
                | Opcode::Number
                | Opcode::Int
                | Opcode::Bool
                | Opcode::LoadSlot
                | Opcode::LoadDerive
        );

    Ok(BodySummary {
        reads_slots,
        may_trap,
        has_send,
        is_trivial_literal_or_load,
        is_scnf,
        max_stack: max_stack.min(u16::MAX as usize) as u16,
        max_locals: max_locals.min(u16::MAX as usize) as u16,
    })
}

#[allow(clippy::too_many_arguments)]
fn merge_jump(
    target_idx: usize,
    incoming: (usize, usize),
    pcs: &[usize],
    states: &mut [Option<(usize, usize)>],
    cbs: &mut [CallbackFrame],
    site: CodeSite,
    pc: usize,
    target_raw: u32,
) -> Result<(), VerifyError> {
    if let Some(cb) = cbs.last_mut() {
        if target_idx > cb.end_idx {
            return Err(VerifyError::Code {
                table: site.table,
                row: site.row,
                field: site.field,
                error: CodeError::BadJump {
                    pc,
                    target: target_raw,
                },
            });
        }
        if target_idx == cb.end_idx {
            return match cb.exit_state {
                None => {
                    cb.exit_state = Some(incoming);
                    Ok(())
                }
                Some(expected) if expected == incoming => Ok(()),
                Some(expected) => Err(VerifyError::JoinMismatch {
                    table: site.table,
                    row: site.row,
                    field: site.field,
                    pc: pcs[target_idx],
                    expected,
                    actual: incoming,
                }),
            };
        }
    }
    match states[target_idx] {
        None => {
            states[target_idx] = Some(incoming);
            Ok(())
        }
        Some(expected) if expected == incoming => Ok(()),
        Some(expected) => Err(VerifyError::JoinMismatch {
            table: site.table,
            row: site.row,
            field: site.field,
            pc: pcs[target_idx],
            expected,
            actual: incoming,
        }),
    }
}

fn check_writable_in_def(
    plan: &Plan,
    s: &DefSlices,
    site: CodeSite,
    pc: usize,
    local_slot: u32,
) -> Result<(), VerifyError> {
    if let Some(range) = site.writes {
        let start = s.writes.0 + range.start as usize;
        let end = start + range.len as usize;
        if plan
            .writes
            .get(start..end)
            .is_some_and(|rows| rows.iter().any(|w| w.slot.0 == local_slot))
        {
            return Ok(());
        }
    }
    Err(VerifyError::UndeclaredWrite {
        table: site.table,
        row: site.row,
        field: site.field,
        pc,
        slot: local_slot,
    })
}

/// Verify the per-def `(slot / derive / context_default)` initialization graph is a DAG,
/// no slot `init` transitively reads a self/forward slot through derives or context defaults,
/// and no slot `init` transitively reads a `DeriveKind::SlotParam` binder (`LLP 1229.003` D3.3).
fn verify_init_dag(plan: &Plan) -> Result<(), VerifyError> {
    for def_id in 0..plan.def_count() {
        let Some(s) = DefSlices::of(plan, def_id) else {
            continue;
        };
        let n_slots = DefSlices::len(s.slots);
        let n_derives = DefSlices::len(s.derives);
        if n_slots == 0 && n_derives == 0 {
            continue;
        }
        let total = n_slots + n_derives;
        let mut edges: Vec<Vec<(usize, usize)>> = vec![Vec::new(); total];

        let collect = |bytes: &[u8], out: &mut Vec<(usize, usize)>| {
            let mut r = Reader::new(bytes);
            while !r.is_empty() {
                let pc = r.position();
                let Ok(b) = r.u8() else { break };
                let Some(op) = Opcode::from_wire(b) else {
                    break;
                };
                for (oi, operand) in op.operands().iter().enumerate() {
                    let val = match operand {
                        Operand::U8 | Operand::Enum(_) => r.u8().ok().map(u32::from),
                        Operand::U16 => r.u16().ok().map(u32::from),
                        Operand::U32 | Operand::Str | Operand::Idx(_) => r.u32().ok(),
                        Operand::F64 => r.f64().ok().map(|_| 0),
                    };
                    let Some(v) = val else { return };
                    if oi == 0 {
                        if op == Opcode::LoadSlot && (v as usize) < n_slots {
                            out.push((v as usize, pc));
                        } else if op == Opcode::LoadDerive && (v as usize) < n_derives {
                            out.push((n_slots + v as usize, pc));
                        }
                    }
                }
            }
        };

        for (li, row) in plan.slots[DefSlices::range(s.slots)].iter().enumerate() {
            if row.owner.is_none() && !row.late {
                collect(plan.code_in_def(def_id, row.init), &mut edges[li]);
            }
        }
        for (li, row) in plan.derives[DefSlices::range(s.derives)].iter().enumerate() {
            collect(plan.code_in_def(def_id, row.body), &mut edges[n_slots + li]);
        }

        // 1. Check every Init slot: transitive DFS must be acyclic, never reach a SlotParam derive,
        //    and never reach any slot >= self_slot.
        let mut color = vec![0u8; total];
        for (slot_i, slot_row) in plan.slots[DefSlices::range(s.slots)].iter().enumerate() {
            if slot_row.owner.is_some() || slot_row.late {
                continue;
            }
            color.fill(0);
            let mut stack: Vec<(usize, usize, usize)> = vec![(slot_i, 0, 0)];
            color[slot_i] = 1;
            while let Some((node, edge_i, origin_pc)) = stack.last_mut() {
                let u = *node;
                if *edge_i == edges[u].len() {
                    color[u] = 2;
                    stack.pop();
                    continue;
                }
                let (v, pc) = edges[u][*edge_i];
                *edge_i += 1;
                let use_pc = if u == slot_i { pc } else { *origin_pc };
                if v >= n_slots {
                    let d_idx = v - n_slots;
                    if plan.derives[s.derives.0 + d_idx].kind == DeriveKind::SlotParam {
                        return Err(VerifyError::InitReadsSlotParam {
                            def_id,
                            slot: slot_i as u32,
                            derive: d_idx as u32,
                            pc: use_pc,
                        });
                    }
                } else if v >= slot_i {
                    return Err(VerifyError::InitForwardSlot {
                        slot: slot_i as u32,
                        read: v as u32,
                        pc: use_pc,
                    });
                }
                match color[v] {
                    0 => {
                        color[v] = 1;
                        stack.push((v, 0, use_pc));
                    }
                    1 => {
                        let (node_kind, index) = if v < n_slots {
                            ("slot", v as u32)
                        } else {
                            ("derive", (v - n_slots) as u32)
                        };
                        return Err(VerifyError::InitCycle {
                            def_id,
                            node_kind,
                            index,
                        });
                    }
                    _ => {}
                }
            }
        }

        // 2. Check context-default derives (DeriveKind::Context) for derive/slot cycles too.
        color.fill(0);
        for (di, d_row) in plan.derives[DefSlices::range(s.derives)].iter().enumerate() {
            if d_row.kind != DeriveKind::Context {
                continue;
            }
            let start = n_slots + di;
            if color[start] != 0 {
                continue;
            }
            let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
            color[start] = 1;
            while let Some((u, edge_i)) = stack.last_mut() {
                let cur = *u;
                if *edge_i == edges[cur].len() {
                    color[cur] = 2;
                    stack.pop();
                    continue;
                }
                let (v, _) = edges[cur][*edge_i];
                *edge_i += 1;
                match color[v] {
                    0 => {
                        color[v] = 1;
                        stack.push((v, 0));
                    }
                    1 => {
                        let (node_kind, index) = if v < n_slots {
                            ("slot", v as u32)
                        } else {
                            ("derive", (v - n_slots) as u32)
                        };
                        return Err(VerifyError::InitCycle {
                            def_id,
                            node_kind,
                            index,
                        });
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}
