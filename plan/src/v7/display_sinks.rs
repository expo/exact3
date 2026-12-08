//! Whole-plan fail-closed display-sink analysis and Mode-1 bytecode relocation
//! (`LLP 1229.003` D2.4), shared by `digests::mode1_sha256` and `engine/core-link`.

use super::{bad_def, load_imports, resolve_str, resolve_str_idx};
use crate::bytes::{Reader, Writer};
use crate::pic::{DefImportsTable, DefSlices};
use crate::{
    BindingKind, CodeSite, DeriveKind, ImportKind, Opcode, Operand, Plan, PlanError, StackEffect,
    Stdlib, KERNEL_PROP_ACCESSIBILITY_HINT, KERNEL_PROP_ACCESSIBILITY_LABEL,
    KERNEL_PROP_ACCESSIBILITY_VALUE_TEXT, KERNEL_PROP_PLACEHOLDER, KERNEL_PROP_TEXT,
    KERNEL_PROP_TITLE,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::{vec, vec::Vec};

/// Result of normalizing one bytecode body under the fail-closed whole-plan
/// display-sink whitelist (`LLP 1229.003` D2.4).
///
/// Shared by both [`mode1_sha256`] admission and `engine/core-link` compiled-body
/// dispatch so pure display-copy edits (including splitting equal display strings
/// or merging distinct display strings) preserve both admission and dispatch identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayRelocatedBody {
    /// Canonical normalized bytecode bytes:
    /// - Display-only `Opcode::Str` occurrences carry sequential body-local relocation
    ///   slot ordinals `0, 1, 2, ...` (`u32 LE`).
    /// - All non-display `Opcode::Str` occurrences embed resolved UTF-8 bytes verbatim.
    /// - `Send` source / `Command` name strings embed resolved UTF-8 bytes verbatim.
    pub normalized_bytes: Vec<u8>,
    /// Resolved **global** `plan.strings` indices for each display-only relocation slot
    /// in order (`0..display_strings.len()`).
    pub display_strings: Vec<u32>,
}

/// Whole-plan conservative display-sink classification computed once per [`Plan`].
#[derive(Debug, Clone, Default)]
pub struct DisplaySinkAnalysis {
    /// `(def_id, local_derive_idx)` pairs whose value flows EXCLUSIVELY into declared
    /// display sinks (`PropId::{Text=2, Placeholder=4, AccessibilityLabel=5}`).
    pub display_only_derives: BTreeSet<(u32, u32)>,
}

#[inline]
fn is_display_sink_binding(kind: BindingKind, prop_id: u16) -> bool {
    kind == BindingKind::Prop
        && matches!(
            prop_id,
            KERNEL_PROP_TEXT
                | KERNEL_PROP_PLACEHOLDER
                | KERNEL_PROP_ACCESSIBILITY_LABEL
                | KERNEL_PROP_ACCESSIBILITY_HINT
                | KERNEL_PROP_ACCESSIBILITY_VALUE_TEXT
                | KERNEL_PROP_TITLE
        )
}

/// Abstractly analyze one bytecode body to classify:
/// - which `Opcode::Str` occurrence indices (`0..n_str_ops`) flow EXCLUSIVELY to the
///   returned display value without touching any branch, comparison, call, record,
///   list, storage, network, command, or effect; and
/// - which `LoadDerive(d)` indices flow into a non-display operation.
struct BodyFlowAnalysis {
    display_only_str_occs: BTreeSet<usize>,
    non_display_derives: BTreeSet<u32>,
    all_derives: BTreeSet<u32>,
}

fn analyze_body_flow(
    plan: &Plan,
    def_id: u32,
    imp: &DefImportsTable,
    bytes: &[u8],
    site_is_display_sink: bool,
) -> Result<BodyFlowAnalysis, PlanError> {
    #[derive(Clone, Default)]
    struct SymVal {
        str_occs: BTreeSet<usize>,
        derives: BTreeSet<u32>,
    }
    impl SymVal {
        fn merge(&mut self, other: &SymVal) {
            self.str_occs.extend(other.str_occs.iter().copied());
            self.derives.extend(other.derives.iter().copied());
        }
    }

    struct InstRec {
        op: Opcode,
        args: [u32; 3],
        str_occ: Option<usize>,
    }

    let mut r = Reader::new(bytes);
    let mut insts = Vec::new();
    let mut pcs = Vec::new();
    let mut str_occ_count = 0usize;
    let mut all_derives = BTreeSet::new();
    while !r.is_empty() {
        let pc = r.position();
        pcs.push(pc);
        let b = r.u8().map_err(|_| PlanError::BadReference {
            table: "code",
            row: pc as u32,
            field: "opcode",
        })?;
        let op = Opcode::from_wire(b).ok_or(PlanError::BadReference {
            table: "code",
            row: pc as u32,
            field: "opcode",
        })?;
        let mut args = [0u32; 3];
        for (i, operand) in op.operands().iter().enumerate() {
            args[i] = match operand {
                Operand::U8 | Operand::Enum(_) => u32::from(r.u8()?),
                Operand::U16 => u32::from(r.u16()?),
                Operand::U32 | Operand::Str | Operand::Idx(_) => r.u32()?,
                Operand::F64 => {
                    let _ = r.f64()?;
                    0
                }
            };
        }
        let str_occ = if op == Opcode::Str {
            let id = str_occ_count;
            str_occ_count += 1;
            Some(id)
        } else {
            None
        };
        if op == Opcode::LoadDerive {
            all_derives.insert(args[0]);
        }
        insts.push(InstRec { op, args, str_occ });
    }

    if !site_is_display_sink {
        return Ok(BodyFlowAnalysis {
            display_only_str_occs: BTreeSet::new(),
            non_display_derives: all_derives.clone(),
            all_derives,
        });
    }

    let mut tainted_strs: BTreeSet<usize> = BTreeSet::new();
    let mut non_display_derives: BTreeSet<u32> = BTreeSet::new();
    let mut returned_strs: BTreeSet<usize> = BTreeSet::new();

    let taint_val = |v: &SymVal, ts: &mut BTreeSet<usize>, td: &mut BTreeSet<u32>| {
        ts.extend(v.str_occs.iter().copied());
        td.extend(v.derives.iter().copied());
    };

    // Single forward join-by-union pass over the DAG CFG (all jumps are strictly forward).
    type AbsState = (Vec<SymVal>, Vec<SymVal>);
    let mut states: Vec<Option<AbsState>> = vec![None; insts.len()];
    if !insts.is_empty() {
        states[0] = Some((Vec::new(), Vec::new()));
    }
    let mut cb_ends: Vec<(usize, Vec<SymVal>, Vec<SymVal>)> = Vec::new();
    let mut fallthrough: Option<AbsState> = None;

    let merge_state = |slot: &mut Option<AbsState>, incoming: AbsState| match slot {
        None => *slot = Some(incoming),
        Some((st, loc)) => {
            if st.len() == incoming.0.len() && loc.len() == incoming.1.len() {
                for (a, b) in st.iter_mut().zip(incoming.0.iter()) {
                    a.merge(b);
                }
                for (a, b) in loc.iter_mut().zip(incoming.1.iter()) {
                    a.merge(b);
                }
            }
        }
    };

    for (idx, ins) in insts.iter().enumerate() {
        while cb_ends.last().is_some_and(|(end_i, _, _)| *end_i == idx) {
            let (_, mut outer_st, outer_loc) = cb_ends.pop().unwrap();
            if let Some((cb_st, _)) = fallthrough.take() {
                for v in &cb_st {
                    taint_val(v, &mut tainted_strs, &mut non_display_derives);
                }
            }
            outer_st.push(SymVal::default());
            fallthrough = Some((outer_st, outer_loc));
        }
        if let Some(ft) = fallthrough.take() {
            merge_state(&mut states[idx], ft);
        }
        let Some((mut stack, mut locals)) = states[idx].clone() else {
            continue;
        };

        let in_cb = !cb_ends.is_empty();
        let pop1 = |st: &mut Vec<SymVal>| st.pop().unwrap_or_default();
        let pop_taint =
            |st: &mut Vec<SymVal>, n: usize, ts: &mut BTreeSet<usize>, td: &mut BTreeSet<u32>| {
                for _ in 0..n {
                    let v = st.pop().unwrap_or_default();
                    taint_val(&v, ts, td);
                }
            };

        match ins.op {
            Opcode::Str => {
                let occ = ins.str_occ.expect("str occ");
                if in_cb {
                    tainted_strs.insert(occ);
                    stack.push(SymVal::default());
                } else {
                    let mut v = SymVal::default();
                    v.str_occs.insert(occ);
                    stack.push(v);
                }
            }
            Opcode::LoadDerive => {
                if in_cb {
                    non_display_derives.insert(ins.args[0]);
                    stack.push(SymVal::default());
                } else {
                    let mut v = SymVal::default();
                    v.derives.insert(ins.args[0]);
                    stack.push(v);
                }
            }
            Opcode::Concat => {
                let rhs = pop1(&mut stack);
                let mut lhs = pop1(&mut stack);
                lhs.merge(&rhs);
                stack.push(lhs);
            }
            Opcode::Some | Opcode::Unwrap => {
                let v = pop1(&mut stack);
                stack.push(v);
            }
            Opcode::BindLocal => {
                let v = pop1(&mut stack);
                locals.push(v);
            }
            Opcode::DropLocal => {
                let _ = locals.pop();
            }
            Opcode::LoadLocal => {
                let v = locals
                    .get(ins.args[0] as usize)
                    .cloned()
                    .unwrap_or_default();
                stack.push(v);
            }
            Opcode::StoreLocal => {
                let v = pop1(&mut stack);
                taint_val(&v, &mut tainted_strs, &mut non_display_derives);
                if let Some(slot) = locals.get_mut(ins.args[0] as usize) {
                    *slot = SymVal::default();
                }
            }
            Opcode::Jump => {
                if let Ok(ti) = pcs.binary_search(&(ins.args[0] as usize)) {
                    merge_state(&mut states[ti], (stack, locals));
                }
                fallthrough = None;
                continue;
            }
            Opcode::JumpIfFalse => {
                let cond = pop1(&mut stack);
                taint_val(&cond, &mut tainted_strs, &mut non_display_derives);
                if let Ok(ti) = pcs.binary_search(&(ins.args[0] as usize)) {
                    merge_state(&mut states[ti], (stack.clone(), locals.clone()));
                }
                fallthrough = Some((stack, locals));
                continue;
            }
            Opcode::JumpIfNone => {
                // Option scrutinee drives control flow; taint any string inside the scrutinee.
                if let Some(top) = stack.last() {
                    taint_val(top, &mut tainted_strs, &mut non_display_derives);
                }
                if let Ok(ti) = pcs.binary_search(&(ins.args[0] as usize)) {
                    merge_state(&mut states[ti], (stack.clone(), locals.clone()));
                }
                fallthrough = Some((stack, locals));
                continue;
            }
            Opcode::Map | Opcode::Filter => {
                let list = pop1(&mut stack);
                taint_val(&list, &mut tainted_strs, &mut non_display_derives);
                if let Ok(end_i) = pcs.binary_search(&(ins.args[0] as usize)) {
                    let mut empty_st = stack.clone();
                    empty_st.push(SymVal::default());
                    merge_state(&mut states[end_i], (empty_st, locals.clone()));
                    let mut cb_loc = locals.clone();
                    cb_loc.push(SymVal::default());
                    cb_loc.push(SymVal::default());
                    cb_ends.push((end_i, stack, locals));
                    fallthrough = Some((Vec::new(), cb_loc));
                } else {
                    fallthrough = None;
                }
                continue;
            }
            Opcode::Return => {
                if let Some(top) = stack.last() {
                    returned_strs.extend(top.str_occs.iter().copied());
                }
                fallthrough = None;
                continue;
            }
            Opcode::AbortTurn => {
                fallthrough = None;
                continue;
            }
            other => {
                // Fail-closed default: ANY other opcode (Eq, Ne, Lt, Call, Record, List,
                // StoreSlot, Command, Send, CollectionWrite, Emit, etc.) taints every popped value!
                let (pop, push) = match other.stack_effect() {
                    StackEffect::Fixed { pop, push } => (usize::from(pop), usize::from(push)),
                    StackEffect::RecordFields => {
                        let global_ty = if def_id == 0 {
                            Some(ins.args[0] as usize)
                        } else {
                            imp.resolve(plan, ImportKind::Type, ins.args[0])
                                .map(|g| g as usize)
                        };
                        let n = global_ty
                            .and_then(|g| plan.types.get(g))
                            .map_or(0, |t| t.fields.len as usize);
                        (n, 1)
                    }
                    StackEffect::ListItems => (ins.args[0] as usize, 1),
                    StackEffect::NativeProps => ((ins.args[0] as usize).saturating_mul(2), 1),
                    StackEffect::CallArity => (
                        Stdlib::from_wire(ins.args[0] as u8).map_or(0, Stdlib::arity),
                        1,
                    ),
                    StackEffect::Op1Pop0 => (ins.args[1] as usize, 0),
                    StackEffect::Op2Pop0 => (ins.args[2] as usize, 0),
                    _ => (0, 0),
                };
                pop_taint(&mut stack, pop, &mut tainted_strs, &mut non_display_derives);
                for _ in 0..push {
                    stack.push(SymVal::default());
                }
            }
        }
        fallthrough = Some((stack, locals));
    }

    let display_only_str_occs = returned_strs
        .into_iter()
        .filter(|occ| !tainted_strs.contains(occ))
        .collect();
    Ok(BodyFlowAnalysis {
        display_only_str_occs,
        non_display_derives,
        all_derives,
    })
}

/// Compute conservative whole-plan display-only derive classification (`LLP 1229.003` D2.4).
///
/// A derive `(def_id, local_derive)` is classified as display-only if and only if:
/// 1. It is an ordinary or sharing-thunk derive (NOT a prop, context, slot-param, or event guard);
/// 2. It is NOT read by any non-display `CodeSite` (actions, slots, timers, regions, args,
///    guards, non-display bindings, etc.); and
/// 3. Every read inside a display-sink binding or display-only derive terminates strictly at
///    the returned display text without entering any branch, comparison, call, or storage op.
pub fn analyze_display_sinks(plan: &Plan) -> Result<DisplaySinkAnalysis, PlanError> {
    let imports = load_imports(plan)?;
    let mut non_display: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut derive_reads: BTreeMap<(u32, u32), BTreeSet<u32>> = BTreeMap::new();
    let mut candidates: BTreeSet<(u32, u32)> = BTreeSet::new();

    for def_id in 0..plan.def_count() {
        let s = DefSlices::of(plan, def_id).ok_or_else(|| bad_def(def_id))?;
        let imp = &imports[def_id as usize];
        for (li, d) in plan.derives[DefSlices::range(s.derives)].iter().enumerate() {
            if matches!(d.kind, DeriveKind::Ordinary | DeriveKind::SharingThunk) {
                candidates.insert((def_id, li as u32));
            } else {
                non_display.insert((def_id, li as u32));
            }
        }

        let mut err: Option<PlanError> = None;
        plan.each_code_site_in_def(def_id, &s, &mut |site| {
            if err.is_some() {
                return;
            }
            let bytes = plan.code_in_def(def_id, site.code);
            let is_sink = if site.table == "bindings" {
                let b = plan.bindings.get(site.row as usize);
                b.is_some_and(|row| is_display_sink_binding(row.kind, row.id))
            } else {
                site.table == "derives"
            };
            match analyze_body_flow(plan, def_id, imp, bytes, is_sink) {
                Ok(flow) => {
                    for d in flow.non_display_derives {
                        non_display.insert((def_id, d));
                    }
                    if site.table == "derives" {
                        let local_d = site.row.saturating_sub(s.derives.0 as u32);
                        derive_reads.insert((def_id, local_d), flow.all_derives);
                    }
                }
                Err(e) => err = Some(e),
            }
        });
        if let Some(e) = err {
            return Err(e);
        }
    }

    // Backward fixed point: if derive B is non-display, every derive A read by B is non-display.
    loop {
        let before = non_display.len();
        for (&(def_id, d), reads) in &derive_reads {
            if non_display.contains(&(def_id, d)) {
                for &dep in reads {
                    non_display.insert((def_id, dep));
                }
            }
        }
        if non_display.len() == before {
            break;
        }
    }

    let display_only_derives = candidates
        .into_iter()
        .filter(|k| !non_display.contains(k))
        .collect();
    Ok(DisplaySinkAnalysis {
        display_only_derives,
    })
}

/// Normalize one bytecode site under the fail-closed display-sink whitelist (`LLP 1229.003` D2.4).
///
/// Shared by [`mode1_sha256`] and `engine/core-link` compiled-body dispatch so pure
/// display-copy edits (splits, merges, pool re-ordering) keep identical normalized bytes
/// while authority/control/storage/comparison strings stay pinned by exact UTF-8 bytes.
pub fn normalize_site_for_mode1(
    plan: &Plan,
    def_id: u32,
    s: &DefSlices,
    imp: &DefImportsTable,
    site: CodeSite,
    analysis: &DisplaySinkAnalysis,
) -> Result<DisplayRelocatedBody, PlanError> {
    let site_is_display_sink = match site.table {
        "bindings" => plan
            .bindings
            .get(site.row as usize)
            .is_some_and(|b| is_display_sink_binding(b.kind, b.id)),
        "derives" => {
            let local_d = site.row.saturating_sub(s.derives.0 as u32);
            analysis.display_only_derives.contains(&(def_id, local_d))
        }
        _ => false,
    };

    let bytes = plan.code_in_def(def_id, site.code);
    let flow = analyze_body_flow(plan, def_id, imp, bytes, site_is_display_sink)?;

    let mut out = Writer::default();
    let mut display_strings = Vec::new();
    let mut r = Reader::new(bytes);
    let mut str_occ = 0usize;
    while !r.is_empty() {
        let pc = r.position();
        let b = r.u8()?;
        let op = Opcode::from_wire(b).ok_or(PlanError::BadReference {
            table: site.table,
            row: site.row,
            field: site.field,
        })?;
        match op {
            Opcode::Str => {
                let raw_idx = r.u32()?;
                let global_str_id =
                    resolve_str_idx(plan, def_id, imp, raw_idx, site.table, site.row, site.field)?;
                let occ = str_occ;
                str_occ += 1;
                if flow.display_only_str_occs.contains(&occ) {
                    // Display-only relocation slot (`0, 1, 2, ...` in body order).
                    let reloc_slot = display_strings.len() as u32;
                    display_strings.push(global_str_id);
                    out.u8(Opcode::Str as u8);
                    out.u8(0x01); // relocated display slot tag
                    out.u32(reloc_slot);
                } else {
                    // Non-display string: pin resolved UTF-8 bytes verbatim!
                    let text = plan.strings.get(global_str_id as usize).unwrap_or("");
                    out.u8(Opcode::Str as u8);
                    out.u8(0x00); // verbatim authority/control string tag
                    out.string(text);
                }
            }
            Opcode::Send => {
                let mut_idx = r.u32()?;
                let src_idx = r.u32()?;
                let arity = r.u16()?;
                let src_text =
                    resolve_str(plan, def_id, imp, src_idx, site.table, site.row, site.field)?;
                out.u8(Opcode::Send as u8);
                out.u32(mut_idx);
                out.string(src_text);
                out.u16(arity);
            }
            Opcode::Command => {
                let cmd_idx = r.u32()?;
                let arity = r.u16()?;
                let cmd_text =
                    resolve_str(plan, def_id, imp, cmd_idx, site.table, site.row, site.field)?;
                out.u8(Opcode::Command as u8);
                out.string(cmd_text);
                out.u16(arity);
            }
            _ => {
                let op_end = {
                    let start = r.position();
                    for operand in op.operands() {
                        match operand {
                            Operand::U8 | Operand::Enum(_) => {
                                r.u8()?;
                            }
                            Operand::U16 => {
                                r.u16()?;
                            }
                            Operand::U32 | Operand::Str | Operand::Idx(_) => {
                                r.u32()?;
                            }
                            Operand::F64 => {
                                r.f64()?;
                            }
                        }
                    }
                    let end = r.position();
                    (start, end)
                };
                out.u8(b);
                out.bytes(&bytes[op_end.0..op_end.1]);
            }
        }
        let _ = pc;
    }

    Ok(DisplayRelocatedBody {
        normalized_bytes: out.into_vec(),
        display_strings,
    })
}

/// Return the byte offsets of every display-only `Opcode::Str` instruction's opcode PC
/// (whose 4-byte `StrId` operand lies at `pc + 1..pc + 5`) inside `site`'s bytecode
/// (`LLP 1229.003` D2.4, shared between `mode1_sha256` and `engine/core-link`).
pub fn display_only_str_pcs_for_site(
    plan: &Plan,
    def_id: u32,
    s: &DefSlices,
    imp: &DefImportsTable,
    site: CodeSite,
    analysis: &DisplaySinkAnalysis,
) -> Result<BTreeSet<usize>, PlanError> {
    let site_is_display_sink = match site.table {
        "bindings" => plan
            .bindings
            .get(site.row as usize)
            .is_some_and(|b| is_display_sink_binding(b.kind, b.id)),
        "derives" => {
            let local_d = site.row.saturating_sub(s.derives.0 as u32);
            analysis.display_only_derives.contains(&(def_id, local_d))
        }
        _ => false,
    };
    if !site_is_display_sink {
        return Ok(BTreeSet::new());
    }
    let bytes = plan.code_in_def(def_id, site.code);
    let flow = analyze_body_flow(plan, def_id, imp, bytes, true)?;
    let mut pcs = BTreeSet::new();
    let mut r = Reader::new(bytes);
    let mut str_occ = 0usize;
    while !r.is_empty() {
        let pc = r.position();
        let b = r.u8()?;
        let op = Opcode::from_wire(b).ok_or(PlanError::BadReference {
            table: site.table,
            row: site.row,
            field: site.field,
        })?;
        if op == Opcode::Str {
            let _ = r.u32()?;
            if flow.display_only_str_occs.contains(&str_occ) {
                pcs.insert(pc);
            }
            str_occ += 1;
        } else {
            for operand in op.operands() {
                match operand {
                    Operand::U8 | Operand::Enum(_) => {
                        r.u8()?;
                    }
                    Operand::U16 => {
                        r.u16()?;
                    }
                    Operand::U32 | Operand::Str | Operand::Idx(_) => {
                        r.u32()?;
                    }
                    Operand::F64 => {
                        r.f64()?;
                    }
                }
            }
        }
    }
    Ok(pcs)
}
