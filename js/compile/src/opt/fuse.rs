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
    let nb = cfg.ranges.len();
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
    let mut lchanged = true;
    while lchanged {
        lchanged = false;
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
                lchanged = true;
            }
        }
    }

    let is_live_out = |bi: usize, r: u32| -> bool {
        let r = r as usize;
        (live_out[bi][r / 64] & (1u64 << (r % 64))) != 0
    };

    let mut keep = vec![true; n];
    let mut changed = false;

    for (bi, &(start, end)) in cfg.ranges.iter().enumerate() {
        if end < start + 2 {
            continue;
        }
        // Pattern 1: `StrictEq t, a, b; Not t2, t; JumpIfFalse/True t2, target`
        if end >= start + 3 {
            let eq_pc = end - 3;
            let not_pc = end - 2;
            let br_pc = end - 1;
            let eq = f.code[eq_pc];
            let not = f.code[not_pc];
            let br = f.code[br_pc];
            if eq.op == Op::StrictEq
                && not.op == Op::Not
                && matches!(br.op, Op::JumpIfFalse | Op::JumpIfTrue)
                && not.args[1] == eq.args[0]
                && br.args[0] == not.args[0]
                && !is_live_out(bi, eq.args[0])
                && !is_live_out(bi, not.args[0])
            {
                let fused_op = if br.op == Op::JumpIfTrue {
                    Op::JumpIfNotStrictEq
                } else {
                    Op::JumpIfStrictEq
                };
                f.code[eq_pc] = Inst::new(fused_op, &[eq.args[1], eq.args[2], br.args[1]]);
                keep[not_pc] = false;
                keep[br_pc] = false;
                changed = true;
                continue;
            }
        }
        // Pattern 2: `StrictEq t, a, b; JumpIfFalse/True t, target`
        let eq_pc = end - 2;
        let br_pc = end - 1;
        let eq = f.code[eq_pc];
        let br = f.code[br_pc];
        if eq.op == Op::StrictEq
            && matches!(br.op, Op::JumpIfFalse | Op::JumpIfTrue)
            && br.args[0] == eq.args[0]
            && !is_live_out(bi, eq.args[0])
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
