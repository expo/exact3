//! Bytecode decoding and static analyses for ahead-of-time Rust translation.
use exact_js_vm_api::bytecode::{
    artifact_digests, Constant, HandlerRange, Op, Operand, MAGIC, WIDE,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Clone, Copy)]
pub(crate) struct Inst {
    pub(crate) op: Op,
    pub(crate) args: [u32; 5],
}

pub(crate) struct DecodedFunc {
    pub(crate) reg_count: u32,
    pub(crate) upvalues: u32,
    pub(crate) site_base: usize,
    pub(crate) preserve_args: bool,
    pub(crate) handlers: Vec<HandlerRange>,
    pub(crate) code: Vec<Inst>,
    pub(crate) body_hash: [u8; 32],
}

pub(crate) struct DecodedArtifact {
    pub(crate) module_digest: [u8; 32],
    pub(crate) header_digest: [u8; 32],
    pub(crate) constants: Vec<Constant>,
    pub(crate) functions: Vec<DecodedFunc>,
}

pub(crate) fn decode_artifact(bytes: &[u8]) -> Result<DecodedArtifact, String> {
    let (module_digest, header_digest, body_hashes) =
        artifact_digests(bytes).ok_or_else(|| "invalid bytecode artifact digests".to_string())?;
    let mut pos = 0usize;
    let take = |pos: &mut usize, n: usize| -> Result<&[u8], String> {
        let end = pos.checked_add(n).ok_or("overflow")?;
        let s = bytes.get(*pos..end).ok_or("truncated bytecode")?;
        *pos = end;
        Ok(s)
    };
    let byte = |pos: &mut usize| -> Result<u8, String> { Ok(take(pos, 1)?[0]) };
    let word = |pos: &mut usize| -> Result<u32, String> {
        let b = take(pos, 4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let long = |pos: &mut usize| -> Result<u64, String> {
        let b = take(pos, 8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    };
    if take(&mut pos, 4)? != MAGIC {
        return Err("bad bytecode magic".into());
    }
    let _ver = word(&mut pos)?;
    let _fuel_ver = word(&mut pos)?;
    let _units = word(&mut pos)?;
    let _globals = word(&mut pos)?;
    let nconst = word(&mut pos)? as usize;
    let mut constants = Vec::with_capacity(nconst);
    for _ in 0..nconst {
        match byte(&mut pos)? {
            0 => constants.push(Constant::Number(f64::from_bits(long(&mut pos)?))),
            1 => {
                let len = word(&mut pos)? as usize;
                let s = take(&mut pos, len)?.to_vec();
                constants.push(Constant::String(s));
            }
            _ => return Err("bad constant tag".into()),
        }
    }
    let mut first = BTreeMap::new();
    let atoms: Vec<u32> = constants
        .iter()
        .enumerate()
        .map(|(i, c)| match c {
            Constant::String(s) => *first.entry(s.as_slice()).or_insert(i as u32),
            Constant::Number(_) => 0,
        })
        .collect();
    let nshapes = word(&mut pos)? as usize;
    for _ in 0..nshapes {
        let nk = word(&mut pos)? as usize;
        take(&mut pos, nk * 4)?;
    }
    let nfuncs = word(&mut pos)? as usize;
    let mut functions = Vec::with_capacity(nfuncs);
    let mut site_base = 0usize;
    for fi in 0..nfuncs {
        let nlen = word(&mut pos)? as usize;
        let _name = take(&mut pos, nlen)?;
        let reg_count = word(&mut pos)?;
        let upvalues = word(&mut pos)?;
        let sites = word(&mut pos)?;
        let nh = word(&mut pos)? as usize;
        let mut handlers = Vec::with_capacity(nh);
        for _ in 0..nh {
            handlers.push(HandlerRange {
                start: word(&mut pos)?,
                end: word(&mut pos)?,
                handler_pc: word(&mut pos)?,
                catch_reg: word(&mut pos)?,
            });
        }
        let clen = word(&mut pos)? as usize;
        let raw = take(&mut pos, clen)?;
        let mut p = 0usize;
        let mut code = Vec::new();
        let mut offsets = BTreeMap::new();
        while p < raw.len() {
            offsets.insert(p as u32, code.len() as u32);
            let first_b = raw[p];
            p += 1;
            let wide = first_b == WIDE;
            let op_b = if wide {
                let b = raw[p];
                p += 1;
                b
            } else {
                first_b
            };
            let op = Op::decode(op_b).ok_or("unknown opcode")?;
            let mut args = [0u32; 5];
            for (i, &kind) in op.operands().iter().enumerate() {
                let a = if wide {
                    let v = u32::from_le_bytes([raw[p], raw[p + 1], raw[p + 2], raw[p + 3]]);
                    p += 4;
                    v
                } else {
                    let v = raw[p] as u32;
                    p += 1;
                    v
                };
                args[i] = if kind == Operand::Key {
                    atoms[a as usize]
                } else {
                    a
                };
            }
            code.push(Inst { op, args });
        }
        for inst in &mut code {
            for (i, &kind) in inst.op.operands().iter().enumerate() {
                if kind == Operand::Target {
                    inst.args[i] = *offsets.get(&inst.args[i]).ok_or("bad branch target")?;
                }
            }
        }
        for h in &mut handlers {
            h.start = *offsets.get(&h.start).ok_or("bad handler start")?;
            h.end = if h.end as usize == raw.len() {
                code.len() as u32
            } else {
                *offsets.get(&h.end).ok_or("bad handler end")?
            };
            h.handler_pc = *offsets.get(&h.handler_pc).ok_or("bad handler pc")?;
        }
        let preserve_args = code
            .iter()
            .any(|i| matches!(i.op, Op::RestArgs | Op::CallExport));
        functions.push(DecodedFunc {
            reg_count,
            upvalues,
            site_base,
            preserve_args,
            handlers,
            code,
            body_hash: body_hashes[fi],
        });
        site_base += sites as usize;
    }
    Ok(DecodedArtifact {
        module_digest,
        header_digest,
        constants,
        functions,
    })
}

/// Identifies module globals stored exactly once with a known closure function.
pub(crate) fn find_immutable_global_closures(art: &DecodedArtifact) -> BTreeMap<u32, u32> {
    let mut store_counts: BTreeMap<u32, usize> = BTreeMap::new();
    let mut store_func: BTreeMap<u32, u32> = BTreeMap::new();
    for f in &art.functions {
        let mut reg_closure: BTreeMap<u32, u32> = BTreeMap::new();
        let mut reg_core: BTreeMap<u32, &[u8]> = BTreeMap::new();
        for inst in &f.code {
            match inst.op {
                Op::NewClosure => {
                    reg_closure.insert(inst.args[0], inst.args[1]);
                    reg_core.remove(&inst.args[0]);
                }
                Op::CoreGlobal => {
                    if let Some(Constant::String(s)) = art.constants.get(inst.args[1] as usize) {
                        reg_core.insert(inst.args[0], s.as_slice());
                    }
                    reg_closure.remove(&inst.args[0]);
                }
                Op::Move => {
                    if let Some(&fid) = reg_closure.get(&inst.args[1]) {
                        reg_closure.insert(inst.args[0], fid);
                    } else {
                        reg_closure.remove(&inst.args[0]);
                    }
                    if let Some(&c) = reg_core.get(&inst.args[1]) {
                        reg_core.insert(inst.args[0], c);
                    } else {
                        reg_core.remove(&inst.args[0]);
                    }
                }
                Op::Call => {
                    let dst = inst.args[0];
                    let callee = inst.args[1];
                    let span = inst.args[2];
                    let cnt = inst.args[3];
                    if cnt >= 1 && reg_core.get(&callee) == Some(&b"\0function".as_slice()) {
                        if let Some(&fid) = reg_closure.get(&span) {
                            reg_closure.insert(dst, fid);
                        } else {
                            reg_closure.remove(&dst);
                        }
                    } else {
                        reg_closure.remove(&dst);
                    }
                    reg_core.remove(&dst);
                }
                Op::StoreGlobal => {
                    let g = inst.args[0];
                    let src = inst.args[1];
                    *store_counts.entry(g).or_default() += 1;
                    if let Some(&fid) = reg_closure.get(&src) {
                        store_func.insert(g, fid);
                    }
                }
                Op::Jump | Op::JumpIfFalse | Op::JumpIfTrue => {
                    reg_closure.clear();
                    reg_core.clear();
                }
                _ => {
                    if let Some(Operand::Reg) = inst.op.operands().first() {
                        reg_closure.remove(&inst.args[0]);
                        reg_core.remove(&inst.args[0]);
                    }
                }
            }
        }
    }
    store_func
        .into_iter()
        .filter(|(g, _)| store_counts.get(g) == Some(&1))
        .collect()
}

/// Returns `(reads, writes)` register indices for an instruction.
pub(crate) fn reg_io(inst: &Inst) -> (Vec<u32>, Vec<u32>) {
    use Op::*;
    let [a, b, c, d, e] = inst.args;
    let span = |start: u32, count: u32| -> Vec<u32> { (start..start + count).collect() };
    match inst.op {
        LoadConst | LoadInt | LoadUndef | LoadNull | LoadBool | LoadGlobal | LoadUpvalue
        | LoadClosure | NewObject | NewArray | NewPromise | NewWeakMap | NewWeakSet | RestArgs
        | TypedGlobal | CoreGlobal | ErrorConstructor | RegExpGlobal | RegExpLiteral
        | BigIntLiteral => (vec![], vec![a]),
        Move
        | Neg
        | Not
        | TypeOf
        | LoadCell
        | ArrayLen
        | StrLen
        | ToNumber
        | ToNumeric
        | BitNot
        | NewCell
        | NewInstance
        | Constructor
        | Getter
        | IsObject
        | BufferByteLen
        | NewArrayBuffer
        | NewUint8Array
        | NewWeakRef
        | WeakRefDeref
        | NewFinalizationRegistry
        | CallExport => (vec![b], vec![a]),
        Add | Sub | Mul | Div | Mod | BitAnd | BitOr | BitXor | Shl | Shr | UShr | Eq
        | StrictEq | Lt | Le | Gt | Ge | GetElem | StrConcat | StrCharCodeAt | HasProperty
        | DeleteElem | NewClass | ConstructorResult | InstanceOf | RegistrySymbol | Increment
        | Decrement | TypedArrayGet | DataViewGetF64 | WeakMapGet | PromiseThen => {
            (vec![b, c], vec![a])
        }
        GetProp | DeleteProp => (vec![b], vec![a]),
        StrSlice | GetSuper => (vec![b, c, d], vec![a]),
        IteratorStep => (vec![b, c], vec![a, c, d]),
        SetProp => (vec![a, c], vec![]),
        SetElem | TypedArraySet | WeakMapSet | FinalizationRegister => (vec![a, b, c], vec![]),
        StoreCell | ArrayPush | ResolvePromise | RejectPromise | WeakSetAdd => (vec![a, b], vec![]),
        ArrayHole | QueueMicrotask | CheckImportOptions | Return | Throw | JumpIfFalse
        | JumpIfTrue | CheckBinding => (vec![a], vec![]),
        StoreGlobal => (vec![b], vec![]),
        Jump | CheckFuel | PushTry | PopTry => (vec![], vec![]),
        NewClosure => (span(c, d), vec![a]),
        NewModuleNamespace => (span(b, c), vec![a]),
        Call => {
            let mut r = vec![b];
            r.extend(span(c, d));
            (r, vec![a])
        }
        CallMethod | CallConstructor => {
            let mut r = vec![b, c];
            r.extend(span(d, e));
            (r, vec![a])
        }
        CallBuiltin | HostCall => (span(c, d), vec![a]),
    }
}

pub(crate) fn is_safepoint(op: Op) -> bool {
    !matches!(
        op,
        Op::LoadInt
            | Op::LoadUndef
            | Op::LoadNull
            | Op::LoadBool
            | Op::Move
            | Op::LoadGlobal
            | Op::LoadUpvalue
            | Op::LoadCell
            | Op::LoadClosure
            | Op::Not
            | Op::IsObject
            | Op::Jump
            | Op::JumpIfFalse
            | Op::JumpIfTrue
            | Op::Return
            | Op::Throw
            | Op::CheckFuel
            | Op::PushTry
            | Op::PopTry
            | Op::ConstructorResult
            | Op::StrictEq
    )
}

pub(crate) fn is_pure_for_fuel(op: Op, constants: &[Constant], inst: &Inst) -> bool {
    match op {
        Op::LoadInt
        | Op::LoadUndef
        | Op::LoadNull
        | Op::LoadBool
        | Op::Move
        | Op::LoadGlobal
        | Op::LoadClosure
        | Op::CheckFuel
        | Op::PushTry
        | Op::PopTry
        | Op::Not
        | Op::IsObject
        | Op::ConstructorResult => true,
        Op::LoadConst => matches!(
            constants.get(inst.args[1] as usize),
            Some(Constant::Number(_))
        ),
        Op::StoreGlobal => !(2..=4).contains(&inst.args[0]),
        _ => false,
    }
}

/// Innermost exception handler covering `pc`, if any.
pub(crate) fn innermost_handler(handlers: &[HandlerRange], pc: u32) -> Option<HandlerRange> {
    handlers
        .iter()
        .filter(|h| h.start <= pc && pc < h.end)
        .min_by_key(|h| h.end - h.start)
        .copied()
}

pub(crate) fn bit_is_set(bits: &[u64], r: u32) -> bool {
    let idx = r as usize / 64;
    idx < bits.len() && (bits[idx] & (1u64 << (r % 64))) != 0
}

/// Backward liveness over bytecode instructions: returns `(live_in, live_out)`.
pub(crate) fn compute_liveness(f: &DecodedFunc) -> (Vec<Vec<u64>>, Vec<Vec<u64>>) {
    let n = f.code.len();
    let words = (f.reg_count as usize).div_ceil(64).max(1);
    let mut live_in = vec![vec![0u64; words]; n];
    let mut live_out = vec![vec![0u64; words]; n];
    let mut uses_defs: Vec<(Vec<u32>, Vec<u32>)> = Vec::with_capacity(n);
    let mut succs: Vec<Vec<usize>> = Vec::with_capacity(n);
    for (pc, inst) in f.code.iter().enumerate() {
        uses_defs.push(reg_io(inst));
        let mut s = Vec::new();
        match inst.op {
            Op::Return | Op::Throw => {}
            Op::Jump => s.push(inst.args[0] as usize),
            Op::JumpIfFalse | Op::JumpIfTrue => {
                s.push(inst.args[1] as usize);
                if pc + 1 < n {
                    s.push(pc + 1);
                }
            }
            _ => {
                if pc + 1 < n {
                    s.push(pc + 1);
                }
            }
        }
        if let Some(h) = innermost_handler(&f.handlers, pc as u32) {
            if !s.contains(&(h.handler_pc as usize)) {
                s.push(h.handler_pc as usize);
            }
        }
        succs.push(s);
    }
    let set_bit = |v: &mut [u64], r: u32| v[r as usize / 64] |= 1u64 << (r % 64);
    let clr_bit = |v: &mut [u64], r: u32| v[r as usize / 64] &= !(1u64 << (r % 64));
    let mut changed = true;
    while changed {
        changed = false;
        for pc in (0..n).rev() {
            let mut out = vec![0u64; words];
            for &succ in &succs[pc] {
                for w in 0..words {
                    out[w] |= live_in[succ][w];
                }
            }
            let mut inp = out.clone();
            for &def in &uses_defs[pc].1 {
                clr_bit(&mut inp, def);
            }
            for &u in &uses_defs[pc].0 {
                set_bit(&mut inp, u);
            }
            if out != live_out[pc] || inp != live_in[pc] {
                live_out[pc] = out;
                live_in[pc] = inp;
                changed = true;
            }
        }
    }
    (live_in, live_out)
}

pub(crate) fn live_regs_list(bits: &[u64], reg_count: u32) -> Vec<u32> {
    let mut out = Vec::new();
    for (w_idx, &word) in bits.iter().enumerate() {
        let mut w = word;
        while w != 0 {
            let tz = w.trailing_zeros();
            let r = (w_idx as u32) * 64 + tz;
            if r < reg_count {
                out.push(r);
            }
            w &= w - 1;
        }
    }
    out
}

/// Checks whether a `CoreGlobal(a, key)` at `pc` inside super-block `start..end`
/// is only ever consumed as the callee of specialized `Call` instructions within
/// the same block and is dead everywhere else, so materializing `r{a}` can be skipped.
pub(crate) fn core_global_is_elidable(
    f: &DecodedFunc,
    pc: usize,
    end: usize,
    name: &[u8],
    live_in: &[Vec<u64>],
    live_out: &[Vec<u64>],
) -> bool {
    let known = matches!(
        name,
        b"\0generatorStart"
            | b"\0asyncGeneratorStart"
            | b"\0asyncStart"
            | b"\0yield"
            | b"\0await"
            | b"\0resumeKind"
            | b"\0argumentCount"
            | b"\0propertyKey"
            | b"\0publicField"
            | b"\0function"
            | b"\0construct"
            | b"\0delegateNext"
            | b"\0privateField"
            | b"\0privateGet"
            | b"\0privateSet"
            | b"\0privateHas"
            | b"\0iteratorRecord"
            | b"\0copyDataProperties"
            | b"\0initializeInstance"
    );
    if !known {
        return false;
    }
    let reg = f.code[pc].args[0];
    for q in (pc + 1)..end {
        let inst = &f.code[q];
        if let Some(h) = innermost_handler(&f.handlers, q as u32) {
            if bit_is_set(&live_in[h.handler_pc as usize], reg) {
                return false;
            }
        }
        match inst.op {
            Op::Jump => {
                return !bit_is_set(&live_in[inst.args[0] as usize], reg);
            }
            Op::JumpIfFalse | Op::JumpIfTrue => {
                if inst.args[0] == reg || bit_is_set(&live_in[inst.args[1] as usize], reg) {
                    return false;
                }
            }
            Op::Return | Op::Throw => {
                return inst.args[0] != reg;
            }
            _ => {
                let (reads, writes) = reg_io(inst);
                if reads.contains(&reg) {
                    let ok_call = inst.op == Op::Call
                        && inst.args[1] == reg
                        && !(inst.args[2]..inst.args[2] + inst.args[3]).contains(&reg);
                    if !ok_call {
                        return false;
                    }
                }
                if writes.contains(&reg) {
                    return true;
                }
            }
        }
    }
    !bit_is_set(&live_out[end - 1], reg)
}

/// Detect whether `f` contains suspension helpers (`\0generatorStart`,
/// `\0asyncGeneratorStart`, `\0yield`, `\0await`), returning the set of
/// resume target PCs (`pc + 1` after each suspending call).
pub(crate) fn detect_suspensions(f: &DecodedFunc, constants: &[Constant]) -> BTreeSet<u32> {
    let mut resume_pcs = BTreeSet::new();
    let mut core_reg: BTreeMap<u32, &[u8]> = BTreeMap::new();
    for (pc, inst) in f.code.iter().enumerate() {
        match inst.op {
            Op::CoreGlobal => {
                if let Some(Constant::String(s)) = constants.get(inst.args[1] as usize) {
                    core_reg.insert(inst.args[0], s.as_slice());
                }
            }
            Op::Move => {
                if let Some(&s) = core_reg.get(&inst.args[1]) {
                    core_reg.insert(inst.args[0], s);
                } else {
                    core_reg.remove(&inst.args[0]);
                }
            }
            Op::Call => {
                if let Some(&name) = core_reg.get(&inst.args[1]) {
                    if matches!(
                        name,
                        b"\0generatorStart" | b"\0asyncGeneratorStart" | b"\0yield" | b"\0await"
                    ) {
                        if pc + 1 < f.code.len() {
                            resume_pcs.insert((pc + 1) as u32);
                        }
                    }
                }
                core_reg.remove(&inst.args[0]);
            }
            Op::Jump | Op::JumpIfFalse | Op::JumpIfTrue => {
                core_reg.clear();
            }
            _ => {
                if let Some(Operand::Reg) = inst.op.operands().first() {
                    core_reg.remove(&inst.args[0]);
                }
            }
        }
    }
    resume_pcs
}

pub(crate) fn format_bytes32(b: &[u8; 32]) -> String {
    let mut s = String::from("[");
    for (i, v) in b.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "{v}");
    }
    s.push(']');
    s
}

/// Checks whether upvalue `upv` of `child` is only ever loaded and read via
/// `Op::LoadCell` (never written via `StoreCell` or re-captured/escaped).
fn upvalue_is_read_only(child: &DecodedFunc, upv: u32) -> bool {
    let mut tracked: BTreeSet<u32> = BTreeSet::new();
    for inst in &child.code {
        match inst.op {
            Op::LoadUpvalue if inst.args[1] == upv => {
                tracked.insert(inst.args[0]);
            }
            Op::Jump | Op::JumpIfFalse | Op::JumpIfTrue => {
                if !tracked.is_empty() {
                    // Conservative: if any tracked register is read anywhere after a branch,
                    // check if we can still guarantee it's only read by LoadCell; simplest
                    // sound rule: disallow holding raw cell across control flow.
                    // Note: compiler emits `LoadUpvalue(t, u); LoadCell(v, t)` back-to-back.
                    tracked.clear();
                }
            }
            _ => {
                let (reads, writes) = reg_io(inst);
                for &r in &reads {
                    if tracked.contains(&r) {
                        if inst.op != Op::LoadCell || inst.args[1] != r {
                            return false;
                        }
                    }
                }
                for &w in &writes {
                    tracked.remove(&w);
                }
            }
        }
    }
    // Also verify no `LoadUpvalue(r, upv)` ever survives a label/branch to a non-LoadCell use:
    // check that every `LoadUpvalue(r, upv)` is immediately followed within straight-line ops
    // by only `LoadCell(_, r)` until `r` is overwritten or dead.
    let (live_in, _) = compute_liveness(child);
    let mut cur: BTreeSet<u32> = BTreeSet::new();
    for (pc, inst) in child.code.iter().enumerate() {
        match inst.op {
            Op::LoadUpvalue if inst.args[1] == upv => {
                cur.insert(inst.args[0]);
            }
            Op::Jump => {
                let tgt = inst.args[0] as usize;
                for &r in &cur {
                    if bit_is_set(&live_in[tgt], r) {
                        return false;
                    }
                }
                cur.clear();
            }
            Op::JumpIfFalse | Op::JumpIfTrue => {
                let tgt = inst.args[1] as usize;
                for &r in &cur {
                    if inst.args[0] == r || bit_is_set(&live_in[tgt], r) {
                        return false;
                    }
                }
            }
            Op::Return | Op::Throw => {
                if cur.contains(&inst.args[0]) {
                    return false;
                }
                cur.clear();
            }
            _ => {
                if let Some(h) = innermost_handler(&child.handlers, pc as u32) {
                    for &r in &cur {
                        if bit_is_set(&live_in[h.handler_pc as usize], r) {
                            return false;
                        }
                    }
                }
                let (reads, writes) = reg_io(inst);
                for &r in &reads {
                    if cur.contains(&r) && (inst.op != Op::LoadCell || inst.args[1] != r) {
                        return false;
                    }
                }
                for &w in &writes {
                    cur.remove(&w);
                }
            }
        }
    }
    true
}

/// Identifies local `Op::NewCell` registers in `f` whose heap cell can NEVER be
/// mutated by any child closure (only by `StoreCell(c, _)` in `f` itself).
/// Keeping a Rust-local shadow `cv{c}` eliminates every `LoadCell` handle+page
/// lookup while preserving 100% identical heap allocations, GC, and fuel.
pub(crate) fn find_shadowable_cells(
    f: &DecodedFunc,
    art: &DecodedArtifact,
    live_in: &[Vec<u64>],
) -> BTreeSet<u32> {
    let mut candidates = BTreeSet::new();
    for inst in &f.code {
        if inst.op == Op::NewCell {
            candidates.insert(inst.args[0]);
        }
    }
    if candidates.is_empty() {
        return candidates;
    }
    // Exclude any register live on entry or written by a catch handler or non-NewCell op.
    if let Some(entry_live) = live_in.first() {
        candidates.retain(|&c| !bit_is_set(entry_live, c));
    }
    for h in &f.handlers {
        candidates.remove(&h.catch_reg);
    }
    for inst in &f.code {
        let (_, writes) = reg_io(inst);
        if inst.op != Op::NewCell {
            for w in writes {
                candidates.remove(&w);
            }
        }
    }
    // Check every read of each candidate cell register (including one-hop Move copies
    // into NewClosure upvalue spans).
    let mut alias_to_cell: BTreeMap<u32, u32> = BTreeMap::new();
    for (pc, inst) in f.code.iter().enumerate() {
        if let Some(h) = innermost_handler(&f.handlers, pc as u32) {
            for (&alias, &cell) in &alias_to_cell {
                if bit_is_set(&live_in[h.handler_pc as usize], alias) {
                    candidates.remove(&cell);
                }
            }
        }
        match inst.op {
            Op::Move => {
                let dst = inst.args[0];
                let src = inst.args[1];
                alias_to_cell.remove(&dst);
                if candidates.contains(&src) {
                    alias_to_cell.insert(dst, src);
                } else if let Some(&cell) = alias_to_cell.get(&src) {
                    // Don't track 2-hop aliases; conservatively disqualify.
                    candidates.remove(&cell);
                }
            }
            Op::Jump => {
                let tgt = inst.args[0] as usize;
                for (&alias, &cell) in &alias_to_cell {
                    if bit_is_set(&live_in[tgt], alias) {
                        candidates.remove(&cell);
                    }
                }
                alias_to_cell.clear();
            }
            Op::JumpIfFalse | Op::JumpIfTrue => {
                let tgt = inst.args[1] as usize;
                if let Some(&cell) = alias_to_cell.get(&inst.args[0]) {
                    candidates.remove(&cell);
                }
                candidates.remove(&inst.args[0]);
                for (&alias, &cell) in &alias_to_cell {
                    if bit_is_set(&live_in[tgt], alias) {
                        candidates.remove(&cell);
                    }
                }
            }
            Op::Return | Op::Throw => {
                candidates.remove(&inst.args[0]);
                if let Some(&cell) = alias_to_cell.get(&inst.args[0]) {
                    candidates.remove(&cell);
                }
                alias_to_cell.clear();
            }
            Op::LoadCell => {
                let (dst, src) = (inst.args[0], inst.args[1]);
                alias_to_cell.remove(&dst);
                if let Some(&cell) = alias_to_cell.get(&src) {
                    candidates.remove(&cell);
                }
            }
            Op::StoreCell => {
                let (cell_r, val_r) = (inst.args[0], inst.args[1]);
                if candidates.contains(&val_r) {
                    candidates.remove(&val_r);
                }
                if let Some(&cell) = alias_to_cell.get(&cell_r) {
                    candidates.remove(&cell);
                }
                if let Some(&cell) = alias_to_cell.get(&val_r) {
                    candidates.remove(&cell);
                }
            }
            Op::NewClosure => {
                let (dst, child_fi, start, count) =
                    (inst.args[0], inst.args[1], inst.args[2], inst.args[3]);
                for u in 0..count {
                    let r = start + u;
                    let cell_opt = if candidates.contains(&r) {
                        Some(r)
                    } else {
                        alias_to_cell.get(&r).copied()
                    };
                    if let Some(cell) = cell_opt {
                        let ro = art
                            .functions
                            .get(child_fi as usize)
                            .is_some_and(|cf| upvalue_is_read_only(cf, u));
                        if !ro {
                            candidates.remove(&cell);
                        }
                    }
                }
                alias_to_cell.remove(&dst);
            }
            _ => {
                let (reads, writes) = reg_io(inst);
                for &r in &reads {
                    candidates.remove(&r);
                    if let Some(&cell) = alias_to_cell.get(&r) {
                        candidates.remove(&cell);
                    }
                }
                for &w in &writes {
                    alias_to_cell.remove(&w);
                }
            }
        }
    }
    candidates
}
