//! A linked handler receives only the frame and its validated operand.
mod dispatch;
mod layout;
mod loader;
use crate::CoreFault;
use alloc::vec::Vec;
pub use dispatch::{arithmetic_opcode_table, text_opcode_table, VmFrame};
use dispatch::{opcode_operand, Operand};
pub use layout::{compile_layout_plan, LayoutDescriptor};
pub use loader::PlanLoader;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Text(&'a str),
    Int(i64),
}
pub struct MiniPlan<'a> {
    constants: Vec<Value<'a>>,
    nodes: &'a [u8],
    code: &'a [u8],
    pub(crate) layout: Vec<layout::NodeLayout>,
}
#[derive(Clone, Copy)]
pub struct VmBudget {
    pub steps: u32,
    pub depth: usize,
    pub stack: usize,
}
impl Default for VmBudget {
    fn default() -> Self {
        Self {
            steps: 100_000,
            depth: 64,
            stack: 1024,
        }
    }
}

pub type OpHandler = fn(&mut VmFrame<'_>, u32) -> Result<(), CoreFault>;
pub struct OpcodeTable(&'static [Option<OpHandler>]);
impl OpcodeTable {
    fn handler(&self, op: u8) -> Result<OpHandler, CoreFault> {
        self.0
            .get(usize::from(op))
            .copied()
            .flatten()
            .ok_or(CoreFault::UnsupportedOpcode)
    }
}

pub(crate) fn checked_divide(lhs: i64, rhs: i64) -> Result<i64, CoreFault> {
    if rhs == 0 {
        return Err(CoreFault::DivByZero);
    }
    lhs.checked_div(rhs).ok_or(CoreFault::IntegerOverflow)
}
