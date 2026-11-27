use crate::{
    binding_name, catalog,
    code::{self, Value},
    inspect,
    support::{Field, Lower},
};
use exact_core::style_ir::literal as styles;
use exact_core::{
    layout_seam::{Constraints, LayoutKind},
    style_ir::{StyleOperand, StylePropId, StyleRule, StyleValue},
    vm::LayoutProgram,
};
use exact_plan::{NodesId, Plan, StrId};

pub(super) enum Binding {
    Text(StrId),
    TestId,
    Style(StylePropId, StyleValue),
}

pub(super) fn binding(plan: &Plan, rule: Lower, v: Value) -> Option<Binding> {
    match (rule, v) {
        (Lower::Property(Field::Heading), Value::Number(n)) if crate::field::valid_level(n) => {
            Some(Binding::TestId)
        }
        (Lower::Property(Field::Role | Field::String(_)) | Lower::ControlType, Value::Str(_)) => {
            Some(Binding::TestId)
        }
        (Lower::Property(Field::Text), Value::Str(s)) => Some(Binding::Text(s)),
        (Lower::Style(id) | Lower::Edge(id, _), v) => {
            let value = match v {
                Value::Bool(b) => styles::Literal::Bool(b),
                Value::Number(n) => styles::Literal::Number(n),
                Value::Str(s) => styles::Literal::Str(plan.str(s)),
            };
            Some(Binding::Style(id, styles::value(id, value)?))
        }
        _ => None,
    }
}

pub(super) fn with_support(
    p: &Plan,
    space: Constraints,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
) -> Result<Vec<u8>, String> {
    let report = inspect(p, &lookup, scan, Some(crate::REGIONS.shape))?;
    report.require_supported()?;
    if crate::needs_session(p, &report.used) {
        return Err("stateful format-6 plan requires a Contract session; use boot".into());
    }
    scene(p, space, lookup, scan, false, &mount_order(p))
}

pub(super) fn scene(
    p: &Plan,
    space: Constraints,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    defer_properties: bool,
    nodes: &[NodesId],
) -> Result<Vec<u8>, String> {
    let mut indices = vec![0; p.nodes.len()];
    let mut program = LayoutProgram::new(space);
    for (index, &id) in nodes.iter().enumerate() {
        let n = p.node(id);
        let key = super::ordinal("node", catalog::NODES, n.node_type.into());
        let Some(Lower::Node(kind)) = lookup(&key) else {
            return Err(key);
        };
        indices[id.0 as usize] = index as u32;
        let parent = n.parent.map(|p| indices[p.0 as usize]);
        let mut text = None;
        let mut rules = vec![StyleRule::initial_content_box()];
        for binding_id in n.bindings.iter() {
            let b = p.binding(binding_id);
            if defer_properties {
                continue;
            }
            let key = binding_name(&b);
            let v = scan.literal(p.code(b.expr)).map_err(|e| match e {
                code::ExpressionError::Opcode(op) => format!("translation lacks opcode.{op:?}"),
                code::ExpressionError::Shape => format!("invalid literal expression for {key}"),
            })?;
            match lookup(&key)
                .and_then(|rule| binding(p, rule, v))
                .ok_or(key)?
            {
                Binding::TestId => {}
                Binding::Text(s) => text = Some(s),
                Binding::Style(property, value) => rules.push(StyleRule {
                    selector: Default::default(),
                    specificity: 0,
                    order: rules.len() as u32,
                    property,
                    operand: StyleOperand::binding(value, b.written),
                }),
            }
        }
        let kind = match kind {
            LayoutKind::Text if text.is_none() => LayoutKind::AbsentText,
            _ if crate::sites::button(p, &n) => LayoutKind::Button,
            _ => kind,
        };
        program
            .push(kind, parent, text.map_or("", |id| p.str(id)), &rules)
            .map_err(|e| format!("style: {e:?}"))?;
    }
    program
        .compile()
        .map_err(|e| format!("core descriptor: {e:?}"))
}

/// Parents precede children, with siblings in declared order on the validated plan.
pub fn mount_order(p: &Plan) -> Vec<NodesId> {
    schedule(p).0
}
/// The marker follows the first `cut` static mounts, before any trailing sibling.
pub(super) fn schedule(p: &Plan) -> (Vec<NodesId>, Option<(NodesId, usize)>) {
    let span = exact_core_regions::template::interval(p);
    let nodes = p
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.arm.is_none())
        .map(|(i, n)| (NodesId(i as u32), n.parent, n.order));
    exact_core::keyed::schedule::schedule(nodes, span)
}
