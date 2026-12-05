use exact_engine_api::host_seams::web_runtime::{DomOp as Op, WebDom as Kernel};
use exact_scene::{walk, Acknowledgement, Facts, Producer, Snapshot};
use exact_scene_schema::dom::{Offer, PropValue};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::css::{StyleProps, StyleValue};
use exact_style_api::StyleId;

fn prop(id: u32, prop: PropId, value: impl Into<PropValue>) -> Op {
    Op::SetProp { id, prop, value: value.into() }
}

fn tree(retained: u32) -> Kernel {
    let mut k = Kernel::with_monospace();
    let mut size = StyleProps::default();
    size.set_dynamic(StyleId::Width, &StyleValue::Number(80.)).unwrap();
    size.set_dynamic(StyleId::Height, &StyleValue::Number(40.)).unwrap();
    let mut ops = (1..=6 + retained)
        .map(|id| Op::CreateView {
            id,
            node_type: if matches!(id, 4 | 5) { NodeType::Pressable } else { NodeType::View },
        })
        .collect::<Vec<_>>();
    ops.extend([
        Op::SetChildren { id: 1, children: [2, 5].into_iter().chain(7..7 + retained).collect() },
        Op::SetChildren { id: 2, children: vec![3] },
        Op::SetChildren { id: 3, children: vec![6] },
        Op::SetChildren { id: 6, children: vec![4] },
        prop(2, PropId::Inert, true),
        prop(4, PropId::Text, "Inside"),
        prop(5, PropId::Text, "Outside"),
        Op::SetStyle { id: 4, patch: Box::new(size) },
        Op::AttachRoot { id: 1 },
    ]);
    k.commit(&ops).unwrap();
    k.compute_layout(1, Offer::definite(320., 480.)).unwrap();
    k
}

fn inherits(s: &Snapshot) {
    assert_eq!(
        [2, 3, 6, 4, 5].map(|id| s.inert(id)),
        [true, true, true, true, false],
        "inert subtree"
    );
}

#[test]
#[should_panic(expected = "inert subtree")]
fn seeded_missing_authored_flag_is_refused() {
    let mut producer = Producer::new(7, 1).unwrap();
    let mut first = producer.publish(&tree(0), &Facts::default()).unwrap().unwrap();
    first.nodes.iter_mut().find(|n| n.node == 2).unwrap().flags &=
        !exact_scene::flag::AUTHOREDINERT;
    let mut applied = Snapshot::default();
    applied.apply(&first).unwrap();
    inherits(&applied);
}

#[test]
fn authored_inert_inherits_and_clears_with_one_node_record() {
    for retained in [8, 64] {
        receipt(retained);
    }
}

fn receipt(retained: u32) {
    let mut k = tree(retained);
    let facts = Facts::default();
    let mut producer = Producer::new(7, 1).unwrap();
    let first = producer.publish(&k, &facts).unwrap().unwrap();
    let mut applied = Snapshot::default();
    applied.apply(&first).unwrap();
    inherits(&applied);
    assert!(!applied.takes_input(4));
    assert!(applied.takes_input(5));
    assert_eq!(
        applied.reading_order(),
        [1, 5].into_iter().chain(7..7 + retained).collect::<Vec<_>>()
    );
    assert!(applied.all_reading_order().contains(&4));
    let (x, y, w, h) = applied.window_frame(4).unwrap();
    let hit = |s: &Snapshot| s.hit(x + w / 2., y + h / 2., &|_| (0., 0.));
    assert_ne!(hit(&applied), Some(4));

    let clear = Op::ClearProp { id: 2, prop: PropId::Inert };
    let bad_batch = [clear.clone(), Op::AttachRoot { id: u32::MAX }];
    assert!(k.commit(&bad_batch).is_err());
    producer.acknowledge(&Acknowledgement::new(7, first.header.revision, 1)).unwrap();
    assert!(producer.publish(&k, &facts).unwrap().is_none());
    inherits(producer.snapshot());

    producer.refused();
    let first = producer.publish(&k, &facts).unwrap().unwrap();
    applied.apply(&first).unwrap();
    k.commit(&[clear]).unwrap();
    assert!(producer.publish(&k, &facts).unwrap().is_none());
    inherits(producer.snapshot());
    producer.acknowledge(&Acknowledgement::new(7, first.header.revision, 1)).unwrap();
    #[cfg(debug_assertions)]
    let start = std::time::Instant::now();
    let change = producer.publish(&k, &facts).unwrap().expect("clearing inert publishes");
    assert_eq!((change.header.whole, change.header.base), (0, first.header.revision));
    assert_eq!(change.nodes.iter().map(|n| n.node).collect::<Vec<_>>(), [2]);
    assert_eq!(change.header.tables, 1 << exact_scene::Table::Node as u32);
    assert!(change.removals.is_empty());
    #[cfg(debug_assertions)]
    eprintln!("{retained} retained siblings: one node record in {:?}", start.elapsed());
    let mut wrong_base = change.clone();
    wrong_base.header.base += 1;
    assert!(applied.apply(&wrong_base).unwrap_err().contains("does not follow"));
    inherits(&applied);
    applied.apply(&change).unwrap();
    assert_eq!([2, 3, 6, 4, 5].map(|id| applied.inert(id)), [false; 5]);
    assert_eq!(applied.reading_order(), applied.all_reading_order());
    assert_eq!(hit(&applied), Some(4));
    assert_eq!(applied.tables(), walk(&k, &facts).unwrap());
}

#[test]
fn authored_inert_starts_again_inside_the_open_modal() {
    let mut k = tree(0);
    k.commit(&[
        prop(1, PropId::NavigationBack, "back"),
        prop(2, PropId::NavigationKey, "1"),
        prop(2, PropId::NavigationBack, "back"),
        prop(3, PropId::NavigationKey, "2"),
        prop(3, PropId::NavigationPresentation, "modal"),
    ])
    .unwrap();
    let visits = [(1, "/".into()), (2, "/modal".into())];
    let facts = Facts { visits: &visits, ..Facts::default() };
    let fresh = |k: &Kernel| {
        let mut producer = Producer::new(7, 1).unwrap();
        producer.walked(walk(k, &facts).unwrap()).unwrap();
        producer.snapshot().clone()
    };
    // HTML 6.3.1: a modal escapes ancestor inertness. An inert attribute on the
    // modal itself or on an element inside it still makes that subtree inert.
    let open = fresh(&k);
    assert_eq!([2, 3, 6, 4].map(|id| open.inert(id)), [true, false, false, false]);
    assert!(open.reading_order().contains(&4));
    let (x, y, w, h) = open.window_frame(4).unwrap();
    let hit = |s: &Snapshot| s.hit(x + w / 2., y + h / 2., &|_| (0., 0.));
    assert_eq!(hit(&open), Some(4));
    for (_batch, id) in [(3, 6), (5, 3)] {
        k.commit(&[prop(id, PropId::Inert, true)]).unwrap();
        let scene = fresh(&k);
        assert_eq!(scene.inert(3), id == 3);
        assert!(scene.inert(6));
        assert!(scene.inert(4));
        assert_ne!(hit(&scene), Some(4));
        k.commit(&[Op::ClearProp { id, prop: PropId::Inert }]).unwrap();
    }
    k.commit(&[prop(3, PropId::NavigationPresentation, "")]).unwrap();
    assert_eq!([2, 3, 4].map(|id| fresh(&k).inert(id)), [true, true, true]);
    k.commit(&[
        prop(3, PropId::NavigationPresentation, "modal"),
        Op::ClearProp { id: 2, prop: PropId::NavigationBack },
    ])
    .unwrap();
    let covered = fresh(&k);
    assert_eq!([2, 3, 4].map(|id| covered.inert(id)), [true, true, true]);
    assert_ne!(hit(&covered), Some(4));
}

#[cfg(exact_scene_admission)]
#[test]
#[ignore = "awaits publishing kernel-authored inert on a metadata node"]
fn a_head_record_carries_its_kernel_inert_flag() {
    let source = r#"component App
  view
    column
      head inert=true title="Title"
"#;
    let error = contract::compile(source).expect_err("source cannot author inert on head");
    assert!(error.message.contains("inert"), "{error:?}");

    let mut kernel = tree(0);
    kernel
        .commit(&[
            Op::CreateView { id: 7, node_type: NodeType::Head },
            Op::SetChildren { id: 1, children: vec![2, 5, 7] },
        ])
        .unwrap();
    let facts = Facts::default();
    let mut producer = Producer::new(7, 1).unwrap();
    let first = producer.publish(&kernel, &facts).unwrap().unwrap();
    producer.acknowledge(&Acknowledgement::new(7, first.header.revision, 1)).unwrap();
    assert!(!producer.snapshot().inert(7));
    kernel.commit(&[prop(7, PropId::Inert, true)]).unwrap();
    assert_eq!(kernel.node(7).unwrap().props.bool(PropId::Inert), Some(true));
    let delta = producer.publish(&kernel, &facts).unwrap();
    let mut cold = Producer::new(7, 1).unwrap();
    cold.walked(walk(&kernel, &facts).unwrap()).unwrap();
    assert!(
        delta.is_some() && producer.snapshot().inert(7) && cold.snapshot().inert(7),
        "head metadata drops its kernel-authored inert flag"
    );
}
