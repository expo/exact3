//! Opcode operands decoded once for an immutable plan. Positions and jumps
//! remain byte offsets; a fetch outside a kept instruction uses the decoder.
use super::{
    decode,
    decoded::{CODE, KEPT},
    Instruction,
};
use exact_plan::{bytes::Reader, Plan};

#[derive(Default)]
pub struct Constants {
    at: Box<[u16]>,
    list: Vec<(Instruction, usize)>,
}

impl Constants {
    pub fn new(plan: &Plan) -> Self {
        let code = &plan.code;
        if code.len() > CODE {
            return Self::default();
        }
        let mut pool = Self {
            at: vec![0; code.len()].into_boxed_slice(),
            list: Vec::new(),
        };
        let mut cursor = Reader::new(code);
        while !cursor.is_empty() && pool.list.len() < KEPT {
            let pos = cursor.position();
            match decode(&mut cursor) {
                Ok(ins) => {
                    pool.list.push((ins, cursor.position() - pos));
                    pool.at[pos] = pool.list.len() as u16;
                }
                Err(_) => {
                    // Unreachable bytes must not refuse another body. A fetch
                    // that reaches them still decodes and traps at its own pc.
                    cursor = Reader::new(code);
                    let _ = cursor.bytes(pos + 1);
                }
            }
        }
        pool
    }

    pub(super) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub(super) fn get(&self, base: usize, pos: usize, len: usize) -> Option<(Instruction, usize)> {
        let index = self.at.get(base.checked_add(pos)?)?.checked_sub(1)?;
        let (mut ins, width) = *self.list.get(index as usize)?;
        let next = pos.checked_add(width)?;
        if next > len {
            return None;
        }
        ins.pc = pos;
        Some((ins, next))
    }
}
