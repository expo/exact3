//! Pass 6: Constant propagation (including immutable module constants), constant key
//! folding (`GetElem`/`SetElem` -> `GetProp`/`SetProp`, `\0propertyKey` folding),
//! constant string joins, and constant expression/branch folding.
use super::direct_calls::{ConstVal, KnownVal, ProgramFacts};
use super::ir::{compact_code, Cfg, Inst, OptFunc, OptProgram};
use exact_js_vm_api::bytecode::{Constant, Op};

pub fn run(prog: &mut OptProgram) {
    let facts = ProgramFacts::analyze(prog);
    let nfuncs = prog.functions.len();
    for fi in 0..nfuncs {
        if prog.functions[fi].name == "__init__" {
            continue;
        }
        fold_in_function(prog, fi, &facts);
    }
}

fn is_array_index_bytes(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > 10 {
        return false;
    }
    if bytes.len() > 1 && bytes[0] == b'0' {
        return false;
    }
    if !bytes.iter().all(u8::is_ascii_digit) {
        return false;
    }
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .is_some()
}

fn const_to_string(prog: &OptProgram, c: ConstVal) -> Option<Vec<u8>> {
    match c {
        ConstVal::Str(ci) => {
            let b = prog.string_const(ci)?;
            // Only fold valid UTF-8 strings so byte concatenation never forms a noncanonical
            // WTF-8 surrogate pair.
            std::str::from_utf8(b).ok()?;
            Some(b.to_vec())
        }
        ConstVal::Int(i) => Some(i.to_string().into_bytes()),
        ConstVal::NumBits(bits) => {
            let n = f64::from_bits(bits);
            if n.is_finite() && (n as i64) as f64 == n && !(n == 0.0 && n.is_sign_negative()) {
                Some((n as i64).to_string().into_bytes())
            } else {
                None
            }
        }
        ConstVal::Bool(b) => Some(if b {
            b"true".to_vec()
        } else {
            b"false".to_vec()
        }),
        ConstVal::Null => Some(b"null".to_vec()),
        ConstVal::Undef => Some(b"undefined".to_vec()),
    }
}

fn const_to_f64(c: ConstVal) -> Option<f64> {
    match c {
        ConstVal::Int(i) => Some(f64::from(i)),
        ConstVal::NumBits(bits) => Some(f64::from_bits(bits)),
        _ => None,
    }
}

fn const_truthy(prog: &OptProgram, c: ConstVal) -> Option<bool> {
    match c {
        ConstVal::Bool(b) => Some(b),
        ConstVal::Int(i) => Some(i != 0),
        ConstVal::NumBits(bits) => {
            let n = f64::from_bits(bits);
            Some(n != 0.0 && !n.is_nan())
        }
        ConstVal::Str(ci) => prog.string_const(ci).map(|b| !b.is_empty()),
        ConstVal::Null | ConstVal::Undef => Some(false),
    }
}

fn emit_const(prog: &mut OptProgram, dst: u32, c: ConstVal) -> Inst {
    match c {
        ConstVal::Int(i) => Inst::new(Op::LoadInt, &[dst, i as u32]),
        ConstVal::NumBits(bits) => {
            let n = f64::from_bits(bits);
            if (n as i32) as f64 == n && !(n == 0.0 && n.is_sign_negative()) {
                Inst::new(Op::LoadInt, &[dst, (n as i32) as u32])
            } else {
                let ci = prog.intern_number(n);
                Inst::new(Op::LoadConst, &[dst, ci])
            }
        }
        ConstVal::Str(ci) => Inst::new(Op::LoadConst, &[dst, ci]),
        ConstVal::Bool(b) => Inst::new(Op::LoadBool, &[dst, u32::from(b)]),
        ConstVal::Null => Inst::new(Op::LoadNull, &[dst]),
        ConstVal::Undef => Inst::new(Op::LoadUndef, &[dst]),
    }
}

fn fold_in_function(prog: &mut OptProgram, fi: usize, facts: &ProgramFacts) {
    let is_init = facts.init_funcs.contains(&fi);
    let nregs = prog.functions[fi].reg_count as usize;
    let code_len = prog.functions[fi].code.len();
    let cfg = Cfg::build(&prog.functions[fi]);

    let mut def_count = vec![0u32; nregs];
    for inst in &prog.functions[fi].code {
        inst.for_each_def(|d| {
            if (d as usize) < nregs {
                def_count[d as usize] += 1;
            }
        });
    }

    let mut keep = vec![true; code_len];
    let mut changed = false;
    let mut single_def_vals = vec![KnownVal::Unknown; nregs];

    for &(start, end) in &cfg.ranges {
        let mut vals = single_def_vals.clone();
        let mut is_prop_key_helper = vec![false; nregs];

        for pc in start..end {
            let inst = prog.functions[fi].code[pc];
            let mut new_inst: Option<Inst> = None;
            let mut out_val = KnownVal::Conflict;

            match inst.op {
                Op::LoadInt => {
                    out_val = KnownVal::Const(ConstVal::Int(inst.args[1] as i32));
                }
                Op::LoadBool => {
                    out_val = KnownVal::Const(ConstVal::Bool(inst.args[1] != 0));
                }
                Op::LoadNull => {
                    out_val = KnownVal::Const(ConstVal::Null);
                }
                Op::LoadUndef => {
                    out_val = KnownVal::Const(ConstVal::Undef);
                }
                Op::LoadConst => {
                    out_val = match prog.constants.get(inst.args[1] as usize) {
                        Some(Constant::String(_)) => KnownVal::Const(ConstVal::Str(inst.args[1])),
                        Some(Constant::Number(n)) => {
                            KnownVal::Const(ConstVal::NumBits(n.to_bits()))
                        }
                        None => KnownVal::Conflict,
                    };
                }
                Op::RegistrySymbol => {
                    out_val = KnownVal::SymbolVal;
                }
                Op::LoadGlobal => {
                    let g = inst.args[1] as usize;
                    if g >= 5
                        && g < facts.global_val.len()
                        && !is_init
                        && facts.global_guaranteed_init[g]
                    {
                        out_val = facts.global_val[g];
                        // Only materialize cheap scalar constants; keep LoadGlobal for strings
                        // so they stay a single-word handle load in Word::step without constant
                        // string table lookups or turn-string fuel charges.
                        if let KnownVal::Const(cv) = out_val {
                            if !matches!(cv, ConstVal::Str(_)) && !facts.global_has_sentinel[g] {
                                new_inst = Some(emit_const(prog, inst.args[0], cv));
                            }
                        }
                    }
                }
                Op::LoadUpvalue => {
                    out_val = facts
                        .upvalue_val
                        .get(fi)
                        .and_then(|v| v.get(inst.args[1] as usize))
                        .copied()
                        .unwrap_or(KnownVal::Conflict);
                    if let KnownVal::Const(cv) = out_val {
                        if !matches!(cv, ConstVal::Str(_)) {
                            new_inst = Some(emit_const(prog, inst.args[0], cv));
                        }
                    }
                }
                Op::Move => {
                    out_val = vals
                        .get(inst.args[1] as usize)
                        .copied()
                        .unwrap_or(KnownVal::Conflict);
                }
                Op::GetElem => {
                    if let Some(KnownVal::Const(ConstVal::Str(kci))) =
                        vals.get(inst.args[2] as usize).copied()
                    {
                        if let Some(bytes) = prog.string_const(kci) {
                            if !is_array_index_bytes(bytes) {
                                new_inst = Some(Inst::new(
                                    Op::GetProp,
                                    &[inst.args[0], inst.args[1], kci, 0],
                                ));
                            }
                        }
                    }
                }
                Op::SetElem => {
                    if let Some(KnownVal::Const(ConstVal::Str(kci))) =
                        vals.get(inst.args[1] as usize).copied()
                    {
                        if let Some(bytes) = prog.string_const(kci) {
                            if !is_array_index_bytes(bytes) {
                                new_inst = Some(Inst::new(
                                    Op::SetProp,
                                    &[inst.args[0], kci, inst.args[2], 0],
                                ));
                            }
                        }
                    }
                }
                Op::DeleteElem => {
                    if let Some(KnownVal::Const(ConstVal::Str(kci))) =
                        vals.get(inst.args[2] as usize).copied()
                    {
                        if let Some(bytes) = prog.string_const(kci) {
                            if !is_array_index_bytes(bytes) {
                                new_inst = Some(Inst::new(
                                    Op::DeleteProp,
                                    &[inst.args[0], inst.args[1], kci],
                                ));
                            }
                        }
                    }
                }
                Op::Call
                    if inst.args[3] == 1
                        && is_prop_key_helper
                            .get(inst.args[1] as usize)
                            .copied()
                            .unwrap_or(false) =>
                {
                    let arg_r = inst.args[2];
                    let arg_v = vals
                        .get(arg_r as usize)
                        .copied()
                        .unwrap_or(KnownVal::Conflict);
                    if matches!(
                        arg_v,
                        KnownVal::Const(ConstVal::Str(_)) | KnownVal::SymbolVal
                    ) {
                        new_inst = Some(Inst::new(Op::Move, &[inst.args[0], arg_r]));
                        out_val = arg_v;
                    }
                }
                Op::StrConcat => {
                    if let (Some(KnownVal::Const(a)), Some(KnownVal::Const(b))) = (
                        vals.get(inst.args[1] as usize).copied(),
                        vals.get(inst.args[2] as usize).copied(),
                    ) {
                        if let (Some(mut sa), Some(sb)) =
                            (const_to_string(prog, a), const_to_string(prog, b))
                        {
                            if sa.len() + sb.len() <= 4096 {
                                sa.extend_from_slice(&sb);
                                let ci = prog.intern_string(&sa);
                                new_inst = Some(Inst::new(Op::LoadConst, &[inst.args[0], ci]));
                                out_val = KnownVal::Const(ConstVal::Str(ci));
                            }
                        }
                    }
                }
                Op::Add => {
                    if let (Some(KnownVal::Const(a)), Some(KnownVal::Const(b))) = (
                        vals.get(inst.args[1] as usize).copied(),
                        vals.get(inst.args[2] as usize).copied(),
                    ) {
                        if matches!(a, ConstVal::Str(_)) || matches!(b, ConstVal::Str(_)) {
                            if let (Some(mut sa), Some(sb)) =
                                (const_to_string(prog, a), const_to_string(prog, b))
                            {
                                if sa.len() + sb.len() <= 4096 {
                                    sa.extend_from_slice(&sb);
                                    let ci = prog.intern_string(&sa);
                                    new_inst = Some(Inst::new(Op::LoadConst, &[inst.args[0], ci]));
                                    out_val = KnownVal::Const(ConstVal::Str(ci));
                                }
                            }
                        } else if let (Some(x), Some(y)) = (const_to_f64(a), const_to_f64(b)) {
                            let res = ConstVal::NumBits((x + y).to_bits());
                            new_inst = Some(emit_const(prog, inst.args[0], res));
                            out_val = KnownVal::Const(res);
                        }
                    }
                }
                Op::Sub | Op::Mul | Op::Div | Op::Mod => {
                    if let (Some(KnownVal::Const(a)), Some(KnownVal::Const(b))) = (
                        vals.get(inst.args[1] as usize).copied(),
                        vals.get(inst.args[2] as usize).copied(),
                    ) {
                        if let (Some(x), Some(y)) = (const_to_f64(a), const_to_f64(b)) {
                            let r = match inst.op {
                                Op::Sub => x - y,
                                Op::Mul => x * y,
                                Op::Div => x / y,
                                Op::Mod => x % y,
                                _ => unreachable!(),
                            };
                            let res = ConstVal::NumBits(r.to_bits());
                            new_inst = Some(emit_const(prog, inst.args[0], res));
                            out_val = KnownVal::Const(res);
                        }
                    }
                }
                Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                    if let (Some(KnownVal::Const(a)), Some(KnownVal::Const(b))) = (
                        vals.get(inst.args[1] as usize).copied(),
                        vals.get(inst.args[2] as usize).copied(),
                    ) {
                        if let (Some(x), Some(y)) = (const_to_f64(a), const_to_f64(b)) {
                            let r = match inst.op {
                                Op::Lt => x < y,
                                Op::Le => x <= y,
                                Op::Gt => x > y,
                                Op::Ge => x >= y,
                                _ => unreachable!(),
                            };
                            let res = ConstVal::Bool(r);
                            new_inst = Some(Inst::new(Op::LoadBool, &[inst.args[0], u32::from(r)]));
                            out_val = KnownVal::Const(res);
                        }
                    }
                }
                Op::StrictEq => {
                    if let (Some(KnownVal::Const(a)), Some(KnownVal::Const(b))) = (
                        vals.get(inst.args[1] as usize).copied(),
                        vals.get(inst.args[2] as usize).copied(),
                    ) {
                        if let Some(eq) = const_strict_eq(prog, a, b) {
                            new_inst =
                                Some(Inst::new(Op::LoadBool, &[inst.args[0], u32::from(eq)]));
                            out_val = KnownVal::Const(ConstVal::Bool(eq));
                        }
                    }
                }
                Op::Not => {
                    if let Some(KnownVal::Const(a)) = vals.get(inst.args[1] as usize).copied() {
                        if let Some(t) = const_truthy(prog, a) {
                            new_inst =
                                Some(Inst::new(Op::LoadBool, &[inst.args[0], u32::from(!t)]));
                            out_val = KnownVal::Const(ConstVal::Bool(!t));
                        }
                    }
                }
                Op::JumpIfFalse | Op::JumpIfTrue => {
                    if let Some(KnownVal::Const(a)) = vals.get(inst.args[0] as usize).copied() {
                        if let Some(t) = const_truthy(prog, a) {
                            let taken = t == (inst.op == Op::JumpIfTrue);
                            if taken {
                                new_inst = Some(Inst::new(Op::Jump, &[inst.args[1]]));
                            } else {
                                keep[pc] = false;
                                changed = true;
                            }
                        }
                    }
                }
                Op::JumpIfStrictEq | Op::JumpIfNotStrictEq => {
                    if let (Some(KnownVal::Const(a)), Some(KnownVal::Const(b))) = (
                        vals.get(inst.args[0] as usize).copied(),
                        vals.get(inst.args[1] as usize).copied(),
                    ) {
                        if let Some(eq) = const_strict_eq(prog, a, b) {
                            let taken = eq == (inst.op == Op::JumpIfStrictEq);
                            if taken {
                                new_inst = Some(Inst::new(Op::Jump, &[inst.args[2]]));
                            } else {
                                keep[pc] = false;
                                changed = true;
                            }
                        }
                    }
                }
                _ => {}
            }

            if let Some(ni) = new_inst {
                prog.functions[fi].code[pc] = ni;
                changed = true;
            }

            if inst.op == Op::CoreGlobal {
                let d = inst.args[0] as usize;
                if d < nregs {
                    is_prop_key_helper[d] =
                        prog.string_const(inst.args[1]) == Some(b"\0propertyKey");
                }
            } else if inst.op == Op::Move {
                let (d, s) = (inst.args[0] as usize, inst.args[1] as usize);
                if d < nregs && s < nregs {
                    is_prop_key_helper[d] = is_prop_key_helper[s];
                }
            } else {
                inst.for_each_def(|d| {
                    if (d as usize) < nregs {
                        is_prop_key_helper[d as usize] = false;
                    }
                });
            }

            inst.for_each_def(|d| {
                let d = d as usize;
                if d < nregs {
                    vals[d] = out_val;
                    if def_count[d] == 1 {
                        single_def_vals[d] = out_val;
                    }
                }
            });
        }
    }

    if changed {
        let f: &mut OptFunc = &mut prog.functions[fi];
        compact_code(f, &keep);
    }
}

fn const_strict_eq(prog: &OptProgram, a: ConstVal, b: ConstVal) -> Option<bool> {
    if let (Some(x), Some(y)) = (const_to_f64(a), const_to_f64(b)) {
        return Some(x == y);
    }
    match (a, b) {
        (ConstVal::Bool(x), ConstVal::Bool(y)) => Some(x == y),
        (ConstVal::Str(x), ConstVal::Str(y)) => {
            Some(prog.string_const(x)? == prog.string_const(y)?)
        }
        (ConstVal::Null, ConstVal::Null) | (ConstVal::Undef, ConstVal::Undef) => Some(true),
        _ => Some(false),
    }
}
