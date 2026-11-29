//! Pass 2: Static closure metadata (`FunctionMeta`), whole-program binding/upvalue/return
//! analysis, direct/closure call devirtualization, and closed-world builtin fast checks.
use super::ir::{Cfg, Inst, OptFunc, OptProgram};
use exact_js_vm_api::bytecode::{Constant, FunctionMeta, Op};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinObj {
    Array,
    Number,
    Promise,
    Object,
    Symbol,
    Function,
    FunctionProto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinStatic {
    ArrayIsArray,
    NumberIsNaN,
    NumberIsFinite,
    SymbolFor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstVal {
    Int(i32),
    NumBits(u64),
    Str(u32),
    Bool(bool),
    Null,
    Undef,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownVal {
    Unknown,
    Closure(u32),
    BuiltinObj(BuiltinObj),
    BuiltinStatic(BuiltinStatic),
    Const(ConstVal),
    GlobalObj,
    SymbolVal,
    FnHelper,
    Conflict,
}

impl KnownVal {
    pub fn meet(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, x) | (x, Self::Unknown) => x,
            (a, b) if a == b => a,
            _ => Self::Conflict,
        }
    }
}

pub struct ProgramFacts {
    pub init_funcs: BTreeSet<usize>,
    pub global_val: Vec<KnownVal>,
    pub global_guaranteed_init: Vec<bool>,
    pub global_has_sentinel: Vec<bool>,
    pub upvalue_val: Vec<Vec<KnownVal>>,
    pub func_return: Vec<KnownVal>,
    pub can_call_direct: Vec<bool>,
    pub array_is_array_safe: bool,
    pub number_is_nan_safe: bool,
    pub number_is_finite_safe: bool,
    pub promise_instanceof_safe: bool,
}

/// Folds compiler-emitted `NewClosure` + `Call(\0function, ...)` sequences into static
/// `FunctionMeta` on the target `OptFunc`, removing closure metadata allocation on every
/// closure creation.
pub fn fold_closure_meta(prog: &mut OptProgram) {
    let nfuncs = prog.functions.len();
    let mut total_new_closure = vec![0u32; nfuncs];
    for f in &prog.functions {
        for inst in &f.code {
            if inst.op == Op::NewClosure {
                total_new_closure[inst.args[1] as usize] += 1;
            }
        }
    }

    // Collect candidate matches first so we can verify every NewClosure of a target function
    // agrees on the same FunctionMeta before applying.
    let mut matches = Vec::new();
    let mut matched_count = vec![0u32; nfuncs];
    let mut agreed_meta: Vec<Option<Option<FunctionMeta>>> = vec![None; nfuncs]; // None=unseen, Some(Some(m))=agreed, Some(None)=conflict

    for (fi, f) in prog.functions.iter().enumerate() {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        for &(start, end) in &cfg.ranges {
            let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
            for pc in start..end {
                let inst = f.code[pc];
                if inst.op == Op::Call && inst.args[3] == 5 {
                    if let Some(m) = match_wrap_closure(prog, f, fi, pc, start, &def_pc) {
                        let t = m.target_fi;
                        matched_count[t] += 1;
                        match agreed_meta[t] {
                            None => agreed_meta[t] = Some(Some(m.meta)),
                            Some(Some(prev)) if prev == m.meta => {}
                            _ => agreed_meta[t] = Some(None),
                        }
                        matches.push(m);
                    }
                }
                inst.for_each_def(|r| {
                    if (r as usize) < nregs {
                        def_pc[r as usize] = Some(pc);
                    }
                });
            }
        }
    }

    // Apply only where every NewClosure of `target_fi` matched identically and has no conflicting
    // existing metadata.
    for m in matches {
        let t = m.target_fi;
        if matched_count[t] != total_new_closure[t] {
            continue;
        }
        let Some(Some(meta)) = agreed_meta[t] else {
            continue;
        };
        if let Some(existing) = prog.functions[t].meta {
            if existing != meta {
                continue;
            }
        }
        prog.functions[t].meta = Some(meta);
        prog.functions[m.func_idx].code[m.call_pc] = Inst::new(Op::Move, &[m.dest_reg, m.clo_reg]);
    }
}

struct ClosureMetaMatch {
    func_idx: usize,
    call_pc: usize,
    dest_reg: u32,
    clo_reg: u32,
    target_fi: usize,
    meta: FunctionMeta,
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

fn match_wrap_closure(
    prog: &OptProgram,
    f: &OptFunc,
    fi: usize,
    call_pc: usize,
    block_start: usize,
    def_pc: &[Option<usize>],
) -> Option<ClosureMetaMatch> {
    let call = f.code[call_pc];
    let dst = call.args[0];
    let callee_reg = call.args[1];
    let span = call.args[2];

    let (_, callee_inst) = trace_def(&f.code, def_pc, callee_reg, block_start)?;
    if callee_inst.op != Op::CoreGlobal
        || prog.string_const(callee_inst.args[1]) != Some(b"\0function")
    {
        return None;
    }

    let (nc_pc, nc_inst) = trace_def(&f.code, def_pc, span, block_start)?;
    if nc_inst.op != Op::NewClosure {
        return None;
    }
    let clo_reg = nc_inst.args[0];
    let target_fi = nc_inst.args[1] as usize;

    // Ensure clo_reg was not overwritten between nc_pc and call_pc, nor passed to any
    // non-Move instruction before call_pc.
    for p in (nc_pc + 1)..call_pc {
        let ins = f.code[p];
        let mut overwritten = false;
        ins.for_each_def(|d| {
            if d == clo_reg {
                overwritten = true;
            }
        });
        if overwritten {
            return None;
        }
        if ins.op != Op::Move {
            let mut used = false;
            ins.for_each_use(|u| {
                if u == clo_reg {
                    used = true;
                }
            });
            if used {
                return None;
            }
        }
    }

    let (_, name_inst) = trace_def(&f.code, def_pc, span + 1, block_start)?;
    if name_inst.op != Op::LoadConst || prog.string_const(name_inst.args[1]).is_none() {
        return None;
    }
    let name = name_inst.args[1];

    let (_, len_inst) = trace_def(&f.code, def_pc, span + 2, block_start)?;
    let length = match len_inst.op {
        Op::LoadInt => len_inst.args[1],
        Op::LoadConst => match prog.constants.get(len_inst.args[1] as usize) {
            Some(Constant::Number(n)) if *n >= 0.0 && (*n as u32) as f64 == *n => *n as u32,
            _ => return None,
        },
        _ => return None,
    };

    let (_, src_inst) = trace_def(&f.code, def_pc, span + 3, block_start)?;
    if src_inst.op != Op::LoadConst || prog.string_const(src_inst.args[1]).is_none() {
        return None;
    }
    let source = src_inst.args[1];

    let (_, ctor_inst) = trace_def(&f.code, def_pc, span + 4, block_start)?;
    if ctor_inst.op != Op::LoadBool {
        return None;
    }
    let constructable = ctor_inst.args[1] != 0;

    Some(ClosureMetaMatch {
        func_idx: fi,
        call_pc,
        dest_reg: dst,
        clo_reg: span,
        target_fi,
        meta: FunctionMeta {
            name,
            source,
            length,
            constructable,
        },
    })
}

impl ProgramFacts {
    pub fn analyze(prog: &OptProgram) -> Self {
        let nfuncs = prog.functions.len();
        let nglobals = prog.globals as usize;

        // Identify __init__ and the top-level module body function(s) it invokes directly.
        let mut init_funcs = BTreeSet::new();
        let mut init_fi = None;
        for (fi, f) in prog.functions.iter().enumerate() {
            if f.name == "__init__" {
                init_fi = Some(fi);
                init_funcs.insert(fi);
            }
        }
        let mut module_bodies = BTreeSet::new();
        if let Some(ifi) = init_fi {
            for inst in &prog.functions[ifi].code {
                if inst.op == Op::NewClosure {
                    module_bodies.insert(inst.args[1] as usize);
                }
            }
            for &b in &module_bodies {
                init_funcs.insert(b);
            }
        }

        // Determine which functions can safely use `CallDirect` (0 captures, no LoadClosure,
        // not generator/async, no new.target/super).
        let mut special_fn = vec![false; nfuncs];
        for f in &prog.functions {
            let cfg = Cfg::build(f);
            let nregs = f.reg_count as usize;
            for &(start, end) in &cfg.ranges {
                let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
                for pc in start..end {
                    let inst = f.code[pc];
                    if inst.op == Op::Call && inst.args[3] >= 1 {
                        if let Some((_, ci)) = trace_def(&f.code, &def_pc, inst.args[1], start) {
                            if ci.op == Op::CoreGlobal {
                                if matches!(
                                    prog.string_const(ci.args[1]),
                                    Some(b"\0generatorFunction" | b"\0asyncFunction")
                                ) {
                                    if let Some(target) = trace_closure_func(
                                        prog,
                                        &f.code,
                                        &def_pc,
                                        inst.args[2],
                                        start,
                                    ) {
                                        special_fn[target] = true;
                                    }
                                }
                            }
                        }
                    }
                    inst.for_each_def(|r| {
                        if (r as usize) < nregs {
                            def_pc[r as usize] = Some(pc);
                        }
                    });
                }
            }
        }
        let mut can_call_direct = vec![false; nfuncs];
        for (fi, f) in prog.functions.iter().enumerate() {
            if f.upvalues != 0 || special_fn[fi] {
                continue;
            }
            let forbidden = f.code.iter().any(|inst| {
                inst.op == Op::LoadClosure
                    || (inst.op == Op::CoreGlobal
                        && matches!(
                            prog.string_const(inst.args[1]),
                            Some(
                                b"\0generatorStart"
                                    | b"\0asyncGeneratorStart"
                                    | b"\0asyncStart"
                                    | b"\0newTarget"
                                    | b"\0superBase"
                            )
                        ))
            });
            can_call_direct[fi] = !forbidden;
        }

        // Identify sentinel stores and non-sentinel stores for each global.
        let mut global_has_sentinel = vec![false; nglobals];
        let mut non_sentinel_stores: Vec<Vec<(usize, usize)>> = vec![Vec::new(); nglobals];
        for (fi, f) in prog.functions.iter().enumerate() {
            let cfg = Cfg::build(f);
            let nregs = f.reg_count as usize;
            for &(start, end) in &cfg.ranges {
                let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
                for pc in start..end {
                    let inst = f.code[pc];
                    if inst.op == Op::StoreGlobal {
                        let g = inst.args[0] as usize;
                        if g < nglobals {
                            let is_sentinel = trace_def(&f.code, &def_pc, inst.args[1], start)
                                .is_some_and(|(_, src)| {
                                    src.op == Op::LoadGlobal && src.args[1] == 3
                                });
                            if is_sentinel {
                                global_has_sentinel[g] = true;
                            } else {
                                non_sentinel_stores[g].push((fi, pc));
                            }
                        }
                    }
                    inst.for_each_def(|r| {
                        if (r as usize) < nregs {
                            def_pc[r as usize] = Some(pc);
                        }
                    });
                }
            }
        }

        // Determine guaranteed initialization for globals with a single non-sentinel store:
        // - If `global_has_sentinel[g]` (let/const with TDZ): any read past CheckBinding
        //   is guaranteed initialized (or throws ReferenceError before reaching the use).
        // - If no sentinel (hoisted `function` or `var`): guaranteed initialized if the single
        //   store occurs in an init function before any branch or non-\0function call.
        let mut first_branch_or_call: BTreeMap<usize, usize> = BTreeMap::new();
        for &ifi in &init_funcs {
            let f = &prog.functions[ifi];
            let mut first = f.code.len();
            let mut is_fn_helper = vec![false; f.reg_count as usize];
            for (pc, inst) in f.code.iter().enumerate() {
                if inst.op == Op::CoreGlobal {
                    let ok = matches!(
                        prog.string_const(inst.args[1]),
                        Some(
                            b"\0function"
                                | b"\0asyncFunction"
                                | b"\0generatorFunction"
                                | b"\0defineGlobal"
                        )
                    );
                    if (inst.args[0] as usize) < is_fn_helper.len() {
                        is_fn_helper[inst.args[0] as usize] = ok;
                    }
                } else {
                    inst.for_each_def(|d| {
                        if (d as usize) < is_fn_helper.len() {
                            is_fn_helper[d as usize] = false;
                        }
                    });
                }
                if inst.is_branch() || inst.op == Op::Throw || inst.op == Op::Return {
                    first = pc;
                    break;
                }
                if matches!(
                    inst.op,
                    Op::Call
                        | Op::CallMethod
                        | Op::CallConstructor
                        | Op::CallDirect
                        | Op::CallClosure
                        | Op::CallExport
                ) {
                    let safe_call = inst.op == Op::Call
                        && is_fn_helper
                            .get(inst.args[1] as usize)
                            .copied()
                            .unwrap_or(false);
                    if !safe_call {
                        first = pc;
                        break;
                    }
                }
            }
            first_branch_or_call.insert(ifi, first);
        }

        let mut global_guaranteed_init = vec![false; nglobals];
        for g in 5..nglobals {
            if non_sentinel_stores[g].len() != 1 {
                continue;
            }
            let (sfi, spc) = non_sentinel_stores[g][0];
            if global_has_sentinel[g] {
                // Any read either executes CheckBinding (throwing if uninit) or had TDZ
                // proven initialized. Safe for non-init functions and post-CheckBinding uses.
                global_guaranteed_init[g] = true;
            } else if let Some(&limit) = first_branch_or_call.get(&sfi) {
                if spc < limit {
                    global_guaranteed_init[g] = true;
                }
            }
        }

        // Fixed-point propagation of KnownVal across immutable globals, upvalues, and returns.
        let mut global_val = vec![KnownVal::Unknown; nglobals];
        for g in 0..nglobals {
            if g < 5 || non_sentinel_stores[g].len() != 1 {
                global_val[g] = KnownVal::Conflict;
            }
        }
        let mut upvalue_val: Vec<Vec<KnownVal>> = prog
            .functions
            .iter()
            .map(|f| vec![KnownVal::Unknown; f.upvalues as usize])
            .collect();
        let mut func_return = vec![KnownVal::Unknown; nfuncs];

        // First scan: check whether builtin globals (`Array`, `Number`, `Promise`) and their
        // static methods are ever mutated in non-init functions (we'll refine with known consts
        // after the fixed point).
        for _iter in 0..4 {
            let prev_g = global_val.clone();
            let prev_u = upvalue_val.clone();
            let prev_r = func_return.clone();

            let mut next_u: Vec<Vec<KnownVal>> = prog
                .functions
                .iter()
                .map(|f| vec![KnownVal::Unknown; f.upvalues as usize])
                .collect();
            let mut next_r = vec![KnownVal::Unknown; nfuncs];

            for (fi, f) in prog.functions.iter().enumerate() {
                let cfg = Cfg::build(f);
                let nregs = f.reg_count as usize;
                let is_init = init_funcs.contains(&fi);
                // Track single-definition registers so `const alias = globalFn` defined in an
                // earlier basic block propagates to closures/calls in later blocks!
                let mut def_count = vec![0u32; nregs];
                for inst in &f.code {
                    inst.for_each_def(|d| {
                        if (d as usize) < nregs {
                            def_count[d as usize] += 1;
                        }
                    });
                }
                let mut single_def_vals = vec![KnownVal::Unknown; nregs];
                for &(start, end) in &cfg.ranges {
                    let mut vals = single_def_vals.clone();
                    let mut checked_reg = vec![false; nregs];
                    let mut reg_global: Vec<Option<usize>> = vec![None; nregs];
                    for pc in start..end {
                        let inst = f.code[pc];
                        let res = eval_known(
                            prog,
                            fi,
                            inst,
                            &vals,
                            &global_val,
                            &global_guaranteed_init,
                            &upvalue_val,
                            &func_return,
                            is_init,
                            &checked_reg,
                            &reg_global,
                        );
                        match inst.op {
                            Op::CheckBinding => {
                                let r = inst.args[0] as usize;
                                if r < nregs {
                                    checked_reg[r] = true;
                                    if let Some(g) = reg_global[r] {
                                        if global_has_sentinel[g]
                                            && global_val[g] != KnownVal::Unknown
                                            && global_val[g] != KnownVal::Conflict
                                        {
                                            vals[r] = global_val[g];
                                            if def_count[r] == 1 {
                                                single_def_vals[r] = vals[r];
                                            }
                                        }
                                    }
                                }
                            }
                            Op::StoreGlobal => {
                                let g = inst.args[0] as usize;
                                if g >= 5 && non_sentinel_stores[g].len() == 1 {
                                    let (sfi, spc) = non_sentinel_stores[g][0];
                                    if sfi == fi && spc == pc {
                                        let v = vals
                                            .get(inst.args[1] as usize)
                                            .copied()
                                            .unwrap_or(KnownVal::Unknown);
                                        if v != KnownVal::Unknown {
                                            global_val[g] = v;
                                        }
                                    }
                                }
                            }
                            Op::NewClosure => {
                                let target = inst.args[1] as usize;
                                let span = inst.args[2] as usize;
                                let count = inst.args[3] as usize;
                                for u in 0..count {
                                    let uv =
                                        vals.get(span + u).copied().unwrap_or(KnownVal::Conflict);
                                    let uv = if uv == KnownVal::Unknown {
                                        KnownVal::Conflict
                                    } else {
                                        uv
                                    };
                                    if u < next_u[target].len() {
                                        next_u[target][u] = next_u[target][u].meet(uv);
                                    }
                                }
                            }
                            Op::Return => {
                                let rv = vals
                                    .get(inst.args[0] as usize)
                                    .copied()
                                    .unwrap_or(KnownVal::Conflict);
                                let rv = if rv == KnownVal::Unknown {
                                    KnownVal::Conflict
                                } else {
                                    rv
                                };
                                next_r[fi] = next_r[fi].meet(rv);
                            }
                            _ => {}
                        }
                        if inst.op == Op::LoadGlobal {
                            let d = inst.args[0] as usize;
                            if d < nregs {
                                vals[d] = res;
                                if def_count[d] == 1 {
                                    single_def_vals[d] = res;
                                }
                                reg_global[d] = Some(inst.args[1] as usize);
                                checked_reg[d] = false;
                            }
                        } else if inst.op == Op::Move {
                            let d = inst.args[0] as usize;
                            let s = inst.args[1] as usize;
                            if d < nregs && s < nregs {
                                vals[d] = vals[s];
                                if def_count[d] == 1 {
                                    single_def_vals[d] = vals[d];
                                }
                                reg_global[d] = reg_global[s];
                                checked_reg[d] = checked_reg[s];
                            }
                        } else {
                            inst.for_each_def(|d| {
                                let d = d as usize;
                                if d < nregs {
                                    vals[d] = res;
                                    if def_count[d] == 1 {
                                        single_def_vals[d] = res;
                                    }
                                    reg_global[d] = None;
                                    checked_reg[d] = false;
                                }
                            });
                        }
                    }
                }
            }
            upvalue_val = next_u;
            func_return = next_r;
            if global_val == prev_g && upvalue_val == prev_u && func_return == prev_r {
                break;
            }
        }

        // Closed-world safety checks for Array.isArray, Number.isNaN, Number.isFinite,
        // and `x instanceof Promise`.
        let (array_safe, number_safe, promise_safe) = check_builtin_safety(
            prog,
            &init_funcs,
            &global_val,
            &upvalue_val,
            &func_return,
            &global_guaranteed_init,
            &global_has_sentinel,
        );

        Self {
            init_funcs,
            global_val,
            global_guaranteed_init,
            global_has_sentinel,
            upvalue_val,
            func_return,
            can_call_direct,
            array_is_array_safe: array_safe,
            number_is_nan_safe: number_safe,
            number_is_finite_safe: number_safe,
            promise_instanceof_safe: promise_safe,
        }
    }
}

fn trace_closure_func(
    prog: &OptProgram,
    code: &[Inst],
    def_pc: &[Option<usize>],
    reg: u32,
    block_start: usize,
) -> Option<usize> {
    let (_, inst) = trace_def(code, def_pc, reg, block_start)?;
    if inst.op == Op::NewClosure {
        return Some(inst.args[1] as usize);
    }
    if inst.op == Op::Call && inst.args[3] == 5 {
        if let Some((_, ci)) = trace_def(code, def_pc, inst.args[1], block_start) {
            if ci.op == Op::CoreGlobal && prog.string_const(ci.args[1]) == Some(b"\0function") {
                return trace_closure_func(prog, code, def_pc, inst.args[2], block_start);
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn eval_known(
    prog: &OptProgram,
    cur_fi: usize,
    inst: Inst,
    vals: &[KnownVal],
    global_val: &[KnownVal],
    global_guaranteed_init: &[bool],
    upvalue_val: &[Vec<KnownVal>],
    func_return: &[KnownVal],
    is_init: bool,
    _checked_reg: &[bool],
    _reg_global: &[Option<usize>],
) -> KnownVal {
    match inst.op {
        Op::NewClosure => KnownVal::Closure(inst.args[1]),
        Op::LoadInt => KnownVal::Const(ConstVal::Int(inst.args[1] as i32)),
        Op::LoadBool => KnownVal::Const(ConstVal::Bool(inst.args[1] != 0)),
        Op::LoadNull => KnownVal::Const(ConstVal::Null),
        Op::LoadUndef => KnownVal::Const(ConstVal::Undef),
        Op::LoadConst => match prog.constants.get(inst.args[1] as usize) {
            Some(Constant::String(_)) => KnownVal::Const(ConstVal::Str(inst.args[1])),
            Some(Constant::Number(n)) => KnownVal::Const(ConstVal::NumBits(n.to_bits())),
            None => KnownVal::Conflict,
        },
        Op::RegistrySymbol => KnownVal::SymbolVal,
        Op::LoadGlobal => {
            let g = inst.args[1] as usize;
            if g == 2 {
                KnownVal::GlobalObj
            } else if g >= 5 && g < global_val.len() {
                if !is_init && global_guaranteed_init[g] {
                    global_val[g]
                } else {
                    // Inside init functions, wait for CheckBinding or conservative Unknown
                    // unless it's a hoisted function (no sentinel & guaranteed init).
                    if is_init && global_guaranteed_init[g] {
                        // Still conservative in init_funcs unless resolved post-store
                        KnownVal::Unknown
                    } else {
                        KnownVal::Unknown
                    }
                }
            } else {
                KnownVal::Conflict
            }
        }
        Op::LoadUpvalue => {
            let u = inst.args[1] as usize;
            upvalue_val
                .get(cur_fi)
                .and_then(|v| v.get(u))
                .copied()
                .unwrap_or(KnownVal::Conflict)
        }
        Op::LoadClosureUpvalue => {
            if let Some(KnownVal::Closure(fi)) = vals.get(inst.args[1] as usize).copied() {
                upvalue_val
                    .get(fi as usize)
                    .and_then(|v| v.get(inst.args[2] as usize))
                    .copied()
                    .unwrap_or(KnownVal::Conflict)
            } else {
                KnownVal::Conflict
            }
        }
        Op::Move => vals
            .get(inst.args[1] as usize)
            .copied()
            .unwrap_or(KnownVal::Conflict),
        Op::CoreGlobal => {
            if prog.string_const(inst.args[1]) == Some(b"\0function") {
                KnownVal::FnHelper
            } else {
                KnownVal::Conflict
            }
        }
        Op::GetProp | Op::GetSlot => {
            let obj = vals
                .get(inst.args[1] as usize)
                .copied()
                .unwrap_or(KnownVal::Conflict);
            let key = prog.string_const(inst.args[2]);
            match (obj, key) {
                (KnownVal::GlobalObj, Some(b"Array")) => KnownVal::BuiltinObj(BuiltinObj::Array),
                (KnownVal::GlobalObj, Some(b"Number")) => KnownVal::BuiltinObj(BuiltinObj::Number),
                (KnownVal::GlobalObj, Some(b"Promise")) => {
                    KnownVal::BuiltinObj(BuiltinObj::Promise)
                }
                (KnownVal::GlobalObj, Some(b"Object")) => KnownVal::BuiltinObj(BuiltinObj::Object),
                (KnownVal::GlobalObj, Some(b"Symbol")) => KnownVal::BuiltinObj(BuiltinObj::Symbol),
                (KnownVal::GlobalObj, Some(b"Function")) => {
                    KnownVal::BuiltinObj(BuiltinObj::Function)
                }
                (KnownVal::BuiltinObj(BuiltinObj::Function), Some(b"prototype")) => {
                    KnownVal::BuiltinObj(BuiltinObj::FunctionProto)
                }
                (KnownVal::BuiltinObj(BuiltinObj::Array), Some(b"isArray")) => {
                    KnownVal::BuiltinStatic(BuiltinStatic::ArrayIsArray)
                }
                (KnownVal::BuiltinObj(BuiltinObj::Number), Some(b"isNaN")) => {
                    KnownVal::BuiltinStatic(BuiltinStatic::NumberIsNaN)
                }
                (KnownVal::BuiltinObj(BuiltinObj::Number), Some(b"isFinite")) => {
                    KnownVal::BuiltinStatic(BuiltinStatic::NumberIsFinite)
                }
                (KnownVal::BuiltinObj(BuiltinObj::Symbol), Some(b"for")) => {
                    KnownVal::BuiltinStatic(BuiltinStatic::SymbolFor)
                }
                (KnownVal::BuiltinObj(BuiltinObj::Symbol), Some(_)) => KnownVal::SymbolVal,
                _ => KnownVal::Conflict,
            }
        }
        Op::Call => {
            // Preserve NewClosure across `\0function(clo, ...)` when closure_meta is disabled.
            if inst.args[3] == 5 && vals.get(inst.args[1] as usize) == Some(&KnownVal::FnHelper) {
                vals.get(inst.args[2] as usize)
                    .copied()
                    .unwrap_or(KnownVal::Conflict)
            } else {
                KnownVal::Conflict
            }
        }
        Op::CallMethod | Op::CallClosure => {
            let callee = vals
                .get(inst.args[1] as usize)
                .copied()
                .unwrap_or(KnownVal::Conflict);
            match callee {
                KnownVal::Closure(fi) => func_return
                    .get(fi as usize)
                    .copied()
                    .unwrap_or(KnownVal::Conflict),
                KnownVal::BuiltinObj(BuiltinObj::Symbol)
                | KnownVal::BuiltinStatic(BuiltinStatic::SymbolFor) => KnownVal::SymbolVal,
                _ => KnownVal::Conflict,
            }
        }
        Op::CallDirect => func_return
            .get(inst.args[1] as usize)
            .copied()
            .unwrap_or(KnownVal::Conflict),
        _ => KnownVal::Conflict,
    }
}

/// Checks closed-world immutability of `Array`/`Array.isArray`, `Number`/`Number.isNaN`/`isFinite`,
/// and `Promise`/`Symbol.hasInstance` across all non-`__init__` functions.
#[allow(clippy::too_many_arguments)]
fn check_builtin_safety(
    prog: &OptProgram,
    init_funcs: &BTreeSet<usize>,
    global_val: &[KnownVal],
    upvalue_val: &[Vec<KnownVal>],
    func_return: &[KnownVal],
    global_guaranteed_init: &[bool],
    global_has_sentinel: &[bool],
) -> (bool, bool, bool) {
    let mut array_safe = true;
    let mut number_safe = true;
    let mut promise_safe = true;
    let mut array_escaped = false;
    let mut number_escaped = false;
    let mut promise_escaped = false;
    let mut fn_proto_escaped = false;
    let mut saw_set_is_array = false;
    let mut saw_set_num_static = false;

    let mut init_entry = None;
    for (fi, f) in prog.functions.iter().enumerate() {
        if f.name == "__init__" {
            init_entry = Some(fi);
        }
    }

    for (fi, f) in prog.functions.iter().enumerate() {
        if Some(fi) == init_entry {
            continue;
        }
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        let is_init = init_funcs.contains(&fi);
        for &(start, end) in &cfg.ranges {
            let mut vals = vec![KnownVal::Unknown; nregs];
            let mut checked_reg = vec![false; nregs];
            let mut reg_global: Vec<Option<usize>> = vec![None; nregs];
            let mut is_construct_helper = vec![false; nregs];
            for pc in start..end {
                let inst = f.code[pc];
                match inst.op {
                    Op::SetProp | Op::SetSlot => {
                        let obj_v = vals
                            .get(inst.args[0] as usize)
                            .copied()
                            .unwrap_or(KnownVal::Conflict);
                        let key = prog.string_const(inst.args[1]);
                        match key {
                            Some(b"Array") => array_safe = false,
                            Some(b"Number") => number_safe = false,
                            Some(b"Promise") => promise_safe = false,
                            Some(b"isArray") => {
                                saw_set_is_array = true;
                                if obj_v == KnownVal::BuiltinObj(BuiltinObj::Array) {
                                    array_safe = false;
                                }
                            }
                            Some(b"isNaN" | b"isFinite") => {
                                saw_set_num_static = true;
                                if obj_v == KnownVal::BuiltinObj(BuiltinObj::Number) {
                                    number_safe = false;
                                }
                            }
                            Some(b"hasInstance") => {
                                if matches!(
                                    obj_v,
                                    KnownVal::BuiltinObj(
                                        BuiltinObj::Promise | BuiltinObj::FunctionProto
                                    )
                                ) {
                                    promise_safe = false;
                                }
                            }
                            _ => {}
                        }
                        // Storing a builtin object into a property counts as escaping it.
                        match vals.get(inst.args[2] as usize).copied() {
                            Some(KnownVal::BuiltinObj(BuiltinObj::Array)) => array_escaped = true,
                            Some(KnownVal::BuiltinObj(BuiltinObj::Number)) => number_escaped = true,
                            Some(KnownVal::BuiltinObj(BuiltinObj::Promise)) => {
                                promise_escaped = true
                            }
                            Some(KnownVal::BuiltinObj(BuiltinObj::FunctionProto)) => {
                                fn_proto_escaped = true
                            }
                            _ => {}
                        }
                    }
                    Op::DeleteProp => {
                        let key = prog.string_const(inst.args[2]);
                        match key {
                            Some(b"Array") => array_safe = false,
                            Some(b"Number") => number_safe = false,
                            Some(b"Promise") => promise_safe = false,
                            Some(b"isArray") => saw_set_is_array = true,
                            Some(b"isNaN" | b"isFinite") => saw_set_num_static = true,
                            _ => {}
                        }
                    }
                    Op::SetElem | Op::DeleteElem => {
                        let (obj_r, key_r) = if inst.op == Op::SetElem {
                            (inst.args[0] as usize, inst.args[1] as usize)
                        } else {
                            (inst.args[1] as usize, inst.args[2] as usize)
                        };
                        let obj_v = vals.get(obj_r).copied().unwrap_or(KnownVal::Conflict);
                        let key_v = vals.get(key_r).copied().unwrap_or(KnownVal::Conflict);
                        let key_is_sym = key_v == KnownVal::SymbolVal;
                        let key_str = match key_v {
                            KnownVal::Const(ConstVal::Str(ci)) => prog.string_const(ci),
                            _ => None,
                        };
                        if obj_v == KnownVal::GlobalObj {
                            if !key_is_sym {
                                match key_str {
                                    Some(s)
                                        if s != b"Array" && s != b"Number" && s != b"Promise" => {}
                                    Some(b"Array") => array_safe = false,
                                    Some(b"Number") => number_safe = false,
                                    Some(b"Promise") => promise_safe = false,
                                    _ => {
                                        array_safe = false;
                                        number_safe = false;
                                        promise_safe = false;
                                    }
                                }
                            }
                        } else if obj_v == KnownVal::BuiltinObj(BuiltinObj::Array) {
                            if !key_is_sym {
                                array_safe = false;
                            }
                        } else if obj_v == KnownVal::BuiltinObj(BuiltinObj::Number) {
                            if !key_is_sym {
                                number_safe = false;
                            }
                        } else if matches!(
                            obj_v,
                            KnownVal::BuiltinObj(BuiltinObj::Promise | BuiltinObj::FunctionProto)
                        ) {
                            promise_safe = false;
                        }
                    }
                    Op::StoreGlobal | Op::Return | Op::ArrayPush | Op::StoreCell | Op::NewCell => {
                        let val_r = match inst.op {
                            Op::StoreGlobal | Op::ArrayPush | Op::StoreCell | Op::NewCell => {
                                inst.args[1] as usize
                            }
                            Op::Return => inst.args[0] as usize,
                            _ => unreachable!(),
                        };
                        match vals.get(val_r).copied() {
                            Some(KnownVal::BuiltinObj(BuiltinObj::Array)) => array_escaped = true,
                            Some(KnownVal::BuiltinObj(BuiltinObj::Number)) => number_escaped = true,
                            Some(KnownVal::BuiltinObj(BuiltinObj::Promise)) => {
                                promise_escaped = true
                            }
                            Some(KnownVal::BuiltinObj(BuiltinObj::FunctionProto)) => {
                                fn_proto_escaped = true
                            }
                            _ => {}
                        }
                    }
                    Op::CallMethod | Op::Call | Op::CallDirect | Op::CallClosure => {
                        let is_construct = inst.op == Op::Call
                            && is_construct_helper
                                .get(inst.args[1] as usize)
                                .copied()
                                .unwrap_or(false);
                        let (span, count) = if inst.op == Op::Call {
                            (inst.args[2] as usize, inst.args[3] as usize)
                        } else {
                            (inst.args[3] as usize, inst.args[4] as usize)
                        };
                        // For `\0construct(ctor, newTarget, args...)`, arg 0 & 1 are constructors,
                        // not mutating sinks (e.g. `new Promise(...)` or `new Function(...)`).
                        let start_arg = if is_construct { span + 2 } else { span };
                        for r in start_arg..span + count {
                            match vals.get(r).copied() {
                                Some(KnownVal::BuiltinObj(BuiltinObj::Array)) => {
                                    array_safe = false;
                                    array_escaped = true;
                                }
                                Some(KnownVal::BuiltinObj(BuiltinObj::Number)) => {
                                    number_safe = false;
                                    number_escaped = true;
                                }
                                Some(KnownVal::BuiltinObj(
                                    BuiltinObj::Promise | BuiltinObj::FunctionProto,
                                )) => {
                                    promise_safe = false;
                                    promise_escaped = true;
                                    fn_proto_escaped = true;
                                }
                                Some(KnownVal::GlobalObj) => {
                                    array_safe = false;
                                    number_safe = false;
                                    promise_safe = false;
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }

                // Update construct helper tracker
                if inst.op == Op::CoreGlobal {
                    let is_c = prog.string_const(inst.args[1]) == Some(b"\0construct");
                    if (inst.args[0] as usize) < nregs {
                        is_construct_helper[inst.args[0] as usize] = is_c;
                    }
                } else if inst.op == Op::Move {
                    let (d, s) = (inst.args[0] as usize, inst.args[1] as usize);
                    if d < nregs && s < nregs {
                        is_construct_helper[d] = is_construct_helper[s];
                    }
                } else {
                    inst.for_each_def(|d| {
                        if (d as usize) < nregs {
                            is_construct_helper[d as usize] = false;
                        }
                    });
                }

                // Update block state
                let res = eval_known(
                    prog,
                    fi,
                    inst,
                    &vals,
                    global_val,
                    global_guaranteed_init,
                    upvalue_val,
                    func_return,
                    is_init,
                    &checked_reg,
                    &reg_global,
                );
                if inst.op == Op::CheckBinding {
                    let r = inst.args[0] as usize;
                    if r < nregs {
                        checked_reg[r] = true;
                        if let Some(g) = reg_global[r] {
                            if global_has_sentinel[g]
                                && global_val[g] != KnownVal::Unknown
                                && global_val[g] != KnownVal::Conflict
                            {
                                vals[r] = global_val[g];
                            }
                        }
                    }
                } else if inst.op == Op::LoadGlobal {
                    let d = inst.args[0] as usize;
                    if d < nregs {
                        vals[d] = res;
                        reg_global[d] = Some(inst.args[1] as usize);
                        checked_reg[d] = false;
                    }
                } else if inst.op == Op::Move {
                    let d = inst.args[0] as usize;
                    let s = inst.args[1] as usize;
                    if d < nregs && s < nregs {
                        vals[d] = vals[s];
                        reg_global[d] = reg_global[s];
                        checked_reg[d] = checked_reg[s];
                    }
                } else {
                    inst.for_each_def(|d| {
                        let d = d as usize;
                        if d < nregs {
                            vals[d] = res;
                            reg_global[d] = None;
                            checked_reg[d] = false;
                        }
                    });
                }
            }
        }
    }

    if array_escaped && saw_set_is_array {
        array_safe = false;
    }
    if number_escaped && saw_set_num_static {
        number_safe = false;
    }
    if promise_escaped || fn_proto_escaped {
        promise_safe = false;
    }

    (array_safe, number_safe, promise_safe)
}

/// Pass 2b: Devirtualizes known module-binding / closure / upvalue calls into `CallDirect` or
/// `CallClosure`, replaces safe `Array.isArray` / `Number.isNaN` / `Number.isFinite` calls with
/// `FastCheck(0/1/2)`, and guards `x instanceof Promise` with `FastCheck(3)`.
pub fn run_direct_calls(prog: &mut OptProgram, expand_promise: bool) {
    let facts = ProgramFacts::analyze(prog);
    let nfuncs = prog.functions.len();

    for fi in 0..nfuncs {
        let is_init = facts.init_funcs.contains(&fi);
        if prog.functions[fi].name == "__init__" {
            continue;
        }
        rewrite_function_calls(prog, fi, &facts, is_init, expand_promise);
    }
}

fn rewrite_function_calls(
    prog: &mut OptProgram,
    fi: usize,
    facts: &ProgramFacts,
    is_init: bool,
    expand_promise: bool,
) {
    let f = &prog.functions[fi];
    let cfg = Cfg::build(f);
    let nregs = f.reg_count as usize;

    // Collect edits: either in-place replacement or `InstanceOf Promise` expansion.
    enum Action {
        Replace(Inst),
        ExpandNotPromise {
            dst: u32,
            val_reg: u32,
            rhs_reg: u32,
        },
    }
    let mut actions: BTreeMap<usize, Action> = BTreeMap::new();
    let mut def_count = vec![0u32; nregs];
    for inst in &f.code {
        inst.for_each_def(|d| {
            if (d as usize) < nregs {
                def_count[d as usize] += 1;
            }
        });
    }
    let mut single_def_vals = vec![KnownVal::Unknown; nregs];

    for &(start, end) in &cfg.ranges {
        let mut vals = single_def_vals.clone();
        let mut checked_reg = vec![false; nregs];
        let mut reg_global: Vec<Option<usize>> = vec![None; nregs];

        for pc in start..end {
            let inst = f.code[pc];
            match inst.op {
                Op::CallMethod => {
                    let dst = inst.args[0];
                    let callee_r = inst.args[1];
                    let recv = inst.args[2];
                    let span = inst.args[3];
                    let count = inst.args[4];
                    let callee_val = vals
                        .get(callee_r as usize)
                        .copied()
                        .unwrap_or(KnownVal::Conflict);
                    match callee_val {
                        KnownVal::Closure(target_fi) => {
                            if facts.can_call_direct[target_fi as usize] {
                                actions.insert(
                                    pc,
                                    Action::Replace(Inst::new(
                                        Op::CallDirect,
                                        &[dst, target_fi, recv, span, count],
                                    )),
                                );
                            } else {
                                actions.insert(
                                    pc,
                                    Action::Replace(Inst::new(
                                        Op::CallClosure,
                                        &[dst, callee_r, recv, span, count],
                                    )),
                                );
                            }
                        }
                        KnownVal::Unknown => {
                            // Even for a `var` global whose single store is a closure (no TDZ),
                            // CallClosure throws TypeError on `undefined` identically to CallMethod.
                            if let Some(g) = reg_global.get(callee_r as usize).copied().flatten() {
                                if let Some(KnownVal::Closure(_)) = facts.global_val.get(g) {
                                    actions.insert(
                                        pc,
                                        Action::Replace(Inst::new(
                                            Op::CallClosure,
                                            &[dst, callee_r, recv, span, count],
                                        )),
                                    );
                                }
                            }
                        }
                        KnownVal::BuiltinStatic(BuiltinStatic::ArrayIsArray)
                            if facts.array_is_array_safe && count >= 1 =>
                        {
                            actions.insert(
                                pc,
                                Action::Replace(Inst::new(Op::FastCheck, &[dst, span, 0])),
                            );
                        }
                        KnownVal::BuiltinStatic(BuiltinStatic::NumberIsNaN)
                            if facts.number_is_nan_safe && count >= 1 =>
                        {
                            actions.insert(
                                pc,
                                Action::Replace(Inst::new(Op::FastCheck, &[dst, span, 1])),
                            );
                        }
                        KnownVal::BuiltinStatic(BuiltinStatic::NumberIsFinite)
                            if facts.number_is_finite_safe && count >= 1 =>
                        {
                            actions.insert(
                                pc,
                                Action::Replace(Inst::new(Op::FastCheck, &[dst, span, 2])),
                            );
                        }
                        _ => {}
                    }
                }
                Op::InstanceOf if expand_promise && facts.promise_instanceof_safe => {
                    let dst = inst.args[0];
                    let val_reg = inst.args[1];
                    let rhs_reg = inst.args[2];
                    if vals.get(rhs_reg as usize)
                        == Some(&KnownVal::BuiltinObj(BuiltinObj::Promise))
                    {
                        actions.insert(
                            pc,
                            Action::ExpandNotPromise {
                                dst,
                                val_reg,
                                rhs_reg,
                            },
                        );
                    }
                }
                _ => {}
            }

            let res = eval_known(
                prog,
                fi,
                inst,
                &vals,
                &facts.global_val,
                &facts.global_guaranteed_init,
                &facts.upvalue_val,
                &facts.func_return,
                is_init,
                &checked_reg,
                &reg_global,
            );
            if inst.op == Op::CheckBinding {
                let r = inst.args[0] as usize;
                if r < nregs {
                    checked_reg[r] = true;
                    if let Some(g) = reg_global[r] {
                        if facts.global_has_sentinel[g]
                            && facts.global_val[g] != KnownVal::Unknown
                            && facts.global_val[g] != KnownVal::Conflict
                        {
                            vals[r] = facts.global_val[g];
                        }
                    }
                }
            } else if inst.op == Op::LoadGlobal {
                let d = inst.args[0] as usize;
                if d < nregs {
                    vals[d] = res;
                    if def_count[d] == 1 {
                        single_def_vals[d] = res;
                    }
                    reg_global[d] = Some(inst.args[1] as usize);
                    checked_reg[d] = false;
                }
            } else if inst.op == Op::Move {
                let d = inst.args[0] as usize;
                let s = inst.args[1] as usize;
                if d < nregs && s < nregs {
                    vals[d] = vals[s];
                    if def_count[d] == 1 {
                        single_def_vals[d] = vals[d];
                    }
                    reg_global[d] = reg_global[s];
                    checked_reg[d] = checked_reg[s];
                }
            } else {
                inst.for_each_def(|d| {
                    let d = d as usize;
                    if d < nregs {
                        vals[d] = res;
                        if def_count[d] == 1 {
                            single_def_vals[d] = res;
                        }
                        reg_global[d] = None;
                        checked_reg[d] = false;
                    }
                });
            }
        }
    }

    if actions.is_empty() {
        return;
    }

    let f = &mut prog.functions[fi];
    let has_expand = actions
        .values()
        .any(|a| matches!(a, Action::ExpandNotPromise { .. }));
    if !has_expand {
        for (pc, act) in actions {
            if let Action::Replace(new_inst) = act {
                f.code[pc] = new_inst;
            }
        }
        return;
    }

    // Allocate one scratch register for `FastCheck(tmp, val, 3)` (check reg_count < 65535).
    if f.reg_count >= 65535 {
        for (pc, act) in actions {
            if let Action::Replace(new_inst) = act {
                f.code[pc] = new_inst;
            }
        }
        return;
    }
    let tmp = f.reg_count;
    f.reg_count += 1;

    let old_len = f.code.len();
    let mut old_to_new = vec![0u32; old_len + 1];
    let mut new_code = Vec::with_capacity(old_len + actions.len() * 4);
    let mut fixups: Vec<(usize, usize)> = Vec::new(); // (new_pc, old_target_placeholder_or_done)
    let mut local_fixups: Vec<(usize, usize)> = Vec::new(); // (jump_new_pc, target_new_pc)

    for (pc, &inst) in f.code.iter().enumerate() {
        old_to_new[pc] = new_code.len() as u32;
        match actions.get(&pc) {
            Some(Action::Replace(new_inst)) => {
                new_code.push(*new_inst);
            }
            Some(&Action::ExpandNotPromise {
                dst,
                val_reg,
                rhs_reg,
            }) => {
                // FastCheck(tmp, val_reg, 3) -> true means definitely NOT a Promise.
                // JumpIfFalse(tmp, slow_pc)
                // dst = LoadBool(false)
                // Jump(done_pc)
                // slow_pc:
                // dst = InstanceOf(val_reg, rhs_reg)
                // done_pc: (next old instruction)
                new_code.push(Inst::new(Op::FastCheck, &[tmp, val_reg, 3]));
                let j_slow = new_code.len();
                new_code.push(Inst::new(Op::JumpIfFalse, &[tmp, 0]));
                new_code.push(Inst::new(Op::LoadBool, &[dst, 0]));
                let j_done = new_code.len();
                new_code.push(Inst::new(Op::Jump, &[0]));
                let slow_pc = new_code.len();
                new_code.push(Inst::new(Op::InstanceOf, &[dst, val_reg, rhs_reg]));
                let done_pc = new_code.len();
                local_fixups.push((j_slow, slow_pc));
                local_fixups.push((j_done, done_pc));
            }
            None => {
                let new_pc = new_code.len();
                new_code.push(inst);
                if inst.target().is_some() {
                    fixups.push((new_pc, inst.target().unwrap() as usize));
                }
            }
        }
    }
    old_to_new[old_len] = new_code.len() as u32;

    for (new_pc, old_target) in fixups {
        new_code[new_pc].set_target(old_to_new[old_target]);
    }
    for (jump_pc, target_pc) in local_fixups {
        new_code[jump_pc].set_target(target_pc as u32);
    }
    for h in &mut f.handlers {
        h.start = old_to_new[h.start as usize];
        h.end = old_to_new[h.end as usize];
        h.handler_pc = old_to_new[h.handler_pc as usize];
    }
    f.code = new_code;
}
