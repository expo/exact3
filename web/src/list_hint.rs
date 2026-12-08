//! Release-build hints for long page-scrolled lists whose rows declare a
//! literal pixel height or min-height without `content-visibility`.
use crate::{
    expr,
    plan::Plan,
    projection::{props, styles},
};
use exact_kernel::{Dimension, NodeType, RowValue, StyleId, StyleProps, StyleValue};
use exact_plan::{
    ArmsId, BindingKind, BindingsRow, Code, NodesId, NodesRow, Opcode, RegionKind, RegionsId,
    Stdlib, StrId, TypeKind, TypesId, Value,
};
use exact_runner::{vm, Runner};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const LONG_LIST_THRESHOLD: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Hint {
    pub(crate) rows: String,
    pub(crate) hint: String,
}

pub(crate) fn attach(result: &mut serde_json::Value, hints: &BTreeMap<String, Hint>) {
    if !hints.is_empty() {
        result["long_list_hints"] = serde_json::json!(hints);
    }
}

pub(crate) fn collect(
    plan: &Plan,
    runner: &Runner<()>,
    map: &contract::SourceMap,
    app: &Path,
    file: &str,
    out: &mut BTreeMap<String, Hint>,
) {
    // A sparse selection leaves out the other routes' name guards; the plan reads their arm.
    let mut selected = plan.selection();
    selected.facts.route_arms = Some(crate::regions::selection(plan, runner));
    for (idx, region) in plan.regions.iter().enumerate() {
        if region.kind != RegionKind::Each {
            continue;
        }
        let region_id = RegionsId(idx as u32);
        if !reachable_on_route(plan, region_id, &selected) {
            continue;
        }
        if !may_be_long(plan, region_id) {
            continue;
        }
        if has_scroll_ancestor(plan, region_id) {
            continue;
        }
        let Some((row_id, row)) = single_row(plan, region_id) else {
            continue;
        };
        if binding(
            plan,
            &row,
            BindingKind::Style,
            StyleId::ContentVisibility as u16,
        )
        .is_some()
        {
            continue;
        }
        let Some(length) = declared_row_length(plan, &row) else {
            continue;
        };
        let key = format!("{file}#{}", location(map, app, region_id, row_id));
        out.insert(
            key,
            Hint {
                hint: format!(
                    "rows declare {length}; content-visibility=\"auto\" with contain-intrinsic-height=\"auto {length}\" lets a browser skip rows off screen (web only; a skipped row is clipped to its box)"
                ),
                rows: length,
            },
        );
    }
}

fn location(map: &contract::SourceMap, app: &Path, region: RegionsId, row: usize) -> String {
    let found = map.region(region.0 as usize).or_else(|| map.node(row));
    match found {
        Some((path, (start, _))) => {
            let rel = path.strip_prefix(app).unwrap_or(path);
            format!("{}:{}:{}", rel.to_string_lossy(), start.line, start.col)
        }
        None => format!("region:{}", region.0),
    }
}

fn reachable_on_route(plan: &Plan, region_id: RegionsId, selected: &Plan) -> bool {
    let mut parent = plan.region_parent(region_id);
    let mut arm = plan.region_arm(region_id);
    loop {
        if let Some(arm_id) = arm {
            let enclosing_id = plan.arm(arm_id).region;
            let enclosing = plan.region(enclosing_id);
            if enclosing.kind == RegionKind::When {
                let arm_index = plan
                    .region_arms(enclosing_id)
                    .iter()
                    .position(|&id| id == arm_id);
                if let Some(chosen) = selected.route_arm(enclosing_id.0) {
                    if arm_index != Some(chosen) {
                        return false;
                    }
                } else {
                    let scope = props::site_scope(
                        plan,
                        plan.region_parent(enclosing_id),
                        plan.region_arm(enclosing_id),
                    );
                    if let Some(Value::Bool(yes)) = expr::constant(plan, enclosing.subject, &scope)
                    {
                        if arm_index != Some(usize::from(!yes)) {
                            return false;
                        }
                    }
                }
            }
            parent = plan.region_parent(enclosing_id);
            arm = plan.region_arm(enclosing_id);
        } else if let Some(node_id) = parent {
            parent = plan.node_parent(node_id);
            arm = plan.node_arm(node_id);
        } else {
            return true;
        }
    }
}

/// True only when the repeat's collection is a literal list or `range(<literal>)`
/// of 200 or more, or a resource/collection whose declared maximum is absent or
/// 200 or more. State lists of unknown length return false.
fn may_be_long(plan: &Plan, id: RegionsId) -> bool {
    let region = plan.region(id);
    let scope = props::site_scope(plan, plan.region_parent(id), plan.region_arm(id));
    if let Some(Value::List(items)) = expr::constant(plan, region.subject, &scope) {
        return items.len() >= LONG_LIST_THRESHOLD;
    }
    if let Some(count) = literal_range_count(plan, region.subject) {
        return count >= LONG_LIST_THRESHOLD;
    }
    if let Some(count) = literal_list_count(plan, region.subject) {
        return count >= LONG_LIST_THRESHOLD;
    }
    resource_may_be_long(plan, region.subject, &mut BTreeSet::new())
}

fn type_may_be_long_list(plan: &Plan, ty: TypesId) -> bool {
    plan.types
        .get(ty.0 as usize)
        .is_some_and(|row| row.kind == TypeKind::List)
        && plan
            .list_maximum(ty)
            .is_none_or(|max| max.get() as usize >= LONG_LIST_THRESHOLD)
}

/// The type of the field a `Field` instruction reads: its operand is the field's position.
fn field_type(plan: &Plan, ty: TypesId, position: usize) -> Option<TypesId> {
    let row = plan.types.get(ty.0 as usize)?;
    row.fields.iter().nth(position).map(|id| plan.field(id).ty)
}

fn resource_may_be_long(plan: &Plan, code: Code, visited: &mut BTreeSet<u32>) -> bool {
    let Ok(ops) = vm::instructions(plan.code(code)).collect::<Result<Vec<_>, _>>() else {
        return false;
    };
    let mut i = 0;
    while i < ops.len() {
        match ops[i].op {
            Opcode::LoadResource => {
                let Some(res) = plan.resources.get(ops[i].args[0] as usize) else {
                    i += 1;
                    continue;
                };
                let mut ty = res.ty;
                while i + 1 < ops.len() && ops[i + 1].op == Opcode::Field {
                    i += 1;
                    let Some(next) = field_type(plan, ty, ops[i].args[0] as usize) else {
                        break;
                    };
                    ty = next;
                }
                if type_may_be_long_list(plan, ty) {
                    return true;
                }
            }
            Opcode::LoadDerive => {
                let id = ops[i].args[0] as u32;
                let Some(derive) = plan.derives.get(id as usize) else {
                    i += 1;
                    continue;
                };
                let mut ty = derive.ty;
                let mut projected = false;
                while i + 1 < ops.len() && ops[i + 1].op == Opcode::Field {
                    i += 1;
                    projected = true;
                    let Some(next) = field_type(plan, ty, ops[i].args[0] as usize) else {
                        break;
                    };
                    ty = next;
                }
                if type_may_be_long_list(plan, ty) && visited.insert(id) {
                    if projected {
                        if reads_any_resource(plan, derive.body, &mut BTreeSet::new()) {
                            return true;
                        }
                    } else if resource_may_be_long(plan, derive.body, visited) {
                        return true;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn reads_any_resource(plan: &Plan, code: Code, visited: &mut BTreeSet<u32>) -> bool {
    let Ok(ops) = vm::instructions(plan.code(code)).collect::<Result<Vec<_>, _>>() else {
        return false;
    };
    for op in ops {
        match op.op {
            Opcode::LoadResource => return true,
            Opcode::LoadDerive => {
                let id = op.args[0] as u32;
                if visited.insert(id)
                    && plan
                        .derives
                        .get(id as usize)
                        .is_some_and(|d| reads_any_resource(plan, d.body, visited))
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn literal_range_count(plan: &Plan, code: Code) -> Option<usize> {
    let mut ops = vm::instructions(plan.code(code));
    let (count, range, end) = (ops.next()?.ok()?, ops.next()?.ok()?, ops.next()?.ok()?);
    if count.op != Opcode::Number
        || range.op != Opcode::Call
        || range.args[0] != Stdlib::Range as u64
        || end.op != Opcode::Return
        || ops.next().is_some()
    {
        return None;
    }
    let n = count.number;
    if !n.is_finite() || n.fract() != 0.0 {
        return None;
    }
    if n <= 0.0 {
        Some(0)
    } else if n <= f64::from(vm::MAX_LIST_STEPS) {
        Some(n as usize)
    } else {
        None
    }
}

fn literal_list_count(plan: &Plan, code: Code) -> Option<usize> {
    let ops: Vec<_> = vm::instructions(plan.code(code))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if ops.len() < 2 || ops.last()?.op != Opcode::Return {
        return None;
    }
    if ops
        .iter()
        .any(|op| matches!(op.op, Opcode::Jump | Opcode::JumpIfFalse))
    {
        return None;
    }
    let list_op = &ops[ops.len() - 2];
    (list_op.op == Opcode::List).then_some(list_op.args[0] as usize)
}

fn dom_parent(
    plan: &Plan,
    mut parent: Option<NodesId>,
    mut arm: Option<ArmsId>,
) -> Option<NodesId> {
    while parent.is_none() {
        let region = plan.arm(arm?).region;
        (parent, arm) = (plan.region_parent(region), plan.region_arm(region));
    }
    parent
}

fn has_scroll_ancestor(plan: &Plan, region_id: RegionsId) -> bool {
    let mut parent = plan.region_parent(region_id);
    let mut arm = plan.region_arm(region_id);
    while let Some(node_id) = dom_parent(plan, parent, arm) {
        let node = plan.node(node_id);
        if is_scroll_container(plan, &node) {
            return true;
        }
        parent = plan.node_parent(node_id);
        arm = plan.node_arm(node_id);
    }
    false
}

fn is_scroll_container(plan: &Plan, node: &NodesRow) -> bool {
    let overflow = |id: StyleId| -> Option<Option<String>> {
        let b = binding(plan, node, BindingKind::Style, id as u16)?;
        Some(
            literal_value(plan, b.expr)
                .and_then(|v| v.as_str().map(|s| s.trim().to_ascii_lowercase())),
        )
    };
    let scrolls = |v: &Option<String>| match v.as_deref() {
        Some("visible" | "clip") => false,
        Some(_) | None => true,
    };
    let ox = overflow(StyleId::OverflowX);
    let oy = overflow(StyleId::OverflowY);
    if ox.as_ref().is_some_and(scrolls) || oy.as_ref().is_some_and(scrolls) {
        return true;
    }
    matches!(
        NodeType::from_wire(node.node_type),
        Some(NodeType::ScrollView | NodeType::List)
    ) && oy.is_none()
}

fn single_row(plan: &Plan, region_id: RegionsId) -> Option<(usize, NodesRow)> {
    let mut arms = plan.region_arms(region_id).iter().copied();
    let arm = arms.next()?;
    if arms.next().is_some() {
        return None;
    }
    let mut rows = plan.nodes_at(None, Some(arm));
    let first = rows.next()?;
    rows.next().is_none().then_some(first)
}

fn binding(plan: &Plan, node: &NodesRow, kind: BindingKind, id: u16) -> Option<BindingsRow> {
    node.bindings
        .iter()
        .map(|id| plan.binding(id))
        .find(|b| b.kind == kind && b.id == id)
}

fn literal_value(plan: &Plan, code: Code) -> Option<Value> {
    let mut ops = vm::instructions(plan.code(code));
    let value = ops.next()?.ok()?;
    if ops.next()?.ok()?.op != Opcode::Return || ops.next().is_some() {
        return None;
    }
    Some(match value.op {
        Opcode::Number => Value::Number(value.number),
        Opcode::Str => Value::str(plan.str(StrId(value.args[0] as u32))),
        _ => return None,
    })
}

fn declared_row_length(plan: &Plan, row: &NodesRow) -> Option<String> {
    for id in [StyleId::Height, StyleId::MinHeight] {
        // A height the compiler added is not one the author declared.
        let Some(b) = binding(plan, row, BindingKind::Style, id as u16).filter(|b| b.written)
        else {
            continue;
        };
        if let Some(len) = literal_length(plan, b.expr, id) {
            return Some(len);
        }
    }
    None
}

fn literal_length(plan: &Plan, code: Code, id: StyleId) -> Option<String> {
    let value = literal_value(plan, code)?;
    let sv = match &value {
        Value::Number(n) if n.is_finite() && *n >= 0.0 => StyleValue::Number(*n),
        other if other.as_str().is_some() => {
            let t = other.as_str().unwrap().trim().to_ascii_lowercase();
            let num = t.strip_suffix("px")?;
            let n: f64 = num.parse().ok()?;
            if !n.is_finite() || n < 0.0 {
                return None;
            }
            StyleValue::Text(t.into())
        }
        _ => return None,
    };
    exact_kernel::style::link_segments();
    let mut props = StyleProps::default();
    props.set_dynamic(id, &sv).ok()?;
    if props.relative.get(id).is_some()
        || !matches!(props.get(id), RowValue::Dimension(Dimension::Points(_)))
    {
        return None;
    }
    let formatted = styles::value(&props, id, styles::Printer::Length, plan).ok()?;
    (!formatted.is_empty() && formatted != "auto" && formatted != "unset").then_some(formatted)
}
