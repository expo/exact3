//! `#![no_std]` structural, effect, stack/locals, callback-purity, and SCNF
//! verifier generated from `plan/tables/format.json` (`LLP 1228.000` D2 / D3.2).
//!
//! Mode-1 / baked products (including `apps/hello`) verify at build time and
//! construct [`VerifiedPlan::from_aot_linked`] without linking this verifier on
//! device (`0 B` in `apps/hello.so`). Mode-2 OTA products call
//! [`VerifiedPlan::verify`] on every downloaded plan before activation.

use crate::bytes::Reader;
use crate::scnf::{check_scnf_bytes, ScnfError};
use crate::view::{classify_simple_expr, SimpleExpr};
use crate::{
    BodyKind, CodeError, CodeSite, EnvKey, ImportKind, LocalsEffect, Opcode, Operand, Plan,
    PlanError, ResultArity, SlotsId, StackEffect, Stdlib, TypeKind,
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
}

impl VerifiedPlan {
    /// Wrap a Mode-1 / build-time-verified plan without linking the on-device
    /// bytecode verifier (`LLP 1228.000` D3.2: `0 B` of `plan::verify` in `apps/hello`).
    #[inline]
    pub const fn from_aot_linked(plan: Plan) -> Self {
        Self {
            plan,
            sites: Vec::new(),
        }
    }

    /// Run full generated-contract verification over every `CodeSite` in `plan`.
    pub fn verify(plan: Plan, mode: VerifyMode) -> Result<Self, VerifyError> {
        if !plan.pic_defs.is_empty() {
            crate::pic::validate_pic_admitted::<{ crate::table_id::ALL_MASK }, true>(&plan)
                .map_err(VerifyError::Pic)?;
            return verify_pic_plan(plan, mode);
        }
        crate::collection_v7::validate_collections(&plan)?;
        let mut sites = Vec::new();
        let mut cache: BTreeMap<SiteKey, BodySummary> = BTreeMap::new();
        let mut first_err: Option<VerifyError> = None;
        plan.each_code_site(&mut |site| {
            if first_err.is_some() {
                return;
            }
            let key = SiteKey::from(site);
            let summary = if let Some(&cached) = cache.get(&key) {
                cached
            } else {
                match verify_site(&plan, site, mode) {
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
    /// (empty for [`VerifiedPlan::from_aot_linked`]).
    #[inline]
    pub fn sites(&self) -> &[VerifiedSite] {
        &self.sites
    }
}

/// Deduplication key preserving full reference-site context (never raw `Code` alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SiteKey {
    offset: u32,
    len: u32,
    kind: BodyKind,
    param_arity: u32,
    result_arity: ResultArity,
    owner_slot: Option<u32>,
    writes: Option<(u32, u32)>,
}

impl From<CodeSite> for SiteKey {
    fn from(site: CodeSite) -> Self {
        Self {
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

/// Verify a single `CodeSite` against `plan` and `mode`.
pub fn verify_site(
    plan: &Plan,
    site: CodeSite,
    mode: VerifyMode,
) -> Result<BodySummary, VerifyError> {
    let code_err = |error: CodeError| VerifyError::Code {
        table: site.table,
        row: site.row,
        field: site.field,
        error,
    };
    let start = site.code.offset as usize;
    let end = start
        .checked_add(site.code.len as usize)
        .filter(|&e| e <= plan.code.len())
        .ok_or_else(|| code_err(CodeError::Truncated { pc: 0 }))?;
    let bytes = &plan.code[start..end];
    if bytes.is_empty() {
        return Err(code_err(CodeError::Empty));
    }

    // Pass 1: decode instructions, validate framing, and record instruction boundaries.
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
                    args[slot] =
                        u32::from(r.u8().map_err(|_| code_err(CodeError::Truncated { pc }))?);
                }
                Operand::U16 => {
                    args[slot] =
                        u32::from(r.u16().map_err(|_| code_err(CodeError::Truncated { pc }))?);
                }
                Operand::U32 => {
                    args[slot] = r.u32().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                }
                Operand::F64 => {
                    let v = r.f64().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    if !v.is_finite() {
                        return Err(code_err(CodeError::NonFinite { pc }));
                    }
                }
                Operand::Str => {
                    let v = r.u32().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    if v as usize >= plan.strings.len() {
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
                    let len = table_len(plan, table);
                    if v as usize >= len {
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
    pcs.push(bytes.len());

    let resolve_target = |pc: usize, target: u32| -> Result<usize, VerifyError> {
        let t = target as usize;
        if t <= pc {
            return Err(code_err(CodeError::BadJump { pc, target }));
        }
        pcs.binary_search(&t)
            .map_err(|_| code_err(CodeError::BadJump { pc, target }))
    };

    // Pass 2: single forward abstract-interpretation pass over stack, locals, effects, and callbacks.
    let mut states: Vec<Option<(usize, usize)>> = vec![None; instrs.len() + 1];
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
                check_writable(plan, site, ins.pc, SlotsId(ins.args[0]))?;
            }
            Opcode::Send => {
                has_send = true;
                may_trap = true;
                let slot = plan.mutations[ins.args[0] as usize].slot;
                check_writable(plan, site, ins.pc, slot)?;
            }
            Opcode::Command
            | Opcode::Div
            | Opcode::Rem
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
                let site_idx = ins.args[0] as usize;
                let ok = plan.collection_writes.get(site_idx).is_some_and(|w| {
                    plan.collections
                        .get(w.collection.0 as usize)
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
                if !crate::collection_v7::check_status_operand(plan, packed) {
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
                let ty = &plan.types[ins.args[0] as usize];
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
                // Empty-list shortcut jumps straight to end_idx in the enclosing scope.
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

    let scnf = check_scnf_bytes(plan, bytes);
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

    Ok(BodySummary {
        reads_slots,
        may_trap,
        has_send,
        is_trivial_literal_or_load: !matches!(
            classify_simple_expr(plan, site.code),
            SimpleExpr::Complex
        ),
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

fn check_writable(
    plan: &Plan,
    site: CodeSite,
    pc: usize,
    slot: SlotsId,
) -> Result<(), VerifyError> {
    if let Some(range) = site.writes {
        let start = range.start as usize;
        let end = start + range.len as usize;
        if plan
            .writes
            .get(start..end)
            .is_some_and(|rows| rows.iter().any(|w| w.slot == slot))
        {
            return Ok(());
        }
    }
    Err(VerifyError::UndeclaredWrite {
        table: site.table,
        row: site.row,
        field: site.field,
        pc,
        slot: slot.0,
    })
}

fn table_len(plan: &Plan, table: &str) -> usize {
    match table {
        "types" => plan.types.len(),
        "slots" => plan.slots.len(),
        "derives" => plan.derives.len(),
        "resources" => plan.resources.len(),
        "mutations" => plan.mutations.len(),
        _ => 0,
    }
}

/// Mode-2 / strict verifier for Format-7 PIC plans (`!plan.pic_defs.is_empty()`),
/// enforcing strict def-local operand isolation, import bounds, stack/locals
/// balance, callback purity, and body-kind opcode restrictions per `code_owner_def`.
fn verify_pic_plan(plan: Plan, mode: VerifyMode) -> Result<VerifiedPlan, VerifyError> {
    let imports = crate::pic::build_imports_index(&plan).map_err(VerifyError::Pic)?;
    let mut sites = Vec::new();
    for di in 0..plan.pic_defs.len() {
        let def_id = di as u32;
        let s = crate::pic::DefSlices::of(&plan, def_id).expect("valid def");
        let imp = &imports[di];
        let mut def_sites: Vec<CodeSite> = Vec::new();
        for (li, r) in plan.slots[crate::pic::DefSlices::range(s.slots)]
            .iter()
            .enumerate()
        {
            def_sites.push(CodeSite {
                code: r.init,
                kind: if r.owner.is_some() || r.late {
                    BodyKind::Expr
                } else {
                    BodyKind::Init
                },
                param_arity: 0,
                result_arity: ResultArity::One,
                table: "slots",
                row: (s.slots.0 + li) as u32,
                field: "init",
                owner_slot: if r.owner.is_some() || r.late {
                    None
                } else {
                    Some(li as u32)
                },
                writes: None,
            });
        }
        for (li, r) in plan.derives[crate::pic::DefSlices::range(s.derives)]
            .iter()
            .enumerate()
        {
            def_sites.push(CodeSite {
                code: r.body,
                kind: BodyKind::Expr,
                param_arity: 0,
                result_arity: ResultArity::One,
                table: "derives",
                row: (s.derives.0 + li) as u32,
                field: "body",
                owner_slot: None,
                writes: None,
            });
        }
        for (li, r) in plan.actions[crate::pic::DefSlices::range(s.actions)]
            .iter()
            .enumerate()
        {
            def_sites.push(CodeSite {
                code: r.body,
                kind: BodyKind::Turn,
                param_arity: r.params.len,
                result_arity: ResultArity::Zero,
                table: "actions",
                row: (s.actions.0 + li) as u32,
                field: "body",
                owner_slot: None,
                writes: Some(r.writes),
            });
        }
        for (li, r) in plan.args[crate::pic::DefSlices::range(s.args)]
            .iter()
            .enumerate()
        {
            def_sites.push(CodeSite {
                code: r.expr,
                kind: BodyKind::Expr,
                param_arity: 0,
                result_arity: ResultArity::One,
                table: "args",
                row: (s.args.0 + li) as u32,
                field: "expr",
                owner_slot: None,
                writes: None,
            });
        }
        for li in 0..crate::pic::DefSlices::len(s.bindings) {
            let abs = s.bindings.0 + li;
            let r = plan.bindings.get(abs).expect("in bounds");
            def_sites.push(CodeSite {
                code: r.expr,
                kind: BodyKind::Expr,
                param_arity: 0,
                result_arity: ResultArity::One,
                table: "bindings",
                row: abs as u32,
                field: "expr",
                owner_slot: None,
                writes: None,
            });
        }
        for (li, r) in plan.component_event_bindings
            [crate::pic::DefSlices::range(s.component_event_bindings)]
        .iter()
        .enumerate()
        {
            if r.has_guard {
                def_sites.push(CodeSite {
                    code: r.guard_expr,
                    kind: BodyKind::Expr,
                    param_arity: 0,
                    result_arity: ResultArity::One,
                    table: "component_event_bindings",
                    row: (s.component_event_bindings.0 + li) as u32,
                    field: "guard_expr",
                    owner_slot: None,
                    writes: None,
                });
            }
        }
        for site in def_sites {
            let summary = verify_site_in_def(&plan, def_id, &s, imp, site, mode)?;
            sites.push(VerifiedSite { site, summary });
        }
    }
    Ok(VerifiedPlan { plan, sites })
}

fn verify_site_in_def(
    plan: &Plan,
    def_id: u32,
    s: &crate::pic::DefSlices,
    imp: &crate::pic::DefImportsTable,
    site: CodeSite,
    mode: VerifyMode,
) -> Result<BodySummary, VerifyError> {
    let code_err = |error: CodeError| VerifyError::Code {
        table: site.table,
        row: site.row,
        field: site.field,
        error,
    };
    crate::pic::check_code_in_def(plan, def_id, s, imp, site.code).map_err(code_err)?;
    let bytes = plan.code_in_def(def_id, site.code);
    // Validate allowed BodyKind, StoreSlot write footprint (def-local), Init forward reads,
    // Record type import, and SCNF discipline within this def slice.
    let mut r = Reader::new(bytes);
    let mut reads_slots = false;
    let mut may_trap = false;
    let mut has_send = false;
    while !r.is_empty() {
        let pc = r.position();
        let op = Opcode::from_wire(r.u8().map_err(|_| code_err(CodeError::Truncated { pc }))?)
            .ok_or_else(|| code_err(CodeError::Truncated { pc }))?;
        if (op.allowed_kinds() & site.kind.bit()) == 0 {
            return Err(VerifyError::DisallowedOpcode {
                table: site.table,
                row: site.row,
                field: site.field,
                pc,
                op,
                kind: site.kind,
            });
        }
        let mut args = [0u32; 3];
        for (slot, operand) in op.operands().iter().enumerate() {
            args[slot] = match operand {
                Operand::U8 | Operand::Enum(_) => {
                    u32::from(r.u8().map_err(|_| code_err(CodeError::Truncated { pc }))?)
                }
                Operand::U16 => {
                    u32::from(r.u16().map_err(|_| code_err(CodeError::Truncated { pc }))?)
                }
                Operand::U32 | Operand::Str | Operand::Idx(_) => {
                    r.u32().map_err(|_| code_err(CodeError::Truncated { pc }))?
                }
                Operand::F64 => {
                    let _ = r.f64().map_err(|_| code_err(CodeError::Truncated { pc }))?;
                    0
                }
            };
        }
        match op {
            Opcode::LoadSlot => {
                reads_slots = true;
                if site.kind == BodyKind::Init {
                    if let Some(self_slot) = site.owner_slot {
                        if args[0] >= self_slot {
                            return Err(VerifyError::InitForwardSlot {
                                slot: self_slot,
                                read: args[0],
                                pc,
                            });
                        }
                    }
                }
            }
            Opcode::LoadParam => {
                if args[0] >= site.param_arity {
                    return Err(VerifyError::BadParamIndex {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc,
                        index: args[0],
                        arity: site.param_arity,
                    });
                }
            }
            Opcode::StoreSlot => {
                may_trap = true;
                let ok = site.writes.is_some_and(|range| {
                    let st = s.writes.0 + range.start as usize;
                    let en = st + range.len as usize;
                    plan.writes
                        .get(st..en)
                        .is_some_and(|rows| rows.iter().any(|w| w.slot.0 == args[0]))
                });
                if !ok {
                    return Err(VerifyError::UndeclaredWrite {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc,
                        slot: args[0],
                    });
                }
            }
            Opcode::Send => {
                has_send = true;
                may_trap = true;
                let local_slot = plan.mutations[s.mutations.0 + args[0] as usize].slot.0;
                let ok = site.writes.is_some_and(|range| {
                    let st = s.writes.0 + range.start as usize;
                    let en = st + range.len as usize;
                    plan.writes
                        .get(st..en)
                        .is_some_and(|rows| rows.iter().any(|w| w.slot.0 == local_slot))
                });
                if !ok {
                    return Err(VerifyError::UndeclaredWrite {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc,
                        slot: local_slot,
                    });
                }
            }
            Opcode::Record => {
                let global_ty = if def_id == 0 {
                    args[0]
                } else {
                    imp.resolve(plan, ImportKind::Type, args[0])
                        .ok_or_else(|| {
                            code_err(CodeError::BadIndex {
                                pc,
                                table: "types",
                                index: args[0],
                            })
                        })?
                };
                if plan.types[global_ty as usize].kind != TypeKind::Record {
                    return Err(VerifyError::NonRecordType {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc,
                        ty: args[0],
                    });
                }
            }
            Opcode::CollectionWrite => {
                may_trap = true;
                let cw = &plan.collection_writes[s.collection_writes.0 + args[0] as usize];
                let col_global = if def_id == 0 {
                    cw.collection.0
                } else {
                    imp.resolve(plan, ImportKind::Collection, cw.collection.0)
                        .ok_or(VerifyError::BadCollectionWrite {
                            table: site.table,
                            row: site.row,
                            field: site.field,
                            pc,
                            site: args[0] as u16,
                        })?
                };
                if plan
                    .collections
                    .get(col_global as usize)
                    .is_none_or(|c| c.authority != crate::CollectionAuthority::Origin)
                {
                    return Err(VerifyError::BadCollectionWrite {
                        table: site.table,
                        row: site.row,
                        field: site.field,
                        pc,
                        site: args[0] as u16,
                    });
                }
            }
            Opcode::AbortTurn | Opcode::StoreLocal | Opcode::Div | Opcode::Rem | Opcode::Unwrap => {
                may_trap = true;
            }
            _ => {}
        }
    }
    let is_scnf = match check_scnf_bytes(plan, bytes) {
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
    Ok(BodySummary {
        reads_slots,
        may_trap,
        has_send,
        is_trivial_literal_or_load: false,
        is_scnf,
        max_stack: 0,
        max_locals: 0,
    })
}
