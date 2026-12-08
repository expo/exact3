//! Which turns need a guard: reachable arithmetic, and resource gates that can feed themselves.
use super::*;

// Only reachable arithmetic can make a finite input non-finite.
pub(crate) fn guarded(plan: &Plan, root: Option<exact_plan::Code>) -> bool {
    match root {
        Some(_) => arithmetic(plan, root),
        None => *plan.facts.guarded.get_or_init(|| arithmetic(plan, None)),
    }
}

fn arithmetic(plan: &Plan, root: Option<exact_plan::Code>) -> bool {
    let mut codes: Vec<_> = root.map_or_else(
        || {
            if plan.facts.route_arms.is_some() {
                crate::regions::codes(plan)
            } else {
                plan.view_bindings()
                    .map(|b| b.expr)
                    .chain(plan.regions.iter().flat_map(|r| [r.subject, r.key]))
                    .chain(
                        plan.view_handlers()
                            .flat_map(|h| crate::active::handler_codes(plan, &h)),
                    )
                    .chain(
                        plan.mutations
                            .iter()
                            .filter_map(|m| m.then.map(|a| plan.action(a).body)),
                    )
                    .chain(
                        plan.timers
                            .iter()
                            .flat_map(|t| [t.gate, t.key, plan.action(t.action).body]),
                    )
                    .chain(
                        plan.resources
                            .iter()
                            .flat_map(|r| crate::active::resource_inputs(plan, r)),
                    )
                    .collect()
            }
        },
        |code| vec![code],
    );
    if root.is_none() {
        codes.extend(
            plan.derives
                .iter()
                .filter(|d| d.owner.is_none())
                .map(|d| d.body),
        );
    }
    crate::active::walk(plan, codes).iter().any(|i| {
        matches!(
            i.op,
            exact_plan::Opcode::Add
                | exact_plan::Opcode::Sub
                | exact_plan::Opcode::Mul
                | exact_plan::Opcode::Div
                | exact_plan::Opcode::Rem
        )
    })
}

pub(crate) fn can_cycle_gates(plan: &Plan) -> bool {
    let codes: Vec<_> = plan
        .resources
        .iter()
        .flat_map(|r| crate::active::resource_inputs(plan, r))
        .collect();
    !codes.is_empty()
        && crate::active::walk(plan, codes).iter().any(|i| {
            matches!(
                i.op,
                exact_plan::Opcode::LoadResource
                    | exact_plan::Opcode::LoadResourceCurrent
                    | exact_plan::Opcode::PendingResource
                    | exact_plan::Opcode::FailedResource
                    | exact_plan::Opcode::FailureResource
                    | exact_plan::Opcode::CurrentResource
                    | exact_plan::Opcode::ResourcePhase
            )
        })
}

pub(crate) fn guard_gates(plan: &Plan, runtime: String, keyed: bool) -> Checked<String> {
    if !can_cycle_gates(plan) {
        return Ok(runtime);
    }
    let (head_from, head_to, limit) = if keyed {
        (
            "let changed;\n  do{changed=false;",
            "let changed,passes=0,limit=resources.filter(r=>r.entries||r.platform).length;\n  do{changed=false;",
            "limit",
        )
    } else {
        (
            "let changed;do{changed=false;",
            "let changed,passes=0;do{changed=false;",
            "resources.length",
        )
    };
    let runtime = crate::active::events::replace_once(&runtime, head_from, head_to)?;
    crate::active::events::replace_once(
        &runtime,
        "}while(changed);",
        &format!(
            "if(changed&&++passes>{limit})throw Error('resource gate cycle');}}while(changed);"
        ),
    )
}
