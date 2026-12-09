//! Evaluate a length only after proving that every input is fixed at build time.
use crate::{bindings::fixed_slot, plan::Plan};
use exact_plan::{Code, Opcode, Stdlib, Value};
use exact_runner::vm::{self, Env, Strings};
use std::collections::HashSet;

pub(super) fn evaluate(plan: &Plan, code: Code) -> Option<Value> {
    Constants {
        plan,
        strings: Strings::new(plan),
        slots: vec![Value::Unit; plan.slots.len()],
        derives: vec![None; plan.derives.len()],
        evaluating: HashSet::new(),
    }
    .value(code)
}

struct Constants<'a> {
    plan: &'a Plan<'a>,
    strings: Strings,
    slots: Vec<Value>,
    derives: Vec<Option<Value>>,
    evaluating: HashSet<Code>,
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
        let env = Env {
            demand: None,
            plan,
            strings: &self.strings,
            router: None,
            lists: None,
            format: None,
            geometry: None,
            slots: &self.slots,
            derives: &self.derives,
            resources: (&[][..]).into(),
            params: &[],
            frames: &[],
            now_ms: 0.,
            pending_resources: (&[][..]).into(),
            current_resources: (&[][..]).into(),
            failed_resources: (&[][..]).into(),
            failed_why: (&[][..]).into(),
            pending_mutations: &[],
            failed_mutations: &[],
            store_dependent_derives: &[],
            store_dependent_resources: (&[][..]).into(),
        };
        vm::eval(plan.code(code), &env, &[])
            .ok()
            .map(|out| out.value)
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
