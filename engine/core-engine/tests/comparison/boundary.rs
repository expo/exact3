//! Host input at the engine boundary, each paired with the current engine.
use super::*;

fn texts(host: &mut Host<impl Engine + Deadlines>, name: &str) -> Result<Answered, Verdict> {
    let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
        test_id: name.into(),
    }) else {
        panic!("missing {name}")
    };
    host.engine.sync(Question::Text { node })
}

#[test]
fn a_text_query_reads_input_values_and_omits_unbound_text() {
    let plan = without_styles(
        contract::compile(
            r#"component App
  state draft = "before"
  action edit(value: string)
    draft = value
  view
    view testId="all"
      input value=draft input=edit aria-label="Draft" testId="field"
      input aria-label="Empty" testId="empty"
      text "shown" testId="shown"
"#,
        )
        .unwrap(),
    );
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let typed = contract_difftest::script::Event::Type("field".into(), "after".into());
    for result in [
        case_input(&mut core, &typed),
        case_input(&mut interim, &typed),
    ] {
        assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    run.checkpoint("typed", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for name in ["all", "field", "empty", "shown"] {
        let (a, b) = (texts(&mut core, name), texts(&mut interim, name));
        assert_eq!(a, b, "{name}");
        println!("{name}: {a:?}");
    }
    assert_eq!(
        texts(&mut core, "field"),
        Ok(Answered::Texts(vec!["after".into()]))
    ); // A text binding whose evaluation is refused leaves the node without text.
    let unbound = contract::compile(
        "routes nav\n  home \"/\"\ncomponent App\n  state label = \"\"\n  view\n    text encodeRouteSegment(label) testId=\"seg\"\n",
    )
    .unwrap();
    let (mut core, mut interim) = pair(&unbound, false).unwrap();
    open(&mut Run::default(), &mut core, &mut interim);
    assert_eq!(texts(&mut core, "seg"), Ok(Answered::Texts(Vec::new())));
    assert_eq!(texts(&mut core, "seg"), texts(&mut interim, "seg"));
}

#[test]
fn back_leaves_a_routed_detail_through_the_route_setter() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web-fixture/routes/navigate/app.contract");
    let plan = without_styles(contract::compile_path(&path).unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for result in [
        core.engine.open("/items/7"),
        interim.engine.open("/items/7"),
    ] {
        assert_eq!(result.unwrap(), "/items/7");
    }
    run.checkpoint("detail", &mut core, &mut interim);
    for host_verdicts in [core.send(Event::Back), interim.send(Event::Back)] {
        assert_eq!(host_verdicts, (Verdict::Queued, Verdict::Accepted));
    }
    run.checkpoint("back", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    assert_eq!(core.engine.url(), interim.engine.url());
    assert_ne!(core.engine.url(), "/items/7");
    // A back navigation the platform completed pops the stack as Back does.
    for result in [
        core.engine.open("/items/7"),
        interim.engine.open("/items/7"),
    ] {
        assert_eq!(result.unwrap(), "/items/7");
    }
    run.checkpoint("detail again", &mut core, &mut interim);
    fn completed(host: &mut Host<impl Engine + Deadlines>) -> (Verdict, Verdict) {
        let t = host.target();
        let record = Observation::new(
            7,
            t.revision,
            host.scene.header.generation,
            t.node,
            t.generation,
            0,
            Observed::Navigation as u32,
            Phase::Completed as u32,
        );
        host.send(Event::Observed {
            record,
            value: Vec::new(),
        })
    }
    let (a, b) = (completed(&mut core), completed(&mut interim));
    assert_eq!(a, b);
    run.checkpoint("completed back", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    assert_eq!(core.engine.url(), interim.engine.url());
    println!("completed navigation: {a:?}, URL {}", core.engine.url());
}

/// The core sizes no control mark, so a checkbox, with or without a switch role, is
/// refused by key rather than published at another size than the current engine's.
#[test]
fn a_checkbox_control_is_refused_until_its_mark_is_sized() {
    let plan = without_styles(
        contract::compile(
            r#"component App
  state role = "switch"
  action edit(value: string)
    role = value
  view
    view
      input type="checkbox" role=role aria-label="Toggle" testId="toggle"
      text "edit" input=edit testId="edit"
"#,
        )
        .unwrap(),
    );
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert_eq!(
        missing.get("layout.control-metrics"),
        Some(&1),
        "{missing:?}"
    );
    match hosts(&plan, false) {
        Ok(_) => panic!("the core booted a checkbox"),
        Err(e) => assert!(e.contains("layout.control-metrics"), "{e}"),
    }
}

/// Indeterminate (`20×20`) and determinate (`10em×1em`, border-box) progress controls lay
/// out identically on the core and the current engine, both at authored sizes (`product-tabs`)
/// and at automatic intrinsic sizes across font sizes.
#[test]
fn product_tabs_and_progress_controls_agree_with_the_current_engine() {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/product-tabs/app.contract");
    let plan = contract::compile_path(&source).unwrap();
    assert!(
        exact_core_link::admit(&plan).unwrap().missing.is_empty(),
        "apps/product-tabs should be admitted whole"
    );
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    core.engine.open("/").unwrap();
    interim.engine.open("/").unwrap();
    let mut run = Run::default();
    run.checkpoint("product-tabs boot", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    let press_by_text = |core: &mut Host<CoreEngine>, interim: &mut Host<Interim>, label: &str| {
        let find_button = |scene: &exact_scene::Snapshot| {
            let tables = scene.tables();
            tables
                .items
                .iter()
                .find_map(|item| {
                    let has_label = item.children.iter().any(|&c| {
                        tables
                            .sides
                            .texts
                            .get(&u64::from(c))
                            .is_some_and(|(_, t)| t == label)
                    });
                    has_label.then_some((item.node.node, item.node.generation))
                })
                .unwrap_or_else(|| panic!("missing button `{label}`"))
        };
        let (cn, cg) = find_button(&core.scene);
        let (in_, ig) = find_button(&interim.scene);
        assert_eq!(
            core.send(Event::Shown {
                revision: core.scene.header.revision,
                generation: cg,
                input: Box::new(Event::Press { node: cn }),
            }),
            interim.send(Event::Shown {
                revision: interim.scene.header.revision,
                generation: ig,
                input: Box::new(Event::Press { node: in_ }),
            }),
            "press `{label}`"
        );
    };
    for label in ["Reviews", "Upload more", "Delete item", "Cancel"] {
        press_by_text(&mut core, &mut interim, label);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "{label}: {:?}", run.other);
    }

    let auto_plan = contract::compile(
        r#"component App
  state v = "0.5"
  action bump
    v = "0.9"
  view
    column width=360 height=400
      progress align-self="start" aria-label="Spin" testId="spin"
      progress aria-label="SpinStretch" testId="spin_stretch"
      progress value=v aria-label="Bar16" font-size=16 testId="bar16"
      progress value=v width="auto" align-self="start" aria-label="BarAuto24" font-size=24 testId="bar24"
      progress value=v width="auto" aria-label="BarStretch" font-size=16 testId="bar_stretch"
      button press=bump testId="bump"
        text "Bump"
"#,
    )
    .unwrap();
    let (mut core, mut interim) = hosts(&auto_plan, false).unwrap();
    core.engine.open("/").unwrap();
    interim.engine.open("/").unwrap();
    let mut run = Run::default();
    run.checkpoint("auto progress boot", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    let find = |host: &mut Host<CoreEngine>, id: &str| match host
        .engine
        .sync(Question::Find { test_id: id.into() })
        .unwrap()
    {
        Answered::Node(Some(node)) => node,
        other => panic!("{id}: {other:?}"),
    };
    for (id, expected) in [
        ("spin", (20., 20.)),
        ("spin_stretch", (360., 20.)),
        ("bar16", (360., 16.)),
        ("bar24", (240., 24.)),
        ("bar_stretch", (360., 16.)),
    ] {
        let node = find(&mut core, id);
        let item = core.scene.item(node).unwrap();
        assert_eq!(
            (item.node.width, item.node.height),
            expected,
            "{id}: {:?}",
            item.node
        );
    }
    let press_for = |host: &mut Host<CoreEngine>, id: &str| {
        let node = find(host, id);
        let generation = host.scene.item(node).unwrap().node.generation;
        host.send(Event::Shown {
            revision: host.scene.header.revision,
            generation,
            input: Box::new(Event::Press { node }),
        })
    };
    let press_interim = |host: &mut Host<Interim>, id: &str| {
        let Answered::Node(Some(node)) = host
            .engine
            .sync(Question::Find { test_id: id.into() })
            .unwrap()
        else {
            panic!("missing {id}");
        };
        let generation = host.scene.item(node).unwrap().node.generation;
        host.send(Event::Shown {
            revision: host.scene.header.revision,
            generation,
            input: Box::new(Event::Press { node }),
        })
    };
    assert_eq!(
        press_for(&mut core, "bump"),
        press_interim(&mut interim, "bump")
    );
    run.checkpoint("auto progress bump", &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
}

#[cfg(exact_native)]
mod native {
    use super::*;
    use exact_scene::NativeEvent;

    fn native(target: exact_scene::Target, kind: NativeEvent, value: &str) -> Event {
        Event::Native {
            target,
            kind,
            request: 1,
            value: value.into(),
        }
    }

    #[test]
    fn password_fields_have_the_control_type_admission_key() {
        let plan = without_styles(
            contract::compile(
                r#"component App
  state secret = ""
  action edit(value: string)
    secret = value
  view
    view
      input type="password" value=secret input=edit aria-label="Password" testId="secret"
      input type="password" aria-label="Unbound" testId="bare"
"#,
            )
            .unwrap(),
        );
        let report = exact_core_link::admit(&plan).unwrap();
        assert_eq!(report.missing.get("value.prop.type"), Some(&2));
    }

    #[test]
    fn a_navigation_names_a_displayed_target_and_its_handler_signature() {
        let plan = without_styles(
            contract::compile(
                r#"routes nav
  home "/"
  detail "/items/:id"
component App
  state count = 0
  action follow
    count = count + 1
  view
    column navigationKey=`${top(nav).id}` navigate=follow testId="links"
      text "go" testId="go"
      text count.toString() testId="count"
"#,
            )
            .unwrap(),
        );
        let (mut core, mut interim) = pair(&plan, false).unwrap();
        let before = core.engine.open("/");
        assert!(before.is_ok());
        let ahead = exact_scene::Target::new(9, 1, 1);
        assert_eq!(
            core.send(native(ahead, NativeEvent::Navigate, "/items/1")),
            (Verdict::Queued, Verdict::Dropped),
            "nothing is displayed before the first take"
        );
        interim.engine.open("/").unwrap();
        let mut run = Run::default();
        run.checkpoint("open", &mut core, &mut interim);
        let target = |host: &mut Host<CoreEngine>| {
            let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
                test_id: "go".into(),
            }) else {
                panic!("missing link")
            };
            let generation = host.scene.item(node).unwrap().node.generation;
            exact_scene::Target::new(host.scene.header.revision, node, generation)
        };
        let shown = target(&mut core);
        let future = exact_scene::Target::new(shown.revision + 5, shown.node, shown.generation);
        assert_eq!(
            core.send(native(future, NativeEvent::Navigate, "/items/1")),
            (Verdict::Queued, Verdict::Dropped)
        );
        assert_eq!(core.engine.url(), "/");
        assert_eq!(
            core.send(native(shown, NativeEvent::Navigate, "/items/1")),
            (Verdict::Queued, Verdict::Accepted),
            "a navigate handler that takes no location runs"
        );
        assert_eq!(core.receive(), Ok(Some(Verdict::Accepted)));
        assert_eq!(
            texts(&mut core, "count"),
            Ok(Answered::Texts(vec!["1".into()]))
        );
    }

    #[test]
    fn a_boot_into_the_second_tab_marks_its_stack() {
        let plan = without_styles(
            contract::compile(
                r#"routes nav
  tab home "/"
  tab other "/other"
    item "/other/:id"
component App
  view
    view navigationBack="back"
      view navigationKey=`${top(nav).id}`
        text top(nav).url testId="url"
"#,
            )
            .unwrap(),
        );
        let (mut core, mut interim) = pair(&plan, false).unwrap();
        for url in ["/other/3", "/other", "/"] {
            let (a, b) = (core.engine.open(url), interim.engine.open(url));
            assert_eq!(a.map_err(|e| e.reason), b.map_err(|e| e.reason), "{url}");
            let mut run = Run::default();
            run.checkpoint(url, &mut core, &mut interim);
            assert!(run.other.is_none(), "{url}: {:?}", run.other);
            let entries = core.scene.tables().sides.entries;
            println!(
                "{url}: {:?}",
                entries.values().map(|e| e.0).collect::<Vec<_>>()
            );
            assert!(entries.values().any(|e| e.0.presented_stack != 0), "{url}");
        }
    }

    #[test]
    fn untaken_and_wrapped_native_input_is_refused_when_posted() {
        let plan = Plan::decode(include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"))).unwrap();
        let (mut core, mut interim) = pair(&plan, true).unwrap();
        for host_open in [core.engine.open("/"), interim.engine.open("/")] {
            host_open.unwrap();
        }
        core.receive().unwrap();
        interim.receive().unwrap();
        let long = "k".repeat(257);
        let inputs = |target| {
            let wrap = |input| Event::Shown {
                revision: 1,
                generation: 1,
                input: Box::new(input),
            };
            vec![
                native(target, NativeEvent::Key, "Enter"),
                native(target, NativeEvent::Key, &long),
                native(target, NativeEvent::HoverEnter, ""),
                native(target, NativeEvent::HoverLeave, ""),
                wrap(native(target, NativeEvent::Key, "Enter")),
                wrap(native(target, NativeEvent::Key, &long)),
            ]
        };
        // The current engine queues a wrapped key and drops it when it runs
        // (`native.wrapped-untaken-input` in the awaited record); the core refuses it as the
        // key it wraps.
        let (a, b) = (inputs(core.target()), inputs(interim.target()));
        use Verdict::{AppRefused, Queued, WrongSession};
        let expected = [
            WrongSession,
            WrongSession,
            WrongSession,
            WrongSession,
            Queued,
            AppRefused,
        ];
        for ((x, y), reference) in a.into_iter().zip(b).zip(expected) {
            let label = format!("{x:?}").chars().take(60).collect::<String>();
            let (p, q) = (core.engine.post(x), interim.engine.post(y));
            println!("{label}: core {p:?}, interim {q:?}");
            assert_eq!(p, WrongSession, "{label}");
            assert_eq!(q, reference, "{label}");
        }
        for _ in 0..32 {
            let wrapped = Event::Shown {
                revision: 1,
                generation: 1,
                input: Box::new(native(core.target(), NativeEvent::Key, &long)),
            };
            assert_ne!(core.engine.post(wrapped), Verdict::Queued);
        }
        assert_eq!(
            core.engine.post(Event::Press {
                node: core.target().node
            }),
            Verdict::Queued,
            "refused input displaces nothing"
        );
        let journal = format!("{:?}", core.engine.turns(0));
        assert!(!journal.contains("Enter") && !journal.contains("kkk"));
    }
}

/// Each isolated width leaves the measured and painted box unchanged.
#[test]
fn a_border_width_without_its_style_has_no_frame_or_paint() {
    for attribute in ["border-width", "border-left-width"] {
        let source = format!("component App\n  view\n    view\n      view {attribute}=7 padding=3 testId=\"box\"\n        text \"inside\"\n      text \"after\"\n");
        let plan = contract::compile(&source).unwrap();
        let (mut core, mut interim) = hosts(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(
            run.class() < 2,
            "{:?} {:?}",
            run.other.as_ref().or(run.summed.as_ref()),
            run.geometry
        );
        let charged = contract::compile(&source.replace("padding=3", "padding=10")).unwrap();
        let (mut seeded, _) = hosts(&charged, false).unwrap();
        let (_, mut reference) = hosts(&plan, false).unwrap();
        let mut wrong = Run::default();
        open(&mut wrong, &mut seeded, &mut reference);
        assert!(
            wrong.class() == 2,
            "charging the absent border changes a frame"
        );
    }
    let styled = contract::compile(
        "component App\n  view\n    view border-width=2 border-style=\"solid\" border-color=\"#123456\"\n      text \"inside\"\n",
    )
    .unwrap();
    let mut run = Run::default();
    let (mut core, mut interim) = hosts(&styled, false).unwrap();
    open(&mut run, &mut core, &mut interim);
    assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
    assert!(!core.scene.tables().sides.paints.is_empty());
}

#[test]
fn records_encode_values_and_clock_advances_as_the_current_engine_does() {
    let plan = contract::compile(
        r#"component App
  state tiny = 0.000000000000000000000000000001
  state big = 12345678901234567890
  state quoted = "say \"hi\" \\ there"
  view
    view
      text "" testId="blank"
      text tiny.toString()
"#,
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    let (a, b) = (texts(&mut core, "blank"), texts(&mut interim, "blank"));
    assert_eq!(a, b, "explicitly empty text");
    for by in [2f64.powi(52), 0.25] {
        let event = contract_difftest::script::Event::Clock(by);
        assert_eq!(
            case_input(&mut core, &event),
            case_input(&mut interim, &event)
        );
        run.checkpoint("clock", &mut core, &mut interim);
    }
    assert!(run.other.is_none(), "{:?}", run.other);
    let Some(Turn {
        cause: Cause::Event(Event::Clock { by_ms }),
        ..
    }) = core.engine.turns(0).pop()
    else {
        panic!("clock turn")
    };
    assert_eq!(by_ms, Some(0.), "a quarter millisecond rounds away at 2^52");
}
