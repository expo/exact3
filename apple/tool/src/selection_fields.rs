//! Field-related capability and style selection helpers for Apple plans.

use super::literal_string;
use exact_plan::{BindingKind, EventKind};
use exact_schema::{NodeType, PropId, StyleId};

/// A field with a value and only an input handler already uses the ordinary editor.
pub(crate) fn field_policy(plan: &exact_plan::Plan) -> bool {
    plan.nodes
        .iter()
        .filter(|node| node.node_type == NodeType::TextInput as u8)
        .any(|node| {
            let mut has_value = false;
            for id in node.bindings.iter() {
                let binding = plan.binding(id);
                if binding.kind == BindingKind::Prop {
                    match PropId::from_wire(binding.id) {
                        Some(PropId::Value) => has_value = true,
                        Some(PropId::Editable) => return true,
                        Some(PropId::Type) if field_type_may_be_secure(plan, binding.expr) => {
                            return true;
                        }
                        _ => {}
                    }
                }
            }
            let mut handlers = node.handlers.iter();
            !has_value
                || !matches!((handlers.next(), handlers.next()),
                    (Some(id), None) if plan.handler(id).event == EventKind::Input)
        })
}

fn field_type_may_be_secure(plan: &exact_plan::Plan, expr: exact_plan::Code) -> bool {
    literal_string(plan, expr).is_none_or(|value| value.eq_ignore_ascii_case("password"))
}

pub(crate) fn secure_field_text(plan: &exact_plan::Plan) -> bool {
    plan.nodes
        .iter()
        .filter(|node| node.node_type == NodeType::TextInput as u8)
        .any(|node| {
            node.bindings.iter().any(|id| {
                let binding = plan.binding(id);
                binding.kind == BindingKind::Prop
                    && PropId::from_wire(binding.id) == Some(PropId::Type)
                    && field_type_may_be_secure(plan, binding.expr)
            })
        })
}

/// Apple installs readers only for the compiled handlers they can receive.
pub(crate) fn field_handles(plan: &exact_plan::Plan, event: EventKind) -> bool {
    plan.nodes.iter().any(|node| {
        node.node_type == NodeType::TextInput as u8
            && node
                .handlers
                .iter()
                .any(|handler| plan.handler(handler).event == event)
    })
}

pub(crate) fn field_submit(plan: &exact_plan::Plan) -> bool {
    field_handles(plan, EventKind::Submit)
}

pub(crate) fn field_completion(plan: &exact_plan::Plan) -> bool {
    use EventKind::{Change, Input};
    plan.nodes.iter().any(|node| {
        node.node_type == NodeType::TextInput as u8
            && [Input, Change].into_iter().all(|event| {
                node.handlers
                    .iter()
                    .any(|handler| plan.handler(handler).event == event)
            })
    })
}

/// Select `FieldHints` when any text input binds `appearance` (such as `appearance="none"`),
/// so single-line `UITextField` receives resolved CSS content insets even without `placeholder`.
pub(crate) fn field_uses_padding(plan: &exact_plan::Plan) -> bool {
    plan.nodes.iter().any(|node| {
        node.node_type == NodeType::TextInput as u8
            && node.bindings.iter().any(|id| {
                let b = plan.binding(id);
                b.kind == BindingKind::Style
                    && StyleId::from_bit(u32::from(b.id)) == Some(StyleId::Appearance)
            })
    })
}
