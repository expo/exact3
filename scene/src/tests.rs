use super::*;

fn refuses_policy(node: &str) {
    use exact_engine_api::host_seams::source::{DataError, DataSource};
    use exact_engine_api::host_seams::web_runtime::{WebDom, WebRunner};
    struct NoData;
    impl DataSource for NoData {
        fn query(
            &mut self,
            name: &str,
            _: &[exact_plan::Value],
        ) -> Result<exact_plan::Value, DataError> {
            Err(DataError::UnknownSource(name.into()))
        }
    }
    let plan =
        contract::compile(&format!("component Policy\n  view\n    box\n      {node}\n")).unwrap();
    let r =
        WebRunner::boot(plan, NoData, WebDom::with_monospace(), Default::default(), "/").unwrap();
    let k = crate::test_dom::TestDomRef(r.kernel());
    let child = k.node(k.roots()[0]).unwrap().children()[0];
    assert!(k.paint_order().iter().any(|(id, p)| *id == child && p.policy));
    let mut sink = Pack::<{ !(1 << Table::PaintOrder as u32) }>(Revision::default());
    let scene_node = crate::dom::SceneDom::node(&k, child).unwrap();
    let refusal = crate::paint::record(&k, &scene_node, &mut sink, false).unwrap_err();
    assert!(refusal.contains("PaintOrder") && refusal.contains("producer"), "{refusal}");
    assert!(Revision::after(&k, 1, 0).unwrap_err().contains("PaintOrder"));
}

#[test]
fn a_sink_without_stacking_refuses_canvas_policy() {
    refuses_policy("canvas width=20 height=20");
}
#[test]
fn a_sink_without_stacking_refuses_modal_policy() {
    use crate::test_dom::TestDom;
    use exact_engine_api::host_seams::web_runtime::DomOp as Op;
    use exact_scene_schema::{NodeType, PropId};
    let mut k = TestDom::with_monospace();
    k.commit(&[
        Op::CreateView { id: 1, node_type: NodeType::View },
        Op::CreateView { id: 2, node_type: NodeType::View },
        Op::SetProp { id: 2, prop: PropId::NavigationKey, value: "1".into() },
        Op::SetProp { id: 2, prop: PropId::NavigationPresentation, value: "modal".into() },
        Op::SetChildren { id: 1, children: vec![2] },
        Op::AttachRoot { id: 1 },
    ])
    .unwrap();
    assert!(k.paint_order().iter().any(|(id, p)| *id == 2 && p.policy));
    let mut sink = Pack::<{ !(1 << Table::PaintOrder as u32) }>(Revision::default());
    let scene_node = crate::dom::SceneDom::node(&k, 2).unwrap();
    let refusal = crate::paint::record(&k, &scene_node, &mut sink, false).unwrap_err();
    assert!(refusal.contains("PaintOrder") && refusal.contains("producer"), "{refusal}");
    assert!(Revision::after(&k, 1, 0).unwrap_err().contains("PaintOrder"));
}
#[test]
fn a_sink_without_stacking_refuses_symbol_policy() {
    refuses_policy("image \"symbol:star\" width=20 height=20");
}
#[test]
fn a_sink_without_stacking_refuses_glass_policy() {
    refuses_policy("button buttonStyle=\"glass\"\n        text \"Save\"");
}

#[test]
fn schema_owns_tiering_roles_and_debug_fields() {
    assert_eq!(Kind::Box.tier(Host::Uikit, 0), Tier::Nothing);
    assert_eq!(Kind::Box.tier(Host::Uikit, flag::FOCUSABLE), Tier::View);
    assert_eq!(Kind::Text.tier(Host::Uikit, 0), Tier::View);
    assert_eq!(Kind::Text.tier(Host::Painted, 0), Tier::Layer);
    assert_eq!(Kind::Pressable.tier(Host::Painted, Kind::Pressable.flags()), Tier::Nothing);
    assert_eq!(Kind::Box.tier(Host::Android, 0), Tier::Nothing);
    assert_eq!(Kind::Box.tier(Host::Android, flag::FOCUSABLE), Tier::Nothing);
    assert_eq!(Kind::Text.tier(Host::Android, 0), Tier::Layer);
    assert_eq!(Kind::Button.tier(Host::Android, Kind::Button.flags()), Tier::Layer);
    assert_eq!(Kind::Field.tier(Host::Android, Kind::Field.flags()), Tier::View);
    assert_eq!(Kind::Scroll.tier(Host::Android, Kind::Scroll.flags()), Tier::Layer);
    assert_eq!(Kind::Pressable.role(), Role::Button);
    assert!(Kind::Button.drawn_by_role() && Kind::Field.drawn_by_role());
    assert!(!Kind::Pressable.drawn_by_role() && !Kind::Text.drawn_by_role());
    assert!(Role::Button.from_content() && !Role::Textbox.from_content());
    assert_ne!(Kind::Field.flags() & flag::EDITABLE, 0);
    assert_eq!(Role::named("textbox"), Some(Role::Textbox));
    assert_eq!(Role::of(Role::List as u32), Some(Role::List));
    assert_eq!(Presentation::from_kernel("modal"), Some(Presentation::Sheet));
    assert_eq!(Presentation::from_kernel("sheet"), Some(Presentation::Sheet));
    assert_eq!(Presentation::from_kernel(""), Some(Presentation::Push));
    assert_eq!(Presentation::from_kernel("fullscreen"), Some(Presentation::FullScreen));
    assert_eq!(Presentation::from_kernel("full-screen"), Some(Presentation::FullScreen));
    assert_eq!(Presentation::from_kernel("modal-on-compact"), Some(Presentation::ModalOnCompact));
    assert_eq!(Presentation::from_kernel("modalOnCompact"), Some(Presentation::ModalOnCompact));
    assert_eq!(Presentation::from_kernel("drawer"), None);
    use exact_scene_schema::controls::ControlKind;
    use exact_scene_schema::NodeType;
    assert_eq!(kind_of(NodeType::Control, Some(ControlKind::Button)), Some(Kind::Button));
    assert_eq!(kind_of(NodeType::Control, Some(ControlKind::Switch)), Some(Kind::Switch));
    assert_eq!(kind_of(NodeType::SvgPath, None), Some(Kind::SvgPart));
    assert_eq!(kind_of(NodeType::Control, None), None);
    assert!(Role::Tab.control() && Role::Tab.from_content() && !Role::Tabpanel.control());
    assert!(!Role::Generic.takes_name() && Role::Region.takes_name());
    assert_eq!(Role::List.contains(), &[Role::Listitem]);
    assert_eq!(Role::authored("Presentation"), Ok(Some(Role::None)));
    assert_eq!(Role::authored("nonsense tab link"), Ok(Some(Role::Tab)));
    assert!(Role::authored("doc-noteref").unwrap_err().contains("doc-noteref"), "an excluded role");
    assert_eq!(Role::authored(" "), Ok(None));
    assert!(Role::authored("nonsense").is_err());
    assert!(Role::Heading.presented(Host::Uikit) && !Role::Feed.presented(Host::Uikit));
    assert!(Role::Listitem.presented(Host::Uikit), "a list's row is a plain UIKit element");
    assert!(Role::Link.presented(Host::Uikit) && Kind::Progress.presented(Host::Uikit));
    assert!(Role::Listitem.presented(Host::Painted));
    assert!(Kind::Scroll.presented(Host::Uikit) && !Kind::Canvas.presented(Host::Uikit));
    assert!(Role::Heading.presented(Host::Android) && !Role::Feed.presented(Host::Android));
    assert!(Role::Textbox.presented(Host::Android) && Role::Button.presented(Host::Android));
    assert!(Kind::Field.presented(Host::Android) && Kind::Scroll.presented(Host::Android));
    assert!(!Kind::Canvas.presented(Host::Android));
    let non_modal = Entry::new(1, 2, 1, 0, Presentation::Push as u32, 1, 0);
    assert_eq!(non_modal.modal_group_id(), None);
    let modal = Entry::new(2, 3, 1, 0, Presentation::Sheet as u32, 2, 2);
    assert_eq!(modal.modal_group_id(), Some(2));
    assert_eq!(Shadow::new(5, 0, 1.0, 2.0, 4.0, 0.0, 0x11223344, 0x55667788, 0).node, 5);
    assert_eq!(PositionedPaintOrder::new(6, 2, 4, 1, 0).ancestor, 2);
    assert!(
        C_HEADER.contains("ExactSceneShadow")
            && C_HEADER.contains("ExactScenePositionedPaintOrder")
    );
    assert_eq!(serde_json::to_value(Node { node: 7, ..Node::default() }).unwrap()["node"], 7);
    assert!(C_HEADER.contains("uint64_t session;") && C_HEADER.contains("uint32_t text_offset;"));
    assert!(SWIFT.contains("var texts: UnsafeBufferPointer<ExactSceneText>"));
    assert!(SWIFT.contains("case .`button`: return .button"));
    assert!(SWIFT.contains("case .`switch`: return []"));
    assert!(SWIFT.contains("case `graphicsdocument` = "));
    assert!(SWIFT.contains("case .`box`: t = .`nothing`"));
}

#[test]
fn a_revision_reads_back_from_its_serialized_form() {
    let mut sides = Sides::default();
    let text = Text { node: 3, ..Text::default() };
    sides.texts.insert(3, (text, "Hello".into()));
    let item = Item { node: Node { node: 3, generation: 1, ..Node::default() }, children: vec![] };
    let header = Header { schema: SCHEMA, session: 2, revision: 1, whole: 1, ..Header::default() };
    let revision = encode(header, &[3], &[&item], &sides, vec![]).unwrap();
    assert_eq!(revision.header.tables, 1 << Table::Node as u32 | 1 << Table::Text as u32);
    let back: Revision = serde_json::from_value(serde_json::to_value(&revision).unwrap()).unwrap();
    assert_eq!(back, revision);
    assert_eq!(Tables::of(&back).unwrap().sides.texts[&3].1, "Hello");
}

#[test]
fn snapshots_refuse_wrong_order_session_and_generation() {
    let header = Header {
        schema: SCHEMA,
        session: 4,
        generation: 2,
        revision: 9,
        base: 7,
        ..Header::default()
    };
    let follows = |r: &Revision, (session, generation, revision)| {
        let header = Header { session, generation, revision, ..header };
        Snapshot { header, ..Snapshot::default() }.apply(r).is_ok()
    };
    let change = Revision { header, ..Revision::default() };
    assert!(follows(&change, (4, 2, 7)), "a change need not be its base plus one");
    assert!(!follows(&change, (5, 2, 7)));
    assert!(!follows(&change, (4, 1, 7)));
    assert!(!follows(&change, (4, 2, 6)));
    assert!(!follows(&change, (4, 2, 8)));
    let whole = Revision { header: Header { whole: 1, ..header }, ..Revision::default() };
    assert!(follows(&whole, (4, 2, 3)) && !follows(&whole, (4, 2, 9)));
}

/// Root 1 over node 2, which shows `text`.
fn text(text: &str) -> Tables {
    let item = |node, children: Vec<u32>| Item {
        node: Node { node, generation: 1, ..Node::default() },
        children,
    };
    let mut tables = Tables {
        roots: vec![1],
        items: vec![item(1, vec![2]), item(2, vec![])],
        ..Tables::default()
    };
    tables.sides.texts.insert(2, (Text { node: 2, ..Text::default() }, text.into()));
    tables
}

fn ack(revision: u64) -> Acknowledgement {
    Acknowledgement { session: 1, generation: 1, revision }
}

/// Hold 1, take 2 and apply it, change twice, acknowledge 2: one change follows, against 2.
/// Seeded, the producer forgets what is in flight, and so publishes while it is.
fn in_flight(seeded: bool) -> Refusal {
    let (mut producer, mut consumer) = (Producer::new(1, 1)?, Snapshot::default());
    consumer.apply(&producer.next(text("a"))?.ok_or("whole")?)?;
    producer.acknowledge(&ack(1))?;
    consumer.apply(&producer.next(text("b"))?.ok_or("a change")?)?;
    for t in ["c", "d"] {
        if seeded {
            producer.out = None;
        }
        if let Some(r) = producer.next(text(t))? {
            consumer.apply(&r)?;
        }
    }
    producer.acknowledge(&ack(2))?;
    let change = producer.take().ok_or("the change made on the acknowledgement")?;
    assert_eq!((change.header.revision, change.header.base, producer.take()), (3, 2, None));
    consumer.apply(&change)?;
    match consumer.tables() == text("d") {
        true => Ok(()),
        false => Err("revision 3 applied is not the fresh walk".into()),
    }
}

#[test]
fn one_revision_is_in_flight_and_what_changes_meanwhile_coalesces() {
    assert_eq!(in_flight(false), Ok(()));
}

#[test]
fn seeded_a_producer_that_publishes_while_one_is_in_flight() {
    let refusal = in_flight(true).unwrap_err();
    assert!(refusal.contains("revision 3 on base 1 does not follow the held 2"), "{refusal}");
}

#[test]
fn an_acknowledgement_of_a_replaced_revision_is_refused_by_name() {
    let mut producer = Producer::new(1, 1).unwrap();
    producer.next(text("a")).unwrap();
    producer.acknowledge(&ack(1)).unwrap();
    producer.offer(text("b")).unwrap();
    producer.offer(text("c")).unwrap();
    let refusal = producer.acknowledge(&ack(2)).unwrap_err();
    assert!(refusal.contains("revision 2 was replaced before it was taken"), "{refusal}");
    let refusal = producer.acknowledge(&ack(3)).unwrap_err();
    assert!(refusal.contains("revision 3 was published but not taken"), "{refusal}");
    let taken = producer.take().unwrap();
    assert_eq!((taken.header.revision, taken.header.base), (3, 1));
    producer.acknowledge(&ack(3)).unwrap();
    producer.offer(text("a")).unwrap();
    assert!(producer.acknowledge(&ack(2)).unwrap_err().contains("not published since"));
}

#[test]
fn only_uikit_with_a_canvas_drawer_admits_a_canvas() {
    let mut fixture = Revision {
        nodes: vec![Node { kind: Kind::Canvas as u32, node: 4, ..Node::default() }],
        ..Revision::default()
    };
    assert_eq!(
        fixture.presentable(Host::Uikit).unwrap_err(),
        "uikit does not present Canvas (node 4); see scene/tables/scene.json"
    );
    assert_eq!(fixture.presentable_with_canvas(Host::Uikit), Ok(()));
    assert_eq!(fixture.presentable_with_canvas(Host::Painted), fixture.presentable(Host::Painted));
    fixture.roles.push(Authored::new(4, Role::Feed as u32, 0, 0));
    assert_eq!(
        fixture.presentable_with_canvas(Host::Uikit).unwrap_err(),
        "uikit does not present feed (node 4); see scene/tables/scene.json"
    );
}

#[test]
fn node_record_keeps_its_wire_layout() {
    assert_eq!(std::mem::size_of::<Node>(), 40);
    assert_eq!(std::mem::align_of::<Node>(), 4);
    assert_eq!(std::mem::offset_of!(Node, flags), 12);
    assert_eq!(std::mem::offset_of!(Node, children_count), 36);
}
