//! O(R) route-guard matching, sample indexing, and route-template view emission
//! for multi-route static web builds (LLP 1177.022 §4.3, LLP 1210.004 D3).

use crate::{census::Census, plan::Plan, projection, resource};
use exact_engine_api::host_seams::{vm, web_runtime::WebRunner as Runner};
use exact_plan::{Opcode, Stdlib, Value};
use std::collections::{BTreeMap, HashMap};

/// Pre-parsed route-name guard index for a plan.
/// Simple `top(router).name == "<lit>"` and `!= "<lit>"` guards resolve in O(1)
/// per route without running the VM or rebuilding the routing table per guard.
pub(crate) struct GuardMatcher {
    base_arms: BTreeMap<u32, usize>,
    eq_by_name: HashMap<String, Vec<u32>>,
    ne_by_name: HashMap<String, Vec<u32>>,
    complex: Vec<usize>,
}

impl GuardMatcher {
    pub(crate) fn for_plan<'a>(plan: &'a Plan<'_>) -> &'a Self {
        plan.facts
            .shared
            .guard_matcher
            .get_or_init(|| Self::build(plan))
    }

    fn build(plan: &Plan) -> Self {
        let mut base_arms = BTreeMap::new();
        let mut eq_by_name: HashMap<String, Vec<u32>> = HashMap::new();
        let mut ne_by_name: HashMap<String, Vec<u32>> = HashMap::new();
        let mut complex = Vec::new();
        let router = plan.router.map(|r| u64::from(r.0));
        for &(id, _) in super::name_guards(plan) {
            if let Some(router) = router {
                if let Some((is_eq, lit)) = simple_name_cmp(plan, plan.regions[id].subject, router)
                {
                    if is_eq {
                        base_arms.insert(id as u32, 1);
                        eq_by_name.entry(lit).or_default().push(id as u32);
                    } else {
                        base_arms.insert(id as u32, 0);
                        ne_by_name.entry(lit).or_default().push(id as u32);
                    }
                    continue;
                }
            }
            complex.push(id);
        }
        Self {
            base_arms,
            eq_by_name,
            ne_by_name,
            complex,
        }
    }

    pub(crate) fn has_complex(&self) -> bool {
        !self.complex.is_empty()
    }

    /// Region indices not settled by `base_arms` (empty when every region is a route-name guard).
    pub(crate) fn unsettled_regions(&self, plan: &Plan) -> Vec<usize> {
        (0..plan.regions.len())
            .filter(|id| !self.base_arms.contains_key(&(*id as u32)))
            .collect()
    }

    /// Computes `route_arms` for `route_name`, evaluating only complex guards (if any)
    /// against a single shared VM environment.
    pub(crate) fn select(
        &self,
        plan: &Plan,
        route_name: &str,
        runner: Option<&Runner<()>>,
    ) -> BTreeMap<u32, usize> {
        let mut selected = self.base_arms.clone();
        if let Some(ids) = self.eq_by_name.get(route_name) {
            for &id in ids {
                selected.insert(id, 0);
            }
        }
        if let Some(ids) = self.ne_by_name.get(route_name) {
            for &id in ids {
                selected.insert(id, 1);
            }
        }
        if !self.complex.is_empty() {
            if let Some(runner) = runner {
                self.eval_complex(plan, runner, &mut selected);
            }
        }
        selected
    }

    fn eval_complex(&self, plan: &Plan, runner: &Runner<()>, selected: &mut BTreeMap<u32, usize>) {
        let Ok(slots) = plan
            .slots
            .iter()
            .map(|s| {
                runner
                    .slot(plan.str(s.name))
                    .cloned()
                    .ok_or("Region root state is absent")
            })
            .collect::<Result<Vec<_>, _>>()
        else {
            return;
        };
        let strings = vm::intern(plan);
        let derives = plan
            .derives
            .iter()
            .map(|d| runner.derive(plan.str(d.name)).cloned())
            .collect::<Vec<_>>();
        let Ok(routing) = exact_engine_api::host_seams::routing(plan) else {
            return;
        };
        let env = vm::Env {
            demand: None,
            plan,
            strings: &strings,
            router: routing
                .as_ref()
                .map(|r| r as &dyn exact_engine_api::host_seams::RouterEval),
            format: None,
            geometry: None,
            slots: &slots,
            derives: &derives,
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
        for &id in &self.complex {
            if let Ok(out) = vm::eval(plan.code(plan.regions[id].subject), &env, &[]) {
                if let Value::Bool(value) = out.value {
                    selected.insert(id as u32, usize::from(!value));
                }
            }
        }
    }
}

/// Recognizes `[LoadSlot(router), Call(Top), Field(1), Str(s), Eq|Ne, Return]`
/// (or with `Str(s)` as the left operand) in O(1).
fn simple_name_cmp(plan: &Plan, code: exact_plan::Code, router: u64) -> Option<(bool, String)> {
    let mut ops = [None; 7];
    let mut len = 0usize;
    for inst in crate::vm_code::instructions(plan.code(code)) {
        if len >= 7 {
            return None;
        }
        ops[len] = Some(inst.ok()?);
        len += 1;
    }
    if len != 6 {
        return None;
    }
    let [a, b, c, d, e, f] = [ops[0]?, ops[1]?, ops[2]?, ops[3]?, ops[4]?, ops[5]?];
    if f.op != Opcode::Return || !matches!(e.op, Opcode::Eq | Opcode::Ne) {
        return None;
    }
    let is_eq = e.op == Opcode::Eq;
    let is_top_name = |x: crate::vm_code::Instruction,
                       y: crate::vm_code::Instruction,
                       z: crate::vm_code::Instruction| {
        x.op == Opcode::LoadSlot
            && x.args[0] == router
            && y.op == Opcode::Call
            && y.args[0] == Stdlib::Top as u64
            && z.op == Opcode::Field
            && z.args[0] == 1
    };
    if is_top_name(a, b, c) && d.op == Opcode::Str {
        return Some((
            is_eq,
            plan.str(exact_plan::StrId(d.args[0] as u32)).to_owned(),
        ));
    }
    if a.op == Opcode::Str && is_top_name(b, c, d) {
        return Some((
            is_eq,
            plan.str(exact_plan::StrId(a.args[0] as u32)).to_owned(),
        ));
    }
    None
}

/// Maps each route name to its first sample URL in `documents` in O(R) total time.
pub(crate) fn samples_by_name<'a>(
    plan: &'a Plan<'_>,
    documents: &'a [(String, String)],
) -> HashMap<&'a str, &'a str> {
    let mut out: HashMap<&'a str, &'a str> = HashMap::with_capacity(plan.routes.len());
    let table = plan.route_table();
    for (url, _) in documents {
        let path = url.split_once('?').map_or(url.as_str(), |(p, _)| p);
        let name = if let Some(index) = plan.literal_route_index(path) {
            Some(plan.str(plan.routes[index].name))
        } else {
            table.matches(url).and_then(|matched| {
                plan.routes
                    .iter()
                    .find(|r| plan.str(r.name) == matched.name)
                    .map(|r| plan.str(r.name))
            })
        };
        if let Some(name) = name {
            out.entry(name).or_insert(url.as_str());
        }
    }
    out
}

/// Maps a document URL to its route name in O(1) for literal routes, avoiding a Runner boot.
pub(crate) fn route_name_for_url<'a>(plan: &'a Plan<'_>, url: &str) -> Option<&'a str> {
    let path = url.split_once('?').map_or(url, |(p, _)| p);
    if let Some(index) = plan.literal_route_index(path) {
        return Some(plan.str(plan.routes[index].name));
    }
    let matched = plan.route_table().matches(url)?;
    plan.routes
        .iter()
        .find(|r| plan.str(r.name) == matched.name)
        .map(|r| plan.str(r.name))
}

/// Fast O(active-route-nodes) template view emission when a route template needs only
/// its view expression (no owned slots, no lowered inputs, no entry frames, no literal shapes).
#[allow(clippy::too_many_arguments)]
pub(crate) fn fast_template_view(
    lowered_base: &Plan,
    template_arms: BTreeMap<u32, usize>,
    census: &Census,
    instances: bool,
    whole_bindings: (bool, bool),
    whole_platforms_or_retained: bool,
    scalar_session: bool,
) -> Result<String, String> {
    let selected = lowered_base.fork_for_route(template_arms);
    selected
        .facts
        .length_stops
        .get_or_init(|| census.length_stops.clone());
    let (derives, bindings) = if whole_bindings == (false, false) {
        (false, false)
    } else {
        crate::bindings::selection(&selected)
    };
    selected.facts.derive_cache.set(derives);
    let binding_graph = bindings
        || (whole_platforms_or_retained
            && (resource::sources::platforms(&selected) || crate::mode::retained(&selected)));
    selected.facts.binding_graph.set(binding_graph);
    selected.facts.flat_view.set(false);
    if scalar_session {
        let _ = selected.facts.transactional.set(true);
    }
    let mut local = Census::default();
    local.length_stops = census.length_stops.clone();
    local.literal_regions = false;
    local.member_tables = Some(String::new());
    local.row_markup.clone_from(&census.row_markup);
    local.mixed = true;
    local.scheme_cookie = census.scheme_cookie.clone();
    let mut view = resource::view(&selected, None, None, &mut local, instances)?;
    if !local.refusals.is_empty() {
        return Err(format!("Route region: {:?}", local.refusals));
    }
    let view_helpers = selected.facts.expr_helpers.get();
    if instances {
        let scope = if binding_graph {
            "scopeNew()"
        } else {
            "new Set()"
        };
        view = format!("{{routeSeen={scope};return {view}}}");
    }
    let helpers = view_helpers.definitions(false, false)?;
    let row_tables = crate::markup::row::tables(&mut local);
    let tables = local.member_tables.as_deref().unwrap_or_default();
    let view_fns = local.view_functions.take();
    let code = &local.region_view_code;
    let body = if view.len() >= crate::chunk_api::HOIST_THRESHOLD_BYTES {
        format!("function $v(){{return {view};}}return $v;")
    } else {
        format!("return (()=>{view});")
    };
    Ok(format!(
        "/*hoist-body*/{tables}{row_tables}{helpers}{view_fns}{code}{body}"
    ))
}

/// Emits every route's template view and selection map in O(R) total time.
/// Returns `Ok(None)` when a declared route-frame marker is excluded by a route's arms
/// (signaling `regions::split` to keep the unsplit document).
pub(crate) fn emit_templates(
    plan: &Plan,
    literal_build: bool,
    documents: &[(String, String)],
    census: &Census,
) -> Result<
    Option<(
        BTreeMap<String, String>,
        BTreeMap<String, BTreeMap<u32, usize>>,
    )>,
    String,
> {
    let mut raw_templates = BTreeMap::new();
    let mut selections = BTreeMap::new();
    let matcher = GuardMatcher::for_plan(plan);
    let samples = samples_by_name(plan, documents);
    let short_circuits: Vec<u32> = if !literal_build {
        super::name_guards(plan)
            .iter()
            .filter_map(|&(id, sc)| sc.then_some(id as u32))
            .collect()
    } else {
        Vec::new()
    };
    let entry_frames: Vec<usize> = plan
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| crate::routes::entry_frame(plan, &n).then_some(i))
        .collect();
    let (lowered_raw, route_inputs) = crate::routes::lowered_inputs(plan, false);
    let mut lowered_base = Plan::new(&lowered_raw);
    crate::control::admission::hand(plan, &lowered_base);
    lowered_base.facts.route_inputs = route_inputs.clone();
    lowered_base
        .facts
        .authored_tab_keys
        .clone_from(&plan.facts.authored_tab_keys);
    lowered_base
        .facts
        .length_stops
        .get_or_init(|| census.length_stops.clone());
    let _ = crate::bindings::dead_length_arms(&lowered_base);
    let _ = crate::height_drag::releases(&lowered_base);
    let whole_bindings = crate::bindings::selection(&lowered_base);
    let whole_platforms_or_retained =
        resource::sources::platforms(&lowered_base) || crate::mode::retained(&lowered_base);
    let scalar_session = crate::routes::scalar_session_public(plan);
    let instances = crate::bindings::scoped(&lowered_base) || crate::routes::expanded(plan);
    let whole_shapes = crate::shapes::Shapes::select(&lowered_base, census);
    let has_shapes = (0..lowered_base.nodes.len()).any(|s| whole_shapes.site(s).is_some());
    let can_fast_view = !literal_build
        && crate::routes::stateful(plan)
        && route_inputs.is_empty()
        && entry_frames.is_empty()
        && !has_shapes
        && !plan.slots.iter().any(|s| plan.is_route_owned_slot(s))
        && !crate::routes::wrap_direct_handlers(&lowered_base, false)
        && !crate::commands::enabled(plan)
        && !crate::routes::split::selected(plan)
        && !plan.facts.drawings.enabled();
    if can_fast_view {
        crate::routes::admit(plan).map_err(|d| d.message)?;
    }
    for row in &plan.routes {
        let name = plan.str(row.name).to_string();
        let sample_url = *samples
            .get(name.as_str())
            .ok_or_else(|| format!("No cold sample for route {name}"))?;
        let selected = if matcher.has_complex() {
            let runner = projection::boot(exact_plan::Plan::clone(plan), sample_url)
                .map_err(|d| d.message)?;
            matcher.select(plan, &name, Some(&runner))
        } else {
            matcher.select(plan, &name, None)
        };
        let mut template_arms = selected.clone();
        for &id in &short_circuits {
            template_arms.remove(&id);
        }
        if !entry_frames.is_empty() {
            let check = plan.fork_for_route(template_arms.clone());
            if entry_frames.iter().any(|&i| {
                let n = check.node(exact_plan::NodesId(i as u32));
                !super::included(&check, n.parent, n.arm)
            }) {
                return Ok(None);
            }
        }
        let view = if can_fast_view {
            fast_template_view(
                &lowered_base,
                template_arms,
                census,
                instances,
                whole_bindings,
                whole_platforms_or_retained,
                scalar_session,
            )?
        } else {
            let selected_plan = plan.fork_for_route(template_arms);
            let mut local = Census::default();
            local.length_stops = census.length_stops.clone();
            local.literal_regions = literal_build;
            local.member_tables = (!literal_build).then(String::new);
            local.row_markup.clone_from(&census.row_markup);
            local.mixed = true;
            local.scheme_cookie = census.scheme_cookie.clone();
            let mut page = projection::Page::default();
            crate::routes::script(&selected_plan, &mut page, &mut local)?;
            if !local.refusals.is_empty() {
                return Err(format!("Route {name} region: {:?}", local.refusals));
            }
            let view = &page.activation[page.activation_view.ok_or("selected route view")?];
            let helpers = page.view_helpers.definitions(false, false)?;
            let row_tables = crate::markup::row::tables(&mut local);
            let tables = local.member_tables.as_deref().unwrap_or_default();
            let view_fns = local.view_functions.take();
            let code = &local.region_view_code;
            let body = if view.len() >= crate::chunk_api::HOIST_THRESHOLD_BYTES {
                let expr = view.strip_prefix("()=>").unwrap_or(view);
                format!("function $v(){{return {expr};}}return $v;")
            } else {
                format!("return ({view});")
            };
            format!("/*hoist-body*/{tables}{row_tables}{helpers}{view_fns}{code}{body}")
        };
        raw_templates.insert(name.clone(), view);
        selections.insert(name, selected);
    }
    Ok(Some((raw_templates, selections)))
}

// A pattern document knows its route name even when its parameters and query
// are supplied by the URL that opens it.
pub(crate) fn only_route_names(plan: &Plan, gate: exact_plan::Code, router: u64) -> bool {
    use exact_plan::{Opcode, Stdlib};
    let is_top =
        |op: crate::vm_code::Instruction| op.op == Opcode::Call && op.args[0] == Stdlib::Top as u64;
    let is_router =
        |op: crate::vm_code::Instruction| op.op == Opcode::LoadSlot && op.args[0] == router;
    let is_name = |op: crate::vm_code::Instruction| op.op == Opcode::Field && op.args[0] == 1;
    let instructions = |code| crate::vm_code::instructions(plan.code(code)).map(Result::unwrap);
    let mut pending = vec![gate];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(body) = pending.pop() {
        if !seen.insert((body.offset, body.len)) {
            continue;
        }
        let mut ops = instructions(body).peekable();
        while let Some(op) = ops.next() {
            if is_router(op) && !(ops.next().is_some_and(is_top) && ops.next().is_some_and(is_name))
            {
                return false;
            }
            if op.op == Opcode::LoadDerive {
                let body = plan.derives[op.args[0] as usize].body;
                let mut derive = instructions(body);
                let projects_name = ops.peek().copied().is_some_and(is_name)
                    && derive.next().is_some_and(is_router)
                    && derive.next().is_some_and(is_top)
                    && derive.next().is_some_and(|op| op.op == Opcode::Return);
                if !projects_name {
                    pending.push(body);
                }
            }
        }
    }
    true
}
