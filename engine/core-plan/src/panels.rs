//! A navigation tab's panel. The current engine makes a panel's contents when its tab is
//! first selected; the core mounts every node at boot, so admission refuses a plan with
//! such a panel by `navigation.tab-panel`.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use crate::{
    catalog,
    sites::{enclosing, literal_prop},
};
use exact_plan::{BindingKind, NodesId, Plan};

fn binds(p: &Plan, n: NodesId, name: &str) -> bool {
    (p.node(n).bindings.iter())
        .map(|id| p.binding(id))
        .any(|b| b.kind == BindingKind::Prop && catalog::name(catalog::PROPS, b.id) == Some(name))
}

/// The plan's tab panels: each node whose role is the literal `tabpanel` and whose
/// nearest ancestor with a navigation key is a navigation root, which binds the back
/// action too.
pub(super) fn deferred(p: &Plan) -> usize {
    let panel = |n: &NodesId| {
        let role = literal_prop(p, &p.node(*n), crate::vocab::PropId::AccessibilityRole);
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
