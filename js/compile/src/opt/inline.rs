//! Pass 3: Function inlining, arity-dispatch factory specialization (e.g. `dual`),
//! closed-world guarded method devirtualization (`GuardFunc`), and non-escaping closure
//! argument inlining + slow-path sinking.
use super::direct_calls::{ConstVal, KnownVal, ProgramFacts};
use super::ir::{compact_code, Cfg, Inst, OptFunc, OptProgram};
use super::tdz_copy;
use exact_js_vm_api::bytecode::{Constant, HandlerRange, Op, Operand};
use std::collections::{BTreeMap, BTreeSet};

const MAX_CALLER_INSNS: usize = 2600;
const MAX_CALLER_REGS: u32 = 3800;
const MAX_DIRECT_CALLEE_INSNS: usize = 80;
const MAX_GUARDED_METHOD_INSNS: usize = 65;
const MAX_SINGLE_SITE_CLOSURE_INSNS: usize = 280;

#[derive(Clone, Debug)]
struct FactoryClosure {
    wrapper_fi: u32,
    upvalues: Vec<KnownVal>,
}

struct InlineOracle {
    can_inline: Vec<bool>,
    new_closure_count: Vec<u32>,
    method_targets: BTreeMap<Vec<u8>, Vec<u32>>,
    global_candidates: Vec<Vec<u32>>,
    global_factory: BTreeMap<usize, FactoryClosure>,
}

pub fn run(prog: &mut OptProgram) {
    for round in 0..3 {
        let facts = ProgramFacts::analyze(prog);
        let oracle = build_oracle(prog, &facts);
        let mut any_changed = false;
        let nfuncs = prog.functions.len();
        for fi in 0..nfuncs {
            if prog.functions[fi].name == "__init__" {
                continue;
            }
            if inline_in_function(prog, fi, &facts, &oracle, round) {
                any_changed = true;
            }
        }
        if !any_changed {
            break;
        }
        fold_const_branches(prog);
        tdz_copy::cleanup(prog);
        sink_non_escaping_closures(prog);
        tdz_copy::cleanup(prog);
    }
}

fn build_oracle(prog: &OptProgram, facts: &ProgramFacts) -> InlineOracle {
    let nfuncs = prog.functions.len();
    let mut new_closure_count = vec![0u32; nfuncs];
    let mut special_fn = vec![false; nfuncs];

    for f in &prog.functions {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        for &(start, end) in &cfg.ranges {
            let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
            for pc in start..end {
                let inst = f.code[pc];
                if inst.op == Op::NewClosure {
                    new_closure_count[inst.args[1] as usize] += 1;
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
                                if let Some(KnownVal::Closure(target)) =
                                    vals.get(span + i).copied()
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

    let method_targets: BTreeMap<Vec<u8>, Vec<u32>> = method_sets
        .into_iter()
        .map(|(k, s)| (k, s.into_iter().collect()))
        .collect();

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
                        .is_some_and(|s| s.op == Op::LoadGlobal && s.args[1] == 0);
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

        // Compute KnownVal up to spc in this block.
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
        // Check factory call (e.g., `dual(2, body)`).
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

        // Check conditional global initialized from <= 2 predecessor blocks (e.g. `internalCall`),
        // where each branch loads a method/property with <= 2 known closure targets or NewClosure.
        if !matches!(facts.global_val[g], KnownVal::Closure(_)) && !cfg.preds[bi].is_empty() {
            let mut cands = BTreeSet::new();
            let mut all_ok = true;
            // Trace the register written in each predecessor block (following Move in bi).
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
                for &pbi in &cfg.preds[bi] {
                    let (ps, pe) = cfg.ranges[pbi];
                    let mut p_reg = tracked_reg;
                    let mut found = false;
                    for pc in (ps..pe).rev() {
                        let ins = f.code[pc];
                        if ins.op == Op::Move && ins.args[0] == p_reg {
                            p_reg = ins.args[1];
                            continue;
                        }
                        if ins.writes_arg0() && ins.args[0] == p_reg {
                            match ins.op {
                                Op::NewClosure => {
                                    cands.insert(ins.args[1]);
                                    found = true;
                                }
                                Op::GetProp | Op::GetSlot => {
                                    if let Some(key) = prog.string_const(ins.args[2]) {
                                        if let Some(targets) = method_targets.get(key) {
                                            if !targets.is_empty() && targets.len() <= 2 {
                                                for &t in targets {
                                                    cands.insert(t);
                                                }
                                                found = true;
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                            break;
                        }
                    }
                    if !found {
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
        method_targets,
        global_candidates,
        global_factory,
    }
}

/// Abstractly evaluates a factory function (like `dual(arity, body)`) on constant/closure arguments
/// to determine if it deterministically returns `NewClosure(wrapper_fi, captured_args)`.
fn eval_factory(prog: &OptProgram, factory_fi: usize, args: &[KnownVal]) -> Option<FactoryClosure> {
    let f = &prog.functions[factory_fi];
    if f.code.len() > 250 {
        return None;
    }
    let mut regs = vec![KnownVal::Unknown; f.reg_count as usize];
    for (i, &a) in args.iter().enumerate() {
        if 1 + i < regs.len() {
            regs[1 + i] = a;
        }
    }
    let mut pc = 0usize;
    for _step in 0..80 {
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
                    Some(Constant::Number(n)) => {
                        KnownVal::Const(ConstVal::NumBits(n.to_bits()))
                    }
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
                    KnownVal::Const(ConstVal::Int(_) | ConstVal::NumBits(_)) => Some(&b"number"[..]),
                    KnownVal::Const(ConstVal::Bool(_)) => Some(&b"boolean"[..]),
                    KnownVal::Const(ConstVal::Str(_)) => Some(&b"string"[..]),
                    KnownVal::Const(ConstVal::Undef) => Some(&b"undefined"[..]),
                    KnownVal::Const(ConstVal::Null) => Some(&b"object"[..]),
                    KnownVal::Closure(_) => Some(&b"function"[..]),
                    _ => None,
                };
                if let Some(bytes) = s {
                    // Find matching string constant if present in pool.
                    let found = prog.constants.iter().position(|c| {
                        matches!(c, Constant::String(b) if b.as_slice() == bytes)
                    });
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
                let a = regs[inst.args[1] as usize];
                let b = regs[inst.args[2] as usize];
                let eq = eval_const_strict_eq(prog, a, b)?;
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
            Op::Jump => {
                pc = inst.args[0] as usize;
            }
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
            Op::CheckFuel | Op::CheckBinding => {
                pc += 1;
            }
            Op::NewClosure => {
                let target_fi = inst.args[1];
                let span = inst.args[2] as usize;
                let count = inst.args[3] as usize;
                let uvs: Vec<KnownVal> = (0..count).map(|u| regs[span + u]).collect();
                // Check if this closure is directly returned (possibly via Moves or \0function).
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

fn resolve_def(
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

fn step_simple_known(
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

enum InlineSite {
    Direct {
        callee_fi: usize,
        dst: u32,
        recv: u32,
        span: u32,
        count: u32,
        upvalues: UpvalueSource,
    },
    Guarded {
        targets: Vec<usize>,
        callee_reg: u32,
        dst: u32,
        recv: u32,
        span: u32,
        count: u32,
        orig_inst: Inst,
    },
}

#[derive(Clone)]
enum UpvalueSource {
    None,
    ClosureReg(u32),
    DirectRegs(Vec<u32>),
    /// Known constant/closure values for a factory closure's upvalues (e.g. `dual(2, body)`),
    /// falling back to `LoadClosureUpvalue` for any non-closure upvalue.
    Factory {
        callee_reg: u32,
        known: Vec<KnownVal>,
    },
}

fn inline_in_function(
    prog: &mut OptProgram,
    fi: usize,
    facts: &ProgramFacts,
    oracle: &InlineOracle,
    round: usize,
) -> bool {
    if prog.functions[fi].code.len() > MAX_CALLER_INSNS
        || prog.functions[fi].reg_count > MAX_CALLER_REGS
    {
        return false;
    }

    let f = &prog.functions[fi];
    let cfg = Cfg::build(f);
    let nregs = f.reg_count as usize;
    let is_init = facts.init_funcs.contains(&fi);

    // Track local NewClosure definitions across the function (to support direct inlining
    // of non-escaping closure arguments even across a GuardFunc block!).
    #[derive(Clone)]
    struct LocalClosure {
        pc: usize,
        block: usize,
        target_fi: usize,
        uv_regs: Vec<u32>,
    }
    let mut local_closures: BTreeMap<u32, LocalClosure> = BTreeMap::new();
    let mut reg_def_count = vec![0u32; nregs];
    for (bi, &(start, end)) in cfg.ranges.iter().enumerate() {
        for pc in start..end {
            let inst = f.code[pc];
            inst.for_each_def(|d| {
                if (d as usize) < nregs {
                    reg_def_count[d as usize] += 1;
                }
            });
            if inst.op == Op::NewClosure {
                let dst = inst.args[0];
                let span = inst.args[2];
                let count = inst.args[3];
                local_closures.insert(
                    dst,
                    LocalClosure {
                        pc,
                        block: bi,
                        target_fi: inst.args[1] as usize,
                        uv_regs: (span..span + count).collect(),
                    },
                );
            }
        }
    }
    // Keep only single-definition local closures whose upvalue regs are also single-def
    // (or unmodified in the same block).
    local_closures.retain(|&r, _| reg_def_count[r as usize] == 1);

    // Also compute dominating single-def Move chains back to a single-def LocalClosure.
    let mut move_src: Vec<Option<u32>> = vec![None; nregs];
    for inst in &f.code {
        if inst.op == Op::Move {
            let d = inst.args[0] as usize;
            if d < nregs && reg_def_count[d] == 1 {
                move_src[d] = Some(inst.args[1]);
            }
        }
    }
    let resolve_local_closure = |mut r: u32| -> Option<&LocalClosure> {
        for _ in 0..16 {
            if let Some(lc) = local_closures.get(&r) {
                return Some(lc);
            }
            r = (*move_src.get(r as usize)?)?;
        }
        None
    };

    let mut sites: BTreeMap<usize, InlineSite> = BTreeMap::new();
    let mut budget_insns = f.code.len();
    let mut budget_regs = f.reg_count;

    for (bi, &(start, end)) in cfg.ranges.iter().enumerate() {
        let mut vals = vec![KnownVal::Unknown; nregs];
        let mut def_pc: Vec<Option<usize>> = vec![None; nregs];
        let mut reg_global: Vec<Option<usize>> = vec![None; nregs];
        let mut reg_prop: Vec<Option<Vec<u8>>> = vec![None; nregs];
        let mut reg_factory: Vec<Option<FactoryClosure>> = vec![None; nregs];

        for pc in start..end {
            let inst = f.code[pc];
            let mut site: Option<InlineSite> = None;

            match inst.op {
                Op::CallDirect => {
                    let dst = inst.args[0];
                    let target = inst.args[1] as usize;
                    let recv = inst.args[2];
                    let span = inst.args[3];
                    let count = inst.args[4];
                    if target != fi
                        && oracle.can_inline[target]
                        && prog.functions[target].code.len() <= MAX_DIRECT_CALLEE_INSNS
                    {
                        site = Some(InlineSite::Direct {
                            callee_fi: target,
                            dst,
                            recv,
                            span,
                            count,
                            upvalues: UpvalueSource::None,
                        });
                    }
                }
                Op::CallClosure | Op::CallMethod => {
                    let dst = inst.args[0];
                    let callee_r = inst.args[1];
                    let recv = inst.args[2];
                    let span = inst.args[3];
                    let count = inst.args[4];

                    // Priority 1: Locally created closure (e.g. callback argument inlined from
                    // `internalCall(() => ...)` or `tracer.context(() => ...)`!).
                    if let Some(lc) = resolve_local_closure(callee_r) {
                        let target = lc.target_fi;
                        let limit = if oracle.new_closure_count[target] <= 1 {
                            MAX_SINGLE_SITE_CLOSURE_INSNS
                        } else {
                            MAX_DIRECT_CALLEE_INSNS
                        };
                        if target != fi
                            && oracle.can_inline[target]
                            && prog.functions[target].code.len() <= limit
                        {
                            // Check whether upvalue regs can be read directly without LoadClosureUpvalue.
                            let direct_uvs = lc.uv_regs.iter().all(|&ur| {
                                (ur as usize) < nregs
                                    && (reg_def_count[ur as usize] == 1
                                        || (lc.block == bi
                                            && !reg_written_between(&f.code, lc.pc + 1, pc, ur)))
                            });
                            let upvalues = if direct_uvs {
                                UpvalueSource::DirectRegs(lc.uv_regs.clone())
                            } else {
                                UpvalueSource::ClosureReg(callee_r)
                            };
                            site = Some(InlineSite::Direct {
                                callee_fi: target,
                                dst,
                                recv,
                                span,
                                count,
                                upvalues,
                            });
                        }
                    }

                    // Priority 2: Factory closure global (e.g. `dual(2, body)`).
                    if site.is_none() {
                        if let Some(fc) = reg_factory.get(callee_r as usize).and_then(|o| o.as_ref())
                        {
                            let target = fc.wrapper_fi as usize;
                            if target != fi
                                && oracle.can_inline[target]
                                && prog.functions[target].code.len() <= MAX_DIRECT_CALLEE_INSNS
                            {
                                site = Some(InlineSite::Direct {
                                    callee_fi: target,
                                    dst,
                                    recv,
                                    span,
                                    count,
                                    upvalues: UpvalueSource::Factory {
                                        callee_reg: callee_r,
                                        known: fc.upvalues.clone(),
                                    },
                                });
                            }
                        }
                    }

                    // Priority 3: Known Closure(target) from global/upvalue/return.
                    if site.is_none() {
                        if let Some(KnownVal::Closure(target)) = vals.get(callee_r as usize).copied()
                        {
                            let target = target as usize;
                            if target != fi
                                && oracle.can_inline[target]
                                && prog.functions[target].code.len() <= MAX_DIRECT_CALLEE_INSNS
                            {
                                site = Some(InlineSite::Direct {
                                    callee_fi: target,
                                    dst,
                                    recv,
                                    span,
                                    count,
                                    upvalues: UpvalueSource::ClosureReg(callee_r),
                                });
                            }
                        }
                    }

                    // Priority 4: Guarded devirtualization for unique/2-way methods or conditional
                    // globals (e.g. `tracer.context`, `scheduler.shouldYield`, `memo.alloc`,
                    // `internalCall`, `pushStack`, `popStack`, `getNextSuccessCont`, `getFiberRef`).
                    if site.is_none() && inst.op == Op::CallMethod && round <= 1 {
                        let cands: Option<Vec<usize>> = if let Some(prop) =
                            reg_prop.get(callee_r as usize).and_then(|o| o.as_ref())
                        {
                            oracle
                                .method_targets
                                .get(prop)
                                .filter(|v| !v.is_empty() && v.len() <= 2)
                                .map(|v| v.iter().map(|&x| x as usize).collect())
                        } else if let Some(g) =
                            reg_global.get(callee_r as usize).copied().flatten()
                        {
                            oracle
                                .global_candidates
                                .get(g)
                                .filter(|v| !v.is_empty() && v.len() <= 2)
                                .map(|v| v.iter().map(|&x| x as usize).collect())
                        } else {
                            None
                        };

                        if let Some(targets) = cands {
                            let all_ok = targets.iter().all(|&t| {
                                t != fi
                                    && oracle.can_inline[t]
                                    && prog.functions[t].code.len() <= MAX_GUARDED_METHOD_INSNS
                            });
                            if all_ok {
                                site = Some(InlineSite::Guarded {
                                    targets,
                                    callee_reg: callee_r,
                                    dst,
                                    recv,
                                    span,
                                    count,
                                    orig_inst: inst,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }

            if let Some(s) = site {
                let (add_insns, add_regs) = match &s {
                    InlineSite::Direct { callee_fi, .. } => (
                        prog.functions[*callee_fi].code.len() + 8,
                        prog.functions[*callee_fi].reg_count,
                    ),
                    InlineSite::Guarded { targets, .. } => (
                        targets
                            .iter()
                            .map(|&t| prog.functions[t].code.len() + 10)
                            .sum::<usize>()
                            + 4,
                        targets
                            .iter()
                            .map(|&t| prog.functions[t].reg_count)
                            .sum::<u32>(),
                    ),
                };
                if budget_insns + add_insns <= MAX_CALLER_INSNS
                    && budget_regs + add_regs <= MAX_CALLER_REGS
                {
                    budget_insns += add_insns;
                    budget_regs += add_regs;
                    sites.insert(pc, s);
                }
            }

            // Update per-block tracking.
            if inst.op == Op::LoadGlobal {
                let d = inst.args[0] as usize;
                let g = inst.args[1] as usize;
                if d < nregs {
                    reg_global[d] = Some(g);
                    reg_prop[d] = None;
                    reg_factory[d] = oracle.global_factory.get(&g).cloned();
                }
            } else if matches!(inst.op, Op::GetProp | Op::GetSlot) {
                let d = inst.args[0] as usize;
                if d < nregs {
                    reg_global[d] = None;
                    reg_prop[d] = prog.string_const(inst.args[2]).map(|s| s.to_vec());
                    reg_factory[d] = None;
                }
            } else if inst.op == Op::Move {
                let d = inst.args[0] as usize;
                let s = inst.args[1] as usize;
                if d < nregs && s < nregs {
                    reg_global[d] = reg_global[s];
                    reg_prop[d] = reg_prop[s].clone();
                    reg_factory[d] = reg_factory[s].clone();
                }
            } else {
                inst.for_each_def(|d| {
                    let d = d as usize;
                    if d < nregs {
                        reg_global[d] = None;
                        reg_prop[d] = None;
                        reg_factory[d] = None;
                    }
                });
            }
            step_simple_known(prog, fi, inst, &mut vals, facts, is_init);
            inst.for_each_def(|d| {
                if (d as usize) < nregs {
                    def_pc[d as usize] = Some(pc);
                }
            });
        }
    }

    if sites.is_empty() {
        return false;
    }

    // Clone callee snapshots before mutating caller `prog.functions[fi]`.
    let mut callee_clones: BTreeMap<usize, OptFunc> = BTreeMap::new();
    for s in sites.values() {
        match s {
            InlineSite::Direct { callee_fi, .. } => {
                callee_clones
                    .entry(*callee_fi)
                    .or_insert_with(|| prog.functions[*callee_fi].clone());
            }
            InlineSite::Guarded { targets, .. } => {
                for &t in targets {
                    callee_clones
                        .entry(t)
                        .or_insert_with(|| prog.functions[t].clone());
                }
            }
        }
    }

    // Find `\0argumentCount` constant index if any.
    let arg_count_const: Option<u32> = prog
        .constants
        .iter()
        .position(|c| matches!(c, Constant::String(b) if b.as_slice() == b"\0argumentCount"))
        .map(|i| i as u32);

    // Also locate immutable globals that hold known Closure(fi) so `Factory` upvalues of
    // `KnownVal::Closure(body_fi)` can emit direct calls if body_fi has 0 captures!
    let mut closure_to_global: BTreeMap<u32, u32> = BTreeMap::new();
    for (g, &kv) in facts.global_val.iter().enumerate() {
        if g >= 5 && facts.global_guaranteed_init[g] {
            if let KnownVal::Closure(target) = kv {
                closure_to_global.entry(target).or_insert(g as u32);
            }
        }
    }

    let caller = &mut prog.functions[fi];
    let old_len = caller.code.len();
    let mut old_to_new = vec![0u32; old_len + 1];
    let mut new_code = Vec::with_capacity(budget_insns + 16);
    let mut new_handlers = caller.handlers.clone();
    let mut orig_jump_fixups: Vec<(usize, usize)> = Vec::new();
    let mut local_jump_fixups: Vec<(usize, usize)> = Vec::new();

    for pc in 0..old_len {
        old_to_new[pc] = new_code.len() as u32;
        if let Some(site) = sites.get(&pc) {
            match site {
                InlineSite::Direct {
                    callee_fi,
                    dst,
                    recv,
                    span,
                    count,
                    upvalues,
                } => {
                    let callee = &callee_clones[callee_fi];
                    let reg_base = caller.reg_count;
                    caller.reg_count += callee.reg_count;
                    emit_inlined_body(
                        callee,
                        reg_base,
                        *dst,
                        *recv,
                        *span,
                        *count,
                        upvalues,
                        arg_count_const,
                        &facts.can_call_direct,
                        &closure_to_global,
                        &mut new_code,
                        &mut new_handlers,
                        &mut local_jump_fixups,
                    );
                }
                InlineSite::Guarded {
                    targets,
                    callee_reg,
                    dst,
                    recv,
                    span,
                    count,
                    orig_inst,
                } => {
                    let mut done_jumps = Vec::new();
                    for &target_fi in targets {
                        let guard_pc = new_code.len();
                        new_code.push(Inst::new(
                            Op::GuardFunc,
                            &[*callee_reg, target_fi as u32, 0],
                        ));
                        let callee = &callee_clones[&target_fi];
                        let reg_base = caller.reg_count;
                        caller.reg_count += callee.reg_count;
                        emit_inlined_body(
                            callee,
                            reg_base,
                            *dst,
                            *recv,
                            *span,
                            *count,
                            &UpvalueSource::ClosureReg(*callee_reg),
                            arg_count_const,
                            &facts.can_call_direct,
                            &closure_to_global,
                            &mut new_code,
                            &mut new_handlers,
                            &mut local_jump_fixups,
                        );
                        done_jumps.push(new_code.len());
                        new_code.push(Inst::new(Op::Jump, &[0]));
                        let next_pc = new_code.len();
                        local_jump_fixups.push((guard_pc, next_pc));
                    }
                    // Cold fallback: original CallMethod.
                    new_code.push(*orig_inst);
                    let done_pc = new_code.len();
                    for jp in done_jumps {
                        local_jump_fixups.push((jp, done_pc));
                    }
                }
            }
        } else {
            let inst = caller.code[pc];
            let new_pc = new_code.len();
            new_code.push(inst);
            if let Some(t) = inst.target() {
                orig_jump_fixups.push((new_pc, t as usize));
            }
        }
    }
    old_to_new[old_len] = new_code.len() as u32;

    // Remap original caller handlers first (indices 0..caller.handlers.len()).
    let orig_handler_count = caller.handlers.len();
    for h in &mut new_handlers[..orig_handler_count] {
        h.start = old_to_new[h.start as usize];
        h.end = old_to_new[h.end as usize];
        h.handler_pc = old_to_new[h.handler_pc as usize];
    }

    for (new_pc, old_target) in orig_jump_fixups {
        new_code[new_pc].set_target(old_to_new[old_target]);
    }
    for (jump_pc, target_pc) in local_jump_fixups {
        new_code[jump_pc].set_target(target_pc as u32);
    }

    // Deduplicate any accidentally identical handler ranges (keep innermost).
    let mut final_handlers: Vec<HandlerRange> = Vec::with_capacity(new_handlers.len());
    for h in new_handlers {
        if h.start < h.end
            && !(h.start..h.end).contains(&h.handler_pc)
            && !final_handlers
                .iter()
                .any(|o| o.start == h.start && o.end == h.end)
        {
            final_handlers.push(h);
        }
    }

    caller.code = new_code;
    caller.handlers = final_handlers;
    true
}

#[allow(clippy::too_many_arguments)]
fn emit_inlined_body(
    callee: &OptFunc,
    reg_base: u32,
    call_dst: u32,
    call_recv: u32,
    call_span: u32,
    call_argc: u32,
    upvalues: &UpvalueSource,
    arg_count_const: Option<u32>,
    can_call_direct: &[bool],
    closure_to_global: &BTreeMap<u32, u32>,
    out_code: &mut Vec<Inst>,
    out_handlers: &mut Vec<HandlerRange>,
    local_jump_fixups: &mut Vec<(usize, usize)>,
) {
    // Emit receiver + arguments into callee register window.
    if callee.reg_count > 0 {
        out_code.push(Inst::new(Op::Move, &[reg_base, call_recv]));
    }
    for i in 0..call_argc {
        if 1 + i < callee.reg_count {
            out_code.push(Inst::new(Op::Move, &[reg_base + 1 + i, call_span + i]));
        }
    }
    // Initialize any live-in callee registers beyond supplied args to `undefined`.
    let live_in = compute_entry_live_in(callee);
    for r in (1 + call_argc)..callee.reg_count {
        if live_in[r as usize] {
            out_code.push(Inst::new(Op::LoadUndef, &[reg_base + r]));
        }
    }

    // Pre-identify `\0argumentCount` calls inside callee.
    let mut arg_count_calls = BTreeSet::new();
    if let Some(ac_ci) = arg_count_const {
        let cfg = Cfg::build(callee);
        let mut is_ac = vec![false; callee.reg_count as usize];
        for &(s, e) in &cfg.ranges {
            is_ac.fill(false);
            for pc in s..e {
                let inst = callee.code[pc];
                if inst.op == Op::Call && inst.args[3] == 0 && is_ac[inst.args[1] as usize] {
                    arg_count_calls.insert(pc);
                }
                if inst.op == Op::CoreGlobal && inst.args[1] == ac_ci {
                    is_ac[inst.args[0] as usize] = true;
                } else if inst.op == Op::Move {
                    is_ac[inst.args[0] as usize] = is_ac[inst.args[1] as usize];
                } else {
                    inst.for_each_def(|d| is_ac[d as usize] = false);
                }
            }
        }
    }

    // Track if a factory upvalue is known to be `KnownVal::Closure(body_fi)` so calls on it
    // become `CallDirect` or `CallClosure` immediately!
    let mut factory_uv_regs: BTreeMap<u32, u32> = BTreeMap::new(); // callee reg -> known Closure(body_fi)
    if let UpvalueSource::Factory { known, .. } = upvalues {
        for inst in &callee.code {
            if inst.op == Op::LoadUpvalue {
                if let Some(&KnownVal::Closure(body_fi)) = known.get(inst.args[1] as usize) {
                    // Only if this register is single-def in callee.
                    let d = inst.args[0];
                    let defs = callee
                        .code
                        .iter()
                        .filter(|i| {
                            let mut hit = false;
                            i.for_each_def(|r| {
                                if r == d {
                                    hit = true;
                                }
                            });
                            hit
                        })
                        .count();
                    if defs == 1 {
                        factory_uv_regs.insert(d, body_fi);
                    }
                }
            }
        }
    }

    let handler_base = out_handlers.len() as u32;
    let body_len = callee.code.len();
    let mut pc_map = vec![0usize; body_len + 1];
    let mut internal_jumps: Vec<(usize, usize)> = Vec::new();
    let mut return_jumps: Vec<usize> = Vec::new();

    for (pc, &orig) in callee.code.iter().enumerate() {
        pc_map[pc] = out_code.len();
        if arg_count_calls.contains(&pc) {
            out_code.push(Inst::new(Op::LoadInt, &[reg_base + orig.args[0], call_argc]));
            continue;
        }
        match orig.op {
            Op::Return => {
                out_code.push(Inst::new(Op::Move, &[call_dst, reg_base + orig.args[0]]));
                if pc + 1 != body_len {
                    return_jumps.push(out_code.len());
                    out_code.push(Inst::new(Op::Jump, &[0]));
                }
            }
            Op::LoadUpvalue => {
                let dst = reg_base + orig.args[0];
                let uv = orig.args[1] as usize;
                match upvalues {
                    UpvalueSource::DirectRegs(regs) => {
                        out_code.push(Inst::new(Op::Move, &[dst, regs[uv]]));
                    }
                    UpvalueSource::ClosureReg(creg) => {
                        out_code.push(Inst::new(Op::LoadClosureUpvalue, &[dst, *creg, uv as u32]));
                    }
                    UpvalueSource::Factory { callee_reg, known } => {
                        if let Some(&KnownVal::Closure(body_fi)) = known.get(uv) {
                            if let Some(&g) = closure_to_global.get(&body_fi) {
                                out_code.push(Inst::new(Op::LoadGlobal, &[dst, g]));
                            } else {
                                out_code.push(Inst::new(
                                    Op::LoadClosureUpvalue,
                                    &[dst, *callee_reg, uv as u32],
                                ));
                            }
                        } else {
                            out_code.push(Inst::new(
                                Op::LoadClosureUpvalue,
                                &[dst, *callee_reg, uv as u32],
                            ));
                        }
                    }
                    UpvalueSource::None => unreachable!("0-upvalue callee executed LoadUpvalue"),
                }
            }
            Op::CallMethod | Op::CallClosure
                if factory_uv_regs.contains_key(&orig.args[1]) =>
            {
                let body_fi = factory_uv_regs[&orig.args[1]];
                let dst = reg_base + orig.args[0];
                let recv = reg_base + orig.args[2];
                let span = reg_base + orig.args[3];
                let count = orig.args[4];
                if can_call_direct[body_fi as usize] {
                    out_code.push(Inst::new(
                        Op::CallDirect,
                        &[dst, body_fi, recv, span, count],
                    ));
                } else {
                    out_code.push(Inst::new(
                        Op::CallClosure,
                        &[dst, reg_base + orig.args[1], recv, span, count],
                    ));
                }
            }
            Op::PushTry | Op::PopTry => {
                // Skip no-op markers so handler indices cannot drift if trivial handlers are dropped.
            }
            _ => {
                let mut shifted = orig;
                let ops = shifted.op.operands();
                for (i, &kind) in ops.iter().enumerate() {
                    match kind {
                        Operand::Reg | Operand::Span => {
                            shifted.args[i] += reg_base;
                        }
                        Operand::Handler => {
                            shifted.args[i] += handler_base;
                        }
                        _ => {}
                    }
                }
                let out_pc = out_code.len();
                out_code.push(shifted);
                if let Some(t) = orig.target() {
                    internal_jumps.push((out_pc, t as usize));
                }
            }
        }
    }
    let after_pc = out_code.len();
    pc_map[body_len] = after_pc;

    for (out_pc, old_t) in internal_jumps {
        local_jump_fixups.push((out_pc, pc_map[old_t]));
    }
    for jp in return_jumps {
        local_jump_fixups.push((jp, after_pc));
    }

    // Copy non-trivial exception handlers (drop empty `finally {}` handlers whose target is
    // immediately `Throw(catch_reg)`).
    for h in &callee.handlers {
        let is_trivial_rethrow = callee
            .code
            .get(h.handler_pc as usize)
            .is_some_and(|i| i.op == Op::Throw && i.args[0] == h.catch_reg);
        if is_trivial_rethrow {
            continue;
        }
        let start = pc_map[h.start as usize] as u32;
        let end = pc_map[h.end as usize] as u32;
        let handler_pc = pc_map[h.handler_pc as usize] as u32;
        if start < end && !(start..end).contains(&handler_pc) {
            out_handlers.push(HandlerRange {
                start,
                end,
                handler_pc,
                catch_reg: reg_base + h.catch_reg,
            });
        }
    }
}

/// Computes which registers are live-in at PC 0 of `f` (may be read before being written).
fn compute_entry_live_in(f: &OptFunc) -> Vec<bool> {
    let nregs = f.reg_count as usize;
    let cfg = Cfg::build(f);
    let nb = cfg.ranges.len();
    if nb == 0 {
        return vec![false; nregs];
    }
    let mut use_b = vec![vec![false; nregs]; nb];
    let mut def_b = vec![vec![false; nregs]; nb];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        for pc in s..e {
            let inst = f.code[pc];
            inst.for_each_use(|r| {
                let r = r as usize;
                if r < nregs && !def_b[bi][r] {
                    use_b[bi][r] = true;
                }
            });
            inst.for_each_def(|r| {
                let r = r as usize;
                if r < nregs {
                    def_b[bi][r] = true;
                }
            });
        }
    }
    let mut live_in = vec![vec![false; nregs]; nb];
    loop {
        let mut changed = false;
        for bi in (0..nb).rev() {
            for r in 0..nregs {
                let out_r = cfg.succs[bi].iter().any(|&s| live_in[s][r]);
                let in_r = use_b[bi][r] || (out_r && !def_b[bi][r]);
                if in_r != live_in[bi][r] {
                    live_in[bi][r] = in_r;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    live_in[0].clone()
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

/// Folds constant integer/boolean comparisons and conditional branches inside basic blocks
/// (e.g. `LoadInt(2) >= LoadInt(2)` after inlining `dual(2)`).
fn fold_const_branches(prog: &mut OptProgram) {
    #[derive(Clone, Copy)]
    enum CVal {
        Int(i32),
        Bool(bool),
    }

    for f in &mut prog.functions {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        let mut keep = vec![true; f.code.len()];
        let mut changed = false;

        for &(start, end) in &cfg.ranges {
            let mut vals: Vec<Option<CVal>> = vec![None; nregs];
            for pc in start..end {
                let inst = f.code[pc];
                match inst.op {
                    Op::LoadInt => {
                        vals[inst.args[0] as usize] = Some(CVal::Int(inst.args[1] as i32));
                    }
                    Op::LoadBool => {
                        vals[inst.args[0] as usize] = Some(CVal::Bool(inst.args[1] != 0));
                    }
                    Op::LoadConst => {
                        vals[inst.args[0] as usize] =
                            match prog.constants.get(inst.args[1] as usize) {
                                Some(Constant::Number(n))
                                    if (*n as i32) as f64 == *n && *n != -0.0 =>
                                {
                                    Some(CVal::Int(*n as i32))
                                }
                                _ => None,
                            };
                    }
                    Op::Move => {
                        vals[inst.args[0] as usize] = vals[inst.args[1] as usize];
                    }
                    Op::Not => {
                        if let Some(CVal::Bool(b)) = vals[inst.args[1] as usize] {
                            f.code[pc] = Inst::new(Op::LoadBool, &[inst.args[0], u32::from(!b)]);
                            vals[inst.args[0] as usize] = Some(CVal::Bool(!b));
                            changed = true;
                        } else {
                            vals[inst.args[0] as usize] = None;
                        }
                    }
                    Op::Ge | Op::Gt | Op::Le | Op::Lt | Op::StrictEq | Op::Eq => {
                        let folded = match (vals[inst.args[1] as usize], vals[inst.args[2] as usize])
                        {
                            (Some(CVal::Int(a)), Some(CVal::Int(b))) => Some(match inst.op {
                                Op::Ge => a >= b,
                                Op::Gt => a > b,
                                Op::Le => a <= b,
                                Op::Lt => a < b,
                                Op::StrictEq | Op::Eq => a == b,
                                _ => unreachable!(),
                            }),
                            (Some(CVal::Bool(a)), Some(CVal::Bool(b)))
                                if matches!(inst.op, Op::StrictEq | Op::Eq) =>
                            {
                                Some(a == b)
                            }
                            _ => None,
                        };
                        if let Some(res) = folded {
                            f.code[pc] = Inst::new(Op::LoadBool, &[inst.args[0], u32::from(res)]);
                            vals[inst.args[0] as usize] = Some(CVal::Bool(res));
                            changed = true;
                        } else {
                            vals[inst.args[0] as usize] = None;
                        }
                    }
                    Op::JumpIfFalse | Op::JumpIfTrue => {
                        if let Some(CVal::Bool(b)) = vals[inst.args[0] as usize] {
                            let taken = b == (inst.op == Op::JumpIfTrue);
                            if taken {
                                f.code[pc] = Inst::new(Op::Jump, &[inst.args[1]]);
                            } else {
                                keep[pc] = false;
                            }
                            changed = true;
                        }
                    }
                    _ => {
                        inst.for_each_def(|d| {
                            if (d as usize) < nregs {
                                vals[d as usize] = None;
                            }
                        });
                    }
                }
            }
        }
        if changed {
            compact_code(f, &keep);
        }
    }
}

/// Sinks `r_cb = NewClosure(fi, span, cnt)` into a single cold `GuardFunc` bailout block when
/// `r_cb` is only used inside that cold block (e.g. `tracer.context(() => ...)` after inlining
/// the closure body onto the fast path!).
fn sink_non_escaping_closures(prog: &mut OptProgram) {
    for f in &mut prog.functions {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        let nb = cfg.ranges.len();
        if nb < 2 {
            continue;
        }

        // Count defs and collect use blocks for every register.
        let mut def_count = vec![0u32; nregs];
        let mut use_blocks: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); nregs];
        for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
            for pc in s..e {
                let inst = f.code[pc];
                inst.for_each_def(|d| {
                    if (d as usize) < nregs {
                        def_count[d as usize] += 1;
                    }
                });
                inst.for_each_use(|u| {
                    if (u as usize) < nregs {
                        use_blocks[u as usize].insert(bi);
                    }
                });
            }
        }

        // Collect (src_pc, dst_block_start_pc, inst) moves.
        let mut sinks: Vec<(usize, usize, Inst)> = Vec::new();
        for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
            let last = f.code[e - 1];
            if last.op != Op::GuardFunc {
                continue;
            }
            let slow_pc = last.args[2] as usize;
            let slow_bi = cfg.inst_block[slow_pc];
            if slow_bi == bi || cfg.preds[slow_bi].len() != 1 || cfg.preds[slow_bi][0] != bi {
                continue;
            }
            // Ensure no handler boundary differs between `s..e` and `slow_bi`? Actually
            // `NewClosure` cannot throw JS exceptions (only OOM/fuel), and `slow_bi` is inside
            // the same try-range as the GuardFunc callsite!
            for pc in s..e - 1 {
                let inst = f.code[pc];
                if inst.op != Op::NewClosure {
                    continue;
                }
                let dst = inst.args[0] as usize;
                if def_count[dst] != 1 {
                    continue;
                }
                if use_blocks[dst].len() != 1 || !use_blocks[dst].contains(&slow_bi) {
                    continue;
                }
                // Check none of the captured registers are modified between pc+1 and e-1.
                let span = inst.args[2];
                let count = inst.args[3];
                let uvs_safe =
                    (span..span + count).all(|r| !reg_written_between(&f.code, pc + 1, e, r));
                if uvs_safe {
                    sinks.push((pc, slow_pc, inst));
                }
            }
        }

        if sinks.is_empty() {
            continue;
        }

        let mut remove_pcs = BTreeSet::new();
        let mut insert_before: BTreeMap<usize, Vec<Inst>> = BTreeMap::new();
        for (src_pc, dst_pc, inst) in sinks {
            remove_pcs.insert(src_pc);
            insert_before.entry(dst_pc).or_default().push(inst);
        }

        let old_len = f.code.len();
        let mut old_to_new = vec![0u32; old_len + 1];
        let mut new_code = Vec::with_capacity(old_len);
        let mut fixups = Vec::new();
        for (pc, &inst) in f.code.iter().enumerate() {
            old_to_new[pc] = new_code.len() as u32;
            if let Some(inserted) = insert_before.get(&pc) {
                for &ins in inserted {
                    new_code.push(ins);
                }
            }
            if remove_pcs.contains(&pc) {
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
}
