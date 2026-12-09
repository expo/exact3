//! Prove the literal payload of a root background's option state at build time.
use crate::plan::Plan;
use exact_plan::bytecode::{instructions, Instruction};
use exact_plan::{Opcode, StrId, TypeKind};
use std::collections::BTreeSet;

pub(crate) fn payload<'a>(plan: &'a Plan, id: u32) -> Result<Option<&'a str>, String> {
    let payload = literal_payload(plan, id);
    if payload.is_some()
        && plan
            .facts
            .visit_restored_slots
            .borrow()
            .binary_search(&id)
            .is_ok()
    {
        return Err("root background option can be restored by a browser visit; use explicit literal color alternatives".into());
    }
    Ok(payload)
}

fn literal_payload<'a>(plan: &'a Plan, id: u32) -> Option<&'a str> {
    let slot = plan.slots.get(id as usize)?;
    let ty = plan.type_(slot.ty);
    if ty.kind != TypeKind::Option
        || plan.type_(ty.elem?).kind != TypeKind::String
        || slot.owner.is_some()
        || slot.late
        || slot.persist
        || plan.mutations.iter().any(|row| row.slot.0 == id)
    {
        return None;
    }
    let mut payload = None;
    let init = instructions(plan.code(slot.init))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    prove(&init, |op| op.op == Opcode::Return, &mut payload)?;
    for action in &plan.actions {
        let ops = instructions(plan.code(action.body))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        prove(
            &ops,
            |op| op.op == Opcode::StoreSlot && op.args[0] == u64::from(id),
            &mut payload,
        )?;
    }
    payload.map(|id| plan.str(id))
}

fn prove(
    ops: &[Instruction],
    end: impl Fn(&Instruction) -> bool,
    payload: &mut Option<StrId>,
) -> Option<()> {
    let mut pending: Vec<_> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| end(op))
        .map(|(index, _)| (index, false))
        .collect();
    if pending.is_empty() {
        return Some(());
    }
    let mut before = vec![Vec::new(); ops.len()];
    for (index, op) in ops.iter().enumerate() {
        use Opcode as O;
        if matches!(
            op.op,
            O::Jump | O::JumpIfFalse | O::JumpIfNone | O::Map | O::Filter
        ) {
            let target = ops
                .binary_search_by_key(&(op.args[0] as usize), |op| op.pc)
                .ok()?;
            if target <= index {
                return None;
            }
            before[target].push(index);
        }
        if !matches!(op.op, O::Jump | O::Return) && index + 1 < ops.len() {
            before[index + 1].push(index);
        }
    }
    // Work backwards through instructions that leave the stack alone.
    // Every incoming path must produce a literal option and the same payload.
    let mut seen = BTreeSet::new();
    while let Some((next, need_payload)) = pending.pop() {
        if !seen.insert((next, need_payload)) {
            continue;
        }
        if before[next].is_empty() {
            return None;
        }
        for &index in &before[next] {
            let op = ops[index];
            match (op.op, need_payload) {
                (Opcode::Jump | Opcode::DropLocal, _) => pending.push((index, need_payload)),
                (Opcode::None, false) => {}
                (Opcode::Some, false) => pending.push((index, true)),
                (Opcode::Str, true) => {
                    let id = StrId(op.args[0] as u32);
                    if *payload.get_or_insert(id) != id {
                        return None;
                    }
                }
                _ => return None,
            }
        }
    }
    Some(())
}
