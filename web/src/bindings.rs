//! Build-time input sets bound the walk before it enters a retained subtree.
use crate::{expr::Scope, plan::Plan};
use exact_plan::{ArmsId, BindingsId, Code, NodesId, Opcode};
use std::collections::{BTreeMap, BTreeSet};
#[path = "binding-constants.rs"]
mod constants;
#[path = "binding-members.rs"]
mod members;
#[path = "binding-stops.rs"]
pub(crate) mod stops;
#[path = "binding-styles.rs"]
pub(crate) mod styles;

pub(crate) fn length(binding: &exact_plan::BindingsRow) -> bool {
    use crate::projection::styles::{disposition, Disposition, Printer};
    binding.kind == exact_plan::BindingKind::Style
        && exact_kernel::StyleId::from_bit(binding.id.into())
            .is_some_and(|id| disposition(id) == Disposition::Print(Printer::Length))
}

pub(crate) fn live_length(plan: &Plan, binding: &exact_plan::BindingsRow) -> bool {
    length(binding) && crate::active::depends(plan, binding.expr)
}

fn length_writes<'a>(plan: &'a Plan<'_>) -> &'a BTreeSet<u32> {
    plan.facts.length_writes.get_or_init(|| {
        let scheduled = plan
            .timers
            .iter()
            .map(|timer| timer.action)
            .chain(plan.mutations.iter().filter_map(|mutation| mutation.then))
            .flat_map(|action| plan.action(action).writes.iter())
            .map(|write| plan.write(write).slot);
        // Resource values have their own table. Mutation replies also write a slot.
        let delivered = plan.mutations.iter().map(|mutation| mutation.slot);
        crate::active::writable(plan)
            .iter()
            .copied()
            .chain(
                scheduled
                    .chain(delivered)
                    .chain(
                        [plan.router, plan.locale, plan.format]
                            .into_iter()
                            .flatten(),
                    )
                    .map(|slot| slot.0),
            )
            .collect()
    })
}

pub(crate) fn fixed_slot(plan: &Plan, id: u32) -> bool {
    let slot = &plan.slots[id as usize];
    slot.owner.is_none() && !slot.persist && !length_writes(plan).contains(&id)
}

pub(crate) fn fixed_length(plan: &Plan, binding: &exact_plan::BindingsRow) -> bool {
    length(binding) && fixed_value(plan, binding.expr).is_some()
}

pub(crate) fn fixed_value(plan: &Plan, code: Code) -> Option<exact_plan::Value> {
    let key = (code.offset, code.len);
    if let Some(value) = plan.facts.fixed_lengths.borrow().get(&key) {
        return value.clone();
    }
    let slots = crate::active::access(plan, code, Opcode::LoadSlot);
    let value = (!slots.is_empty() && slots.iter().all(|&id| fixed_slot(plan, id)))
        .then(|| constants::evaluate(plan, code))
        .flatten();
    plan.facts
        .fixed_lengths
        .borrow_mut()
        .insert(key, value.clone());
    value
}

pub(crate) fn dead_length_arms<'a>(plan: &'a Plan<'_>) -> &'a BTreeSet<ArmsId> {
    use exact_plan::{RegionKind, Value};
    plan.facts.dead_length_arms.get_or_init(|| {
        let mut dead = BTreeSet::new();
        if plan
            .bindings
            .iter()
            .any(|b| live_length(plan, &b) || fixed_length(plan, &b))
        {
            let constants = Plan::new(plan);
            let scope = Scope::default();
            for (id, region) in plan.regions.iter().enumerate() {
                let selected = match (
                    region.kind,
                    crate::expr::constant(&constants, region.subject, &scope),
                ) {
                    (RegionKind::When, Some(Value::Bool(test))) => Some(usize::from(!test)),
                    (RegionKind::Each, Some(Value::List(items))) if items.is_empty() => None,
                    (RegionKind::Match, Some(Value::Option(value))) => {
                        Some(usize::from(value.is_none()))
                    }
                    _ => continue,
                };
                dead.extend(
                    plan.region_arms(exact_plan::RegionsId(id as u32))
                        .iter()
                        .copied()
                        .enumerate()
                        .filter_map(|(index, arm)| (selected != Some(index)).then_some(arm)),
                );
            }
        }
        dead
    })
}

pub(crate) fn dead_length_site(plan: &Plan, site: NodesId) -> bool {
    let dead = dead_length_arms(plan);
    if dead.is_empty() {
        return false;
    }
    let (mut parent, mut arm) = (plan.node_parent(site), plan.node_arm(site));
    loop {
        if let Some(id) = parent {
            (parent, arm) = (plan.node_parent(id), plan.node_arm(id));
        } else if let Some(id) = arm {
            if dead.contains(&id) {
                return true;
            }
            let rid = plan.arm(id).region;
            (parent, arm) = (plan.region_parent(rid), plan.region_arm(rid));
        } else {
            return false;
        }
    }
}

pub(crate) fn containing_node(
    plan: &Plan,
    mut parent: Option<NodesId>,
    mut arm: Option<ArmsId>,
) -> Option<NodesId> {
    while parent.is_none() {
        let rid = plan.arm(arm?).region;
        (parent, arm) = (plan.region_parent(rid), plan.region_arm(rid));
    }
    parent
}

pub(crate) fn reachable_length(plan: &Plan) -> bool {
    use exact_kernel::NodeType;
    plan.nodes.iter().enumerate().any(|(i, node)| {
        let nid = NodesId(i as u32);
        node.bindings
            .iter()
            .any(|id| live_length(plan, &plan.binding(id)))
            && !dead_length_site(plan, nid)
            && std::iter::successors(Some(nid), |&id| {
                containing_node(plan, plan.node_parent(id), plan.node_arm(id))
            })
            .all(|id| plan.node(id).node_type != NodeType::Head as u8)
    })
}

/// Whether the page needs derived values, and whether it links the binding graph. The graph
/// carries a control only the row patcher writes (a discrete control or a turned multi-line
/// field); a text field alone is written by the control writer without it.
pub(crate) fn selection(plan: &Plan) -> (bool, bool) {
    selection_by(plan, graph_controls)
}

/// The controls that select the graph: one only the row patcher writes, or any control that
/// writes on a page where a component's local state can unmount (a slot an arm owns). The graph
/// keeps that state in its instance and retires it with the arm (`scoped`).
pub(crate) fn graph_controls(plan: &Plan) -> bool {
    crate::projection::nodes::discrete_control(plan)
        || crate::projection::nodes::controlled(plan)
            && plan.slots.iter().any(|s| s.owner.is_some())
}

pub(crate) fn selection_by(plan: &Plan, controls: fn(&Plan) -> bool) -> (bool, bool) {
    let codes = crate::regions::codes(plan);
    let ops = crate::active::walk(plan, codes);
    let written = ops
        .iter()
        .filter(|i| i.op == Opcode::StoreSlot)
        .map(|i| i.args[0] as u32)
        .collect::<BTreeSet<_>>();
    let derive = ops.iter().any(|i| i.op == Opcode::LoadDerive)
        || plan
            .derives
            .iter()
            .filter(|d| d.owner.is_none() && !d.unsettled)
            .any(|d| {
                (plan.facts.route_arms.is_none()
                    || !crate::active::access(plan, d.body, Opcode::LoadSlot).is_disjoint(&written))
                    && (crate::resource::guarded(plan, Some(d.body))
                        || crate::derive::string_checks(plan, d.body))
            })
        || crate::derive::needs_transaction(plan);
    let retained = plan.regions.iter().enumerate().any(|(i, r)| {
        let rid = exact_plan::RegionsId(i as u32);
        r.kind == exact_plan::RegionKind::Each
            && crate::regions::included(plan, plan.region_parent(rid), plan.region_arm(rid))
    });
    (derive, derive || retained || controls(plan))
}
pub(crate) fn scoped(plan: &Plan) -> bool {
    plan.facts.cold_region.is_none()
        && plan.facts.binding_graph.get()
        && (plan.slots.iter().any(|s| s.owner.is_some())
            || plan.regions.iter().enumerate().any(|(i, r)| {
                let rid = exact_plan::RegionsId(i as u32);
                r.kind == exact_plan::RegionKind::Each
                    && crate::regions::included(plan, plan.region_parent(rid), plan.region_arm(rid))
            })
            || crate::leaf_updates::flat_controls(plan)
                && !crate::leaf_updates::slots(plan).is_empty())
}
pub(crate) const EQUALITY: &str = include_str!("cache-equal.js");
pub(crate) const RUNTIME: &str = include_str!("bindings.js");

// Evaluate a binding proved independent of page inputs. Some plans keep derives
// in settled slots, so their pure bodies are pulled from the same VM on demand.
pub(crate) fn constant_value(plan: &Plan, code: Code) -> Option<exact_plan::Value> {
    use exact_runner::vm;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Derives {
        depth: Cell<usize>,
        values: RefCell<BTreeMap<u32, exact_plan::Value>>,
    }
    impl vm::Demand for Derives {
        fn read(&self, _: vm::Read, _: &vm::Env<'_>) {}

        fn derive(
            &self,
            index: u32,
            env: &vm::Env<'_>,
            pc: usize,
        ) -> Result<vm::Outcome, vm::Trap> {
            if let Some(value) = self.values.borrow().get(&index).cloned() {
                return Ok(vm::Outcome {
                    value,
                    ..Default::default()
                });
            }
            let depth = self.depth.get();
            if depth >= 64 {
                return Err(vm::Trap::CallDepth { pc });
            }
            self.depth.set(depth + 1);
            let body = env.plan.derives[index as usize].body;
            let result = vm::eval(env.plan.code(body), env, &[]);
            self.depth.set(depth);
            let result = result?;
            self.values.borrow_mut().insert(index, result.value.clone());
            Ok(result)
        }
    }
    let env = vm::Env {
        plan,
        strings: &vm::intern(plan),
        demand: Some(&Derives::default()),
        router: None,
        lists: None,
        format: None,
        geometry: None,
        slots: &[],
        derives: &[],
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
    Some(vm::eval(plan.code(code), &env, &[]).ok()?.value)
}

pub(crate) fn data_attr_step(plan: &Plan) -> &'static str {
    if crate::expr::Helper::Data.needed(plan) {
        "if(value===null){if(node.hasAttribute(name))node.removeAttribute(name);continue;}"
    } else {
        ""
    }
}

pub(crate) fn data_resource_patch<'a>(
    plan: &Plan,
    template: &'a str,
) -> Result<std::borrow::Cow<'a, str>, String> {
    let step = data_attr_step(plan);
    if step.is_empty() {
        return Ok(template.into());
    }
    let anchor = "for(const [name,value] of Object.entries(row.attrs))";
    crate::active::events::replace_once(
        template,
        &format!("{anchor}if(node.getAttribute(name)!==String(value))node.setAttribute(name,value);"),
        &format!("{anchor}{{{step}if(node.getAttribute(name)!==String(value))node.setAttribute(name,value);}}"),
    )
    .map(Into::into)
}

#[test]
fn seeded_data_resource_writer_requires_one_hook() {
    let compiled = contract::compile("component App\n  view\n    column\n").unwrap();
    let plan = Plan::new(&compiled);
    crate::expr::Helper::Data.require(&plan);
    let template = crate::resource::RUNTIME;
    let overlaid = data_resource_patch(&plan, template).unwrap();
    assert!(overlaid.contains(data_attr_step(&plan)));
    assert!(data_resource_patch(&plan, "").is_err());
    assert!(data_resource_patch(&plan, &template.repeat(2)).is_err());
}

fn is_dynamic(plan: &Plan, code: Code) -> bool {
    crate::active::walk(plan, vec![code]).iter().any(|i| {
        matches!(
            i.op,
            Opcode::LoadSlot
                | Opcode::LoadDerive
                | Opcode::LoadResource
                | Opcode::LoadResourceCurrent
                | Opcode::LoadItem
                | Opcode::LoadIndex
                | Opcode::LoadBound
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                | Opcode::ResourcePhase
                | Opcode::PendingMutation
                | Opcode::FailedMutation
                | Opcode::FailureMutation
                | Opcode::MutationPhase
                | Opcode::MutationPhaseKeyed
        )
    })
}

fn skipped_runtime_binding(plan: &Plan, binding: &exact_plan::BindingsRow) -> bool {
    crate::projection::props::hatch(binding)
        || (binding.kind == exact_plan::BindingKind::Style
            && matches!(
                exact_kernel::StyleId::from_bit(u32::from(binding.id)),
                Some(
                    exact_kernel::StyleId::ContentVisibility
                        | exact_kernel::StyleId::ContainIntrinsicHeight
                )
            )
            && !is_dynamic(plan, binding.expr))
}

pub(crate) fn runtime_id(plan: &Plan, id: BindingsId) -> usize {
    let index = id.0 as usize;
    let skipped = plan.facts.hatch_bindings.get_or_init(|| {
        plan.bindings
            .iter()
            .enumerate()
            .filter_map(|(index, binding)| skipped_runtime_binding(plan, &binding).then_some(index))
            .collect()
    });
    index - skipped.partition_point(|&skip| skip < index)
}

pub(crate) fn value(
    plan: &Plan,
    code: Code,
    scope: &Scope,
    id: BindingsId,
    value: String,
    census: &mut crate::census::Census,
) -> Result<String, String> {
    if !is_dynamic(plan, code) {
        return Ok(value);
    }
    let value = if census.development {
        format!("($work.bindings++,{value})")
    } else {
        value
    };
    if !plan.facts.binding_graph.get() {
        return Ok(value);
    }
    let inputs = crate::derive::inputs(plan, code, scope)?;
    Ok(keep(
        plan,
        scope,
        &format!("\"binding:{}\"", runtime_id(plan, id)),
        inputs,
        &value,
        census,
    ))
}

pub(crate) fn inputs(plan: &Plan, codes: Vec<Code>, scope: &Scope) -> Result<Vec<String>, String> {
    subtree_inputs(plan, codes, scope, false)
}

pub(crate) fn subtree_inputs(
    plan: &Plan,
    codes: Vec<Code>,
    scope: &Scope,
    navigation: bool,
) -> Result<Vec<String>, String> {
    Ok(version_inputs(plan, codes, scope, Version::Full, navigation)?.values)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Version {
    Full,
    Membership,
    Resource,
}

struct VersionInputs {
    values: Vec<String>,
    router: Option<usize>,
}

fn version_inputs(
    plan: &Plan,
    codes: Vec<Code>,
    scope: &Scope,
    kind: Version,
    navigation: bool,
) -> Result<VersionInputs, String> {
    let mut values = BTreeSet::new();
    let mut router = navigation && plan.router.is_some();
    let mut pending = codes;
    let mut seen = BTreeSet::new();
    while let Some(code) = pending.pop() {
        if !seen.insert((code.offset, code.len)) {
            continue;
        }
        for i in exact_runner::vm::instructions(plan.code(code)).map(Result::unwrap) {
            let id = i.args[0] as u32;
            if i.op == Opcode::LoadDerive && !crate::derive::validates(plan, id) {
                pending.push(plan.derives[id as usize].body);
            }
            if kind != Version::Membership {
                for (operand, id) in i.op.operands().iter().zip(i.args) {
                    if matches!(operand, exact_plan::Operand::Idx("resources")) {
                        pending.extend(crate::active::resource_inputs(
                            plan,
                            &plan.resources[id as usize],
                        ));
                    }
                }
            }
            if kind == Version::Resource {
                match i.op {
                    Opcode::LoadResource
                    | Opcode::PendingResource
                    | Opcode::FailedResource
                    | Opcode::FailureResource
                    | Opcode::ResourcePhase
                    | Opcode::LoadResourceCurrent => {}
                    Opcode::LoadDerive
                        if crate::derive::validates(plan, id)
                            && crate::active::walk(plan, vec![plan.derives[id as usize].body])
                                .iter()
                                .any(|i| {
                                    i.op.operands()
                                        .contains(&exact_plan::Operand::Idx("resources"))
                                }) => {}
                    _ => continue,
                }
            }
            let value = match i.op {
                Opcode::LoadDerive if crate::derive::validates(plan, id) => {
                    crate::derive::call(plan, id, scope)?
                }
                Opcode::LoadSlot if plan.router.is_some_and(|r| r.0 == id) => {
                    router = true;
                    continue;
                }
                Opcode::LoadSlot
                    if kind == Version::Full
                        && crate::leaf_updates::enabled(plan)
                        && crate::leaf_updates::slots(plan).contains(&id) =>
                {
                    continue;
                }
                Opcode::LoadSlot => {
                    let index = crate::resource::slots(plan)
                        .binary_search(&id)
                        .map_err(|_| "binding dependency slot")?;
                    if plan.slots[id as usize].owner.is_some() {
                        format!("bindingVersions[{index}]")
                    } else {
                        format!("s{index}")
                    }
                }
                Opcode::LoadResource => format!("resources[{id}].value"),
                Opcode::LoadResourceCurrent | Opcode::ResourcePhase => {
                    if crate::slate_settlement::needs_transactional(plan) {
                        format!("resources[{id}].sgen")
                    } else {
                        values.insert(format!("resources[{id}].pending"));
                        values.insert(format!("resources[{id}].failed"));
                        values.insert(format!("resources[{id}].current"));
                        values.insert(format!("resources[{id}].enabled"));
                        if i.op == Opcode::LoadResourceCurrent {
                            format!("resources[{id}].value")
                        } else {
                            continue;
                        }
                    }
                }
                Opcode::PendingResource => format!("resources[{id}].pending"),
                Opcode::FailedResource => format!("resources[{id}].failed"),
                Opcode::FailureResource => format!("resources[{id}].failure"),
                Opcode::PendingMutation => format!("mutations[{id}].pending"),
                Opcode::MutationPhase | Opcode::MutationPhaseKeyed => {
                    format!("mutations[{id}].sgen")
                }
                Opcode::FailedMutation | Opcode::FailureMutation => {
                    format!("mutations[{id}].failure")
                }
                _ => continue,
            };
            values.insert(value);
        }
    }
    if !scope.flat && kind != Version::Resource {
        values.extend(scope.values(plan));
    }
    let mut values: Vec<_> = values.into_iter().collect();
    let router = router.then(|| {
        let index = values.partition_point(|value| value.as_str() < "nav");
        values.insert(index, "nav".into());
        index
    });
    Ok(VersionInputs { values, router })
}

fn visit_inputs(
    plan: &Plan,
    node: NodesId,
    scope: &Scope,
    all: Vec<Code>,
) -> Result<VersionInputs, String> {
    if plan.resources.is_empty() {
        return version_inputs(plan, all, scope, Version::Full, false);
    }
    let Some((visit, depth)) = members::visit(plan, &plan.node(node), scope) else {
        return version_inputs(plan, all, scope, Version::Full, false);
    };
    let item = scope
        .item(depth, crate::routes::joined(plan))
        .ok_or("Missing visit scope")?;
    let resources = version_inputs(plan, all.clone(), scope, Version::Resource, false)?.values;
    let mut deps = version_inputs(plan, all, scope, Version::Full, false)?;
    if resources.is_empty() {
        return Ok(deps);
    }
    let mut excluded = BTreeMap::<String, Vec<String>>::new();
    for (name, codes) in members::visit_codes(plan, node, visit) {
        let active = version_inputs(plan, codes, scope, Version::Resource, false)?.values;
        for input in &resources {
            if active.binary_search(input).is_err() {
                excluded
                    .entry(input.clone())
                    .or_default()
                    .push(crate::resource::quote(name));
            }
        }
    }
    for dep in &mut deps.values {
        if let Some(names) = excluded.get(dep) {
            // Replace can change the name while keeping the visit's key.
            let guard = names
                .iter()
                .map(|name| format!("{item}[1]==={name}"))
                .collect::<Vec<_>>()
                .join("||");
            *dep = format!("{guard}?undefined:{dep}");
            plan.facts.visit_resource_inputs.set(true);
        }
    }
    Ok(deps)
}
fn node_inputs<'a>(plan: &'a Plan<'_>, site: NodesId) -> impl Iterator<Item = Code> + 'a {
    let bindings = plan.node(site).bindings;
    bindings
        .iter()
        .map(|id| plan.binding(id))
        .filter(|b| !crate::mode::pin(b) && !crate::projection::props::inert_binding(b))
        .map(|b| b.expr)
        .chain(crate::mode::inputs(plan, site))
        .chain(crate::drawing::codes(plan, &plan.node(site)))
        .chain(crate::resource::pane_inputs(plan, site.0 as usize))
}

pub(crate) fn codes(
    plan: &Plan,
    parent: Option<NodesId>,
    arm: Option<ArmsId>,
) -> (Vec<Code>, bool) {
    codes_where(plan, parent, arm, &|_| true)
}

fn codes_where(
    plan: &Plan,
    parent: Option<NodesId>,
    arm: Option<ArmsId>,
    selected: &impl Fn(ArmsId) -> bool,
) -> (Vec<Code>, bool) {
    let mut all = vec![];
    let mut navigation = false;
    for (id, node) in plan.nodes_at(parent, arm).filter(|(id, _)| {
        let nid = NodesId(*id as u32);
        crate::regions::included(plan, plan.node_parent(nid), plan.node_arm(nid))
    }) {
        let nid = NodesId(id as u32);
        all.extend(node_inputs(plan, nid));
        navigation |= node.bindings.iter().any(|b| {
            let b = plan.binding(b);
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_kernel::PropId::NavigationKey as u16
        });
        let (child, nav) = codes_where(plan, Some(nid), arm, selected);
        all.extend(child);
        navigation |= nav;
    }
    for (id, r) in plan.regions_at(parent, arm).filter(|(id, _)| {
        let rid = exact_plan::RegionsId(*id as u32);
        crate::regions::included(plan, plan.region_parent(rid), plan.region_arm(rid))
    }) {
        let rid = exact_plan::RegionsId(id as u32);
        all.extend([r.subject, r.key]);
        for &arm in plan.region_arms(rid).iter().filter(|&&arm| selected(arm)) {
            let (child, nav) = codes_where(plan, None, Some(arm), selected);
            all.extend(child);
            navigation |= nav;
        }
    }
    (all, navigation)
}
pub(crate) fn keep(
    plan: &Plan,
    scope: &Scope,
    id: &str,
    deps: Vec<String>,
    body: &str,
    census: &mut crate::census::Census,
) -> String {
    let deps = crate::shapes::inputs(plan, scope, deps);
    if scope.flat {
        let compute = census.view_functions.callback(plan, scope, body);
        format!("kept({id},k,{deps},{compute})")
    } else {
        format!("kept({id},k,{deps},()=>{body})")
    }
}

pub(crate) fn row(
    plan: &Plan,
    id: usize,
    scope: &Scope,
    row: String,
    census: &mut crate::census::Census,
) -> Result<String, String> {
    if !plan.facts.binding_graph.get() {
        return Ok(row);
    }
    let nid = NodesId(id as u32);
    let node = plan.node(nid);
    let (mut all, navigation) = codes(plan, Some(nid), plan.node_arm(nid));
    all.extend(node_inputs(plan, nid));
    // Selection reads option values and implicit labels as well as its own model.
    let own = node
        .bindings
        .iter()
        .map(|b| plan.binding(b).expr)
        .collect::<Vec<_>>();
    let select =
        crate::projection::nodes::plan_element(plan, &node).is_ok_and(|(tag, _)| tag == "select");
    let fast = crate::leaf_updates::indices(plan, if select { &all } else { &own });
    let VersionInputs {
        values: mut deps,
        router,
    } = visit_inputs(plan, NodesId(id as u32), scope, all)?;
    for slot in &fast {
        deps.push(format!("s{slot}"));
    }
    if plan.router.is_some()
        && (navigation
            || node.bindings.iter().any(|b| {
                let b = plan.binding(b);
                b.kind == exact_plan::BindingKind::Prop
                    && b.id == exact_kernel::PropId::NavigationKey as u16
            }))
    {
        let visibility = (!navigation)
            .then(|| visit_visibility(plan, NodesId(id as u32), scope))
            .flatten();
        let visibility = match (visibility, router) {
            (Some(_), Some(index)) => deps.remove(index),
            (Some(selected), None) => selected,
            (None, _) => "nav".into(),
        };
        deps.push(visibility);
    }
    let id = format!("'n{id}'");
    if fast.is_empty() {
        let body = if scope.flat { row } else { format!("({row})") };
        return Ok(keep(plan, scope, &id, deps, &body, census));
    }
    let slots = fast
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let deps = crate::shapes::inputs(plan, scope, deps);
    Ok(if scope.flat {
        let version = census.view_functions.read(plan, scope, &deps);
        let compute = census.view_functions.callback(plan, scope, &row);
        let env = crate::shapes::capture(plan, scope);
        format!("leaf({id},k,{version},{compute},[{slots}]{env})")
    } else {
        format!("leaf({id},k,()=>{deps},()=>({row}),[{slots}])")
    })
}

fn visit_visibility(plan: &Plan, site: NodesId, scope: &Scope) -> Option<String> {
    let router = plan.router?;
    if !scope.instances
        || !crate::routes::split::pane(plan, site.0 as usize)
        || crate::routes::split::selected(plan)
        || (!plan.routes.iter().any(|route| route.parent.is_some())
            && !crate::active::writable(plan).contains(&router.0))
    {
        return None;
    }
    let (visit, depth) = members::visit(plan, &plan.node(site), scope)?;
    crate::route_scroll::entry_tabs(plan, visit).flatten()?;
    let outlet = crate::resource::outlet_key(plan)?;
    let ops = exact_runner::vm::instructions(plan.code(outlet))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let [load, top, id, text, end] = ops.as_slice() else {
        return None;
    };
    // The pane id and the outlet id are visit numbers. Their equality is
    // the only implicit router value this non-split descriptor reads.
    (load.op == Opcode::LoadSlot
        && load.args[0] == u64::from(router.0)
        && top.op == Opcode::Call
        && top.args[0] == exact_plan::Stdlib::Top as u64
        && id.op == Opcode::Field
        && id.args[0] == 0
        && text.op == Opcode::Call
        && text.args[0] == exact_plan::Stdlib::ToString as u64
        && end.op == Opcode::Return)
        .then_some(())?;
    let item = scope.item(depth, crate::routes::joined(plan))?;
    Some(format!("({item}[0]===routeTop()[0])"))
}

pub(crate) fn options(
    plan: &Plan,
    id: usize,
    scope: &Scope,
    children: String,
    census: &mut crate::census::Census,
) -> Result<String, String> {
    if !plan.facts.binding_graph.get() {
        return Ok(children);
    }
    let nid = NodesId(id as u32);
    let (all, navigation) = codes(plan, Some(nid), plan.node_arm(nid));
    let fast = crate::leaf_updates::indices(plan, &all);
    let mut deps = subtree_inputs(plan, all, scope, navigation)?;
    for slot in fast {
        deps.push(format!("s{slot}"));
    }
    let body = if scope.flat {
        children
    } else {
        format!("({children})")
    };
    Ok(keep(plan, scope, &format!("'o{id}'"), deps, &body, census))
}
pub(crate) fn hidden(
    plan: &Plan,
    id: usize,
    scope: &Scope,
    inert: &str,
    split: bool,
    body: String,
    census: &mut crate::census::Census,
) -> Result<String, String> {
    if !plan.facts.binding_graph.get() || inert.is_empty() {
        return Ok(body);
    }
    plan.facts.covered_regions.set(true);
    let nid = NodesId(id as u32);
    let node = plan.node(nid);
    let node_arm = plan.node_arm(nid);
    let (codes, navigation) = codes(plan, Some(nid), node_arm);
    let mut deps = inputs(plan, codes, scope)?;
    if plan.router.is_some() && navigation {
        deps.push("nav".into());
    }
    let shown = if split {
        "shown".to_owned()
    } else {
        let inert = inert
            .strip_prefix(",inert:")
            .ok_or("hidden region needs its declared inert expression")?;
        format!("!({inert})")
    };
    let mut membership = members::Membership {
        visit: members::visit(plan, &node, scope),
        ..Default::default()
    };
    let collect = |membership: &mut members::Membership| {
        members::tree(plan, Some(nid), node_arm, scope, membership)
            .map(|(rows, _)| format!("[{}]", rows.join(",")))
    };
    let mut members = (scoped(plan) && plan.router.is_some())
        .then(|| collect(&mut membership))
        .transpose()?;
    if membership.collection {
        plan.facts.member_collection.set(true);
    }
    // A proven arm can depend on an owned slot's version. Unclassified local
    // membership reads keep the whole-view reader.
    let local = |codes| {
        crate::active::walk(plan, codes)
            .iter()
            .any(|i| i.op == Opcode::LoadSlot && plan.slots[i.args[0] as usize].owner.is_some())
    };
    let mut all = membership.codes.clone();
    all.extend(membership.arms.values().flatten().copied());
    let print = |inputs| crate::shapes::inputs(plan, scope, inputs);
    let full = print(deps.clone());
    let wide = membership.collection && local(all.clone());
    let partitioned = membership.collection
        && !membership.deeper
        && (membership.arms.len() > 1 || wide && !membership.arms.is_empty())
        && !local(membership.codes.clone());
    let mut flags = ",m";
    let version = if !membership.collection {
        None
    } else if !partitioned && !wide {
        let narrow = version_inputs(plan, all, scope, Version::Membership, false)?.values;
        deps.retain(|dep| !narrow.contains(dep));
        deps.extend(narrow.iter().cloned());
        let narrow = print(narrow);
        let flag = if scope.flat && !crate::viewport_list::enabled(plan) {
            "m ?"
        } else {
            "m?"
        };
        (narrow != full).then(|| format!("{flag}{narrow}:{}", print(deps)))
    } else if partitioned {
        let depth = membership
            .visit
            .ok_or("Partitioned membership needs a visit")?
            .1;
        let item = scope
            .item(depth, crate::routes::joined(plan))
            .ok_or("membership visit is outside its shell scope")?;
        let common = version_inputs(
            plan,
            std::mem::take(&mut membership.codes),
            scope,
            Version::Membership,
            false,
        )?
        .values;
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for (name, codes) in std::mem::take(&mut membership.arms) {
            let mut inputs = version_inputs(plan, codes, scope, Version::Membership, false)?.values;
            inputs.retain(|dep| common.binary_search(dep).is_err());
            if !inputs.is_empty() {
                groups.entry(inputs).or_default().push(name);
            }
        }
        let mut groups = groups.into_iter().collect::<Vec<_>>();
        groups.sort_by(|(_, left), (_, right)| left[0].cmp(&right[0]));
        deps.retain(|dep| common.binary_search(dep).is_err());
        deps.sort_unstable();
        deps.dedup();
        // At most two groups can print their ordered branches directly.
        let compact = groups.len() > 2;
        let pair = |inputs: &[String]| {
            let mut ordered = deps.clone();
            ordered.retain(|dep| inputs.binary_search(dep).is_err());
            let narrow = [inputs, &common].concat();
            ordered.extend(narrow.iter().cloned());
            format!("m?{}:{}", print(narrow), print(ordered))
        };
        let capture = |dep: &String| match deps.binary_search(dep) {
            Ok(i) => format!("t({i})"),
            Err(_) => dep.clone(),
        };
        let mut choices = String::new();
        for (mut inputs, names) in groups {
            let guard = if let [name] = names.as_slice() {
                format!("{item}[1]==={name}")
            } else {
                let table = format!("{{__proto__:null,[{}]:0}}", names.join("]:0,["));
                let selector = census
                    .view_functions
                    .constant(&table, census.member_tables.as_mut());
                format!("{item}[1] in {selector}")
            };
            let branch = if compact {
                // Moving the highest remaining index first keeps the other indices valid.
                inputs.reverse();
                let captured: Vec<_> = inputs.iter().map(capture).collect();
                format!("m?[{}]:[{}]", inputs.join(","), captured.join(","))
            } else {
                pair(&inputs)
            };
            choices.push_str(&format!("{guard}?{branch}:"));
        }
        Some(if compact {
            flags = ",m,w,n,t";
            let reads = deps.join(",");
            let vector = format!(
                "...(w=m?[]:[{reads}],t=m||((i,v=w[i])=>(w[i]=w.at(-1),w.pop(),v)),n={choices}[],w),...n"
            );
            print(std::iter::once(vector).chain(common).collect())
        } else {
            format!("{choices}{}", pair(&[]))
        })
    } else {
        None
    };
    if version.is_some() {
        plan.facts.member_version.set(true);
    }
    if partitioned {
        membership.omit_empty = true;
        members = Some(collect(&mut membership)?);
    }
    let region = if plan.facts.development {
        if scope.flat {
            census.view_functions.retained().into()
        } else {
            let runtime = crate::tokens::retained(false);
            format!("({runtime})")
        }
    } else {
        "region".into()
    };
    Ok(if scope.flat {
        let version = match version {
            Some(version) => census
                .view_functions
                .read_with(plan, scope, flags, &version),
            None => census.view_functions.read(plan, scope, &full),
        };
        let compute = census.view_functions.callback(plan, scope, &body);
        let members = members.map_or_else(
            || "null".into(),
            |body| census.view_functions.read(plan, scope, &body),
        );
        let env = crate::shapes::capture(plan, scope);
        format!("{region}({id},k,{shown},{version},{compute},{members}{env})")
    } else {
        let members = members.map_or_else(String::new, |body| format!(",()=>{body}"));
        let parameter = if flags == ",m" { "m" } else { "(m,w,n,t)" };
        let version = match version {
            Some(expr) => format!("{parameter}=>{expr}"),
            None => format!("()=>{full}"),
        };
        format!("{region}({id},k,{shown},{version},()=>{body}{members})")
    })
}
pub(crate) fn rollback(source: &str, cold: bool) -> Result<String, String> {
    let anchor = if cold {
        "restore(saved);turn.error=error;"
    } else {
        "function putBack(saved){"
    };
    crate::active::events::replace_once(source, anchor, &format!("{anchor}cacheRefuse();"))
}

pub(crate) fn cache_turn(plan: &Plan, source: &str, instances: bool) -> Result<String, String> {
    let journal = plan.facts.covered_regions.get();
    // A staged dialog takes reentry before the cache or scope can change.
    let scope = instances
        && (journal || plan.facts.binding_graph.get() && crate::commands::transactional(plan));
    hooks(
        source,
        &[
            (
                "/*cache.entry*/",
                &format!(
                    "{}{}",
                    cache_reentry(plan),
                    if scope { "routeSeen=scopeNew();" } else { "" },
                ),
            ),
            (
                "/*cache.begin*/",
                if journal { "cacheUndo=[];" } else { "" },
            ),
            (
                "/*cache.accept*/",
                if journal { "cacheUndo=null;" } else { "" },
            ),
        ],
    )
}

fn cache_reentry(plan: &Plan) -> &'static str {
    // A platform notification can synchronously submit input during preparation.
    // Run that input against the settled view, with its own rollback boundary.
    if plan.facts.covered_regions.get() {
        "if(cacheUndo){queueMicrotask(()=>turn(body));return;}"
    } else {
        ""
    }
}

pub(crate) fn cache_declarations(plan: &Plan) -> &'static str {
    if plan.facts.covered_regions.get() {
        "const bindingCache=cacheTrack(new Map()),regionCache=cacheTrack(new Map());"
    } else {
        "const bindingCache=new Map(),regionCache=new Map();"
    }
}

pub(crate) fn cache_runtime(plan: &Plan, runtime: String) -> Result<String, String> {
    if !plan.facts.covered_regions.get() {
        return Ok(runtime);
    }
    let runtime = hooks(
        &runtime,
        &[
            (
                "const bindingCache=new Map(),regionCache=new Map();",
                cache_declarations(plan),
            ),
            (
                "function cacheRefuse(){bindingCache.clear();regionCache.clear();if(typeof deriveCache!=='undefined')deriveCache.clear();}",
                "",
            ),
        ],
    )?;
    // Preparation may replace cache records still owned by the accepted view.
    Ok(format!("{}{runtime}", include_str!("binding-journal.js")))
}
pub(crate) fn dom(
    source: &str,
    sheet: bool,
    pins: &str,
    scans: bool,
    placement: &str,
) -> Result<String, String> {
    let mut source = source.to_owned();
    let guard = if sheet { "if(n!==modeSheet)" } else { "" };
    let (open, close) = if scans {
        ("{$work.domScans++;", "}")
    } else {
        ("", "")
    };
    let old = format!("const old=new Map();for(const n of parent.children){open}{guard}old.set(old.has(n.dataset.k)?Symbol():n.dataset.k,n);{close}");
    for (from,to) in [
        ("const old=new Map(Array.from(parent.children,n=>[n.dataset.k,n]));",old.as_str()),
        ("for(const row of rows){let node=",if sheet {"for(const row of rows){if(cursor===modeSheet)cursor=cursor.nextElementSibling;let node="}else{"for(const row of rows){let node="}),
        ("function patch(parent,rows){","function patch(parent,rows){if(parent._rows===rows)return;parent._rows=rows;"),
        ("old.delete(row.key);if(!node)",&format!("old.delete(row.key);if(node&&node._row===row){{{placement}continue;}}if(!node)")),
        ("node._press=row.press;",&format!("{pins}node._row=row;node._press=row.press;")),
        ("if(row.text!==undefined){if(node.textContent!==String(row.text))node.textContent=String(row.text);}","if(row.text!==undefined){const value=String(row.text);node._text??=node.firstChild;if(node._text){if(node._text.data!==value)node._text.data=value;}else if(node.textContent!==value){node.textContent=value;node._text=node.firstChild;}}"),
    ] {source=crate::active::events::replace_once(&source,from,to)?;}
    Ok(source)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn covered_token_edits_match_fresh_rows_and_refuse_stale_and_excess_work() {
        let compiled = contract::compile(
            "component App\n  state count = 0\n  view\n    column\n      text `${count}`\n",
        )
        .unwrap();
        let mut plan = Plan::new(&compiled);
        plan.facts.development = true;
        plan.facts.binding_graph.set(true);
        let view = hidden(
            &plan,
            0,
            &Scope::default(),
            ",inert:covered",
            false,
            "sample()".into(),
            &mut Default::default(),
        )
        .unwrap();
        for seed in ["", "stale", "excess", "cold-mount"] {
            let view = if seed == "cold-mount" {
                crate::events::replace_once(&view, "visible||", "visible||!regionCache.size||")
                    .unwrap()
            } else {
                view.clone()
            };
            let runtime = if seed == "excess" {
                assert_eq!(RUNTIME.matches("const value=compute();").count(), 2);
                RUNTIME.replace(
                    "const value=compute();",
                    "const value=(compute(),compute());",
                )
            } else {
                RUNTIME.into()
            };
            let edit = include_str!("host-edit.js");
            let edit = if seed == "stale" {
                crate::events::replace_once(
                    edit,
                    "node.setAttribute('style',value+node._hostStyleSuffix);",
                    "",
                )
                .unwrap()
            } else {
                edit.into()
            };
            let script = format!(
                r#"{EQUALITY}{runtime}
const $work={{}},hostStyles={{0:'blue'}},hidden=false;let hostSites=[],covered=false,k='',n=0,s0=0,visits=0,writes=0;
let nodes,hostApplied=0,hostStamp=1;
const self={{}},r={{contains:node=>node.isConnected,querySelectorAll:()=>nodes}};
{edit}
function hostAdvance(){{hostApplied++;}}
function sample(){{return Array.from({{length:n}},(_,id)=>{{visits++;return {{id,text:'row '+id,attrs:{{'data-site':0,style:'!'}}}};}});}}
const view=()=>{{s0=n;return {view};}};
for(const size of [8,64])for(const phase of ['warm','cold','delayed']){{bindingCache.clear();regionCache.clear();hostStyles[0]='blue';visits=0;covered=phase!=='warm';
 n=phase==='delayed'?0:size;if(view().length!==(covered?0:n))process.exit(3);
 n=size;if(covered&&view().length)process.exit(3);covered=false;
 if(view().length!==n)process.exit(3);covered=true;
 const rows=view();nodes=rows.map(row=>{{
   const node={{isConnected:true,dataset:{{site:'0'}},style:'',getAttribute(){{return this.style}},setAttribute(_,value){{this.style=value;writes++}}}};
   hostBindStyle(node,0,row.attrs.style);return node;
 }});
 const start=performance.now(),before=visits;writes=0;hostSetTokens({{0:'red'}},[]);
 if(nodes.some(node=>node.style!=='red!'))process.exit(1);
 for(let i=0;i<8;i++)view();
 if(before!==n||visits!==before||writes!==n)process.exit(2);
 console.log(JSON.stringify({{n,phase,visits:visits-before,writes,ms:performance.now()-start}}));
 for(const node of nodes)node.isConnected=false;}}
"#
            );
            let output = std::process::Command::new("bun")
                .args(["-e", &script])
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(match seed {
                    "" => 0,
                    "stale" => 1,
                    "excess" => 2,
                    _ => 3,
                }),
                "{seed}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            eprintln!(
                "covered token acceptance {seed:?}: {}{}",
                output.status,
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }
    #[test]
    fn covered_text_read_matches_fresh_with_one_changed_walk_and_no_repeat_work() {
        let compiled = contract::compile(
            "component App\n  state count = 0\n  view\n    column\n      text `${count}`\n",
        )
        .unwrap();
        let mut plan = Plan::new(&compiled);
        plan.facts.development = true;
        plan.facts.binding_graph.set(true);
        let view = hidden(
            &plan,
            0,
            &Scope::default(),
            ",inert:covered",
            false,
            "sample()".into(),
            &mut Default::default(),
        )
        .unwrap();
        for seed in ["", "stale-read", "excess"] {
            let hook =
                "||(typeof hostReading!=='undefined'&&hostReading&&regionCache.has(id+'|'+key))";
            assert_eq!(view.matches(hook).count(), 1);
            let view = if seed == "stale-read" {
                view.replace(hook, "")
            } else {
                view.clone()
            };
            let runtime = if seed == "excess" {
                RUNTIME.replace(
                    "const value=compute();",
                    "const value=(compute(),compute());",
                )
            } else {
                RUNTIME.into()
            };
            let script = format!(
                r#"{EQUALITY}{runtime}
const $work={{}},hostStyles={{0:''}},k='';let covered=false,hostReading=false,s0=0,n=0,visits=0;
function sample(){{return Array.from({{length:n}},(_,id)=>{{visits++;return {{text:String(s0),attrs:{{'data-site':0,style:''}}}};}});}}
const view=()=>{view};
for(n of [8,64]){{bindingCache.clear();regionCache.clear();covered=false;s0=0;view();covered=true;s0=1;
 const start=performance.now(),before=visits;view();if(visits!==before)process.exit(3);
 hostReading=true;const actual=view(),changed=visits-before;
 const fresh=sample();if(JSON.stringify(actual)!==JSON.stringify(fresh))process.exit(1);
 const after=visits;for(let i=0;i<8;i++)view();hostReading=false;
 if(changed>n||visits!==after)process.exit(2);
 console.log(JSON.stringify({{n,changed,repeat:visits-after,ms:performance.now()-start}}));}}
"#
            );
            let output = std::process::Command::new("bun")
                .args(["-e", &script])
                .output()
                .unwrap();
            assert_eq!(
                output.status.success(),
                seed.is_empty(),
                "{seed}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            eprintln!(
                "covered read law {seed:?}: {} {}",
                output.status,
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }
    #[test]
    fn cache_refusal_requires_one_rollback_anchor() {
        assert!(rollback("function putBack(saved){", false).is_ok());
        assert!(rollback("restore(saved);turn.error=error;", true).is_ok());
        for source in ["", "function putBack(saved){function putBack(saved){"] {
            assert!(rollback(source, false).is_err());
            assert!(rollback(source, true).is_err());
        }
    }
    #[test]
    fn seeded_binding_hooks_require_each_anchor_once() {
        let source = crate::control_emission::row_runtime();
        let pins = "if(row.pins)pinChildren(node,row);";
        let placement = crate::control_emission::ROW_PLACEMENT;
        assert!(dom(&source, true, pins, true, placement).is_ok());
        for from in [
            "const old=new Map(Array.from(parent.children,n=>[n.dataset.k,n]));",
            "function patch(parent,rows){",
            "for(const row of rows){let node=",
            "old.delete(row.key);if(!node)",
            "node._press=row.press;",
        ] {
            for to in [String::new(), from.repeat(2)] {
                assert!(dom(&source.replace(from, &to), true, pins, true, placement).is_err());
            }
        }
    }
}

pub(crate) fn runtime(scoped: bool) -> Result<String, String> {
    if !scoped {
        return Ok(RUNTIME.into());
    }
    scoped_runtime(RUNTIME)
}

pub(crate) fn region_store(flat: bool) -> String {
    let args = if flat { "site,key" } else { "" };
    format!(
        "regionCache.set(identity,{{inputs,value,scope:captured.scope,memberInputs:inputs,members:members?members({args}):[]}});"
    )
}
fn scoped_runtime(source: &str) -> Result<String, String> {
    let mut runtime = source.to_owned();
    for (from,to,count) in [
        ("return old.value;","{scopeKeep(identity,old.scope);return old.value;}",2),
        ("const value=compute();","const captured=String(id).startsWith('binding:')?{value:compute()}:scopeCapture(identity,compute),value=captured.value;",2),
        ("{inputs,value}","{inputs,value,scope:captured.scope}",2),
        ("if(!visible)return old?.value||[];","if(!visible){const covered=members?scopeCovered(identity,old,version,members):old;scopeKeep(identity,covered?.scope);return covered?.value||[];}",1),
    ]{if runtime.matches(from).count()!=count{return Err(format!("binding scope hook needs {count} copies: {from}"))}runtime=runtime.replace(from,to);}
    hooks(&runtime, &[
        (
            "const identity=id+'|'+key,old=bindingCache.get(identity);",
            "const identity=id+'|'+key;scopeUse('b',identity);const old=bindingCache.get(identity);",
        ),
        (
            "const identity=id+'|'+key,old=regionCache.get(identity);",
            "const identity=id+'|'+key;scopeUse('r',identity);const old=regionCache.get(identity);",
        ),
        (
            "regionCache.set(identity,{inputs,value,scope:captured.scope});",
            &region_store(false),
        ),
        ("const inputs=version();if(old&&", "const inputs=version();if(old&&!old.invalid&&"),
    ])
}

const SCOPE_INSTANCE_HOOKS:&[(&str,&str)]=&[
    ("routeSeen=new Set()","routeSeen=scopeNew(),acceptedScope=null"),
    ("routeSeen.add(identity)","routeSeen.locals.add(identity)"),
    ("routeLocal(slot,key).value=value;","const local=routeLocal(slot,key);if(!cacheEqual(local.value,value)){local.value=value;bindingVersions[slot]++;}"),
];
const SCOPE_COMMIT_HOOKS: &[(&str, &str)] = &[
    (
        "for(const key of routeLocals.keys())if(!routeSeen.has(key))routeLocals.delete(key);",
        "scopeRetire(acceptedScope,routeSeen);acceptedScope=routeSeen;",
    ),
    (
        "instances:structuredClone(routeLocals)",
        "instances:structuredClone(routeLocals),bindingVersions:bindingVersions.slice()",
    ),
    (
        "routeLocals=saved.instances;",
        "routeLocals=saved.instances;bindingVersions=saved.bindingVersions;",
    ),
];
fn hooks(source: &str, rows: &[(&str, &str)]) -> Result<String, String> {
    let mut source = source.to_owned();
    for (from, to) in rows {
        source = crate::active::events::replace_once(&source, from, to)?;
    }
    Ok(source)
}

const MEMBER_EQUAL: &str = "inputs.length===old.memberInputs.length&&inputs.every((v,i)=>cacheEqual(v,old.memberInputs[i]))";
const MEMBER_EQUAL_FLAT: &str = "shapeSameInputs(inputs,old.memberInputs)";

fn membership_reader(source: &str, flat: bool, narrow: bool) -> Result<String, String> {
    let version = match (flat, narrow) {
        (true, true) => "version(site,key,true)",
        (true, false) => "version(site,key)",
        (false, true) => "version(true)",
        (false, false) => return Ok(source.into()),
    };
    let equal = match (flat, narrow) {
        (true, true) => "shapeSameInputs(inputs,old.memberInputs.slice(old.memberInputs.length-inputs.length))",
        (true, false) => MEMBER_EQUAL_FLAT,
        _ => "inputs.every((v,i)=>cacheEqual(v,old.memberInputs[old.memberInputs.length-inputs.length+i]))",
    };
    let accept = if narrow {
        "{cacheMembership(old,inputs);return old;}"
    } else {
        "return old;"
    };
    let source = hooks(
        source,
        &[
            ("version()", version),
            (
                &format!("if({MEMBER_EQUAL})return old;"),
                &format!("if({equal}){accept}"),
            ),
        ],
    )?;
    if flat {
        hooks(
            &source,
            &[
                (
                    "scopeCovered(identity,old,version,members)",
                    "scopeCovered(identity,old,version,members,site,key)",
                ),
                ("members()", "members(site,key)"),
            ],
        )
    } else {
        Ok(source)
    }
}

pub(crate) fn scope_runtime(
    plan: &Plan,
    runtime: &str,
    slots: usize,
    covered: bool,
) -> Result<String, String> {
    let mut membership = String::new();
    if covered {
        let narrow = plan.facts.member_version.get();
        membership = membership_reader(
            include_str!("binding-members.js"),
            plan.facts.flat_view.get(),
            narrow,
        )?;
        if narrow {
            membership.push_str(concat!(
                "function cacheMembership(entry,inputs){const previous=entry.memberInputs;if(previous.length===inputs.length&&inputs.every((v,i)=>v===previous[i]))return;",
                "cacheUndo?.push([Object.assign,entry,{memberInputs:previous}]);entry.memberInputs=inputs;}"
            ));
        }
        if plan.facts.member_collection.get() && crate::viewport_list::enabled(plan) {
            membership = viewport_members(&membership)?;
        }
    }
    Ok(format!(
        "{}{}let bindingVersions=Array({slots}).fill(0);{}",
        crate::shapes::arguments(
            plan,
            include_str!("binding-scopes.js").into(),
            crate::shapes::SCOPE
        )?,
        membership,
        hooks(runtime, SCOPE_INSTANCE_HOOKS)?
    ))
}
pub(crate) fn scope_wire(plan: &Plan, script: &str) -> Result<String, String> {
    if plan.facts.covered_regions.get() || crate::commands::transactional(plan) {
        hooks(script, SCOPE_COMMIT_HOOKS)
    } else {
        let script = crate::active::events::replace_once(
            script,
            "function turn(body){",
            "function turn(body){routeSeen=scopeNew();",
        )?;
        hooks(&script, SCOPE_COMMIT_HOOKS)
    }
}

const PRUNED_CHILD: &str = "if(id.startsWith('n'))next.entries.delete('b|'+id);else{const entry=regionCache.get(id);if(entry)regionCache.set(id,{...entry,scope:kept,invalid:true});}";

fn viewport_members(source: &str) -> Result<String, String> {
    crate::active::events::replace_once(
        source,
        PRUNED_CHILD,
        "const entry=regionCache.get(id);if(entry)regionCache.set(id,{...entry,scope:kept,invalid:true});else{next.entries.delete('b|'+id);if(viewportRegions.has(id)){bindingCache.delete(id);viewportForget(id);}}",
    )
}

#[cfg(test)]
#[path = "binding_members_tests.rs"]
mod membership_tests;

#[cfg(test)]
mod length_tests {
    use super::*;

    #[test]
    fn a_windowed_row_reaches_live_length_selection() {
        for virtualized in [false, true] {
            let compiled = contract::compile(&format!(
                r#"component Dimensions
  state wide = false
  action toggle
    wide = not wide
  view
    column
      button press=toggle
        text "Toggle"
      list virtualized={virtualized} height=64
        for row in [0] key=row
          box width=(wide ? "60px" : "30px") height=32
"#
            ))
            .expect("the length is the row's only live style");
            let plan = Plan::new(&compiled);
            assert!(
                reachable_length(&plan),
                "virtualized={virtualized}: a mounted row's bound length must select live style"
            );
        }
    }
}
