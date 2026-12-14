//! Evaluate a binding only after proving that every input is fixed at build time.
use crate::{bindings::fixed_slot, plan::Plan};
use exact_core_eval::{lower, run, Scope, Step, Trap};
use exact_plan::{Code, Opcode, SlotsId, Stdlib, Value};
use std::collections::HashSet;

pub(super) fn evaluate(plan: &Plan, code: Code) -> Option<Value> {
    Constants {
        plan,
        slots: vec![Value::Unit; plan.slots.len()],
        derives: vec![None; plan.derives.len()],
        evaluating: HashSet::new(),
    }
    .value(code)
}

struct Constants<'a> {
    plan: &'a Plan<'a>,
    slots: Vec<Value>,
    derives: Vec<Option<Value>>,
    evaluating: HashSet<Code>,
}

struct ConstantScope<'a> {
    slots: &'a [Value],
    derives: &'a [Option<Value>],
}

impl Scope for ConstantScope<'_> {
    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        self.slots
            .get(slot.0 as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        self.derives
            .get(index as usize)
            .and_then(|v| v.clone())
            .ok_or(Trap::Malformed { pc })
    }

    fn executable(&self, _id: u32) -> Option<std::rc::Rc<[Step]>> {
        None
    }

    fn cut(&self, _region: Option<u32>) -> Option<u16> {
        Some(0)
    }
}

impl Constants<'_> {
    fn value(&mut self, code: Code) -> Option<Value> {
        if self.evaluating.len() >= 64 || !self.evaluating.insert(code) {
            return None;
        }
        let plan = self.plan;
        for instruction in exact_plan::bytecode::instructions(plan.code(code)) {
            use Opcode::*;
            let instruction = instruction.ok()?;
            let id = instruction.args[0] as usize;
            match instruction.op {
                LoadSlot if fixed_slot(plan, id as u32) => {
                    if matches!(self.slots[id], Value::Unit) {
                        self.slots[id] = self.value(plan.slots[id].init)?;
                    }
                }
                LoadDerive if plan.derives[id].owner.is_none() => {
                    if self.derives[id].is_none() {
                        self.derives[id] = Option::Some(self.value(plan.derives[id].body)?);
                    }
                }
                Number | Bool | Str | None | Some | Unit | Field | Record | List | Add | Concat
                | Sub | Mul | Div | Rem | Neg | Eq | Ne | Lt | Le | Gt | Ge | Not | Jump
                | JumpIfFalse | JumpIfNone | Unwrap | Pop | BindLocal | DropLocal | LoadLocal
                | Return | Map | Filter => {}
                Call if Stdlib::from_wire(id as u8).is_some_and(pure) => {}
                _ => return Option::None,
            }
        }
        self.evaluating.remove(&code);
        let steps = lower(plan.code(code)).ok()?;
        let mut scope = ConstantScope {
            slots: &self.slots,
            derives: &self.derives,
        };
        run(&steps, plan, &mut scope).ok()
    }
}

fn pure(f: Stdlib) -> bool {
    use Stdlib::*;
    matches!(
        f,
        Length
            | IsEmpty
            | ToString
            | Floor
            | Ceil
            | Round
            | Max
            | Min
            | Includes
            | IndexOf
            | StartsWith
            | EndsWith
            | Trim
            | ToLowerCase
            | ToUpperCase
            | EncodeURIComponent
            | Join
            | Concat
            | Flat
            | Sum
            | First
            | At
            | ReplaceAll
            | EscapeHtml
            | Split
            | Slice
            | ParseNumber
            | ToFixed
            | Range
            | SortBy
            | Sin
            | Cos
    )
}
