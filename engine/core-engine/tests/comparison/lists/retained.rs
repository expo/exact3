use super::*;

#[test]
fn a_window_edge_that_retires_its_port_has_no_position() {
    let source = r#"component App
  state shown = true
  action hide
    shown = false
  view
    column
      if shown
        list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list" reachend=hide
          for i in range(32) key=i
            view height=24 testId=`item-${i}`
"#;
    compare(source, &[Input::Scroll(ScrollMotion::End)]).unwrap();
}

#[test]
fn a_window_subject_refuses_before_the_later_eager_region() {
    let source = r#"component App
  state divisor = 1
  action zero
    divisor = 0
  view
    column
      button height=24 aria-label="Zero" testId="zero" press=zero
      list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(32) key=(i / divisor)
          view height=24 testId=`item-${i}`
      column
        for i in [3, 5] key=(i / divisor)
          view height=24 testId=`eager-${i}`
"#;
    compare(source, &[Input::Edit("zero")]).unwrap();
    let p = contract::compile(source).unwrap();
    let view = exact_plan::PlanView::new(&p);
    let window = (0..p.regions.len())
        .position(|i| {
            view.region_parent(exact_plan::RegionsId(i as u32))
                .is_some_and(|id| p.node(id).node_type == exact_kernel::NodeType::List as u8)
        })
        .unwrap() as u32;
    let mut session = exact_core_plan::boot_selected(
        &p,
        7,
        exact_core::layout_seam::Constraints::new(240 * 64, 480 * 64),
        "/",
        0.,
        exact_core_link::DYNAMIC.in_column(exact_kernel::style::metrics::column()),
    )
    .unwrap();
    let refused = session.action(exact_plan::ActionsId(0), &[]).unwrap_err();
    assert!(
        matches!(refused, exact_core_plan::ActionError::Trap(exact_core_eval::Trap::Reader {
        site: exact_core_eval::ReadSite::Region(region), ref cause,
    }) if region == window && matches!(**cause, exact_core_eval::Trap::NonFiniteKey { .. })),
        "{refused:?}"
    );
}

#[test]
fn a_root_list_panel_opens_with_its_window() {
    let source = r#"component App
  state selected = "b"
  action pick(name: string)
    selected = name
  view
    main navigationKey=selected navigationBack="back" position="relative" width=240 height=480
      row role="tablist"
        button role="tab" aria-controls="panel-b" aria-selected=(selected == "b") press=pick("b") testId="tab-b" height=24
          text "B"
      list role="tabpanel" id="panel-b" appearance="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(100) key=i
          view height=24 testId=`item-${i}`
"#;
    let p = contract::compile(source).unwrap();
    let interval = exact_core_regions::template::interval(&p).unwrap();
    assert_eq!(
        p.node(interval.parent).node_type,
        exact_kernel::NodeType::List as u8
    );
    compare(
        source,
        &[Input::Edit("tab-b"), Input::Scroll(ScrollMotion::End)],
    )
    .unwrap();
}

const PANEL: &str = r#"component App
  state selected = "a"
  state shown = true
  action pick(name: string)
    selected = name
  action show
    shown = true
  view
    main navigationKey=selected navigationBack="back" position="relative" width=240 height=480
      row role="tablist"
        button role="tab" aria-controls="panel-a" aria-selected=(selected == "a") press=pick("a") testId="tab-a" height=24
          text "A"
        button role="tab" aria-controls="panel-b" aria-selected=(selected == "b") press=pick("b") testId="tab-b" height=24
          text "B"
      column position="relative" role="tabpanel" id="panel-a"
        view navigationKey="a" height=12
      list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(100) key=i
          column height=24
            if i == 0
              if shown
                column role="tabpanel" id="panel-b" testId="panel-b" height=12
                  Body(n=i)
            else
              view height=12
component Body
  props
    n: number
  state value = n + 1
  view
    view height=12 testId=`body-${value}`
"#;

#[test]
fn a_panel_in_a_mounted_window_row_waits_for_selection() {
    check_panel_trace(false);
    check_panel_trace(true);
}

fn check_panel_trace(seed: bool) {
    compare(PANEL, &[]).unwrap();
    let p = contract::compile(PANEL).unwrap();
    let (mut core, mut reference) = list_hosts(&p).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut reference);
    assert!(generated::find(&mut core, "body-1").is_none());
    assert!(generated::find(&mut reference, "body-1").is_none());
    for (step_index, (input, body_mounted)) in [
        (Input::Scroll(ScrollMotion::End), false),
        (Input::Scroll(ScrollMotion::Start), false),
        (Input::Edit("tab-b"), true),
        (Input::Scroll(ScrollMotion::End), false),
        (Input::Scroll(ScrollMotion::Start), true),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("{input:?}");
        assert_eq!(step(&mut core, input), Verdict::Accepted, "{name}");
        assert_eq!(step(&mut reference, input), Verdict::Accepted, "{name}");
        run.checkpoint_projected(&name, &mut core, &mut reference, |core| {
            let body = generated::find(core, "body-1");
            assert_eq!(body.is_some(), body_mounted, "{name}");
            body.map(|id| {
                let panel = generated::find(core, "panel-b").unwrap();
                if step_index == 4 && seed {
                    let seeded = reparented_body(&core.scene, id, panel);
                    assert_eq!(
                        body_parent(&seeded, id, panel),
                        Err("body-1 must be a child of panel-b")
                    );
                }
                body_parent(&core.scene, id, panel).unwrap();
                without_body(&core.scene, id, seed && step_index == 4)
            })
        });
        assert!(
            generated::find(&mut reference, "body-1").is_none(),
            "{name}"
        );
        if seed && step_index == 4 {
            let [(_, "other", detail)] = run.every.as_slice() else {
                panic!("{name}: {:?}", run.every);
            };
            assert!(detail.ends_with(" x: core 1.0, interim 0.0"), "{detail}");
        } else {
            assert_eq!(run.class(), 0, "{name}: {:?}", run.every);
        }
    }
}

fn body_parent(scene: &Snapshot, body: u32, panel: u32) -> Result<(), &'static str> {
    (scene.parent(body) == Some(panel))
        .then_some(())
        .ok_or("body-1 must be a child of panel-b")
}

fn reparented_body(scene: &Snapshot, body: u32, panel: u32) -> Snapshot {
    use exact_scene::{Revision, Table};
    let mut copy = scene.clone();
    let target = scene.parent(panel).unwrap();
    let mut children = scene.tables().roots;
    let parents = [panel, target].map(|id| {
        let item = scene.item(id).unwrap();
        let mut node = item.node;
        node.children_offset = children.len() as u32;
        children.extend(item.children.iter().copied().filter(|&id| id != body));
        if id == target {
            children.push(body);
        }
        node.children_count = children.len() as u32 - node.children_offset;
        node
    });
    let mut leaf = scene.item(body).unwrap().node;
    leaf.children_offset = children.len() as u32;
    let nodes = parents.into_iter().chain([leaf]).collect();
    let mut header = scene.header;
    header.whole = 0;
    header.base = header.revision;
    header.revision += 1;
    header.tables = 1 << Table::Node as u32;
    copy.apply(&Revision {
        header,
        children,
        nodes,
        ..Revision::default()
    })
    .unwrap();
    assert_eq!(copy.parent(body), Some(target));
    copy
}

// The reference's panel index excludes list rows. Remove exactly the named leaf
// from a copy of the applied core scene, preserving its parent's other children.
fn without_body(scene: &Snapshot, body: u32, move_parent: bool) -> Snapshot {
    use exact_scene::{Removal, Revision, Table};
    let leaf = scene.item(body).unwrap();
    assert!(leaf.children.is_empty());
    let parent = scene.item(scene.parent(body).unwrap()).unwrap();
    let mut children = scene.tables().roots;
    let mut node = parent.node;
    node.children_offset = children.len() as u32;
    children.extend(parent.children.iter().copied().filter(|&id| id != body));
    node.children_count = parent.children.len() as u32 - 1;
    if move_parent {
        node.x += 1.;
    }
    let mut header = scene.header;
    header.whole = 0;
    header.base = header.revision;
    header.revision += 1;
    header.tables = 1 << Table::Node as u32;
    let mut copy = scene.clone();
    copy.apply(&Revision {
        header,
        children,
        nodes: vec![node],
        removals: vec![Removal {
            table: Table::Node as u32,
            key: leaf.node.key(),
            ..Removal::default()
        }],
        ..Revision::default()
    })
    .unwrap();
    copy.header = scene.header;
    copy
}

#[test]
fn a_window_only_edit_opens_a_new_panel_for_the_selected_tab() {
    let source = PANEL
        .replace("state selected = \"a\"", "state selected = \"b\"")
        .replace("state shown = true", "state shown = false");
    let p = contract::compile(&source).unwrap();
    assert!(exact_core_link::emit(&p)
        .unwrap()
        .contains("exact_core_plan::tab_regions_with::"));
    let links = exact_core_plan::Links {
        regions: Some(exact_core_plan::tab_regions_with::<0>()),
        ..exact_core_link::DYNAMIC
    };
    let mut session = exact_core_plan::boot_selected(
        &p,
        7,
        exact_core::layout_seam::Constraints::new(240 * 64, 480 * 64),
        "/",
        0.,
        links.in_column(exact_kernel::style::metrics::column()),
    )
    .unwrap();
    assert!(session.target("body-1").is_none());
    session.action(exact_plan::ActionsId(1), &[]).unwrap();
    assert!(session.target("body-1").is_some());
}

#[test]
fn writing_an_unread_component_local_keeps_measured_zero_heights() {
    let source = r#"component App
  view
    column position="relative"
      for group in [1] key=group
        CounterBesideList()
component CounterBesideList
  state count = 0
  action increment
    count = count + 1
  view
    column position="relative"
      button height=24 aria-label="Increment" testId="count" press=increment
        text `${count}`
      list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(32) key=i
          view height=0 testId=`item-${i}`
"#;
    compare(
        source,
        &[Input::Scroll(ScrollMotion::Start), Input::Edit("count")],
    )
    .unwrap();
}

#[test]
fn a_nested_boot_reports_the_window_extent_and_repair() {
    let source = r#"component App
  state shown = true
  view
    column
      if shown
        list listStyle="none" virtualized=true estimated-item-height=1000000 height=96 width=120
          for i in range(100) key=i
            view height=24
"#;
    let p = contract::compile(source).unwrap();
    let mut engine = CoreEngine::new(&p, 7, grid_baseline_inputs()).unwrap();
    let refusal = engine.open("/").unwrap_err();
    assert!(refusal.detail.contains("list.extent-range"), "{refusal:?}");
    assert!(
        refusal.detail.contains("Reduce the number or height"),
        "{refusal:?}"
    );
}

#[test]
fn a_scroll_and_an_action_record_the_same_shared_window_budget_refusal() {
    use exact_core_plan::{ActionError, Trap};
    let p = contract::compile(&format!(
        r#"component App
  state chunk = "{}"
  derive name = chunk + chunk + chunk + chunk
  state heavy = false
  action weigh
    heavy = true
  view
    column
      button height=24 aria-label="Weigh" testId="weigh" press=weigh
      text (heavy ? "changed" : "ready") height=24 testId="status"
      list virtualized=true estimated-item-height=24 initial-item-count=12 height=96 width=120 testId="other"
        for i in range(32) key=i
          view height=24 testId=name
      list virtualized=true estimated-item-height=24 initial-item-count=8 height=96 width=120 testId="list"
        for i in range(100) key=i
          view height=24 testId=((heavy or i >= 32) ? name : `row-${{i}}`)
"#, "x".repeat(1024 * 1024),
    )).unwrap();
    let mut core = Host::new(CoreEngine::new(&p, 7, grid_baseline_inputs()).unwrap(), &p);
    core.engine.open("/").unwrap();
    core.receive().unwrap();
    let other = generated::find(&mut core, "other").unwrap();
    let status = generated::find(&mut core, "status").unwrap();
    let revision = core.scene.header.revision;
    let action_turn = core.engine.next_turn_index();
    #[cfg(debug_assertions)]
    let ports = [generated::find(&mut core, "list").unwrap(), other];
    #[cfg(debug_assertions)]
    let positions = ports.map(|id| core.engine.probe_window_position(id));
    let first = generated::find(&mut core, "row-0").unwrap();
    assert_eq!(
        step(&mut core, Input::Edit("weigh")),
        Verdict::CommitRefused
    );
    assert_eq!(
        step(&mut core, Input::Scroll(ScrollMotion::End)),
        Verdict::CommitRefused
    );
    let action = core
        .engine
        .action_refusal(action_turn)
        .expect("action refusal");
    assert!(
        matches!(&action.error, ActionError::Trap(Trap::Reader { cause, .. })
        if matches!(**cause, Trap::ValueTooLarge { .. })),
        "{:?}",
        action.error
    );
    let scroll = core
        .engine
        .action_refusal(action_turn + 1)
        .expect("scroll refusal");
    assert_eq!(scroll.error, action.error);
    assert_eq!(
        core.engine.refusal(action_turn + 1),
        core.engine.refusal(action_turn)
    );
    assert!(core.receive().unwrap().is_none());
    assert_eq!(core.scene.header.revision, revision);
    assert_eq!(
        core.scene.row::<exact_scene::Text>(status).unwrap().1,
        "ready"
    );
    let turns = core.engine.turns(action_turn);
    assert_eq!(turns.len(), 2);
    assert!(turns.iter().all(|turn| turn.writes.is_empty()));
    assert_eq!(generated::find(&mut core, "row-0"), Some(first));
    #[cfg(debug_assertions)]
    assert_eq!(
        ports.map(|id| core.engine.probe_window_position(id)),
        positions
    );
    assert_eq!(
        step(&mut core, Input::Scroll(ScrollMotion::By(24.))),
        Verdict::Accepted
    );
    assert_eq!(position(&core), Some((24., 2304.)));
    assert_eq!(
        core.send(Event::Scroll {
            node: other,
            motion: ScrollMotion::By(0.),
            position: None,
        }),
        (Verdict::Queued, Verdict::Accepted)
    );
    assert_eq!(position(&core), Some((0., 672.)));
}

#[test]
fn a_scroll_panel_refusal_records_its_key_and_region() {
    let source = r#"component App
  view
    main navigationKey="none" navigationBack="back" position="relative" width=240 height=480
      row role="tablist"
        button height=24 role="tab" aria-controls="panel-a" aria-selected=true aria-label="A"
        button height=24 role="tab" aria-controls="panel-b" aria-label="B"
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(100) key=i
          column height=24
            if i == 0
              column position="static" role="tabpanel" id="panel-a" height=12
                view navigationKey="none" height=12 testId="body-a"
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="other"
        for i in range(100) key=i
          column height=24
            if i == 0
              column position="static" role="tabpanel" id="panel-b" height=12
                for j in [1] key=(j / i)
                  view height=12 testId="body-b"
"#;
    let p = contract::compile(source).unwrap();
    let view = exact_plan::PlanView::new(&p);
    let expected_region = p
        .regions
        .iter()
        .enumerate()
        .position(|(i, row)| {
            row.kind == exact_plan::RegionKind::Each
                && !view
                    .region_parent(exact_plan::RegionsId(i as u32))
                    .is_some_and(|parent| {
                        p.node(parent).node_type == exact_kernel::NodeType::List as u8
                    })
        })
        .unwrap() as u32;
    let mut core = Host::new(CoreEngine::new(&p, 7, grid_baseline_inputs()).unwrap(), &p);
    core.engine.open("/").unwrap();
    core.receive().unwrap();
    let body_a = generated::find(&mut core, "body-a").unwrap();
    assert!(generated::find(&mut core, "body-b").is_none());
    let index = core.engine.next_turn_index();
    let revision = core.scene.header.revision;
    assert_eq!(
        step(&mut core, Input::Report(1200.)),
        Verdict::CommitRefused
    );
    let refused = core.engine.action_refusal(index).unwrap();
    assert!(
        matches!(&refused.error, exact_core_plan::ActionError::Trap(exact_core_eval::Trap::Reader {
        site: exact_core_eval::ReadSite::Region(region), cause,
    }) if *region == expected_region && matches!(**cause, exact_core_eval::Trap::NonFiniteKey { .. })),
        "{:?}",
        refused.error
    );
    assert!(core.receive().unwrap().is_none());
    assert_eq!(core.scene.header.revision, revision);
    assert_eq!(generated::find(&mut core, "body-a"), Some(body_a));
    assert!(generated::find(&mut core, "body-b").is_none());
}

#[test]
fn scroll_opening_records_a_non_finite_component_initializer() {
    scroll_opening_refusal("action.non-finite-value");
}

#[test]
fn scroll_opening_records_the_oversized_windows_region() {
    scroll_opening_refusal("list.extent-range");
}

fn scroll_opening_refusal(key: &str) {
    use exact_core_plan::{ActionError, ReadSite, Trap};
    let template = r#"component App
  state shown = true
  state divisor = 0
  action hide
    shown = false
  view
    main navigationKey="none" navigationBack="back" position="relative" width=240 height=480
      row role="tablist"
        button height=24 role="tab" aria-controls="panel-a" aria-selected=true aria-label="A" press=hide testId="hide"
        button height=24 role="tab" aria-controls="panel-b" aria-label="B"
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(100) key=i
          column height=24
            if i == 0 and shown
              column position="static" role="tabpanel" id="panel-a" height=12
                view navigationKey="none" height=12 testId="body-a"
      column position="relative" role="tabpanel" id="panel-b" testId="panel-b"
        column position="relative" navigationKey="none" height=96 testId="body-b"
BODY
END
"#;
    let source = if key == "action.non-finite-value" {
        template
            .replace("BODY", "          Reading(n=divisor)")
            .replace(
                "END",
                r#"component Reading
  props
    n: number
  state held = 1 / n
  view
    text `${held}` height=24"#,
            )
    } else {
        template.replace("BODY", r#"          list listStyle="none" virtualized=true estimated-item-height=1000000 height=96 width=120 testId="oversized"
            for j in range(100) key=j
              view height=24"#).replace("END", "")
    };
    let p = contract::compile(&source).unwrap();
    let mut core = Host::new(CoreEngine::new(&p, 7, grid_baseline_inputs()).unwrap(), &p);
    core.engine.open("/").unwrap();
    core.receive().unwrap();
    let old_body = generated::find(&mut core, "body-a").unwrap();
    let revision = core.scene.header.revision;
    let turn = core.engine.next_turn_index();
    for input in [Input::Edit("hide"), Input::Report(1200.)] {
        assert_eq!(step(&mut core, input), Verdict::CommitRefused, "{key}");
        assert!(core.receive().unwrap().is_none());
        assert_eq!(core.scene.header.revision, revision);
        assert_eq!(generated::find(&mut core, "body-a"), Some(old_body));
        assert!(generated::find(&mut core, "body-b").is_none());
    }
    let action = core.engine.action_refusal(turn).expect("action diagnostic");
    let scroll = core
        .engine
        .action_refusal(turn + 1)
        .expect("scroll diagnostic");
    assert_eq!(scroll.error, action.error);
    assert!(scroll.action.is_none());
    assert_eq!(core.engine.refusal(turn), Some(key));
    assert_eq!(core.engine.refusal(turn + 1), Some(key));
    match &scroll.error {
        ActionError::NonFiniteValue { name } if key == "action.non-finite-value" => {
            let slot = p
                .slots
                .iter()
                .find(|row| p.str(row.name).starts_with("held"))
                .unwrap();
            assert_eq!(name, p.str(slot.name));
        }
        ActionError::Trap(
            trap @ Trap::Reader {
                site: ReadSite::Region(region),
                cause,
            },
        ) if key == "list.extent-range" => {
            let view = exact_plan::PlanView::new(&p);
            let expected = (0..p.regions.len())
                .rposition(|i| {
                    view.region_parent(exact_plan::RegionsId(i as u32))
                        .is_some_and(|id| {
                            p.node(id).node_type == exact_kernel::NodeType::List as u8
                        })
                })
                .unwrap() as u32;
            assert_eq!(*region, expected);
            assert!(matches!(**cause, Trap::Constraint(_)));
            assert_eq!(trap.constraint(), Some(key));
        }
        error => panic!("{key}: {error:?}"),
    }
    assert_eq!(step(&mut core, Input::Report(0.)), Verdict::Accepted);
    assert_eq!(generated::find(&mut core, "body-a"), Some(old_body));
}

/// A row its own press grows from 24 px to 48 px while the list stands at its end: the
/// scroll by 24 px that follows, with no report between, reaches the new end. The row's
/// height is measured at the offset the list stands at before the motion is clamped.
#[test]
fn a_scroll_right_after_a_row_grows_reaches_the_new_end() {
    let p = contract::compile(
        r#"component App
  view
    column
      list listStyle="none" virtualized=true estimated-item-height=24 height=48 width=120 testId="list"
        for i in range(4) key=i
          Row(i=i)

component Row
  props
    i: number
  state tall = false
  action grow
    tall = true
  view
    column
      button aria-label="Grow" height=24 press=grow testId=`grow-${i}`
      if tall
        view height=24
"#,
    )
    .unwrap();
    let mut core = Host::new(CoreEngine::new(&p, 7, grid_baseline_inputs()).unwrap(), &p);
    core.engine.open("/").unwrap();
    core.receive().unwrap();
    let end = step(&mut core, Input::Scroll(ScrollMotion::End));
    assert_eq!(end, Verdict::Accepted);
    assert_eq!(position(&core), Some((48., 48.)));
    core.receive().unwrap();
    assert_eq!(step(&mut core, Input::Edit("grow-3")), Verdict::Accepted);
    core.receive().unwrap();
    let by = step(&mut core, Input::Scroll(ScrollMotion::By(24.)));
    assert_eq!(by, Verdict::Accepted);
    assert_eq!(position(&core), Some((72., 72.)));
}
