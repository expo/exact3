//! Focus uses the same site and row identities as the DOM projection.
use crate::{expr, plan::Plan, projection::props};
use exact_kernel_style::PropId;
use exact_plan::bytecode::{instructions, MAX_LIST_STEPS};
use exact_plan::{Opcode, RegionKind, RegionsId, Stdlib, Value};

pub(crate) fn reachable(plan: &Plan, site: usize) -> bool {
    let node = plan.node(exact_plan::NodesId(site as u32));
    crate::regions::included(plan, node.parent, node.arm)
        && enclosing(plan, site).all(|(region, arm)| match plan.region(region).kind {
            RegionKind::When => selected_arm(plan, region, arm).unwrap_or(true),
            RegionKind::Each => row_count(plan, region) != Some(0),
            _ => true,
        })
}

fn enclosing<'a>(
    plan: &'a Plan<'_>,
    site: usize,
) -> impl Iterator<Item = (RegionsId, exact_plan::ArmsId)> + 'a {
    props::idref::arms(plan, site)
        .into_iter()
        .map(|arm| (plan.arm(arm).region, arm))
}

fn arm_value(plan: &Plan, id: RegionsId) -> Option<Value> {
    let region = plan.region(id);
    let scope = props::site_scope(plan, region.parent, region.arm);
    expr::constant(plan, region.subject, &scope)
}

fn selected_arm(plan: &Plan, id: RegionsId, arm: exact_plan::ArmsId) -> Option<bool> {
    let Value::Bool(yes) = arm_value(plan, id)? else {
        return None;
    };
    Some(plan.region(id).arms.iter().nth(usize::from(!yes)) == Some(arm))
}

fn row_count(plan: &Plan, id: RegionsId) -> Option<usize> {
    if let Some(Value::List(items)) = arm_value(plan, id) {
        return Some(items.len());
    }
    // A literal range gives its cardinality without materializing its rows.
    let region = plan.region(id);
    let mut ops = instructions(plan.code(region.subject));
    let (count, range, end) = (ops.next()?.ok()?, ops.next()?.ok()?, ops.next()?.ok()?);
    if count.op != Opcode::Number
        || range.op != Opcode::Call
        || range.args[0] != Stdlib::Range as u64
        || end.op != Opcode::Return
        || ops.next().is_some()
    {
        return None;
    }
    let count = count.number;
    ((0.0..=f64::from(MAX_LIST_STEPS)).contains(&count) && count.fract() == 0.0)
        .then_some(count as usize)
}

fn row_sites(plan: &Plan, site: usize) -> Vec<RegionsId> {
    enclosing(plan, site)
        .map(|(region, _)| region)
        .filter(|region| plan.region(*region).kind == RegionKind::Each)
        .collect()
}

fn mounted_count(plan: &Plan, site: usize, within: bool) -> usize {
    enclosing(plan, site).fold(1usize, |count, (id, arm)| match plan.region(id).kind {
        RegionKind::Each if within => count,
        RegionKind::Each => count.saturating_mul(row_count(plan, id).unwrap_or(0)),
        RegionKind::When if selected_arm(plan, id, arm) == Some(true) => count,
        _ => 0,
    })
}

pub(crate) fn validate(
    plan: &Plan,
    from: Option<usize>,
    id: &str,
    command: &str,
) -> Result<(), String> {
    if from.is_some_and(|site| !reachable(plan, site)) {
        return Ok(());
    }
    let origin = from.map_or_else(Vec::new, |site| row_sites(plan, site));
    let mut nearest = 0;
    let mut same_row_mounted = 0usize;
    let mut mounted = 0usize;
    let aliases = plan.facts.dialog_row_ids.borrow();
    for site in 0..plan.nodes.len() {
        let named = aliases.get(&site).map(String::as_str) == Some(id)
            || props::literal(plan, site, PropId::Id).as_deref() == Some(id);
        if !named || !reachable(plan, site) {
            continue;
        }
        let target = row_sites(plan, site);
        if !target.is_empty() && origin.starts_with(&target) {
            if target.len() > nearest {
                nearest = target.len();
                same_row_mounted = 0;
            }
            if target.len() == nearest {
                same_row_mounted += mounted_count(plan, site, true);
            }
        }
        mounted = mounted.saturating_add(mounted_count(plan, site, false));
    }
    let ambiguous = if nearest > 0 {
        same_row_mounted > 1
    } else {
        mounted > 1
    };
    if ambiguous {
        return Err(format!("browser Command {command} target {id:?} is ambiguous; use an id unique to the mount or call {command} from its keyed row"));
    }
    Ok(())
}

pub(crate) fn row(plan: &Plan, site: usize) -> String {
    if !crate::commands::selected(plan).focus || !props::has_prop(plan, site, PropId::Id) {
        return String::new();
    }
    let node = plan.node(exact_plan::NodesId(site as u32));
    if !crate::admission::repeated(plan, node.parent, node.arm) {
        return String::new();
    }
    let alias = props::idref::repeated_id(plan, site)
        .map_or_else(|| "null".into(), |id| crate::resource::quote(&id));
    format!(",focus:[{alias},k]")
}

pub(crate) fn runtime(
    development: bool,
    select_text: bool,
    reveal: bool,
    geometry: bool,
) -> Result<String, String> {
    let custom = select_text || reveal || geometry;
    let mut script = crate::control_emission::parts(
        include_str!("focus-target.js"),
        &[
            ("target-arg", if custom { ",apply" } else { "" }),
            (
                "target-action",
                if custom {
                    "if(apply)return apply(node);"
                } else {
                    ""
                },
            ),
            (
                "focus-missing",
                if development {
                    "const outside=r.ownerDocument.getElementById(id);return warnFocus(id,outside&&!r.contains(outside)?'outside the mount':'missing');"
                } else {
                    "return;"
                },
            ),
            (
                "focus-ambiguous",
                if development {
                    "return warnFocus(id,'ambiguous');"
                } else {
                    "return;"
                },
            ),
            (
                "focus-inert",
                if development {
                    "return warnFocus(id,'inert');"
                } else {
                    "return;"
                },
            ),
            (
                "focus-hidden",
                if development {
                    "return warnFocus(id,'aria-hidden');"
                } else {
                    "return;"
                },
            ),
        ],
    )?;
    if geometry {
        script.push_str(include_str!("geometry.js"));
    }
    if reveal {
        script.push_str("function revealById([id,block,inline,behavior],key){focusById(id,key,node=>node.scrollIntoView({block:block??undefined,inline:inline??undefined,behavior:behavior??undefined}));}\n");
    }
    if select_text {
        script.push_str(
            "function selectTextById(id,key){focusById(id,key,node=>{node.select?.();});}\n",
        );
    }
    if development {
        script.push_str("function warnFocus(id,reason){console.warn('Focus target '+id+' is '+reason+'. Use a visible, unique id inside the mount.');}\n");
    }
    Ok(script)
}
