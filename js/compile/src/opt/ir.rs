//! Mutable instruction-level IR decoded from `BytecodeArtifact` for closed-world optimization.
use exact_js_vm_api::bytecode::{
    BytecodeArtifact, Constant, Function as WireFunction, FunctionMeta, HandlerRange, Op, Operand,
    WIDE,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inst {
    pub op: Op,
    pub args: [u32; 5],
}

impl Inst {
    pub fn new(op: Op, args: &[u32]) -> Self {
        let mut a = [0u32; 5];
        for (i, &v) in args.iter().enumerate() {
            a[i] = v;
        }
        Self { op, args: a }
    }

    pub fn writes_arg0(self) -> bool {
        !matches!(
            self.op,
            Op::Jump
                | Op::JumpIfFalse
                | Op::JumpIfTrue
                | Op::Return
                | Op::Throw
                | Op::PushTry
                | Op::PopTry
                | Op::StoreCell
                | Op::StoreGlobal
                | Op::SetProp
                | Op::SetElem
                | Op::ArrayPush
                | Op::ArrayHole
                | Op::ResolvePromise
                | Op::RejectPromise
                | Op::QueueMicrotask
                | Op::TypedArraySet
                | Op::WeakMapSet
                | Op::WeakSetAdd
                | Op::FinalizationRegister
                | Op::CheckFuel
                | Op::CheckBinding
                | Op::CheckImportOptions
                | Op::GuardFunc
                | Op::GuardShape
                | Op::GuardPackedArray
                | Op::JumpIfStrictEq
                | Op::JumpIfNotStrictEq
                | Op::SetSlot
        )
    }

    pub fn for_each_def(self, mut f: impl FnMut(u32)) {
        if self.op == Op::IteratorStep {
            f(self.args[0]);
            f(self.args[2]);
            f(self.args[3]);
        } else if self.writes_arg0() {
            f(self.args[0]);
        }
    }

    pub fn for_each_use(self, mut f: impl FnMut(u32)) {
        if self.op == Op::IteratorStep {
            f(self.args[1]);
            f(self.args[2]);
            return;
        }
        let ops = self.op.operands();
        let writes0 = self.writes_arg0();
        let mut i = 0;
        while i < ops.len() {
            match ops[i] {
                Operand::Reg => {
                    if !(i == 0 && writes0) {
                        f(self.args[i]);
                    }
                }
                Operand::Span => {
                    let start = self.args[i];
                    let count = self.args[i + 1];
                    for r in start..start + count {
                        f(r);
                    }
                    i += 1;
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// Rewrites single-register `Reg` use operands (not `Span` ranges).
    pub fn map_scalar_uses(&mut self, mut f: impl FnMut(u32) -> u32) {
        if self.op == Op::IteratorStep {
            self.args[1] = f(self.args[1]);
            return;
        }
        let ops = self.op.operands();
        let writes0 = self.writes_arg0();
        for (i, &kind) in ops.iter().enumerate() {
            if kind == Operand::Reg && !(i == 0 && writes0) {
                self.args[i] = f(self.args[i]);
            }
        }
    }

    /// Rewrites scalar `Reg` uses and single-element (`count == 1`) `Span` uses.
    pub fn map_single_reg_uses(&mut self, mut f: impl FnMut(u32) -> u32) {
        if self.op == Op::IteratorStep {
            self.args[1] = f(self.args[1]);
            return;
        }
        let ops = self.op.operands();
        let writes0 = self.writes_arg0();
        let mut i = 0;
        while i < ops.len() {
            match ops[i] {
                Operand::Reg => {
                    if !(i == 0 && writes0) {
                        self.args[i] = f(self.args[i]);
                    }
                }
                Operand::Span => {
                    if self.args[i + 1] == 1 {
                        self.args[i] = f(self.args[i]);
                    }
                    i += 1;
                }
                _ => {}
            }
            i += 1;
        }
    }

    pub fn target_operand_index(self) -> Option<usize> {
        self.op
            .operands()
            .iter()
            .position(|&k| k == Operand::Target)
    }

    pub fn target(self) -> Option<u32> {
        self.target_operand_index().map(|i| self.args[i])
    }

    pub fn set_target(&mut self, target: u32) {
        if let Some(i) = self.target_operand_index() {
            self.args[i] = target;
        }
    }

    pub fn is_terminator(self) -> bool {
        matches!(self.op, Op::Jump | Op::Return | Op::Throw)
    }

    pub fn is_branch(self) -> bool {
        matches!(
            self.op,
            Op::Jump
                | Op::JumpIfFalse
                | Op::JumpIfTrue
                | Op::JumpIfStrictEq
                | Op::JumpIfNotStrictEq
                | Op::GuardFunc
                | Op::GuardShape
                | Op::GuardPackedArray
        )
    }

    /// Instructions whose removal is always unobservable when their destination register is dead
    /// (fuel under schedule 8 is a function of the optimized bytecode).
    pub fn is_dce_removable(self) -> bool {
        matches!(
            self.op,
            Op::LoadConst
                | Op::LoadInt
                | Op::LoadUndef
                | Op::LoadNull
                | Op::LoadBool
                | Op::Move
                | Op::LoadGlobal
                | Op::LoadUpvalue
                | Op::LoadClosureUpvalue
                | Op::LoadCell
                | Op::LoadClosure
                | Op::IsObject
                | Op::Not
                | Op::StrictEq
                | Op::TypeOf
                | Op::TypeOfIs
                | Op::FastCheck
                | Op::CoreGlobal
                | Op::ErrorConstructor
                | Op::TypedGlobal
                | Op::RegExpGlobal
                | Op::NewCell
                | Op::NewClosure
                | Op::NewObject
                | Op::NewObjectInit
                | Op::NewArray
        )
    }
}

#[derive(Clone, Debug)]
pub struct OptFunc {
    pub name: String,
    pub reg_count: u32,
    pub upvalues: u32,
    pub sites: u32,
    pub handlers: Vec<HandlerRange>,
    pub meta: Option<FunctionMeta>,
    pub code: Vec<Inst>,
}

#[derive(Clone, Debug)]
pub struct OptProgram {
    pub required_units: u32,
    pub globals: u32,
    pub constants: Vec<Constant>,
    pub shapes: Vec<Vec<u32>>,
    pub functions: Vec<OptFunc>,
}

impl OptProgram {
    pub fn string_const(&self, idx: u32) -> Option<&[u8]> {
        match self.constants.get(idx as usize) {
            Some(Constant::String(s)) => Some(s.as_slice()),
            _ => None,
        }
    }

    pub fn intern_string(&mut self, bytes: &[u8]) -> u32 {
        for (i, c) in self.constants.iter().enumerate() {
            if let Constant::String(s) = c {
                if s.as_slice() == bytes {
                    return i as u32;
                }
            }
        }
        let idx = self.constants.len() as u32;
        self.constants.push(Constant::String(bytes.to_vec()));
        idx
    }

    pub fn intern_number(&mut self, n: f64) -> u32 {
        let bits = n.to_bits();
        for (i, c) in self.constants.iter().enumerate() {
            if let Constant::Number(v) = c {
                if v.to_bits() == bits {
                    return i as u32;
                }
            }
        }
        let idx = self.constants.len() as u32;
        self.constants.push(Constant::Number(n));
        idx
    }

    pub fn intern_shape(&mut self, keys: Vec<u32>) -> u32 {
        if let Some(pos) = self.shapes.iter().position(|s| *s == keys) {
            return pos as u32;
        }
        let idx = self.shapes.len() as u32;
        self.shapes.push(keys);
        idx
    }
}

pub fn decode_artifact(artifact: &BytecodeArtifact) -> OptProgram {
    let functions = artifact.functions.iter().map(decode_function).collect();
    OptProgram {
        required_units: artifact.required_units,
        globals: artifact.globals,
        constants: artifact.constants.clone(),
        shapes: artifact.shapes.clone(),
        functions,
    }
}

fn decode_function(f: &WireFunction) -> OptFunc {
    let raw = &f.code;
    let mut pos = 0usize;
    let mut code = Vec::new();
    let mut offsets = BTreeMap::new();
    while pos < raw.len() {
        offsets.insert(pos as u32, code.len() as u32);
        let first = raw[pos];
        pos += 1;
        let wide = first == WIDE;
        let byte = if wide {
            let b = raw[pos];
            pos += 1;
            b
        } else {
            first
        };
        let op = Op::decode(byte).expect("compiler produced valid opcode");
        let mut args = [0u32; 5];
        for (i, _) in op.operands().iter().enumerate() {
            args[i] = if wide {
                let v = u32::from_le_bytes(raw[pos..pos + 4].try_into().unwrap());
                pos += 4;
                v
            } else {
                let v = raw[pos] as u32;
                pos += 1;
                v
            };
        }
        code.push(Inst { op, args });
    }
    offsets.insert(raw.len() as u32, code.len() as u32);
    for inst in &mut code {
        if let Some(ti) = inst.target_operand_index() {
            inst.args[ti] = offsets[&inst.args[ti]];
        }
    }
    let handlers = f
        .handlers
        .iter()
        .map(|h| HandlerRange {
            start: offsets[&h.start],
            end: offsets[&h.end],
            handler_pc: offsets[&h.handler_pc],
            catch_reg: h.catch_reg,
        })
        .collect();
    OptFunc {
        name: f.name.clone(),
        reg_count: f.reg_count,
        upvalues: f.upvalues,
        sites: f.sites,
        handlers,
        meta: f.meta,
        code,
    }
}

pub fn encode_artifact(prog: &OptProgram) -> BytecodeArtifact {
    let functions = prog.functions.iter().map(encode_function).collect();
    BytecodeArtifact {
        required_units: prog.required_units,
        globals: prog.globals,
        constants: prog.constants.clone(),
        shapes: prog.shapes.clone(),
        functions,
    }
}

fn encode_function(f: &OptFunc) -> WireFunction {
    let mut code = f.code.clone();
    // Compactly re-index Site operands so sites <= raw.len() and feedback stays tight.
    let mut sites = 0u32;
    for inst in &mut code {
        for (i, &kind) in inst.op.operands().iter().enumerate() {
            if kind == Operand::Site {
                inst.args[i] = sites;
                sites += 1;
            }
        }
    }
    // Iteratively determine wide vs narrow instruction widths so byte offsets match targets.
    let n = code.len();
    let mut wide: Vec<bool> = code
        .iter()
        .map(|inst| {
            let ops = inst.op.operands();
            ops.iter()
                .enumerate()
                .any(|(i, &k)| k != Operand::Target && inst.args[i] > 255)
        })
        .collect();
    let mut offsets = vec![0u32; n + 1];
    loop {
        let mut pos = 0u32;
        for i in 0..n {
            offsets[i] = pos;
            let op_count = code[i].op.operands().len() as u32;
            pos += if wide[i] {
                2 + 4 * op_count
            } else {
                1 + op_count
            };
        }
        offsets[n] = pos;
        let mut changed = false;
        for i in 0..n {
            if !wide[i] {
                if let Some(t) = code[i].target() {
                    if offsets[t as usize] > 255 {
                        wide[i] = true;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut raw = Vec::with_capacity(offsets[n] as usize);
    for (i, inst) in code.iter().enumerate() {
        let ops = inst.op.operands();
        if wide[i] {
            raw.push(WIDE);
            raw.push(inst.op as u8);
            for (oi, &kind) in ops.iter().enumerate() {
                let v = if kind == Operand::Target {
                    offsets[inst.args[oi] as usize]
                } else {
                    inst.args[oi]
                };
                raw.extend_from_slice(&v.to_le_bytes());
            }
        } else {
            raw.push(inst.op as u8);
            for (oi, &kind) in ops.iter().enumerate() {
                let v = if kind == Operand::Target {
                    offsets[inst.args[oi] as usize]
                } else {
                    inst.args[oi]
                };
                raw.push(v as u8);
            }
        }
    }
    let handlers = f
        .handlers
        .iter()
        .map(|h| HandlerRange {
            start: offsets[h.start as usize],
            end: offsets[h.end as usize],
            handler_pc: offsets[h.handler_pc as usize],
            catch_reg: h.catch_reg,
        })
        .collect();
    WireFunction {
        name: f.name.clone(),
        reg_count: f.reg_count.max(1),
        upvalues: f.upvalues,
        sites,
        handlers,
        meta: f.meta,
        code: raw,
    }
}

/// Filters instructions in `f` using `keep[pc]`, remapping all jump targets and exception handlers.
pub fn compact_code(f: &mut OptFunc, keep: &[bool]) {
    let old_len = f.code.len();
    let mut map = vec![0u32; old_len + 1];
    let mut new_code = Vec::with_capacity(old_len);
    for (pc, &k) in keep.iter().enumerate() {
        map[pc] = new_code.len() as u32;
        if k {
            new_code.push(f.code[pc]);
        }
    }
    map[old_len] = new_code.len() as u32;
    for inst in &mut new_code {
        if let Some(t) = inst.target() {
            inst.set_target(map[t as usize]);
        }
    }
    let mut new_handlers = Vec::with_capacity(f.handlers.len());
    for h in &f.handlers {
        let start = map[h.start as usize];
        let end = map[h.end as usize];
        let handler_pc = map[h.handler_pc as usize];
        if start < end && !(start..end).contains(&handler_pc) {
            // Avoid exact duplicate (start, end) ranges which the verifier forbids.
            if !new_handlers
                .iter()
                .any(|o: &HandlerRange| o.start == start && o.end == end)
            {
                new_handlers.push(HandlerRange {
                    start,
                    end,
                    handler_pc,
                    catch_reg: h.catch_reg,
                });
            }
        }
    }
    // Ensure function still ends in a terminator if code became empty (shouldn't happen).
    if new_code.is_empty()
        || !matches!(
            new_code.last().map(|i| i.op),
            Some(Op::Return | Op::Throw | Op::Jump)
        )
    {
        let r = f.reg_count.min(0);
        new_code.push(Inst::new(Op::LoadUndef, &[r]));
        new_code.push(Inst::new(Op::Return, &[r]));
    }
    f.code = new_code;
    f.handlers = new_handlers;
}

/// Basic block structure over `OptFunc`, including exception-handler edges.
pub struct Cfg {
    /// Block index for each instruction PC.
    pub inst_block: Vec<usize>,
    /// Inclusive start and exclusive end PC of each block.
    pub ranges: Vec<(usize, usize)>,
    pub succs: Vec<Vec<usize>>,
    pub preds: Vec<Vec<usize>>,
}

impl Cfg {
    pub fn build(f: &OptFunc) -> Self {
        let n = f.code.len();
        if n == 0 {
            return Self {
                inst_block: vec![],
                ranges: vec![],
                succs: vec![],
                preds: vec![],
            };
        }
        let mut is_leader = vec![false; n];
        is_leader[0] = true;
        for (pc, inst) in f.code.iter().enumerate() {
            if let Some(t) = inst.target() {
                if (t as usize) < n {
                    is_leader[t as usize] = true;
                }
            }
            if inst.is_branch() || inst.is_terminator() {
                if pc + 1 < n {
                    is_leader[pc + 1] = true;
                }
            }
        }
        for h in &f.handlers {
            if (h.start as usize) < n {
                is_leader[h.start as usize] = true;
            }
            if (h.end as usize) < n {
                is_leader[h.end as usize] = true;
            }
            if (h.handler_pc as usize) < n {
                is_leader[h.handler_pc as usize] = true;
            }
        }
        let mut inst_block = vec![0usize; n];
        let mut ranges = Vec::new();
        let mut start = 0;
        for pc in 1..n {
            if is_leader[pc] {
                let bi = ranges.len();
                ranges.push((start, pc));
                for b in &mut inst_block[start..pc] {
                    *b = bi;
                }
                start = pc;
            }
        }
        let bi = ranges.len();
        ranges.push((start, n));
        for b in &mut inst_block[start..n] {
            *b = bi;
        }
        let nb = ranges.len();
        let mut succs = vec![Vec::new(); nb];
        let mut preds = vec![Vec::new(); nb];
        let mut add_edge = |from: usize, to: usize| {
            if !succs[from].contains(&to) {
                succs[from].push(to);
                preds[to].push(from);
            }
        };
        for (bi, &(s, e)) in ranges.iter().enumerate() {
            let last = f.code[e - 1];
            match last.op {
                Op::Jump => add_edge(bi, inst_block[last.args[0] as usize]),
                Op::Return | Op::Throw => {}
                _ if last.is_branch() => {
                    if let Some(t) = last.target() {
                        add_edge(bi, inst_block[t as usize]);
                    }
                    if e < n {
                        add_edge(bi, inst_block[e]);
                    }
                }
                _ => {
                    if e < n {
                        add_edge(bi, inst_block[e]);
                    }
                }
            }
            // Add exception edges from this block to any enclosing handler.
            for h in &f.handlers {
                if (s as u32) >= h.start && (e as u32) <= h.end {
                    add_edge(bi, inst_block[h.handler_pc as usize]);
                }
            }
        }
        Self {
            inst_block,
            ranges,
            succs,
            preds,
        }
    }
}

/// Splits reused temporary registers holding allocation definitions (`NewClosure`, `NewArray`,
/// `NewObject`, `NewObjectInit`) into fresh single-definition registers whenever reaching-def
/// analysis proves the allocation does not merge with another definition of the same register.
/// This unlocks closure callback inlining, slow-path closure sinking, and array/object SROA
/// on compiler-reused temporaries.
pub fn split_alloc_temps(prog: &mut OptProgram) {
    for f in &mut prog.functions {
        split_alloc_temps_in_func(f);
    }
}

fn split_alloc_temps_in_func(f: &mut OptFunc) {
    let n = f.code.len();
    if n == 0 || f.reg_count >= 3500 {
        return;
    }
    let orig_nregs = f.reg_count as usize;
    let mut def_count = vec![0u32; orig_nregs];
    let mut catch_regs = vec![false; orig_nregs];
    for h in &f.handlers {
        if (h.catch_reg as usize) < orig_nregs {
            catch_regs[h.catch_reg as usize] = true;
        }
    }
    let mut defs_by_reg: Vec<Vec<usize>> = vec![Vec::new(); orig_nregs];
    for (pc, inst) in f.code.iter().enumerate() {
        inst.for_each_def(|d| {
            let di = d as usize;
            if di < orig_nregs {
                def_count[di] += 1;
                defs_by_reg[di].push(pc);
            }
        });
    }

    let candidates: Vec<(usize, u32)> = f
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, inst)| {
            if matches!(
                inst.op,
                Op::NewClosure | Op::NewArray | Op::NewObject | Op::NewObjectInit
            ) {
                let r = inst.args[0];
                let ri = r as usize;
                if ri < orig_nregs && def_count[ri] > 1 && !catch_regs[ri] {
                    return Some((pc, r));
                }
            }
            None
        })
        .collect();
    if candidates.is_empty() {
        return;
    }

    let cfg = Cfg::build(f);
    let nb = cfg.ranges.len();
    let mut block_handlers: Vec<Vec<usize>> = vec![Vec::new(); nb];
    for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
        for h in &f.handlers {
            if (s as u32) >= h.start && (e as u32) <= h.end {
                block_handlers[bi].push(cfg.inst_block[h.handler_pc as usize]);
            }
        }
    }

    let mut pending_inserts: BTreeMap<usize, Vec<Inst>> = BTreeMap::new();

    for (def_pc, r) in candidates {
        if f.reg_count >= 3600 {
            break;
        }
        let orig_defs = &defs_by_reg[r as usize];
        let mut is_orig_def = vec![false; n];
        for &p in orig_defs {
            is_orig_def[p] = true;
        }

        // Exact 2-bit reaching-def analysis over `cfg` for `(def_pc, r)`.
        let mut in_self = vec![false; nb];
        let mut in_other = vec![false; nb];
        let mut out_self = vec![false; nb];
        let mut out_other = vec![false; nb];
        let mut any_self = vec![false; nb];
        let mut any_other = vec![false; nb];
        in_other[0] = true;

        let mut changed = true;
        while changed {
            changed = false;
            for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
                let mut ns = in_self[bi];
                let mut no = in_other[bi] || bi == 0;
                for &p in &cfg.preds[bi] {
                    ns |= out_self[p];
                    no |= out_other[p];
                }
                if ns != in_self[bi] || no != in_other[bi] {
                    in_self[bi] = ns;
                    in_other[bi] = no;
                    changed = true;
                }
                let mut cs = in_self[bi];
                let mut co = in_other[bi];
                let mut a_s = cs;
                let mut a_o = co;
                for pc in s..e {
                    if pc == def_pc {
                        cs = true;
                        co = false;
                    } else if is_orig_def[pc] {
                        cs = false;
                        co = true;
                    }
                    a_s |= cs;
                    a_o |= co;
                }
                if cs != out_self[bi]
                    || co != out_other[bi]
                    || a_s != any_self[bi]
                    || a_o != any_other[bi]
                {
                    out_self[bi] = cs;
                    out_other[bi] = co;
                    any_self[bi] = a_s;
                    any_other[bi] = a_o;
                    changed = true;
                }
                // Propagate mid-block reaching defs to any enclosing exception handler.
                for &hb in &block_handlers[bi] {
                    if (a_s && !in_self[hb]) || (a_o && !in_other[hb]) {
                        in_self[hb] |= a_s;
                        in_other[hb] |= a_o;
                        changed = true;
                    }
                }
            }
        }

        let mut ok = true;
        let mut scalar_uses: Vec<usize> = Vec::new();
        let mut span_direct: Vec<(usize, usize)> = Vec::new();
        let mut span_moves: Vec<usize> = Vec::new();

        'blocks: for (bi, &(s, e)) in cfg.ranges.iter().enumerate() {
            let mut cs = in_self[bi];
            let mut co = in_other[bi];
            for pc in s..e {
                let inst = f.code[pc];
                let mut uses_r = false;
                inst.for_each_use(|u| {
                    if u == r {
                        uses_r = true;
                    }
                });
                if uses_r {
                    if cs && co {
                        ok = false;
                        break 'blocks;
                    }
                    if cs {
                        if inst.op == Op::IteratorStep && inst.args[2] == r {
                            ok = false;
                            break 'blocks;
                        }
                        let ops = inst.op.operands();
                        let writes0 = inst.writes_arg0();
                        let mut has_scalar = false;
                        let mut i = 0;
                        while i < ops.len() {
                            match ops[i] {
                                Operand::Reg => {
                                    if !(i == 0 && writes0) && inst.args[i] == r {
                                        has_scalar = true;
                                    }
                                }
                                Operand::Span => {
                                    let start = inst.args[i];
                                    let count = inst.args[i + 1];
                                    if r >= start && r < start + count {
                                        if count == 1 && start == r {
                                            span_direct.push((pc, i));
                                        } else {
                                            span_moves.push(pc);
                                        }
                                    }
                                    i += 1;
                                }
                                _ => {}
                            }
                            i += 1;
                        }
                        if has_scalar {
                            scalar_uses.push(pc);
                        }
                    }
                }
                if pc == def_pc {
                    cs = true;
                    co = false;
                } else if is_orig_def[pc] {
                    cs = false;
                    co = true;
                }
            }
        }

        if !ok {
            continue;
        }
        let r_fresh = f.reg_count;
        f.reg_count += 1;
        f.code[def_pc].args[0] = r_fresh;
        for pc in scalar_uses {
            f.code[pc].map_scalar_uses(|u| if u == r { r_fresh } else { u });
        }
        for (pc, oi) in span_direct {
            f.code[pc].args[oi] = r_fresh;
        }
        for pc in span_moves {
            pending_inserts
                .entry(pc)
                .or_default()
                .push(Inst::new(Op::Move, &[r, r_fresh]));
        }
    }

    if pending_inserts.is_empty() {
        return;
    }

    let mut map = vec![0u32; n + 1];
    let mut new_code = Vec::with_capacity(n + pending_inserts.len() * 2);
    for pc in 0..n {
        map[pc] = new_code.len() as u32;
        if let Some(insns) = pending_inserts.get(&pc) {
            new_code.extend_from_slice(insns);
        }
        new_code.push(f.code[pc]);
    }
    map[n] = new_code.len() as u32;
    for inst in &mut new_code {
        if let Some(t) = inst.target() {
            inst.set_target(map[t as usize]);
        }
    }
    for h in &mut f.handlers {
        h.start = map[h.start as usize];
        h.end = map[h.end as usize];
        h.handler_pc = map[h.handler_pc as usize];
    }
    f.code = new_code;
}
