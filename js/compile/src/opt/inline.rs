//! Pass 3: Function inlining, arity-dispatch factory specialization (e.g. `dual`),
//! closed-world guarded method devirtualization (`GuardFunc`), and non-escaping closure
//! argument inlining + slow-path sinking.
use super::direct_calls::{KnownVal, ProgramFacts};
use super::inline_oracle::{
    build_oracle, count_sites, step_simple_known, FactoryClosure, InlineOracle,
};
use super::ir::{compact_code, Cfg, Inst, OptFunc, OptProgram};
use super::tdz_copy;
use exact_js_vm_api::bytecode::{Constant, HandlerRange, Op, Operand};
use std::collections::{BTreeMap, BTreeSet};

const MAX_CALLER_INSNS: usize = 2600;
const MAX_CALLER_REGS: u32 = 3600;
const MAX_CALLER_SITES: usize = 160;
const MAX_LOOP_CALLER_SITES: usize = 240;

pub fn run(prog: &mut OptProgram) {
    for round in 0..3 {
        super::ir::split_alloc_temps(prog);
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

enum InlineSite {
    Direct {
        callee_fi: usize,
        dst: u32,
        recv: u32,
        arg_regs: Vec<u32>,
        upvalues: UpvalueSource,
    },
    Guarded {
        targets: Vec<usize>,
        callee_reg: u32,
        dst: u32,
        recv: u32,
        arg_regs: Vec<u32>,
        orig_inst: Inst,
    },
}

#[derive(Clone)]
enum UpvalueSource {
    None,
    ClosureReg(u32),
    DirectRegs(Vec<u32>),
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

    #[derive(Clone)]
    struct LocalClosure {
        pc: usize,
        block: usize,
        target_fi: usize,
        uv_regs: Vec<u32>,
    }
    let mut local_closures: BTreeMap<u32, LocalClosure> = BTreeMap::new();
    let mut reg_def_count = vec![0u32; nregs];
    let mut catch_regs = vec![false; nregs];
    for h in &f.handlers {
        if (h.catch_reg as usize) < nregs {
            catch_regs[h.catch_reg as usize] = true;
        }
    }
    for (bi, &(start, end)) in cfg.ranges.iter().enumerate() {
        let mut blk_copy: Vec<Option<u32>> = vec![None; nregs];
        for pc in start..end {
            let inst = f.code[pc];
            if inst.op == Op::NewClosure {
                let dst = inst.args[0];
                let span = inst.args[2];
                let count = inst.args[3];
                let uv_regs: Vec<u32> = (span..span + count)
                    .map(|mut ur| {
                        for _ in 0..8 {
                            if let Some(s) = blk_copy.get(ur as usize).copied().flatten() {
                                if s == ur {
                                    break;
                                }
                                ur = s;
                            } else {
                                break;
                            }
                        }
                        ur
                    })
                    .collect();
                local_closures.insert(
                    dst,
                    LocalClosure {
                        pc,
                        block: bi,
                        target_fi: inst.args[1] as usize,
                        uv_regs,
                    },
                );
            }
            if inst.op == Op::Move {
                let (d, s) = (inst.args[0], inst.args[1]);
                for slot in &mut blk_copy {
                    if *slot == Some(d) {
                        *slot = None;
                    }
                }
                if (d as usize) < nregs {
                    blk_copy[d as usize] = if d != s { Some(s) } else { None };
                }
            } else {
                inst.for_each_def(|d| {
                    for slot in &mut blk_copy {
                        if *slot == Some(d) {
                            *slot = None;
                        }
                    }
                    if (d as usize) < nregs {
                        blk_copy[d as usize] = None;
                    }
                });
            }
            inst.for_each_def(|d| {
                if (d as usize) < nregs {
                    reg_def_count[d as usize] += 1;
                }
            });
        }
    }
    local_closures.retain(|&r, _| reg_def_count[r as usize] == 1 && !catch_regs[r as usize]);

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
    let init_caller_sites = count_sites(f);
    let mut budget_sites = init_caller_sites;

    // Identify instructions spanned by any backward branch (loop bodies) so inlining
    // invests feedback-site budget in hot loops rather than cold large functions.
    let mut back_edges: Vec<(usize, usize)> = Vec::new();
    for (pc, inst) in f.code.iter().enumerate() {
        if let Some(t) = inst.target() {
            if (t as usize) <= pc {
                back_edges.push((t as usize, pc));
            }
        }
    }
    let has_loop = !back_edges.is_empty();
    let max_caller_sites = if has_loop {
        MAX_LOOP_CALLER_SITES
    } else {
        MAX_CALLER_SITES
    };
    let is_in_loop = |pc: usize| back_edges.iter().any(|&(lo, hi)| pc >= lo && pc <= hi);

    let mut single_def_vals = vec![KnownVal::Unknown; nregs];
    let mut single_def_global: Vec<Option<usize>> = vec![None; nregs];
    let mut single_def_factory: Vec<Option<FactoryClosure>> = vec![None; nregs];

    for (bi, &(start, end)) in cfg.ranges.iter().enumerate() {
        let mut vals = single_def_vals.clone();
        let mut reg_global = single_def_global.clone();
        let mut reg_prop: Vec<Option<Vec<u8>>> = vec![None; nregs];
        let mut reg_factory = single_def_factory.clone();
        let mut local_copy_of: Vec<Option<u32>> = vec![None; nregs];

        let resolve_arg_reg = |mut r: u32, local_copy_of: &[Option<u32>]| -> u32 {
            for _ in 0..8 {
                if let Some(src) = local_copy_of.get(r as usize).copied().flatten() {
                    if src == r {
                        break;
                    }
                    r = src;
                } else {
                    break;
                }
            }
            r
        };

        for pc in start..end {
            let inst = f.code[pc];
            let mut site: Option<InlineSite> = None;
            let in_loop = is_in_loop(pc);

            match inst.op {
                Op::CallDirect => {
                    let dst = inst.args[0];
                    let target = inst.args[1] as usize;
                    let recv = resolve_arg_reg(inst.args[2], &local_copy_of);
                    let span = inst.args[3];
                    let count = inst.args[4];
                    if target != fi && oracle.should_inline_direct(prog, target, false, in_loop) {
                        let arg_regs = (0..count)
                            .map(|k| resolve_arg_reg(span + k, &local_copy_of))
                            .collect();
                        site = Some(InlineSite::Direct {
                            callee_fi: target,
                            dst,
                            recv,
                            arg_regs,
                            upvalues: UpvalueSource::None,
                        });
                    }
                }
                Op::CallClosure | Op::CallMethod => {
                    let dst = inst.args[0];
                    let callee_r = inst.args[1];
                    let recv = resolve_arg_reg(inst.args[2], &local_copy_of);
                    let span = inst.args[3];
                    let count = inst.args[4];
                    let resolved_callee = resolve_arg_reg(callee_r, &local_copy_of);
                    let make_args = || -> Vec<u32> {
                        (0..count)
                            .map(|k| resolve_arg_reg(span + k, &local_copy_of))
                            .collect()
                    };

                    // Priority 1: Locally created closure (e.g. callback argument inlined from
                    // `internalCall(() => ...)` or `tracer.context(() => ...)`!).
                    if let Some(lc) = resolve_local_closure(resolved_callee)
                        .or_else(|| resolve_local_closure(callee_r))
                    {
                        let target = lc.target_fi;
                        if target != fi && oracle.should_inline_direct(prog, target, true, in_loop)
                        {
                            let direct_uvs = lc.uv_regs.iter().all(|&ur| {
                                (ur as usize) < nregs
                                    && !catch_regs[ur as usize]
                                    && (reg_def_count[ur as usize] <= 1
                                        || (lc.block == bi
                                            && !reg_written_between(&f.code, lc.pc + 1, pc, ur)))
                            });
                            let upvalues = if direct_uvs {
                                UpvalueSource::DirectRegs(lc.uv_regs.clone())
                            } else {
                                UpvalueSource::ClosureReg(resolved_callee)
                            };
                            site = Some(InlineSite::Direct {
                                callee_fi: target,
                                dst,
                                recv,
                                arg_regs: make_args(),
                                upvalues,
                            });
                        }
                    }

                    // Priority 2: Factory closure global (e.g. `dual(2, body)`).
                    if site.is_none() {
                        if let Some(fc) =
                            reg_factory.get(callee_r as usize).and_then(|o| o.as_ref())
                        {
                            let target = fc.wrapper_fi as usize;
                            if target != fi
                                && oracle.can_inline[target]
                                && prog.functions[target].code.len() <= 75
                                && oracle.func_sites[target] <= 4
                            {
                                site = Some(InlineSite::Direct {
                                    callee_fi: target,
                                    dst,
                                    recv,
                                    arg_regs: make_args(),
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
                        if let Some(KnownVal::Closure(target)) =
                            vals.get(callee_r as usize).copied()
                        {
                            let target = target as usize;
                            if target != fi
                                && oracle.should_inline_direct(prog, target, false, in_loop)
                            {
                                site = Some(InlineSite::Direct {
                                    callee_fi: target,
                                    dst,
                                    recv,
                                    arg_regs: make_args(),
                                    upvalues: UpvalueSource::ClosureReg(callee_r),
                                });
                            }
                        }
                    }

                    // Priority 4: Guarded devirtualization for unique/2-way methods or conditional
                    // globals (`tracer.context`, `scheduler.shouldYield`, `memo.alloc`,
                    // `internalCall`, `pushStack`, `popStack`, `getNextSuccessCont`, `getFiberRef`).
                    if site.is_none() && inst.op == Op::CallMethod && round <= 1 {
                        // Detect if any argument is a local non-escaping closure callback!
                        let mut cb_arg_mask = 0u8;
                        for k in 0..(count as usize).min(4) {
                            let ar = resolve_arg_reg(span + k as u32, &local_copy_of);
                            if resolve_local_closure(ar).is_some() {
                                cb_arg_mask |= 1 << k;
                            }
                        }
                        let has_cb_arg = cb_arg_mask != 0;

                        let max_targets = if in_loop && !has_cb_arg { 3 } else { 2 };
                        let raw_cands: Option<Vec<usize>> = if let Some(prop) =
                            reg_prop.get(callee_r as usize).and_then(|o| o.as_ref())
                        {
                            let max_raw = if has_cb_arg {
                                4
                            } else if in_loop {
                                3
                            } else {
                                2
                            };
                            oracle
                                .method_targets
                                .get(prop)
                                .filter(|v| !v.is_empty() && v.len() <= max_raw)
                                .map(|v| v.iter().map(|&x| x as usize).collect())
                        } else if let Some(g) = reg_global.get(callee_r as usize).copied().flatten()
                        {
                            oracle
                                .global_candidates
                                .get(g)
                                .filter(|v| !v.is_empty() && v.len() <= 2)
                                .map(|v| v.iter().map(|&x| x as usize).collect())
                        } else {
                            None
                        };

                        if let Some(mut targets) = raw_cands {
                            if has_cb_arg {
                                let filtered: Vec<usize> = targets
                                    .iter()
                                    .copied()
                                    .filter(|&t| (oracle.calls_param_mask[t] & cb_arg_mask) != 0)
                                    .collect();
                                if !filtered.is_empty() {
                                    targets = filtered;
                                }
                            }
                            if !targets.is_empty() && targets.len() <= max_targets {
                                let all_ok = targets.iter().all(|&t| {
                                    t != fi
                                        && oracle.should_inline_guarded(
                                            prog,
                                            t,
                                            has_cb_arg,
                                            in_loop,
                                            init_caller_sites,
                                        )
                                });
                                if all_ok {
                                    site = Some(InlineSite::Guarded {
                                        targets,
                                        callee_reg: callee_r,
                                        dst,
                                        recv,
                                        arg_regs: make_args(),
                                        orig_inst: inst,
                                    });
                                }
                            }
                        }
                    }
                }
                _ => {}
            }

            if let Some(s) = site {
                let (add_insns, add_regs, add_sites) = match &s {
                    InlineSite::Direct { callee_fi, .. } => (
                        prog.functions[*callee_fi].code.len() + 8,
                        prog.functions[*callee_fi].reg_count,
                        oracle.func_sites[*callee_fi],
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
                        targets.iter().map(|&t| oracle.func_sites[t]).sum::<usize>(),
                    ),
                };
                if budget_insns + add_insns <= MAX_CALLER_INSNS
                    && budget_regs + add_regs <= MAX_CALLER_REGS
                    && budget_sites + add_sites <= max_caller_sites
                {
                    budget_insns += add_insns;
                    budget_regs += add_regs;
                    budget_sites += add_sites;
                    sites.insert(pc, s);
                }
            }

            if inst.op == Op::Move {
                let d = inst.args[0];
                let s = inst.args[1];
                for slot in &mut local_copy_of {
                    if *slot == Some(d) {
                        *slot = None;
                    }
                }
                if (d as usize) < nregs {
                    local_copy_of[d as usize] = if d != s { Some(s) } else { None };
                }
            } else {
                inst.for_each_def(|d| {
                    for slot in &mut local_copy_of {
                        if *slot == Some(d) {
                            *slot = None;
                        }
                    }
                    if (d as usize) < nregs {
                        local_copy_of[d as usize] = None;
                    }
                });
            }

            if inst.op == Op::LoadGlobal {
                let d = inst.args[0] as usize;
                let g = inst.args[1] as usize;
                if d < nregs {
                    reg_global[d] = Some(g);
                    reg_prop[d] = None;
                    reg_factory[d] = oracle.global_factory.get(&g).cloned();
                    if reg_def_count[d] == 1 {
                        single_def_global[d] = reg_global[d];
                        single_def_factory[d] = reg_factory[d].clone();
                    }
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
                    if reg_def_count[d] == 1 {
                        single_def_global[d] = reg_global[d];
                        single_def_factory[d] = reg_factory[d].clone();
                    }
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
                let d = d as usize;
                if d < nregs && reg_def_count[d] == 1 {
                    single_def_vals[d] = vals[d];
                }
            });
        }
    }

    if sites.is_empty() {
        return false;
    }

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

    let arg_count_const: Option<u32> = prog
        .constants
        .iter()
        .position(|c| matches!(c, Constant::String(b) if b.as_slice() == b"\0argumentCount"))
        .map(|i| i as u32);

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
                    arg_regs,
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
                        arg_regs,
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
                    arg_regs,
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
                            arg_regs,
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
    call_args: &[u32],
    upvalues: &UpvalueSource,
    arg_count_const: Option<u32>,
    can_call_direct: &[bool],
    closure_to_global: &BTreeMap<u32, u32>,
    out_code: &mut Vec<Inst>,
    out_handlers: &mut Vec<HandlerRange>,
    local_jump_fixups: &mut Vec<(usize, usize)>,
) {
    let call_argc = call_args.len() as u32;
    if callee.reg_count > 0 {
        out_code.push(Inst::new(Op::Move, &[reg_base, call_recv]));
    }
    for (i, &arg_r) in call_args.iter().enumerate() {
        let i = i as u32;
        if 1 + i < callee.reg_count {
            out_code.push(Inst::new(Op::Move, &[reg_base + 1 + i, arg_r]));
        }
    }
    let live_in = compute_entry_live_in(callee);
    for r in (1 + call_argc)..callee.reg_count {
        if live_in[r as usize] {
            out_code.push(Inst::new(Op::LoadUndef, &[reg_base + r]));
        }
    }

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

    let mut factory_uv_regs: BTreeMap<u32, u32> = BTreeMap::new();
    if let UpvalueSource::Factory { known, .. } = upvalues {
        for inst in &callee.code {
            if inst.op == Op::LoadUpvalue {
                if let Some(&KnownVal::Closure(body_fi)) = known.get(inst.args[1] as usize) {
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
            out_code.push(Inst::new(
                Op::LoadInt,
                &[reg_base + orig.args[0], call_argc],
            ));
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
            Op::CallMethod | Op::CallClosure if factory_uv_regs.contains_key(&orig.args[1]) => {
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
            Op::PushTry | Op::PopTry => {}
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

pub(super) fn fold_const_branches(prog: &mut OptProgram) {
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
                        vals[inst.args[0] as usize] = match prog
                            .constants
                            .get(inst.args[1] as usize)
                        {
                            Some(Constant::Number(n)) if (*n as i32) as f64 == *n && *n != -0.0 => {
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
                        let folded =
                            match (vals[inst.args[1] as usize], vals[inst.args[2] as usize]) {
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
                        let truthy = match vals[inst.args[0] as usize] {
                            Some(CVal::Bool(b)) => Some(b),
                            Some(CVal::Int(i)) => Some(i != 0),
                            None => None,
                        };
                        if let Some(b) = truthy {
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

/// Sinks `r_cb = NewClosure(fi, span, cnt)` into a cold `GuardFunc` bailout block (following
/// 1- or 2-step `GuardFunc` chains!) when `r_cb` is only used inside that cold block.
fn sink_non_escaping_closures(prog: &mut OptProgram) {
    for f in &mut prog.functions {
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        let nb = cfg.ranges.len();
        if nb < 2 {
            continue;
        }

        // Compute exact block `live_in` so we can verify whether a `Move(span_r, r_cb)` before
        // a GuardFunc chain is dead on the fast path(s) and can be sunk together with `NewClosure`.
        let words = (nregs + 63) / 64;
        let mut block_use = vec![vec![0u64; words]; nb];
        let mut block_def = vec![vec![0u64; words]; nb];
        let mut def_count = vec![0u32; nregs];
        let mut use_blocks: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); nregs];
        let mut use_count = vec![0u32; nregs];
        for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
            let u = &mut block_use[bi];
            let d = &mut block_def[bi];
            for pc in s..e {
                let inst = f.code[pc];
                inst.for_each_use(|r| {
                    let ri = r as usize;
                    if ri < nregs {
                        use_blocks[ri].insert(bi);
                        use_count[ri] += 1;
                        if (d[ri / 64] & (1u64 << (ri % 64))) == 0 {
                            u[ri / 64] |= 1u64 << (ri % 64);
                        }
                    }
                });
                inst.for_each_def(|r| {
                    let ri = r as usize;
                    if ri < nregs {
                        def_count[ri] += 1;
                        d[ri / 64] |= 1u64 << (ri % 64);
                    }
                });
            }
        }
        let mut live_in = vec![vec![0u64; words]; nb];
        let mut lchanged = true;
        while lchanged {
            lchanged = false;
            for bi in (0..nb).rev() {
                let mut out = vec![0u64; words];
                for &succ in &cfg.succs[bi] {
                    for w in 0..words {
                        out[w] |= live_in[succ][w];
                    }
                }
                let mut inp = vec![0u64; words];
                for w in 0..words {
                    inp[w] = block_use[bi][w] | (out[w] & !block_def[bi][w]);
                }
                if inp != live_in[bi] {
                    live_in[bi] = inp;
                    lchanged = true;
                }
            }
        }
        let is_live_in = |bi: usize, r: u32| -> bool {
            let r = r as usize;
            (live_in[bi][r / 64] & (1u64 << (r % 64))) != 0
        };

        let mut sinks: Vec<(Vec<usize>, usize, Vec<Inst>)> = Vec::new();
        for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
            let last = f.code[e - 1];
            if last.op != Op::GuardFunc {
                continue;
            }
            // Follow 1- or 2-step GuardFunc chain to the final cold fallback block, recording
            // every fast-path fallthrough block along the chain.
            let mut fast_blocks = Vec::new();
            if e < f.code.len() {
                fast_blocks.push(cfg.inst_block[e]);
            }
            let mut cur_bi = bi;
            let mut slow_pc = last.args[2] as usize;
            let mut slow_bi = cfg.inst_block[slow_pc];
            let mut chain_ok = slow_bi != bi && cfg.preds[slow_bi] == [cur_bi];
            if chain_ok {
                let (ss, se) = cfg.ranges[slow_bi];
                if se == ss + 1 && f.code[ss].op == Op::GuardFunc {
                    if se < f.code.len() {
                        fast_blocks.push(cfg.inst_block[se]);
                    }
                    let next_pc = f.code[ss].args[2] as usize;
                    let next_bi = cfg.inst_block[next_pc];
                    if next_bi != bi && next_bi != slow_bi && cfg.preds[next_bi] == [slow_bi] {
                        cur_bi = slow_bi;
                        slow_pc = next_pc;
                        slow_bi = next_bi;
                        let _ = cur_bi;
                    } else {
                        chain_ok = false;
                    }
                }
            }
            if !chain_ok {
                continue;
            }
            let mut handler_blocks = Vec::new();
            for h in &f.handlers {
                if (s as u32) >= h.start && (e as u32) <= h.end {
                    handler_blocks.push(cfg.inst_block[h.handler_pc as usize]);
                }
            }

            for pc in s..e - 1 {
                let inst = f.code[pc];
                if inst.op != Op::NewClosure {
                    continue;
                }
                let dst = inst.args[0] as usize;
                if def_count[dst] != 1 {
                    continue;
                }
                let span = inst.args[2];
                let count = inst.args[3];
                let uvs_safe =
                    (span..span + count).all(|r| !reg_written_between(&f.code, pc + 1, e, r));
                if !uvs_safe {
                    continue;
                }
                if use_blocks[dst].len() == 1 && use_blocks[dst].contains(&slow_bi) {
                    sinks.push((vec![pc], slow_pc, vec![inst]));
                } else if use_count[dst] == 1
                    && use_blocks[dst].len() == 1
                    && use_blocks[dst].contains(&bi)
                {
                    if let Some(move_pc) = (pc + 1..e - 1)
                        .find(|&p| f.code[p].op == Op::Move && f.code[p].args[1] == inst.args[0])
                    {
                        let mv = f.code[move_pc];
                        let span_r = mv.args[0];
                        let used_later_in_bi = (move_pc + 1..e).any(|p| {
                            let mut u = false;
                            f.code[p].for_each_use(|r| {
                                if r == span_r {
                                    u = true;
                                }
                            });
                            u
                        });
                        let written_later_in_bi =
                            reg_written_between(&f.code, move_pc + 1, e, span_r);
                        let live_on_fast = fast_blocks.iter().any(|&fb| is_live_in(fb, span_r))
                            || handler_blocks.iter().any(|&hb| is_live_in(hb, span_r));
                        if !used_later_in_bi && !written_later_in_bi && !live_on_fast {
                            sinks.push((vec![pc, move_pc], slow_pc, vec![inst, mv]));
                        }
                    }
                }
            }
        }

        if sinks.is_empty() {
            continue;
        }

        let mut remove_pcs = BTreeSet::new();
        let mut insert_before: BTreeMap<usize, Vec<Inst>> = BTreeMap::new();
        for (src_pcs, dst_pc, insns) in sinks {
            for p in src_pcs {
                remove_pcs.insert(p);
            }
            insert_before.entry(dst_pc).or_default().extend(insns);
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
