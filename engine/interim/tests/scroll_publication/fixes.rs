use super::*;

fn scroll(engine: &mut Imaged, node: Node, motion: ScrollMotion) -> Verdict {
    send(
        engine,
        Event::Scroll {
            node,
            motion,
            position: None,
        },
    )
}

fn position(engine: &Imaged) -> ScrollPosition {
    let turns = engine.turns(0);
    let Cause::Event(Event::Scroll {
        position: Some(position),
        ..
    }) = &turns.last().unwrap().cause
    else {
        panic!("an accepted scroll records its position");
    };
    *position
}

#[test]
fn a_twenty_row_list_scrolls_to_its_exact_end() {
    let mut engine = fixture(20, false);
    let list = node(&mut engine, "list");
    assert!(publish::<true>(&mut engine, None).is_some());
    assert_eq!(
        scroll(&mut engine, list, ScrollMotion::End),
        Verdict::Accepted
    );
    assert_eq!(
        position(&engine),
        ScrollPosition {
            offset: 640.,
            maximum: 640.
        }
    );
    assert!(publish::<true>(&mut engine, None).is_some());
    assert_eq!(
        engine.scene.producer.snapshot().tables(),
        cold_tables(&engine, None)
    );
}

#[test]
fn a_refused_edge_keeps_the_last_committed_scroll_window() {
    let mut engine = image_fixture(
        "component App
  state armed = true
  state count = 200
  action end
    if armed
      count = count / (count - count)
  action disarm
    armed = false
  view
    column
      button press=disarm testId=\"disarm\"
        text \"Disarm\"
      list virtualized=true height=160 width=320 estimated-item-height=40 reach-margin=\"0px\" reachend=end testId=\"list\"
        for i in range(count) key=i
          text `${i}` height=40
",
    );
    let list = node(&mut engine, "list");
    let window = |engine: &Imaged| {
        engine
            .image_read(|k, _, _| k.node(list).unwrap().children())
            .unwrap()
    };
    assert_eq!(
        scroll(&mut engine, list, ScrollMotion::Start),
        Verdict::Accepted
    );
    assert_eq!(position(&engine).offset, 0.);
    let start = window(&engine);

    assert_eq!(
        scroll(&mut engine, list, ScrollMotion::End),
        Verdict::CommitRefused
    );
    let end = window(&engine);
    assert_ne!(start, end, "the window committed before the action refused");
    let disarm = node(&mut engine, "disarm");
    assert_eq!(
        send(&mut engine, Event::Press { node: disarm }),
        Verdict::Accepted
    );
    assert_eq!(window(&engine), end);

    assert_eq!(
        scroll(&mut engine, list, ScrollMotion::By(0.)),
        Verdict::Accepted
    );
    let settled = position(&engine);
    assert_eq!(settled.offset, settled.maximum);
    assert!(settled.offset > 0.);
    assert_eq!(window(&engine), end);
}

fn acknowledge(engine: &mut Imaged, header: scene::Header) {
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            header.session,
            header.revision,
            header.generation
        )),
        Verdict::Accepted
    );
}

fn take(engine: &mut Imaged, access: Option<scene::Access>) -> Option<scene::Revision> {
    engine
        .scene
        .take_with_access(&mut engine.engine, access)
        .unwrap()
}

#[test]
fn reader_selection_waits_for_the_revision_in_flight() {
    let reader = Some(scene::access::read as scene::Access);
    for (first, wanted) in [(None, reader), (reader, None)] {
        for duplicate in [false, true] {
            let (mut engine, list) = certified_list();
            let mark = node(&mut engine, "mark");
            assert_eq!(
                send(&mut engine, Event::Press { node: mark }),
                Verdict::Accepted
            );
            publish::<true>(&mut engine, first);
            let old = engine.scene.producer.snapshot().header;
            assert_eq!(report::<true>(&mut engine, list, 481.), Verdict::Accepted);
            let in_flight = take(&mut engine, first).unwrap().header;
            let held = engine.scene.producer.snapshot().header;
            assert!(in_flight.revision > old.revision);
            if duplicate {
                acknowledge(&mut engine, old);
            }
            assert!(take(&mut engine, wanted).is_none());
            assert_eq!(engine.scene.producer.snapshot().header, held);
            assert_eq!(
                engine
                    .scene
                    .producer
                    .snapshot()
                    .row::<scene::Authored>(mark)
                    .is_some(),
                first.is_some()
            );
            acknowledge(&mut engine, in_flight);
            let next = take(&mut engine, wanted).expect("the reader change is still owed");
            assert_eq!(next.header.base, in_flight.revision);
            assert_eq!(
                engine
                    .scene
                    .producer
                    .snapshot()
                    .row::<scene::Authored>(mark)
                    .is_some(),
                wanted.is_some()
            );
            assert_eq!(
                engine.scene.producer.snapshot().tables(),
                cold_tables(&engine, wanted)
            );
            acknowledge(&mut engine, next.header);
            assert!(take(&mut engine, wanted).is_none());
        }
    }
}

#[test]
fn selecting_then_clearing_a_reader_in_flight_owes_no_row() {
    let mut engine = fixture(20, false);
    let mark = node(&mut engine, "mark");
    assert_eq!(
        send(&mut engine, Event::Press { node: mark }),
        Verdict::Accepted
    );
    let first = take(&mut engine, None).unwrap().header;
    assert!(take(&mut engine, Some(scene::access::read)).is_none());
    assert!(take(&mut engine, None).is_none());
    acknowledge(&mut engine, first);
    assert!(take(&mut engine, None).is_none());
    assert_eq!(
        engine.scene.producer.snapshot().tables(),
        cold_tables(&engine, None)
    );
}

#[cfg(all(exact_native, debug_assertions))]
#[test]
fn quiet_takes_reuse_native_preparation_after_an_ordinary_turn() {
    for rows in [20, 200] {
        let (mut engine, _) = certify(fixture(rows, false));
        let mark = node(&mut engine, "mark");
        assert_eq!(
            send(&mut engine, Event::Press { node: mark }),
            Verdict::Accepted
        );
        engine.take_scroll_work();
        let start = Instant::now();
        assert!(take(&mut engine, None).is_none());
        let first = engine.take_scroll_work()[4];
        assert!(take(&mut engine, None).is_none());
        let second = engine.take_scroll_work()[4];
        println!(
            "{rows} rows | {first}, {second} native preparations | {} µs",
            start.elapsed().as_micros()
        );
        assert_eq!([first, second], [1, 0]);
        assert_eq!(
            engine.scene.producer.snapshot().tables(),
            cold_tables(&engine, None)
        );
    }
}

#[test]
#[ignore = "a replacement kernel needs a new scene identity"]
fn a_replaced_kernel_publishes_its_different_rows() {
    let (mut held, list) = certified_list();
    let (replacement, other_list) = certify(fixture_with_lists(20, false, false, "More"));
    assert_eq!(list, other_list);
    held.engine = replacement.engine;
    assert_eq!(report::<true>(&mut held, list, 203.), Verdict::Dropped);
    let cold = cold_tables(&held, None);
    let shown = held.scene.producer.snapshot();
    assert_ne!(shown.tables(), cold);
    let previous = shown.header.revision;
    let revision =
        publish::<true>(&mut held, None).expect("equal counters do not cover the replacement rows");
    assert_eq!(
        (revision.header.revision, revision.header.whole),
        (previous + 1, 1)
    );
    assert_eq!(held.scene.producer.snapshot().tables(), cold);
    assert!(publish::<true>(&mut held, None).is_none());
}

fn press_kernel(label: &str, reuse: bool) -> exact_kernel::Kernel {
    use exact_kernel::{Kernel, NodeType, Op, PropId};
    let mut kernel = Kernel::with_monospace();
    if reuse {
        kernel
            .apply(
                0,
                1,
                &[Op::CreateView {
                    id: 8,
                    node_type: NodeType::View,
                }],
            )
            .unwrap();
        kernel.apply(0, 2, &[Op::DestroyView { id: 8 }]).unwrap();
    }
    kernel
        .apply(
            0,
            3,
            &[
                Op::CreateView {
                    id: 7,
                    node_type: NodeType::Control,
                },
                Op::SetProp {
                    id: 7,
                    prop: PropId::Type,
                    value: "button".into(),
                },
                Op::SetProp {
                    id: 7,
                    prop: PropId::AccessibilityLabel,
                    value: label.into(),
                },
                Op::AttachRoot { id: 7 },
            ],
        )
        .unwrap();
    kernel
}

fn apply_kernel(
    producer: &mut exact_scene::Producer,
    consumer: &mut exact_scene::Snapshot,
    kernel: &exact_kernel::Kernel,
) -> Result<(), String> {
    let revision = producer
        .publish(kernel, &exact_scene::Facts::default())?
        .ok_or("the replacement owes a revision")?;
    assert_eq!(revision.header.whole, 1);
    consumer.apply(&revision)?;
    let h = revision.header;
    producer.acknowledge(&Acknowledgement {
        session: h.session,
        generation: h.generation,
        revision: h.revision,
    })
}

#[test]
#[ignore = "a replacement must establish a new allocation namespace with its consumer"]
fn a_replaced_kernel_can_publish_a_lower_node_generation() {
    let first = press_kernel("First", true);
    let next = press_kernel("Second", false);
    assert_eq!(first.node(7).unwrap().key.generation, 2);
    assert_eq!(next.node(7).unwrap().key.generation, 1);
    let mut producer = exact_scene::Producer::new(SESSION, 1).unwrap();
    let mut consumer = exact_scene::Snapshot::default();
    apply_kernel(&mut producer, &mut consumer, &first).unwrap();
    apply_kernel(&mut producer, &mut consumer, &next)
        .expect("apply the replacement's whole revision");
}

#[test]
#[ignore = "an old target needs to expire when the allocation namespace changes"]
fn a_replaced_kernel_expires_a_previous_press_target() {
    let first = press_kernel("First", false);
    let next = press_kernel("Second", false);
    let mut producer = exact_scene::Producer::new(SESSION, 1).unwrap();
    let mut consumer = exact_scene::Snapshot::default();
    apply_kernel(&mut producer, &mut consumer, &first).unwrap();
    let target = exact_scene::Target {
        revision: consumer.header.revision,
        node: 7,
        generation: first.node(7).unwrap().key.generation,
    };
    assert_eq!(next.node(7).unwrap().key.generation, target.generation);
    assert_eq!(consumer.resolve(&target), Ok(7));
    apply_kernel(&mut producer, &mut consumer, &next)
        .expect("apply the replacement's whole revision");
    assert!(
        consumer.resolve(&target).is_err(),
        "a press retained from the first kernel resolved"
    );
    assert_eq!(
        consumer.resolve(&exact_scene::Target {
            revision: consumer.header.revision,
            ..target
        }),
        Ok(7)
    );
}

fn natural_size_fixture() -> (Imaged, Node, ImageSize) {
    let mut engine = image_fixture(
        "component App
  view
    scroll width=320 height=120 testId=\"scroll\"
      column
        view height=200
        image \"https://image.example/tall\" width=40
",
    );
    assert!(publish::<true>(&mut engine, None).is_some());
    let scroller = node(&mut engine, "scroll");
    assert_eq!(
        scroll(&mut engine, scroller, ScrollMotion::Offset(50.)),
        Verdict::Accepted
    );
    assert_eq!(position(&engine).offset, 50.);
    let shown = engine.scene.producer.snapshot();
    let (node, source) = shown
        .tables()
        .items
        .iter()
        .find_map(|item| {
            shown
                .row::<scene::ImageSource>(item.node.node)
                .map(|(_, source)| (item.node, source.clone()))
        })
        .unwrap();
    let size = ImageSize {
        session: SESSION,
        revision: shown.header.revision,
        node: node.node,
        generation: node.generation,
        source,
        width: 40.,
        height: 400.,
    };
    (engine, scroller, size)
}

pub(super) fn natural_size_scroll<const STAMP: bool, const STALE: bool>(
) -> (ScrollPosition, Vec<u8>) {
    let (mut reference, view, size) = natural_size_fixture();
    let old = position(&reference).maximum;
    assert_eq!(reference.image_sizes(&[size]), Verdict::Accepted);
    let maximum = reference
        .image_scene(|kernel, _| {
            let scroller = kernel.node(view).unwrap();
            let (_, top, _, bottom) = kernel.resolved_border(scroller.key).unwrap();
            f64::from(scroller.content.1 - (scroller.frame.height - top - bottom)).max(0.)
        })
        .unwrap();
    assert!(maximum > old, "the natural size changes the scroll extent");

    let (mut engine, view, size) = natural_size_fixture();
    let advance = |engine: &mut Imaged| {
        assert_eq!(
            scroll(engine, view, ScrollMotion::By(maximum)),
            Verdict::Accepted
        );
        position(engine)
    };
    let actual = if STALE {
        let actual = advance(&mut engine);
        assert_eq!(engine.image_sizes(&[size]), Verdict::Accepted);
        actual
    } else {
        assert_eq!(engine.image_sizes(&[size]), Verdict::Accepted);
        advance(&mut engine)
    };
    assert_eq!(
        actual,
        ScrollPosition {
            offset: maximum,
            maximum
        },
        "clamp uses the new natural geometry"
    );
    let revision = publish::<STAMP>(&mut engine, None).unwrap();
    assert_eq!(
        engine.scene.producer.snapshot().tables(),
        cold_tables(&engine, None)
    );
    (actual, serde_json::to_vec(&revision).unwrap())
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "clamp uses the new natural geometry")]
fn old_geometry_fails_the_natural_size_clamp_check() {
    natural_size_scroll::<true, true>();
}

#[test]
fn quiet_interval_bounds_list_buffers_edge_handlers_and_scroll_views() {
    let source = "component App
  state count = 200
  action more
    count = count
  action onScroll(scrollLeft: number, scrollTop: number)
    count = count
  view
    column
      list virtualized=true height=200 width=300 estimated-item-height=40 testId=\"plain-list\"
        for i in range(count) key=i
          view height=40
            text `Row ${i}`
      list virtualized=true height=200 width=300 estimated-item-height=40 reachend=more reach-margin=\"0px 50%\" testId=\"edge-list\"
        for i in range(count) key=i
          view height=40
            text `Edge ${i}`
      scroll height=100 width=300 testId=\"plain-scroll\"
        view height=600
      scroll height=100 width=300 scroll=onScroll testId=\"handled-scroll\"
        view height=600
";
    let mut engine = image_fixture(source);
    let plain_list = node(&mut engine, "plain-list");
    let edge_list = node(&mut engine, "edge-list");
    let plain_scroll = node(&mut engine, "plain-scroll");
    let handled_scroll = node(&mut engine, "handled-scroll");
    assert!(publish::<true>(&mut engine, None).is_some());

    // Plain ScrollView without a scroll handler never needs mid-gesture reports;
    // a ScrollView with a scroll handler disables quiet filtering.
    let (s_lo, s_hi) = engine.engine.scroll_quiet_interval(plain_scroll).unwrap();
    assert!(s_lo.is_infinite() && s_lo.is_sign_negative());
    assert!(s_hi.is_infinite() && s_hi.is_sign_positive());
    assert_eq!(engine.engine.scroll_quiet_interval(handled_scroll), None);

    // Move into the middle of the list so both sides have mounted rows.
    assert_eq!(
        scroll(&mut engine, plain_list, ScrollMotion::Offset(1600.0)),
        Verdict::Accepted
    );
    assert!(publish::<true>(&mut engine, None).is_some());
    let (lo, hi) = engine.engine.scroll_quiet_interval(plain_list).unwrap();
    assert!(lo < 1600.0 && 1600.0 < hi, "expected 1600 in ({lo}, {hi})");

    // Near the end of a list with a reachend handler, the quiet upper bound stays
    // conservatively below the reach threshold.
    assert_eq!(
        scroll(&mut engine, edge_list, ScrollMotion::Offset(7000.0)),
        Verdict::Accepted
    );
    assert!(publish::<true>(&mut engine, None).is_some());
    if let Some((e_lo, e_hi)) = engine.engine.scroll_quiet_interval(edge_list) {
        assert!(e_lo < e_hi);
        assert!(e_hi < 7960.0 - 200.0 - 100.0);
    }
}

#[test]
fn definite_image_size_report_and_row_reuse_renewed_views() {
    let source = "component App
  view
    list virtualized=true height=160 width=300 estimated-item-height=40 testId=\"list\"
      for i in range(200) key=i
        column height=40
          image `https://example.invalid/${i}.png` width=\"100%\" height=40
";
    let mut engine = image_fixture(source);
    engine.engine.set_row_reuse(true);
    engine.engine.open("/").unwrap();
    let list = node(&mut engine, "list");
    assert!(publish::<true>(&mut engine, None).is_some());
    let shown = engine.scene.producer.snapshot();
    let (img_node, url) = shown
        .tables()
        .items
        .iter()
        .find_map(|item| {
            shown
                .row::<scene::ImageSource>(item.node.node)
                .map(|(_, source)| (item.node, source.clone()))
        })
        .expect("mounted image");

    // Definite-box image size report updates kernel intrinsic size without forcing a new revision.
    let size = ImageSize {
        session: SESSION,
        revision: shown.header.revision,
        node: img_node.node,
        generation: img_node.generation,
        source: url,
        width: 600.0,
        height: 200.0,
    };
    assert_eq!(engine.image_sizes(&[size]), Verdict::Accepted);
    assert!(publish::<true>(&mut engine, None).is_none());

    // Scrolling rebinds retiring rows and reports their renewed image view IDs once.
    assert_eq!(
        scroll(&mut engine, list, ScrollMotion::Offset(800.0)),
        Verdict::Accepted
    );
    assert!(publish::<true>(&mut engine, None).is_some());
    let renewed = engine.engine.take_renewed_views();
    assert!(
        !renewed.is_empty(),
        "row reuse must report renewed image views"
    );
    assert!(
        engine.engine.take_renewed_views().is_empty(),
        "renewed views are drained once per commit epoch"
    );
}

#[test]
fn interactive_scroll_bounds_jump_work_and_settles_quiet_interval() {
    let source = "component App
  view
    list virtualized=true height=160 width=300 estimated-item-height=40 testId=\"list\"
      for i in range(200) key=i
        column height=40
          image `https://example.invalid/${i}.png` width=\"100%\" height=40
";
    let mut engine = image_fixture(source);
    engine.engine.set_row_reuse(true);
    let list = node(&mut engine, "list");
    assert!(publish::<true>(&mut engine, None).is_some());

    // A settled scroll at 2000 mounts the full viewport plus overscan on both sides (~12 rows).
    assert_eq!(
        scroll(&mut engine, list, ScrollMotion::Offset(2000.0)),
        Verdict::Accepted
    );
    let _ = engine.engine.take_renewed_views();
    assert!(engine.engine.scroll_quiet_interval(list).is_some());

    // A settled jump to 3600 rebinds the whole overscan window (visible + both buffers).
    assert_eq!(
        scroll(&mut engine, list, ScrollMotion::Offset(3600.0)),
        Verdict::Accepted
    );
    let full_rebound = engine.engine.take_renewed_views().len();
    assert!(
        full_rebound >= 10,
        "settled jump rebinds full window: {full_rebound}"
    );

    // An interactive jump (>1.5 viewports) rebinds only the visible rows (~4) and leaves
    // off-screen overscan pending until the gesture settles.
    engine.engine.set_scroll_interactive(true);
    assert_eq!(
        scroll(&mut engine, list, ScrollMotion::Offset(5600.0)),
        Verdict::Accepted
    );
    let jump_rebound = engine.engine.take_renewed_views().len();
    assert!(
        jump_rebound > 0 && jump_rebound < full_rebound,
        "interactive jump must rebind only visible rows: {jump_rebound} vs {full_rebound}"
    );
    assert!(
        engine.engine.scroll_quiet_interval(list).is_none(),
        "pending overscan disables quiet interval until settled"
    );

    // Settling after interaction fills the remaining overscan and restores the quiet interval.
    engine.engine.set_scroll_interactive(false);
    assert_eq!(
        scroll(&mut engine, list, ScrollMotion::Offset(5600.0)),
        Verdict::Accepted
    );
    let settle_rebound = engine.engine.take_renewed_views().len();
    assert!(
        settle_rebound > 0,
        "settling after interactive jump fills remaining overscan"
    );
    assert!(engine.engine.scroll_quiet_interval(list).is_some());
}
