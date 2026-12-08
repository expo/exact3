use super::Graph;
use exact_kernel::PropId;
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
    let view = exact_plan::PlanView::new(plan);
    for (parent, arm) in (0..plan.nodes.len())
        .map(|i| {
            let id = NodesId(i as u32);
            (view.node_parent(id), view.node_arm(id))
        })
        .chain((0..plan.regions.len()).map(|i| {
            let id = exact_plan::RegionsId(i as u32);
            (view.region_parent(id), view.region_arm(id))
        }))
    {
        graph.count(1);
        if let Some(parent) = parent.filter(|p| view.node_arm(*p) == arm) {
            nodes[parent.0 as usize].children += 1;
        }
    }
    let mut carried = vec![false; plan.arms.len()];
    for (ri, row) in plan.regions.iter().enumerate() {
        let rid = exact_plan::RegionsId(ri as u32);
        graph.count(1);
        let Some(parent) = view.region_parent(rid) else {
            continue;
        };
        let node = &nodes[parent.0 as usize];
        if row.kind == RegionKind::When
            && node.panel
            && node.children == 1
            && view.region_arm(rid) == view.node_arm(parent)
            && has_navigation_root(plan, &view, &nodes, parent, graph)
        {
            if let Some(&arm) = view.region_arms(rid).first() {
                carried[arm.0 as usize] = true;
            }
        }
    }
    carried
}

fn has_navigation_root(
    plan: &Plan,
    view: &exact_plan::PlanView,
    nodes: &[Node],
    mut at: NodesId,
    graph: &mut Graph,
) -> bool {
    loop {
        graph.count(1);
        let mut parent = view.node_parent(at);
        let mut arm = view.node_arm(at);
        while parent.is_none() {
            graph.count(1);
            let Some(owner) = arm else { return false };
            let rid = plan.arm(owner).region;
            parent = view.region_parent(rid);
            arm = view.region_arm(rid);
        }
        at = parent.unwrap();
        if let Some(root) = nodes[at.0 as usize].navigation {
            return root;
        }
    }
}
