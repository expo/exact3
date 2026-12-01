use super::*;

#[cfg(exact_native)]
#[test]
fn bar_mode_and_scroll_reach_the_same_named_route_children_after_an_edit() {
    let plan = without_styles(
        contract::compile(
            r#"component App
  state mode = "auto"
  state scroller = "first"
  action select(value: string)
    mode = value
    scroller = "second"
  view
    view navigationBack="back"
      view navigationKey="1" navigationBar=mode navigationScroll=scroller
        scroll id="first" testId="first" height=40
          text "one"
        scroll id="second" testId="second" height=40
          text "two"
        text "choose" input=select testId="choose"
"#,
        )
        .unwrap(),
    );
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for (value, mode, target) in [
        ("", 0, "first"),
        ("transparent", 2, "second"),
        ("none", 1, "second"),
    ] {
        if !value.is_empty() {
            let event = contract_difftest::script::Event::Type("choose".into(), value.into());
            for result in [
                case_input(&mut core, &event),
                case_input(&mut interim, &event),
            ] {
                assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
            }
            run.checkpoint(value, &mut core, &mut interim);
        }
        assert!(run.other.is_none(), "{:?}", run.other);
        fn check(h: &mut Host<impl Engine + Deadlines>, mode: u32, target: &str) {
            let tables = h.scene.tables();
            let chrome = tables.sides.chrome.values().next().unwrap().0;
            assert_eq!(chrome.mode, mode);
            assert_ne!(chrome.scroll, 0);
            assert_eq!(
                h.engine.sync(Question::Find {
                    test_id: target.into()
                }),
                Ok(Answered::Node(Some(chrome.scroll)))
            );
        }
        check(&mut core, mode, target);
        check(&mut interim, mode, target);
    }
}

#[test]
fn named_scroll_node_accepts_and_records_its_host_position() {
    let plan = contract::compile(
        r#"component App
  view
    scroll id="body" testId="body" height=40
      view height=120
"#,
    )
    .unwrap();
    let plan = retain_bindings(plan, |b| {
        b.kind == exact_plan::BindingKind::Prop
            || b.id == exact_kernel::generated::StyleId::Height as u16
    });
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for motion in [
        ScrollMotion::End,
        ScrollMotion::By(-4.),
        ScrollMotion::Offset(12.),
        ScrollMotion::Start,
    ] {
        fn move_node(
            host: &mut Host<impl Engine + Deadlines>,
            motion: ScrollMotion,
        ) -> (Verdict, Verdict) {
            let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
                test_id: "body".into(),
            }) else {
                panic!("missing scroll target")
            };
            host.send(Event::Scroll {
                node,
                motion,
                position: None,
            })
        }
        let expected = move_node(&mut interim, motion);
        let actual = move_node(&mut core, motion);
        assert_eq!(actual, expected);
        assert_eq!(expected, (Verdict::Queued, Verdict::Accepted));
        let last = core.engine.turns(core.turns).pop().unwrap();
        let Cause::Event(Event::Scroll {
            position: Some(position),
            ..
        }) = last.cause
        else {
            panic!("missing settled position")
        };
        assert_eq!(position.maximum, 80.);
        assert_eq!(
            position.offset,
            match motion {
                ScrollMotion::End => 80.,
                ScrollMotion::By(_) => 76.,
                ScrollMotion::Offset(_) => 12.,
                ScrollMotion::Start => 0.,
            }
        );
        run.checkpoint("scroll", &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
    }
}

#[cfg(exact_native)]
#[test]
fn the_scroll_selector_is_local_and_a_failed_publication_can_recover() {
    let source = r#"component App
  state target = "missing"
  action select(value: string)
    target = value
  view
    view navigationBack="back"
      view navigationKey="1" navigationBar="auto" navigationScroll=target
        scroll id="body" testId="wanted" height=40
          text "one"
        text "choose" id="wrong" testId="choose" input=select
        scroll id="duplicate" height=40
        scroll id="duplicate" height=40
      view
        scroll id="body" height=40
"#;
    let plan = without_styles(contract::compile(source).unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for target in ["wrong", "body", "duplicate", "missing", "body"] {
        let event = contract_difftest::script::Event::Type("choose".into(), target.into());
        for result in [
            case_input(&mut core, &event),
            case_input(&mut interim, &event),
        ] {
            assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        if matches!(target, "wrong" | "duplicate") {
            let old = core.scene.header.revision;
            for error in [core.receive().unwrap_err(), interim.receive().unwrap_err()] {
                assert!(error.contains(target), "{error}");
                let reason = if target == "wrong" {
                    "not a scroll"
                } else {
                    "exactly one"
                };
                assert!(error.contains(reason), "{error}");
            }
            assert_eq!(core.scene.header.revision, old);
        } else {
            run.checkpoint(target, &mut core, &mut interim);
            assert!(run.other.is_none(), "{:?}", run.other);
            let scroll = core
                .scene
                .tables()
                .sides
                .chrome
                .values()
                .next()
                .unwrap()
                .0
                .scroll;
            let id = if target == "missing" {
                None
            } else {
                Some(scroll)
            };
            assert_eq!(
                core.engine.sync(Question::Find {
                    test_id: if id.is_some() { "wanted" } else { "missing" }.into()
                }),
                Ok(Answered::Node(id))
            );
            assert_eq!(scroll == 0, target == "missing");
        }
    }
}

#[test]
fn each_role_and_alias_uses_the_number_read_by_this_scene() {
    let plan = contract::compile(
        r#"component App
  state name = "button"
  action choose(value: string)
    name = value
  view
    text "choose" role=name input=choose testId="choose"
"#,
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../../scene/tables/scene.json")).unwrap();
    let mut checked = 0;
    for role in schema["roles"].as_array().unwrap() {
        let names =
            std::iter::once(&role["name"]).chain(role["aliases"].as_array().into_iter().flatten());
        for name in names {
            let name = name.as_str().unwrap();
            let value = format!("{name} button");
            let expected = exact_scene::Role::authored(&value).unwrap().unwrap();
            let event = contract_difftest::script::Event::Type("choose".into(), value);
            for result in [
                case_input(&mut core, &event),
                case_input(&mut interim, &event),
            ] {
                assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)), "{name}");
            }
            run.checkpoint(name, &mut core, &mut interim);
            assert!(run.other.is_none(), "{name}: {:?}", run.other);
            let row = core
                .scene
                .tables()
                .sides
                .roles
                .values()
                .next()
                .map(|r| r.0.role);
            assert_eq!(
                row.unwrap_or(exact_scene::Kind::Text.role() as u32),
                expected as u32,
                "{name}"
            );
            checked += 1;
        }
    }
    assert!(checked >= 80, "compared {checked} role spellings");
}

#[cfg(exact_native)]
#[test]
fn an_invalid_bar_edit_keeps_the_last_accepted_properties_and_the_following_edit_succeeds() {
    let plan = without_styles(
        contract::compile(
            r#"component App
  state label = "before"
  state mode = "auto"
  action edit(value: string)
    label = value
    mode = value
  view
    view navigationBack="back"
      view navigationKey="1" navigationBar=mode aria-label=label
        text "edit" input=edit testId="edit"
"#,
        )
        .unwrap(),
    );
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    let edit = |s: &str| contract_difftest::script::Event::Type("edit".into(), s.into());
    for verdict in [
        case_input(&mut core, &edit("invalid")),
        case_input(&mut interim, &edit("invalid")),
    ] {
        assert_eq!(verdict, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    let error = interim.receive().unwrap_err();
    assert!(error.contains("navigationBar `invalid`"), "{error}");
    assert_eq!(core.receive(), Err(error));
    for table in [core.scene.tables(), interim.scene.tables()] {
        assert_eq!(table.sides.labels.values().next().unwrap().1, "before");
        assert_eq!(table.sides.chrome.values().next().unwrap().0.mode, 0);
    }
    for verdict in [
        case_input(&mut core, &edit("transparent")),
        case_input(&mut interim, &edit("transparent")),
    ] {
        assert_eq!(verdict, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    for result in [core.receive(), interim.receive()] {
        assert_eq!(result, Ok(Some(Verdict::Accepted)));
    }
    let a = scene::Scene::read(&core.scene, &mut core.identities);
    let b = scene::Scene::read(&interim.scene, &mut interim.identities);
    assert_eq!(a.first_difference(&b), None);
    assert_eq!(
        core.scene
            .tables()
            .sides
            .chrome
            .values()
            .next()
            .unwrap()
            .0
            .mode,
        2
    );
}
