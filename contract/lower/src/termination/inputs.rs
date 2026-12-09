use super::Graph;
use exact_kernel_style::PropId;
use exact_plan::{BindingKind, NodesId, Opcode, Plan, RegionKind, StrId};

#[derive(Default)]
struct Node {
    panel: bool,
    navigation: Option<bool>,
    children: usize,
}

/// A reload carries root slots and the slots of a directly owned tab panel
/// arm. Other instance slots are initialized when their arm is created.
pub(super) fn carried_panels(plan: &Plan, graph: &mut Graph) -> Vec<bool> {
    let mut nodes = Vec::with_capacity(plan.nodes.len());
    for row in plan.nodes.iter() {
        graph.count(1);
        let mut panel = false;
        let mut key = false;
        let mut back = false;
        let mut id = false;
        for binding in row.bindings.iter() {
            graph.count(1);
            let b = plan.binding(binding);
            if b.kind != BindingKind::Prop {
                continue;
            }
            match PropId::from_wire(b.id) {
                Some(PropId::Id) => id = true,
                Some(PropId::NavigationKey) => key = true,
                Some(PropId::NavigationBack) => back = true,
                Some(PropId::AccessibilityRole) => {
                    // The runner follows at-read aliases for a literal role.
                    // Each hop consumes one of read_code's 64 lookups.
                    graph.count(64);
                    let (code, _) = plan.read_code(plan.code(b.expr));
                    if let [op, a, b, c, d, ret] = code {
                        panel |= *op == Opcode::Str as u8
                            && *ret == Opcode::Return as u8
                            && plan.str(StrId(u32::from_le_bytes([*a, *b, *c, *d]))) == "tabpanel";
                    }
                }
                _ => {}
            }
        }
        nodes.push(Node {
            panel: panel && id,
            navigation: key.then_some(back),
            ..Node::default()
        });
    }
    for (parent, arm) in plan
        .nodes
        .iter()
        .map(|row| (row.parent, row.arm))
        .chain(plan.regions.iter().map(|row| (row.parent, row.arm)))
    {
        graph.count(1);
        if let Some(parent) = parent.filter(|p| plan.node(*p).arm == arm) {
            nodes[parent.0 as usize].children += 1;
        }
    }
    let mut carried = vec![false; plan.arms.len()];
    for row in plan.regions.iter() {
        graph.count(1);
        let Some(parent) = row.parent else { continue };
        let node = &nodes[parent.0 as usize];
        if row.kind == RegionKind::When
            && node.panel
            && node.children == 1
            && row.arm == plan.node(parent).arm
            && has_navigation_root(plan, &nodes, parent, graph)
        {
            if let Some(arm) = row.arms.iter().next() {
                carried[arm.0 as usize] = true;
            }
        }
    }
    carried
}

fn has_navigation_root(plan: &Plan, nodes: &[Node], mut at: NodesId, graph: &mut Graph) -> bool {
    loop {
        graph.count(1);
        let node = plan.node(at);
        let mut parent = node.parent;
        let mut arm = node.arm;
        while parent.is_none() {
            graph.count(1);
            let Some(owner) = arm else { return false };
            let region = plan.region(plan.arm(owner).region);
            parent = region.parent;
            arm = region.arm;
        }
        at = parent.unwrap();
        if let Some(root) = nodes[at.0 as usize].navigation {
            return root;
        }
    }
}
