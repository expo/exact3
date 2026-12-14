//! Values supplied by the browser in addition to a handler's authored arguments.
use super::Graph;
use crate::{
    bindings::containing_node,
    events::{self, Carried, Disposition},
    plan::Plan,
    projection::props,
    routes::split::literal_value,
};
use exact_kernel_style::{NodeType, PropId};
use exact_plan::{Code, EventKind, HandlersRow, NodesId, NodesRow};
use std::{borrow::Cow, collections::BTreeMap};

type Parameter = (usize, usize);

fn parameter(plan: &exact_plan::Plan, handler: &HandlersRow, offset: usize) -> Option<Parameter> {
    let action = handler.action.0 as usize;
    let parameter = handler.args.len as usize + offset;
    (parameter < plan.actions[action].params.len as usize).then_some((action, parameter))
}

fn path<'p>(plan: &'p Plan, target: NodesId) -> impl Iterator<Item = NodesId> + 'p {
    std::iter::successors(Some(target), |&site| {
        let node = plan.node(site);
        containing_node(plan, node.parent, node.arm)
    })
}

fn handler<'p>(plan: &'p Plan<'_>, site: NodesId, kind: EventKind) -> Option<Cow<'p, HandlersRow>> {
    plan.node(site)
        .handlers
        .iter()
        .map(|id| plan.handler(id))
        .find(|handler| handler.event == kind)
}

fn bubble<'p>(
    plan: &'p Plan<'_>,
    target: NodesId,
    kind: EventKind,
) -> Option<(NodesId, Cow<'p, HandlersRow>)> {
    path(plan, target).find_map(|site| handler(plan, site, kind).map(|handler| (site, handler)))
}

pub(super) fn has_credential_events(plan: &exact_plan::Plan) -> bool {
    plan.handlers.iter().any(|handler| {
        matches!(
            events::disposition(handler.event),
            Disposition::Lowered(events::Lowered {
                carried: Carried::Text | Carried::Control | Carried::Key,
                ..
            })
        ) && parameter(plan, handler, 0).is_some()
    })
}

fn receivers<'p, 'k>(
    plan: &'p Plan<'_>,
    target: NodesId,
    kinds: &'k [EventKind],
) -> impl Iterator<Item = (NodesId, Cow<'p, HandlersRow>)> + use<'p, 'k> {
    path(plan, target).flat_map(move |site| {
        plan.node(site)
            .handlers
            .iter()
            .map(move |id| (site, plan.handler(id)))
            .filter(move |(_, handler)| kinds.contains(&handler.event))
    })
}

pub(super) fn control(node: &NodesRow) -> bool {
    matches!(
        NodeType::from_wire(node.node_type),
        Some(NodeType::TextInput | NodeType::Control)
    )
}

pub(super) fn seeds(plan: &Plan, fields: Vec<usize>) -> Vec<(usize, Vec<Parameter>)> {
    use EventKind::*;
    let mut seeds = Vec::new();
    for site in fields {
        let target = NodesId(site as u32);
        let parameters: Vec<_> = receivers(plan, target, &[Input, Change, Key, Keyup, Keycapture])
            // The optional keyboard record also carries the entered key.
            .flat_map(|(_, handler)| {
                let detail = events::keyboard(handler.event)
                    .then(|| parameter(plan, &handler, 1))
                    .flatten();
                parameter(plan, &handler, 0).into_iter().chain(detail)
            })
            .collect();
        if !parameters.is_empty() {
            seeds.push((site, parameters));
        }
    }
    seeds
}

fn literal<'a>(plan: &'a Plan, site: NodesId, property: PropId) -> Option<&'a str> {
    literal_value(plan, props::binding(plan, site.0 as usize, property)?.expr)
}

fn shown_properties(carried: Carried, kind: Option<&str>) -> &'static [PropId] {
    use PropId::*;
    match (carried, kind) {
        (Carried::Checked, _) | (Carried::Control, Some("checkbox" | "switch")) => &[Checked],
        (Carried::Number, _) | (_, Some("range")) => &[Value, Min, Max, Step],
        (Carried::Text | Carried::Control, _) => &[Value],
        _ => &[],
    }
}

fn shown(
    graph: &mut Graph,
    plan: &Plan,
    target: NodesId,
    node: &NodesRow,
    options: &[NodesId],
) -> Result<(), String> {
    let kind = literal(plan, target, PropId::Type);
    for event in [EventKind::Input, EventKind::Change] {
        let Disposition::Lowered(row) = events::disposition(event) else {
            continue;
        };
        for (site, handler) in receivers(plan, target, &[event]) {
            let Some(parameter) = parameter(plan, &handler, 0) else {
                continue;
            };
            let row = if site == target && node.node_type == NodeType::Control as u8 {
                events::on_control(row, kind.unwrap_or_default())
            } else {
                row
            };
            for &property in shown_properties(row.carried, kind) {
                if let Some(binding) = props::binding(plan, target.0 as usize, property) {
                    connect(graph, plan, target, binding.expr, parameter)?;
                }
            }
            for &option in options {
                let site = option.0 as usize;
                if let Some(binding) = props::binding(plan, site, PropId::Value)
                    .or_else(|| props::binding(plan, site, PropId::Text))
                {
                    connect(graph, plan, option, binding.expr, parameter)?;
                }
            }
        }
    }
    Ok(())
}

fn connect(
    graph: &mut Graph,
    plan: &Plan,
    site: NodesId,
    code: Code,
    parameter: Parameter,
) -> Result<(), String> {
    let node = plan.node(site);
    let scope = graph.site_scope(plan, node.parent, node.arm);
    let value = graph.code(plan, code, 0, scope, None)?;
    graph.edge(value, graph.actions[parameter.0].params + parameter.1);
    Ok(())
}

pub(super) fn attach(graph: &mut Graph, plan: &Plan) -> Result<(), String> {
    let mut options = BTreeMap::<NodesId, Vec<NodesId>>::new();
    let mut navigation = Vec::new();
    for (site, node) in plan.nodes.iter().enumerate() {
        let site = NodesId(site as u32);
        if literal(plan, site, PropId::SemanticTag) == Some("option") {
            if let Some(select) = path(plan, site)
                .skip(1)
                .find(|&site| literal(plan, site, PropId::Type) == Some("select"))
            {
                options.entry(select).or_default().push(site);
            }
        }
        if let Some(handler) = handler(plan, site, EventKind::Navigate) {
            navigation.extend(parameter(plan, &handler, 0));
        }
        for handler in node.handlers.iter().map(|id| plan.handler(id)) {
            let Disposition::Lowered(row) = events::disposition(handler.event) else {
                continue;
            };
            match row.carried {
                Carried::Scroll => scroll_key(graph, plan, site, &node, &handler)?,
                Carried::None
                | Carried::Text
                | Carried::Control
                | Carried::Checked
                | Carried::Number
                | Carried::Key
                | Carried::Pointer
                | Carried::Wheel
                | Carried::Resize
                | Carried::Hover
                | Carried::Intersection
                | Carried::Location
                | Carried::HeightRelease
                | Carried::DetentRelease
                | Carried::TransformRelease
                | Carried::TransformGeometry
                | Carried::PanRelease
                | Carried::ReorderDrop
                | Carried::MediaTime
                | Carried::MediaDuration
                | Carried::ImageError
                | Carried::MediaError
                | Carried::MediaFullscreen
                | Carried::Message => {}
            }
        }
    }
    for (site, node) in plan.nodes.iter().enumerate() {
        let target = NodesId(site as u32);
        if control(&node) {
            shown(
                graph,
                plan,
                target,
                &node,
                options.get(&target).map_or(&[][..], Vec::as_slice),
            )?;
        }
        if !navigation.is_empty() {
            if let Some(href) = props::binding(plan, site, PropId::Href) {
                if let Some((_, owner)) = bubble(plan, target, EventKind::Navigate) {
                    if let Some(parameter) = parameter(plan, &owner, 0) {
                        connect(graph, plan, target, href.expr, parameter)?;
                    }
                } else {
                    // An unowned link uses the first live navigation handler.
                    for &parameter in &navigation {
                        connect(graph, plan, target, href.expr, parameter)?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn scroll_key(
    graph: &mut Graph,
    plan: &Plan,
    site: NodesId,
    node: &NodesRow,
    handler: &HandlersRow,
) -> Result<(), String> {
    let Some((action, parameter)) = parameter(plan, handler, 2) else {
        return Ok(());
    };
    if crate::list_window::pitch(plan, site).is_some_and(|window| window.scroll) {
        // Window admission selects a single keyed repetition owned by this list.
        let (_, region) = plan
            .regions_at(Some(site), node.arm)
            .next()
            .ok_or("a windowed scroll record needs its keyed list")?;
        let scope = graph.scope(region.arms.iter().next());
        let key = graph.code(plan, region.key, 0, scope, None)?;
        graph.edge(key, graph.actions[action].params + parameter);
    }
    Ok(())
}
