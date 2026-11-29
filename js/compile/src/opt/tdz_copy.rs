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

    // Compute non-sentinel upvalues and non-sentinel upvalue cells across 2 rounds.
    let mut non_sentinel_upvals: Vec<Vec<bool>> = prog
        .functions
        .iter()
        .map(|f| vec![false; f.upvalues as usize])
        .collect();
    let mut non_sentinel_upval_cells: Vec<Vec<bool>> = prog
        .functions
        .iter()
        .map(|f| vec![false; f.upvalues as usize])
        .collect();

    for _round in 0..2 {
        let mut states = Vec::with_capacity(n_funcs);
        let mut cell_states = Vec::with_capacity(n_funcs);
        for (fi, f) in prog.functions.iter().enumerate() {
            let (s, cs) = analyze_tdz_func(
                f,
                &init_globals[fi],
                &non_sentinel_upvals[fi],
                &non_sentinel_upval_cells[fi],
            );
            states.push(s);
            cell_states.push(cs);
        }
        non_sentinel_upvals = compute_non_sentinel_upvalues(prog, &states);
        non_sentinel_upval_cells = compute_non_sentinel_upvalues(prog, &cell_states);
    }

    let mut removed = 0usize;
    for (fi, f) in prog.functions.iter_mut().enumerate() {
        let (states, _) = analyze_tdz_func(
            f,
            &init_globals[fi],
            &non_sentinel_upvals[fi],
            &non_sentinel_upval_cells[fi],
        );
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
/// Returns `(may_sentinel_before[pc][reg], cell_may_sentinel_before[pc][reg])`.
fn analyze_tdz_func(
    f: &OptFunc,
    init_globals: &BTreeSet<u32>,
    non_sentinel_upvals: &[bool],
    non_sentinel_upval_cells: &[bool],
) -> (Vec<Vec<bool>>, Vec<Vec<bool>>) {
    let n = f.code.len();
    let nregs = f.reg_count as usize;
    let cfg = Cfg::build(f);
    let nb = cfg.ranges.len();
    if nb == 0 {
        return (vec![], vec![]);
    }

    let mut in_state = vec![vec![false; nregs]; nb];
    let mut out_state = vec![vec![false; nregs]; nb];
    let mut in_cell = vec![vec![false; nregs]; nb];
    let mut out_cell = vec![vec![false; nregs]; nb];
    in_cell[0] = vec![true; nregs];
    let mut worklist: VecDeque<usize> = (0..nb).collect();
    let mut in_work = vec![true; nb];

    while let Some(bi) = worklist.pop_front() {
        in_work[bi] = false;
        let mut state = vec![false; nregs];
        let mut cell_state = if bi == 0 {
            vec![true; nregs]
        } else {
            vec![false; nregs]
        };
        if bi > 0 {
            for &p in &cfg.preds[bi] {
                for r in 0..nregs {
                    state[r] |= out_state[p][r];
                    cell_state[r] |= out_cell[p][r];
                }
            }
        }
        // Handler catch_reg holds a thrown JS value, never SYMBOL_REGISTRY.
        let (s, e) = cfg.ranges[bi];
        for h in &f.handlers {
            if h.handler_pc as usize == s {
                state[h.catch_reg as usize] = false;
                cell_state[h.catch_reg as usize] = true;
            }
        }
        in_state[bi] = state.clone();
        in_cell[bi] = cell_state.clone();

        // Also track simple intra-block aliases (reg -> source reg / global / cell) so that a
        // passing CheckBinding clears sentinel status on the underlying local register / cell.
        let mut copy_src: Vec<Option<u32>> = vec![None; nregs];
        let mut loaded_global: Vec<Option<u32>> = vec![None; nregs];
        let mut loaded_cell: Vec<Option<u32>> = vec![None; nregs];
        let mut block_checked_globals: BTreeSet<u32> = BTreeSet::new();

        for pc in s..e {
            let inst = f.code[pc];
            step_tdz(
                inst,
                init_globals,
                non_sentinel_upvals,
                non_sentinel_upval_cells,
                &mut state,
                &mut cell_state,
                &mut copy_src,
                &mut loaded_global,
                &mut loaded_cell,
                &mut block_checked_globals,
            );
        }
        if state != out_state[bi] || cell_state != out_cell[bi] {
            out_state[bi] = state;
            out_cell[bi] = cell_state;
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
    let mut before_cell = vec![vec![true; nregs]; n];
    for bi in 0..nb {
        let (s, e) = cfg.ranges[bi];
        let mut state = in_state[bi].clone();
        let mut cell_state = in_cell[bi].clone();
        let mut copy_src: Vec<Option<u32>> = vec![None; nregs];
        let mut loaded_global: Vec<Option<u32>> = vec![None; nregs];
        let mut loaded_cell: Vec<Option<u32>> = vec![None; nregs];
        let mut block_checked_globals: BTreeSet<u32> = BTreeSet::new();
        for pc in s..e {
            before[pc] = state.clone();
            before_cell[pc] = cell_state.clone();
            step_tdz(
                f.code[pc],
                init_globals,
                non_sentinel_upvals,
                non_sentinel_upval_cells,
                &mut state,
                &mut cell_state,
                &mut copy_src,
                &mut loaded_global,
                &mut loaded_cell,
                &mut block_checked_globals,
            );
        }
    }
    (before, before_cell)
}

#[allow(clippy::too_many_arguments)]
fn step_tdz(
    inst: Inst,
    init_globals: &BTreeSet<u32>,
    non_sentinel_upvals: &[bool],
    non_sentinel_upval_cells: &[bool],
    state: &mut [bool],
    cell_state: &mut [bool],
    copy_src: &mut [Option<u32>],
    loaded_global: &mut [Option<u32>],
    loaded_cell: &mut [Option<u32>],
    block_checked_globals: &mut BTreeSet<u32>,
) {
    let invalidate = |d: u32,
                      copy_src: &mut [Option<u32>],
                      loaded_global: &mut [Option<u32>],
                      loaded_cell: &mut [Option<u32>]| {
        copy_src[d as usize] = None;
        loaded_global[d as usize] = None;
        loaded_cell[d as usize] = None;
        for c in copy_src.iter_mut() {
            if *c == Some(d) {
                *c = None;
            }
        }
        for c in loaded_cell.iter_mut() {
            if *c == Some(d) {
                *c = None;
            }
        }
    };
    match inst.op {
        Op::LoadGlobal => {
            let d = inst.args[0];
            let g = inst.args[1];
            invalidate(d, copy_src, loaded_global, loaded_cell);
            let may = if g == SYMBOL_REGISTRY {
                true
            } else if g < 5 || init_globals.contains(&g) || block_checked_globals.contains(&g) {
                false
            } else {
                true
            };
            state[d as usize] = may;
            cell_state[d as usize] = true;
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
            let cval = cell_state[s as usize];
            invalidate(d, copy_src, loaded_global, loaded_cell);
            state[d as usize] = val;
            cell_state[d as usize] = cval;
            if d != s {
                copy_src[d as usize] = Some(s);
            }
        }
        Op::NewCell => {
            let d = inst.args[0];
            let init = inst.args[1] as usize;
            let init_may = state[init];
            invalidate(d, copy_src, loaded_global, loaded_cell);
            state[d as usize] = false;
            cell_state[d as usize] = init_may;
        }
        Op::StoreCell => {
            let c = inst.args[0] as usize;
            let v = inst.args[1] as usize;
            cell_state[c] = state[v];
        }
        Op::LoadCell => {
            let d = inst.args[0];
            let c = inst.args[1];
            let val_may = cell_state[c as usize];
            invalidate(d, copy_src, loaded_global, loaded_cell);
            state[d as usize] = val_may;
            cell_state[d as usize] = true;
            if d != c {
                loaded_cell[d as usize] = Some(c);
            }
        }
        Op::LoadUpvalue => {
            let d = inst.args[0];
            let slot = inst.args[1] as usize;
            invalidate(d, copy_src, loaded_global, loaded_cell);
            state[d as usize] = !non_sentinel_upvals.get(slot).copied().unwrap_or(false);
            cell_state[d as usize] = !non_sentinel_upval_cells.get(slot).copied().unwrap_or(false);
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
            if let Some(c) = loaded_cell[r] {
                // JS code can never reset an initialized cell back to SYMBOL_REGISTRY.
                cell_state[c as usize] = false;
            }
        }
        Op::Call | Op::CallMethod | Op::CallConstructor | Op::CallExport => {
            block_checked_globals.clear();
            inst.for_each_def(|d| {
                invalidate(d, copy_src, loaded_global, loaded_cell);
                state[d as usize] = false;
                cell_state[d as usize] = true;
            });
        }
        _ => {
            inst.for_each_def(|d| {
                invalidate(d, copy_src, loaded_global, loaded_cell);
                state[d as usize] = false;
                cell_state[d as usize] = true;
            });
        }
    }
}

/// Runs global + basic-block copy propagation, dead-temp destination coalescing, branch
/// peepholes, dead-store elimination, and unreachable block removal on every function in `prog`.
pub fn cleanup(prog: &mut OptProgram) -> usize {
    let mut removed = 0;
    for f in &mut prog.functions {
        for _ in 0..3 {
            let before = f.code.len();
            global_copy_prop_func(f);
            copy_prop_func(f);
            coalesce_moves_func(f);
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

/// Sound cross-block single-definition copy propagation for `Move(d, s)` when `d` has a single
/// definition dominating all its uses and `s` cannot be redefined along any path from `Move(d, s)`
/// to a use of `d`. Eliminates inlined parameter moves and local-variable temp copies (`const proms = []`).
fn global_copy_prop_func(f: &mut OptFunc) {
    let n = f.code.len();
    if n == 0 {
        return;
    }
    let cfg = Cfg::build(f);
    let nb = cfg.ranges.len();
    let nregs = f.reg_count as usize;

    let mut def_count = vec![0u32; nregs];
    let mut single_def: Vec<Option<(usize, usize)>> = vec![None; nregs]; // (bi, pc)
    let mut catch_regs = vec![false; nregs];
    for h in &f.handlers {
        if (h.catch_reg as usize) < nregs {
            catch_regs[h.catch_reg as usize] = true;
        }
    }
    let mut uses_by_reg: Vec<Vec<(usize, usize)>> = vec![Vec::new(); nregs];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        for pc in s..e {
            let inst = f.code[pc];
            inst.for_each_use(|u| {
                if (u as usize) < nregs {
                    uses_by_reg[u as usize].push((bi, pc));
                }
            });
            inst.for_each_def(|d| {
                let di = d as usize;
                if di < nregs {
                    def_count[di] += 1;
                    single_def[di] = Some((bi, pc));
                }
            });
        }
    }

    // Collect candidate single-def `Move(d, s)` instructions first; skip dominators if none exist.
    let mut candidates: Vec<(usize, usize, u32, u32)> = Vec::new();
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        for pc in s..e {
            let inst = f.code[pc];
            if inst.op == Op::Move {
                let (d, src) = (inst.args[0], inst.args[1]);
                let (di, si) = (d as usize, src as usize);
                if d != src
                    && di < nregs
                    && si < nregs
                    && def_count[di] == 1
                    && !catch_regs[di]
                    && def_count[si] <= 1
                    && !catch_regs[si]
                    && !uses_by_reg[di].is_empty()
                {
                    candidates.push((bi, pc, d, src));
                }
            }
        }
    }
    if candidates.is_empty() {
        return;
    }

    let doms = dominators(&cfg);
    let mut block_has_handler = vec![false; nb];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        for h in &f.handlers {
            if (s as u32) >= h.start && (e as u32) <= h.end {
                block_has_handler[bi] = true;
                break;
            }
        }
    }

    let can_reach = |from: usize, target: usize| -> bool {
        let mut seen = vec![false; nb];
        let mut q = VecDeque::new();
        for &succ in &cfg.succs[from] {
            if succ == target {
                return true;
            }
            if !seen[succ] {
                seen[succ] = true;
                q.push_back(succ);
            }
        }
        while let Some(b) = q.pop_front() {
            for &succ in &cfg.succs[b] {
                if succ == target {
                    return true;
                }
                if !seen[succ] {
                    seen[succ] = true;
                    q.push_back(succ);
                }
            }
        }
        false
    };

    let mut replace: Vec<Option<u32>> = vec![None; nregs];
    for (d_bi, d_pc, d, src) in candidates {
        // Every use of `d` must be strictly dominated by `(d_bi, d_pc)`.
        let all_dom = uses_by_reg[d as usize].iter().all(|&(u_bi, u_pc)| {
            if u_bi == d_bi {
                u_pc > d_pc
            } else {
                doms[u_bi].contains(&d_bi)
            }
        });
        if !all_dom {
            continue;
        }
        let src_ok = if def_count[src as usize] == 0 {
            true
        } else if let Some((s_bi, s_pc)) = single_def[src as usize] {
            if s_bi == d_bi {
                s_pc < d_pc && (!block_has_handler[d_bi] || s_pc + 1 == d_pc)
            } else {
                doms[d_bi].contains(&s_bi) && !can_reach(d_bi, s_bi)
            }
        } else {
            false
        };
        if src_ok {
            replace[d as usize] = Some(src);
        }
    }

    if replace.iter().all(|o| o.is_none()) {
        return;
    }

    let resolve = |mut r: u32| -> u32 {
        for _ in 0..16 {
            if let Some(src) = replace.get(r as usize).copied().flatten() {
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

    for inst in &mut f.code {
        inst.map_single_reg_uses(resolve);
    }
}

/// Coalesces adjacent `op tmp, ...; Move target, tmp` into `op target, ...` whenever `tmp` is
/// dead after the `Move` and rewriting `op`'s destination cannot affect an enclosing catch handler.
fn coalesce_moves_func(f: &mut OptFunc) {
    let n = f.code.len();
    if n < 2 {
        return;
    }
    let cfg = Cfg::build(f);
    let nb = cfg.ranges.len();
    let nregs = f.reg_count as usize;
    let words = (nregs + 63) / 64;

    let mut block_use = vec![vec![0u64; words]; nb];
    let mut block_def = vec![vec![0u64; words]; nb];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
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
    let mut live_in = vec![vec![0u64; words]; nb];
    let mut live_out = vec![vec![0u64; words]; nb];
    let mut changed = true;
    while changed {
        changed = false;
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
            if inp != live_in[bi] || out != live_out[bi] {
                live_in[bi] = inp;
                live_out[bi] = out;
                changed = true;
            }
        }
    }

    let mut keep = vec![true; n];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        let mut live = live_out[bi].clone();
        let mut handler_live = vec![0u64; words];
        for h in &f.handlers {
            if (s as u32) >= h.start && (e as u32) <= h.end {
                let hb = cfg.inst_block[h.handler_pc as usize];
                for w in 0..words {
                    handler_live[w] |= live_in[hb][w];
                }
            }
        }
        let mut pc = e;
        while pc > s {
            pc -= 1;
            let inst = f.code[pc];
            // Check if `pc` is `Move(target, tmp)` right after `pc - 1` defining `tmp`,
            // where `tmp` is dead after `pc`!
            if pc > s && inst.op == Op::Move {
                let target = inst.args[0];
                let tmp = inst.args[1];
                let prev = f.code[pc - 1];
                let ti = tmp as usize;
                let tgti = target as usize;
                let tmp_dead_after = (live[ti / 64] & (1u64 << (ti % 64))) == 0
                    && (handler_live[ti / 64] & (1u64 << (ti % 64))) == 0;
                let tgt_safe = (handler_live[tgti / 64] & (1u64 << (tgti % 64))) == 0;
                if tmp != target
                    && tmp_dead_after
                    && tgt_safe
                    && prev.writes_arg0()
                    && !matches!(
                        prev.op,
                        Op::IteratorStep | Op::Move | Op::NewCell | Op::NewClosure
                    )
                    && !(prev.op == Op::TypeOf && target == prev.args[1])
                    && prev.args[0] == tmp
                {
                    f.code[pc - 1].args[0] = target;
                    keep[pc] = false;
                    // Update live set for the deleted Move: `target` is now written at `pc - 1`.
                    continue;
                }
            }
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
            inst.map_single_reg_uses(|u| resolve(u, &copy_of));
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
        // Coalesce adjacent `CheckFuel; CheckFuel` when the second is not a jump target.
        if inst.op == Op::CheckFuel
            && pc + 1 < n
            && !jump_targets[pc + 1]
            && f.code[pc + 1].op == Op::CheckFuel
        {
            keep[pc + 1] = false;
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
            let dead = inst.is_dce_removable() && inst.writes_arg0() && {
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
