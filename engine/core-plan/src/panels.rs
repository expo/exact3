//! A navigation tab's panel. The current engine makes a panel's contents when its tab is
//! first selected; the core mounts every node at boot, so admission refuses a plan with
//! such a panel by `navigation.tab-panel`.
use crate::{catalog, sites::literal_prop};
use exact_plan::{BindingKind, NodesId, Plan};

fn binds(p: &Plan, n: NodesId, name: &str) -> bool {
    (p.node(n).bindings.iter())
        .map(|id| p.binding(id))
        .any(|b| b.kind == BindingKind::Prop && catalog::name(catalog::PROPS, b.id) == Some(name))
}

/// A site's enclosing node: its parent, else the parent of its arm's region.
fn enclosing(p: &Plan, n: NodesId) -> Option<NodesId> {
    let node = p.node(n);
    if node.parent.is_some() {
        return node.parent;
    }
    let mut arm = node.arm;
    while let Some(a) = arm {
        let region = p.region(p.arm(a).region);
        if region.parent.is_some() {
            return region.parent;
        }
        arm = region.arm;
    }
    None
}

/// The plan's tab panels: each node whose role is the literal `tabpanel` and whose
/// nearest ancestor with a navigation key is a navigation root, which binds the back
/// action too.
pub(super) fn deferred(p: &Plan) -> usize {
    let panel = |n: &NodesId| {
        let role = literal_prop(p, &p.node(*n), exact_kernel::PropId::AccessibilityRole);
        if role.map(|id| p.str(id)) != Some("tabpanel") {
            return false;
        }
        let mut at = enclosing(p, *n);
        while let Some(a) = at {
            if binds(p, a, "navigationKey") {
                return binds(p, a, "navigationBack");
            }
            at = enclosing(p, a);
        }
        false
    };
    (0..p.nodes.len() as u32).map(NodesId).filter(panel).count()
}
