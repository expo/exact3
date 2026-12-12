//! The session's evaluation of a state wait: the root state paths an expression reads, and
//! the expression over the values a host answers for them, in `exact-core-eval`. A host
//! carries no evaluator; this module is linked by the session alone.
use exact_core_eval::{run, Scope, Step, Trap};
use exact_core_route::Routes;
use exact_plan::bytecode::instructions;
use exact_plan::{Opcode, Plan, SlotsId, Value};
use exact_plan_observe as persist;
use std::collections::BTreeSet;
use std::rc::Rc;

/// The root state paths the compiled observations read, through the derives they read.
/// A resource or a mutation is not state a host answers, so it is refused by name.
pub fn paths(bytes: &[u8], names: &[String]) -> Result<Vec<String>, String> {
    let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
    let mut todo = names
        .iter()
        .map(|name| derive(&plan, name).map(|i| plan.derives[i].body))
        .collect::<Result<Vec<_>, _>>()?;
    let (mut out, mut seen) = (BTreeSet::new(), BTreeSet::new());
    while let Some(code) = todo.pop() {
        let code = instructions(plan.read_code(plan.code(code)).0)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("{e:?}"))?;
        for i in code {
            let at = i.args[0] as usize;
            let refused = match i.op {
                Opcode::LoadSlot => {
                    out.insert(plan.str(plan.slots[at].name).to_string());
                    None
                }
                Opcode::LoadDerive if seen.insert(at) => {
                    todo.push(plan.derives[at].body);
                    None
                }
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                | Opcode::CurrentResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::PendingMoreResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource => Some(("resource", plan.resources[at].name)),
                Opcode::PendingMutation | Opcode::FailedMutation | Opcode::FailureMutation => {
                    Some(("mutation", plan.mutations[at].name))
                }
                _ => None,
            };
            if let Some((kind, name)) = refused {
                return Err(format!(
                    "a state wait reads state and derives of state; `{}` is a {kind}: wait on the text it shows",
                    plan.str(name)
                ));
            }
        }
    }
    Ok(out.into_iter().collect())
}

struct ObservedScope {
    slots: Vec<Value>,
    derives: Vec<Option<Rc<[Step]>>>,
    routes: Option<Routes>,
}

impl Scope for ObservedScope {
    fn routes(&self) -> Option<&Routes> {
        self.routes.as_ref()
    }

    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        self.slots
            .get(slot.0 as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn executable(&self, id: u32) -> Option<Rc<[Step]>> {
        self.derives.get(id as usize).and_then(|s| s.clone())
    }

    fn cut(&self, region: Option<u32>) -> Option<u16> {
        region.is_none().then_some(0)
    }
}

/// The observations evaluated over a host's answer for `paths`, each printed as untyped JSON.
pub fn observed(
    bytes: &[u8],
    names: &[String],
    paths: &[String],
    values: &[String],
) -> Result<Vec<String>, String> {
    let mut plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
    if values.len() != paths.len() {
        return Err(format!(
            "the host answered {} values for {} state paths",
            values.len(),
            paths.len()
        ));
    }
    // Every derive is read at evaluation, from the host's state, never from a cache.
    for row in plan.derives.iter_mut() {
        row.unsettled = true;
    }
    let slots = plan
        .slots
        .iter()
        .map(|s| match paths.iter().position(|p| p == plan.str(s.name)) {
            Some(i) if s.owner.is_none() => {
                persist::decode_observed(&plan, s.ty, &values[i], |_| {})
                    .ok_or_else(|| format!("the host's value for `{}` does not decode", paths[i]))
            }
            _ => Ok(Value::Unit),
        })
        .collect::<Result<Vec<_>, String>>()?;
    let derives = plan
        .derives
        .iter()
        .map(|row| {
            exact_core_eval::lower(plan.code(row.body))
                .ok()
                .map(Rc::from)
        })
        .collect::<Vec<_>>();
    let routes = plan
        .router
        .is_some()
        .then(|| Routes::new(&plan))
        .transpose()?;
    let mut scope = ObservedScope {
        slots,
        derives,
        routes,
    };
    let mut out = vec![];
    for name in names {
        let i = derive(&plan, name)?;
        let steps = scope
            .executable(i as u32)
            .ok_or_else(|| format!("cannot lower observation `{name}`"))?;
        let value = run(&steps, &plan, &mut scope).map_err(|e| format!("{e:?}"))?;
        if out.is_empty() && !matches!(value, Value::Bool(_)) {
            return Err(format!(
                "state expression must be boolean; has {:?}",
                plan.type_(plan.derives[i].ty).kind
            ));
        }
        let mut text = String::new();
        exact_plan::value::untyped_json(&value, &mut text);
        out.push(text);
    }
    Ok(out)
}

fn derive(plan: &Plan, name: &str) -> Result<usize, String> {
    plan.derives
        .iter()
        .position(|d| plan.str(d.name) == name)
        .ok_or_else(|| format!("missing compiled observation `{name}`"))
}

#[cfg(test)]
#[path = "observed_tests.rs"]
mod tests;
