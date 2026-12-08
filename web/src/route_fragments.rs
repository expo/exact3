use crate::plan::Plan;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn fragment_link(plan: &Plan, code: exact_plan::Code) -> bool {
    use exact_plan::{Opcode, SlotsId};
    let mut pending = vec![(None, code)];
    let mut seen = BTreeSet::new();
    let mut slots = BTreeSet::new();
    while let Some((destination, code)) = pending.pop() {
        if !seen.insert((destination, code.offset, code.len)) {
            continue;
        }
        let Some(sources) = fragment_sources(plan, code, destination) else {
            return true;
        };
        if sources.raw {
            return true;
        }
        for id in sources.derives {
            pending.push((None, plan.derives[id as usize].body));
        }
        for id in sources.slots {
            if !slots.insert(id) {
                continue;
            }
            let slot = &plan.slots[id as usize];
            if plan.router == Some(SlotsId(id))
                || slot.persist
                || plan.mutations.iter().any(|m| m.slot == SlotsId(id))
            {
                return true;
            }
            pending.push((None, slot.init));
            let writes = plan.facts.href_writes.get_or_init(|| {
                let mut writes = BTreeMap::<_, Vec<_>>::new();
                for action in &plan.actions {
                    for slot in crate::active::access(plan, action.body, Opcode::StoreSlot) {
                        writes.entry(slot).or_default().push(action.body);
                    }
                }
                writes
            });
            if let Some(bodies) = writes.get(&id) {
                pending.extend(bodies.iter().map(|&body| (Some(id), body)));
            }
        }
    }
    false
}

#[derive(Clone, Default)]
struct FragmentSources {
    raw: bool,
    slots: BTreeSet<u32>,
    derives: BTreeSet<u32>,
}

impl FragmentSources {
    fn raw(raw: bool) -> Self {
        Self {
            raw,
            ..Self::default()
        }
    }

    fn extend(&mut self, other: Self) {
        self.raw |= other.raw;
        self.slots.extend(other.slots);
        self.derives.extend(other.derives);
    }
}

#[derive(Clone, Default)]
struct FragmentStack {
    values: Vec<FragmentSources>,
    locals: Vec<FragmentSources>,
}

impl FragmentStack {
    fn join(&mut self, incoming: Self) -> Option<()> {
        if self.values.len() != incoming.values.len() || self.locals.len() != incoming.locals.len()
        {
            return None;
        }
        for (value, other) in self
            .values
            .iter_mut()
            .chain(&mut self.locals)
            .zip(incoming.values.into_iter().chain(incoming.locals))
        {
            value.extend(other);
        }
        Some(())
    }
}

// Follow the value returned by an expression or written to the requested slot.
// A branch test selects a value without contributing any characters to it.
fn fragment_sources(
    plan: &Plan,
    code: exact_plan::Code,
    destination: Option<u32>,
) -> Option<FragmentSources> {
    use exact_plan::{Opcode as O, Stdlib as F, StrId};
    let mut output = FragmentSources::default();
    let mut stack = Some(FragmentStack::default());
    let mut joins = BTreeMap::<usize, FragmentStack>::new();
    for op in exact_runner::vm::instructions(plan.code(code)) {
        let op = op.ok()?;
        if let Some(incoming) = joins.remove(&op.pc) {
            if let Some(stack) = &mut stack {
                stack.join(incoming)?;
            } else {
                stack = Some(incoming);
            }
        }
        let Some(current) = &mut stack else { continue };
        let id = op.args[0] as u32;
        let values = &mut current.values;
        let (arity, result) = match op.op {
            O::Str => (
                0,
                Some(FragmentSources::raw(plan.str(StrId(id)).contains('#'))),
            ),
            O::LoadSlot => (
                0,
                Some(FragmentSources {
                    slots: BTreeSet::from([id]),
                    ..Default::default()
                }),
            ),
            O::LoadDerive => (
                0,
                Some(FragmentSources {
                    derives: BTreeSet::from([id]),
                    ..Default::default()
                }),
            ),
            O::LoadResource
            | O::LoadParam
            | O::LoadItem
            | O::LoadBound
            | O::FailureResource
            | O::FailureMutation => (0, Some(FragmentSources::raw(true))),
            O::Number
            | O::Int
            | O::Bool
            | O::None
            | O::Unit
            | O::LoadIndex
            | O::PendingResource
            | O::FailedResource
            | O::CurrentResource
            | O::PendingMutation
            | O::FailedMutation => (0, Some(FragmentSources::default())),
            O::BindLocal => {
                current.locals.push(values.pop()?);
                continue;
            }
            O::DropLocal => {
                current.locals.pop()?;
                continue;
            }
            O::LoadLocal => (0, Some(current.locals.get(id as usize)?.clone())),
            O::StoreSlot => {
                let value = values.pop()?;
                if destination == Some(id) {
                    output.extend(value);
                }
                continue;
            }
            O::Return => {
                if destination.is_none() {
                    output.extend(values.pop()?);
                }
                stack = None;
                continue;
            }
            O::Call => {
                let function = F::from_wire(id as u8)?;
                (
                    function.arity(),
                    match function {
                        F::EncodeURIComponent | F::EncodeRouteSegment => {
                            Some(FragmentSources::default())
                        }
                        F::SearchParam | F::Fragment | F::T => Some(FragmentSources::raw(true)),
                        _ => None,
                    },
                )
            }
            O::Map => (1, Some(FragmentSources::raw(true))),
            O::Field | O::Some | O::Unwrap | O::Filter => (1, None),
            O::Neg | O::I53Neg | O::IntToFloat | O::FloatToInt | O::Not => {
                (1, Some(FragmentSources::default()))
            }
            O::Concat => (2, None),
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
            | O::Ge => (2, Some(FragmentSources::default())),
            O::Record => (
                plan.type_(exact_plan::TypesId(id)).fields.len as usize,
                None,
            ),
            O::List => (id as usize, None),
            O::NativeProps => (id as usize * 2, None),
            O::JumpIfFalse | O::Pop | O::Send | O::Command | O::Emit => {
                let arity = match op.op {
                    O::Send => op.args[2],
                    O::Command | O::Emit => op.args[1],
                    _ => 1,
                };
                values.truncate(values.len().checked_sub(arity as usize)?);
                (0, None)
            }
            O::Jump | O::JumpIfNone | O::Refresh | O::AbortTurn => (0, None),
            O::StoreLocal | O::StoreSessionSlot => {
                values.truncate(values.len().checked_sub(1)?);
                (0, None)
            }
            O::CollectionStatus
            | O::LoadEnv
            | O::LoadSessionSlot
            | O::ResourcePhase
            | O::LoadResourceCurrent
            | O::MutationPhase => (0, Some(FragmentSources::default())),
            O::CollectionWrite | O::MutationPhaseKeyed => (1, Some(FragmentSources::default())),
            O::StringScalarCompare => (2, Some(FragmentSources::default())),
        };
        let first = values.len().checked_sub(arity)?;
        if let Some(result) = result {
            values.truncate(first);
            values.push(result);
        } else if matches!(
            op.op,
            O::Call | O::Concat | O::Record | O::List | O::NativeProps
        ) {
            let mut result = FragmentSources::default();
            for value in values.drain(first..) {
                result.extend(value);
            }
            values.push(result);
        }
        if matches!(
            op.op,
            O::Jump | O::JumpIfFalse | O::JumpIfNone | O::Map | O::Filter
        ) {
            let target = id as usize;
            if target <= op.pc {
                return None;
            }
            if let Some(incoming) = joins.get_mut(&target) {
                incoming.join(current.clone())?;
            } else {
                joins.insert(target, current.clone());
            }
        }
        if matches!(op.op, O::Jump | O::Map | O::Filter) {
            stack = None;
        }
    }
    if !joins.is_empty() {
        return None;
    }
    Some(output)
}

pub(super) fn fragment_href(source: &str) -> Result<String, String> {
    crate::sanitize::wrap_fragment_href(source)
}
