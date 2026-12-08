//! Route-name guards: the arms each route's selection emits.
use super::*;

#[derive(Default)]
pub(crate) struct NameGuards {
    pub(super) by_name: BTreeMap<String, Vec<u32>>,
    pub(super) indexed: BTreeSet<u32>,
    pub(super) other: Vec<u32>,
    pub(super) short_circuit: BTreeSet<u32>,
    /// Each site's regions, without the indexed guards whose false arm is empty.
    pub(super) kept: BTreeMap<Site, Vec<usize>>,
    /// Those guards, by route name and site: only their own route's selection emits them.
    pub(super) quiet: BTreeMap<(String, Site), Vec<usize>>,
    pub(super) names: BTreeMap<u32, String>,
}

pub(super) type Site = (Option<u32>, Option<u32>);

/// The regions at a site that a sparse route selection can emit, in plan order, or None
/// when the plan has no sparse selection and every region is a candidate.
pub(crate) fn route_candidates(
    plan: &Plan,
    parent: Option<exact_plan::NodesId>,
    arm: Option<exact_plan::ArmsId>,
) -> Option<Vec<usize>> {
    let arms = plan.facts.route_arms.as_ref()?;
    if !arms.contains_key(&SPARSE_NAME_GUARDS) {
        return None;
    }
    #[cfg(test)]
    if plan.facts.publication_work.scan_route_siblings {
        return None;
    }
    let guards = name_guards(plan);
    let site = (parent.map(|p| p.0), arm.map(|a| a.0));
    let kept = guards.kept.get(&site).map_or(&[][..], Vec::as_slice);
    // Each indexed guard a selection names explicitly reads this route's name.
    let name = arms.keys().find_map(|id| guards.names.get(id));
    let quiet = name
        .and_then(|name| guards.quiet.get(&(name.clone(), site)))
        .map_or(&[][..], Vec::as_slice);
    let mut candidates = Vec::with_capacity(kept.len() + quiet.len());
    let (mut a, mut b) = (kept.iter().peekable(), quiet.iter().peekable());
    while let Some(&id) = match (a.peek(), b.peek()) {
        (Some(x), Some(y)) if y < x => b.next(),
        (Some(_), _) => a.next(),
        (None, _) => b.next(),
    } {
        candidates.push(id);
    }
    Some(candidates)
}

// A settled sparse selection implicitly takes the false arm of indexed
// guards absent from its rows. Explicit arm maps keep their ordinary meaning.
pub(super) const SPARSE_NAME_GUARDS: u32 = u32::MAX;

pub(super) fn name_guards<'a>(plan: &'a Plan<'_>) -> &'a NameGuards {
    plan.facts.name_guards.get_or_init(|| {
        let mut guards = NameGuards::default();
        for (id, region) in plan.regions.iter().enumerate() {
            if region.kind != RegionKind::When {
                continue;
            }
            let id = id as u32;
            if let Some(name) = direct_name_guard(plan, region.subject) {
                guards.indexed.insert(id);
                guards.by_name.entry(name.into()).or_default().push(id);
                guards.names.insert(id, name.into());
            } else if let Some(short_circuit) = route_name_guard(plan, region.subject) {
                guards.other.push(id);
                if short_circuit {
                    guards.short_circuit.insert(id);
                }
            }
        }
        for id in 0..plan.regions.len() {
            let rid = exact_plan::RegionsId(id as u32);
            let site = (
                plan.region_parent(rid).map(|p| p.0),
                plan.region_arm(rid).map(|a| a.0),
            );
            let quiet = guards.names.get(&(id as u32)).filter(|_| {
                plan.region_arms(rid)
                    .get(1)
                    .is_none_or(|&arm| plan.children(None, Some(arm)) == (&[][..], &[][..]))
            });
            match quiet {
                Some(name) => guards
                    .quiet
                    .entry((name.clone(), site))
                    .or_default()
                    .push(id),
                None => guards.kept.entry(site).or_default().push(id),
            }
        }
        guards
    })
}

pub(super) fn direct_name_guard<'a>(plan: &'a Plan<'_>, code: Code) -> Option<&'a str> {
    use Opcode::{Call, Eq, Field, LoadSlot, Return, Str};
    let ops = vm::instructions(plan.code(code))
        .map(|op| op.map(|op| (op.op, op.args[0])))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let name = match ops.as_slice() {
        [(LoadSlot, slot), (Call, top), (Field, 1), (Str, name), (Eq, _), (Return, _)]
        | [(Str, name), (LoadSlot, slot), (Call, top), (Field, 1), (Eq, _), (Return, _)]
            if *top == Stdlib::Top as u64
                && plan.router.is_some_and(|id| u64::from(id.0) == *slot) =>
        {
            *name as usize
        }
        _ => return None,
    };
    plan.strings.get(name)
}

pub(crate) fn unmatched_name_guard(plan: &Plan, id: u32) -> bool {
    plan.facts.route_arms.as_ref().is_some_and(|arms| {
        arms.contains_key(&SPARSE_NAME_GUARDS)
            && !arms.contains_key(&id)
            && name_guards(plan).indexed.contains(&id)
    })
}

pub(super) fn template_selection(
    plan: &Plan,
    mut arms: BTreeMap<u32, usize>,
) -> BTreeMap<u32, usize> {
    let guards = name_guards(plan);
    arms.retain(|id, _| !guards.short_circuit.contains(id));
    arms
}

pub(crate) fn route_name_guard(plan: &Plan, code: Code) -> Option<bool> {
    // Route-name comparisons, booleans and their branches are invariant until
    // the cold session retires. Short-circuit and/or save an operand in a local.
    // Transitive derive reads must prove the same property.
    let ops = active::walk(plan, vec![code]);
    ops.iter()
        .all(|i| match i.op {
            Opcode::LoadSlot => plan.router.is_some_and(|r| r.0 == i.args[0] as u32),
            Opcode::Field => i.args[0] == 1,
            Opcode::Call => i.args[0] == Stdlib::Top as u64,
            Opcode::Str
            | Opcode::Bool
            | Opcode::LoadDerive
            | Opcode::Eq
            | Opcode::Ne
            | Opcode::Not
            | Opcode::BindLocal
            | Opcode::LoadLocal
            | Opcode::DropLocal
            | Opcode::Jump
            | Opcode::JumpIfFalse
            | Opcode::Return => true,
            _ => false,
        })
        .then(|| ops.iter().any(|i| i.op == Opcode::BindLocal))
}

pub(crate) fn selection(plan: &Plan, runner: &Runner<()>) -> BTreeMap<u32, usize> {
    let guards = name_guards(plan);
    if guards.indexed.is_empty() && guards.other.is_empty() {
        return BTreeMap::new();
    }
    let name = route_name(runner).ok();
    #[cfg(test)]
    let name = name.filter(|_| !plan.facts.publication_work.scan_name_guards);
    let indexed = name.as_deref().and_then(|name| guards.by_name.get(name));
    let select = |env: &vm::Env<'_>| {
        let mut selected: BTreeMap<_, _> = guards
            .other
            .iter()
            .chain(indexed.into_iter().flatten())
            .chain(
                name.is_none()
                    .then_some(&guards.indexed)
                    .into_iter()
                    .flatten(),
            )
            .filter_map(|&id| {
                // These guards only read the root router's current route name.
                #[cfg(test)]
                {
                    let count = &plan.facts.publication_work.name_guard_evaluations;
                    count.set(count.get() + 1);
                }
                let value = vm::eval(plan.code(plan.regions[id as usize].subject), env, &[])
                    .ok()?
                    .value;
                let Value::Bool(value) = value else {
                    return None;
                };
                Some((id, usize::from(!value)))
            })
            .collect();
        if name.is_some() && !guards.indexed.is_empty() {
            selected.insert(SPARSE_NAME_GUARDS, 0);
        }
        #[cfg(test)]
        {
            let count = &plan.facts.publication_work.name_guard_selections;
            count.set(count.get() + selected.len());
        }
        selected
    };
    runner
        .kernel()
        .roots()
        .first()
        .and_then(|&view| runner.read_at(view, select))
        .or_else(|| with_evaluation(plan, runner, None, select).ok())
        .unwrap_or_default()
}
