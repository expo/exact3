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
                    | exact_plan::Opcode::PendingResource
                    | exact_plan::Opcode::FailedResource
                    | exact_plan::Opcode::FailureResource
                    | exact_plan::Opcode::CurrentResource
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

/// A resource row's `gate` property, called as its method. A component-owned
/// resource's second gate entry says whether its instance is mounted (LLP
/// 1191 S4b): while it is false the row shows `stand_in` again, as the
/// runner's does, so an instance mounted again shows none of the old one's
/// answer. Closing the gate already lets the request go. A row with one
/// entry, or none, keeps its arrow and its bytes.
pub(crate) fn resource_gate(gates: &[String], stand_in: &str) -> String {
    match gates {
        [gate, mounted] => {
            format!("function(){{if(!({mounted}))this.value={stand_in};return {gate}}}")
        }
        _ => format!("()=>{}", gates.first().map_or("true", String::as_str)),
    }
}

/// [`resource_gate`] for a family row of the keyed runtime, called as the
/// family's method with an entry's item. A mounted entry's family is never a
/// list (a lifted resource is refused one), so its one member is the row
/// that holds the answer, and the member shows `initial()` again while the
/// instance is unmounted. A row with one entry, or none, keeps its arrow.
pub(crate) fn keyed_gate(gates: &[String]) -> String {
    match gates {
        [gate, mounted] => format!(
            "function(p0){{if(!({mounted}))for(const i of this.members)resources[i].value=this.initial();return {gate}}}"
        ),
        _ => format!("p0=>{}", gates.first().map_or("true", String::as_str)),
    }
}

pub(crate) fn unread_router(plan: &Plan, router: exact_plan::SlotsId) -> bool {
    let mut codes = crate::regions::codes(plan);
    codes.extend(
        plan.slots
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != router.0 as usize)
            .map(|(_, slot)| slot.init),
    );
    codes.extend(
        plan.derives
            .iter()
            .filter(|derive| derive.owner.is_none())
            .map(|derive| derive.body),
    );
    !crate::active::walk(plan, codes).iter().any(|i| {
        matches!(i.op, Opcode::LoadSlot | Opcode::StoreSlot) && i.args[0] == u64::from(router.0)
    })
}

#[cfg(test)]
mod resource_gate_tests {
    use super::resource_gate;

    #[test]
    fn only_a_row_with_a_mount_entry_puts_its_stand_in_back() {
        assert_eq!(resource_gate(&[], "0"), "()=>true");
        assert_eq!(resource_gate(&["s0".into()], "0"), "()=>s0");
        let mounted = resource_gate(&["s0&&s1".into(), "s0".into()], "\"\"");
        assert_eq!(
            mounted,
            "function(){if(!(s0))this.value=\"\";return s0&&s1}"
        );
    }

    #[test]
    fn only_a_keyed_row_with_a_mount_entry_puts_its_members_back() {
        use super::keyed_gate;
        assert_eq!(keyed_gate(&[]), "p0=>true");
        assert_eq!(keyed_gate(&["s0".into()]), "p0=>s0");
        assert_eq!(
            keyed_gate(&["s0&&s1".into(), "s0".into()]),
            "function(p0){if(!(s0))for(const i of this.members)resources[i].value=this.initial();return s0&&s1}"
        );
    }
}
