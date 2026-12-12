use exact_plan::{
    bytecode::instructions, BindingKind, Code, NodesRow, Opcode as Op, Plan, Stdlib, StrId, TypesId,
};

/// The native bridge handles both authored gestures and drag-to-reorder lists.
pub fn needs_gesture_bridge(plan: &Plan) -> bool {
    use exact_plan::EventKind;
    use exact_schema::PropId;
    plan.nodes.iter().any(|node| has_gesture(plan, &node))
        || plan
            .handlers
            .iter()
            .any(|h| h.event == EventKind::Reorderdrop)
        || plan.bindings.iter().any(|b| {
            b.kind == BindingKind::Prop
                && matches!(
                    PropId::from_wire(b.id),
                    Some(PropId::ReorderFor | PropId::ReorderGroup)
                )
        })
}

pub fn has_gesture(plan: &Plan, node: &NodesRow) -> bool {
    node.bindings.iter().map(|id| plan.binding(id)).any(|b| {
        b.kind == BindingKind::Prop
            && b.id == exact_schema::PropId::Dataset as u16
            && gesture_dataset(plan, b.expr)
    })
}

// Dataset keys are unconditional literals. Follow one path through each value
// expression and track which stack entries still hold the reserved literal.
fn gesture_dataset(plan: &Plan, code: Code) -> bool {
    let mut stack = Vec::new();
    let mut next = 0;
    for instruction in instructions(plan.code(code)) {
        let Ok(op) = instruction else { return false };
        if op.pc < next {
            continue;
        }
        let id = op.args[0] as usize;
        let pop = match op.op {
            Op::NativeProps => {
                return stack.len() == 2 * id && stack.iter().step_by(2).any(|&key| key)
            }
            Op::Jump | Op::Map | Op::Filter => {
                next = id;
                continue;
            }
            Op::JumpIfNone
            | Op::DropLocal
            | Op::Some
            | Op::Unwrap
            | Op::Field
            | Op::Neg
            | Op::Not => continue,
            Op::JumpIfFalse | Op::Pop | Op::BindLocal => {
                stack.pop();
                continue;
            }
            Op::Call => {
                let Some(f) = Stdlib::from_wire(id as u8) else {
                    return false;
                };
                f.arity()
            }
            Op::List => id,
            Op::Record => plan.type_(TypesId(id as u32)).fields.len as usize,
            Op::Add
            | Op::Sub
            | Op::Mul
            | Op::Div
            | Op::Rem
            | Op::Eq
            | Op::Ne
            | Op::Lt
            | Op::Le
            | Op::Gt
            | Op::Ge
            | Op::Concat => 2,
            Op::Return | Op::Send | Op::Command | Op::StoreSlot | Op::Refresh => return false,
            Op::Number
            | Op::Bool
            | Op::Str
            | Op::None
            | Op::Unit
            | Op::LoadSlot
            | Op::LoadDerive
            | Op::LoadResource
            | Op::LoadParam
            | Op::LoadItem
            | Op::LoadIndex
            | Op::LoadBound
            | Op::LoadLocal
            | Op::PendingResource
            | Op::FailedResource
            | Op::CurrentResource
            | Op::FailureResource
            | Op::PendingMutation
            | Op::FailedMutation
            | Op::FailureMutation => 0,
        };
        let Some(start) = stack.len().checked_sub(pop) else {
            return false;
        };
        stack.truncate(start);
        stack.push(op.op == Op::Str && plan.str(StrId(id as u32)) == "exact-gesture");
    }
    false
}
