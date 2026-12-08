use crate::plan::Plan;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RouterOperand {
    Other,
    Live,
    LiveMove,
}

fn merge_router_operands(values: &mut [RouterOperand], other: &[RouterOperand]) -> Option<()> {
    if values.len() != other.len() {
        return None;
    }
    for (value, other) in values.iter_mut().zip(other) {
        if value != other {
            *value = RouterOperand::Other;
        }
    }
    Some(())
}

// Track only the origin of the router argument and statically join alternatives.
#[rustfmt::skip]
pub(super) fn stores_live(
    plan: &Plan,
    code: &[exact_runner::vm::Instruction],
    router: u64,
    allow_shrinking: bool,
) -> Option<()> {
    use RouterOperand::*;
    use exact_plan::{Opcode as O, Stdlib};
    let mut stack: Option<Vec<RouterOperand>> = Some(Vec::new());
    let mut destinations = std::collections::BTreeMap::<usize, Vec<RouterOperand>>::new();
    for inst in code {
        if let Some(branch) = destinations.remove(&inst.pc) {
            if let Some(values) = &mut stack {
                merge_router_operands(values, &branch)?;
            } else {
                stack = Some(branch);
            }
        }
        let Some(values) = &mut stack else { continue };
        let id = inst.args[0];
        let (pop, push) = match inst.op {
            O::Jump | O::JumpIfNone | O::DropLocal | O::Refresh | O::Return | O::AbortTurn => {
                (0, None)
            }
            O::JumpIfFalse
            | O::Pop
            | O::BindLocal
            | O::StoreSlot
            | O::StoreLocal
            | O::StoreSessionSlot => (1, None),
            O::Command | O::Emit => (inst.args[1], None),
            O::Send => (inst.args[2], None),
            O::Call => {
                let f = Stdlib::from_wire(id as u8)?;
                let first = values.len().checked_sub(f.arity())?;
                let direct = values.get(first) == Some(&Live)
                    && (matches!(f, Stdlib::Push | Stdlib::Replace)
                        || allow_shrinking
                            && matches!(
                                f,
                                Stdlib::Back
                                    | Stdlib::Go
                                    | Stdlib::Open
                                    | Stdlib::Select
                                    | Stdlib::Reset
                            ));
                (
                    f.arity() as u64,
                    Some(if direct { LiveMove } else { Other }),
                )
            }
            O::LoadSlot => (0, Some(if id == router { Live } else { Other })),
            O::Number
            | O::Int
            | O::Bool
            | O::Str
            | O::None
            | O::Unit
            | O::LoadDerive
            | O::LoadResource
            | O::LoadParam
            | O::LoadItem
            | O::LoadIndex
            | O::LoadBound
            | O::LoadLocal
            | O::LoadSessionSlot
            | O::PendingResource
            | O::FailedResource
            | O::CurrentResource
            | O::FailureResource
            | O::ResourcePhase
            | O::LoadResourceCurrent
            | O::PendingMutation
            | O::FailedMutation
            | O::FailureMutation
            | O::MutationPhase
            | O::CollectionStatus
            | O::LoadEnv => (0, Some(Other)),
            O::Field
            | O::Neg
            | O::I53Neg
            | O::IntToFloat
            | O::FloatToInt
            | O::Not
            | O::Some
            | O::Unwrap
            | O::Map
            | O::Filter
            | O::CollectionWrite
            | O::MutationPhaseKeyed => (1, Some(Other)),
            O::Add
            | O::Sub
            | O::Mul
            | O::Div
            | O::Rem
            | O::I53Add
            | O::I53Sub
            | O::I53Mul
            | O::I53Div
            | O::I53Rem
            | O::Eq
            | O::Ne
            | O::Lt
            | O::Le
            | O::Gt
            | O::Ge
            | O::Concat
            | O::StringScalarCompare => (2, Some(Other)),
            O::List => (id, Some(Other)),
            O::NativeProps => (id * 2, Some(Other)),
            O::Record => (
                u64::from(plan.type_(exact_plan::TypesId(id as u32)).fields.len),
                Some(Other),
            ),
        };
        if inst.op == O::StoreSlot
            && id == router
            && values.last() != Some(&LiveMove)
            && !(allow_shrinking && values.last() == Some(&Live))
        {
            return None;
        }
        values.truncate(values.len().checked_sub(pop as usize)?);
        values.extend(push);
        if matches!(inst.op, O::StoreSlot | O::Command | O::Send | O::Refresh) {
            values.fill(Other);
        }
        if matches!(
            inst.op,
            O::Jump | O::JumpIfFalse | O::JumpIfNone | O::Map | O::Filter
        ) {
            let target = id as usize;
            if target <= inst.pc {
                return None;
            }
            match destinations.entry(target) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(values.clone());
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    merge_router_operands(entry.get_mut(), values)?;
                }
            }
        }
        if matches!(inst.op, O::Jump | O::Map | O::Filter | O::Return) {
            stack = None;
        }
    }
    Some(())
}
