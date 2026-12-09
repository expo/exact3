//! Pure `#![no_std]` plan bytecode instruction decoding (LLP 1230 D2).

use crate::bytes::Reader;
use crate::{Opcode, Operand};

/// One decoded bytecode instruction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Instruction {
    /// Its byte offset in the body.
    pub pc: usize,
    /// The opcode.
    pub op: Opcode,
    /// Integer operands in declared order.
    pub args: [u64; 3],
    /// The `f64` operand, if the opcode has one.
    pub number: f64,
}

/// Malformed bytecode encountered while decoding at `pc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError {
    /// Byte offset where decoding failed.
    pub pc: usize,
}

/// Decode the instruction at `r`.
#[inline]
pub fn decode(r: &mut Reader<'_>) -> Result<Instruction, DecodeError> {
    let pc = r.position();
    let malformed = |_| DecodeError { pc };
    let op = Opcode::from_wire(r.u8().map_err(malformed)?).ok_or(DecodeError { pc })?;
    let mut args = [0; 3];
    let mut number = 0.0;
    for (i, operand) in op.operands().iter().enumerate() {
        match operand {
            Operand::U8 | Operand::Enum(_) => args[i] = r.u8().map_err(malformed)? as u64,
            Operand::U16 => args[i] = r.u16().map_err(malformed)? as u64,
            Operand::U32 | Operand::Str | Operand::Idx(_) => {
                args[i] = r.u32().map_err(malformed)? as u64
            }
            Operand::F64 => number = r.f64().map_err(malformed)?,
        }
    }
    Ok(Instruction {
        pc,
        op,
        args,
        number,
    })
}

/// Every instruction of `code` in order, without following jumps; stops
/// after the first malformed one.
pub fn instructions(code: &[u8]) -> impl Iterator<Item = Result<Instruction, DecodeError>> + '_ {
    let mut r = Reader::new(code);
    let mut failed = false;
    core::iter::from_fn(move || {
        if failed || r.is_empty() {
            return None;
        }
        let next = decode(&mut r);
        failed = next.is_err();
        Some(next)
    })
}
