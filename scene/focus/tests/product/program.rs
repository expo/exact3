use exact_engine_api::host_seams::web_runtime::{
    DomOp as Op, WebDom as Kernel, WebRunner as Runner,
};
use exact_plan::Plan;
use exact_scene::dom::SceneDom;
use exact_scene::Acknowledgement;
use exact_scene_schema::{NodeType, PropId};
use std::io::{self, Write};

mod publisher;

fn first_text(kernel: &Kernel) -> u32 {
    let mut stack: Vec<u32> = SceneDom::roots(kernel).into_iter().rev().collect();
    while let Some(id) = stack.pop() {
        let Some(node) = kernel.node(id) else { continue };
        if node.node_type == NodeType::Text {
            return id;
        }
        stack.extend(node.children().into_iter().rev());
    }
    panic!("no text node")
}

fn main() {
    let plan = Plan::decode(include_bytes!("fixture.plan")).unwrap();
    let mut app =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    let mut publisher = publisher::Publisher::new();
    let subject = std::env::args().nth(1).expect("choose the compiled subject");
    let mut bytes = io::stdout().lock();
    for turn in 0..2 {
        if turn == 1 {
            let kernel = app.kernel_mut();
            let (id, prop) = if subject == "hello" {
                (first_text(kernel), PropId::Text)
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
            kernel.commit(&ops).unwrap();
        }
        let (scene, focus) = publisher.next(app.kernel());
        let header = scene.header;
        let ack = Acknowledgement::new(header.session, header.revision, header.generation);
        serde_json::to_writer(&mut bytes, &(scene.size(), scene, focus)).unwrap();
        bytes.write_all(b"\n").unwrap();
        publisher.acknowledge(ack);
    }
}
