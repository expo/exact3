//! Translates verified register bytecode into safe Rust source code
//! compiled at app bake time (LLP 1189 exploration).
use exact_js_vm_api::bytecode::{
    artifact_digests, Constant, HandlerRange, Op, Operand, MAGIC, WIDE,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Which functions in a bytecode artifact to translate to Rust.
pub enum Selection<'a> {
    All,
    Functions(&'a [u32]),
}

/// Options controlling Rust code generation.
pub struct AotOptions<'a> {
    pub selection: Selection<'a>,
    pub module_name: &'a str,
    /// Emit guarded direct static Rust calls for immutable module-global closures.
    pub direct_calls: bool,
    /// Elide redundant CheckBinding checks proven already checked in the block.
    pub elide_checks: bool,
    /// Hoist immutable closure upvalue reads to function entry.
    pub hoist_upvalues: bool,
}

impl Default for AotOptions<'_> {
    fn default() -> Self {
        Self {
            selection: Selection::All,
            module_name: "AOT_MODULE",
            direct_calls: true,
            elide_checks: true,
            hoist_upvalues: true,
        }
    }
}

/// Result of translating a bytecode artifact to safe Rust source.
pub struct AotOutput {
    pub rust_source: String,
    pub translated_functions: usize,
    pub total_functions: usize,
    pub static_instructions_translated: usize,
}

#[derive(Clone, Copy)]
struct Inst {
    op: Op,
    args: [u32; 5],
}

struct DecodedFunc {
    reg_count: u32,
    upvalues: u32,
    site_base: usize,
    preserve_args: bool,
    handlers: Vec<HandlerRange>,
    code: Vec<Inst>,
    body_hash: [u8; 32],
}

struct DecodedArtifact {
    module_digest: [u8; 32],
    header_digest: [u8; 32],
    constants: Vec<Constant>,
    functions: Vec<DecodedFunc>,
}

fn decode_artifact(bytes: &[u8]) -> Result<DecodedArtifact, String> {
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
fn find_immutable_global_closures(art: &DecodedArtifact) -> BTreeMap<u32, u32> {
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
fn reg_io(inst: &Inst) -> (Vec<u32>, Vec<u32>) {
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

fn is_safepoint(op: Op) -> bool {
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
    )
}

fn is_pure_for_fuel(op: Op, constants: &[Constant], inst: &Inst) -> bool {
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
fn innermost_handler(handlers: &[HandlerRange], pc: u32) -> Option<HandlerRange> {
    handlers
        .iter()
        .filter(|h| h.start <= pc && pc < h.end)
        .min_by_key(|h| h.end - h.start)
        .copied()
}

/// Backward liveness over bytecode instructions (bitvec as Vec<u64>).
fn compute_liveness(f: &DecodedFunc) -> Vec<Vec<u64>> {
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
    live_in
}

fn live_regs_list(bits: &[u64], reg_count: u32) -> Vec<u32> {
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

/// Detect whether `f` contains suspension helpers (`\0generatorStart`,
/// `\0asyncGeneratorStart`, `\0yield`, `\0await`), returning the set of
/// resume target PCs (`pc + 1` after each suspending call).
fn detect_suspensions(f: &DecodedFunc, constants: &[Constant]) -> BTreeSet<u32> {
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

fn format_bytes32(b: &[u8; 32]) -> String {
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

/// Translate `wire_bytes` into a self-contained safe Rust module.
pub fn emit_rust(wire_bytes: &[u8], opts: &AotOptions<'_>) -> Result<AotOutput, String> {
    let art = decode_artifact(wire_bytes)?;
    let selected: BTreeSet<u32> = match opts.selection {
        Selection::All => (0..art.functions.len() as u32).collect(),
        Selection::Functions(ids) => ids
            .iter()
            .copied()
            .filter(|&id| (id as usize) < art.functions.len())
            .collect(),
    };
    let immut_globals = if opts.direct_calls {
        find_immutable_global_closures(&art)
    } else {
        BTreeMap::new()
    };

    let mut out = String::with_capacity(selected.len() * 2048 + 4096);
    out.push_str("// Generated ahead-of-time safe Rust from verified Exact JS bytecode.\n");
    out.push_str("use exact_js_vm::{aot::{AotFail, AotResult, CompiledFunction, CompiledModule}, JsValue as V, Realm};\n");
    out.push_str("#[allow(unused_imports)] use exact_js_vm_api::bytecode::Op;\n");
    out.push_str("use exact_js_vm_api::Host;\n\n");

    let mut table_entries = String::new();
    let mut static_insts = 0usize;

    for &fi in &selected {
        let f = &art.functions[fi as usize];
        static_insts += f.code.len();
        let resume_pcs = detect_suspensions(f, &art.constants);
        let is_resumable = !resume_pcs.is_empty();
        emit_function(
            &mut out,
            fi,
            f,
            &art,
            &selected,
            &immut_globals,
            &resume_pcs,
            opts,
        );
        let resume_expr = if is_resumable {
            format!("Some(aot_resume_{fi})")
        } else {
            "None".to_string()
        };
        let _ = writeln!(
            table_entries,
            "    CompiledFunction {{ func: {fi}, body_hash: {}, reg_count: {}, preserve_args: {}, entry: aot_fn_{fi}, resume: {resume_expr} }},",
            format_bytes32(&f.body_hash),
            f.reg_count,
            f.preserve_args
        );
    }

    let _ = writeln!(
        out,
        "static AOT_FUNCTIONS: &[CompiledFunction] = &[\n{table_entries}];\n"
    );
    let _ = writeln!(
        out,
        "pub static {}: CompiledModule = CompiledModule {{\n    bytecode_digest: {},\n    header_digest: {},\n    func_count: {},\n    functions: AOT_FUNCTIONS,\n}};",
        opts.module_name,
        format_bytes32(&art.module_digest),
        format_bytes32(&art.header_digest),
        art.functions.len()
    );

    Ok(AotOutput {
        rust_source: out,
        translated_functions: selected.len(),
        total_functions: art.functions.len(),
        static_instructions_translated: static_insts,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_function(
    out: &mut String,
    fi: u32,
    f: &DecodedFunc,
    art: &DecodedArtifact,
    selected: &BTreeSet<u32>,
    immut_globals: &BTreeMap<u32, u32>,
    resume_pcs: &BTreeSet<u32>,
    opts: &AotOptions<'_>,
) {
    let is_resumable = !resume_pcs.is_empty();
    let live_out = compute_liveness(f);

    // Find super-block entry labels: 0, branch targets, handler targets, resume PCs.
    let mut labels = BTreeSet::new();
    labels.insert(0u32);
    for inst in &f.code {
        match inst.op {
            Op::Jump => {
                labels.insert(inst.args[0]);
            }
            Op::JumpIfFalse | Op::JumpIfTrue => {
                labels.insert(inst.args[1]);
            }
            _ => {}
        }
    }
    for h in &f.handlers {
        labels.insert(h.handler_pc);
    }
    for &rpc in resume_pcs {
        labels.insert(rpc);
    }

    // Collect which registers are actually referenced (for resumable functions, keep all 0..reg_count).
    let mut used_regs = BTreeSet::new();
    if is_resumable {
        for r in 0..f.reg_count {
            used_regs.insert(r);
        }
    } else {
        for inst in &f.code {
            let (rs, ws) = reg_io(inst);
            for r in rs.into_iter().chain(ws) {
                used_regs.insert(r);
            }
        }
        for h in &f.handlers {
            used_regs.insert(h.catch_reg);
        }
    }

    // Count upvalue loads for hoisting.
    let mut hoisted_upvalues = BTreeSet::new();
    if opts.hoist_upvalues && !is_resumable && f.upvalues > 0 {
        let mut upv_counts: BTreeMap<u32, usize> = BTreeMap::new();
        for inst in &f.code {
            if inst.op == Op::LoadUpvalue {
                *upv_counts.entry(inst.args[1]).or_default() += 1;
            }
        }
        for (u, cnt) in upv_counts {
            if cnt >= 2 {
                hoisted_upvalues.insert(u);
            }
        }
    }

    if is_resumable {
        let _ = writeln!(
            out,
            "fn aot_fn_{fi}(vm: &mut Realm, closure: V, args: &[V], host: &mut dyn Host) -> AotResult {{"
        );
        let _ = writeln!(
            out,
            "    aot_body_{fi}(vm, closure, 0, args, args.len(), false, host)"
        );
        let _ = writeln!(out, "}}");
        let _ = writeln!(
            out,
            "fn aot_resume_{fi}(vm: &mut Realm, closure: V, start_pc: u32, saved: &[V], argc: usize, host: &mut dyn Host) -> AotResult {{"
        );
        let _ = writeln!(
            out,
            "    aot_body_{fi}(vm, closure, start_pc, saved, argc, true, host)"
        );
        let _ = writeln!(out, "}}");
        let _ = writeln!(
            out,
            "fn aot_body_{fi}(vm: &mut Realm, closure: V, start_pc: u32, init: &[V], argc: usize, resumed: bool, host: &mut dyn Host) -> AotResult {{"
        );
    } else {
        let _ = writeln!(
            out,
            "fn aot_fn_{fi}(vm: &mut Realm, closure: V, args: &[V], host: &mut dyn Host) -> AotResult {{"
        );
        let _ = writeln!(out, "    let argc = args.len();");
    }

    // Declare local registers.
    for &r in &used_regs {
        if is_resumable {
            let _ = writeln!(
                out,
                "    let mut r{r}: V = init.get({r}).copied().unwrap_or(V::UNDEFINED);"
            );
        } else {
            let _ = writeln!(
                out,
                "    let mut r{r}: V = args.get({r}).copied().unwrap_or(V::UNDEFINED);"
            );
        }
    }
    for &u in &hoisted_upvalues {
        let _ = writeln!(
            out,
            "    let upv{u}: V = vm.aot_load_upvalue(closure, {u})?;"
        );
    }

    // Emit super-block CFG loop.
    let single_block = labels.len() == 1 && !is_resumable;
    if !single_block {
        if is_resumable {
            let _ = writeln!(out, "    let mut bb: u32 = start_pc;");
        } else {
            let _ = writeln!(out, "    let mut bb: u32 = 0;");
        }
        let _ = writeln!(out, "    loop {{ match bb {{");
    }

    let label_vec: Vec<u32> = labels.iter().copied().collect();
    for (li, &start_pc) in label_vec.iter().enumerate() {
        let end_pc = label_vec
            .get(li + 1)
            .copied()
            .unwrap_or(f.code.len() as u32);
        let indent = if single_block { "    " } else { "        " };
        if !single_block {
            let _ = writeln!(out, "    {start_pc} => {{");
        }
        emit_super_block(
            out,
            indent,
            fi,
            f,
            art,
            selected,
            immut_globals,
            &live_out,
            &hoisted_upvalues,
            start_pc as usize,
            end_pc as usize,
            !single_block,
            is_resumable,
            opts,
        );
        if !single_block {
            let _ = writeln!(out, "    }}");
        }
    }

    if !single_block {
        let _ = writeln!(
            out,
            "    _ => return Err(AotFail::Failure(exact_js_vm_api::Failure::Thrown(\"invalid aot block\".into()))),"
        );
        let _ = writeln!(out, "    }} }}");
    }
    let _ = writeln!(out, "}}\n");
}

#[allow(clippy::too_many_arguments)]
fn emit_super_block(
    out: &mut String,
    ind: &str,
    fi: u32,
    f: &DecodedFunc,
    art: &DecodedArtifact,
    selected: &BTreeSet<u32>,
    immut_globals: &BTreeMap<u32, u32>,
    live_out: &[Vec<u64>],
    hoisted_upvalues: &BTreeSet<u32>,
    start: usize,
    end: usize,
    in_match: bool,
    is_resumable: bool,
    opts: &AotOptions<'_>,
) {
    let mut pending_fuel = 0u64;
    let mut core_reg: BTreeMap<u32, (usize, &[u8])> = BTreeMap::new();
    let mut global_reg: BTreeMap<u32, u32> = BTreeMap::new();
    let mut checked_bindings: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut terminated = false;

    let flush_fuel = |out: &mut String, pending: &mut u64, extra: u64| {
        let total = *pending + extra;
        *pending = 0;
        if total > 0 {
            let _ = writeln!(out, "{ind}vm.aot_spend({total})?;");
        }
    };

    for pc in start..end {
        let inst = &f.code[pc];
        let [a, b, c, d, e] = inst.args;
        let handler = innermost_handler(&f.handlers, pc as u32);
        let handlers_len = f.handlers.len();

        // Update register provenance BEFORE emitting, read old first!
        let invalidate = |r: u32,
                          core_reg: &mut BTreeMap<u32, (usize, &[u8])>,
                          global_reg: &mut BTreeMap<u32, u32>,
                          checked: &mut BTreeSet<(u32, u32)>| {
            core_reg.remove(&r);
            global_reg.remove(&r);
            checked.retain(|&(reg, _)| reg != r);
        };

        // Helper to wrap a fallible expression with rooting (if safepoint) and
        // handler catch (if inside a try range).
        let emit_fallible =
            |out: &mut String, expr: &str, dest: Option<u32>, is_call_or_alloc: bool| {
                let roots = if is_call_or_alloc && is_safepoint(inst.op) {
                    live_regs_list(&live_out[pc], f.reg_count)
                } else {
                    Vec::new()
                };
                if !roots.is_empty() {
                    let _ = writeln!(out, "{ind}let _rm = vm.aot_roots_len();");
                    let _ = write!(out, "{ind}vm.aot_roots_push(&[");
                    for (i, r) in roots.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        let _ = write!(out, "r{r}");
                    }
                    out.push_str("]);\n");
                    let _ = writeln!(out, "{ind}let _r = {expr};");
                    let _ = writeln!(out, "{ind}vm.aot_roots_truncate(_rm);");
                } else {
                    let _ = writeln!(out, "{ind}let _r = {expr};");
                }
                if let Some(h) = handler {
                    let _ = writeln!(out, "{ind}let _v = match _r {{");
                    let _ = writeln!(out, "{ind}    Ok(v) => v,");
                    let _ = writeln!(out, "{ind}    Err(err) => {{");
                    let _ = writeln!(
                        out,
                        "{ind}        r{} = vm.aot_catch(err, {fi}, {pc}, {handlers_len})?;",
                        h.catch_reg
                    );
                    let _ = writeln!(out, "{ind}        bb = {}; continue;", h.handler_pc);
                    let _ = writeln!(out, "{ind}    }}");
                    let _ = writeln!(out, "{ind}}};");
                    if let Some(dr) = dest {
                        let _ = writeln!(out, "{ind}r{dr} = _v;");
                    }
                } else if let Some(dr) = dest {
                    let _ = writeln!(out, "{ind}r{dr} = _r?;");
                } else {
                    let _ = writeln!(out, "{ind}_r?;");
                }
            };

        // Pure fast-path opcodes: accumulate fuel without flushing!
        if is_pure_for_fuel(inst.op, &art.constants, inst) {
            pending_fuel += 1;
            match inst.op {
                Op::LoadInt => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::int({});", b as i32);
                }
                Op::LoadUndef => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::UNDEFINED;");
                }
                Op::LoadNull => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::NULL;");
                }
                Op::LoadBool => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::bool({});", b != 0);
                }
                Op::LoadConst => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let Constant::Number(n) = art.constants[b as usize] else {
                        unreachable!()
                    };
                    let _ = writeln!(
                        out,
                        "{ind}r{a} = V::number(f64::from_bits({:#x}));",
                        n.to_bits()
                    );
                }
                Op::Move => {
                    let prev_core = core_reg.get(&b).copied();
                    let prev_glob = global_reg.get(&b).copied();
                    let prev_chk: Vec<u32> = checked_bindings
                        .iter()
                        .filter(|&&(r, _)| r == b)
                        .map(|&(_, g)| g)
                        .collect();
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    if let Some(cval) = prev_core {
                        core_reg.insert(a, cval);
                    }
                    if let Some(gval) = prev_glob {
                        global_reg.insert(a, gval);
                    }
                    for g in prev_chk {
                        checked_bindings.insert((a, g));
                    }
                    if a != b {
                        let _ = writeln!(out, "{ind}r{a} = r{b};");
                    }
                }
                Op::LoadGlobal => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    global_reg.insert(a, b);
                    let _ = writeln!(out, "{ind}r{a} = vm.aot_load_global({b});");
                }
                Op::StoreGlobal => {
                    let _ = writeln!(out, "{ind}vm.aot_store_global({a}, r{b}, {fi})?;");
                }
                Op::LoadClosure => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = closure;");
                }
                Op::CheckFuel | Op::PushTry | Op::PopTry => {}
                Op::Not => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::bool(!vm.aot_truthy(r{b}));");
                }
                Op::IsObject => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(out, "{ind}r{a} = V::bool(r{b}.is_object());");
                }
                Op::ConstructorResult => {
                    invalidate(a, &mut core_reg, &mut global_reg, &mut checked_bindings);
                    let _ = writeln!(
                        out,
                        "{ind}r{a} = if r{b}.is_object() {{ r{b} }} else {{ r{c} }};"
                    );
                }
                _ => unreachable!(),
            }
            continue;
        }

        // Handle CheckBinding specially: elide when already checked in this block!
        if inst.op == Op::CheckBinding {
            if opts.elide_checks && checked_bindings.contains(&(a, b)) {
                pending_fuel += 1;
                continue;
            }
            flush_fuel(out, &mut pending_fuel, 1);
            emit_fallible(
                out,
                &format!("vm.aot_check_binding(r{a}, {b}, {c})"),
                None,
                true,
            );
            checked_bindings.insert((a, b));
            continue;
        }

        // Control-flow terminators and branches: flush fuel right before!
        match inst.op {
            Op::Jump => {
                flush_fuel(out, &mut pending_fuel, 1);
                let _ = writeln!(out, "{ind}bb = {a}; continue;");
                terminated = true;
                break;
            }
            Op::JumpIfFalse | Op::JumpIfTrue => {
                flush_fuel(out, &mut pending_fuel, 1);
                let cond = if inst.op == Op::JumpIfTrue {
                    format!("vm.aot_truthy(r{a})")
                } else {
                    format!("!vm.aot_truthy(r{a})")
                };
                let _ = writeln!(out, "{ind}if {cond} {{ bb = {b}; continue; }}");
                continue;
            }
            Op::Return => {
                flush_fuel(out, &mut pending_fuel, 1);
                let _ = writeln!(out, "{ind}return Ok(r{a});");
                terminated = true;
                break;
            }
            Op::Throw => {
                flush_fuel(out, &mut pending_fuel, 1);
                if let Some(h) = handler {
                    let _ = writeln!(
                        out,
                        "{ind}r{} = vm.aot_catch(AotFail::Throw(r{a}), {fi}, {pc}, {handlers_len})?;",
                        h.catch_reg
                    );
                    let _ = writeln!(out, "{ind}bb = {}; continue;", h.handler_pc);
                } else {
                    let _ = writeln!(out, "{ind}return Err(AotFail::Throw(r{a}));");
                }
                terminated = true;
                break;
            }
            _ => {}
        }

        // Non-pure effectful / fallible instructions: flush fuel (including this op's 1 unit).
        flush_fuel(out, &mut pending_fuel, 1);

        // Save provenance reads needed before invalidating destination.
        let call_core = if inst.op == Op::Call {
            core_reg.get(&b).copied()
        } else {
            None
        };
        let call_global = if inst.op == Op::CallMethod {
            global_reg.get(&b).copied()
        } else {
            None
        };

        // Helper for register slice literal `&[r_start, ...]`.
        let reg_slice = |start: u32, count: u32| -> String {
            let mut s = String::from("&[");
            for i in 0..count {
                if i > 0 {
                    s.push(',');
                }
                let _ = write!(s, "r{}", start + i);
            }
            s.push(']');
            s
        };

        // Helper for full resumable register snapshot `&[r0, r1, ...]`.
        let all_regs_slice = || -> String {
            let mut s = String::from("&[");
            for r in 0..f.reg_count {
                if r > 0 {
                    s.push(',');
                }
                let _ = write!(s, "r{r}");
            }
            s.push(']');
            s
        };

        match inst.op {
            Op::LoadConst => {
                emit_fallible(out, &format!("vm.aot_const_string({b})"), Some(a), true);
            }
            Op::StoreGlobal => {
                emit_fallible(
                    out,
                    &format!("vm.aot_store_global({a}, r{b}, {fi})"),
                    None,
                    true,
                );
            }
            Op::LoadUpvalue => {
                if hoisted_upvalues.contains(&b) {
                    let _ = writeln!(out, "{ind}r{a} = upv{b};");
                } else {
                    emit_fallible(
                        out,
                        &format!("vm.aot_load_upvalue(closure, {b})"),
                        Some(a),
                        false,
                    );
                }
            }
            Op::NewCell => {
                emit_fallible(out, &format!("vm.aot_new_cell(r{b})"), Some(a), true);
            }
            Op::LoadCell => {
                emit_fallible(out, &format!("vm.aot_load_cell(r{b})"), Some(a), false);
            }
            Op::StoreCell => {
                emit_fallible(out, &format!("vm.aot_store_cell(r{a}, r{b})"), None, true);
            }
            Op::NewObject => {
                emit_fallible(out, &format!("vm.aot_new_object({b})"), Some(a), true);
            }
            Op::NewArray => {
                emit_fallible(out, "vm.aot_new_array()", Some(a), true);
            }
            Op::ArrayPush => {
                emit_fallible(out, &format!("vm.aot_array_push(r{a}, r{b})"), None, true);
            }
            Op::ArrayHole => {
                emit_fallible(out, &format!("vm.aot_array_hole(r{a})"), None, true);
            }
            Op::ArrayLen => {
                emit_fallible(out, &format!("vm.aot_array_len(r{b})"), Some(a), false);
            }
            Op::NewClosure => {
                let upvs = reg_slice(c, d);
                emit_fallible(
                    out,
                    &format!("vm.aot_new_closure({b}, {upvs})"),
                    Some(a),
                    true,
                );
            }
            Op::GetProp => {
                let gsite = f.site_base + d as usize;
                emit_fallible(
                    out,
                    &format!("vm.aot_get_prop(r{b}, {c}, {d}, {gsite}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::SetProp => {
                let gsite = f.site_base + d as usize;
                emit_fallible(
                    out,
                    &format!("vm.aot_set_prop(r{a}, {b}, r{c}, {d}, {gsite}, host)"),
                    None,
                    true,
                );
            }
            Op::GetElem => {
                emit_fallible(
                    out,
                    &format!("vm.aot_get_elem(r{b}, r{c}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::SetElem => {
                emit_fallible(
                    out,
                    &format!("vm.aot_set_elem(r{a}, r{b}, r{c}, host)"),
                    None,
                    true,
                );
            }
            Op::DeleteProp => {
                emit_fallible(
                    out,
                    &format!("vm.aot_delete_prop(r{b}, {c}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::DeleteElem => {
                emit_fallible(
                    out,
                    &format!("vm.aot_delete_elem(r{b}, r{c}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::GetSuper => {
                emit_fallible(
                    out,
                    &format!("vm.aot_get_super(r{b}, r{c}, r{d}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::Call => {
                let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                if let Some((key_idx, name)) = call_core {
                    match name {
                        b"\0generatorStart" | b"\0asyncGeneratorStart" => {
                            let async_flag = name == b"\0asyncGeneratorStart";
                            let snap = all_regs_slice();
                            let next_pc = pc + 1;
                            let _ = writeln!(
                                out,
                                "{ind}return vm.aot_generator_start({async_flag}, {next_pc}, {snap}, argc, host);"
                            );
                            if !in_match {
                                terminated = true;
                            }
                        }
                        b"\0asyncStart" => {
                            emit_fallible(out, "vm.aot_async_start()", None, true);
                        }
                        b"\0yield" => {
                            let val_expr = if d >= 1 {
                                format!("r{c}")
                            } else {
                                "V::UNDEFINED".into()
                            };
                            let fwd_expr = if d >= 2 {
                                format!("r{}", c + 1)
                            } else {
                                "V::UNDEFINED".into()
                            };
                            let snap = all_regs_slice();
                            let next_pc = pc + 1;
                            let _ = writeln!(
                                out,
                                "{ind}return vm.aot_yield({val_expr}, {fwd_expr}, {next_pc}, {a}, {snap}, argc);"
                            );
                        }
                        b"\0await" => {
                            let val_expr = if d >= 1 {
                                format!("r{c}")
                            } else {
                                "V::UNDEFINED".into()
                            };
                            let snap = all_regs_slice();
                            let next_pc = pc + 1;
                            let _ = writeln!(
                                out,
                                "{ind}return vm.aot_await({val_expr}, {next_pc}, {a}, {snap}, argc, host);"
                            );
                        }
                        b"\0resumeKind" => {
                            emit_fallible(out, "vm.aot_resume_kind()", Some(a), false);
                        }
                        b"\0argumentCount" => {
                            emit_fallible(out, "vm.aot_argument_count(argc)", Some(a), false);
                        }
                        b"\0propertyKey" if d >= 1 => {
                            emit_fallible(
                                out,
                                &format!("vm.aot_property_key(r{c}, host)"),
                                Some(a),
                                true,
                            );
                        }
                        b"\0publicField" if d == 3 => {
                            emit_fallible(
                                out,
                                &format!("vm.aot_public_field(r{c}, r{}, r{}, host)", c + 1, c + 2),
                                Some(a),
                                true,
                            );
                        }
                        b"\0function" => {
                            let sl = reg_slice(c, d);
                            emit_fallible(
                                out,
                                &format!("vm.aot_init_function({sl})"),
                                Some(a),
                                true,
                            );
                        }
                        _ => {
                            let sl = reg_slice(c, d);
                            emit_fallible(
                                out,
                                &format!("vm.aot_core_helper({key_idx}, {sl}, host)"),
                                Some(a),
                                true,
                            );
                        }
                    }
                } else {
                    let sl = reg_slice(c, d);
                    emit_fallible(
                        out,
                        &format!("vm.aot_call(r{b}, {sl}, host)"),
                        Some(a),
                        true,
                    );
                }
            }
            Op::CallMethod => {
                let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                let target_direct = call_global
                    .and_then(|g| immut_globals.get(&g).copied())
                    .filter(|fid| selected.contains(fid));
                if let Some(tf) = target_direct {
                    let tf_body = &art.functions[tf as usize];
                    let mut full = format!("&[r{c}");
                    for i in 0..e {
                        let _ = write!(full, ",r{}", d + i);
                    }
                    full.push(']');
                    let sl = reg_slice(d, e);
                    let expr = format!(
                        "if vm.aot_is_closure_func(r{b}, {tf}) && vm.aot_can_recurse() {{ vm.aot_call_direct({tf}, {}, {}, aot_fn_{tf}, r{b}, {full}, host) }} else {{ vm.aot_call_method(r{b}, r{c}, {sl}, host) }}",
                        tf_body.reg_count, tf_body.preserve_args
                    );
                    emit_fallible(out, &expr, Some(a), true);
                } else {
                    let sl = reg_slice(d, e);
                    emit_fallible(
                        out,
                        &format!("vm.aot_call_method(r{b}, r{c}, {sl}, host)"),
                        Some(a),
                        true,
                    );
                }
            }
            Op::CallConstructor => {
                let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                let sl = reg_slice(d, e);
                emit_fallible(
                    out,
                    &format!("vm.aot_call_constructor(r{b}, r{c}, {sl}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::StrictEq => {
                emit_fallible(
                    out,
                    &format!("vm.aot_strict_eq(r{b}, r{c})"),
                    Some(a),
                    false,
                );
            }
            Op::Eq => {
                emit_fallible(out, &format!("vm.aot_eq(r{b}, r{c}, host)"), Some(a), true);
            }
            Op::Add => {
                emit_fallible(out, &format!("vm.aot_add(r{b}, r{c}, host)"), Some(a), true);
            }
            Op::Sub | Op::Mul | Op::Div | Op::Mod => {
                emit_fallible(
                    out,
                    &format!("vm.aot_num_bin(Op::{:?}, r{b}, r{c}, host)", inst.op),
                    Some(a),
                    true,
                );
            }
            Op::BitAnd | Op::BitOr | Op::BitXor | Op::Shl | Op::Shr | Op::UShr => {
                emit_fallible(
                    out,
                    &format!("vm.aot_bit_bin(Op::{:?}, r{b}, r{c}, host)", inst.op),
                    Some(a),
                    true,
                );
            }
            Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                emit_fallible(
                    out,
                    &format!("vm.aot_cmp(Op::{:?}, r{b}, r{c}, host)", inst.op),
                    Some(a),
                    true,
                );
            }
            Op::ToNumber => {
                emit_fallible(out, &format!("vm.aot_to_number(r{b}, host)"), Some(a), true);
            }
            Op::ToNumeric => {
                emit_fallible(
                    out,
                    &format!("vm.aot_to_numeric(r{b}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::Increment => {
                emit_fallible(out, &format!("vm.aot_inc(r{b}, r{c}, host)"), Some(a), true);
            }
            Op::Decrement => {
                emit_fallible(out, &format!("vm.aot_dec(r{b}, r{c}, host)"), Some(a), true);
            }
            Op::Neg => {
                emit_fallible(out, &format!("vm.aot_neg(r{b}, host)"), Some(a), true);
            }
            Op::BitNot => {
                emit_fallible(out, &format!("vm.aot_bit_not(r{b}, host)"), Some(a), true);
            }
            Op::TypeOf => {
                emit_fallible(out, &format!("vm.aot_typeof(r{b})"), Some(a), true);
            }
            Op::HasProperty => {
                emit_fallible(
                    out,
                    &format!("vm.aot_has_property(r{b}, r{c}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::InstanceOf => {
                emit_fallible(
                    out,
                    &format!("vm.aot_instance_of(r{b}, r{c}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::CoreGlobal => {
                emit_fallible(out, &format!("vm.aot_core_global({b})"), Some(a), true);
            }
            Op::ErrorConstructor => {
                emit_fallible(out, &format!("vm.aot_error_ctor({b})"), Some(a), false);
            }
            Op::RegistrySymbol => {
                emit_fallible(
                    out,
                    &format!("vm.aot_registry_symbol(r{b}, r{c})"),
                    Some(a),
                    true,
                );
            }
            Op::RestArgs => {
                let src = if is_resumable { "init" } else { "args" };
                emit_fallible(out, &format!("vm.aot_rest_args({src}, {b})"), Some(a), true);
            }
            Op::CallExport => {
                let _ = writeln!(out, "{ind}vm.aot_set_pc({});", pc + 1);
                let src = if is_resumable { "init" } else { "args" };
                emit_fallible(
                    out,
                    &format!("vm.aot_call_export(r{b}, {src}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::StrConcat => {
                emit_fallible(
                    out,
                    &format!("vm.aot_str_concat(r{b}, r{c}, host)"),
                    Some(a),
                    true,
                );
            }
            Op::StrLen => {
                emit_fallible(out, &format!("vm.aot_str_len(r{b})"), Some(a), false);
            }
            Op::StrCharCodeAt => {
                emit_fallible(
                    out,
                    &format!("vm.aot_str_char_code_at(r{b}, r{c})"),
                    Some(a),
                    false,
                );
            }
            Op::StrSlice => {
                emit_fallible(
                    out,
                    &format!("vm.aot_str_slice(r{b}, r{c}, r{d})"),
                    Some(a),
                    true,
                );
            }
            Op::IteratorStep => {
                let expr = format!("vm.aot_iterator_step(r{b}, r{c}, host)");
                let roots = live_regs_list(&live_out[pc], f.reg_count);
                if !roots.is_empty() {
                    let _ = writeln!(out, "{ind}let _rm = vm.aot_roots_len();");
                    let _ = write!(out, "{ind}vm.aot_roots_push(&[");
                    for (i, r) in roots.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        let _ = write!(out, "r{r}");
                    }
                    out.push_str("]);\n");
                    let _ = writeln!(out, "{ind}let _r = {expr};");
                    let _ = writeln!(out, "{ind}vm.aot_roots_truncate(_rm);");
                } else {
                    let _ = writeln!(out, "{ind}let _r = {expr};");
                }
                if let Some(h) = handler {
                    let _ = writeln!(out, "{ind}let (_iv, _in, _id) = match _r {{");
                    let _ = writeln!(out, "{ind}    Ok(t) => t,");
                    let _ = writeln!(out, "{ind}    Err(err) => {{");
                    let _ = writeln!(
                        out,
                        "{ind}        r{} = vm.aot_catch(err, {fi}, {pc}, {handlers_len})?;",
                        h.catch_reg
                    );
                    let _ = writeln!(out, "{ind}        bb = {}; continue;", h.handler_pc);
                    let _ = writeln!(out, "{ind}    }}");
                    let _ = writeln!(out, "{ind}}};");
                } else {
                    let _ = writeln!(out, "{ind}let (_iv, _in, _id) = _r?;");
                }
                let _ = writeln!(out, "{ind}r{a} = _iv; r{c} = _in; r{d} = _id;");
            }
            Op::NewClass => {
                emit_fallible(out, &format!("vm.aot_new_class(r{b}, r{c})"), Some(a), true);
            }
            Op::NewInstance => {
                emit_fallible(out, &format!("vm.aot_new_instance(r{b})"), Some(a), true);
            }
            Op::Constructor => {
                emit_fallible(out, &format!("vm.aot_constructor(r{b})"), Some(a), true);
            }
            Op::Getter => {
                emit_fallible(out, &format!("vm.aot_getter(r{b})"), Some(a), true);
            }
            Op::RegExpGlobal => {
                emit_fallible(out, "vm.aot_regexp_global()", Some(a), true);
            }
            Op::RegExpLiteral => {
                emit_fallible(
                    out,
                    &format!("vm.aot_regexp_literal({b}, {c})"),
                    Some(a),
                    true,
                );
            }
            Op::TypedGlobal => {
                emit_fallible(out, &format!("vm.aot_typed_global({b})"), Some(a), true);
            }
            Op::BigIntLiteral => {
                emit_fallible(out, &format!("vm.aot_bigint_literal({b})"), Some(a), true);
            }
            _ => {
                // Rare opcodes fallback cleanly through `aot_fallback_op`.
                let (reads, writes) = reg_io(inst);
                let mut max_r = 0u32;
                for &r in reads.iter().chain(&writes) {
                    max_r = max_r.max(r);
                }
                let mut regs_arr = String::from("&[");
                for r in 0..=max_r {
                    if r > 0 {
                        regs_arr.push(',');
                    }
                    if reads.contains(&r) {
                        let _ = write!(regs_arr, "r{r}");
                    } else {
                        regs_arr.push_str("V::UNDEFINED");
                    }
                }
                regs_arr.push(']');
                let dest = writes.first().copied();
                emit_fallible(
                    out,
                    &format!(
                        "vm.aot_fallback_op(Op::{:?}, [{a},{b},{c},{d},{e}], {regs_arr}, host)",
                        inst.op
                    ),
                    dest,
                    true,
                );
            }
        }

        // Update provenance AFTER instruction execution.
        let (_, writes) = reg_io(inst);
        for w in writes {
            invalidate(w, &mut core_reg, &mut global_reg, &mut checked_bindings);
        }
        if inst.op == Op::CoreGlobal {
            if let Some(Constant::String(s)) = art.constants.get(b as usize) {
                core_reg.insert(a, (b as usize, s.as_slice()));
            }
        }
    }

    // Fallthrough to next super-block if not already terminated.
    if !terminated {
        flush_fuel(out, &mut pending_fuel, 0);
        if in_match {
            let _ = writeln!(out, "{ind}bb = {end}; continue;");
        }
    }
}
