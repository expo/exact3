use exact_kernel::{Op, PropId};
use exact_plan::Plan;
use exact_scene::Acknowledgement;
use std::io::{self, Write};

mod publisher;

fn main() {
    let plan = Plan::decode(include_bytes!("fixture.plan")).unwrap();
    let mut kernel = exact_core_engine::project_static_kernel(&plan).unwrap();
    let mut publisher = publisher::Publisher::new();
    let subject = std::env::args().nth(1).expect("choose the compiled subject");
    let mut bytes = io::stdout().lock();
    for turn in 0..2 {
        if turn == 1 {
            let (id, prop) = if subject == "hello" {
                let node = kernel.preorder_where(&kernel.roots(), |kind, _| {
                    kind == exact_kernel::NodeType::Text
                })[0];
                (node, PropId::Text)
            } else {
                let node =
                    kernel.node_by_key(kernel.find_first_by_test_id("button").unwrap()).unwrap();
                (
                    node.id,
                    if subject == "form" { PropId::TabIndex } else { PropId::AccessibilityLabel },
                )
            };
            let value = if prop == PropId::TabIndex { 4i64.into() } else { "Updated".into() };
            let mut ops = vec![Op::SetProp { id, prop, value }];
            if subject == "form" {
                ops.push(Op::SetProp {
                    id,
                    prop: PropId::AccessibilityLabel,
                    value: "Updated".into(),
                });
            }
            kernel.apply(0, 0, &ops).unwrap();
        }
        let (scene, focus) = publisher.next(&kernel);
        let header = scene.header;
        let ack = Acknowledgement::new(header.session, header.revision, header.generation);
        serde_json::to_writer(&mut bytes, &(scene.size(), scene, focus)).unwrap();
        bytes.write_all(b"\n").unwrap();
        publisher.acknowledge(ack);
    }
}
