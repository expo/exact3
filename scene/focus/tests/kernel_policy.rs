#[path = "support/dom_focus.rs"]
#[allow(dead_code)]
mod dom_focus;
#[path = "support/tree.rs"]
#[allow(dead_code)]
mod tree;

use dom_focus::DomFocusExt;
use exact_engine_api::host_seams::web_runtime::{DomOp as Op, WebDom as Kernel};
use exact_scene_focus::{find, Arrow, Axis, Composite, Direction, Node, Query, Target};
use exact_scene_schema::dom::{PropValue, ViewId};
use exact_scene_schema::{NodeType, PropId};
use std::cell::Cell;
use tree::{control, key, mounted, Reader, Seed, Tree};

const BEFORE: u32 = 90;
const AFTER: u32 = 91;
const ROOT: u32 = 100;

fn tabs(members: u32, named: u32, disabled: u32, aria_disabled: Option<u32>) -> Kernel {
    let mut ops = vec![
        Op::CreateView { id: ROOT, node_type: NodeType::View },
        Op::CreateView { id: BEFORE, node_type: NodeType::Pressable },
        Op::CreateView { id: AFTER, node_type: NodeType::Pressable },
        Op::CreateView { id: 1, node_type: NodeType::View },
        Op::SetProp {
            id: 1,
            prop: PropId::AccessibilityRole,
            value: PropValue::Str("tablist".into()),
        },
    ];
    for id in 2..members + 2 {
        ops.extend([
            Op::CreateView { id, node_type: NodeType::Pressable },
            Op::SetProp {
                id,
                prop: PropId::AccessibilityRole,
                value: PropValue::Str("tab".into()),
            },
        ]);
        for (applies, prop) in [
            (id == named, PropId::AccessibilitySelected),
            (id == disabled, PropId::Disabled),
            (Some(id) == aria_disabled, PropId::AccessibilityDisabled),
        ] {
            if applies {
                ops.push(Op::SetProp { id, prop, value: PropValue::Bool(true) });
            }
        }
    }
    ops.push(Op::SetChildren { id: 1, children: (2..members + 2).rev().collect() });
    ops.push(Op::SetChildren { id: ROOT, children: vec![BEFORE, 1, AFTER] });
    ops.push(Op::AttachRoot { id: ROOT });
    let mut kernel = Kernel::with_monospace();
    kernel.commit(&ops).unwrap();
    kernel
}

fn projection(members: u32, named: ViewId, disabled: u32, aria_disabled: Option<u32>) -> Tree {
    let root = u64::from(ROOT);
    let mut tree = Tree { active: Some(root), ..Tree::default() };
    tree.add(root, None, Node::default());
    tree.add(BEFORE.into(), Some(root), control());
    let composite = Composite {
        len: members,
        preferred: Some(members + 1 - named),
        container_entry: false,
        axis: Axis::Horizontal,
        wrap: true,
        ends: true,
        aria_disabled_focusable: true,
        unprojected: false,
    };
    tree.add(1, Some(root), Node { composite: Some(composite), ..Node::default() });
    for id in 2..members + 2 {
        tree.add(
            id.into(),
            Some(1),
            Node {
                disabled: id == disabled,
                aria_disabled: Some(id) == aria_disabled,
                ..control()
            },
        );
    }
    tree.set_members(1, (2..members + 2).rev().map(u64::from).collect());
    tree.add(AFTER.into(), Some(root), control());
    tree
}

#[test]
fn generated_tablist_entry_and_keys_agree_with_kernel() {
    let mut compared = 0;
    for members in 4..9 {
        for named in 2..members + 2 {
            for disabled in 2..members + 2 {
                let kernel = tabs(members, named, disabled, None);
                let tree = projection(members, named, disabled, None);
                let counts = Cell::default();
                let reader = Reader::new(&tree, &counts);
                assert_eq!(find(&reader, Query::First, |_| true), Ok(Some(mounted(BEFORE.into()))));
                for refused in [None, Some(named)] {
                    let mut expected = Vec::new();
                    let selected = (2..members + 2).find(|&id| {
                        kernel.role_tab_stop(id, None, |candidate| Some(candidate) != refused)
                            == Some(true)
                    });
                    let mut landed = Vec::new();
                    let stop = kernel.role_tab_order(2, None).unwrap();
                    for id in stop.order {
                        expected.push(u64::from(id));
                        if Some(id) == selected {
                            break;
                        }
                    }
                    let actual = find(&reader, Query::Next(BEFORE.into()), |target| {
                        let id = key(target);
                        landed.push(id);
                        Some(id as u32) != refused
                    });
                    assert_eq!(actual, Ok(selected.map(|id| mounted(id.into()))));
                    assert_eq!(landed, expected);
                    let from = selected.unwrap();
                    assert_eq!(
                        find(&reader, Query::Next(from.into()), |_| true),
                        Ok(Some(mounted(AFTER.into())))
                    );
                    compared += 2;
                }

                let from = u64::from(members + 1);
                for (command, query) in [
                    ("Home", Query::Home(from)),
                    ("End", Query::End(from)),
                    ("ArrowLeft", Query::Arrow(from, Arrow::Left, Direction::Ltr)),
                    ("ArrowRight", Query::Arrow(from, Arrow::Right, Direction::Ltr)),
                ] {
                    let allows = |id| id != 2 && id != 3;
                    let mut kernel_offers = vec![];
                    let answer = kernel
                        .role_step(members + 1, command, None, |id| {
                            kernel_offers.push(u64::from(id));
                            allows(id)
                        })
                        .unwrap();
                    let mut reader_offers = vec![];
                    let actual = find(&reader, query, |target| {
                        let id = key(target);
                        reader_offers.push(id);
                        allows(id as u32)
                    });
                    let landing = kernel_offers.last().filter(|&&id| allows(id as u32)).copied();
                    assert_eq!(actual, Ok(landing.map(mounted)));
                    assert_eq!(landing.unwrap_or(from), u64::from(answer.0));
                    assert_eq!(reader_offers, kernel_offers);
                    assert!(!answer.1);
                    compared += 1;
                }
            }
        }
    }
    eprintln!("kernel role policy: {compared} comparisons");
    assert_eq!(compared, 1_520);
}

#[test]
fn seeded_aria_disabled_distinguishes_discovery_from_native_disability() {
    let kernel = tabs(4, 2, 4, Some(3));
    assert_eq!(kernel.role_step(2, "ArrowLeft", None, |_| true), Some((5, false)));
    let mut tree = projection(4, 2, 4, Some(3));
    let move_left = |tree: &Tree, seed| {
        let counts = Cell::default();
        find(
            &Reader::with_seed(tree, &counts, seed),
            Query::Arrow(2, Arrow::Left, Direction::Ltr),
            |target| target != Target::Mounted(5),
        )
    };
    assert_eq!(move_left(&tree, Seed::None), Ok(Some(mounted(3))));
    assert_eq!(move_left(&tree, Seed::DropAriaDisabled), Ok(None));
    tree.items.get_mut(&1).unwrap().node.composite.as_mut().unwrap().aria_disabled_focusable =
        false;
    assert_eq!(move_left(&tree, Seed::None), Ok(None));

    tree.items.get_mut(&1).unwrap().node.composite.as_mut().unwrap().axis = Axis::Vertical;
    let counts = Cell::default();
    let reader = Reader::new(&tree, &counts);
    assert_eq!(find(&reader, Query::Arrow(5, Arrow::Left, Direction::Ltr), |_| true), Ok(None));
    assert_eq!(
        find(&reader, Query::Arrow(5, Arrow::Down, Direction::Ltr), |_| true),
        Ok(Some(mounted(2)))
    );
}
