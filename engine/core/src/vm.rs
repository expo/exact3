//! A linked handler receives only the frame and its validated operand.
pub mod action;
pub mod decimal;
mod dispatch;
mod layout;
mod loader;
use crate::CoreFault;
use alloc::vec::Vec;
pub use dispatch::{arithmetic_opcode_table, text_opcode_table, VmFrame};
use dispatch::{opcode_operand, Operand};
pub use layout::{compile_layout_plan, compile_text_layout, LayoutDescriptor, LayoutProgram};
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
impl VmBudget {
    /// Each static mount consumes a constant and a node instruction and claims a slot.
    pub fn mount_limit(self) -> usize {
        (self.steps as usize / 2).min(crate::slot::SLOT_LIMIT as usize)
    }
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

use alloc::{collections::BTreeMap, string::String};
pub type Counts = BTreeMap<String, usize>;

#[derive(Debug, Default)]
pub struct Admission {
    pub used: Counts,
    pub missing: Counts,
}

impl Admission {
    pub fn require_supported(&self) -> Result<(), String> {
        if self.missing.is_empty() {
            Ok(())
        } else {
            Err(alloc::format!(
                "implement missing format-6 constructs: {:?}",
                self.missing
            ))
        }
    }

    pub fn count(&mut self, key: String, count: usize, supported: bool) {
        if count > 0 {
            if !supported {
                *self.missing.entry(key.clone()).or_default() += count;
            }
            *self.used.entry(key).or_default() += count;
        }
    }
}
