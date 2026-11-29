//! Pass 4: Escape & partial-escape scalar replacement (SROA) for non-escaping objects
//! and empty arrays, plus packed-array `for..of` specialization (`GuardPackedArray`).
use super::ir::{compact_code, Cfg, Inst, OptFunc, OptProgram};
use exact_js_vm_api::bytecode::{Constant, Op};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub fn run(prog: &mut OptProgram) {
    optimize_packed_array_for_of(prog);
    scalar_replace_objects(prog);
    scalar_replace_empty_arrays(prog);
}

/// Specializes `for (const x of arr)` loops when `arr` is a packed array with intact
/// `Array.prototype[Symbol.iterator]` and `ArrayIterator.prototype.next`, using
/// `GuardPackedArray` + `ArrayLen` + `GetElem` in the span loop while keeping the full
/// iterator protocol as fallback.
fn optimize_packed_array_for_of(prog: &mut OptProgram) {
    // Closed-world check: ensure no code mutates `next` on a prototype retrieved via
    // `Object.getPrototypeOf` (which could patch `ArrayIterator.prototype.next` mid-loop).
    let mut uses_get_proto = false;
    let mut mutates_next = false;
    for f in &prog.functions {
        for inst in &f.code {
            if matches!(inst.op, Op::GetProp | Op::GetSlot)
                && prog.string_const(inst.args[2]) == Some(b"getPrototypeOf")
            {
                uses_get_proto = true;
            }
            if matches!(inst.op, Op::SetProp | Op::SetSlot)
                && prog.string_const(inst.args[1]) == Some(b"next")
            {
                mutates_next = true;
            }
        }
    }
    if uses_get_proto && mutates_next {
        return;
    }

    let iter_const: Option<u32> = prog
        .constants
        .iter()
        .position(|c| matches!(c, Constant::String(b) if b.as_slice() == b"iterator"))
        .map(|i| i as u32);
    let Some(iter_ci) = iter_const else {
        return;
    };

    for f in &mut prog.functions {
        if f.name == "__init__" || f.reg_count + 4 > 4000 {
            continue;
        }
        rewrite_for_of_in_func(f, iter_ci);
    }
}

struct ForOfSite {
    setup_pc: usize,
    basic_pc: usize,
    fast_pc: usize,
    end_pc: usize,
    body_pc: usize,
    obj_reg: u32,
    method_reg: u32,
    val_reg: u32,
    index_reg: u32,
}

fn rewrite_for_of_in_func(f: &mut OptFunc, iter_ci: u32) {
    let cfg = Cfg::build(f);
    let nregs = f.reg_count as usize;
    let mut sites: Vec<ForOfSite> = Vec::new();
    let mut used_fast_pcs = BTreeSet::new();

    for &(start, end) in &cfg.ranges {
        let mut is_well_known = vec![false; nregs];
        let mut is_iter_name = vec![false; nregs];
        let mut is_iter_sym = vec![false; nregs];
        let mut sym_start_pc: Vec<Option<usize>> = vec![None; nregs];

        for pc in start..end {
            let inst = f.code[pc];
            match inst.op {
                Op::LoadGlobal if inst.args[1] == 4 => {
                    let d = inst.args[0] as usize;
                    is_well_known[d] = true;
                    is_iter_name[d] = false;
                    is_iter_sym[d] = false;
                    sym_start_pc[d] = Some(pc);
                }
                Op::LoadConst if inst.args[1] == iter_ci => {
                    let d = inst.args[0] as usize;
                    is_well_known[d] = false;
                    is_iter_name[d] = true;
                    is_iter_sym[d] = false;
                    sym_start_pc[d] = Some(pc);
                }
                Op::RegistrySymbol => {
                    let d = inst.args[0] as usize;
                    let r1 = inst.args[1] as usize;
                    let r2 = inst.args[2] as usize;
                    let ok = is_well_known[r1] && is_iter_name[r2];
                    is_well_known[d] = false;
                    is_iter_name[d] = false;
                    is_iter_sym[d] = ok;
                    sym_start_pc[d] = if ok {
                        match (sym_start_pc[r1], sym_start_pc[r2]) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            _ => Some(pc),
                        }
                    } else {
                        None
                    };
                }
                Op::GetElem if is_iter_sym[inst.args[2] as usize] => {
                    let method_reg = inst.args[0];
                    let obj_reg = inst.args[1];
                    let setup_pc = sym_start_pc[inst.args[2] as usize].unwrap_or(pc);
                    // Ensure `obj_reg` is NOT written between `setup_pc` and `pc`.
                    let obj_written = (setup_pc..pc).any(|p| {
                        let mut w = false;
                        f.code[p].for_each_def(|d| {
                            if d == obj_reg {
                                w = true;
                            }
                        });
                        w
                    });
                    // Check `pc + 1` is `JumpIfFalse(method_reg, basic_pc)`.
                    if !obj_written
                        && pc + 1 < end
                        && f.code[pc + 1].op == Op::JumpIfFalse
                        && f.code[pc + 1].args[0] == method_reg
                    {
                        let basic_pc = f.code[pc + 1].args[1] as usize;
                        // Scan from `basic_pc` for `JumpIfFalse(method_reg, fast_pc)`.
                        if let Some(fast_pc) =
                            find_for_of_fast_pc(&f.code, basic_pc, method_reg, obj_reg)
                        {
                            if !used_fast_pcs.contains(&fast_pc)
                                && fast_pc + 2 < f.code.len()
                                && f.code[fast_pc].op == Op::IteratorStep
                                && f.code[fast_pc].args[1] == obj_reg
                                && f.code[fast_pc + 1].op == Op::JumpIfTrue
                                && f.code[fast_pc + 1].args[0] == f.code[fast_pc].args[3]
                            {
                                used_fast_pcs.insert(fast_pc);
                                sites.push(ForOfSite {
                                    setup_pc,
                                    basic_pc,
                                    fast_pc,
                                    end_pc: f.code[fast_pc + 1].args[1] as usize,
                                    body_pc: fast_pc + 2,
                                    obj_reg,
                                    method_reg,
                                    val_reg: f.code[fast_pc].args[0],
                                    index_reg: f.code[fast_pc].args[2],
                                });
                            }
                        }
                    }
                    let d = inst.args[0] as usize;
                    is_well_known[d] = false;
                    is_iter_name[d] = false;
                    is_iter_sym[d] = false;
                    sym_start_pc[d] = None;
                }
                _ => {
                    inst.for_each_def(|d| {
                        let d = d as usize;
                        if d < nregs {
                            is_well_known[d] = false;
                            is_iter_name[d] = false;
                            is_iter_sym[d] = false;
                            sym_start_pc[d] = None;
                        }
                    });
                }
            }
        }
    }

    if sites.is_empty() {
        return;
    }

    let r_len = f.reg_count;
    let r_cmp = f.reg_count + 1;
    let r_one = f.reg_count + 2;
    f.reg_count += 3;

    let mut setup_map: BTreeMap<usize, usize> = BTreeMap::new();
    let mut fast_map: BTreeMap<usize, usize> = BTreeMap::new();
    for (idx, s) in sites.iter().enumerate() {
        setup_map.insert(s.setup_pc, idx);
        fast_map.insert(s.fast_pc, idx);
    }

    let old_len = f.code.len();
    let mut old_to_new = vec![0u32; old_len + 1];
    let mut new_code = Vec::with_capacity(old_len + sites.len() * 12);
    let mut orig_fixups: Vec<(usize, usize)> = Vec::new();
    let mut local_fixups: Vec<(usize, usize)> = Vec::new();

    for (pc, &inst) in f.code.iter().enumerate() {
        old_to_new[pc] = new_code.len() as u32;
        if let Some(&idx) = setup_map.get(&pc) {
            let s = &sites[idx];
            // GuardPackedArray(obj, slow_setup)
            // method = LoadBool(false)
            // Jump(basic_pc)
            // slow_setup: <original LoadGlobal(4)...>
            let g_pc = new_code.len();
            new_code.push(Inst::new(Op::GuardPackedArray, &[s.obj_reg, 0]));
            new_code.push(Inst::new(Op::LoadBool, &[s.method_reg, 0]));
            let j_basic = new_code.len();
            new_code.push(Inst::new(Op::Jump, &[0]));
            let slow_setup = new_code.len();
            local_fixups.push((g_pc, slow_setup));
            orig_fixups.push((j_basic, s.basic_pc));
        }
        if let Some(&idx) = fast_map.get(&pc) {
            let s = &sites[idx];
            // fast_pc:
            //   GuardPackedArray(obj, slow_step)
            //   r_len = ArrayLen(obj)
            //   r_cmp = Lt(index, r_len)
            //   JumpIfFalse(r_cmp, end_pc)
            //   val = GetElem(obj, index)
            //   r_one = LoadInt(1)
            //   index = Increment(index, r_one)
            //   Jump(body_pc)
            // slow_step:
            //   IteratorStep(val, obj, index, done)
            let g_pc = new_code.len();
            new_code.push(Inst::new(Op::GuardPackedArray, &[s.obj_reg, 0]));
            new_code.push(Inst::new(Op::ArrayLen, &[r_len, s.obj_reg]));
            new_code.push(Inst::new(Op::Lt, &[r_cmp, s.index_reg, r_len]));
            let j_end = new_code.len();
            new_code.push(Inst::new(Op::JumpIfFalse, &[r_cmp, 0]));
            new_code.push(Inst::new(Op::GetElem, &[s.val_reg, s.obj_reg, s.index_reg]));
            new_code.push(Inst::new(Op::LoadInt, &[r_one, 1]));
            new_code.push(Inst::new(Op::Increment, &[s.index_reg, s.index_reg, r_one]));
            let j_body = new_code.len();
            new_code.push(Inst::new(Op::Jump, &[0]));
            let slow_step = new_code.len();
            local_fixups.push((g_pc, slow_step));
            orig_fixups.push((j_end, s.end_pc));
            orig_fixups.push((j_body, s.body_pc));
        }
        let npc = new_code.len();
        new_code.push(inst);
        if let Some(t) = inst.target() {
            orig_fixups.push((npc, t as usize));
        }
    }
    old_to_new[old_len] = new_code.len() as u32;

    for (npc, old_t) in orig_fixups {
        new_code[npc].set_target(old_to_new[old_t]);
    }
    for (npc, local_t) in local_fixups {
        new_code[npc].set_target(local_t as u32);
    }
    for h in &mut f.handlers {
        h.start = old_to_new[h.start as usize];
        h.end = old_to_new[h.end as usize];
        h.handler_pc = old_to_new[h.handler_pc as usize];
    }
    f.code = new_code;
}

fn find_for_of_fast_pc(
    code: &[Inst],
    basic_pc: usize,
    method_reg: u32,
    obj_reg: u32,
) -> Option<usize> {
    let limit = (basic_pc + 12).min(code.len());
    for pc in basic_pc..limit {
        let inst = code[pc];
        if inst.op == Op::JumpIfFalse && inst.args[0] == method_reg {
            let t = inst.args[1] as usize;
            if t < code.len() && code[t].op == Op::IteratorStep && code[t].args[1] == obj_reg {
                return Some(t);
            }
        }
    }
    None
}

/// Scalar replacement (with partial-escape cold-path materialization) for `NewObject` and
/// `NewObjectInit`.
fn scalar_replace_objects(prog: &mut OptProgram) {
    let nfuncs = prog.functions.len();
    for fi in 0..nfuncs {
        if prog.functions[fi].name == "__init__" {
            continue;
        }
        // Up to 2 iterations in case SROA of an outer object exposes an inner object.
        for _ in 0..2 {
            if !sroa_objects_in_func(prog, fi) {
                break;
            }
        }
    }
}

fn sroa_objects_in_func(prog: &mut OptProgram, fi: usize) -> bool {
    let f = &prog.functions[fi];
    if f.reg_count > 3600 {
        return false;
    }
    let nregs = f.reg_count as usize;

    // Count definitions per register.
    let mut def_count = vec![0u32; nregs];
    for inst in &f.code {
        inst.for_each_def(|d| {
            if (d as usize) < nregs {
                def_count[d as usize] += 1;
            }
        });
    }

    // Find single-def NewObject / NewObjectInit candidates.
    let mut candidates = Vec::new();
    for (pc, &inst) in f.code.iter().enumerate() {
        if matches!(inst.op, Op::NewObject | Op::NewObjectInit) {
            let r = inst.args[0] as usize;
            if r < nregs && def_count[r] == 1 {
                candidates.push(pc);
            }
        }
    }
    if candidates.is_empty() {
        return false;
    }

    let mut did_any = false;
    // Process one object at a time (rebuild CFG if mutated) to keep indices simple and exact.
    for _attempt in 0..candidates.len() {
        let f = &prog.functions[fi];
        if f.reg_count > 3600 {
            break;
        }
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        let mut def_count = vec![0u32; nregs];
        for inst in &f.code {
            inst.for_each_def(|d| {
                if (d as usize) < nregs {
                    def_count[d as usize] += 1;
                }
            });
        }
        let mut changed_one = false;
        let code_len = prog.functions[fi].code.len();
        for pc in 0..code_len {
            let inst = prog.functions[fi].code[pc];
            if !matches!(inst.op, Op::NewObject | Op::NewObjectInit) {
                continue;
            }
            let obj_reg = inst.args[0];
            if def_count[obj_reg as usize] != 1 {
                continue;
            }
            if try_sroa_one_object(prog, fi, pc, &cfg, &def_count) {
                changed_one = true;
                did_any = true;
                break;
            }
        }
        if !changed_one {
            break;
        }
    }
    did_any
}

fn try_sroa_one_object(
    prog: &mut OptProgram,
    fi: usize,
    alloc_pc: usize,
    cfg: &Cfg,
    def_count: &[u32],
) -> bool {
    let f = &prog.functions[fi];
    let alloc = f.code[alloc_pc];
    let obj_reg = alloc.args[0];
    let shape_idx = alloc.args[1] as usize;
    let alloc_block = cfg.inst_block[alloc_pc];

    // Collect single-def alias chain via `Move(dst, alias)` (only when `dst` has 1 def).
    let mut aliases = BTreeSet::new();
    aliases.insert(obj_reg);
    loop {
        let mut added = false;
        for inst in &f.code {
            if inst.op == Op::Move
                && aliases.contains(&inst.args[1])
                && !aliases.contains(&inst.args[0])
                && def_count[inst.args[0] as usize] == 1
            {
                aliases.insert(inst.args[0]);
                added = true;
            }
        }
        if !added {
            break;
        }
    }

    // Collect initial field keys from shape, plus any dynamic `SetProp` keys written onto `obj_reg`
    // in the function (keeping insertion order). Reject `__proto__` or too many fields.
    let mut field_keys: Vec<u32> = prog.shapes[shape_idx].clone();
    let mut key_to_slot: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
    for (i, &kci) in field_keys.iter().enumerate() {
        let Some(bytes) = prog.string_const(kci) else {
            return false;
        };
        if bytes == b"__proto__" {
            return false;
        }
        key_to_slot.insert(bytes.to_vec(), i);
    }

    // Also detect any additional SetProp/SetSlot keys written to `obj` in `alloc_block` right after
    // `alloc_pc` (before any branch/escape) so `{}` + `obj.a = ...; obj.b = ...` is handled cleanly.
    let (_, alloc_end) = cfg.ranges[alloc_block];
    for pc in (alloc_pc + 1)..alloc_end {
        let inst = f.code[pc];
        if matches!(inst.op, Op::SetProp | Op::SetSlot) && aliases.contains(&inst.args[0]) {
            let kci = inst.args[1];
            let Some(bytes) = prog.string_const(kci) else {
                return false;
            };
            if bytes == b"__proto__" {
                return false;
            }
            if !key_to_slot.contains_key(bytes) {
                let idx = field_keys.len();
                field_keys.push(kci);
                key_to_slot.insert(bytes.to_vec(), idx);
            }
        }
    }
    if field_keys.is_empty() || field_keys.len() > 8 {
        return false;
    }

    // Classify every use of any alias across the function.
    enum UseKind {
        FieldRead(u32, usize),
        FieldWrite(usize, u32),
        FoldBool(u32, bool),
        AliasMove,
        Escape,
    }
    let mut uses: BTreeMap<usize, UseKind> = BTreeMap::new();
    let mut escape_pcs: Vec<usize> = Vec::new();
    let mut non_escape_blocks: BTreeSet<usize> = BTreeSet::new();
    let mut field_read_count = 0usize;

    for (pc, &inst) in f.code.iter().enumerate() {
        if pc == alloc_pc {
            continue;
        }
        let mut uses_alias = false;
        inst.for_each_use(|r| {
            if aliases.contains(&r) {
                uses_alias = true;
            }
        });
        if !uses_alias {
            continue;
        }
        let kind = match inst.op {
            Op::Move if aliases.contains(&inst.args[0]) && aliases.contains(&inst.args[1]) => {
                UseKind::AliasMove
            }
            Op::GetProp | Op::GetSlot if aliases.contains(&inst.args[1]) => {
                if let Some(bytes) = prog.string_const(inst.args[2]) {
                    if let Some(&slot) = key_to_slot.get(bytes) {
                        field_read_count += 1;
                        non_escape_blocks.insert(cfg.inst_block[pc]);
                        UseKind::FieldRead(inst.args[0], slot)
                    } else {
                        UseKind::Escape
                    }
                } else {
                    UseKind::Escape
                }
            }
            Op::SetProp | Op::SetSlot
                if aliases.contains(&inst.args[0]) && !aliases.contains(&inst.args[2]) =>
            {
                if let Some(bytes) = prog.string_const(inst.args[1]) {
                    if let Some(&slot) = key_to_slot.get(bytes) {
                        non_escape_blocks.insert(cfg.inst_block[pc]);
                        UseKind::FieldWrite(slot, inst.args[2])
                    } else {
                        UseKind::Escape
                    }
                } else {
                    UseKind::Escape
                }
            }
            Op::IsObject if aliases.contains(&inst.args[1]) => {
                UseKind::FoldBool(inst.args[0], true)
            }
            Op::FastCheck if inst.args[2] == 3 && aliases.contains(&inst.args[1]) => {
                UseKind::FoldBool(inst.args[0], true)
            }
            Op::TypeOfIs if aliases.contains(&inst.args[1]) => {
                UseKind::FoldBool(inst.args[0], inst.args[2] == 7)
            }
            _ => UseKind::Escape,
        };
        if matches!(kind, UseKind::Escape) {
            escape_pcs.push(pc);
        }
        uses.insert(pc, kind);
    }

    // Must actually read at least one field (or fold away completely) to be worth SROA.
    if field_read_count == 0 && !escape_pcs.is_empty() {
        return false;
    }

    // For partial escape (`!escape_pcs.is_empty()`), verify:
    // 1. No escape occurs in `alloc_block`.
    // 2. If we materialize at the first escape in each escaping block, NO FieldRead/FieldWrite
    //    occurs AFTER an escape along any path that doesn't re-execute `alloc_block`.
    // 3. No second escaping block is reachable from an escaping block without passing through
    //    `alloc_block` (so we never materialize two distinct object identities for the same alloc!).
    // 4. Only `obj_reg` itself (or a single alias) is used at escape sites (or we copy materialized
    //    obj into all aliases used in the escape block).
    // 5. All fields in `field_keys` were either in `alloc`'s shape or unconditionally initialized
    //    in `alloc_block` before any branch (so materialized object has exact shape & key order!).
    let mut init_in_alloc_block = vec![false; field_keys.len()];
    for i in 0..prog.shapes[shape_idx].len() {
        init_in_alloc_block[i] = true;
    }
    for pc in (alloc_pc + 1)..alloc_end {
        if let Some(UseKind::FieldWrite(slot, _)) = uses.get(&pc) {
            init_in_alloc_block[*slot] = true;
        }
    }

    let mut escape_blocks = BTreeSet::new();
    if !escape_pcs.is_empty() {
        if !init_in_alloc_block.iter().all(|&b| b) {
            return false;
        }
        for &epc in &escape_pcs {
            let eb = cfg.inst_block[epc];
            if eb == alloc_block {
                return false;
            }
            // Check no FieldRead/FieldWrite after epc in the same block `eb`.
            let (_, bend) = cfg.ranges[eb];
            for p in (epc + 1)..bend {
                if matches!(
                    uses.get(&p),
                    Some(UseKind::FieldRead(..) | UseKind::FieldWrite(..))
                ) {
                    return false;
                }
            }
            escape_blocks.insert(eb);
        }
        // BFS from every escape block's successors (stopping at `alloc_block`): must not reach
        // any non-escape block OR another escape block (which would re-materialize a fresh object!).
        for &eb in &escape_blocks {
            let mut visited = BTreeSet::new();
            let mut q = VecDeque::new();
            for &succ in &cfg.succs[eb] {
                if succ != alloc_block && visited.insert(succ) {
                    q.push_back(succ);
                }
            }
            while let Some(b) = q.pop_front() {
                if non_escape_blocks.contains(&b) || escape_blocks.contains(&b) {
                    return false;
                }
                for &succ in &cfg.succs[b] {
                    if succ != alloc_block && visited.insert(succ) {
                        q.push_back(succ);
                    }
                }
            }
        }
    }

    // Check that if `FieldRead(slot)` happens in `alloc_block` or elsewhere, all fields in
    // `field_keys` outside the initial shape were initialized before any read (they start as
    // `undefined` if in initial shape, which matches `NewObject`).
    if escape_pcs.is_empty() && !init_in_alloc_block.iter().all(|&b| b) {
        // An uninitialized extra property read would return `undefined`, same as LoadUndef,
        // unless it's an inherited Object.prototype property (we only include keys explicitly
        // written via SetProp in `alloc_block`, so `init_in_alloc_block` IS all true!).
        return false;
    }

    // Intern the full shape for cold-path materialization if needed.
    let mat_shape = if escape_pcs.is_empty() {
        0
    } else {
        prog.intern_shape(field_keys.clone())
    };

    let f = &mut prog.functions[fi];
    let nfields = field_keys.len();
    if f.reg_count + nfields as u32 > 3800 {
        return false;
    }
    // Allocate contiguous field scalar registers `field_base .. field_base + nfields`!
    // Because they are contiguous, `NewObjectInit(obj_reg, mat_shape, field_base, nfields)`
    // materializes directly from `field_base..field_base+nfields` with ZERO extra Moves!!
    let field_base = f.reg_count;
    f.reg_count += nfields as u32;

    // Determine first escape PC per escape block (for cold materialization).
    let mut first_escape_in_block: BTreeMap<usize, usize> = BTreeMap::new();
    for &epc in &escape_pcs {
        let eb = cfg.inst_block[epc];
        first_escape_in_block
            .entry(eb)
            .and_modify(|cur| *cur = (*cur).min(epc))
            .or_insert(epc);
    }
    let mat_pcs: BTreeSet<usize> = first_escape_in_block.values().copied().collect();

    // Which aliases are actually referenced inside each escape block?
    let mut block_aliases: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for &eb in &escape_blocks {
        let (bs, be) = cfg.ranges[eb];
        let mut used_a = BTreeSet::new();
        for p in bs..be {
            f.code[p].for_each_use(|r| {
                if aliases.contains(&r) {
                    used_a.insert(r);
                }
            });
        }
        block_aliases.insert(eb, used_a.into_iter().collect());
    }

    let old_len = f.code.len();
    let mut old_to_new = vec![0u32; old_len + 1];
    let mut new_code = Vec::with_capacity(old_len + nfields + mat_pcs.len() * 3);
    let mut fixups: Vec<(usize, usize)> = Vec::new();

    for pc in 0..old_len {
        old_to_new[pc] = new_code.len() as u32;
        if pc == alloc_pc {
            if alloc.op == Op::NewObjectInit {
                let span = alloc.args[2];
                let count = alloc.args[3] as usize;
                for i in 0..count {
                    new_code.push(Inst::new(
                        Op::Move,
                        &[field_base + i as u32, span + i as u32],
                    ));
                }
                for i in count..nfields {
                    new_code.push(Inst::new(Op::LoadUndef, &[field_base + i as u32]));
                }
            } else {
                for i in 0..nfields {
                    new_code.push(Inst::new(Op::LoadUndef, &[field_base + i as u32]));
                }
            }
            continue;
        }
        if mat_pcs.contains(&pc) {
            let eb = cfg.inst_block[pc];
            new_code.push(Inst::new(
                Op::NewObjectInit,
                &[obj_reg, mat_shape, field_base, nfields as u32],
            ));
            if let Some(alist) = block_aliases.get(&eb) {
                for &a in alist {
                    if a != obj_reg {
                        new_code.push(Inst::new(Op::Move, &[a, obj_reg]));
                    }
                }
            }
        }
        match uses.get(&pc) {
            Some(&UseKind::AliasMove) => {
                // Deleted!
            }
            Some(&UseKind::FieldRead(dst, slot)) => {
                new_code.push(Inst::new(Op::Move, &[dst, field_base + slot as u32]));
            }
            Some(&UseKind::FieldWrite(slot, val)) => {
                new_code.push(Inst::new(Op::Move, &[field_base + slot as u32, val]));
            }
            Some(&UseKind::FoldBool(dst, b)) => {
                new_code.push(Inst::new(Op::LoadBool, &[dst, u32::from(b)]));
            }
            Some(UseKind::Escape) | None => {
                let inst = f.code[pc];
                let npc = new_code.len();
                new_code.push(inst);
                if let Some(t) = inst.target() {
                    fixups.push((npc, t as usize));
                }
            }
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
    true
}

/// Partial-escape scalar replacement for empty `arr = NewArray` allocations (e.g. `proms = []`,
/// `issues = []`). Uses `V::UNDEFINED` as a collision-free "virtual empty array" sentinel,
/// answering `arr.length` as `0` without allocating and materializing `NewArray` lazily before
/// any escaping/mutating use.
fn scalar_replace_empty_arrays(prog: &mut OptProgram) {
    let len_const: Option<u32> = prog
        .constants
        .iter()
        .position(|c| matches!(c, Constant::String(b) if b.as_slice() == b"length"))
        .map(|i| i as u32);
    let nfuncs = prog.functions.len();

    for fi in 0..nfuncs {
        if prog.functions[fi].name == "__init__" {
            continue;
        }
        sroa_empty_arrays_in_func(prog, fi, len_const);
    }
}

fn sroa_empty_arrays_in_func(prog: &mut OptProgram, fi: usize, len_const: Option<u32>) {
    loop {
        let f = &prog.functions[fi];
        if f.reg_count + 2 > 3900 {
            break;
        }
        let cfg = Cfg::build(f);
        let nregs = f.reg_count as usize;
        let mut def_count = vec![0u32; nregs];
        for inst in &f.code {
            inst.for_each_def(|d| {
                if (d as usize) < nregs {
                    def_count[d as usize] += 1;
                }
            });
        }

        let mut target_alloc: Option<usize> = None;
        for (pc, &inst) in f.code.iter().enumerate() {
            if inst.op != Op::NewArray {
                continue;
            }
            let arr = inst.args[0];
            if def_count[arr as usize] != 1 {
                continue;
            }
            let alloc_block = cfg.inst_block[pc];
            let (_, bend) = cfg.ranges[alloc_block];
            // Skip array literals (`NewArray` followed immediately in same block by ArrayPush/ArrayHole/escaping use).
            let mut escapes_in_alloc_block = false;
            let mut has_len_read = false;
            let mut total_escapes = 0usize;
            for (upc, &uinst) in f.code.iter().enumerate() {
                if upc == pc {
                    continue;
                }
                let mut used = false;
                uinst.for_each_use(|r| {
                    if r == arr {
                        used = true;
                    }
                });
                if !used {
                    continue;
                }
                let is_len = (matches!(uinst.op, Op::GetProp | Op::GetSlot)
                    && uinst.args[1] == arr
                    && len_const == Some(uinst.args[2]))
                    || (uinst.op == Op::ArrayLen && uinst.args[1] == arr);
                if is_len {
                    has_len_read = true;
                } else {
                    total_escapes += 1;
                    if upc > pc && upc < bend {
                        escapes_in_alloc_block = true;
                        break;
                    }
                }
            }
            if !escapes_in_alloc_block && (has_len_read || total_escapes == 0) {
                target_alloc = Some(pc);
                break;
            }
        }

        let Some(alloc_pc) = target_alloc else {
            break;
        };

        let f = &mut prog.functions[fi];
        let arr = f.code[alloc_pc].args[0];

        // Check if `arr` has ANY escaping/non-length use anywhere in the function.
        let mut any_escape = false;
        for (pc, &inst) in f.code.iter().enumerate() {
            if pc == alloc_pc {
                continue;
            }
            let mut used = false;
            inst.for_each_use(|r| {
                if r == arr {
                    used = true;
                }
            });
            if !used {
                continue;
            }
            let is_len = (matches!(inst.op, Op::GetProp | Op::GetSlot)
                && inst.args[1] == arr
                && len_const == Some(inst.args[2]))
                || (inst.op == Op::ArrayLen && inst.args[1] == arr);
            if !is_len {
                any_escape = true;
                break;
            }
        }

        if !any_escape {
            // Purely non-escaping empty array! Replace NewArray with LoadUndef and every `.length`
            // read with `LoadInt(dst, 0)`.
            let mut keep = vec![true; f.code.len()];
            keep[alloc_pc] = false;
            for (pc, inst) in f.code.iter_mut().enumerate() {
                if pc == alloc_pc {
                    continue;
                }
                let is_len = (matches!(inst.op, Op::GetProp | Op::GetSlot)
                    && inst.args[1] == arr
                    && len_const == Some(inst.args[2]))
                    || (inst.op == Op::ArrayLen && inst.args[1] == arr);
                if is_len {
                    *inst = Inst::new(Op::LoadInt, &[inst.args[0], 0]);
                }
            }
            compact_code(f, &keep);
            continue;
        }

        // Partial escape: use `V::UNDEFINED` sentinel in `arr`, answer `.length` fast when
        // `arr === undefined`, and lazily materialize `NewArray(arr)` before any other use.
        let r_undef = f.reg_count;
        f.reg_count += 1;

        let old_len = f.code.len();
        let mut old_to_new = vec![0u32; old_len + 1];
        let mut new_code = Vec::with_capacity(old_len + 16);
        let mut orig_fixups: Vec<(usize, usize)> = Vec::new();
        let mut local_fixups: Vec<(usize, usize)> = Vec::new();

        for (pc, &inst) in f.code.iter().enumerate() {
            old_to_new[pc] = new_code.len() as u32;
            if pc == alloc_pc {
                new_code.push(Inst::new(Op::LoadUndef, &[arr]));
                continue;
            }
            let mut used = false;
            inst.for_each_use(|r| {
                if r == arr {
                    used = true;
                }
            });
            if !used {
                let npc = new_code.len();
                new_code.push(inst);
                if let Some(t) = inst.target() {
                    orig_fixups.push((npc, t as usize));
                }
                continue;
            }
            let is_len = (matches!(inst.op, Op::GetProp | Op::GetSlot)
                && inst.args[1] == arr
                && len_const == Some(inst.args[2]))
                || (inst.op == Op::ArrayLen && inst.args[1] == arr);
            if is_len {
                let dst = inst.args[0];
                new_code.push(Inst::new(Op::LoadUndef, &[r_undef]));
                let j_slow = new_code.len();
                new_code.push(Inst::new(Op::JumpIfNotStrictEq, &[arr, r_undef, 0]));
                new_code.push(Inst::new(Op::LoadInt, &[dst, 0]));
                let j_done = new_code.len();
                new_code.push(Inst::new(Op::Jump, &[0]));
                let slow_pc = new_code.len();
                new_code.push(inst);
                let done_pc = new_code.len();
                local_fixups.push((j_slow, slow_pc));
                local_fixups.push((j_done, done_pc));
            } else {
                // Lazily materialize `arr = NewArray` if still `undefined`.
                new_code.push(Inst::new(Op::LoadUndef, &[r_undef]));
                let j_mat = new_code.len();
                new_code.push(Inst::new(Op::JumpIfNotStrictEq, &[arr, r_undef, 0]));
                new_code.push(Inst::new(Op::NewArray, &[arr]));
                let use_pc = new_code.len();
                local_fixups.push((j_mat, use_pc));
                new_code.push(inst);
                if let Some(t) = inst.target() {
                    orig_fixups.push((use_pc, t as usize));
                }
            }
        }
        old_to_new[old_len] = new_code.len() as u32;

        for (npc, old_t) in orig_fixups {
            new_code[npc].set_target(old_to_new[old_t]);
        }
        for (npc, local_t) in local_fixups {
            new_code[npc].set_target(local_t as u32);
        }
        for h in &mut f.handlers {
            h.start = old_to_new[h.start as usize];
            h.end = old_to_new[h.end as usize];
            h.handler_pc = old_to_new[h.handler_pc as usize];
        }
        f.code = new_code;
    }
}
