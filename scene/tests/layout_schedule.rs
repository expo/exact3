//! A scheduled pass has the same publication bytes as an unconditional pass.
#[allow(dead_code)]
#[path = "support/receipt_reference.rs"]
mod reference;
use exact_engine_api::host_seams::web_runtime::{DomOp as Op, WebDom as Kernel};
use exact_scene::{Acknowledgement, Facts, Producer};
use exact_scene_schema::dom::Offer;
use exact_scene_schema::{NodeType, PropId};

fn compare(skip_needed: bool) {
    let mut actual = Kernel::with_monospace();
    let mut oracle = Kernel::with_monospace();
    let mut p = Producer::new(1, 1).unwrap();
    let mut q = reference::Producer::new(1, 1).unwrap();
    let offer = Offer::definite(120., 500.);
    let mount = vec![
        Op::CreateView { id: 1, node_type: NodeType::View },
        Op::CreateView { id: 2, node_type: NodeType::Text },
        Op::SetChildren { id: 1, children: vec![2] },
        Op::SetProp { id: 2, prop: PropId::Text, value: "short".into() },
        Op::AttachRoot { id: 1 },
    ];
    for (turn, ops) in [
        mount,
        vec![],
        vec![Op::SetProp {
            id: 2,
            prop: PropId::Text,
            value: "a much longer line that must wrap onto several lines".into(),
        }],
        vec![Op::SetProp { id: 2, prop: PropId::AccessibilityLabel, value: "name".into() }],
        vec![],
    ]
    .into_iter()
    .enumerate()
    {
        actual.commit(&ops).unwrap();
        oracle.commit(&ops).unwrap();
        let before = actual.retained_fingerprint();
        let needed = actual.needs_layout(1, offer).unwrap();
        assert_eq!(actual.retained_fingerprint(), before, "the question is read-only");
        if turn == 1 || turn == 3 || turn == 4 {
            assert!(!needed);
        }
        if needed && !(skip_needed && turn == 2) {
            actual.compute_layout(1, offer).unwrap();
        }
        oracle.compute_layout(1, offer).unwrap();
        let a = p.publish(&actual, &Facts::default()).unwrap();
        let b = q.publish(&oracle, &Facts::default()).unwrap();
        assert_eq!(serde_json::to_vec(&a).unwrap(), serde_json::to_vec(&b).unwrap(), "turn {turn}");
        if let Some(r) = a {
            let ack = Acknowledgement::new(1, r.header.revision, 1);
            p.acknowledge(&ack).unwrap();
            q.acknowledge(&ack).unwrap();
        }
    }
    for offer in [Offer::definite(60., 500.), Offer::definite(60., 700.)] {
        assert!(actual.needs_layout(1, offer).unwrap());
        actual.compute_layout(1, offer).unwrap();
        assert!(!actual.needs_layout(1, offer).unwrap());
    }
}
#[test]
fn scheduled_layout_equals_unconditional_revision_bytes() {
    compare(false);
}
#[test]
fn seeded_skipped_text_layout_is_refused_by_revision_bytes() {
    assert!(std::panic::catch_unwind(|| compare(true)).is_err());
}
