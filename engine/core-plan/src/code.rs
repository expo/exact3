#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use exact_plan::{bytes::Reader, Opcode, Stdlib, StrId};

pub(crate) struct Instruction {
    pub op: Opcode,
    pub operand: u64,
    pub third: u64,
    pub string: Option<StrId>,
    pub function: Option<Stdlib>,
}
#[derive(Default)]
pub(crate) struct Scan {
    #[cfg(test)]
    pub instructions: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Value {
    Bool(bool),
    Number(f64),
    Str(StrId),
}

#[derive(Debug)]
pub(crate) enum ExpressionError {
    Opcode(Opcode),
    Shape,
}

impl Scan {
    pub fn walk(&mut self, bytes: &[u8], mut f: impl FnMut(Instruction)) {
        // Called only on a row range accepted by Plan::validate.
        let mut r = Reader::new(bytes);
        while !r.is_empty() {
            let (op, args) = exact_core_eval::instruction(&mut r).expect("validated instruction");
            let i = Instruction {
                op,
                operand: args[0],
                third: args[2],
                string: op
                    .operands()
                    .iter()
                    .position(|o| matches!(o, exact_plan::Operand::Str))
                    .map(|at| StrId(args[at] as u32)),
                function: (op == Opcode::Call).then(|| Stdlib::from_wire(args[0] as u8).unwrap()),
            };
            #[cfg(test)]
            {
                self.instructions += 1;
            }
            f(i);
        }
    }

    pub fn literal(&mut self, bytes: &[u8]) -> Result<Value, ExpressionError> {
        let (mut count, mut value, mut returned) = (0, None, false);
        let mut error = ExpressionError::Shape;
        self.walk(bytes, |i| {
            count += 1;
            returned = i.op == Opcode::Return;
            match i.op {
                Opcode::Bool => value = Some(Value::Bool(i.operand != 0)),
                Opcode::Str => value = i.string.map(Value::Str),
                Opcode::Number => value = Some(Value::Number(f64::from_bits(i.operand))),
                Opcode::Return => {}
                op => error = ExpressionError::Opcode(op),
            }
        });
        value.filter(|_| count == 2 && returned).ok_or(error)
    }
}

/// Rank settled roots once. A successor only enters the queue after every
/// referenced derive has had a chance to propagate its changed value. The same
/// scan identifies families whose join can wait for a derive or resource.
pub(super) fn derive_order<const DATA: bool>(
    p: &exact_plan::Plan,
    track_joins: bool,
) -> Result<(Vec<usize>, Vec<usize>), &'static str> {
    let n = p.derives.len();
    let resources = if DATA { p.resources.len() } else { 0 };
    let mut order = exact_core::demand::bindings::DependencyOrder::new(n + resources);
    let mut dependencies = |i, body| {
        let mut reads_producer = false;
        Scan::default().walk(p.code(body), |s| {
            let source = match s.op {
                Opcode::LoadDerive => s.operand as usize,
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                    if DATA =>
                {
                    n + s.operand as usize
                }
                _ => return,
            };
            order.reads(i, source);
            reads_producer = true;
        });
        reads_producer
    };
    for (i, row) in p.derives.iter().enumerate() {
        dependencies(i, row.body);
    }
    let mut dependent_joins = Vec::new();
    if DATA {
        for (i, row) in p.resources.iter().enumerate() {
            for id in row.gate.iter().chain(row.args.iter()) {
                dependencies(n + i, p.arg(id).expr);
            }
            let mut dependent = false;
            for id in row.each.iter() {
                dependent |= dependencies(n + i, p.arg(id).expr);
            }
            if track_joins && dependent {
                dependent_joins.push(i);
            }
        }
    }
    Ok((order.finish().ok_or("derives.cycle")?, dependent_joins))
}

mod domain {
    use super::Scan;
    use crate::direct;
    #[cfg(exact_core_no_std)]
    #[allow(unused_imports)]
    use crate::vocab::no_std_prelude::*;
    use exact_plan::{BindingsRow, Opcode, Plan, SlotsId, Value};
    fn literal(p: &Plan, op: Opcode, arg: u64) -> Option<Value> {
        match op {
            Opcode::Number => Some(Value::Number(f64::from_bits(arg))),
            Opcode::Str => Some(Value::str(p.str(exact_plan::StrId(arg as u32)))),
            _ => None,
        }
    }

    pub(super) fn values<const SELECT: u16>(
        p: &Plan,
        b: &BindingsRow,
        allow_identical_arms: bool,
        mut add: impl FnMut(Value) -> Option<()>,
    ) -> Option<()> {
        let Some(slot) = direct(p.code(b.expr), Opcode::LoadSlot).map(SlotsId) else {
            let mut r = exact_plan::bytes::Reader::new(p.code(b.expr));
            let mut steps = Vec::new();
            while !r.is_empty() {
                let pc = r.position() as u64;
                let (op, args) = exact_core_eval::instruction(&mut r).ok()?;
                steps.push((pc, op, args[0]));
            }
            let row = b;
            let Some(&(ret, Opcode::Return, _)) = steps.last() else {
                return None;
            };
            let mut rest = &steps[..steps.len() - 1];
            let mut lits = Vec::new();
            let mut used_guard_call = false;
            loop {
                let Some(j) = rest
                    .iter()
                    .position(|&(_, op, _)| op == Opcode::JumpIfFalse)
                else {
                    if lits.is_empty() {
                        return None;
                    }
                    let &[(_, b, y)] = rest else {
                        return None;
                    };
                    lits.push(literal(p, b, y)?);
                    break;
                };
                let guard = &rest[..j];
                let (_, _, other) = rest[j];
                if guard.is_empty()
                    || !guard.iter().all(|&(_, op, x)| {
                        if matches!(
                            op,
                            Opcode::LoadSlot
                                | Opcode::LoadDerive
                                | Opcode::LoadResource
                                | Opcode::PendingResource
                                | Opcode::FailedResource
                                | Opcode::PendingMutation
                                | Opcode::FailedMutation
                                | Opcode::LoadItem
                                | Opcode::LoadIndex
                                | Opcode::Field
                                | Opcode::Str
                                | Opcode::Number
                                | Opcode::Bool
                                | Opcode::Eq
                                | Opcode::Ne
                                | Opcode::Lt
                                | Opcode::Le
                                | Opcode::Gt
                                | Opcode::Ge
                                | Opcode::Not
                        ) {
                            true
                        } else if const { SELECT & crate::GUARD_CALLS != 0 }
                            && super::guard_call(row, op, x)
                        {
                            used_guard_call = true;
                            true
                        } else {
                            false
                        }
                    })
                {
                    return None;
                }
                if let [(_, Opcode::LoadSlot, slot)] = guard {
                    if p.type_(p.slot(SlotsId(*slot as u32)).ty).kind != exact_plan::TypeKind::Bool
                    {
                        return None;
                    }
                }
                let [(_, a, x), (_, Opcode::Jump, end), tail @ ..] = &rest[j + 1..] else {
                    return None;
                };
                if *end != ret || tail.first().map(|&(pc, _, _)| pc) != Some(other) {
                    return None;
                }
                lits.push(literal(p, *a, *x)?);
                rest = tail;
            }
            if used_guard_call && lits.len() != 2 {
                return None;
            }
            // A word is present once. A style with identical arms can repeat a diagnostic.
            let mut unique: Vec<Value> = Vec::with_capacity(lits.len());
            for v in lits {
                if unique.contains(&v) {
                    if !allow_identical_arms {
                        return None;
                    }
                } else {
                    unique.push(v);
                }
            }
            for v in unique {
                add(v)?;
            }
            return Some(());
        };
        if Some(slot) == p.router || p.slot(slot).owner.is_some() {
            return None;
        }
        let initial = Scan::default().literal(p.code(p.slot(slot).init)).ok()?;
        add(match initial {
            crate::code::Value::Number(n) => Value::Number(n),
            crate::code::Value::Str(s) => Value::str(p.str(s)),
            _ => return None,
        })?;
        for action in p
            .actions
            .iter()
            .filter(|r| r.writes.iter().any(|i| p.write(i).slot == slot))
        {
            let mut r = exact_plan::bytes::Reader::new(p.code(action.body));
            let mut last = None;
            while !r.is_empty() {
                let (op, args) = exact_core_eval::instruction(&mut r).ok()?;
                if matches!(
                    op,
                    Opcode::Jump | Opcode::JumpIfFalse | Opcode::JumpIfNone | Opcode::Map
                ) {
                    return None;
                }
                if op == Opcode::StoreSlot && args[0] == u64::from(slot.0) {
                    add(last.take()?)?;
                }
                last = literal(p, op, args[0]);
            }
        }
        Some(())
    }
}
pub(crate) fn closed_values(
    p: &exact_plan::Plan,
    b: &exact_plan::BindingsRow,
    add: impl FnMut(exact_plan::Value) -> Option<()>,
) -> Option<()> {
    domain::values::<0>(p, b, false, add)
}

/// [`closed_values`], where a guard may also make a call the admission table's `guards`
/// block names when `SELECT` holds [`crate::GUARD_CALLS`].
pub(crate) fn guarded_values<const SELECT: u16>(
    p: &exact_plan::Plan,
    b: &exact_plan::BindingsRow,
    add: impl FnMut(exact_plan::Value) -> Option<()>,
) -> Option<()> {
    domain::values::<SELECT>(p, b, false, add)
}

/// Whether an instruction of a guard is a call the table's `guards` block admits for the
/// style the binding sets. A product whose links do not select the block holds none of
/// this.
#[inline(never)]
pub(crate) fn guard_call(b: &exact_plan::BindingsRow, op: Opcode, function: u64) -> bool {
    op == Opcode::Call
        && b.kind == exact_plan::BindingKind::Style
        && crate::support::GUARD_CALLS
            .iter()
            .any(|&(style, call)| style == b.id && Stdlib::from_wire(function as u8) == Some(call))
}

/// Visits the known strings and returns whether they exhaust the possible words.
pub fn closed_words(
    p: &exact_plan::Plan,
    b: &exact_plan::BindingsRow,
    mut word: impl FnMut(&str),
) -> bool {
    if let Ok(value) = Scan::default().literal(p.code(b.expr)) {
        if let Value::Str(id) = value {
            word(p.str(id));
        }
        return true;
    }
    domain::values::<0>(p, b, true, |value| {
        if let Some(s) = value.as_str() {
            word(s);
        }
        Some(())
    })
    .is_some()
}
