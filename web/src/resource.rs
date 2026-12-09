//! The asynchronous slice is held to Engine::deliver until LLP 1172.011 step 3a.
pub(crate) use crate::expr::expr;
use crate::expr::{lower, Scope};
use crate::projection::props;
use crate::{active, census::Census, plan::Plan, projection::Page};
use exact_kernel::PropId;
use exact_plan::{ArmsId, BindingKind, Code, NodesId, RegionsId};
type Checked<T> = Result<T, String>;
mod nodes;
mod regions;
#[path = "view-arms.rs"]
mod view_arms;
pub(crate) fn quote(s: &str) -> String {
    crate::sanitize::escape_inline_script(&serde_json::to_string(s).unwrap())
}
pub(crate) fn link_color(plan: &Plan, b: &exact_plan::BindingsRow, tag: &str) -> bool {
    b.id == exact_kernel::StyleId::TextColor as u16
        && tag == "a"
        && !matches!(
            crate::lowering::lower(plan, b.expr).map(|e| e.value),
            Ok(crate::lowering::Expr::Text(_))
        )
}
pub(crate) fn live(plan: &Plan, snapshot: bool) -> bool {
    !snapshot
        && (crate::window_mode::enabled(plan)
            || independent_live(plan)
            || extended_events(plan) && !active::form(plan))
}
fn extended_events(plan: &Plan) -> bool {
    crate::active::events::extended_events(
        plan.view_nodes().map(|(_, node)| node),
        plan.view_handlers().map(|h| h.event),
    )
}
fn independent_turns(plan: &Plan) -> bool {
    crate::list_window::enabled(plan)
        || crate::derive::needs_transaction(plan)
        || crate::mode::changing(plan)
        || props::live(plan)
        || crate::projection::nodes::discrete_control(plan)
        || crate::projection::nodes::controlled(plan)
            && (!plan.resources.is_empty()
                || (!plan.handlers.is_empty()
                    || !plan.timers.is_empty()
                    || !plan.mutations.is_empty()
                    || crate::slate_settlement::needs_transactional(plan))
                    && !crate::active::admits_text_plan(plan))
        || crate::commands::enabled(plan)
        || plan.facts.drawings.enabled()
        || crate::active::events::hover(plan)
        || crate::admission::clock::enabled(plan)
        || !plan.mutations.is_empty()
        || crate::slate_settlement::needs_transactional(plan)
        || !plan.list_maxima.is_empty()
            && crate::active::writable(plan)
                .iter()
                .any(|&id| crate::list_maximum::contains(plan, plan.slots[id as usize].ty))
}
fn turns(plan: &Plan) -> bool {
    independent_turns(plan) || extended_events(plan)
}
pub(crate) fn ordinary_live(plan: &Plan) -> bool {
    independent_live(plan) || extended_events(plan)
}
fn independent_live(plan: &Plan) -> bool {
    independent_turns(plan)
        || !plan.resources.is_empty()
        || crate::routes::enabled(plan)
        || crate::active::events::reach::enabled(plan)
}
/// Whether the page runs each action as a transactional turn (several writes, forced refreshes,
/// failures with a reason): mutations, deadlines, list edges, GraphQL reads and web sign-in.
pub(crate) fn transactional(plan: &Plan) -> bool {
    *plan
        .facts
        .transactional
        .get_or_init(|| transactional_fact(plan))
}
pub(crate) fn shadow_binding(b: &exact_plan::BindingsRow) -> bool {
    b.kind == BindingKind::Style && b.id == exact_kernel::StyleId::BoxShadow as u16
}
pub(crate) fn live_shadow_binding(plan: &Plan, b: &exact_plan::BindingsRow) -> bool {
    shadow_binding(b) && crate::active::reads_state(plan, b.expr)
}
pub(crate) fn has_live_style(plan: &Plan) -> bool {
    plan.view_bindings()
        .any(|b| live_shadow_binding(plan, &b) || crate::bindings::live_length(plan, &b))
}
fn transactional_fact(plan: &Plan) -> bool {
    crate::height_drag::releases(plan)
        || plan.facts.local_style_turn()
        || crate::window_mode::enabled(plan)
        || turns(plan)
        || (crate::projection::nodes::controlled(plan) && !crate::control::admission::outside(plan))
        || sources::platforms(plan)
        || crate::admission::auth::declared(plan)
        || sources::keyed(plan)
        || plan
            .resources
            .iter()
            .any(|r| sources::graphql(plan).any(|name| name == plan.str(r.source)))
        || plan
            .slots
            .iter()
            .any(|s| s.owner.is_some() && sources::delayed(plan, s))
        || plan.view_handlers().any(|h| {
            matches!(
                h.event,
                exact_plan::EventKind::Reachend | exact_plan::EventKind::Navigate
            )
        })
        || crate::slate_settlement::needs_transactional(plan)
        // Any reachable action with AbortTurn, Emit, or CollectionWrite requires transactional
        // turn() rollback wrapping (`LLP 1229.004` D1.1).
        || plan.actions.iter().any(|a| {
            exact_runner::vm::instructions(plan.code(a.body)).any(|ins| {
                ins.is_ok_and(|i| {
                    matches!(
                        i.op,
                        exact_plan::Opcode::AbortTurn
                            | exact_plan::Opcode::Emit
                            | exact_plan::Opcode::CollectionWrite
                    )
                })
            })
        })
}
pub(crate) use crate::mutation::guarded;
#[path = "sources.rs"]
pub(crate) mod sources;
pub(crate) use sources::decode;
pub(crate) fn key_expr(plan: &Plan, code: Code, scope: &Scope) -> Checked<String> {
    let value = lower(plan, code, scope)?;
    Ok(if guarded(plan, Some(code)) {
        plan.facts.expr_finite.set(true);
        format!("finite({value},'key')")
    } else {
        value
    })
}
pub(crate) fn children(
    plan: &Plan,
    parent: Option<NodesId>,
    arm: Option<ArmsId>,
    census: &mut Census,
) -> Checked<String> {
    view(plan, parent, arm, census, false)
}

pub(crate) fn repeat_keys_qualified(plan: &Plan, instances: bool) -> bool {
    let joined = crate::routes::joined(plan);
    if joined && !crate::expr::indexed(plan) {
        instances
    } else {
        crate::bindings::scoped(plan)
            || plan
                .slots
                .iter()
                .any(|s| s.owner.is_some() && (joined || sources::delayed(plan, s)))
    }
}

pub(crate) fn view(
    plan: &Plan,
    parent: Option<NodesId>,
    arm: Option<ArmsId>,
    census: &mut Census,
    instances: bool,
) -> Checked<String> {
    let mut scope = arm.map(|a| Scope::at_arm(plan, a)).unwrap_or_default();
    scope.turns = census.development || transactional(plan);
    scope.guarded_resource = !scope.turns && crate::expr::dataset::guarded_dataset_resources(plan);
    scope.flat = plan.facts.flat_view.get();
    scope.instances = scope.flat && instances;
    scope.qualified_keys = repeat_keys_qualified(plan, instances);
    let split = crate::routes::split::active(plan, census);
    regions::nested(plan, parent, arm, census, &scope, split)
}
// A container made solely of visit rows shares their collective inertness.
pub(crate) fn navigation_shell(plan: &Plan, id: NodesId) -> bool {
    fn visits(plan: &Plan, parent: Option<NodesId>, arm: Option<ArmsId>) -> Option<bool> {
        let mut found = false;
        let (nodes, regions) = plan.plan_view().node_and_region_indices(parent, arm);
        for &nid in nodes {
            if !plan.node(NodesId(nid as u32)).bindings.iter().any(|b| {
                plan.binding(b).kind == BindingKind::Prop
                    && plan.binding(b).id == PropId::NavigationKey as u16
            }) {
                return None;
            }
            found = true;
        }
        for &rid in regions {
            let selected = plan.route_arm(rid as u32);
            for (n, &arm) in plan.region_arms(RegionsId(rid as u32)).iter().enumerate() {
                if plan.baked_arm(arm) && selected.is_none_or(|selected| selected == n) {
                    found |= visits(plan, None, Some(arm))?;
                }
            }
        }
        Some(found)
    }
    plan.node(id).handlers.len == 0
        && !plan.node(id).bindings.iter().any(|b| {
            plan.binding(b).kind == BindingKind::Prop
                && plan.binding(b).id == PropId::NavigationKey as u16
        })
        && visits(plan, Some(id), plan.node_arm(id)) == Some(true)
}
pub(crate) fn outlet_key(plan: &Plan) -> Option<Code> {
    // A covered entry is inert, as the scene reads it: its navigation key is not its outlet's.
    let key = |n: &exact_plan::NodesRow, id: PropId| {
        n.bindings
            .iter()
            .map(|b| plan.binding(b))
            .find(|b| b.kind == BindingKind::Prop && b.id == id as u16)
    };
    plan.nodes
        .iter()
        .find(|n| key(n, PropId::NavigationBack).is_some())
        .and_then(|n| key(&n, PropId::NavigationKey))
        .map(|binding| binding.expr)
}

// Pane properties can read expressions declared outside the pane. Their
// resource inputs belong to the pane even when none of its arms read them.
pub(crate) fn pane_inputs(plan: &Plan, site: usize) -> Option<Code> {
    if plan.resources.is_empty() || !crate::routes::split::pane(plan, site) {
        return None;
    }
    outlet_key(plan).filter(|&code| {
        active::walk(plan, vec![code]).iter().any(|i| {
            i.op.operands()
                .contains(&exact_plan::Operand::Idx("resources"))
        })
    })
}

pub(crate) fn slots<'a>(plan: &'a Plan) -> &'a [u32] {
    if let Some(cold) = &plan.facts.cold_region {
        &cold.slots
    } else {
        plan.facts.slots.get_or_init(|| active::reached(plan))
    }
}
pub(crate) const RUNTIME: &str = include_str!("resource.js");
pub(crate) fn each_runtime(plan: &Plan, source: &str, flat: bool) -> Checked<String> {
    let hook = crate::active::events::replace_once;
    let mut each = source.to_owned();
    let mut emit = "return emit(v,id+':'+ordinal);";
    if flat {
        each = hook(&each, "rows,key,emit)", "rows,key,emit,site)")?;
        each = hook(&each, "key(v)", "key(v,site)")?;
        let named = "return emit(v,id+':'+ordinal,site);";
        each = hook(&each, emit, named)?;
        emit = named;
    }
    if crate::projection::nodes::scoped_ids(plan) {
        each = hook(&each, "function each(", "const $ids=[];function each(")?;
        each = hook(
            &each,
            emit,
            &format!("$ids.push(id+':'+ordinal);try{{{emit}}}finally{{$ids.pop();}}"),
        )?;
    }
    Ok(each)
}

pub(crate) fn request_mount(template: &str, plan: &Plan) -> Checked<String> {
    let requests = !plan.mutations.is_empty()
        || plan
            .resources
            .iter()
            .any(|row| !sources::platform(plan, row));
    let admission = if requests {
        "if(!r.isConnected)return 'OwnerGone';"
    } else {
        ""
    };
    crate::active::events::replace_once(template, "/*resource.mount*/", admission)
}

pub(crate) fn script(plan: &Plan, page: &mut Page, census: &mut Census) -> Checked<()> {
    if crate::routes::enabled(plan) || census.development && plan.router.is_some() {
        crate::routes::script(plan, page, census)?;
        return Ok(());
    }
    if census.development || transactional(plan) {
        crate::mutation::script(plan, page, census, census.development, None)?;
        return Ok(());
    }
    if plan.router.is_some() || !plan.mutations.is_empty() {
        return Err("resource routes or mutations".into());
    }
    let mut js = crate::expr::SCRIPT_START.to_owned();
    js.push_str("const r=document.currentScript.parentElement;");
    let extended = sources::extended(plan);
    let maximum_start = js.len();
    for (id, index) in slots(plan).iter().enumerate() {
        census.record(format!("slot {index}"), "script");
        let init = sources::initial(plan, *index, census);
        js.push_str(&format!("let s{id}={init};"));
    }
    if let Some(initializers) = sources::root_initializers(plan, census) {
        js.push_str(&initializers);
    }
    if extended {
        js.push_str(&sources::helpers(plan));
    }
    js.push_str("function scalar(v,t){if(typeof v!==t||(t==='number'&&!Number.isFinite(v)))throw Error('shape');return v}function array(v){if(!Array.isArray(v))throw Error('shape');return v}");
    if !extended && sources::has_record(plan) {
        js.push_str("function record(v,f){if(!v||typeof v!=='object'||Array.isArray(v))throw Error('shape');return f.map(([n,d])=>{if(!Object.hasOwn(v,n))throw Error('shape');return d(v[n])})}");
    }
    js.push_str("const resources=[");
    for (id, r) in plan.resources.iter().enumerate() {
        let initial = sources::resource(plan, r)?;
        let fetch = plan
            .fetches
            .iter()
            .find(|f| plan.str(plan.sources[f.source.0 as usize].name) == plan.str(r.source))
            .ok_or("resource needs a declared source")?;
        let request = if sources::carried(plan, fetch) || !plan.str(fetch.body).is_empty() {
            if fetch.params.len != r.args.len {
                return Err("resource source argument count".into());
            }
            let args = sources::arguments(plan, r)?;
            format!("({})([{args}])", sources::request(plan, fetch)?)
        } else {
            let mut url = plan.str(fetch.url).to_string();
            if fetch.params.len != r.args.len {
                return Err("resource source argument count".into());
            }
            for (part, arg) in fetch.params.iter().zip(r.args.iter()) {
                let arg = crate::lowering::lower(plan, plan.arg(arg).expr)?;
                let crate::lowering::Expr::Text(value) = arg.value else {
                    return Err("resource request needs constant string arguments".into());
                };
                let encoded = value.bytes().fold(String::new(), |mut out, b| {
                    use std::fmt::Write;
                    if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                        out.push(b as char);
                    } else {
                        write!(out, "%{b:02X}").unwrap();
                    }
                    out
                });
                url = url.replace(
                    &format!("{{{}}}", plan.str(plan.fetch_parts[part.0 as usize].name)),
                    &encoded,
                );
            }
            format!(
                "({{method:{},url:{},body:'',headers:[]}})",
                quote(plan.str(fetch.method)),
                quote(&url)
            )
        };
        let gate = r
            .gate
            .iter()
            .map(|a| expr(plan, plan.arg(a).expr))
            .collect::<Checked<Vec<_>>>()?;
        // An absent gate state is unevaluated; false is the engine's sleeping state.
        let source = if extended {
            format!("source:{},", quote(plan.str(r.source)))
        } else {
            String::new()
        };
        let reset = if r.gate.len == 2 {
            format!("i:()=>{initial},u:1,")
        } else if !r.gate.is_empty() || !r.args.is_empty() {
            format!("i:()=>{initial},")
        } else {
            String::new()
        };
        let int_s = sources::int_schema_prop(plan, r.ty, Some(plan.str(fetch.pointer)));
        js.push_str(&format!("{{{source}{int_s}value:{initial},{reset}pending:false,failed:false,failure:null,gate:{},decode:v=>{},request:()=>{request}}},",crate::mutation::resource_gate(&gate,&initial),decode(plan,r.ty,&sources::selected(plan,fetch.pointer,"v"),extended.then(|| plan.str(r.name)))?));
        let key = format!("resource {id}");
        if !census.drops(&key) {
            census.record(key, "script");
        }
    }
    let guarded = guarded(plan, None) || crate::expr::dataset::guarded_dataset_resources(plan);
    // A resource gate that can feed itself settles inside a turn, as arithmetic does.
    let turned = guarded || crate::mutation::can_cycle_gates(plan);
    js.push_str(if turned {
        "];const k='';const view=()=>"
    } else {
        "];const k='';function render(){patch(r,"
    });
    js.push_str(&children(plan, None, None, census)?);
    js.push_str(if turned { ";" } else { ")} " });
    let template = request_mount(RUNTIME, plan)?;
    let runtime = crate::bindings::data_resource_patch(plan, &template)?;
    let template = crate::head::simple_patch(plan, &runtime, census)?;
    let mut runtime =
        crate::mutation::guard_gates(plan, each_runtime(plan, &template, false)?, false)?;
    runtime = sources::patch_int_json_scan(plan, runtime, false);
    if extended {
        runtime = runtime
            .replace(
                "catch{kind='Shape'}",
                "catch(error){kind='Shape';reply.message=error.message}",
            )
            .replace(
                "reply.message||'',",
                "reply.message?resources[entry.resource].source+': '+reply.message:'',",
            );
    }
    if turned {
        runtime = crate::expr::dataset::guard_resource_turn(plan, &mut js, runtime, guarded)?;
    }
    js.push_str(&page.cold.activation());
    let runtime = runtime.replace(
        "node.onclick=row.press||null;",
        &(page.cold.bind_action(plan, false) + "node.onclick=row.press||null;"),
    );
    let runtime = crate::number_rows::wire(plan, runtime, false)?;
    let runtime = crate::active::events::wire(plan, &runtime, "node.onclick=row.press||null;")?;
    let runtime = runtime.as_str();
    if plan.nodes.iter().enumerate().any(|(i, n)| {
        let nid = NodesId(i as u32);
        !n.handlers.is_empty()
            && crate::admission::repeated(plan, plan.node_parent(nid), plan.node_arm(nid))
    }) {
        js.push_str(&runtime.replace(
            "node.onclick=row.press||null;",
            "node._press=row.press;node._door=e=>r.contains(node)?(node._press(e),'Accepted'):'Dropped';node.onclick=row.press?node._door:null;",
        ));
    } else {
        js.push_str(runtime);
    }
    if page.cold.actions() {
        js.push_str(if turned {
            "drain(verdict!=='Accepted');"
        } else {
            "drain();"
        });
    }
    js.push_str("})();</script>");
    census.handler_count(plan, census.emitted_handlers)?;
    js.insert_str(
        maximum_start,
        &crate::list_maximum::runtime(plan, false, crate::list_maximum::Carrier::Resource),
    );
    page.activation = crate::expr::script(plan, js, false, false, census)?;
    Ok(())
}

#[cfg(test)]
mod sources_tests {
    use crate as exact_static_web;
    include!("../tests/sources.rs");
}

#[cfg(test)]
mod requests_tests {
    use crate as exact_static_web;
    include!("../tests/sources-requests.rs");
}

#[cfg(test)]
mod status_tests {
    use crate as exact_static_web;
    include!("../tests/sources-status.rs");
}

#[cfg(test)]
mod item_tests {
    use crate as exact_static_web;
    include!("../tests/source_state.rs");
}
