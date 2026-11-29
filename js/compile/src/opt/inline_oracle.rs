//! Whole-program oracle for Pass 3 (inlining, factory specialization, method targets,
//! callback-parameter detection, and feedback-site-aware cost budgeting).
use super::direct_calls::{ConstVal, KnownVal, ProgramFacts};
use super::ir::{Cfg, Inst, OptFunc, OptProgram};
use exact_js_vm_api::bytecode::{Constant, Op, Operand};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(super) struct FactoryClosure {
    pub wrapper_fi: u32,
    pub upvalues: Vec<KnownVal>,
}

pub(super) struct InlineOracle {
    pub can_inline: Vec<bool>,
    pub new_closure_count: Vec<u32>,
    pub func_sites: Vec<usize>,
    pub callsite_count: Vec<u32>,
    /// Bit `k` (for `k < 8`) is set if function `fi` directly invokes parameter `k` (`reg k + 1`).
    pub calls_param_mask: Vec<u8>,
    pub method_targets: BTreeMap<Vec<u8>, Vec<u32>>,
    pub global_candidates: Vec<Vec<u32>>,
    pub global_factory: BTreeMap<usize, FactoryClosure>,
}

impl InlineOracle {
    pub fn should_inline_direct(
        &self,
        prog: &OptProgram,
        target: usize,
        is_local_cb: bool,
        in_loop: bool,
    ) -> bool {
        if !self.can_inline[target] {
            return false;
        }
        let len = prog.functions[target].code.len();
        let sites = self.func_sites[target];
        let calls = self.callsite_count[target];
        if is_local_cb && self.new_closure_count[target] <= 1 {
            return len <= 220;
        }
        if self.calls_param_mask[target] != 0 && len <= 45 && sites <= 2 {
            return true;
        }
        if len <= 55 && sites <= 4 {
            return true;
        }
        if in_loop && len <= 165 && sites <= 24 {
            return true;
        }
        if len <= 150 && calls <= 3 && sites <= 28 {
            return true;
        }
        if len <= 145 && calls <= 4 && sites <= 12 {
            return true;
        }
        false
    }

    pub fn should_inline_guarded(
        &self,
        prog: &OptProgram,
        target: usize,
        has_cb_arg: bool,
        in_loop: bool,
        caller_sites: usize,
    ) -> bool {
        if !self.can_inline[target] {
            return false;
        }
        let len = prog.functions[target].code.len();
        let sites = self.func_sites[target];
        let calls = self.callsite_count[target];
        if has_cb_arg && self.calls_param_mask[target] != 0 && len <= 45 && sites <= 2 {
            return true;
        }
        if len <= 40 && sites <= 4 {
            return true;
        }
        if (in_loop || caller_sites <= 15) && len <= 72 && sites <= 9 {
            return true;
        }
        if len <= 85 && calls <= 4 && sites <= 6 {
            return true;
        }
        false
    }
}

pub(super) fn count_sites(f: &OptFunc) -> usize {
    f.code
        .iter()
        .filter(|inst| inst.op.operands().contains(&Operand::Site))
        .count()
}

pub(super) fn build_oracle(prog: &OptProgram, facts: &ProgramFacts) -> InlineOracle {
    let nfuncs = prog.functions.len();
    let mut new_closure_count = vec![0u32; nfuncs];
    let mut callsite_count = vec![0u32; nfuncs];
    let mut special_fn = vec![false; nfuncs];
    let func_sites: Vec<usize> = prog.functions.iter().map(count_sites).collect();
    let calls_param_mask: Vec<u8> = prog.functions.iter().map(detect_calls_param_mask).collect();

    for (fi, f) in prog.functions.iter().enumerate() {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        let is_init = facts.init_funcs.contains(&fi);
        for &(start, end) in &cfg.ranges {
            let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
            let mut vals = vec![KnownVal::Unknown; nregs];
            for pc in start..end {
                let inst = f.code[pc];
                if inst.op == Op::NewClosure {
                    new_closure_count[inst.args[1] as usize] += 1;
                }
                match inst.op {
                    Op::CallDirect => {
                        callsite_count[inst.args[1] as usize] += 1;
                    }
                    Op::CallClosure | Op::CallMethod => {
                        if let Some(KnownVal::Closure(t)) = vals.get(inst.args[1] as usize).copied()
                        {
                            callsite_count[t as usize] += 1;
                        }
                    }
                    _ => {}
                }
                if inst.op == Op::Call && inst.args[3] >= 1 {
                    if let Some(ci) = resolve_def(&f.code, &def_pc, inst.args[1], start) {
                        if ci.op == Op::CoreGlobal
                            && matches!(
                                prog.string_const(ci.args[1]),
                                Some(b"\0generatorFunction" | b"\0asyncFunction")
                            )
                        {
                            if let Some(nc) = resolve_def(&f.code, &def_pc, inst.args[2], start) {
                                if nc.op == Op::NewClosure {
                                    special_fn[nc.args[1] as usize] = true;
                                }
                            }
                        }
                    }
                }
                step_simple_known(prog, fi, inst, &mut vals, facts, is_init);
                inst.for_each_def(|d| {
                    if (d as usize) < nregs {
                        def_pc[d as usize] = Some(pc);
                    }
                });
            }
        }
    }

    let mut can_inline = vec![false; nfuncs];
    for (fi, f) in prog.functions.iter().enumerate() {
        if special_fn[fi] || f.code.is_empty() {
            continue;
        }
        let forbidden = f.code.iter().any(|inst| {
            matches!(inst.op, Op::RestArgs | Op::CallExport | Op::LoadClosure)
                || (inst.op == Op::CoreGlobal
                    && matches!(
                        prog.string_const(inst.args[1]),
                        Some(
                            b"\0arguments"
                                | b"\0newTarget"
                                | b"\0superBase"
                                | b"\0generatorStart"
                                | b"\0asyncGeneratorStart"
                                | b"\0asyncStart"
                                | b"\0yield"
                                | b"\0await"
                        )
                    ))
        });
        can_inline[fi] = !forbidden;
    }

    // Collect closed-world method/property -> closure targets map.
    let mut method_sets: BTreeMap<Vec<u8>, BTreeSet<u32>> = BTreeMap::new();
    for (fi, f) in prog.functions.iter().enumerate() {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        let is_init = facts.init_funcs.contains(&fi);
        for &(start, end) in &cfg.ranges {
            let mut vals = vec![KnownVal::Unknown; nregs];
            let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
            for pc in start..end {
                let inst = f.code[pc];
                match inst.op {
                    Op::SetProp | Op::SetSlot => {
                        if let Some(key) = prog.string_const(inst.args[1]) {
                            if let Some(KnownVal::Closure(target)) =
                                vals.get(inst.args[2] as usize).copied()
                            {
                                method_sets.entry(key.to_vec()).or_default().insert(target);
                            }
                        }
                    }
                    Op::NewObjectInit => {
                        let shape = &prog.shapes[inst.args[1] as usize];
                        let span = inst.args[2] as usize;
                        for (i, &key_ci) in shape.iter().enumerate() {
                            if let Some(key) = prog.string_const(key_ci) {
                                if let Some(KnownVal::Closure(target)) = vals.get(span + i).copied()
                                {
                                    method_sets.entry(key.to_vec()).or_default().insert(target);
                                }
                            }
                        }
                    }
                    Op::Call => {
                        if let Some(ci) = resolve_def(&f.code, &def_pc, inst.args[1], start) {
                            if ci.op == Op::CoreGlobal {
                                match (prog.string_const(ci.args[1]), inst.args[3]) {
                                    (Some(b"\0classMethod"), 5) => {
                                        let span = inst.args[2] as usize;
                                        let kind_ok = vals.get(span + 3)
                                            == Some(&KnownVal::Const(ConstVal::Int(0)));
                                        let place_ok = vals.get(span + 4)
                                            == Some(&KnownVal::Const(ConstVal::Int(0)));
                                        if kind_ok && place_ok {
                                            if let (
                                                Some(KnownVal::Const(ConstVal::Str(key_ci))),
                                                Some(KnownVal::Closure(target)),
                                            ) = (
                                                vals.get(span + 1).copied(),
                                                vals.get(span + 2).copied(),
                                            ) {
                                                if let Some(key) = prog.string_const(key_ci) {
                                                    method_sets
                                                        .entry(key.to_vec())
                                                        .or_default()
                                                        .insert(target);
                                                }
                                            }
                                        }
                                    }
                                    (Some(b"\0publicField"), 3) => {
                                        let span = inst.args[2] as usize;
                                        if let (
                                            Some(KnownVal::Const(ConstVal::Str(key_ci))),
                                            Some(KnownVal::Closure(target)),
                                        ) = (
                                            vals.get(span + 1).copied(),
                                            vals.get(span + 2).copied(),
                                        ) {
                                            if let Some(key) = prog.string_const(key_ci) {
                                                method_sets
                                                    .entry(key.to_vec())
                                                    .or_default()
                                                    .insert(target);
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
                step_simple_known(prog, fi, inst, &mut vals, facts, is_init);
                inst.for_each_def(|d| {
                    if (d as usize) < nregs {
                        def_pc[d as usize] = Some(pc);
                    }
                });
            }
        }
    }

    // Exclude common built-in prototype method names so GuardFunc is not emitted on
    // hot Map/Set/Array/String/Object/Promise calls that collide with a user class method.
    const BUILTIN_METHOD_NAMES: &[&[u8]] = &[
        b"has",
        b"get",
        b"set",
        b"delete",
        b"add",
        b"clear",
        b"size",
        b"push",
        b"pop",
        b"shift",
        b"unshift",
        b"splice",
        b"slice",
        b"map",
        b"filter",
        b"forEach",
        b"reduce",
        b"reduceRight",
        b"find",
        b"findIndex",
        b"some",
        b"every",
        b"flat",
        b"flatMap",
        b"fill",
        b"join",
        b"concat",
        b"includes",
        b"indexOf",
        b"lastIndexOf",
        b"sort",
        b"reverse",
        b"toString",
        b"valueOf",
        b"toLocaleString",
        b"hasOwnProperty",
        b"keys",
        b"values",
        b"entries",
        b"return",
        b"throw",
        b"then",
        b"catch",
        b"finally",
        b"call",
        b"apply",
        b"bind",
        b"startsWith",
        b"endsWith",
        b"split",
        b"trim",
        b"replace",
        b"match",
        b"test",
        b"exec",
        b"charAt",
        b"charCodeAt",
        b"substring",
        b"toLowerCase",
        b"toUpperCase",
    ];
    let method_targets: BTreeMap<Vec<u8>, Vec<u32>> = method_sets
        .into_iter()
        .filter(|(k, _)| !BUILTIN_METHOD_NAMES.contains(&k.as_slice()))
        .map(|(k, s)| (k, s.into_iter().collect()))
        .collect();

    // Also count approximate method callsites per property name so multi-callsite cold methods
    // aren't duplicated wildly across the bundle.
    let mut prop_call_counts: BTreeMap<Vec<u8>, u32> = BTreeMap::new();
    for f in &prog.functions {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        for &(start, end) in &cfg.ranges {
            let mut rprop: Vec<Option<Vec<u8>>> = vec![None; nregs];
            for pc in start..end {
                let inst = f.code[pc];
                if inst.op == Op::CallMethod {
                    if let Some(p) = rprop.get(inst.args[1] as usize).and_then(|o| o.as_ref()) {
                        *prop_call_counts.entry(p.clone()).or_insert(0) += 1;
                    }
                }
                if matches!(inst.op, Op::GetProp | Op::GetSlot) {
                    if (inst.args[0] as usize) < nregs {
                        rprop[inst.args[0] as usize] =
                            prog.string_const(inst.args[2]).map(|s| s.to_vec());
                    }
                } else if inst.op == Op::Move {
                    let (d, s) = (inst.args[0] as usize, inst.args[1] as usize);
                    if d < nregs && s < nregs {
                        rprop[d] = rprop[s].clone();
                    }
                } else {
                    inst.for_each_def(|d| {
                        if (d as usize) < nregs {
                            rprop[d as usize] = None;
                        }
                    });
                }
            }
        }
    }
    for (prop, targets) in &method_targets {
        if let Some(&cnt) = prop_call_counts.get(prop) {
            for &t in targets {
                callsite_count[t as usize] = callsite_count[t as usize].saturating_add(cnt);
            }
        }
    }

    // Detect arity-dispatch factory calls storing into immutable globals (e.g. `dual(2, body)`),
    // and multi-branch conditional closure globals (e.g. `internalCall`).
    let mut global_factory = BTreeMap::new();
    let mut global_candidates = vec![Vec::new(); prog.globals as usize];
    let mut store_counts = vec![0u32; prog.globals as usize];
    let mut store_site: Vec<Option<(usize, usize)>> = vec![None; prog.globals as usize];
    for (fi, f) in prog.functions.iter().enumerate() {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        for &(start, end) in &cfg.ranges {
            let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
            for pc in start..end {
                let inst = f.code[pc];
                if inst.op == Op::StoreGlobal {
                    let g = inst.args[0] as usize;
                    let is_sentinel = resolve_def(&f.code, &def_pc, inst.args[1], start)
                        .is_some_and(|s| s.op == Op::LoadGlobal && s.args[1] == 3);
                    if !is_sentinel && g >= 5 && g < store_counts.len() {
                        store_counts[g] += 1;
                        store_site[g] = Some((fi, pc));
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

    for g in 5..prog.globals as usize {
        if store_counts[g] != 1 {
            continue;
        }
        let Some((sfi, spc)) = store_site[g] else {
            continue;
        };
        let f = &prog.functions[sfi];
        let cfg = Cfg::build(f);
        let bi = cfg.inst_block[spc];
        let (start, _) = cfg.ranges[bi];
        let nregs = f.reg_count as usize;
        let is_init = facts.init_funcs.contains(&sfi);

        let mut vals = vec![KnownVal::Unknown; nregs];
        let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
        for pc in start..spc {
            let inst = f.code[pc];
            step_simple_known(prog, sfi, inst, &mut vals, facts, is_init);
            inst.for_each_def(|d| {
                if (d as usize) < nregs {
                    def_pc[d as usize] = Some(pc);
                }
            });
        }

        let val_reg = f.code[spc].args[1];
        if let Some(def_inst) = resolve_def(&f.code, &def_pc, val_reg, start) {
            let factory_call = match def_inst.op {
                Op::CallDirect => Some((def_inst.args[1], def_inst.args[3], def_inst.args[4])),
                Op::CallClosure | Op::CallMethod => {
                    if let Some(KnownVal::Closure(target)) =
                        vals.get(def_inst.args[1] as usize).copied()
                    {
                        Some((target, def_inst.args[3], def_inst.args[4]))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some((factory_fi, span, count)) = factory_call {
                let args: Vec<KnownVal> = (0..count as usize)
                    .map(|i| {
                        vals.get(span as usize + i)
                            .copied()
                            .unwrap_or(KnownVal::Conflict)
                    })
                    .collect();
                if let Some(fc) = eval_factory(prog, factory_fi as usize, &args) {
                    global_factory.insert(g, fc);
                    continue;
                }
            }
        }

        if !matches!(facts.global_val[g], KnownVal::Closure(_)) && !cfg.preds[bi].is_empty() {
            let mut cands = BTreeSet::new();
            let mut all_ok = true;
            let mut tracked_reg = val_reg;
            for pc in (start..spc).rev() {
                let ins = f.code[pc];
                if ins.op == Op::Move && ins.args[0] == tracked_reg {
                    tracked_reg = ins.args[1];
                } else {
                    let mut redefined = false;
                    ins.for_each_def(|d| {
                        if d == tracked_reg {
                            redefined = true;
                        }
                    });
                    if redefined {
                        all_ok = false;
                        break;
                    }
                }
            }
            if all_ok {
                fn collect_block_cands(
                    prog: &OptProgram,
                    f: &OptFunc,
                    cfg: &Cfg,
                    method_targets: &BTreeMap<Vec<u8>, Vec<u32>>,
                    bi: usize,
                    mut p_reg: u32,
                    depth: u8,
                    cands: &mut BTreeSet<u32>,
                ) -> bool {
                    let (ps, pe) = cfg.ranges[bi];
                    for pc in (ps..pe).rev() {
                        let ins = f.code[pc];
                        if ins.op == Op::Move && ins.args[0] == p_reg {
                            p_reg = ins.args[1];
                            continue;
                        }
                        if ins.writes_arg0() && ins.args[0] == p_reg {
                            return match ins.op {
                                Op::NewClosure => {
                                    cands.insert(ins.args[1]);
                                    true
                                }
                                Op::GetProp | Op::GetSlot => {
                                    if let Some(key) = prog.string_const(ins.args[2]) {
                                        if let Some(targets) = method_targets.get(key) {
                                            if !targets.is_empty() && targets.len() <= 2 {
                                                for &t in targets {
                                                    cands.insert(t);
                                                }
                                                return true;
                                            }
                                        }
                                    }
                                    false
                                }
                                _ => false,
                            };
                        }
                    }
                    if depth == 0 || cfg.preds[bi].is_empty() {
                        return false;
                    }
                    cfg.preds[bi].iter().all(|&pbi| {
                        collect_block_cands(
                            prog,
                            f,
                            cfg,
                            method_targets,
                            pbi,
                            p_reg,
                            depth - 1,
                            cands,
                        )
                    })
                }
                for &pbi in &cfg.preds[bi] {
                    if !collect_block_cands(
                        prog,
                        f,
                        &cfg,
                        &method_targets,
                        pbi,
                        tracked_reg,
                        2,
                        &mut cands,
                    ) {
                        all_ok = false;
                        break;
                    }
                }
            }
            if all_ok && !cands.is_empty() && cands.len() <= 2 {
                global_candidates[g] = cands.into_iter().collect();
            }
        }
    }

    InlineOracle {
        can_inline,
        new_closure_count,
        func_sites,
        callsite_count,
        calls_param_mask,
        method_targets,
        global_candidates,
        global_factory,
    }
}

/// Detects which parameters (`reg 1..=8`) are directly invoked as callees inside `f`.
fn detect_calls_param_mask(f: &OptFunc) -> u8 {
    let nregs = f.reg_count as usize;
    let mut param_of: Vec<Option<u8>> = vec![None; nregs];
    for k in 0..8usize {
        if 1 + k < nregs {
            param_of[1 + k] = Some(k as u8);
        }
    }
    let mut mask = 0u8;
    for &inst in &f.code {
        if matches!(inst.op, Op::CallMethod | Op::CallClosure) {
            if let Some(Some(k)) = param_of.get(inst.args[1] as usize).copied() {
                mask |= 1 << k;
            }
        }
        if inst.op == Op::Move {
            let (d, s) = (inst.args[0] as usize, inst.args[1] as usize);
            if d < nregs && s < nregs {
                param_of[d] = param_of[s];
            }
        } else {
            inst.for_each_def(|d| {
                if (d as usize) < nregs {
                    param_of[d as usize] = None;
                }
            });
        }
    }
    mask
}

fn eval_factory(prog: &OptProgram, factory_fi: usize, args: &[KnownVal]) -> Option<FactoryClosure> {
    let f = &prog.functions[factory_fi];
    if f.code.len() > 900 {
        return None;
    }
    let mut regs = vec![KnownVal::Unknown; f.reg_count as usize];
    for (i, &a) in args.iter().enumerate() {
        if 1 + i < regs.len() {
            regs[1 + i] = a;
        }
    }
    let mut pc = 0usize;
    for _step in 0..200 {
        if pc >= f.code.len() {
            return None;
        }
        let inst = f.code[pc];
        match inst.op {
            Op::LoadInt => {
                regs[inst.args[0] as usize] = KnownVal::Const(ConstVal::Int(inst.args[1] as i32));
                pc += 1;
            }
            Op::LoadBool => {
                regs[inst.args[0] as usize] = KnownVal::Const(ConstVal::Bool(inst.args[1] != 0));
                pc += 1;
            }
            Op::LoadNull => {
                regs[inst.args[0] as usize] = KnownVal::Const(ConstVal::Null);
                pc += 1;
            }
            Op::LoadUndef => {
                regs[inst.args[0] as usize] = KnownVal::Const(ConstVal::Undef);
                pc += 1;
            }
            Op::LoadConst => {
                regs[inst.args[0] as usize] = match prog.constants.get(inst.args[1] as usize) {
                    Some(Constant::String(_)) => KnownVal::Const(ConstVal::Str(inst.args[1])),
                    Some(Constant::Number(n)) => KnownVal::Const(ConstVal::NumBits(n.to_bits())),
                    None => KnownVal::Conflict,
                };
                pc += 1;
            }
            Op::Move => {
                regs[inst.args[0] as usize] = regs[inst.args[1] as usize];
                pc += 1;
            }
            Op::TypeOf => {
                let s = match regs[inst.args[1] as usize] {
                    KnownVal::Const(ConstVal::Int(_) | ConstVal::NumBits(_)) => {
                        Some(&b"number"[..])
                    }
                    KnownVal::Const(ConstVal::Bool(_)) => Some(&b"boolean"[..]),
                    KnownVal::Const(ConstVal::Str(_)) => Some(&b"string"[..]),
                    KnownVal::Const(ConstVal::Undef) => Some(&b"undefined"[..]),
                    KnownVal::Const(ConstVal::Null) => Some(&b"object"[..]),
                    KnownVal::Closure(_) => Some(&b"function"[..]),
                    _ => None,
                };
                if let Some(bytes) = s {
                    let found = prog
                        .constants
                        .iter()
                        .position(|c| matches!(c, Constant::String(b) if b.as_slice() == bytes));
                    regs[inst.args[0] as usize] = match found {
                        Some(ci) => KnownVal::Const(ConstVal::Str(ci as u32)),
                        None => KnownVal::Conflict,
                    };
                } else {
                    regs[inst.args[0] as usize] = KnownVal::Conflict;
                }
                pc += 1;
            }
            Op::TypeOfIs => {
                let tag = match regs[inst.args[1] as usize] {
                    KnownVal::Const(ConstVal::Undef) => Some(0),
                    KnownVal::Const(ConstVal::Bool(_)) => Some(1),
                    KnownVal::Const(ConstVal::Int(_) | ConstVal::NumBits(_)) => Some(2),
                    KnownVal::Const(ConstVal::Str(_)) => Some(3),
                    KnownVal::Closure(_) => Some(6),
                    KnownVal::Const(ConstVal::Null) => Some(7),
                    _ => None,
                };
                regs[inst.args[0] as usize] = match tag {
                    Some(t) => KnownVal::Const(ConstVal::Bool(t == inst.args[2])),
                    None => KnownVal::Conflict,
                };
                pc += 1;
            }
            Op::StrictEq => {
                let eq = eval_const_strict_eq(
                    prog,
                    regs[inst.args[1] as usize],
                    regs[inst.args[2] as usize],
                )?;
                regs[inst.args[0] as usize] = KnownVal::Const(ConstVal::Bool(eq));
                pc += 1;
            }
            Op::Not => {
                let KnownVal::Const(ConstVal::Bool(b)) = regs[inst.args[1] as usize] else {
                    return None;
                };
                regs[inst.args[0] as usize] = KnownVal::Const(ConstVal::Bool(!b));
                pc += 1;
            }
            Op::Jump => pc = inst.args[0] as usize,
            Op::JumpIfFalse | Op::JumpIfTrue => {
                let KnownVal::Const(ConstVal::Bool(b)) = regs[inst.args[0] as usize] else {
                    return None;
                };
                if b == (inst.op == Op::JumpIfTrue) {
                    pc = inst.args[1] as usize;
                } else {
                    pc += 1;
                }
            }
            Op::JumpIfStrictEq | Op::JumpIfNotStrictEq => {
                let eq = eval_const_strict_eq(
                    prog,
                    regs[inst.args[0] as usize],
                    regs[inst.args[1] as usize],
                )?;
                if eq == (inst.op == Op::JumpIfStrictEq) {
                    pc = inst.args[2] as usize;
                } else {
                    pc += 1;
                }
            }
            Op::CheckFuel | Op::CheckBinding => pc += 1,
            Op::NewClosure => {
                let target_fi = inst.args[1];
                let span = inst.args[2] as usize;
                let count = inst.args[3] as usize;
                let uvs: Vec<KnownVal> = (0..count).map(|u| regs[span + u]).collect();
                let mut cur_r = inst.args[0];
                let mut scan_pc = pc + 1;
                for _ in 0..16 {
                    if scan_pc >= f.code.len() {
                        break;
                    }
                    let next = f.code[scan_pc];
                    match next.op {
                        Op::Return if next.args[0] == cur_r => {
                            return Some(FactoryClosure {
                                wrapper_fi: target_fi,
                                upvalues: uvs,
                            });
                        }
                        Op::Move if next.args[1] == cur_r => {
                            cur_r = next.args[0];
                            scan_pc += 1;
                        }
                        Op::LoadConst | Op::LoadInt | Op::LoadBool | Op::CoreGlobal | Op::Move => {
                            scan_pc += 1;
                        }
                        Op::Call if next.args[3] == 5 && next.args[2] == cur_r => {
                            cur_r = next.args[0];
                            scan_pc += 1;
                        }
                        _ => break,
                    }
                }
                return None;
            }
            _ => return None,
        }
    }
    None
}

fn eval_const_strict_eq(prog: &OptProgram, a: KnownVal, b: KnownVal) -> Option<bool> {
    let KnownVal::Const(ca) = a else {
        return None;
    };
    let KnownVal::Const(cb) = b else {
        return None;
    };
    let num = |c: ConstVal| match c {
        ConstVal::Int(i) => Some(f64::from(i)),
        ConstVal::NumBits(bits) => Some(f64::from_bits(bits)),
        _ => None,
    };
    if let (Some(x), Some(y)) = (num(ca), num(cb)) {
        return Some(x == y);
    }
    match (ca, cb) {
        (ConstVal::Bool(x), ConstVal::Bool(y)) => Some(x == y),
        (ConstVal::Str(x), ConstVal::Str(y)) => {
            Some(prog.string_const(x)? == prog.string_const(y)?)
        }
        (ConstVal::Null, ConstVal::Null) | (ConstVal::Undef, ConstVal::Undef) => Some(true),
        _ => Some(false),
    }
}

pub(super) fn resolve_def(
    code: &[Inst],
    def_pc: &[Option<usize>],
    mut r: u32,
    block_start: usize,
) -> Option<Inst> {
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
        return Some(inst);
    }
    None
}

pub(super) fn step_simple_known(
    prog: &OptProgram,
    fi: usize,
    inst: Inst,
    vals: &mut [KnownVal],
    facts: &ProgramFacts,
    is_init: bool,
) {
    let res = match inst.op {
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
        Op::LoadGlobal => {
            let g = inst.args[1] as usize;
            if g >= 5 && g < facts.global_val.len() && !is_init && facts.global_guaranteed_init[g] {
                facts.global_val[g]
            } else {
                KnownVal::Unknown
            }
        }
        Op::LoadUpvalue => facts
            .upvalue_val
            .get(fi)
            .and_then(|v| v.get(inst.args[1] as usize))
            .copied()
            .unwrap_or(KnownVal::Conflict),
        Op::LoadClosureUpvalue => {
            if let Some(KnownVal::Closure(t)) = vals.get(inst.args[1] as usize).copied() {
                facts
                    .upvalue_val
                    .get(t as usize)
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
        _ => KnownVal::Conflict,
    };
    inst.for_each_def(|d| {
        if (d as usize) < vals.len() {
            vals[d as usize] = res;
        }
    });
}
