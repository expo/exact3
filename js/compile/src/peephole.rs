//! Basic-block copy propagation, destination coalescing, and dead-move
//! elimination run on each compiled function right before bytecode emission.
//! Preserves wire format, handler ranges, fuel-check cadence, and provenance.
use exact_js_syntax::hir::Span;
use exact_js_vm_api::bytecode::{Function as Body, HandlerRange, Op, Operand, WIDE};

#[derive(Clone)]
struct Inst {
    op: Op,
    args: [u32; 5],
    pos: Option<(usize, Span)>,
    dead: bool,
}

#[derive(Clone)]
struct BitSet(Vec<u64>);

impl BitSet {
    fn new(bits: usize) -> Self {
        Self(vec![0; bits.div_ceil(64)])
    }
    #[inline]
    fn get(&self, i: usize) -> bool {
        (self.0[i >> 6] & (1u64 << (i & 63))) != 0
    }
    #[inline]
    fn set(&mut self, i: usize) {
        self.0[i >> 6] |= 1u64 << (i & 63);
    }
    #[inline]
    fn clear(&mut self, i: usize) {
        self.0[i >> 6] &= !(1u64 << (i & 63));
    }
    #[inline]
    fn union_with(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (a, &b) in self.0.iter_mut().zip(&other.0) {
            let next = *a | b;
            if next != *a {
                *a = next;
                changed = true;
            }
        }
        changed
    }
    #[inline]
    fn copy_from(&mut self, other: &Self) {
        self.0.copy_from_slice(&other.0);
    }
}

/// Whether `op` writes NO register (`args[0]`, if a `Reg`, is a source).
fn writes_no_reg(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        Jump | JumpIfFalse
            | JumpIfTrue
            | Return
            | Throw
            | PushTry
            | PopTry
            | StoreCell
            | StoreGlobal
            | SetProp
            | SetElem
            | ArrayPush
            | ArrayHole
            | ResolvePromise
            | RejectPromise
            | QueueMicrotask
            | TypedArraySet
            | WeakMapSet
            | WeakSetAdd
            | FinalizationRegister
            | CheckFuel
            | CheckBinding
            | CheckImportOptions
            | DefineField
    )
}

/// Pure, side-effect-free, non-throwing instructions whose destination can be
/// deleted if dead.
fn is_pure_value_op(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        Move | LoadInt | LoadUndef | LoadNull | LoadBool | LoadGlobal | LoadClosure | IsObject
    )
}

/// Instructions that cannot throw an exception.
fn cannot_throw(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        Move | LoadInt
            | LoadUndef
            | LoadNull
            | LoadBool
            | LoadGlobal
            | LoadClosure
            | IsObject
            | Jump
            | CheckFuel
            | PushTry
            | PopTry
    )
}

fn decode(body: &Body, positions: &[Option<(usize, Span)>]) -> Option<Vec<Inst>> {
    let raw = &body.code;
    let mut i = 0usize;
    let mut byte_to_inst = std::collections::HashMap::new();
    let mut insts = Vec::new();
    while i < raw.len() {
        byte_to_inst.insert(i as u32, insts.len());
        let first = raw[i];
        i += 1;
        let wide = first == WIDE;
        let op_byte = if wide {
            let b = *raw.get(i)?;
            i += 1;
            b
        } else {
            first
        };
        let op = Op::decode(op_byte)?;
        let mut args = [0u32; 5];
        for (idx, _) in op.operands().iter().enumerate() {
            args[idx] = if wide {
                let bytes: [u8; 4] = raw.get(i..i + 4)?.try_into().ok()?;
                i += 4;
                u32::from_le_bytes(bytes)
            } else {
                let b = *raw.get(i)?;
                i += 1;
                u32::from(b)
            };
        }
        let pos = positions.get(insts.len()).copied().flatten();
        insts.push(Inst {
            op,
            args,
            pos,
            dead: false,
        });
    }
    byte_to_inst.insert(raw.len() as u32, insts.len());
    for inst in &mut insts {
        for (idx, &kind) in inst.op.operands().iter().enumerate() {
            if kind == Operand::Target {
                inst.args[idx] = *byte_to_inst.get(&inst.args[idx])? as u32;
            }
        }
    }
    Some(insts)
}

fn for_each_read(inst: &Inst, mut f: impl FnMut(usize)) {
    let ops = inst.op.operands();
    let no_write = writes_no_reg(inst.op);
    for (idx, &kind) in ops.iter().enumerate() {
        match kind {
            Operand::Reg => {
                if inst.op == Op::IteratorStep {
                    if idx == 1 || idx == 2 {
                        f(inst.args[idx] as usize);
                    }
                } else if idx > 0 || no_write {
                    f(inst.args[idx] as usize);
                }
            }
            Operand::Span => {
                let start = inst.args[idx] as usize;
                let count = inst.args[idx + 1] as usize;
                for r in start..start + count {
                    f(r);
                }
            }
            _ => {}
        }
    }
}

fn for_each_write(inst: &Inst, mut f: impl FnMut(usize)) {
    if inst.op == Op::IteratorStep {
        f(inst.args[0] as usize);
        f(inst.args[2] as usize);
        f(inst.args[3] as usize);
        return;
    }
    if !writes_no_reg(inst.op) {
        if let Some(&Operand::Reg) = inst.op.operands().first() {
            f(inst.args[0] as usize);
        }
    }
}

pub(super) fn optimize(body: &mut Body, positions: &mut Vec<Option<(usize, Span)>>, min_regs: u32) {
    let reg_count = body.reg_count as usize;
    if reg_count == 0 || reg_count > 1024 || body.code.is_empty() {
        return;
    }
    let Some(mut insts) = decode(body, positions) else {
        return;
    };
    let n = insts.len();
    if n <= 1 {
        return;
    }
    // Map handler ranges to instruction indices.
    let mut byte_to_inst = std::collections::HashMap::new();
    {
        let raw = &body.code;
        let mut i = 0usize;
        let mut idx = 0usize;
        while i < raw.len() {
            byte_to_inst.insert(i as u32, idx);
            let wide = raw[i] == WIDE;
            i += 1;
            let op_byte = if wide {
                let b = raw[i];
                i += 1;
                b
            } else {
                raw[i - 1]
            };
            let op = Op::decode(op_byte).unwrap();
            i += op.operands().len() * if wide { 4 } else { 1 };
            idx += 1;
        }
        byte_to_inst.insert(raw.len() as u32, idx);
    }
    let mut handlers: Vec<(usize, usize, usize, u32)> = Vec::with_capacity(body.handlers.len());
    for h in &body.handlers {
        let Some(&s) = byte_to_inst.get(&h.start) else {
            return;
        };
        let Some(&e) = byte_to_inst.get(&h.end) else {
            return;
        };
        let Some(&hp) = byte_to_inst.get(&h.handler_pc) else {
            return;
        };
        handlers.push((s, e, hp, h.catch_reg));
    }

    // Identify basic block leaders.
    let mut is_leader = vec![false; n];
    is_leader[0] = true;
    for (idx, inst) in insts.iter().enumerate() {
        if inst.op == Op::CheckFuel {
            is_leader[idx] = true;
        }
        match inst.op {
            Op::Jump | Op::JumpIfFalse | Op::JumpIfTrue => {
                let t = if inst.op == Op::Jump {
                    inst.args[0] as usize
                } else {
                    inst.args[1] as usize
                };
                if t < n {
                    is_leader[t] = true;
                }
                if idx + 1 < n {
                    is_leader[idx + 1] = true;
                }
            }
            Op::Return | Op::Throw => {
                if idx + 1 < n {
                    is_leader[idx + 1] = true;
                }
            }
            _ => {}
        }
    }
    let mut protected = vec![false; n];
    for &(s, e, hp, _) in &handlers {
        if s < n {
            is_leader[s] = true;
            protected[s] = true;
        }
        if e > 0 && e <= n {
            protected[e - 1] = true;
        }
        if e < n {
            is_leader[e] = true;
        }
        if hp < n {
            is_leader[hp] = true;
            protected[hp] = true;
        }
    }

    let mut blocks: Vec<(usize, usize)> = Vec::new();
    let mut inst_to_block = vec![0usize; n];
    let mut cur = 0usize;
    for i in 1..n {
        if is_leader[i] {
            let b = blocks.len();
            blocks.push((cur, i));
            for slot in &mut inst_to_block[cur..i] {
                *slot = b;
            }
            cur = i;
        }
    }
    let last_b = blocks.len();
    blocks.push((cur, n));
    for slot in &mut inst_to_block[cur..n] {
        *slot = last_b;
    }

    // Pass 1: forward copy propagation within each basic block.
    let mut alias: Vec<u32> = (0..reg_count as u32).collect();
    for &(start, end) in &blocks {
        for (i, slot) in alias.iter_mut().enumerate() {
            *slot = i as u32;
        }
        for (offset, inst) in insts[start..end].iter_mut().enumerate() {
            let idx_abs = start + offset;
            let ops = inst.op.operands();
            let no_write = writes_no_reg(inst.op);
            for (idx, &kind) in ops.iter().enumerate() {
                if kind == Operand::Reg {
                    if inst.op == Op::IteratorStep {
                        if idx == 1 {
                            inst.args[idx] = alias[inst.args[idx] as usize];
                        }
                    } else if idx > 0 || no_write {
                        inst.args[idx] = alias[inst.args[idx] as usize];
                    }
                }
            }
            if inst.op == Op::Move {
                let dst = inst.args[0];
                let src = inst.args[1];
                if dst == src && !protected[idx_abs] {
                    inst.dead = true;
                    continue;
                }
                for (k, slot) in alias.iter_mut().enumerate() {
                    if *slot == dst {
                        *slot = k as u32;
                    }
                }
                alias[dst as usize] = src;
            } else {
                for_each_write(inst, |w| {
                    let w32 = w as u32;
                    for (k, slot) in alias.iter_mut().enumerate() {
                        if *slot == w32 {
                            *slot = k as u32;
                        }
                    }
                    alias[w] = w32;
                });
            }
        }
    }

    // Pass 2: backward global liveness + dead pure op elimination + dest coalescing.
    let nb = blocks.len();
    // Precompute block successors and handler edges.
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); nb];
    let mut block_handlers: Vec<Vec<(usize, usize)>> = vec![Vec::new(); nb];
    for (b, &(start, end)) in blocks.iter().enumerate() {
        let last = &insts[end - 1];
        match last.op {
            Op::Jump => {
                let t = last.args[0] as usize;
                if t < n {
                    succs[b].push(inst_to_block[t]);
                }
            }
            Op::JumpIfFalse | Op::JumpIfTrue => {
                let t = last.args[1] as usize;
                if t < n {
                    succs[b].push(inst_to_block[t]);
                }
                if b + 1 < nb {
                    succs[b].push(b + 1);
                }
            }
            Op::Return | Op::Throw => {}
            _ => {
                if b + 1 < nb {
                    succs[b].push(b + 1);
                }
            }
        }
        let has_throw = insts[start..end]
            .iter()
            .any(|inst| !inst.dead && !cannot_throw(inst.op));
        if has_throw {
            for &(hs, he, hp, catch_reg) in &handlers {
                if start >= hs && end <= he && hp < n {
                    block_handlers[b].push((inst_to_block[hp], catch_reg as usize));
                }
            }
        }
    }

    // Compute per-block USE and DEF sets for fast fixed-point liveness.
    let mut block_use: Vec<BitSet> = (0..nb).map(|_| BitSet::new(reg_count)).collect();
    let mut block_def: Vec<BitSet> = (0..nb).map(|_| BitSet::new(reg_count)).collect();
    for (b, &(start, end)) in blocks.iter().enumerate() {
        for inst in &insts[start..end] {
            if inst.dead {
                continue;
            }
            for_each_read(inst, |r| {
                if !block_def[b].get(r) {
                    block_use[b].set(r);
                }
            });
            for_each_write(inst, |w| {
                block_def[b].set(w);
            });
        }
    }

    let mut live_in: Vec<BitSet> = (0..nb).map(|_| BitSet::new(reg_count)).collect();
    let mut live_out: Vec<BitSet> = (0..nb).map(|_| BitSet::new(reg_count)).collect();
    let mut tmp = BitSet::new(reg_count);
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..nb).rev() {
            for &s in &succs[b] {
                if live_out[b].union_with(&live_in[s]) {
                    changed = true;
                }
            }
            for &(hb, catch_reg) in &block_handlers[b] {
                tmp.copy_from(&live_in[hb]);
                tmp.clear(catch_reg);
                if live_out[b].union_with(&tmp) {
                    changed = true;
                }
            }
            // live_in[b] = use[b] U (live_out[b] \ def[b])
            for w in 0..live_in[b].0.len() {
                let next = block_use[b].0[w] | (live_out[b].0[w] & !block_def[b].0[w]);
                if next != live_in[b].0[w] {
                    live_in[b].0[w] = next;
                    changed = true;
                }
            }
        }
    }

    // Walk each basic block backwards: eliminate dead pure ops & coalesce `op(t); Move(dst, t)`.
    let mut live = BitSet::new(reg_count);
    for (b, &(start, end)) in blocks.iter().enumerate() {
        live.copy_from(&live_out[b]);
        let mut handler_live = BitSet::new(reg_count);
        for &(hb, catch_reg) in &block_handlers[b] {
            tmp.copy_from(&live_in[hb]);
            tmp.clear(catch_reg);
            handler_live.union_with(&tmp);
        }
        let has_h = !block_handlers[b].is_empty();

        let mut i = end;
        while i > start {
            i -= 1;
            if insts[i].dead {
                continue;
            }
            let op = insts[i].op;
            if !protected[i] && is_pure_value_op(op) && !live.get(insts[i].args[0] as usize) {
                insts[i].dead = true;
                continue;
            }
            if !protected[i] && op == Op::Move {
                let dst = insts[i].args[0];
                let src = insts[i].args[1];
                if dst != src && !live.get(src as usize) {
                    // Find immediately preceding live instruction in this block.
                    let mut p = i;
                    let mut prev_idx = None;
                    while p > start {
                        p -= 1;
                        if !insts[p].dead {
                            prev_idx = Some(p);
                            break;
                        }
                    }
                    if let Some(p) = prev_idx {
                        let prev_op = insts[p].op;
                        if prev_op != Op::IteratorStep
                            && !writes_no_reg(prev_op)
                            && matches!(prev_op.operands().first(), Some(&Operand::Reg))
                            && insts[p].args[0] == src
                        {
                            // Only coalesce if `prev` does not overwrite `dst`
                            // before a handler could observe it (exact VM writes
                            // `args[0]` only on Ok, so handler safety holds) AND
                            // `src` is not live in any covering handler either.
                            if !has_h || !handler_live.get(src as usize) {
                                insts[p].args[0] = dst;
                                insts[i].dead = true;
                                // Keep `dst` in `live` so `prev` sees it live.
                                continue;
                            }
                        }
                    }
                }
            }
            for_each_write(&insts[i], |w| live.clear(w));
            for_each_read(&insts[i], |r| live.set(r));
            if has_h && !cannot_throw(op) {
                live.union_with(&handler_live);
            }
        }
    }

    // Check if anything was deleted; if not, keep original encoding? Even copy
    // propagation alone improves instructions (fewer temp dependencies), so always re-encode.
    let mut new_code = Body::new(&body.name, min_regs.max(1));
    let mut new_positions = Vec::new();
    let keep_pos = !positions.is_empty();
    let mut inst_to_byte = vec![0u32; n + 1];
    let mut patches: Vec<(usize, usize)> = Vec::new();
    let mut max_reg: u32 = min_regs.saturating_sub(1);

    let mut note_reg = |r: u32| {
        if r > max_reg {
            max_reg = r;
        }
    };
    for &(_, _, _, catch_reg) in &handlers {
        note_reg(catch_reg);
    }

    for (idx, inst) in insts.iter().enumerate() {
        inst_to_byte[idx] = new_code.code.len() as u32;
        if inst.dead {
            continue;
        }
        let ops = inst.op.operands();
        for (oi, &kind) in ops.iter().enumerate() {
            match kind {
                Operand::Reg => note_reg(inst.args[oi]),
                Operand::Span => {
                    let s = inst.args[oi];
                    let c = inst.args[oi + 1];
                    if c > 0 {
                        note_reg(s + c - 1);
                    } else if s > 0 {
                        // Span with count 0 requires s <= registers.
                        note_reg(s - 1);
                    }
                }
                _ => {}
            }
        }
        let arity = ops.len();
        if matches!(inst.op, Op::Jump | Op::JumpIfFalse | Op::JumpIfTrue) {
            let target_idx = if inst.op == Op::Jump {
                inst.args[0] as usize
            } else {
                inst.args[1] as usize
            };
            let mut a = inst.args[..arity].to_vec();
            a[arity - 1] = 0;
            new_code.emit_wide(inst.op, &a);
            patches.push((new_code.code.len() - 4, target_idx));
        } else {
            new_code.emit(inst.op, &inst.args[..arity]);
        }
        if keep_pos {
            new_positions.push(inst.pos);
        }
    }
    inst_to_byte[n] = new_code.code.len() as u32;

    for (patch_at, target_idx) in patches {
        let target_byte = inst_to_byte[target_idx];
        new_code.code[patch_at..patch_at + 4].copy_from_slice(&target_byte.to_le_bytes());
    }

    let mut new_handlers = Vec::with_capacity(handlers.len());
    for (s, e, hp, catch_reg) in handlers {
        let start = inst_to_byte[s];
        let end = inst_to_byte[e];
        let handler_pc = inst_to_byte[hp];
        if start < end {
            new_handlers.push(HandlerRange {
                start,
                end,
                handler_pc,
                catch_reg,
            });
        }
    }

    body.code = new_code.code;
    body.handlers = new_handlers;
    body.reg_count = (max_reg + 1).max(min_regs).max(1);
    if keep_pos {
        *positions = new_positions;
    }
}
