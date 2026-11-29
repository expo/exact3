//! Pass 1a: Closed-world immutable capture-by-value promotion.
//!
//! Promotes any `NewCell` local variable (and its corresponding closure upvalue slots across
//! the bundle) from a heap-allocated `K::Cell` to a direct register / by-value upvalue whenever
//! no mutation (`StoreCell`) can occur after a closure captures the cell, nor inside any closure
//! that receives it. Connected-component propagation guarantees every `NewClosure` site and its
//! target function agree on whether each upvalue slot holds a `Cell` or a raw value.
use super::ir::{Cfg, Inst, OptFunc, OptProgram};
use exact_js_vm_api::bytecode::Op;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Local(usize, u32),
    Upvalue(usize, u32),
}

#[derive(Clone, Copy)]
enum Origin {
    UpvalDirect(u32),
    CopyForClosure(Node),
}

impl Origin {
    fn node(self, fi: usize) -> Node {
        match self {
            Origin::UpvalDirect(slot) => Node::Upvalue(fi, slot),
            Origin::CopyForClosure(node) => node,
        }
    }
}

pub fn run(prog: &mut OptProgram) -> usize {
    let n_funcs = prog.functions.len();
    let mut nodes: BTreeSet<Node> = BTreeSet::new();
    let mut bad: BTreeSet<Node> = BTreeSet::new();
    let mut adj: BTreeMap<Node, Vec<Node>> = BTreeMap::new();
    let mut upvalue_load_cells: Vec<Vec<(usize, u32)>> = vec![Vec::new(); n_funcs];
    let mut local_cells: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); n_funcs];

    for (fi, f) in prog.functions.iter().enumerate() {
        for slot in 0..f.upvalues {
            nodes.insert(Node::Upvalue(fi, slot));
        }
        analyze_func(
            fi,
            f,
            &mut nodes,
            &mut bad,
            &mut adj,
            &mut local_cells[fi],
            &mut upvalue_load_cells[fi],
        );
    }

    let mut has_edge_to_upval = BTreeSet::new();
    for (&u, vs) in &adj {
        if let Node::Upvalue(..) = u {
            if !vs.is_empty() {
                has_edge_to_upval.insert(u);
            }
        }
    }
    for &node in &nodes {
        if let Node::Upvalue(..) = node {
            if !has_edge_to_upval.contains(&node) {
                bad.insert(node);
            }
        }
    }

    // Bidirectional propagation across capture connected components.
    let mut queue: VecDeque<Node> = bad.iter().copied().collect();
    while let Some(cur) = queue.pop_front() {
        if let Some(neighbors) = adj.get(&cur) {
            for &next in neighbors {
                if bad.insert(next) {
                    queue.push_back(next);
                }
            }
        }
    }

    let mut promoted_locals = 0usize;
    for (fi, f) in prog.functions.iter_mut().enumerate() {
        let good_locals: BTreeSet<u32> = local_cells[fi]
            .iter()
            .copied()
            .filter(|&r| !bad.contains(&Node::Local(fi, r)))
            .collect();
        promoted_locals += good_locals.len();

        let good_upval_loads: BTreeSet<usize> = upvalue_load_cells[fi]
            .iter()
            .filter_map(|&(pc, slot)| (!bad.contains(&Node::Upvalue(fi, slot))).then_some(pc))
            .collect();

        if good_locals.is_empty() && good_upval_loads.is_empty() {
            continue;
        }

        for (pc, inst) in f.code.iter_mut().enumerate() {
            match inst.op {
                Op::NewCell if good_locals.contains(&inst.args[0]) => {
                    *inst = Inst::new(Op::Move, &[inst.args[0], inst.args[1]]);
                }
                Op::StoreCell if good_locals.contains(&inst.args[0]) => {
                    *inst = Inst::new(Op::Move, &[inst.args[0], inst.args[1]]);
                }
                Op::LoadCell if good_locals.contains(&inst.args[1]) => {
                    *inst = Inst::new(Op::Move, &[inst.args[0], inst.args[1]]);
                }
                Op::LoadCell if good_upval_loads.contains(&pc) => {
                    *inst = Inst::new(Op::Move, &[inst.args[0], inst.args[1]]);
                }
                _ => {}
            }
        }
    }
    promoted_locals
}

fn analyze_func(
    fi: usize,
    f: &OptFunc,
    nodes: &mut BTreeSet<Node>,
    bad: &mut BTreeSet<Node>,
    adj: &mut BTreeMap<Node, Vec<Node>>,
    local_cells: &mut BTreeSet<u32>,
    upvalue_load_cells: &mut Vec<(usize, u32)>,
) {
    for inst in &f.code {
        if inst.op == Op::NewCell {
            let r = inst.args[0];
            local_cells.insert(r);
            nodes.insert(Node::Local(fi, r));
        }
    }

    for h in &f.handlers {
        if local_cells.contains(&h.catch_reg) {
            bad.insert(Node::Local(fi, h.catch_reg));
        }
    }
    for inst in &f.code {
        if inst.op != Op::NewCell {
            inst.for_each_def(|d| {
                if local_cells.contains(&d) {
                    bad.insert(Node::Local(fi, d));
                }
            });
        }
    }

    let cfg = Cfg::build(f);
    let nb = cfg.ranges.len();
    if nb == 0 {
        return;
    }

    // Exact block-level register liveness so cell-holding temporaries that are dead at
    // block exit (or overwritten later in the same block) do not falsely poison unrelated
    // cells or upvalues that happen to reuse the same temporary register elsewhere.
    let mut use_b: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); nb];
    let mut def_b: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); nb];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        for pc in s..e {
            let inst = f.code[pc];
            inst.for_each_use(|u| {
                if !def_b[bi].contains(&u) {
                    use_b[bi].insert(u);
                }
            });
            inst.for_each_def(|d| {
                def_b[bi].insert(d);
            });
        }
    }
    let mut live_in: Vec<BTreeSet<u32>> = use_b.clone();
    let mut live_out: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); nb];
    let mut changed = true;
    while changed {
        changed = false;
        for bi in (0..nb).rev() {
            let mut out = BTreeSet::new();
            for &succ in &cfg.succs[bi] {
                out.extend(&live_in[succ]);
            }
            let mut lin = use_b[bi].clone();
            for &r in &out {
                if !def_b[bi].contains(&r) {
                    lin.insert(r);
                }
            }
            if lin != live_in[bi] || out != live_out[bi] {
                live_in[bi] = lin;
                live_out[bi] = out;
                changed = true;
            }
        }
    }
    let mut block_handlers: Vec<Vec<usize>> = vec![Vec::new(); nb];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        for h in &f.handlers {
            if (s as u32) >= h.start && (e as u32) <= h.end {
                block_handlers[bi].push(cfg.inst_block[h.handler_pc as usize]);
            }
        }
    }

    // Track per-block provenance of cell-holding temps and ensure no temp holding a cell
    // escapes across a block boundary (normal exit or enclosing exception handler).
    let mut origins: BTreeMap<u32, Origin> = BTreeMap::new();
    let mut capture_sites: Vec<(u32, usize)> = Vec::new();

    for (bi, &(start, end)) in cfg.ranges.iter().enumerate() {
        origins.clear();
        let handlers = &block_handlers[bi];
        for pc in start..end {
            let inst = f.code[pc];
            match inst.op {
                Op::NewCell => {
                    if local_cells.contains(&inst.args[1]) {
                        bad.insert(Node::Local(fi, inst.args[1]));
                    }
                    if let Some(o) = origins.get(&inst.args[1]).copied() {
                        bad.insert(o.node(fi));
                    }
                    origins.remove(&inst.args[0]);
                }
                Op::LoadCell => {
                    let dst = inst.args[0];
                    let src = inst.args[1];
                    if local_cells.contains(&src) {
                        // Valid read of local cell.
                    } else if let Some(Origin::UpvalDirect(slot)) = origins.get(&src).copied() {
                        upvalue_load_cells.push((pc, slot));
                    } else if let Some(o) = origins.get(&src).copied() {
                        bad.insert(o.node(fi));
                    }
                    origins.remove(&dst);
                }
                Op::StoreCell => {
                    let cell = inst.args[0];
                    let val = inst.args[1];
                    if local_cells.contains(&val) {
                        bad.insert(Node::Local(fi, val));
                    }
                    if let Some(o) = origins.get(&val).copied() {
                        bad.insert(o.node(fi));
                    }
                    if local_cells.contains(&cell) {
                        // Valid store into local cell; reachability checked below.
                    } else if let Some(o) = origins.get(&cell).copied() {
                        bad.insert(o.node(fi));
                    }
                }
                Op::LoadUpvalue => {
                    let dst = inst.args[0];
                    let slot = inst.args[1];
                    let o = Origin::UpvalDirect(slot);
                    if handlers.iter().any(|&hb| live_in[hb].contains(&dst)) {
                        bad.insert(o.node(fi));
                    }
                    origins.insert(dst, o);
                }
                Op::Move => {
                    let dst = inst.args[0];
                    let src = inst.args[1];
                    if local_cells.contains(&src) {
                        let o = Origin::CopyForClosure(Node::Local(fi, src));
                        if handlers.iter().any(|&hb| live_in[hb].contains(&dst)) {
                            bad.insert(o.node(fi));
                        }
                        origins.insert(dst, o);
                    } else if let Some(prev) = origins.get(&src).copied() {
                        let o = Origin::CopyForClosure(prev.node(fi));
                        if handlers.iter().any(|&hb| live_in[hb].contains(&dst)) {
                            bad.insert(o.node(fi));
                        }
                        origins.insert(dst, o);
                    } else {
                        origins.remove(&dst);
                    }
                }
                Op::NewClosure => {
                    let dst = inst.args[0];
                    let child_fi = inst.args[1] as usize;
                    let span = inst.args[2];
                    let count = inst.args[3];
                    for k in 0..count {
                        let r = span + k;
                        let child_node = Node::Upvalue(child_fi, k);
                        let src_node = if local_cells.contains(&r) {
                            Some(Node::Local(fi, r))
                        } else {
                            origins.get(&r).copied().map(|o| o.node(fi))
                        };
                        if let Some(src) = src_node {
                            adj.entry(src).or_default().push(child_node);
                            adj.entry(child_node).or_default().push(src);
                            if let Node::Local(_, cell_r) = src {
                                capture_sites.push((cell_r, pc));
                            }
                        } else {
                            bad.insert(child_node);
                        }
                    }
                    origins.remove(&dst);
                }
                _ => {
                    inst.for_each_use(|u| {
                        if local_cells.contains(&u) {
                            bad.insert(Node::Local(fi, u));
                        }
                        if let Some(o) = origins.get(&u).copied() {
                            bad.insert(o.node(fi));
                        }
                    });
                    inst.for_each_def(|d| {
                        origins.remove(&d);
                    });
                }
            }
        }
        // Any temp still holding a cell at block exit that is live-out into a successor escapes
        // our intra-block tracking; conservatively reject its node.
        for (&r, &origin) in &origins {
            if live_out[bi].contains(&r) {
                bad.insert(origin.node(fi));
            }
        }
    }

    // Check post-capture StoreCell reachability for each candidate local cell.
    let mut sites_by_cell: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (cell_r, pc) in capture_sites {
        if !bad.contains(&Node::Local(fi, cell_r)) {
            sites_by_cell.entry(cell_r).or_default().push(pc);
        }
    }
    for (cell_r, pcs) in sites_by_cell {
        if store_reachable_after_capture(f, cell_r, &pcs) {
            bad.insert(Node::Local(fi, cell_r));
        }
    }
}

fn store_reachable_after_capture(f: &OptFunc, cell_r: u32, capture_pcs: &[usize]) -> bool {
    let n = f.code.len();
    let mut visited = vec![false; n];
    let mut queue = VecDeque::new();

    let push_succs = |pc: usize, visited: &mut [bool], queue: &mut VecDeque<usize>| {
        let inst = f.code[pc];
        match inst.op {
            Op::Jump => {
                let t = inst.args[0] as usize;
                if t < n && !visited[t] {
                    visited[t] = true;
                    queue.push_back(t);
                }
            }
            Op::JumpIfFalse | Op::JumpIfTrue => {
                let t = inst.args[1] as usize;
                if t < n && !visited[t] {
                    visited[t] = true;
                    queue.push_back(t);
                }
                if pc + 1 < n && !visited[pc + 1] {
                    visited[pc + 1] = true;
                    queue.push_back(pc + 1);
                }
            }
            Op::Return | Op::Throw => {}
            _ => {
                if pc + 1 < n && !visited[pc + 1] {
                    visited[pc + 1] = true;
                    queue.push_back(pc + 1);
                }
            }
        }
        for h in &f.handlers {
            if (pc as u32) >= h.start && (pc as u32) < h.end {
                let t = h.handler_pc as usize;
                if t < n && !visited[t] {
                    visited[t] = true;
                    queue.push_back(t);
                }
            }
        }
    };

    for &nc_pc in capture_pcs {
        push_succs(nc_pc, &mut visited, &mut queue);
    }

    while let Some(pc) = queue.pop_front() {
        let inst = f.code[pc];
        if inst.op == Op::StoreCell && inst.args[0] == cell_r {
            return true;
        }
        if inst.op == Op::NewCell && inst.args[0] == cell_r {
            continue;
        }
        push_succs(pc, &mut visited, &mut queue);
    }
    false
}
