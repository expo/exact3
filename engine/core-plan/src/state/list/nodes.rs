use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use crate::vocab::PropId;
use exact_core::layout_seam::LayoutKind;
use exact_core::style_ir::StylePropId as P;

pub(super) fn view(list: &List, child: Child, children: Vec<Node<Value>>) -> Node<Value> {
    let mut fields = Vec::new();
    let mut style = |p, v| fields.push((Field::Style(p, true), Some(v)));
    style(P::WIDTH, Value::str("100%"));
    style(P::SHRINK, Value::Number(0.));
    match child {
        Child::Space(_, height) => style(P::HEIGHT, Value::Number(height)),
        Child::Row(_) => {
            style(P::DISPLAY, Value::str("flex"));
            style(P::FLEX_DIRECTION, Value::str("column"));
            style(P::MIN_WIDTH, Value::Number(0.));
            style(P::BOX_SIZING, Value::str("border-box"));
        }
    }
    let mut column = |id: PropId, v| {
        fields.push((
            Field::Column(id as u16, crate::carried_kind(id as u16).unwrap()),
            Some(v),
        ))
    };
    match child {
        Child::Space(..) => column(PropId::AccessibilityElementsHidden, Value::Bool(true)),
        Child::Row(i) => {
            column(PropId::ListItemKey, Value::str(&list.row(i).identity));
            column(PropId::AccessibilityPosInSet, Value::Number((i + 1) as f64));
            column(
                PropId::AccessibilitySetSize,
                Value::Number(list.items.len() as f64),
            );
            fields.push((Field::Role, Some(Value::str("listitem"))));
        }
    }
    Node {
        row: exact_core_regions::Row {
            key: list.key(child),
            text: None,
            test_id: None,
        },
        declaration: crate::lists::VIEW,
        kind: LayoutKind::Container,
        fields,
        children,
    }
}
