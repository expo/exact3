//! Pass 5: Shape specialization for object literals (`NewObjectInit`) and closed-world
//! non-derived class instantiation (`NewClassInst` and `NewClassInstSym`).
use super::direct_calls::{KnownVal, ProgramFacts};
use super::ir::{Cfg, Inst, OptProgram};
use exact_js_vm_api::bytecode::Op;
use std::collections::{BTreeMap, BTreeSet};

pub fn run(prog: &mut OptProgram) {
    let facts = ProgramFacts::analyze(prog);
    specialize_class_instantiations(prog, &facts);
    fold_object_literal_inits(prog);
}

#[derive(Clone, Copy, Debug)]
enum FieldValExpr {
    Undef,
    Null,
    Bool(bool),
    Int(i32),
    Const(u32),
    Global(u32),
    CtorArg(usize),
}

#[derive(Clone, Debug)]
struct ClassSpec {
    string_fields: Vec<(u32, FieldValExpr)>, // (key_const_idx, value_expr)
    sym_field: Option<(u32, FieldValExpr)>,  // (sym_key_global, value_expr)
}

fn specialize_class_instantiations(prog: &mut OptProgram, facts: &ProgramFacts) {
    let specs = analyze_classes(prog, facts);
    if specs.is_empty() {
        return;
    }

    let nfuncs = prog.functions.len();
    for fi in 0..nfuncs {
        if prog.functions[fi].name == "__init__" || prog.functions[fi].reg_count > 3600 {
            continue;
        }
        rewrite_class_news_in_func(prog, fi, &specs);
    }
}

/// Finds non-derived classes stored into single-store globals whose initializer + constructor
/// can be lowered to a single `NewClassInst` or `NewClassInstSym`.
fn analyze_classes(prog: &OptProgram, facts: &ProgramFacts) -> BTreeMap<usize, ClassSpec> {
    let mut specs = BTreeMap::new();
    let nglobals = prog.globals as usize;

    // Count non-sentinel stores per global so we only specialize immutable class globals.
    let mut store_count = vec![0u32; nglobals];
    let mut class_def_site: BTreeMap<usize, (usize, usize, usize)> = BTreeMap::new(); // g -> (fi, def_pc, store_pc)

    for (fi, f) in prog.functions.iter().enumerate() {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        for &(start, end) in &cfg.ranges {
            let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
            for pc in start..end {
                let inst = f.code[pc];
                if inst.op == Op::StoreGlobal {
                    let g = inst.args[0] as usize;
                    let is_sentinel = trace_def(&f.code, &def_pc, inst.args[1], start)
                        .is_some_and(|(_, s)| s.op == Op::LoadGlobal && s.args[1] == 3);
                    if !is_sentinel && g >= 5 && g < nglobals {
                        store_count[g] += 1;
                        if let Some((dpc, dinst)) = trace_def(&f.code, &def_pc, inst.args[1], start)
                        {
                            if dinst.op == Op::Call && dinst.args[3] == 3 {
                                if let Some((_, cg)) =
                                    trace_def(&f.code, &def_pc, dinst.args[1], start)
                                {
                                    if cg.op == Op::CoreGlobal
                                        && prog.string_const(cg.args[1])
                                            == Some(b"\0classDefinition")
                                    {
                                        class_def_site.insert(g, (fi, dpc, pc));
                                    }
                                }
                            }
                        }
                    }
                }
                inst.for_each_def(|d| {
                    if (d as usize) < nregs {
                        def_pc[d as usize] = Some(pc);
                    }
                });
            }
        }
    }

    for (g, (def_fi, def_pc, store_pc)) in class_def_site {
        if store_count[g] != 1 {
            continue;
        }
        let f = &prog.functions[def_fi];
        let cfg = Cfg::build(f);
        let bi = cfg.inst_block[def_pc];
        let (bstart, bend) = cfg.ranges[bi];
        let scan_end = store_pc.min(bend);
        let nregs = f.reg_count as usize;

        let mut def_map: Vec<Option<usize>> = vec![None; nregs];
        for pc in bstart..def_pc {
            f.code[pc].for_each_def(|d| {
                if (d as usize) < nregs {
                    def_map[d as usize] = Some(pc);
                }
            });
        }
        let def_call = f.code[def_pc];
        let cls_reg = def_call.args[0];
        let span = def_call.args[2];
        // Non-derived class: arg0 = ctor (or undef), arg1 = parent (undef), arg2 = name.
        let parent_undef = trace_def(&f.code, &def_map, span + 1, bstart)
            .is_some_and(|(_, i)| i.op == Op::LoadUndef);
        if !parent_undef {
            continue;
        }
        let ctor_fi = match trace_def(&f.code, &def_map, span, bstart) {
            Some((_, i)) if i.op == Op::NewClosure => Some(i.args[1] as usize),
            Some((_, i)) if i.op == Op::LoadUndef => None,
            _ => continue,
        };

        // Scan only this class's body (`def_pc..scan_end`) for `\0classInitializer(cls_reg, init)`
        // and any `\0classMethod` defining a setter or private method/accessor on this class.
        let mut init_fi: Option<usize> = None;
        let mut init_uv_globals: Vec<Option<u32>> = Vec::new();
        let mut has_private_elem = false;
        let mut proto_setter_keys = BTreeSet::new();

        for pc in def_pc..scan_end {
            let inst = f.code[pc];
            if inst.op == Op::Call {
                if let Some((_, cg)) = trace_def(&f.code, &def_map, inst.args[1], bstart) {
                    if cg.op == Op::CoreGlobal {
                        match prog.string_const(cg.args[1]) {
                            Some(b"\0classInitializer") if inst.args[3] == 2 => {
                                let cspan = inst.args[2];
                                let same_cls = trace_def(&f.code, &def_map, cspan, bstart)
                                    .is_some_and(|(p, _)| p == def_pc);
                                if same_cls {
                                    if let Some((_, nc)) =
                                        trace_def(&f.code, &def_map, cspan + 1, bstart)
                                    {
                                        if nc.op == Op::NewClosure {
                                            init_fi = Some(nc.args[1] as usize);
                                            let uv_s = nc.args[2];
                                            let uv_c = nc.args[3];
                                            init_uv_globals = (uv_s..uv_s + uv_c)
                                                .map(|ur| {
                                                    trace_symbol_global(
                                                        prog, &f.code, &def_map, ur, bstart, facts,
                                                    )
                                                })
                                                .collect();
                                        }
                                    }
                                }
                            }
                            Some(b"\0classMethod") if inst.args[3] == 5 => {
                                let mspan = inst.args[2];
                                // Check whether this method belongs to this class (owner == cls_reg
                                // or owner == GetProp(cls_reg, "prototype")).
                                let belongs_to_cls = trace_def(&f.code, &def_map, mspan, bstart)
                                    .is_some_and(|(p, mi)| {
                                        p == def_pc
                                            || (matches!(mi.op, Op::GetProp | Op::GetSlot)
                                                && prog.string_const(mi.args[2])
                                                    == Some(b"prototype")
                                                && trace_def(&f.code, &def_map, mi.args[1], bstart)
                                                    .is_some_and(|(cp, _)| cp == def_pc))
                                    });
                                if belongs_to_cls {
                                    // placement != 0 marks a private static/instance method or accessor.
                                    let non_public =
                                        trace_def(&f.code, &def_map, mspan + 4, bstart).is_none_or(
                                            |(_, pl)| pl.op != Op::LoadInt || pl.args[1] != 0,
                                        );
                                    if non_public {
                                        has_private_elem = true;
                                    }
                                    // kind == 2 is setter.
                                    if trace_def(&f.code, &def_map, mspan + 3, bstart)
                                        .is_some_and(|(_, k)| k.op == Op::LoadInt && k.args[1] == 2)
                                    {
                                        if let Some((_, nm)) =
                                            trace_def(&f.code, &def_map, mspan + 1, bstart)
                                        {
                                            if nm.op == Op::LoadConst {
                                                if let Some(bytes) = prog.string_const(nm.args[1]) {
                                                    proto_setter_keys.insert(bytes.to_vec());
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            inst.for_each_def(|d| {
                if (d as usize) < nregs {
                    def_map[d as usize] = Some(pc);
                }
            });
        }
        if has_private_elem {
            continue;
        }
        let _ = cls_reg;

        // Parse class field initializer (`init_fi`) if present.
        let mut string_fields: Vec<(u32, FieldValExpr)> = Vec::new();
        let mut sym_field: Option<(u32, FieldValExpr)> = None;
        let mut ok = true;

        if let Some(ifi) = init_fi {
            if !parse_initializer(
                prog,
                ifi,
                &init_uv_globals,
                facts,
                &mut string_fields,
                &mut sym_field,
            ) {
                ok = false;
            }
        }
        if !ok {
            continue;
        }

        // Parse constructor (`ctor_fi`) if present.
        if let Some(cfi) = ctor_fi {
            if !parse_constructor(prog, cfi, facts, &proto_setter_keys, &mut string_fields) {
                continue;
            }
        }

        // Check duplicate string keys & limits (`NewClassInstSym` requires < 16 string fields).
        if string_fields.len() > 12 {
            continue;
        }
        let mut seen_names = BTreeSet::new();
        if string_fields.iter().any(|&(k, _)| {
            prog.string_const(k)
                .is_none_or(|b| b == b"__proto__" || !seen_names.insert(b))
        }) {
            continue;
        }

        specs.insert(
            g,
            ClassSpec {
                string_fields,
                sym_field,
            },
        );
    }

    specs
}

fn trace_def(
    code: &[Inst],
    def_pc: &[Option<usize>],
    mut r: u32,
    block_start: usize,
) -> Option<(usize, Inst)> {
    for _ in 0..16 {
        let pc = (*def_pc.get(r as usize)?)?;
        if pc < block_start {
            return None;
        }
        let inst = code[pc];
        if inst.op == Op::Move {
            r = inst.args[1];
            continue;
        }
        return Some((pc, inst));
    }
    None
}

/// Traces a captured computed-key register back through `\0propertyKey(LoadGlobal(g))` where `g`
/// is an immutable global holding a `SymbolVal`.
fn trace_symbol_global(
    prog: &OptProgram,
    code: &[Inst],
    def_pc: &[Option<usize>],
    reg: u32,
    block_start: usize,
    facts: &ProgramFacts,
) -> Option<u32> {
    let (_, inst) = trace_def(code, def_pc, reg, block_start)?;
    if inst.op == Op::LoadGlobal {
        let g = inst.args[1] as usize;
        if g >= 5
            && g < facts.global_val.len()
            && facts.global_val[g] == KnownVal::SymbolVal
            && facts.global_guaranteed_init[g]
        {
            return Some(g as u32);
        }
        return None;
    }
    if inst.op == Op::Call && inst.args[3] == 1 {
        let (_, cg) = trace_def(code, def_pc, inst.args[1], block_start)?;
        if cg.op == Op::CoreGlobal && prog.string_const(cg.args[1]) == Some(b"\0propertyKey") {
            return trace_symbol_global(prog, code, def_pc, inst.args[2], block_start, facts);
        }
    }
    None
}

fn parse_initializer(
    prog: &OptProgram,
    ifi: usize,
    uv_globals: &[Option<u32>],
    facts: &ProgramFacts,
    string_fields: &mut Vec<(u32, FieldValExpr)>,
    sym_field: &mut Option<(u32, FieldValExpr)>,
) -> bool {
    let f = &prog.functions[ifi];
    if !f.handlers.is_empty() || f.code.len() > 160 {
        return false;
    }
    let nregs = f.reg_count as usize;
    let mut vals: Vec<Option<FieldValExpr>> = vec![None; nregs];
    let mut is_this = vec![false; nregs];
    let mut is_public_field = vec![false; nregs];
    let mut is_prop_key = vec![false; nregs];
    let mut reg_sym_global: Vec<Option<u32>> = vec![None; nregs];
    if nregs > 0 {
        is_this[0] = true;
    }

    for &inst in &f.code {
        match inst.op {
            Op::CheckFuel | Op::CheckBinding => {}
            Op::LoadUndef => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Undef);
                is_this[d] = false;
                is_public_field[d] = false;
                is_prop_key[d] = false;
                reg_sym_global[d] = None;
            }
            Op::LoadNull => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Null);
                is_this[d] = false;
                is_public_field[d] = false;
                is_prop_key[d] = false;
                reg_sym_global[d] = None;
            }
            Op::LoadBool => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Bool(inst.args[1] != 0));
                is_this[d] = false;
                is_public_field[d] = false;
                is_prop_key[d] = false;
                reg_sym_global[d] = None;
            }
            Op::LoadInt => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Int(inst.args[1] as i32));
                is_this[d] = false;
                is_public_field[d] = false;
                is_prop_key[d] = false;
                reg_sym_global[d] = None;
            }
            Op::LoadConst => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Const(inst.args[1]));
                is_this[d] = false;
                is_public_field[d] = false;
                is_prop_key[d] = false;
                reg_sym_global[d] = None;
            }
            Op::LoadGlobal => {
                let d = inst.args[0] as usize;
                let g = inst.args[1] as usize;
                if g >= 5
                    && g < facts.global_guaranteed_init.len()
                    && facts.global_guaranteed_init[g]
                {
                    vals[d] = Some(FieldValExpr::Global(g as u32));
                    reg_sym_global[d] = if facts.global_val[g] == KnownVal::SymbolVal {
                        Some(g as u32)
                    } else {
                        None
                    };
                } else {
                    return false;
                }
                is_this[d] = false;
                is_public_field[d] = false;
                is_prop_key[d] = false;
            }
            Op::LoadUpvalue => {
                let d = inst.args[0] as usize;
                let u = inst.args[1] as usize;
                let Some(Some(sg)) = uv_globals.get(u).copied() else {
                    return false;
                };
                vals[d] = Some(FieldValExpr::Global(sg));
                reg_sym_global[d] = Some(sg);
                is_this[d] = false;
                is_public_field[d] = false;
                is_prop_key[d] = false;
            }
            Op::Move => {
                let (d, s) = (inst.args[0] as usize, inst.args[1] as usize);
                vals[d] = vals[s];
                is_this[d] = is_this[s];
                is_public_field[d] = is_public_field[s];
                is_prop_key[d] = is_prop_key[s];
                reg_sym_global[d] = reg_sym_global[s];
            }
            Op::CoreGlobal => {
                let d = inst.args[0] as usize;
                is_public_field[d] = prog.string_const(inst.args[1]) == Some(b"\0publicField");
                is_prop_key[d] = prog.string_const(inst.args[1]) == Some(b"\0propertyKey");
                if !is_public_field[d] && !is_prop_key[d] {
                    return false;
                }
                vals[d] = None;
                is_this[d] = false;
                reg_sym_global[d] = None;
            }
            Op::Call if inst.args[3] == 1 && is_prop_key[inst.args[1] as usize] => {
                let span = inst.args[2] as usize;
                let d = inst.args[0] as usize;
                if let Some(sg) = reg_sym_global[span] {
                    vals[d] = Some(FieldValExpr::Global(sg));
                    reg_sym_global[d] = Some(sg);
                    is_this[d] = false;
                    is_public_field[d] = false;
                    is_prop_key[d] = false;
                } else if let Some(FieldValExpr::Const(kci)) = vals[span] {
                    if prog.string_const(kci).is_some() {
                        vals[d] = Some(FieldValExpr::Const(kci));
                        reg_sym_global[d] = None;
                        is_this[d] = false;
                        is_public_field[d] = false;
                        is_prop_key[d] = false;
                    } else {
                        return false;
                    }
                } else {
                    return false;
                }
            }
            Op::Call if inst.args[3] == 3 && is_public_field[inst.args[1] as usize] => {
                let span = inst.args[2] as usize;
                if !is_this[span] {
                    return false;
                }
                let Some(vexpr) = vals[span + 2] else {
                    return false;
                };
                if let Some(FieldValExpr::Const(kci)) = vals[span + 1] {
                    if prog.string_const(kci).is_some() {
                        if let Some(pos) = string_fields.iter().position(|&(k, _)| k == kci) {
                            string_fields[pos].1 = vexpr;
                        } else {
                            string_fields.push((kci, vexpr));
                        }
                    } else {
                        return false;
                    }
                } else if let Some(sym_g) = reg_sym_global[span + 1] {
                    if sym_field.is_some() {
                        return false; // Only up to 1 symbol field supported.
                    }
                    *sym_field = Some((sym_g, vexpr));
                } else {
                    return false;
                }
                let d = inst.args[0] as usize;
                vals[d] = None;
                is_this[d] = false;
                is_public_field[d] = false;
                reg_sym_global[d] = None;
            }
            Op::Return => return true,
            _ => return false,
        }
    }
    false
}

fn parse_constructor(
    prog: &OptProgram,
    cfi: usize,
    facts: &ProgramFacts,
    proto_setter_keys: &BTreeSet<Vec<u8>>,
    string_fields: &mut Vec<(u32, FieldValExpr)>,
) -> bool {
    let f = &prog.functions[cfi];
    if !f.handlers.is_empty() || f.code.len() > 80 {
        return false;
    }
    let nregs = f.reg_count as usize;
    let mut vals: Vec<Option<FieldValExpr>> = vec![None; nregs];
    let mut is_this = vec![false; nregs];
    if nregs > 0 {
        is_this[0] = true;
    }
    for r in 1..nregs {
        vals[r] = Some(FieldValExpr::CtorArg(r - 1));
    }

    for &inst in &f.code {
        match inst.op {
            Op::CheckFuel | Op::CheckBinding => {}
            Op::LoadUndef => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Undef);
                is_this[d] = false;
            }
            Op::LoadNull => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Null);
                is_this[d] = false;
            }
            Op::LoadBool => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Bool(inst.args[1] != 0));
                is_this[d] = false;
            }
            Op::LoadInt => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Int(inst.args[1] as i32));
                is_this[d] = false;
            }
            Op::LoadConst => {
                let d = inst.args[0] as usize;
                vals[d] = Some(FieldValExpr::Const(inst.args[1]));
                is_this[d] = false;
            }
            Op::LoadGlobal => {
                let d = inst.args[0] as usize;
                let g = inst.args[1] as usize;
                if g >= 5
                    && g < facts.global_guaranteed_init.len()
                    && facts.global_guaranteed_init[g]
                {
                    vals[d] = Some(FieldValExpr::Global(g as u32));
                } else {
                    return false;
                }
                is_this[d] = false;
            }
            Op::Move => {
                let (d, s) = (inst.args[0] as usize, inst.args[1] as usize);
                vals[d] = vals[s];
                is_this[d] = is_this[s];
            }
            Op::SetProp | Op::SetSlot => {
                if !is_this[inst.args[0] as usize] {
                    return false;
                }
                let kci = inst.args[1];
                let Some(kbytes) = prog.string_const(kci) else {
                    return false;
                };
                if proto_setter_keys.contains(kbytes) {
                    return false;
                }
                let Some(vexpr) = vals[inst.args[2] as usize] else {
                    return false;
                };
                if let Some(pos) = string_fields
                    .iter()
                    .position(|&(k, _)| prog.string_const(k) == Some(kbytes))
                {
                    string_fields[pos].1 = vexpr;
                } else {
                    string_fields.push((kci, vexpr));
                }
            }
            Op::Return => {
                // Constructor must return primitive (`undefined`), not an object override.
                return matches!(
                    vals[inst.args[0] as usize],
                    Some(
                        FieldValExpr::Undef
                            | FieldValExpr::Null
                            | FieldValExpr::Bool(_)
                            | FieldValExpr::Int(_)
                    )
                );
            }
            _ => return false,
        }
    }
    false
}

fn rewrite_class_news_in_func(
    prog: &mut OptProgram,
    fi: usize,
    specs: &BTreeMap<usize, ClassSpec>,
) {
    struct NewSite {
        call_pc: usize,
        dst: u32,
        cls_reg: u32,
        class_global: usize,
        arg_regs: Vec<u32>,
        /// Immediately following `SetProp(dst, k, v)` in the same block that overwrite known
        /// fields of `spec.string_fields`, folded directly into the constructor values!
        folded_sets: Vec<(usize, usize, u32)>, // (set_pc, field_slot, val_reg)
    }

    let f = &prog.functions[fi];
    let cfg = Cfg::build(f);
    let nregs = f.reg_count as usize;
    let mut sites: Vec<NewSite> = Vec::new();
    let mut consumed_pcs = BTreeSet::new();

    for &(start, end) in &cfg.ranges {
        let mut is_construct = vec![false; nregs];
        let mut reg_global: Vec<Option<usize>> = vec![None; nregs];

        for pc in start..end {
            let inst = f.code[pc];
            if inst.op == Op::Call && inst.args[3] >= 2 && is_construct[inst.args[1] as usize] {
                let span = inst.args[2];
                let count = inst.args[3];
                let g0 = reg_global[span as usize];
                let g1 = reg_global[(span + 1) as usize];
                if let (Some(g), Some(g_nt)) = (g0, g1) {
                    if g == g_nt {
                        if let Some(spec) = specs.get(&g) {
                            let dst = inst.args[0];
                            let arg_regs: Vec<u32> = (span + 2..span + count).collect();

                            // Look ahead in the same block for immediate `SetProp(dst, key, val)`
                            // writes to existing string fields of `spec` (e.g.
                            // `effect.effect_instruction_i0 = self; effect.effect_instruction_i1 = f;`).
                            let mut folded_sets = Vec::new();
                            let mut p = pc + 1;
                            while p < end {
                                let next = f.code[p];
                                // Stop if next reads `dst` in any non-SetProp-receiver position or escapes `dst`.
                                if matches!(next.op, Op::SetProp | Op::SetSlot)
                                    && next.args[0] == dst
                                    && next.args[2] != dst
                                {
                                    if let Some(kb) = prog.string_const(next.args[1]) {
                                        if let Some(slot) = spec
                                            .string_fields
                                            .iter()
                                            .position(|&(k, _)| prog.string_const(k) == Some(kb))
                                        {
                                            folded_sets.push((p, slot, next.args[2]));
                                            p += 1;
                                            continue;
                                        }
                                    }
                                    break;
                                }
                                // Allow pure value-computing instructions that don't use or clobber `dst`
                                // (or any arg/folded val reg) ONLY if they have no side effects.
                                let uses_dst = {
                                    let mut u = false;
                                    next.for_each_use(|r| {
                                        if r == dst {
                                            u = true;
                                        }
                                    });
                                    u
                                };
                                let defs_dst = {
                                    let mut d = false;
                                    next.for_each_def(|r| {
                                        if r == dst {
                                            d = true;
                                        }
                                    });
                                    d
                                };
                                if uses_dst || defs_dst || !next.is_dce_removable() {
                                    break;
                                }
                                p += 1;
                            }
                            // Only fold a SetProp if all registers used by earlier args and folded
                            // sets are still unmodified at the last folded SetProp!
                            if !folded_sets.is_empty() {
                                let last_pc = folded_sets.last().unwrap().0;
                                let mut safe =
                                    !reg_written_between(&f.code, pc + 1, last_pc + 1, span);
                                for &ar in &arg_regs {
                                    if reg_written_between(&f.code, pc + 1, last_pc + 1, ar) {
                                        safe = false;
                                    }
                                }
                                for &(spc, _, vr) in &folded_sets {
                                    if reg_written_between(&f.code, spc + 1, last_pc + 1, vr) {
                                        safe = false;
                                    }
                                }
                                if !safe {
                                    folded_sets.clear();
                                }
                            }
                            for &(spc, _, _) in &folded_sets {
                                consumed_pcs.insert(spc);
                            }
                            sites.push(NewSite {
                                call_pc: pc,
                                dst,
                                cls_reg: span,
                                class_global: g,
                                arg_regs,
                                folded_sets,
                            });
                        }
                    }
                }
            }

            if inst.op == Op::CoreGlobal {
                let d = inst.args[0] as usize;
                is_construct[d] = prog.string_const(inst.args[1]) == Some(b"\0construct");
                reg_global[d] = None;
            } else if inst.op == Op::LoadGlobal {
                let d = inst.args[0] as usize;
                is_construct[d] = false;
                reg_global[d] = Some(inst.args[1] as usize);
            } else if inst.op == Op::Move {
                let (d, s) = (inst.args[0] as usize, inst.args[1] as usize);
                is_construct[d] = is_construct[s];
                reg_global[d] = reg_global[s];
            } else {
                inst.for_each_def(|d| {
                    let d = d as usize;
                    if d < nregs {
                        is_construct[d] = false;
                        reg_global[d] = None;
                    }
                });
            }
        }
    }

    if sites.is_empty() {
        return;
    }

    // Intern all needed shapes first.
    let mut shape_ids: BTreeMap<usize, u32> = BTreeMap::new();
    for s in &sites {
        let spec = &specs[&s.class_global];
        shape_ids.entry(s.class_global).or_insert_with(|| {
            let keys: Vec<u32> = spec.string_fields.iter().map(|&(k, _)| k).collect();
            prog.intern_shape(keys)
        });
    }

    // Find max span needed for staging contiguous values.
    let max_span = sites
        .iter()
        .map(|s| {
            let spec = &specs[&s.class_global];
            spec.string_fields.len() + if spec.sym_field.is_some() { 2 } else { 0 }
        })
        .max()
        .unwrap_or(0) as u32;

    let f = &mut prog.functions[fi];
    if f.reg_count + max_span > 3900 {
        return;
    }
    let stage_base = f.reg_count;
    f.reg_count += max_span;

    // Map either `call_pc` (if no folded sets) or `last_folded_pc` (if folded sets exist) to emit
    // the `NewClassInst`/`NewClassInstSym`.
    let mut emit_at: BTreeMap<usize, usize> = BTreeMap::new();
    let mut skip_pcs: BTreeSet<usize> = consumed_pcs;
    for (idx, s) in sites.iter().enumerate() {
        if let Some(&(last_pc, _, _)) = s.folded_sets.last() {
            skip_pcs.insert(s.call_pc);
            emit_at.insert(last_pc, idx);
        } else {
            emit_at.insert(s.call_pc, idx);
        }
    }

    let old_len = f.code.len();
    let mut old_to_new = vec![0u32; old_len + 1];
    let mut new_code = Vec::with_capacity(old_len + sites.len() * 10);
    let mut fixups: Vec<(usize, usize)> = Vec::new();

    for (pc, &inst) in f.code.iter().enumerate() {
        old_to_new[pc] = new_code.len() as u32;
        if let Some(&idx) = emit_at.get(&pc) {
            let s = &sites[idx];
            let spec = &specs[&s.class_global];
            let shape_id = shape_ids[&s.class_global];
            let mut overrides: BTreeMap<usize, u32> = BTreeMap::new();
            for &(_, slot, vr) in &s.folded_sets {
                overrides.insert(slot, vr);
            }

            let mut cur = stage_base;
            if let Some((sym_g, sym_val)) = spec.sym_field {
                new_code.push(Inst::new(Op::LoadGlobal, &[cur, sym_g]));
                cur += 1;
                emit_field_expr(&mut new_code, cur, sym_val, &s.arg_regs);
                cur += 1;
            }
            for (slot, &(_, fexpr)) in spec.string_fields.iter().enumerate() {
                if let Some(&vr) = overrides.get(&slot) {
                    new_code.push(Inst::new(Op::Move, &[cur, vr]));
                } else {
                    emit_field_expr(&mut new_code, cur, fexpr, &s.arg_regs);
                }
                cur += 1;
            }
            let total_count = cur - stage_base;
            let op = if spec.sym_field.is_some() {
                Op::NewClassInstSym
            } else {
                Op::NewClassInst
            };
            new_code.push(Inst::new(
                op,
                &[s.dst, s.cls_reg, shape_id, stage_base, total_count],
            ));
            continue;
        }
        if skip_pcs.contains(&pc) {
            continue;
        }
        let npc = new_code.len();
        new_code.push(inst);
        if let Some(t) = inst.target() {
            fixups.push((npc, t as usize));
        }
    }
    old_to_new[old_len] = new_code.len() as u32;
    for (npc, old_t) in fixups {
        new_code[npc].set_target(old_to_new[old_t]);
    }
    for h in &mut f.handlers {
        h.start = old_to_new[h.start as usize];
        h.end = old_to_new[h.end as usize];
        h.handler_pc = old_to_new[h.handler_pc as usize];
    }
    f.code = new_code;
}

fn emit_field_expr(out: &mut Vec<Inst>, dst: u32, expr: FieldValExpr, arg_regs: &[u32]) {
    match expr {
        FieldValExpr::Undef => out.push(Inst::new(Op::LoadUndef, &[dst])),
        FieldValExpr::Null => out.push(Inst::new(Op::LoadNull, &[dst])),
        FieldValExpr::Bool(b) => out.push(Inst::new(Op::LoadBool, &[dst, u32::from(b)])),
        FieldValExpr::Int(i) => out.push(Inst::new(Op::LoadInt, &[dst, i as u32])),
        FieldValExpr::Const(ci) => out.push(Inst::new(Op::LoadConst, &[dst, ci])),
        FieldValExpr::Global(g) => out.push(Inst::new(Op::LoadGlobal, &[dst, g])),
        FieldValExpr::CtorArg(i) => {
            if let Some(&r) = arg_regs.get(i) {
                out.push(Inst::new(Op::Move, &[dst, r]));
            } else {
                out.push(Inst::new(Op::LoadUndef, &[dst]));
            }
        }
    }
}

fn reg_written_between(code: &[Inst], start: usize, end: usize, reg: u32) -> bool {
    for inst in &code[start..end] {
        let mut written = false;
        inst.for_each_def(|d| {
            if d == reg {
                written = true;
            }
        });
        if written {
            return true;
        }
    }
    false
}

/// Folds `r = NewObject(shape)` followed by immediate `SetProp(r, k, v)` initializers in the same
/// basic block into a single `NewObjectInit(r, full_shape, span, count)`.
fn fold_object_literal_inits(prog: &mut OptProgram) {
    let nfuncs = prog.functions.len();
    for fi in 0..nfuncs {
        if prog.functions[fi].name == "__init__" || prog.functions[fi].reg_count > 3800 {
            continue;
        }
        fold_obj_inits_in_func(prog, fi);
    }
}

fn fold_obj_inits_in_func(prog: &mut OptProgram, fi: usize) {
    struct ObjInit {
        alloc_pc: usize,
        last_set_pc: usize,
        obj_reg: u32,
        keys: Vec<u32>,
        vals: Vec<Option<u32>>, // None => undef
        set_pcs: Vec<usize>,
    }

    let f = &prog.functions[fi];
    let cfg = Cfg::build(f);
    let mut inits: Vec<ObjInit> = Vec::new();

    for &(start, end) in &cfg.ranges {
        let mut pc = start;
        while pc < end {
            let inst = f.code[pc];
            if inst.op != Op::NewObject {
                pc += 1;
                continue;
            }
            let obj = inst.args[0];
            let shape = &prog.shapes[inst.args[1] as usize];
            let mut keys: Vec<u32> = shape.clone();
            let mut vals: Vec<Option<u32>> = vec![None; keys.len()];
            let mut set_pcs = Vec::new();
            let ok = keys
                .iter()
                .all(|&k| prog.string_const(k) != Some(b"__proto__"));
            if !ok {
                pc += 1;
                continue;
            }
            // Scan forward while `obj` is not read/escaped and only initialized by `SetProp`.
            let mut p = pc + 1;
            let mut getter_regs = BTreeSet::new();
            while p < end {
                let ins = f.code[p];
                if ins.op == Op::Getter {
                    getter_regs.insert(ins.args[0]);
                } else {
                    ins.for_each_def(|d| {
                        getter_regs.remove(&d);
                    });
                }
                if matches!(ins.op, Op::SetProp | Op::SetSlot)
                    && ins.args[0] == obj
                    && ins.args[2] != obj
                {
                    let kci = ins.args[1];
                    let vr = ins.args[2];
                    if getter_regs.contains(&vr)
                        || prog.string_const(kci).is_none_or(|b| b == b"__proto__")
                    {
                        break;
                    }
                    let kb = prog.string_const(kci).unwrap();
                    if let Some(pos) = keys.iter().position(|&k| prog.string_const(k) == Some(kb)) {
                        vals[pos] = Some(vr);
                    } else {
                        keys.push(kci);
                        vals.push(Some(vr));
                    }
                    set_pcs.push(p);
                    p += 1;
                    continue;
                }
                let mut touches_obj = false;
                ins.for_each_use(|u| {
                    if u == obj {
                        touches_obj = true;
                    }
                });
                ins.for_each_def(|d| {
                    if d == obj {
                        touches_obj = true;
                    }
                });
                // Stop if `obj` is used/redefined, or if an instruction can throw/mutate externally
                // (so an error before a later property keeps observable order — wait: if we emit
                // `NewObjectInit` at `last_set_pc`, all property value expressions ALREADY ran in
                // exact order before `last_set_pc`! We just must ensure no earlier value reg is
                // overwritten before `last_set_pc`, and `obj` wasn't observed before `last_set_pc`!).
                if touches_obj || ins.is_branch() || ins.is_terminator() {
                    break;
                }
                p += 1;
            }
            if !set_pcs.is_empty() && keys.len() <= 12 {
                let last_set_pc = *set_pcs.last().unwrap();
                // Verify every value register recorded at its SetProp is still unmodified up to last_set_pc.
                // Map each key's last SetProp pc.
                let mut val_safe = true;
                for (i, &spc) in set_pcs.iter().enumerate() {
                    let vr = f.code[spc].args[2];
                    let _ = i;
                    if reg_written_between(&f.code, spc + 1, last_set_pc + 1, vr) {
                        val_safe = false;
                        break;
                    }
                }
                if val_safe {
                    inits.push(ObjInit {
                        alloc_pc: pc,
                        last_set_pc,
                        obj_reg: obj,
                        keys,
                        vals,
                        set_pcs,
                    });
                    pc = last_set_pc + 1;
                    continue;
                }
            }
            pc += 1;
        }
    }

    if inits.is_empty() {
        return;
    }

    let mut shape_ids = Vec::with_capacity(inits.len());
    let mut max_span = 0usize;
    for init in &inits {
        max_span = max_span.max(init.keys.len());
        shape_ids.push(prog.intern_shape(init.keys.clone()));
    }

    let f = &mut prog.functions[fi];
    if f.reg_count + max_span as u32 > 3900 {
        return;
    }
    let stage_base = f.reg_count;
    f.reg_count += max_span as u32;

    let mut skip_pcs = BTreeSet::new();
    let mut emit_at: BTreeMap<usize, usize> = BTreeMap::new();
    for (idx, init) in inits.iter().enumerate() {
        skip_pcs.insert(init.alloc_pc);
        for &spc in &init.set_pcs {
            skip_pcs.insert(spc);
        }
        emit_at.insert(init.last_set_pc, idx);
    }

    let old_len = f.code.len();
    let mut old_to_new = vec![0u32; old_len + 1];
    let mut new_code = Vec::with_capacity(old_len + inits.len() * 4);
    let mut fixups: Vec<(usize, usize)> = Vec::new();

    for (pc, &inst) in f.code.iter().enumerate() {
        old_to_new[pc] = new_code.len() as u32;
        if let Some(&idx) = emit_at.get(&pc) {
            let init = &inits[idx];
            let shape_id = shape_ids[idx];
            for (i, &val) in init.vals.iter().enumerate() {
                match val {
                    Some(vr) => new_code.push(Inst::new(Op::Move, &[stage_base + i as u32, vr])),
                    None => new_code.push(Inst::new(Op::LoadUndef, &[stage_base + i as u32])),
                }
            }
            new_code.push(Inst::new(
                Op::NewObjectInit,
                &[init.obj_reg, shape_id, stage_base, init.keys.len() as u32],
            ));
            continue;
        }
        if skip_pcs.contains(&pc) {
            continue;
        }
        let npc = new_code.len();
        new_code.push(inst);
        if let Some(t) = inst.target() {
            fixups.push((npc, t as usize));
        }
    }
    old_to_new[old_len] = new_code.len() as u32;
    for (npc, old_t) in fixups {
        new_code[npc].set_target(old_to_new[old_t]);
    }
    for h in &mut f.handlers {
        h.start = old_to_new[h.start as usize];
        h.end = old_to_new[h.end as usize];
        h.handler_pc = old_to_new[h.handler_pc as usize];
    }
    f.code = new_code;
}
