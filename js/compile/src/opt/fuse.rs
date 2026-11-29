//! Pass 7: Fuses the hottest executed instruction pairs into single Schedule 8 instructions:
//! - `TypeOf` + `LoadConst(type_str)` + `StrictEq`/`Eq` -> `TypeOfIs`
//! - `StrictEq` + `JumpIfFalse`/`JumpIfTrue` -> `JumpIfNotStrictEq`/`JumpIfStrictEq`
use super::ir::{compact_code, Cfg, Inst, OptFunc, OptProgram};
use exact_js_vm_api::bytecode::Op;

pub fn run(prog: &mut OptProgram) {
    for fi in 0..prog.functions.len() {
        if prog.functions[fi].name == "__init__" {
            continue;
        }
        fuse_typeof_is(prog, fi);
        fuse_strict_eq_jump(&mut prog.functions[fi]);
    }
}

fn typeof_tag(bytes: &[u8]) -> Option<u32> {
    match bytes {
        b"undefined" => Some(0),
        b"boolean" => Some(1),
        b"number" => Some(2),
        b"string" => Some(3),
        b"symbol" => Some(4),
        b"bigint" => Some(5),
        b"function" => Some(6),
        b"object" => Some(7),
        _ => None,
    }
}

fn fuse_typeof_is(prog: &mut OptProgram, fi: usize) {
    let cfg = Cfg::build(&prog.functions[fi]);
    let nregs = prog.functions[fi].reg_count as usize;

    for &(start, end) in &cfg.ranges {
        // Maps reg -> `Some(src_reg)` if `reg` holds `TypeOf(src_reg)` and `src_reg` is unmodified.
        let mut typeof_of: Vec<Option<u32>> = vec![None; nregs];
        // Maps reg -> `Some(const_idx)` if `reg` holds a constant string.
        let mut str_const: Vec<Option<u32>> = vec![None; nregs];

        for pc in start..end {
            let inst = prog.functions[fi].code[pc];
            let mut replacement: Option<Inst> = None;

            if matches!(inst.op, Op::StrictEq | Op::Eq) {
                let dst = inst.args[0];
                let lhs = inst.args[1] as usize;
                let rhs = inst.args[2] as usize;
                let matched = match (
                    typeof_of.get(lhs).copied().flatten(),
                    str_const.get(rhs).copied().flatten(),
                ) {
                    (Some(src), Some(ci)) => Some((src, ci)),
                    _ => match (
                        typeof_of.get(rhs).copied().flatten(),
                        str_const.get(lhs).copied().flatten(),
                    ) {
                        (Some(src), Some(ci)) => Some((src, ci)),
                        _ => None,
                    },
                };
                if let Some((src, ci)) = matched {
                    if let Some(bytes) = prog.string_const(ci) {
                        replacement = Some(match typeof_tag(bytes) {
                            Some(tag) => Inst::new(Op::TypeOfIs, &[dst, src, tag]),
                            None => Inst::new(Op::LoadBool, &[dst, 0]),
                        });
                    }
                }
            }

            if let Some(rep) = replacement {
                prog.functions[fi].code[pc] = rep;
            }

            let cur = prog.functions[fi].code[pc];
            // Invalidate any cached `typeof_of` whose source register is overwritten.
            cur.for_each_def(|d| {
                for slot in &mut typeof_of {
                    if *slot == Some(d) {
                        *slot = None;
                    }
                }
            });
            match cur.op {
                Op::TypeOf => {
                    let d = cur.args[0] as usize;
                    if d < nregs {
                        // If TypeOf overwrote its own source register in-place, the original
                        // value is no longer in `cur.args[1]`.
                        typeof_of[d] = (cur.args[0] != cur.args[1]).then_some(cur.args[1]);
                        str_const[d] = None;
                    }
                }
                Op::LoadConst => {
                    let d = cur.args[0] as usize;
                    if d < nregs {
                        typeof_of[d] = None;
                        str_const[d] = prog
                            .string_const(cur.args[1])
                            .is_some()
                            .then_some(cur.args[1]);
                    }
                }
                Op::Move => {
                    let (d, s) = (cur.args[0] as usize, cur.args[1] as usize);
                    if d < nregs && s < nregs {
                        typeof_of[d] = typeof_of[s];
                        str_const[d] = str_const[s];
                    }
                }
                _ => {
                    cur.for_each_def(|d| {
                        let d = d as usize;
                        if d < nregs {
                            typeof_of[d] = None;
                            str_const[d] = None;
                        }
                    });
                }
            }
        }
    }
}

fn fuse_strict_eq_jump(f: &mut OptFunc) {
    let n = f.code.len();
    if n < 2 {
        return;
    }
    let nregs = f.reg_count as usize;
    let cfg = Cfg::build(f);

    let mut use_count = vec![0u32; nregs];
    for inst in &f.code {
        inst.for_each_use(|r| {
            if (r as usize) < nregs {
                use_count[r as usize] += 1;
            }
        });
    }

    let mut keep = vec![true; n];
    let mut changed = false;

    for &(start, end) in &cfg.ranges {
        if end < start + 2 {
            continue;
        }
        let eq_pc = end - 2;
        let br_pc = end - 1;
        let eq = f.code[eq_pc];
        let br = f.code[br_pc];
        if eq.op == Op::StrictEq
            && matches!(br.op, Op::JumpIfFalse | Op::JumpIfTrue)
            && br.args[0] == eq.args[0]
            && use_count[eq.args[0] as usize] == 1
        {
            let fused_op = if br.op == Op::JumpIfTrue {
                Op::JumpIfStrictEq
            } else {
                Op::JumpIfNotStrictEq
            };
            f.code[eq_pc] = Inst::new(fused_op, &[eq.args[1], eq.args[2], br.args[1]]);
            keep[br_pc] = false;
            changed = true;
        }
    }

    if changed {
        compact_code(f, &keep);
    }
}
