use super::{admit, boot, reject_display, window_in_component};

const WINDOW_OUTLET: &str = r#"component App:
  state query = "hello"
  state extra = false
  view:
    column:
      Panel():
        view height=12 display=(query.length > 0 ? "flex" : "none")
      if extra:
        Panel():
          view height=8
        list virtualized=true listStyle="none" width=160 height=96 estimated-item-height=24:
          for t in range(1) key=t:
            view height=24
component Panel:
  slot
  view:
    view:
      for k in range(100) key=k:
        view width=160 height=24:
          children
"#;

// A decoded call uses its first frame even if a later frame names a fill.
fn without_children(
    wire: &exact_plan::Plan,
    skip: impl Fn(exact_plan::ComponentUsesId) -> bool,
) -> exact_plan::Plan {
    let mut result = wire.clone();
    for frame in &wire.component_use_frames {
        if frame.slot_arm.is_some() && skip(frame.use_id) {
            let mut empty = frame.clone();
            empty.slot_arm = None;
            result.component_use_frames.insert(0, empty);
        }
    }
    exact_plan::Plan::decode(&result.encode()).unwrap()
}

#[test]
fn display_window_cannot_drop_a_callers_slot_fill() {
    use exact_core_plan::{StyleColumn, CONTROLS, WINDOWS};
    let mut plan =
        contract::compile_at_tier(WINDOW_OUTLET, contract::ComponentTier::Frames).unwrap();
    assert_eq!(plan.component_slots.len(), 1);
    boot(&plan, 1, Default::default(), StyleColumn::Web).unwrap();
    exact_core_link::emit(&plan).unwrap();
    let wire = window_in_component(&mut plan);
    for mask in [u32::MAX, !WINDOWS] {
        let mut host = exact_core_link::dynamic(StyleColumn::Web);
        host.property_mask = (host.property_mask | CONTROLS) & mask;
        let mut sites = Vec::new();
        let gaps = host
            .admit_with_sites(&wire, |site, key| {
                if key == "list.window-slot" {
                    sites.push(site);
                }
            })
            .unwrap()
            .missing;
        assert_eq!(gaps.get("list.window-slot"), Some(&1), "{gaps:?}");
        assert!(
            matches!(sites.as_slice(), [exact_core_plan::AdmissionSite::Node(id)]
            if wire.node(*id).node_type == exact_schema::NodeType::List as u8)
        );
    }
    let error = boot(&wire, 1, Default::default(), StyleColumn::Web)
        .err()
        .unwrap();
    assert!(
        error.contains("list.window-slot") && error.contains("eager list"),
        "{error}"
    );
    for error in [
        exact_core_link::emit(&wire).unwrap_err(),
        exact_core_link::admit_ios(&wire, false).err().unwrap(),
    ] {
        assert!(error.contains("eager list"), "{error}");
    }
    let empty = without_children(&wire, |_| true);
    exact_core_link::emit(&empty).unwrap();
    boot(&empty, 1, Default::default(), StyleColumn::Web).unwrap();
}

fn share_fill(plan: &mut exact_plan::Plan, fill: exact_plan::ArmsId) -> exact_plan::Plan {
    let mut shared = plan
        .component_use_frames
        .iter()
        .find(|f| f.slot_arm == Some(fill))
        .unwrap()
        .clone();
    let def = plan.component_use(shared.use_id).def;
    let (other, _) = plan
        .component_uses
        .iter()
        .enumerate()
        .find(|(i, u)| u.def == def && *i != shared.use_id.0 as usize)
        .unwrap();
    shared.use_id = exact_plan::ComponentUsesId(other as u32);
    plan.component_use_frames.push(shared);
    exact_plan::Plan::decode(&plan.encode()).unwrap()
}

#[test]
fn display_guard_checks_the_item_from_every_caller_of_a_shared_fill() {
    use exact_core::layout_seam::Constraints;
    use exact_core_plan::StyleColumn;
    for (second, remaining) in [
        ("        Wrapper()", Some(0)),
        (
            "      for other in [\"b\"] key=other:\n        Wrapper()",
            Some(24),
        ),
        ("      Wrapper()", None),
    ] {
        let source = include_str!("../../../fixtures/display-length-fill.contract")
            .replace("        Wrapper():\n          view height=8", second);
        let mut plan = contract::compile_at_tier(&source, contract::ComponentTier::Frames).unwrap();
        let fill = plan
            .component_use_frames
            .iter()
            .find_map(|f| f.slot_arm)
            .unwrap();
        let wire = share_fill(&mut plan, fill);
        let Some(remaining) = remaining else {
            reject_display(&wire);
            assert!(exact_core_link::emit(&wire).is_err());
            let mut outside = without_children(&wire, |id| wire.component_use(id).arm.is_none());
            exact_core_link::emit(&outside).unwrap();
            let space = Constraints::new(320 * 64, 640 * 64);
            let mut live = boot(&outside, 1, space, StyleColumn::Web).unwrap();
            let button = live.target("apply").unwrap();
            live.action(exact_plan::ActionsId(0), &[]).unwrap();
            assert_eq!(live.reader().get(button).unwrap().layout.unwrap().rect.y, 0);
            outside.component_use_frames.reverse();
            reject_display(&exact_plan::Plan::decode(&outside.encode()).unwrap());
            continue;
        };
        exact_core_link::emit(&wire).unwrap();
        let space = Constraints::new(320 * 64, 640 * 64);
        let mut live = boot(&wire, 1, space, StyleColumn::Web).unwrap();
        let button = live.target("apply").unwrap();
        for (turn, y) in [48, remaining, 48].into_iter().enumerate() {
            if turn != 0 {
                live.action(exact_plan::ActionsId(0), &[]).unwrap();
            }
            let scene = live.reader();
            assert_eq!(scene.get(button).unwrap().layout.unwrap().rect.y, y * 64);
        }
    }
}

#[test]
fn display_shared_fill_width_is_independent_of_caller_depth() {
    use exact_core::layout_seam::Constraints;
    use exact_core_plan::StyleColumn;
    use exact_plan::{ComponentUsesId, Plan, MAX_SITE_DEPTH};

    for count in [MAX_SITE_DEPTH, MAX_SITE_DEPTH + 1] {
        let loops = "      for other in [\"b\"] key=other:\n        Wrapper()\n".repeat(count - 1);
        let source = include_str!("../../../fixtures/display-length-fill.contract")
            .replace("        Wrapper():\n          view height=8\n", &loops);
        let mut plan = contract::compile_at_tier(&source, contract::ComponentTier::Frames).unwrap();
        assert_eq!(plan.component_uses.len(), count);
        assert_eq!(plan.component_use_frames.len(), 1);
        let frame = plan.component_use_frames[0].clone();
        for i in 1..count {
            let mut use_frame = frame.clone();
            use_frame.use_id = ComponentUsesId(i as u32);
            plan.component_use_frames.push(use_frame);
        }
        let mut wire = Plan::decode(&plan.encode()).unwrap();
        exact_core_link::emit(&wire).unwrap();
        let space = Constraints::new(320 * 64, 640 * 64);
        let live = boot(&wire, 1, space, StyleColumn::Web).unwrap();
        let button = live.target("apply").unwrap();
        assert_eq!(
            live.reader().get(button).unwrap().layout.unwrap().rect.y,
            count as i32 * 24 * 64
        );

        let root = wire
            .regions
            .iter()
            .find(|r| r.kind == exact_plan::RegionKind::Each)
            .unwrap()
            .parent;
        let outside = wire.component_uses.last_mut().unwrap();
        outside.parent = root;
        outside.arm = None;
        outside.order = (count + 1) as u32;
        let invalid = Plan::decode(&wire.encode()).unwrap();
        reject_display(&invalid);
        assert!(exact_core_link::emit(&invalid).is_err());
    }
}

#[test]
fn display_guard_refuses_a_shared_fill_that_calls_itself() {
    let source = include_str!("../../../fixtures/display-length-fill.contract").replace(
        "        Wrapper():\n          view height=8",
        "        Wrapper()",
    );
    let root = source.replace("name.length", "query.length");
    let nested = root.replace(
        "          view height=24",
        "          if query.length > 0:\n            view height=24",
    );
    for source in [source, root, nested] {
        let mut plan = contract::compile_at_tier(&source, contract::ComponentTier::Frames).unwrap();
        let fill = plan.component_use_frames[0].slot_arm.unwrap();
        let mut wire = share_fill(&mut plan, fill);
        // The first caller re-enters the fill. The second enters it from the loop.
        wire.component_uses[0].parent = None;
        wire.component_uses[0].arm = Some(fill);
        wire.component_uses[0].order = 1;
        let invalid = exact_plan::Plan::decode(&wire.encode()).unwrap();
        reject_display(&invalid);
        assert!(exact_core_link::emit(&invalid).is_err());

        let acyclic = without_children(&invalid, |id| id.0 == 0);
        exact_core_link::emit(&acyclic).unwrap();
    }
}

#[test]
fn display_window_checks_all_callers_of_a_shared_fill() {
    let nested = WINDOW_OUTLET.replace(
        "          children",
        r#"          Wrapper():
            children
          Wrapper()
component Wrapper:
  slot
  view:
    view:
      Relay():
        children
      Relay()
component Relay:
  slot
  view:
    view:
      children"#,
    );
    let mut plan = contract::compile_at_tier(&nested, contract::ComponentTier::Frames).unwrap();
    let outlet = plan
        .component_slots
        .iter()
        .find(|s| plan.str(plan.component_def(s.def).name) == "Panel")
        .unwrap();
    let fill = outlet.arm.unwrap();
    let mut eager = share_fill(&mut plan, fill);
    exact_core_link::emit(&eager).unwrap();
    let wire = window_in_component(&mut eager);
    let mut reversed = wire.clone();
    reversed.component_slots.reverse();
    let reversed = exact_plan::Plan::decode(&reversed.encode()).unwrap();
    for plan in [&wire, &reversed] {
        let gaps = admit(plan).unwrap().missing;
        assert_eq!(gaps.get("list.window-slot"), Some(&1), "{gaps:?}");
        assert!(exact_core_link::emit(plan).is_err());
    }
    for layer in ["Wrapper", "Relay"] {
        let name = |def| wire.str(wire.component_def(def).name);
        // Removing either outlet or its supply breaks the path to Panel's children.
        let mut unused = wire.clone();
        unused.component_slots.retain(|s| name(s.def) != layer);
        assert_eq!(unused.component_slots.len(), 2);
        let absent = exact_plan::Plan::decode(&unused.encode()).unwrap();
        let empty = without_children(&wire, |id| name(wire.component_use(id).def) == layer);
        for plan in [&absent, &empty] {
            exact_core_link::emit(plan).unwrap();
            boot(
                plan,
                1,
                Default::default(),
                exact_core_plan::StyleColumn::Web,
            )
            .unwrap();
        }
    }
}

#[test]
fn display_window_allows_an_outlet_when_development_renders_the_list_eagerly() {
    use exact_core_plan::StyleColumn;
    let padded = WINDOW_OUTLET
        .replace("virtualized=true", "virtualized=true padding=4")
        .replace(
            "width=160 height=24:",
            "width=160 height=24 testId=`item-${k}`:",
        );
    let mixed = padded.replace("component Panel:", r#"        list virtualized=true listStyle="none" width=160 height=96 estimated-item-height=24:
          for t in range(1) key=t:
            view height=24
component Panel:"#);
    for source in [padded, mixed] {
        let mut plan = contract::compile_at_tier(&source, contract::ComponentTier::Frames).unwrap();
        let wire = window_in_component(&mut plan);
        let host = exact_core_link::development(&wire, StyleColumn::Web, false);
        let gaps = host.admit(&wire).unwrap().missing;
        assert!(gaps.is_empty(), "{gaps:?}");
        let live =
            exact_core_plan::boot_selected(&wire, 1, Default::default(), "/", 0., host).unwrap();
        assert!(live.target("item-99").is_some());
    }
}
