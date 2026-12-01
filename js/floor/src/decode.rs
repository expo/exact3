//! Decodes a function's bytes into instructions with five operands each.
use exact_js_vm_api::bytecode::{Function, Op, Operand, WIDE};

#[derive(Clone, Copy, Debug)]
pub struct Inst {
    pub op: Op,
    pub args: [u32; 5],
    /// Byte offset of the instruction in its function.
    pub at: u32,
}

pub fn decode(f: &Function) -> Vec<Inst> {
    let code = &f.code;
    let mut out = Vec::new();
    let mut i = 0;
    while i < code.len() {
        let at = i as u32;
        let wide = code[i] == WIDE;
        if wide {
            i += 1;
        }
        let op = Op::decode(code[i]).expect("opcode");
        i += 1;
        let mut args = [0u32; 5];
        for (n, _) in op.operands().iter().enumerate() {
            if wide {
                args[n] = u32::from_le_bytes(code[i..i + 4].try_into().unwrap());
                i += 4;
            } else {
                args[n] = code[i].into();
                i += 1;
            }
        }
        out.push(Inst { op, args, at });
    }
    out
}

/// Which operand of a branch is its target.
pub fn target_operand(op: Op) -> Option<usize> {
    op.operands()
        .iter()
        .position(|o| matches!(o, Operand::Target | Operand::Handler))
}
