//! Cold scalar regions and route templates share the existing emitted session.
use crate::{active, census::Census, plan::Plan, projection, resource};
use exact_plan::{Code, Opcode, RegionKind, Stdlib, Value};
use exact_runner::{vm, Runner};
use std::collections::{BTreeMap, BTreeSet};
#[path = "region_cold.rs"]
mod cold;
#[path = "region_drafts.rs"]
mod drafts;
#[path = "literal_regions.rs"]
pub(crate) mod literal;
#[path = "local_delivery.rs"]
mod local_delivery;
#[path = "press_rows.rs"]
mod press;
#[path = "scalar_region.rs"]
mod scalar;
use press::PressRows;
mod data_arms;
pub(crate) use data_arms::route_test;
mod data_library;
pub(crate) mod data_split;
mod eligibility;
mod loader;
mod name_guards;
#[cfg(test)]
pub(crate) use eligibility::REPEATED_MANIFEST;
use eligibility::*;
pub(crate) use eligibility::{
    admit_stack_entry, can_defer, data_eligible, eligible, own_selection, share_url, stack_views,
};
use loader::*;
use name_guards::*;
pub(crate) use name_guards::{route_candidates, selection, unmatched_name_guard, NameGuards};

type Files = BTreeMap<String, Vec<u8>>;
pub(crate) struct Document {
    pub activation: std::ops::Range<usize>,
    pub shape_bytes: usize,
    pub cold: crate::control::ColdControls,
    pub rebind_controls: bool,
    pub view: std::ops::Range<usize>,
    pub edits: Vec<Edit>,
    pub sites: BTreeMap<exact_plan::NodesId, bool>,
    pub covered: bool,
    pub pattern_shell: bool,
    pub deferred_href: bool,
    pub draft: Option<Draft>,
    /// The document was projected under its own route's arms only, so the split must
    /// replace its activation.
    pub own_selection: bool,
    /// The page links early control activation. The kernel adopting the live
    /// document leaves early mode as a cold session does: each queued control
    /// records its model, and nothing is delivered.
    pub early_controls: bool,
}

pub(crate) struct Draft {
    name: String,
    arms: BTreeMap<u32, usize>,
    timers: Vec<usize>,
}

impl Draft {
    pub(crate) fn settled(plan: &Plan, runner: &Runner<()>) -> Result<Self, String> {
        let name = route_name(runner)?;
        let arms = selection(plan, runner);
        let mut selected = plan.selection();
        selected.facts.route_arms = Some(arms.clone());
        let timers = cold_timers(&selected, runner, true);
        Ok(Self { name, arms, timers })
    }
}

pub(crate) struct Edit {
    range: std::ops::Range<usize>,
    source: String,
    body: Option<String>,
    covering: bool,
    route_url: bool,
}

impl Edit {
    pub(crate) fn at(start: usize, source: &str, body: Option<String>) -> Self {
        Self {
            range: start..start + source.len(),
            source: source.into(),
            body,
            covering: false,
            route_url: false,
        }
    }

    pub(crate) fn covering(start: usize, source: &str) -> Self {
        let mut edit = Self::at(start, source, Some(String::new()));
        edit.covering = true;
        edit
    }

    pub(crate) fn route_url(start: usize) -> Self {
        let mut edit = Self::at(start, "", None);
        edit.route_url = true;
        edit
    }

    pub(crate) fn template(
        start: usize,
        template: &str,
        source: &str,
        body: &str,
    ) -> Result<Self, String> {
        let mut matches = template.match_indices(source);
        let (offset, _) = matches
            .next()
            .filter(|_| matches.next().is_none())
            .ok_or_else(|| format!("Continuation template needs one {source:?} point"))?;
        Ok(Self::at(start + offset, source, Some(body.into())))
    }

    pub(crate) fn shift(&mut self, start: usize, bytes: usize) {
        if self.range.start >= start {
            self.range.start += bytes;
            self.range.end += bytes;
        }
    }
}

#[derive(Default)]
struct Handoff<'a> {
    literal_build: bool,
    redirects: bool,
    timers: bool,
    covering: bool,
    keep_covering: bool,
    route_url: &'a str,
    /// The route-to-template manifest, the module's first statement: the host reads it
    /// there and the continuation opens each later route's template by it.
    paths: &'a str,
}

fn continuation(
    script: &str,
    document: &Document,
    view: &str,
    live: &str,
    handoff: Handoff<'_>,
    local: bool,
) -> Result<String, String> {
    let end = script
        .strip_suffix("})();</script>")
        .ok_or("Continuation activation end")?
        .len();
    let mut at = crate::expr::SCRIPT_START.len();
    if !script.starts_with(crate::expr::SCRIPT_START) {
        return Err("Continuation activation opening".into());
    }
    let mut edits = document
        .edits
        .iter()
        .filter(|edit| !edit.covering || !handoff.keep_covering)
        .collect::<Vec<_>>();
    let start = document
        .view
        .start
        .checked_sub("const view=".len())
        .ok_or("Continuation view start")?;
    let definition = script
        .get(start..document.view.end)
        .filter(|text| text.starts_with("const view="))
        .ok_or("Continuation view definition")?;
    let view = Edit::at(start, definition, Some(view.into()));
    edits.push(&view);
    edits.sort_by_key(|edit| edit.range.start);
    let Handoff {
        literal_build,
        redirects,
        timers,
        covering,
        keep_covering: _,
        route_url,
        paths,
    } = handoff;
    let mut js = String::new();
    if !paths.is_empty() {
        js.push_str(&format!("const regionPaths={paths};"));
    }
    js.push_str("export default function({r,regionState,destination,regionInitial,regionFallback");
    js.push_str(if redirects { ",regionHints" } else { ",signal" });
    js.push_str(concat!(
        "}){",
        "let regionSetup=[];const regionListen=(target,...args)=>regionSetup?regionSetup.push(()=>target.addEventListener(...args)):target.addEventListener(...args),",
        "addEventListener=(...args)=>regionListen(window,...args);"
    ));
    for edit in edits {
        if script.get(edit.range.clone()) != Some(edit.source.as_str())
            || edit.range.start < at
            || edit.range.end > end
        {
            let point: String = edit.source.chars().take(64).collect();
            return Err(format!(
                "Continuation edit {point:?} is outside its emitted part at {}",
                edit.range.start
            ));
        }
        js.push_str(&script[at..edit.range.start]);
        if edit.route_url {
            js.push_str(route_url);
        } else {
            js.push_str(edit.body.as_deref().unwrap_or(live));
        }
        at = edit.range.end;
    }
    js.push_str(&script[at..end]);
    if redirects {
        js.push_str(include_str!("region-navigation.js"));
    }
    js.push_str(concat!(
        "regionViews.set(routeTop()[1],regionFactory(regionInitial[1]));",
        "regionViews.set(routeURL(destination).row.name,regionFactory(regionInitial[0]));",
    ));
    js.push_str(if document.rebind_controls {
        "let source=view();"
    } else {
        "const source=view();"
    });
    if literal_build {
        js.push_str(literal::PREPARE_CONTINUATION);
        js.push_str("signal.throwIfAborted();");
    } else if redirects {
        js.push_str(concat!(
            "return async (signal,fetchCode)=>{const {apply}=await regionPrepare(destination,regionOwner(source),signal,fetchCode);",
            "signal.throwIfAborted();return ()=>{",
        ));
    } else {
        js.push_str("signal.throwIfAborted();");
    }
    js.push_str("regionState.retire?.();");
    if timers {
        js.push_str(
            "if(regionState.clock){regionState.clock(T,clockKeys(),c.now());tick(T.map(t=>t.k));}",
        );
    }
    js.push_str(concat!(
        "const setup=regionSetup;regionSetup=null;for(const start of setup)start();",
        "published=nav;record=null;",
        "if(regionState.depart?.key)regionDepart.set(regionState.depart.key,{scope:routeScope,router:nav,focus:regionState.depart.focus,focusVisit:routeTop()[0],focusFrame:null,scroll:{visit:routeTop()[0],window:regionState.depart.window,nodes:[]}});",
        "patch(r,source);",
    ));
    if document.early_controls {
        js.push_str(crate::control::COLD_MODELS);
    }
    if document.rebind_controls {
        js.push_str("source=null;");
    }
    if !redirects {
        js.push_str("return ()=>{");
    }
    js.push_str("traversing='link';try{");
    js.push_str(if literal_build {
        "paint();"
    } else if redirects {
        "turn(apply);"
    } else {
        "routeInput(destination,r.querySelector('[data-route-navigate]'));"
    });
    if covering {
        js.push_str("if(verdict==='Accepted'&&regionState.needsCover)");
        js.push_str(&crate::output::covering_script_if(true));
    }
    js.push_str(if redirects {
        "}finally{traversing=false;}};};}"
    } else {
        "}finally{traversing=false;}};}"
    });
    if local {
        local_delivery::check(&js)?;
    }
    Ok(js)
}

/// Stores a chunk and returns its bare specifier, which only the document's import map
/// resolves: with no map, a held map or a refused one, its import fails before any fetch.
fn chunk(files: &mut Files, source: &str) -> String {
    let path = format!("regions/{}.js", crate::chunk_api::digest(source.as_bytes()));
    files.insert(path.clone(), source.as_bytes().to_vec());
    path
}

fn scalar_cold_script(
    plan: &Plan,
    timers: &[usize],
    document: &Document,
    press: bool,
    js: &str,
) -> cold::ColdScript {
    let entry = cold::cold_entry(press);
    let origin = crate::admission::clock::cold_origin(plan, timers);
    let recorder = document.cold.activation();
    let finish = if document.cold.actions() {
        "drain();"
    } else {
        ""
    };
    cold::ColdScript::inline(format!(
        "<script>(()=>{{const r=document.currentScript.parentElement,regionState={{slots:[]{entry}}};{origin}{recorder}{js}{finish}"
    ))
}

/// One cold document owns a region; the continuation owns navigation thereafter.
pub(crate) fn split(
    plan: &Plan,
    literal_build: bool,
    documents: &[(String, String)],
    links: &BTreeMap<String, Vec<String>>,
    scripts: &BTreeMap<String, Document>,
    files: &mut Files,
    census: &mut Census,
    import_map: &mut crate::chunk_api::ImportMap,
) -> Result<crate::native_route::SplitOutcome, String> {
    let url = census
        .shared_region_url
        .then(|| crate::routes::url_prelude(plan));
    let outcome = drafts::split_drafts(
        plan,
        literal_build,
        documents,
        links,
        scripts,
        files,
        census,
        import_map,
        url.as_deref(),
    )?;
    if let Some(url) = url {
        let replaced: BTreeSet<_> = outcome.scripted.iter().chain(&outcome.stripped).collect();
        for (file, document) in scripts.iter().filter(|(file, _)| !replaced.contains(file)) {
            if let Some(edit) = document.edits.iter().find(|edit| edit.route_url) {
                let at = document.activation.start + edit.range.start;
                files
                    .get_mut(file)
                    .ok_or("Missing full document")?
                    .splice(at..at, url.bytes());
            }
        }
    }
    Ok(outcome)
}

pub(crate) fn record_policies(
    _plan: &Plan,
    census: &mut Census,
    split: &crate::native_route::SplitOutcome,
    files: &Files,
    import_map: &crate::chunk_api::ImportMap,
) -> Result<(), String> {
    if let Some(regions) = &mut census.regions {
        regions["policies"] = crate::chunk_api::policies(
            &split.scripted,
            files,
            import_map,
            split.verified_template_modules,
        )?;
        #[cfg(test)]
        {
            regions["publication_work"]["index_visits"] = _plan.facts.route_index_work.get().into();
        }
    }
    Ok(())
}

fn navigate_handlers<'a>(
    plan: &'a Plan<'_>,
) -> impl Iterator<Item = &'a exact_plan::HandlersRow> + 'a {
    plan.handlers
        .iter()
        .filter(|h| h.event == exact_plan::EventKind::Navigate)
}

pub(super) fn forwards_link(plan: &Plan, handler: &exact_plan::HandlersRow) -> bool {
    crate::expr::navigation_hints(
        &Plan::new(plan),
        plan.action(handler.action).body,
        handler.args.len,
        &mut BTreeSet::new(),
    )
}

fn navigation(plan: &Plan, hints: &mut BTreeSet<String>) -> bool {
    let scope = Plan::new(plan);
    let mut redirects = false;
    for handler in navigate_handlers(plan) {
        let body = plan.action(handler.action).body;
        if vm::instructions(plan.code(body))
            .flatten()
            .any(|op| writes_router(plan, &op))
        {
            redirects |= !crate::expr::navigation_hints(&scope, body, handler.args.len, hints);
        }
    }
    redirects
}

pub(crate) fn redirects(plan: &Plan) -> bool {
    navigation(plan, &mut BTreeSet::new())
}

pub(crate) fn continues(plan: &Plan, runner: &Runner<()>) -> Result<bool, String> {
    let mut selected = plan.selection();
    selected.facts.route_arms = Some(selection(plan, runner));
    let timers = cold_timers(&selected, runner, false);
    let stack_views = stack_views(&selected);
    Ok(!stack_views.is_empty()
        || needs_router(&selected, &timers, &stack_views)
        || !scalar::script(&selected, runner, !timers.is_empty(), None, false, false)?
            .is_some_and(|js| js.is_empty()))
}

pub(crate) fn top(runner: &Runner<()>) -> Result<Value, String> {
    runner.route_top_value().ok_or_else(|| "region top".into())
}

fn route_name(runner: &Runner<()>) -> Result<String, String> {
    let Value::Record(fields) = top(runner)? else {
        return Err("region entry".into());
    };
    fields
        .get(1)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "region name".into())
}

pub(crate) fn evaluate(plan: &Plan, runner: &Runner<()>, code: Code) -> Result<Value, String> {
    evaluate_with(plan, runner, code, None).map(|v| v.value)
}

fn evaluate_with(
    plan: &Plan,
    runner: &Runner<()>,
    code: Code,
    demand: Option<&dyn vm::Demand>,
) -> Result<vm::Outcome, String> {
    with_evaluation(plan, runner, demand, |env| {
        vm::eval(plan.code(code), env, &[]).map_err(|e| format!("Region evaluation: {e:?}"))
    })?
}

fn with_evaluation<T>(
    plan: &Plan,
    runner: &Runner<()>,
    demand: Option<&dyn vm::Demand>,
    read: impl FnOnce(&vm::Env<'_>) -> T,
) -> Result<T, String> {
    let slots = plan
        .slots
        .iter()
        .map(|s| {
            runner
                .slot(plan.str(s.name))
                .cloned()
                .ok_or("Region root state is absent")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let strings = vm::intern(plan);
    let derives = plan
        .derives
        .iter()
        .map(|d| runner.derive(plan.str(d.name)).cloned())
        .collect::<Vec<_>>();
    let routing = plan.evaluation_router()?;
    let env = vm::Env {
        demand,
        plan,
        strings: &strings,
        router: routing.as_deref(),
        lists: None,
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
    Ok(read(&env))
}

struct TimerReads;

impl vm::Demand for TimerReads {
    fn read(&self, _: vm::Read, _: &vm::Env<'_>) {}

    fn derive(&self, id: u32, env: &vm::Env<'_>, pc: usize) -> Result<vm::Outcome, vm::Trap> {
        let value = env.derives[id as usize]
            .clone()
            .ok_or(vm::Trap::Malformed { pc })?;
        Ok(vm::Outcome {
            value,
            ..Default::default()
        })
    }
}

// A pattern document knows its route name even when its parameters and query
// are supplied by the URL that opens it.
fn only_route_names(plan: &Plan, gate: Code, router: u64) -> bool {
    let is_top = |op: vm::Instruction| op.op == Opcode::Call && op.args[0] == Stdlib::Top as u64;
    let is_router = |op: vm::Instruction| op.op == Opcode::LoadSlot && op.args[0] == router;
    let is_name = |op: vm::Instruction| op.op == Opcode::Field && op.args[0] == 1;
    let instructions = |code| vm::instructions(plan.code(code)).map(Result::unwrap);
    let mut pending = vec![gate];
    let mut seen = BTreeSet::new();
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

fn cold_timers(plan: &Plan, runner: &Runner<()>, dynamic_url: bool) -> Vec<usize> {
    if plan.timers.is_empty() {
        return Vec::new();
    }
    let varying_url = dynamic_url || !plan.query_params.is_empty();
    #[cfg(test)]
    let entry = match top(runner).expect("A cold timer belongs to a route") {
        Value::Record(fields) => fields[2].as_str().expect("A route has a URL").to_owned(),
        _ => panic!("A cold timer belongs to a route entry"),
    };
    let mut waiting = plan
        .timers
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let reads = false_gate_slots(
                plan,
                runner,
                t.gate,
                varying_url,
                #[cfg(test)]
                &entry,
            );
            (i, reads)
        })
        .collect::<Vec<_>>();
    let mut writers = written_slots(&active::walk(
        plan,
        node_codes(plan, true, &BTreeSet::new()),
    ));
    let mut live = vec![false; waiting.len()];
    // Only a timer reached from a true or unknown gate can write a slot.
    loop {
        let before = waiting.len();
        waiting.retain(|(i, reads)| {
            if reads
                .as_ref()
                .is_some_and(|reads| reads.is_disjoint(&writers))
            {
                return true;
            }
            let action = plan.action(plan.timers[*i].action);
            writers.extend(active::access(plan, action.body, Opcode::StoreSlot));
            live[*i] = true;
            false
        });
        if waiting.len() == before {
            break;
        }
    }
    live.into_iter()
        .enumerate()
        .filter_map(|(i, enabled)| enabled.then_some(i))
        .collect()
}

fn written_slots(ops: &[vm::Instruction]) -> BTreeSet<u32> {
    ops.iter()
        .filter(|op| op.op == Opcode::StoreSlot)
        .map(|op| op.args[0] as u32)
        .collect()
}

fn false_gate_slots(
    plan: &Plan,
    runner: &Runner<()>,
    gate: Code,
    varying_url: bool,
    #[cfg(test)] entry: &str,
) -> Option<BTreeSet<u32>> {
    #[cfg(test)]
    plan.facts.publication_work.record_timer_guard(entry);
    let result = evaluate_with(plan, runner, gate, Some(&TimerReads)).ok()?;
    if result.value != Value::Bool(false) {
        return None;
    }
    let router = plan.router.map(|id| u64::from(id.0));
    let stable_route = !varying_url || router.is_some_and(|id| only_route_names(plan, gate, id));
    let mut reads = BTreeSet::new();
    let mut track = |id| {
        if Some(id) == router {
            return stable_route;
        }
        reads.insert(id as u32);
        true
    };
    // Follow the loads the VM actually took through the guard. Settled derives
    // supply their values as usual and contribute their transitive dependencies.
    let known = result.reads.iter().all(|&(op, id)| match op {
        Opcode::LoadSlot => track(id),
        Opcode::LoadDerive => active::walk(plan, vec![plan.derives[id as usize].body])
            .iter()
            .all(|op| match op.op {
                Opcode::LoadSlot => track(op.args[0]),
                Opcode::LoadItem | Opcode::LoadIndex | Opcode::LoadBound | Opcode::LoadParam => {
                    false
                }
                Opcode::Call => op.args[0] != Stdlib::PerformanceNow as u64,
                _ => true,
            }),
        _ => false,
    });
    known.then_some(reads)
}

pub(crate) fn included(
    plan: &Plan,
    mut parent: Option<exact_plan::NodesId>,
    mut arm: Option<exact_plan::ArmsId>,
) -> bool {
    loop {
        while let Some(id) = arm {
            let rid = plan.arm(id).region;
            if !plan.baked_arm(id)
                || plan
                    .route_arm(rid.0)
                    .is_some_and(|n| plan.region_arms(rid).get(n) != Some(&id))
            {
                return false;
            }
            arm = plan.region_arm(rid);
        }
        let Some(id) = parent else {
            return true;
        };
        parent = plan.node_parent(id);
        arm = plan.node_arm(id);
    }
}
pub(crate) fn handlers(plan: &Plan) -> Vec<exact_plan::EventKind> {
    plan.nodes
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            let id = exact_plan::NodesId(*i as u32);
            included(plan, plan.node_parent(id), plan.node_arm(id))
        })
        .flat_map(|(_, n)| n.handlers.iter())
        .map(|h| plan.handler(h).event)
        .filter(|e| plan.facts.cold_region.is_none() || *e != exact_plan::EventKind::Navigate)
        .collect()
}
pub(crate) fn handler_count(plan: &Plan) -> usize {
    let count = &plan.facts.route_handlers;
    *count.get_or_init(|| handlers(plan).len())
}
pub(crate) fn codes(plan: &Plan) -> Vec<Code> {
    codes_for(plan, plan.facts.cold_region.is_some(), &BTreeSet::new())
}

fn codes_for(plan: &Plan, cold: bool, stack_views: &BTreeSet<usize>) -> Vec<Code> {
    let mut codes = node_codes(plan, cold, stack_views);
    if cold {
        codes.extend(
            plan.timers
                .iter()
                .flat_map(|timer| timer_codes(plan, timer)),
        );
    }
    codes
}

fn timer_codes(plan: &Plan, timer: &exact_plan::TimersRow) -> [Code; 3] {
    [timer.gate, timer.key, plan.action(timer.action).body]
}

fn node_codes(plan: &Plan, cold: bool, stack_views: &BTreeSet<usize>) -> Vec<Code> {
    let mut codes = Vec::new();
    for (i, n) in plan.nodes.iter().enumerate() {
        let nid = exact_plan::NodesId(i as u32);
        if !included(plan, plan.node_parent(nid), plan.node_arm(nid)) {
            continue;
        }
        codes.extend(n.bindings.iter().map(|b| plan.binding(b).expr));
        for h in n
            .handlers
            .iter()
            .map(|h| plan.handler(h))
            .filter(|h| !cold || h.event != exact_plan::EventKind::Navigate)
        {
            codes.push(plan.action(h.action).body);
            codes.extend(h.args.iter().map(|a| plan.arg(a).expr));
        }
    }
    for (id, region) in plan.regions.iter().enumerate() {
        let rid = exact_plan::RegionsId(id as u32);
        if included(plan, plan.region_parent(rid), plan.region_arm(rid)) {
            if !stack_views.contains(&id) && !plan.baked_arms().contains_key(&rid) {
                codes.push(region.subject);
            }
            codes.push(region.key);
        }
    }
    codes
}

#[cfg(test)]
#[path = "regions_continuation_tests.rs"]
mod continuation_tests;

#[cfg(test)]
#[path = "shared_document_tests.rs"]
mod shared_document_tests;
#[cfg(test)]
#[path = "regions_tests.rs"]
mod tests;
