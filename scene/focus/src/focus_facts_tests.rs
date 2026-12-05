use super::*;
use exact_engine_api::host_seams::web_runtime::{DomOp as Op, WebDom};
use exact_scene::{Acknowledgement, Authored, Item, Kind, Node, Role, Tables};
use exact_scene_schema::dom::PropValue;
use exact_scene_schema::NodeType;

#[test]
#[ignore = "inline membership invalidation only finds descendant-scoped owners"]
fn awaited_direct_inline_role_marks_the_owner_unprojected() {
    let mut kernel = WebDom::with_monospace();
    let prop = |id, prop, value| Op::SetProp { id, prop, value };
    let role = |id, value: &str| prop(id, PropId::AccessibilityRole, PropValue::from(value));
    kernel
        .commit(&[
            Op::CreateView { id: 1, node_type: NodeType::Text },
            Op::CreateView { id: 2, node_type: NodeType::Image },
            Op::CreateView { id: 3, node_type: NodeType::Text },
            Op::CreateView { id: 4, node_type: NodeType::Image },
            role(1, "radiogroup"),
            role(2, "radio"),
            role(4, "radio"),
            prop(3, PropId::Text, "Inline".into()),
            prop(2, PropId::Focusable, true.into()),
            prop(3, PropId::Focusable, true.into()),
            prop(4, PropId::Focusable, true.into()),
            Op::SetChildren { id: 1, children: vec![2, 3, 4] },
            Op::AttachRoot { id: 1 },
        ])
        .unwrap();
    assert!(kernel.node(3).unwrap().is_inline_run());

    // Only mounted identities and child edges reach the focus collector.
    let mut tables = Tables { roots: vec![1], ..Tables::default() };
    for (id, kind, children, role) in [
        (1, Kind::Text, vec![2, 4], Role::Radiogroup),
        (2, Kind::Box, vec![], Role::Radio),
        (4, Kind::Box, vec![], Role::Radio),
    ] {
        let generation = kernel.node(id).unwrap().key.generation;
        tables.items.push(Item {
            node: Node::new(id, generation, kind as u32, 0, 0., 0., 1., 1.),
            children,
        });
        tables.sides.roles.insert(id.into(), (Authored::new(id, role as u32, 0, 0), String::new()));
    }
    let mut core = Producer::new(1, 1).unwrap();
    let before = core.walked(tables.clone()).unwrap().unwrap();
    let mut live = FocusFacts::default();
    live.accept(live.collect(&kernel, &core, Some(&before)).unwrap());
    core.acknowledge(&Acknowledgement::new(1, before.header.revision, 1)).unwrap();

    kernel.commit(&[role(3, "radio")]).unwrap();
    assert!(core.walked(tables.clone()).unwrap().is_none());
    let delta = live.collect(&kernel, &core, None).unwrap();

    let mut cold = Producer::new(1, 1).unwrap();
    let whole = cold.walked(tables).unwrap().unwrap();
    let rebuilt = FocusFacts::default().collect(&kernel, &cold, Some(&whole)).unwrap();
    let marked = |change: &Change| {
        change.facts.iter().any(|fact| {
            matches!(
                fact,
                Fact::Composite { policy, .. } if policy & policy::UNPROJECTED != 0
            )
        })
    };
    assert!(marked(&rebuilt));
    assert!(marked(&delta), "inline radio leaves its direct-child composite projected");
}
