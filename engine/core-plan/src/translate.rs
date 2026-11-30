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
    NoLayout,
    Paint(crate::paint::PaintField),
    Style(StylePropId, StyleValue),
    Linked(StylePropId, StyleValue),
}

pub(super) fn href(s: &str) -> bool {
    s.is_empty()
        || s.starts_with('/') && !s.starts_with("//")
        || s.starts_with("https://")
        || s.starts_with("http://")
}

pub(super) fn binding(
    plan: &Plan,
    binding: &exact_plan::BindingsRow,
    rule: Lower,
    v: Value,
    links: crate::Links,
) -> Option<Binding> {
    let styles = links.styles.map(|s| s.parse);
    match (rule, v) {
        (Lower::Property(Field::Heading), Value::Number(n)) if crate::field::valid_level(n) => {
            Some(Binding::NoLayout)
        }
        (
            Lower::Property(Field::String(exact_core::scene_delta::StringProperty::Href)),
            Value::Str(s),
        ) => href(plan.str(s)).then_some(Binding::NoLayout),
        (Lower::Property(Field::Role | Field::String(_)) | Lower::ControlType, Value::Str(_)) => {
            Some(Binding::NoLayout)
        }
        (Lower::Property(Field::Text), Value::Str(s)) => Some(Binding::Text(s)),
        // A literal of the column's kind, as the current engine's rule for a property
        // value takes it: a number is also a string, and an integer has no fraction.
        (Lower::Column(_, kind), v) => {
            use exact_core::scene_delta::columns::Kind;
            match (kind, v) {
                (Kind::Str, Value::Str(_) | Value::Number(_))
                | (Kind::Bool, Value::Bool(_))
                | (Kind::Float, Value::Number(_)) => Some(Binding::NoLayout),
                (Kind::Int, Value::Number(n))
                    if n.fract() == 0. && n >= i64::MIN as f64 && n < -(i64::MIN as f64) =>
                {
                    Some(Binding::NoLayout)
                }
                _ => None,
            }
        }
        (Lower::PlaceholderColour, Value::Str(s)) => {
            let decl = styles?(plan, binding, &exact_plan::Value::str(plan.str(s)))?;
            matches!(decl, crate::Declaration::PlaceholderColour(_)).then_some(Binding::NoLayout)
        }
        (Lower::Paint(_), _) => {
            let value = crate::literal_value(plan, binding)?;
            match styles?(plan, binding, &value)? {
                crate::Declaration::Shadows(_) => {
                    Some(Binding::Paint(crate::paint::PaintField::Shadows))
                }
                crate::Declaration::EmptyShadow => Some(Binding::NoLayout),
                crate::Declaration::Paint(op) => Some(Binding::Paint(op.field)),
                _ => None,
            }
        }
        (Lower::Style(id), v) => {
            let value = match v {
                Value::Bool(b) => styles::Literal::Bool(b),
                Value::Number(n) => styles::Literal::Number(n),
                Value::Str(s) if id == StylePropId::COLOR => {
                    let named = links.theme.and_then(|t| (t.colour)(plan, plan.str(s)));
                    styles::Literal::Str(named.unwrap_or(plan.str(s)))
                }
                Value::Str(s) => styles::Literal::Str(plan.str(s)),
            };
            if let Some(v) = styles::value(id, value) {
                return Some(Binding::Style(id, v));
            }
            let original = crate::literal_value(plan, binding)?;
            if !binding.written {
                if let Some(value) = links
                    .styles
                    .and_then(|s| s.metric?(plan, binding, &original, links.style_column?))
                {
                    return Some(Binding::Linked(id, value));
                }
            }
            match styles?(plan, binding, &original)? {
                crate::Declaration::Set(v) => Some(Binding::Linked(id, v)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A literal beyond the scalar parser is compiled into the node's style program,
/// including on an otherwise stateful mount. Settlement has no parser to run for it.
pub fn linked_literal(
    p: &Plan,
    b: &exact_plan::BindingsRow,
    links: crate::Links,
) -> Option<StyleValue> {
    if b.kind != exact_plan::BindingKind::Style {
        return None;
    }
    let rule @ Lower::Style(_) = crate::support::lookup(&binding_name(b))? else {
        return None;
    };
    let v = code::Scan::default().literal(p.code(b.expr)).ok()?;
    match binding(p, b, rule, v, links)? {
        Binding::Linked(_, v) => Some(v),
        _ => None,
    }
}

pub(super) fn with_support(
    p: &Plan,
    space: Constraints,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    links: crate::Links,
) -> Result<Vec<u8>, String> {
    let report = inspect(p, &lookup, scan, links)?;
    report.require_supported()?;
    if links
        .styles
        .and_then(|s| (s.paint?.prepare)(p, s.parse))
        .is_some()
    {
        return Err("host style rows require a Contract session; use boot".into());
    }
    if crate::needs_session(p, &report.used) {
        return Err("stateful format-6 plan requires a Contract session; use boot".into());
    }
    scene(
        p,
        space,
        lookup,
        scan,
        links,
        false,
        &mount_order(p, links.regions),
    )
}

pub(super) fn scene(
    p: &Plan,
    space: Constraints,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    links: crate::Links,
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
                .and_then(|rule| binding(p, &b, rule, v, links))
                .ok_or(key)?
            {
                Binding::NoLayout | Binding::Paint(_) => {}
                Binding::Text(s) => text = Some(s),
                Binding::Style(property, value) | Binding::Linked(property, value) => {
                    rules.push(StyleRule {
                        selector: Default::default(),
                        specificity: 0,
                        order: rules.len() as u32,
                        property,
                        operand: StyleOperand::binding(value, b.written),
                    })
                }
            }
        }
        let kind = match kind {
            LayoutKind::Text if text.is_none() => LayoutKind::AbsentText,
            _ if crate::sites::button(p, &n) => LayoutKind::Button,
            _ if crate::sites::button_box(p, &n) => LayoutKind::ButtonBox,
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
pub fn mount_order(p: &Plan, regions: Option<crate::RegionLinks>) -> Vec<NodesId> {
    schedule(p, regions).0
}
/// The marker follows the first `cut` static mounts, before any trailing sibling.
/// Only the region link computes an interval; admission has refused a plan with a
/// region and none.
pub(super) fn schedule(
    p: &Plan,
    regions: Option<crate::RegionLinks>,
) -> (Vec<NodesId>, Option<(NodesId, usize)>) {
    let span = regions.and_then(|r| (r.interval)(p));
    let nodes = p
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.arm.is_none())
        .map(|(i, n)| (NodesId(i as u32), n.parent, n.order));
    exact_core::keyed::schedule::schedule(nodes, span)
}
