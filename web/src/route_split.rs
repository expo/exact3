use crate::{plan::Plan, projection::props};
use exact_engine_api::host_seams::web_runtime::WebNodeRef as NodeRef;
use exact_engine_api::host_seams::web_runtime::WebRunner as Runner;
use exact_plan::Value;
use exact_plan::{Opcode, StrId};
use exact_scene_schema::PropId;

const SPLIT_MINIMUM_PX: u16 = 900;

pub(crate) fn pane(plan: &Plan, site: usize) -> bool {
    props::has_prop(plan, site, PropId::NavigationKey)
        && !props::has_prop(plan, site, PropId::NavigationBack)
}

fn literal<'a>(plan: &'a Plan, site: usize, property: PropId) -> Option<&'a str> {
    let binding = props::binding(plan, site, property)?;
    literal_value(plan, binding.expr)
}

pub(crate) fn literal_value(plan: &exact_plan::Plan, value: exact_plan::Code) -> Option<&str> {
    let mut code = crate::vm_code::instructions(plan.code(value));
    let value = code.next()?.ok()?;
    let end = code.next()?.ok()?;
    (value.op == Opcode::Str && end.op == Opcode::Return && code.next().is_none())
        .then(|| plan.str(StrId(value.args[0] as u32)))
}

pub(crate) fn width(plan: &Plan, site: usize) -> Option<f64> {
    if !pane(plan, site) {
        return None;
    }
    let width = literal(plan, site, PropId::NavigationSplit)?
        .trim()
        .parse::<f64>()
        .ok()?;
    (width > 0.0 && width.is_finite()).then_some(width)
}

pub(crate) fn selected(plan: &Plan) -> bool {
    plan.router.is_some()
        && has_declaration(plan)
        && (0..plan.nodes.len()).any(|site| width(plan, site).is_some())
}

fn has_declaration(plan: &Plan) -> bool {
    plan.bindings
        .iter()
        .any(|b| b.kind == exact_plan::BindingKind::Prop && b.id == PropId::NavigationSplit as u16)
}

pub(crate) fn unwitnessed(
    plan: &Plan,
    documents: &[(String, String)],
) -> Result<Option<usize>, Box<exact_diag::Diagnostic>> {
    if plan.router.is_none() || !has_declaration(plan) {
        return Ok(None);
    }
    let mut missing: std::collections::BTreeSet<_> = (0..plan.nodes.len())
        .filter(|&site| width(plan, site).is_some())
        .collect();
    for (url, _) in documents {
        if missing.is_empty() {
            break;
        }
        let runner = crate::projection::boot(exact_plan::Plan::clone(plan), url)?;
        let mut nodes = runner.kernel().roots().to_vec();
        while let Some(id) = nodes.pop() {
            let node = runner.kernel().node(id).expect("a mounted node");
            nodes.extend(node.child_nodes().map(|child| child.id));
            if let Some((site, _)) = runner.site_of(id) {
                let site = site.0 as usize;
                if missing.contains(&site) {
                    if !stack_root(&node, &runner) {
                        return Ok(Some(site));
                    }
                    missing.remove(&site);
                }
            }
        }
    }
    Ok(missing.first().copied())
}

pub(crate) fn owns_property(plan: &Plan, site: usize, property: PropId) -> bool {
    match property {
        PropId::NavigationSplit => {
            width(plan, site).is_some()
                || pane(plan, site) && literal(plan, site, property) == Some("none")
        }
        PropId::NavigationPresentation => pane(plan, site) && modal(plan, site),
        _ => false,
    }
}

pub(crate) fn modal(plan: &Plan, site: usize) -> bool {
    literal(plan, site, PropId::NavigationPresentation) == Some("modal")
}

fn query() -> String {
    format!("(min-width:{SPLIT_MINIMUM_PX}px)")
}

pub(crate) fn style(plan: &Plan) -> String {
    if !selected(plan) {
        return String::new();
    }
    let mut widths: Vec<_> = (0..plan.nodes.len())
        .filter_map(|site| width(plan, site))
        .collect();
    widths.sort_unstable_by(f64::total_cmp);
    widths.dedup();
    let mut style = format!(
        concat!(
            "[data-route-top=false]{{visibility:hidden}}",
            "@media (width<{0}px){{{1},{1} *{{visibility:hidden!important}}}}",
            "@media {2}{{"
        ),
        SPLIT_MINIMUM_PX,
        "[data-route-list][data-route-top=false]",
        query()
    );
    for width in widths {
        let list = format!("[data-route-list=\"{width}\"][data-route-top=false]");
        let detail = format!("{list}~[data-route-top=true]:not([data-route-modal])");
        style.push_str(&format!(
            concat!(
                "{list},{detail}{{position:absolute!important;box-sizing:border-box!important;",
                "min-inline-size:0!important;max-inline-size:none!important}}",
                "{list}{{visibility:visible;inset-inline-start:0!important;",
                "inset-inline-end:auto!important;inline-size:{width}px!important}}",
                "{detail}{{inset-inline-start:{width}px!important;",
                "inset-inline-end:0!important;inline-size:auto!important}}"
            ),
            list = list,
            detail = detail,
            width = width,
        ));
    }
    style.push('}');
    style
}

fn selected_stack<'a>(plan: &Plan, runner: &'a Runner<()>) -> Option<&'a [Value]> {
    let slot = plan.slot(plan.router?);
    let Value::Record(router) = runner.slot(plan.str(slot.name))? else {
        return None;
    };
    let [tab, Value::List(tabs), ..] = &router[..] else {
        return None;
    };
    tabs.iter().find_map(|value| {
        let Value::Record(row) = value else {
            return None;
        };
        let [name, Value::List(stack)] = &row[..] else {
            return None;
        };
        (name == tab).then_some(&stack[..])
    })
}

fn visit_key(value: &Value) -> Option<String> {
    let Value::Record(visit) = value else {
        return None;
    };
    let Value::Number(id) = visit.first()? else {
        return None;
    };
    Some(id.to_string())
}

pub(crate) fn cold_root(plan: &Plan, runner: &Runner<()>) -> Option<String> {
    visit_key(selected_stack(plan, runner)?.first()?)
}

pub(crate) fn cold_modal(plan: &Plan, node: &NodeRef<'_>, runner: &Runner<()>) -> bool {
    let Some(stack) = selected_stack(plan, runner) else {
        return false;
    };
    let above: std::collections::HashSet<_> = stack.iter().skip(1).filter_map(visit_key).collect();
    node.parent
        .and_then(|id| runner.kernel().node(id))
        .is_some_and(|parent| {
            parent.child_nodes().any(|pane| {
                pane.props.str(PropId::NavigationPresentation) == Some("modal")
                    && pane
                        .props
                        .str(PropId::NavigationKey)
                        .is_some_and(|key| above.contains(key))
            })
        })
}

pub(crate) fn stack_root(node: &NodeRef<'_>, runner: &Runner<()>) -> bool {
    node.props
        .str(PropId::NavigationKey)
        .and_then(|key| key.parse().ok())
        .is_some_and(|id| {
            runner.visit_location(id).is_some() && runner.location_beneath(id).is_none()
        })
}

pub(crate) fn runtime(plan: &Plan, development: bool, controls: bool) -> String {
    if !selected(plan) {
        return String::new();
    }
    let mut js = format!("const routeSplitMedia=matchMedia('{}');", query());
    let mut source = include_str!("route-split.js").to_owned();
    for (choice, selected) in [
        (
            "split-modal",
            (0..plan.nodes.len()).any(|site| modal(plan, site)),
        ),
        ("split-scopes", crate::bindings::scoped(plan)),
        ("split-control", controls),
        (
            "split-position",
            !crate::route_scroll::scroll_kinds(plan).is_empty(),
        ),
        ("split-reading", development),
    ] {
        source = super::select_template(&source, choice, selected);
    }
    js.extend(source.lines().map(str::trim));
    js
}
