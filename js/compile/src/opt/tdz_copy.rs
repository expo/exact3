//! Pass 1b: Closed-world TDZ (`CheckBinding`) elimination, copy propagation, peepholes, and DCE.
use super::ir::{compact_code, Cfg, Inst, OptFunc, OptProgram};
use exact_js_vm_api::bytecode::Op;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const SYMBOL_REGISTRY: u32 = 3;

/// Computes, for each function `fi`, the set of globals `g >= 5` guaranteed to be initialized
/// (`!= SYMBOL_REGISTRY`) whenever `fi` executes.
pub fn compute_init_globals(prog: &OptProgram) -> Vec<BTreeSet<u32>> {
    let n_funcs = prog.functions.len();
    let mut per_func = vec![BTreeSet::new(); n_funcs];

    // Identify single-module `__init__` -> `run` body.
    let Some(init_fi) = prog.functions.iter().position(|f| f.name == "__init__") else {
        return per_func;
    };
    let mut run_candidates = Vec::new();
    for inst in &prog.functions[init_fi].code {
        if inst.op == Op::NewClosure && inst.args[3] == 0 {
            run_candidates.push(inst.args[1] as usize);
        }
    }
    // Single-module artifacts call exactly one top-level body from `__init__`.
    if run_candidates.len() != 1 {
        return per_func;
    }
    let run_fi = run_candidates[0];
    let run = &prog.functions[run_fi];

    // Check which globals ever receive `SYMBOL_REGISTRY` outside `run`.
    let mut sentinel_stored_outside_run = BTreeSet::new();
    for (fi, f) in prog.functions.iter().enumerate() {
        if fi == run_fi {
            continue;
        }
        let mut is_sentinel = BTreeSet::new();
        for inst in &f.code {
            if inst.op == Op::LoadGlobal && inst.args[1] == SYMBOL_REGISTRY {
                is_sentinel.insert(inst.args[0]);
            } else if inst.op == Op::Move {
                if is_sentinel.contains(&inst.args[1]) {
                    is_sentinel.insert(inst.args[0]);
                } else {
                    is_sentinel.remove(&inst.args[0]);
                }
            } else if inst.op == Op::StoreGlobal && is_sentinel.contains(&inst.args[1]) {
                sentinel_stored_outside_run.insert(inst.args[0]);
            } else {
                inst.for_each_def(|d| {
                    is_sentinel.remove(&d);
                });
            }
        }
    }

    // Track in `run`:
    // 1. Earliest PC of any Call/CallMethod/CallConstructor/HostCall/CallBuiltin (before which
    //    no user function can possibly execute).
    // 2. For each global g >= 5 in `run`'s straight-line entry prefix or dominating init blocks,
    //    the PC where it is unconditionally stored with a non-sentinel value (with no later
    //    sentinel store in `run`).
    let cfg = Cfg::build(run);
    let doms = dominators(&cfg);
    // Blocks that dominate every normal Return in `run`.
    let return_blocks: Vec<usize> = cfg
        .ranges
        .iter()
        .enumerate()
        .filter(|&(_, &(_, e))| e > 0 && run.code[e - 1].op == Op::Return)
        .map(|(bi, _)| bi)
        .collect();
    let must_exec_block = |bi: usize| -> bool {
        !return_blocks.is_empty() && return_blocks.iter().all(|&rb| doms[rb].contains(&bi))
    };

    // Detect if any back-edge exists in `run` spanning a PC.
    let mut back_edge_spans: Vec<(usize, usize)> = Vec::new();
    for (pc, inst) in run.code.iter().enumerate() {
        if let Some(t) = inst.target() {
            if (t as usize) <= pc {
                back_edge_spans.push((t as usize, pc));
            }
        }
    }
    let in_any_loop = |pc: usize| back_edge_spans.iter().any(|&(lo, hi)| pc >= lo && pc <= hi);

    // A `Call` to the internal `\0function` wrapper never executes user code.
    let mut is_fn_helper_reg = vec![false; run.reg_count as usize];
    let mut first_call_pc = run.code.len();
    for (pc, inst) in run.code.iter().enumerate() {
        if inst.op == Op::CoreGlobal {
            is_fn_helper_reg[inst.args[0] as usize] =
                prog.string_const(inst.args[1]) == Some(b"\0function");
            continue;
        }
        if inst.op == Op::Call && is_fn_helper_reg[inst.args[1] as usize] {
            is_fn_helper_reg[inst.args[0] as usize] = false;
            continue;
        }
        if matches!(
            inst.op,
            Op::Call
                | Op::CallMethod
                | Op::CallConstructor
                | Op::CallBuiltin
                | Op::HostCall
                | Op::CallExport
        ) {
            first_call_pc = pc;
            break;
        }
        inst.for_each_def(|d| {
            if (d as usize) < is_fn_helper_reg.len() {
                is_fn_helper_reg[d as usize] = false;
            }
        });
    }

    // Find sentinel stores vs non-sentinel stores in `run`.
    let mut is_sentinel_reg = vec![false; run.reg_count as usize];
    let mut last_sentinel_store: BTreeMap<u32, usize> = BTreeMap::new();
    let mut first_non_sentinel_must_store: BTreeMap<u32, usize> = BTreeMap::new();
    let mut non_sentinel_stores: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (pc, inst) in run.code.iter().enumerate() {
        let bi = cfg.inst_block[pc];
        if pc == cfg.ranges[bi].0 {
            // Reset simple intra-block sentinel tracking at block start.
            is_sentinel_reg.fill(false);
        }
        match inst.op {
            Op::LoadGlobal if inst.args[1] == SYMBOL_REGISTRY => {
                is_sentinel_reg[inst.args[0] as usize] = true;
            }
            Op::Move => {
                is_sentinel_reg[inst.args[0] as usize] = is_sentinel_reg[inst.args[1] as usize];
            }
            Op::StoreGlobal => {
                let g = inst.args[0];
                let val = inst.args[1] as usize;
                if g >= 5 {
                    if is_sentinel_reg[val] {
                        last_sentinel_store.insert(g, pc);
                    } else {
                        non_sentinel_stores.entry(g).or_default().push(pc);
                        if must_exec_block(bi) && !in_any_loop(pc) {
                            first_non_sentinel_must_store.entry(g).or_insert(pc);
                        }
                    }
                }
            }
            _ => {
                inst.for_each_def(|d| {
                    if (d as usize) < is_sentinel_reg.len() {
                        is_sentinel_reg[d as usize] = false;
                    }
                });
            }
        }
    }

    // Valid initialized globals: initialized unconditionally in `run` at `init_pc`,
    // and never set back to sentinel after `init_pc` (nor anywhere outside `run`).
    let mut global_init_pc: BTreeMap<u32, usize> = BTreeMap::new();
    for (&g, &init_pc) in &first_non_sentinel_must_store {
        if sentinel_stored_outside_run.contains(&g) {
            continue;
        }
        if last_sentinel_store
            .get(&g)
            .is_some_and(|&spc| spc >= init_pc)
        {
            continue;
        }
        global_init_pc.insert(g, init_pc);
    }

    // Compute earliest birth PC in `run` for every function (when its closure can first exist).
    let mut birth_pc = vec![usize::MAX; n_funcs];
    birth_pc[run_fi] = 0;
    birth_pc[init_fi] = 0;
    for (pc, inst) in run.code.iter().enumerate() {
        if inst.op == Op::NewClosure {
            let child = inst.args[1] as usize;
            birth_pc[child] = birth_pc[child].min(pc);
        }
    }
    // Propagate birth PC through nested `NewClosure`s: a closure created inside `parent`
    // cannot exist before `parent` itself can exist.
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n_funcs];
    for (fi, f) in prog.functions.iter().enumerate() {
        for inst in &f.code {
            if inst.op == Op::NewClosure {
                children[fi].push(inst.args[1] as usize);
            }
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for fi in 0..n_funcs {
            let b = birth_pc[fi];
            if b == usize::MAX {
                continue;
            }
            for &child in &children[fi] {
                if b < birth_pc[child] {
                    birth_pc[child] = b;
                    changed = true;
                }
            }
        }
    }

    // A global `g` initialized at `init_pc` in `run` is guaranteed initialized at entry to `fi`
    // (for `fi != run_fi && fi != init_fi`) if either:
    // - `init_pc < first_call_pc` (e.g. hoisted function declarations & early pure consts), OR
    // - `birth_pc[fi] > init_pc` (closure `fi` cannot even be created until after `g` is stored!),
    //   and no back-edge in `run` jumps from `>= birth_pc[fi]` back to `<= init_pc`.
    for fi in 0..n_funcs {
        if fi == run_fi || fi == init_fi {
            continue;
        }
        let fb = birth_pc[fi];
        for (&g, &init_pc) in &global_init_pc {
            if init_pc < first_call_pc || fb > init_pc {
                per_func[fi].insert(g);
            }
        }
    }
    per_func
}

/// Computes, for each `(fi, upvalue_slot)`, whether that upvalue is guaranteed never to hold
/// `SYMBOL_REGISTRY` (only true when every `NewClosure(fi)` passes a non-sentinel register).
fn compute_non_sentinel_upvalues(
    prog: &OptProgram,
    func_may_be_sentinel_at: &[Vec<Vec<bool>>],
) -> Vec<Vec<bool>> {
    let n_funcs = prog.functions.len();
    let mut non_sentinel: Vec<Vec<bool>> = prog
        .functions
        .iter()
        .map(|f| vec![true; f.upvalues as usize])
        .collect();
    let mut seen_creator = vec![false; n_funcs];
    for (fi, f) in prog.functions.iter().enumerate() {
        for (pc, inst) in f.code.iter().enumerate() {
            if inst.op == Op::NewClosure {
                let child = inst.args[1] as usize;
                let span = inst.args[2] as usize;
                let count = inst.args[3] as usize;
                seen_creator[child] = true;
                for k in 0..count {
                    if func_may_be_sentinel_at[fi][pc][span + k] {
                        non_sentinel[child][k] = false;
                    }
                }
            }
        }
    }
    for fi in 0..n_funcs {
        if !seen_creator[fi] {
            non_sentinel[fi].fill(false);
        }
    }
    non_sentinel
}

/// Runs TDZ (`CheckBinding`) elimination across the closed bundle.
pub fn eliminate_tdz(prog: &mut OptProgram) -> usize {
    if !prog.functions.iter().any(|f| f.name == "__init__") {
        return 0;
    }
    let init_globals = compute_init_globals(prog);
    let n_funcs = prog.functions.len();

    // First compute conservative non-sentinel upvalues (1 round, assuming upvalues may be sentinel,
    // then a second round with proven non-sentinel upvalues).
    let mut non_sentinel_upvals: Vec<Vec<bool>> = prog
        .functions
        .iter()
        .map(|f| vec![false; f.upvalues as usize])
        .collect();

    for _round in 0..2 {
        let mut states = Vec::with_capacity(n_funcs);
        for (fi, f) in prog.functions.iter().enumerate() {
            states.push(analyze_tdz_func(
                f,
                &init_globals[fi],
                &non_sentinel_upvals[fi],
            ));
        }
        non_sentinel_upvals = compute_non_sentinel_upvalues(prog, &states);
    }

    let mut removed = 0usize;
    for (fi, f) in prog.functions.iter_mut().enumerate() {
        let states = analyze_tdz_func(f, &init_globals[fi], &non_sentinel_upvals[fi]);
        let mut keep = vec![true; f.code.len()];
        for (pc, inst) in f.code.iter().enumerate() {
            if inst.op == Op::CheckBinding
                && inst.args[1] == SYMBOL_REGISTRY
                && !states[pc][inst.args[0] as usize]
            {
                keep[pc] = false;
                removed += 1;
            }
        }
        if keep.iter().any(|&k| !k) {
            compact_code(f, &keep);
        }
    }
    removed
}

/// Forward may-be-sentinel dataflow analysis for a single function.
/// Returns `may_sentinel_before[pc][reg]`.
fn analyze_tdz_func(
    f: &OptFunc,
    init_globals: &BTreeSet<u32>,
    non_sentinel_upvals: &[bool],
) -> Vec<Vec<bool>> {
    let n = f.code.len();
    let nregs = f.reg_count as usize;
    let cfg = Cfg::build(f);
    let nb = cfg.ranges.len();
    if nb == 0 {
        return vec![];
    }

    let mut in_state = vec![vec![false; nregs]; nb];
    let mut out_state = vec![vec![false; nregs]; nb];
    let mut worklist: VecDeque<usize> = (0..nb).collect();
    let mut in_work = vec![true; nb];

    while let Some(bi) = worklist.pop_front() {
        in_work[bi] = false;
        let mut state = vec![false; nregs];
        if bi > 0 {
            for &p in &cfg.preds[bi] {
                for r in 0..nregs {
                    state[r] |= out_state[p][r];
                }
            }
        }
        // Handler catch_reg holds a thrown JS value, never SYMBOL_REGISTRY.
        let (s, e) = cfg.ranges[bi];
        for h in &f.handlers {
            if h.handler_pc as usize == s {
                state[h.catch_reg as usize] = false;
            }
        }
        in_state[bi] = state.clone();

        // Also track simple intra-block aliases (reg -> source reg / global) so that a passing
        // CheckBinding clears sentinel status on the underlying local register as well.
        let mut copy_src: Vec<Option<u32>> = vec![None; nregs];
        let mut loaded_global: Vec<Option<u32>> = vec![None; nregs];
        let mut block_checked_globals: BTreeSet<u32> = BTreeSet::new();

        for pc in s..e {
            let inst = f.code[pc];
            step_tdz(
                inst,
                init_globals,
                non_sentinel_upvals,
                &mut state,
                &mut copy_src,
                &mut loaded_global,
                &mut block_checked_globals,
            );
        }
        if state != out_state[bi] {
            out_state[bi] = state;
            for &succ in &cfg.succs[bi] {
                if !in_work[succ] {
                    in_work[succ] = true;
                    worklist.push_back(succ);
                }
            }
        }
    }

    // Re-run once per block to collect exact per-PC `before` states.
    let mut before = vec![vec![false; nregs]; n];
    for bi in 0..nb {
        let (s, e) = cfg.ranges[bi];
        let mut state = in_state[bi].clone();
        let mut copy_src: Vec<Option<u32>> = vec![None; nregs];
        let mut loaded_global: Vec<Option<u32>> = vec![None; nregs];
        let mut block_checked_globals: BTreeSet<u32> = BTreeSet::new();
        for pc in s..e {
            before[pc] = state.clone();
            step_tdz(
                f.code[pc],
                init_globals,
                non_sentinel_upvals,
                &mut state,
                &mut copy_src,
                &mut loaded_global,
                &mut block_checked_globals,
            );
        }
    }
    before
}

fn step_tdz(
    inst: Inst,
    init_globals: &BTreeSet<u32>,
    non_sentinel_upvals: &[bool],
    state: &mut [bool],
    copy_src: &mut [Option<u32>],
    loaded_global: &mut [Option<u32>],
    block_checked_globals: &mut BTreeSet<u32>,
) {
    let invalidate = |d: u32, copy_src: &mut [Option<u32>], loaded_global: &mut [Option<u32>]| {
        copy_src[d as usize] = None;
        loaded_global[d as usize] = None;
        for c in copy_src.iter_mut() {
            if *c == Some(d) {
                *c = None;
            }
        }
    };
    match inst.op {
        Op::LoadGlobal => {
            let d = inst.args[0];
            let g = inst.args[1];
            invalidate(d, copy_src, loaded_global);
            let may = if g == SYMBOL_REGISTRY {
                true
            } else if g < 5 || init_globals.contains(&g) || block_checked_globals.contains(&g) {
                false
            } else {
                true
            };
            state[d as usize] = may;
            if g >= 5 {
                loaded_global[d as usize] = Some(g);
            }
        }
        Op::StoreGlobal => {
            let g = inst.args[0];
            let v = inst.args[1] as usize;
            if state[v] {
                block_checked_globals.remove(&g);
            } else {
                block_checked_globals.insert(g);
            }
        }
        Op::Move => {
            let d = inst.args[0];
            let s = inst.args[1];
            let val = state[s as usize];
            invalidate(d, copy_src, loaded_global);
            state[d as usize] = val;
            if d != s {
                copy_src[d as usize] = Some(s);
            }
        }
        Op::LoadCell => {
            let d = inst.args[0];
            invalidate(d, copy_src, loaded_global);
            state[d as usize] = true;
        }
        Op::LoadUpvalue => {
            let d = inst.args[0];
            let slot = inst.args[1] as usize;
            invalidate(d, copy_src, loaded_global);
            state[d as usize] = !non_sentinel_upvals.get(slot).copied().unwrap_or(false);
        }
        Op::CheckBinding if inst.args[1] == SYMBOL_REGISTRY => {
            let r = inst.args[0] as usize;
            state[r] = false;
            if let Some(src) = copy_src[r] {
                state[src as usize] = false;
            }
            if let Some(g) = loaded_global[r] {
                block_checked_globals.insert(g);
            }
        }
        Op::Call | Op::CallMethod | Op::CallConstructor | Op::CallExport => {
            // A call could theoretically store sentinel? No — JS cannot write SYMBOL_REGISTRY
            // into globals outside module init; still clear `block_checked_globals` conservatively.
            block_checked_globals.clear();
            inst.for_each_def(|d| {
                invalidate(d, copy_src, loaded_global);
                state[d as usize] = false;
            });
        }
        _ => {
            inst.for_each_def(|d| {
                invalidate(d, copy_src, loaded_global);
                state[d as usize] = false;
            });
        }
    }
}

/// Runs basic-block copy propagation, branch peepholes, dead-store elimination, and unreachable
/// block removal on every function in `prog`.
pub fn cleanup(prog: &mut OptProgram) -> usize {
    let mut removed = 0;
    for f in &mut prog.functions {
        for _ in 0..3 {
            let before = f.code.len();
            copy_prop_func(f);
            peephole_func(f);
            dce_func(f);
            let after = f.code.len();
            if after >= before {
                break;
            }
            removed += before - after;
        }
    }
    removed
}

fn copy_prop_func(f: &mut OptFunc) {
    let cfg = Cfg::build(f);
    let nregs = f.reg_count as usize;
    let mut copy_of: Vec<Option<u32>> = vec![None; nregs];

    let resolve = |mut r: u32, copy_of: &[Option<u32>]| -> u32 {
        let mut steps = 0;
        while let Some(src) = copy_of[r as usize] {
            if src == r || steps > 16 {
                break;
            }
            r = src;
            steps += 1;
        }
        r
    };

    let kill = |d: u32, copy_of: &mut [Option<u32>]| {
        copy_of[d as usize] = None;
        for slot in copy_of.iter_mut() {
            if *slot == Some(d) {
                *slot = None;
            }
        }
    };

    for &(s, e) in &cfg.ranges {
        copy_of.fill(None);
        for pc in s..e {
            let inst = &mut f.code[pc];
            inst.map_scalar_uses(|u| resolve(u, &copy_of));
            if inst.op == Op::Move {
                let d = inst.args[0];
                let src = inst.args[1];
                kill(d, &mut copy_of);
                if d != src {
                    copy_of[d as usize] = Some(src);
                }
            } else {
                inst.for_each_def(|d| kill(d, &mut copy_of));
            }
        }
    }
}

fn peephole_func(f: &mut OptFunc) {
    let n = f.code.len();
    if n == 0 {
        return;
    }
    let mut jump_targets = vec![false; n];
    for inst in &f.code {
        if let Some(t) = inst.target() {
            if (t as usize) < n {
                jump_targets[t as usize] = true;
            }
        }
    }
    for h in &f.handlers {
        if (h.handler_pc as usize) < n {
            jump_targets[h.handler_pc as usize] = true;
        }
    }

    let mut keep = vec![true; n];
    for pc in 0..n {
        let inst = f.code[pc];
        if inst.op == Op::Move && inst.args[0] == inst.args[1] {
            keep[pc] = false;
            continue;
        }
        if inst.op == Op::Jump && inst.args[0] as usize == pc + 1 && pc + 1 < n {
            keep[pc] = false;
            continue;
        }
        // `Not(t, x); JumpIfFalse(t, target)` -> `JumpIfTrue(x, target)` (and vice versa).
        // Keep `Not(t, x)` if `t` is still live (DCE will remove `Not` if `t` is dead!).
        if pc + 1 < n && !jump_targets[pc + 1] && inst.op == Op::Not {
            let t = inst.args[0];
            let x = inst.args[1];
            let next = f.code[pc + 1];
            if next.op == Op::JumpIfFalse && next.args[0] == t {
                f.code[pc + 1] = Inst::new(Op::JumpIfTrue, &[x, next.args[1]]);
            } else if next.op == Op::JumpIfTrue && next.args[0] == t {
                f.code[pc + 1] = Inst::new(Op::JumpIfFalse, &[x, next.args[1]]);
            }
        }
    }
    if keep.iter().any(|&k| !k) {
        compact_code(f, &keep);
    }
}

fn dce_func(f: &mut OptFunc) {
    let n = f.code.len();
    if n == 0 {
        return;
    }
    let cfg = Cfg::build(f);
    let nb = cfg.ranges.len();

    // 1. Reachability from block 0.
    let mut reachable = vec![false; nb];
    let mut q = VecDeque::new();
    reachable[0] = true;
    q.push_back(0);
    while let Some(b) = q.pop_front() {
        for &s in &cfg.succs[b] {
            if !reachable[s] {
                reachable[s] = true;
                q.push_back(s);
            }
        }
    }

    // 2. Backwards register liveness using u64 bitsets.
    let nregs = f.reg_count as usize;
    let words = (nregs + 63) / 64;
    let mut live_in = vec![vec![0u64; words]; nb];
    let mut live_out = vec![vec![0u64; words]; nb];

    // Precompute block gen/kill sets (conservative: handler catch_reg is killed at handler entry).
    let mut block_use = vec![vec![0u64; words]; nb];
    let mut block_def = vec![vec![0u64; words]; nb];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        if !reachable[bi] {
            continue;
        }
        let u = &mut block_use[bi];
        let d = &mut block_def[bi];
        for pc in s..e {
            let inst = f.code[pc];
            inst.for_each_use(|r| {
                let r = r as usize;
                if (d[r / 64] & (1u64 << (r % 64))) == 0 {
                    u[r / 64] |= 1u64 << (r % 64);
                }
            });
            inst.for_each_def(|r| {
                let r = r as usize;
                d[r / 64] |= 1u64 << (r % 64);
            });
        }
    }

    let mut changed = true;
    while changed {
        changed = false;
        for bi in (0..nb).rev() {
            if !reachable[bi] {
                continue;
            }
            let mut out = vec![0u64; words];
            for &succ in &cfg.succs[bi] {
                if reachable[succ] {
                    for w in 0..words {
                        out[w] |= live_in[succ][w];
                    }
                }
            }
            let mut inp = vec![0u64; words];
            for w in 0..words {
                inp[w] = block_use[bi][w] | (out[w] & !block_def[bi][w]);
            }
            if inp != live_in[bi] || out != live_out[bi] {
                live_in[bi] = inp;
                live_out[bi] = out;
                changed = true;
            }
        }
    }

    // 3. Walk each block backwards to eliminate dead pure instructions.
    let mut keep = vec![false; n];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        if !reachable[bi] {
            continue;
        }
        // Any instruction inside a try block that can throw may jump to the handler; conservatively
        // union handler `live_in` into `live` throughout the block (already in `live_out` via CFG!).
        let mut live = live_out[bi].clone();
        // Also union handler `live_in` for any enclosing handler so a live value needed in catch
        // is never killed before an instruction that could throw.
        let mut handler_live = vec![0u64; words];
        for h in &f.handlers {
            if (s as u32) >= h.start && (e as u32) <= h.end {
                let hb = cfg.inst_block[h.handler_pc as usize];
                if reachable[hb] {
                    for w in 0..words {
                        handler_live[w] |= live_in[hb][w];
                    }
                }
            }
        }
        for pc in (s..e).rev() {
            let inst = f.code[pc];
            let dead = inst.is_dce_removable()
                && inst.writes_arg0()
                && {
                    let r = inst.args[0] as usize;
                    (live[r / 64] & (1u64 << (r % 64))) == 0
                        && (handler_live[r / 64] & (1u64 << (r % 64))) == 0
                };
            if dead {
                continue;
            }
            keep[pc] = true;
            inst.for_each_def(|r| {
                let r = r as usize;
                live[r / 64] &= !(1u64 << (r % 64));
            });
            inst.for_each_use(|r| {
                let r = r as usize;
                live[r / 64] |= 1u64 << (r % 64);
            });
        }
    }
    if keep.iter().any(|&k| !k) {
        compact_code(f, &keep);
    }
}

/// Simple iterative dominators over CFG basic blocks.
fn dominators(cfg: &Cfg) -> Vec<BTreeSet<usize>> {
    let nb = cfg.ranges.len();
    if nb == 0 {
        return vec![];
    }
    let all: BTreeSet<usize> = (0..nb).collect();
    let mut doms = vec![all; nb];
    doms[0] = BTreeSet::from([0]);
    let mut changed = true;
    while changed {
        changed = false;
        for bi in 1..nb {
            if cfg.preds[bi].is_empty() {
                continue;
            }
            let mut inter: Option<BTreeSet<usize>> = None;
            for &p in &cfg.preds[bi] {
                inter = Some(match inter {
                    None => doms[p].clone(),
                    Some(cur) => cur.intersection(&doms[p]).copied().collect(),
                });
            }
            let mut next = inter.unwrap_or_default();
            next.insert(bi);
            if next != doms[bi] {
                doms[bi] = next;
                changed = true;
            }
        }
    }
    doms
}
