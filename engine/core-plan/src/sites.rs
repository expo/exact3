//! Static publications in the same mount order as the session.
use crate::{catalog, mount_order};
use exact_plan::{BindingKind, EventKind, Opcode, Plan, StrId};

#[derive(Copy, Clone, Default)]
pub struct Site<'p> {
    pub node_type: u8,
    pub control: Option<&'p str>,
    pub root: bool,
    pub press: bool,
}
pub fn sites(p: &Plan) -> impl Iterator<Item = Site<'_>> {
    mount_order(p).into_iter().map(move |id| Site::of(p, id))
}
impl<'p> Site<'p> {
    pub fn of(p: &'p Plan, id: exact_plan::NodesId) -> Self {
        let node = p.node(id);
        Self {
            node_type: node.node_type,
            root: node.parent.is_none() && node.arm.is_none(),
            press: node
                .handlers
                .iter()
                .any(|id| p.handler(id).event == EventKind::Press),
            control: literal_prop(p, &node, "type").map(|id| p.str(id)),
        }
    }
}

pub(super) fn literal_prop(p: &Plan, node: &exact_plan::NodesRow, name: &str) -> Option<StrId> {
    node.bindings
        .iter()
        .map(|id| p.binding(id))
        .filter(|b| {
            b.kind == BindingKind::Prop && catalog::name(catalog::PROPS, b.id) == Some(name)
        })
        .last()
        .and_then(|b| crate::direct(p.code(b.expr), Opcode::Str))
        .map(StrId)
}
pub(super) fn button(p: &Plan, n: &exact_plan::NodesRow) -> bool {
    catalog::name(catalog::NODES, n.node_type.into()) == Some("Control")
        && literal_prop(p, n, "type").is_some_and(|id| p.str(id) == "button")
}
