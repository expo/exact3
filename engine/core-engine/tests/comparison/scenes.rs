//! Applied scenes, routed state and field input compared on single compiled plans.
use super::*;

#[test]
fn applied_scene_updates_the_named_nodes_role_and_label() {
    let source = r#"component App
  state name = "old"
  action change(value: string)
    name = value
  view
    view
      text "send" input=change testId="send"
      text "named" role="status" aria-label=name testId=name
"#;
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for (index, name) in ["old", "new"].into_iter().enumerate() {
        if index == 1 {
            let event = contract_difftest::script::Event::Type("send".into(), name.into());
            for result in [
                case_input(&mut core, &event),
                case_input(&mut interim, &event),
            ] {
                assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
            }
            run.checkpoint("type", &mut core, &mut interim);
        }
        for (node, sides) in [
            (
                core.engine.sync(Question::Find {
                    test_id: name.into(),
                }),
                core.scene.tables().sides,
            ),
            (
                interim.engine.sync(Question::Find {
                    test_id: name.into(),
                }),
                interim.scene.tables().sides,
            ),
        ] {
            let Ok(Answered::Node(Some(node))) = node else {
                panic!("missing {name}")
            };
            assert_eq!(
                sides.roles[&u64::from(node)].0.role,
                exact_scene::Role::Status as u32
            );
            assert_eq!(sides.labels[&u64::from(node)].1, name);
        }
    }
    assert!(run.other.is_none(), "{:?}", run.other);
}

#[test]
fn back_hint_exposes_the_scene_of_the_compiled_plan() {
    let plan = contract::compile_path(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/web-fixture/back-hint/app.contract"),
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!(core.scene.tables().items.len(), 2);
    assert!(run.other.is_none(), "{:?}", run.other);
}

#[test]
fn applied_scene_reads_the_heading_level_on_its_heading() {
    let plan = contract::compile("component App\n  state kind = \"heading\"\n  view\n    text \"title\" role=kind aria-level=3 testId=\"title\"\n").unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for sides in [core.scene.tables().sides, interim.scene.tables().sides] {
        assert_eq!(sides.headings.len(), 1);
        assert_eq!(sides.headings.values().next().unwrap().0.level, 3);
    }
}

#[test]
fn navigation_entry_binds_the_keyed_node_to_its_outlet() {
    let plan = contract::compile(
        r#"routes nav
  home "/"
component App
  view
    view navigationBack="back" testId="outlet"
      view navigationKey=`${top(nav).id}` testId="page"
        text "home"
"#,
    )
    .unwrap();
    let plan = without_styles(plan);
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    fn check(host: &mut Host<impl Engine + Deadlines>) {
        let entries = host.scene.tables().sides.entries;
        let entry = &entries.values().next().unwrap().0;
        for (name, id) in [("page", entry.node), ("outlet", entry.outlet)] {
            assert_ne!(id, 0);
            assert_eq!(
                host.engine.sync(Question::Find {
                    test_id: name.into()
                }),
                Ok(Answered::Node(Some(id)))
            );
        }
    }
    check(&mut core);
    check(&mut interim);
}

/// Isolate the node and handler columns from the compiler's platform appearance.

#[test]
fn routed_open_preserves_local_state_and_publishes_the_route() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web-fixture/routes/navigate/app.contract");
    let plan = without_styles(contract::compile_path(&path).unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for path in ["/items/7", "/about", "/missing", "/"] {
        let actual = core.engine.open(path).map_err(|e| e.reason);
        let expected = interim.engine.open(path).map_err(|e| e.reason);
        assert_eq!(actual, expected);
        run.checkpoint(path, &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        assert_eq!(core.engine.url(), interim.engine.url());
    }
}

#[test]
fn text_input_publishes_its_value_after_typed_delivery() {
    let plan = without_styles(
        contract::compile(
            r#"component App
  state draft = "initial"
  action edit(value: string)
    draft = value
  view
    input value=draft input=edit aria-label="Draft" testId="field"
"#,
        )
        .unwrap(),
    );
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let event = contract_difftest::script::Event::Type("field".into(), "typed".into());
    for result in [
        case_input(&mut core, &event),
        case_input(&mut interim, &event),
    ] {
        assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    run.checkpoint("type", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for tables in [core.scene.tables(), interim.scene.tables()] {
        let node = tables.items[0].node;
        assert_eq!(node.kind, exact_scene::Kind::Field as u32);
        assert_eq!(tables.sides.texts[&u64::from(node.node)].1, "typed");
    }
}

#[test]
fn container_with_a_region_keeps_its_static_siblings_and_label() {
    let source = r#"component App
  state rows = ["a", "b"]
  action edit(v: string)
    rows = [v]
  view
    view
      view aria-label="group" testId="group"
        text "prefix" input=edit testId="edit"
        for row in rows key=row
          text row testId="row"
        text "suffix" testId="last"
"#;
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let event = contract_difftest::script::Event::Type("edit".into(), "c".into());
    for verdict in [
        case_input(&mut core, &event),
        case_input(&mut interim, &event),
    ] {
        assert_eq!(verdict, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    run.checkpoint("typed", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for texts in [
        core.engine.sync(Question::Text { node: 1 }),
        interim.engine.sync(Question::Text { node: 1 }),
    ] {
        assert_eq!(
            texts,
            Ok(Answered::Texts(vec![
                "prefix".into(),
                "c".into(),
                "suffix".into()
            ]))
        );
    }
}

#[test]
fn row_owned_state_follows_its_key_and_is_initialized_on_remount() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core-plan/tests/fixtures/owner/app.contract");
    let plan = contract::compile_path(&path).unwrap();
    assert!(plan.slots.iter().any(|s| s.owner.is_some()));
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    use contract_difftest::script::Event::Type;
    for (event, target, want) in [
        (Type("a".into(), "A!".into()), "a", "A!"),
        (Type("reverse".into(), String::new()), "a", "A!"),
        (Type("remove".into(), String::new()), "b", "b"),
        (Type("reverse".into(), String::new()), "a", "a"),
    ] {
        for result in [
            case_input(&mut core, &event),
            case_input(&mut interim, &event),
        ] {
            assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        run.checkpoint(target, &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        fn text(host: &mut Host<impl Engine + Deadlines>, name: &str) -> Answered {
            let Ok(Answered::Node(Some(id))) = host.engine.sync(Question::Find {
                test_id: name.into(),
            }) else {
                panic!("missing {name}")
            };
            host.engine.sync(Question::Text { node: id }).unwrap()
        }
        for value in [text(&mut core, target), text(&mut interim, target)] {
            assert_eq!(value, Answered::Texts(vec![want.into()]));
        }
    }
}

#[test]
fn fallback_role_tokens_resolve_without_synthesizing_a_heading() {
    let plan = contract::compile(
        "component App\n  state role = \"unknown HEADING\"\n  view\n    text \"label\" role=role\n",
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    assert!(core.scene.tables().sides.headings.is_empty());
    assert_eq!(core.scene.tables().sides.roles.len(), 1);
}

#[test]
fn shown_field_requires_a_live_displayed_target() {
    let plan=without_styles(contract::compile("component App\n  state v = \"initial\"\n  action edit(value: string)\n    v = value\n  view\n    input value=v input=edit aria-label=\"Draft\"\n").unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for (generation, advance, want) in [
        (1, 0, Verdict::Accepted),
        (2, 0, Verdict::Dropped),
        (1, 5, Verdict::Dropped),
    ] {
        fn shown(
            host: &mut Host<impl Engine + Deadlines>,
            generation: u32,
            advance: u64,
        ) -> Verdict {
            let t = host.target();
            host.send(Event::Shown {
                revision: t.revision + advance,
                generation,
                input: Box::new(Event::Text {
                    node: t.node,
                    text: "shown edit".into(),
                }),
            })
            .1
        }
        assert_eq!(shown(&mut core, generation, advance), want, "core");
        assert_eq!(shown(&mut interim, generation, advance), want, "interim");
        run.checkpoint("shown", &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
    }
}

#[test]
fn a_live_clock_is_sampled_for_a_mounted_action() {
    let plan=contract::compile("component App\n  state stamp = 0\n  action edit(v:string)\n    stamp=performanceNow()\n  view\n    text stamp.toString() input=edit testId=\"go\"\n").unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let mut drives = |value| {
        let edit = contract_difftest::script::Event::Type("go".into(), "tick".into());
        for result in [
            core.engine.live_clock(Box::new(move || value)),
            interim.engine.live_clock(Box::new(move || value)),
        ] {
            assert_eq!(result, Verdict::Accepted);
        }
        for result in [
            case_input(&mut core, &edit),
            case_input(&mut interim, &edit),
        ] {
            assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        run.checkpoint("sample", &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        assert_eq!(
            core.scene.tables().sides.texts.values().next().unwrap().1,
            value.to_string()
        );
    };
    drives(47.);
    drives(82.);
    let start = std::time::Instant::now();
    assert_eq!(
        core.engine
            .live_clock(Box::new(move || start.elapsed().as_secs_f64() * 1000.)),
        Verdict::Accepted
    );
    let event = contract_difftest::script::Event::Type("go".into(), "platform".into());
    assert_eq!(
        case_input(&mut core, &event),
        Ok((Verdict::Queued, Verdict::Accepted))
    );
}

#[test]
fn raw_semantic_tag_and_back_action_have_no_applied_row_on_back_hint() {
    use exact_scene_schema::PropId;
    let plan = contract::compile_path(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/web-fixture/back-hint/app.contract"),
    )
    .unwrap();
    fn read(plan: &Plan) -> exact_scene::Tables {
        let (mut core, mut interim) = pair(plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        interim.scene.tables()
    }
    let original = read(&plan);
    for prop in [PropId::SemanticTag, PropId::NavigationBack] {
        let mut changed = plan.clone();
        let mut keep = Vec::new();
        for n in changed.nodes.to_mut() {
            let start = keep.len() as u32;
            keep.extend(
                n.bindings
                    .iter()
                    .map(|id| plan.binding(id))
                    .filter(|b| b.kind != exact_plan::BindingKind::Prop || b.id != prop as u16),
            );
            n.bindings = exact_plan::BindingsRange {
                start,
                len: keep.len() as u32 - start,
            };
        }
        assert_eq!(keep.len() + 1, plan.bindings.len());
        *changed.bindings.to_mut() = keep;
        assert_eq!(
            read(&Plan::decode(&changed.encode()).unwrap()),
            original,
            "{prop:?}"
        );
    }
}

#[cfg(exact_native)]
#[test]
fn navigate_from_a_child_dispatches_the_route_handler_and_open_keeps_its_state() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web-fixture/routes/navigate/app.contract");
    let plan = without_styles(contract::compile_path(&path).unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    fn follow(host: &mut Host<impl Engine + Deadlines>) -> (Verdict, Verdict) {
        let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
            test_id: "url".into(),
        }) else {
            panic!("missing child")
        };
        let target = exact_scene::Target::new(
            host.scene.header.revision,
            node,
            host.scene.item(node).unwrap().node.generation,
        );
        host.send(Event::Native {
            target,
            kind: exact_scene::NativeEvent::Navigate,
            request: 1,
            value: "/items/7".into(),
        })
    }
    for verdict in [follow(&mut core), follow(&mut interim)] {
        assert_eq!(verdict, (Verdict::Queued, Verdict::Accepted));
    }
    run.checkpoint("navigate", &mut core, &mut interim);
    for result in [core.engine.open("/about"), interim.engine.open("/about")] {
        assert_eq!(result.unwrap(), "/about");
    }
    run.checkpoint("open", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for tables in [core.scene.tables(), interim.scene.tables()] {
        assert!(tables.sides.texts.values().any(|row| row.1 == "1"));
        assert!(tables.sides.texts.values().any(|row| row.1 == "/about"));
    }
}

#[cfg(exact_native)]
#[test]
fn a_bound_native_header_that_can_leave_layout_is_refused() {
    let mut plan = without_styles(
        contract::compile(
            r#"routes nav
  home "/"
component App
  state tag = "section"
  state kind = "heading"
  action change(value: string)
    tag = value
  view
    view navigationBack="back"
      view navigationKey=`${top(nav).id}`
        view aria-label=tag testId="header"
          text "One   two" role=kind aria-level=1
        text "edit" input=change testId="send"
"#,
        )
        .unwrap(),
    );
    // Contract spells a header as an element. Exercise the wire's bound semantic tag.
    let labels: Vec<_> = plan
        .bindings
        .to_mut()
        .iter_mut()
        .filter(|b| {
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_scene_schema::PropId::AccessibilityLabel as u16
        })
        .collect();
    assert_eq!(labels.len(), 1);
    labels.into_iter().next().unwrap().id = exact_scene_schema::PropId::SemanticTag as u16;
    let plan = Plan::decode(&plan.encode()).unwrap();
    let admission = exact_core_link::admit(&plan).unwrap();
    assert_eq!(admission.missing.get("layout.covered-header"), Some(&1));
    let mut host = reference_host(&plan).unwrap();
    host.engine.open("/").unwrap();
    assert_eq!(host.receive(), Ok(Some(Verdict::Accepted)));
    let height = |host: &Host<CoreEngine>| {
        let t = host.scene.tables();
        host.scene.item(t.roots[0]).unwrap().node.height
    };
    let initial = height(&host);
    assert_eq!(initial, (16f32 * 1.2) * 2.);
    let cold = host.scene.tables().sides;
    assert_eq!(cold.chrome.values().next().unwrap().0.header, 0);
    assert!(cold.covered.is_empty());
    // A route's chrome, coverage and layout follow its first child's settled tag, so the
    // section's rows and root are the cold publication's. A producer that did not walk the
    // route again would leave the header's rows, which the comparison refuses at the header
    // step. A covered header leaves layout, so the root is one line high at the header, and
    // two again at the section: the current engine takes back a cover the tree no longer
    // asks for, a session edited into a state laying out as one opened in it, and the core
    // refuses this plan, so no frame of its own stands against that height.
    for (tag, root) in [("header", initial / 2.), ("section", initial)] {
        let event = contract_difftest::script::Event::Type("send".into(), tag.into());
        assert_eq!(
            case_input(&mut host, &event),
            Ok((Verdict::Queued, Verdict::Accepted))
        );
        assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
        let sides = host.scene.tables().sides;
        let settled = sides.chrome == cold.chrome && sides.covered == cold.covered;
        assert_eq!(settled, tag == "section", "{tag}: {:?}", sides.chrome);
        if tag == "header" {
            let (chrome, text) = sides.chrome.values().next().unwrap();
            assert_ne!(chrome.header, 0);
            assert_eq!(text, "One two");
            assert_eq!(sides.covered.len(), 1);
        }
        assert_eq!(height(&host), root, "{tag}");
    }
}

#[test]
fn invalid_bound_heading_refuses_before_any_new_property_is_presented() {
    let plan = contract::compile(
        r#"component App
  state level = 2
  state kind = "heading"
  state label = "old"
  action setLevel(v:string)
    label = v
    level = v == "bad" ? 7 : 3
  view
    text "title" role=kind aria-level=level aria-label=label input=setLevel testId="heading"
"#,
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    let bad = contract_difftest::script::Event::Type("heading".into(), "bad".into());
    assert_eq!(
        case_input(&mut core, &bad),
        Ok((Verdict::Queued, Verdict::CommitRefused))
    );
    assert_eq!(core.receive(), Ok(None));
    assert_eq!(
        case_input(&mut interim, &bad),
        Ok((Verdict::Queued, Verdict::Accepted))
    );
    assert!(interim
        .receive()
        .unwrap_err()
        .contains("Heading.level outside 1..=6"));
    for table in [core.scene.tables(), interim.scene.tables()] {
        assert_eq!(table.sides.headings.values().next().unwrap().0.level, 2);
        assert_eq!(table.sides.labels.values().next().unwrap().1, "old");
    }
    let good = contract_difftest::script::Event::Type("heading".into(), "good".into());
    for result in [
        case_input(&mut core, &good),
        case_input(&mut interim, &good),
    ] {
        assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    for publication in [core.receive(), interim.receive()] {
        assert_eq!(publication, Ok(Some(Verdict::Accepted)));
    }
    let a = scene::Scene::read(&core.scene, &mut core.identities);
    let b = scene::Scene::read(&interim.scene, &mut interim.identities);
    assert_eq!(a.first_difference(&b), None);
    assert_eq!(
        core.scene.tables().sides.labels.values().next().unwrap().1,
        "good"
    );
}
