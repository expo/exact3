use crate::support::{VISIBILITY_ID, VISIBILITY_KEY};
use crate::vocab::{NodeType, PropId};
use exact_plan::{BindingKind, BindingsRow, NodesRow, Opcode, Plan, StrId};

pub fn selected(used: &crate::Counts) -> bool {
    used.contains_key(VISIBILITY_KEY)
}

pub fn declaration(b: &BindingsRow) -> bool {
    b.kind == BindingKind::Style && b.id == VISIBILITY_ID
}

/// The build-time style check runs before plan admission verifies the child lists.
pub fn carried(p: &Plan, n: &NodesRow, b: &BindingsRow) -> bool {
    declaration(b) && hidden_label(p, n)
}

/// A paragraph can draw its descendants' glyphs. Only an independent label
/// can suppress all of its drawing and accessibility rows at its own site.
pub fn hidden_label(p: &Plan, n: &NodesRow) -> bool {
    if n.node_type != NodeType::Text as u8
        || n.handlers.len != 0
        || n.arm.is_some()
        || n.parent
            .is_some_and(|parent| p.node(parent).node_type != NodeType::View as u8)
    {
        return false;
    }
    let (mut hidden, mut text) = (false, false);
    for id in n.bindings.iter() {
        let b = p.binding(id);
        if declaration(&b) {
            if hidden
                || !crate::direct(p.code(b.expr), Opcode::Str)
                    .is_some_and(|s| p.str(StrId(s)) == "hidden")
            {
                return false;
            }
            hidden = true;
        } else if b.kind == BindingKind::Prop {
            match PropId::from_wire(b.id) {
                Some(PropId::Text) => text = true,
                Some(PropId::TestId | PropId::AccessibilityLabel) => {}
                _ => return false,
            }
        }
    }
    hidden && text
}
