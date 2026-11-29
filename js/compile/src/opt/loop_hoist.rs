//! Pass 8: Natural loop detection, hoisting `GuardShape` checks for loop-invariant objects
//! into loop preheaders, and promoting guarded property accesses to `GetSlot`/`SetSlot`
//! (supporting overflow slots, non-view `undefined`, absent properties, and in-place slot
//! writes inside the VM span loop).
use super::ir::{Cfg, Inst, OptFunc, OptProgram};
use exact_js_vm_api::bytecode::Op;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub fn run(prog: &mut OptProgram) {
    for f in &mut prog.functions {
        if f.name == "__init__" {
            continue;
        }
        hoist_loop_guards(f);
        promote_slots(f);
    }
}

/// Promotes `GetProp` -> `GetSlot` and `SetProp` -> `SetSlot` so overflow-slot reads,
/// non-view `undefined` slots, absent reads, and in-place property writes stay in the
/// VM span loop while preserving identical fallback semantics on miss.
fn promote_slots(f: &mut OptFunc) {
    for inst in &mut f.code {
        match inst.op {
            Op::GetProp => inst.op = Op::GetSlot,
            Op::SetProp => inst.op = Op::SetSlot,
            _ => {}
        }
    }
}

/// Computes natural loops via dominators and hoists `GuardShape` checks for loop-invariant
/// receiver objects into a preheader block before each loop header.
fn hoist_loop_guards(f: &mut OptFunc) {
    let cfg = Cfg::build(f);
    let nb = cfg.ranges.len();
    if nb < 2 || f.code.len() > 3500 {
        return;
    }

    // Compute dominators using bitsets (Vec<u64>).
    let words = nb.div_ceil(64);
    let mut dom = vec![vec![!0u64; words]; nb];
    // Clear trailing unused bits in last word.
    let tail_mask = if nb % 64 == 0 {
        !0u64
    } else {
        (1u64 << (nb % 64)) - 1
    };
    for d in &mut dom {
        d[words - 1] &= tail_mask;
    }
    dom[0].fill(0);
    dom[0][0] = 1;

    // Only consider reachable blocks from block 0.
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

    let mut tmp = vec![0u64; words];
    loop {
        let mut changed = false;
        for b in 1..nb {
            if !reachable[b] {
                continue;
            }
            let mut first = true;
            for &p in &cfg.preds[b] {
                if !reachable[p] {
                    continue;
                }
                if first {
                    tmp.copy_from_slice(&dom[p]);
                    first = false;
                } else {
                    for w in 0..words {
                        tmp[w] &= dom[p][w];
                    }
                }
            }
            if first {
                continue;
            }
            tmp[b / 64] |= 1u64 << (b % 64);
            if tmp != dom[b] {
                dom[b].copy_from_slice(&tmp);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let dominates = |a: usize, b: usize| -> bool { (dom[b][a / 64] & (1u64 << (a % 64))) != 0 };

    // Collect natural loops keyed by loop header block `h`.
    let mut loops: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for u in 0..nb {
        if !reachable[u] {
            continue;
        }
        for &h in &cfg.succs[u] {
            if h != 0 && dominates(h, u) {
                let body = loops.entry(h).or_default();
                body.insert(h);
                if body.insert(u) {
                    let mut wl = VecDeque::new();
                    wl.push_back(u);
                    while let Some(x) = wl.pop_front() {
                        for &p in &cfg.preds[x] {
                            if reachable[p] && body.insert(p) {
                                wl.push_back(p);
                            }
                        }
                    }
                }
            }
        }
    }

    if loops.is_empty() {
        return;
    }

    // For each loop header `h`, find loop-invariant objects with >= 2 property accesses inside the
    // loop, and prepare hoisted `GuardShape(obj, 0, h_pc)` instructions for its preheader.
    let mut hoists: BTreeMap<usize, (Vec<u32>, BTreeSet<usize>)> = BTreeMap::new();
    for (h, body) in loops {
        // Must not be a catch handler target (cannot redirect exception edges to a preheader).
        let h_pc = cfg.ranges[h].0 as u32;
        if f.handlers.iter().any(|hr| hr.handler_pc == h_pc) {
            continue;
        }
        let mut defined_in_loop = BTreeSet::new();
        let mut prop_counts: BTreeMap<u32, u32> = BTreeMap::new();
        for &b in &body {
            let (s, e) = cfg.ranges[b];
            for pc in s..e {
                let inst = f.code[pc];
                inst.for_each_def(|d| {
                    defined_in_loop.insert(d);
                });
                match inst.op {
                    Op::GetProp | Op::GetSlot => {
                        *prop_counts.entry(inst.args[1]).or_insert(0) += 1;
                    }
                    Op::SetProp | Op::SetSlot => {
                        *prop_counts.entry(inst.args[0]).or_insert(0) += 1;
                    }
                    _ => {}
                }
            }
        }
        // Also exclude catch_reg of any handler whose handler_pc is inside the loop.
        for hr in &f.handlers {
            if body.contains(&cfg.inst_block[hr.handler_pc as usize]) {
                defined_in_loop.insert(hr.catch_reg);
            }
        }
        let mut objs: Vec<u32> = prop_counts
            .into_iter()
            .filter(|&(r, cnt)| cnt >= 2 && !defined_in_loop.contains(&r))
            .map(|(r, _)| r)
            .take(4)
            .collect();
        if !objs.is_empty() {
            objs.sort_unstable();
            hoists.insert(h, (objs, body));
        }
    }

    if hoists.is_empty() {
        return;
    }

    // Insert preheader blocks immediately before each hoisted header PC:
    // - Fallthrough from the preceding block (if outside the loop) naturally enters the preheader!
    // - Jumps from non-loop predecessors targeting `h_pc` redirect to `preheader_pc`!
    // - Back-edges from blocks inside `body` targeting `h_pc` STILL jump directly to `h_pc`!
    let header_pcs: BTreeMap<usize, usize> = hoists
        .keys()
        .map(|&h| (cfg.ranges[h].0, h))
        .collect();

    let old_len = f.code.len();
    let mut old_to_new_header = vec![0u32; old_len + 1];
    let mut old_to_new_preheader = vec![0u32; old_len + 1];
    let mut new_code = Vec::with_capacity(old_len + hoists.len() * 4);
    let mut orig_jumps: Vec<(usize, usize, usize)> = Vec::new(); // (new_pc, src_block, old_target)
    let mut guard_fixups: Vec<(usize, usize)> = Vec::new(); // (guard_new_pc, header_old_pc)

    for (pc, &inst) in f.code.iter().enumerate() {
        let src_bi = cfg.inst_block[pc];
        old_to_new_preheader[pc] = new_code.len() as u32;
        if let Some(&h) = header_pcs.get(&pc) {
            let (objs, body) = &hoists[&h];
            // If the immediately preceding block falls through into `h` AND is inside `body`
            // (a fallthrough back-edge, rare), jump over the preheader to `h`.
            if pc > 0 && body.contains(&cfg.inst_block[pc - 1]) {
                let prev = f.code[pc - 1];
                if !prev.is_terminator() {
                    let jmp_pc = new_code.len();
                    new_code.push(Inst::new(Op::Jump, &[0]));
                    guard_fixups.push((jmp_pc, pc));
                    old_to_new_preheader[pc] = new_code.len() as u32;
                }
            }
            for &obj in objs {
                let gpc = new_code.len();
                new_code.push(Inst::new(Op::GuardShape, &[obj, 0, 0]));
                guard_fixups.push((gpc, pc));
            }
        }
        old_to_new_header[pc] = new_code.len() as u32;
        let npc = new_code.len();
        new_code.push(inst);
        if let Some(t) = inst.target() {
            orig_jumps.push((npc, src_bi, t as usize));
        }
    }
    old_to_new_preheader[old_len] = new_code.len() as u32;
    old_to_new_header[old_len] = new_code.len() as u32;

    for (npc, src_bi, old_t) in orig_jumps {
        let target = if let Some(&h) = header_pcs.get(&old_t) {
            let (_, body) = &hoists[&h];
            if body.contains(&src_bi) {
                // Loop back-edge: skip preheader, jump straight to loop header!
                old_to_new_header[old_t]
            } else {
                // Loop entry edge: run hoisted GuardShape preheader first!
                old_to_new_preheader[old_t]
            }
        } else {
            old_to_new_header[old_t]
        };
        new_code[npc].set_target(target);
    }
    for (gpc, header_old_pc) in guard_fixups {
        new_code[gpc].set_target(old_to_new_header[header_old_pc]);
    }
    for h in &mut f.handlers {
        h.start = old_to_new_preheader[h.start as usize];
        h.end = old_to_new_preheader[h.end as usize];
        h.handler_pc = old_to_new_header[h.handler_pc as usize];
    }
    f.code = new_code;
}
