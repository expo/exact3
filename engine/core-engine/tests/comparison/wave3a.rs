use super::*;
use contract_difftest::script::Event as CaseEvent;

fn http_ok(body: &[u8]) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_vec(),
    }
}

fn deliver_http(
    run: &mut Run,
    label: &str,
    core: &mut Host<CoreEngine>,
    interim: &mut Host<Interim>,
    body: &[u8],
) {
    let cf: Vec<_> = core.issued.drain(..).collect();
    let rf: Vec<_> = interim.issued.drain(..).collect();
    assert_eq!(
        cf.len(),
        rf.len(),
        "{label}: request count core={} interim={}",
        cf.len(),
        rf.len()
    );
    assert!(!cf.is_empty(), "{label}: expected pending HTTP request");
    for ((_, cc), (_, rc)) in cf.into_iter().zip(rf) {
        let vc = core.engine.deliver(&cc, http_ok(body));
        let vr = interim.engine.deliver(&rc, http_ok(body));
        run.compare(label, "deliver verdict", vc, vr);
        run.checkpoint(label, core, interim);
        assert!(run.other.is_none(), "{label}: {:?}", run.other);
    }
}

fn send_text(
    run: &mut Run,
    label: &str,
    target: &str,
    text: &str,
    core: &mut Host<CoreEngine>,
    interim: &mut Host<Interim>,
) {
    let c = generated::find(core, target).unwrap();
    let r = generated::find(interim, target).unwrap();
    let vc = core.send(Event::Text {
        node: c,
        text: text.into(),
    });
    let vr = interim.send(Event::Text {
        node: r,
        text: text.into(),
    });
    run.compare(label, "text verdicts", vc, vr);
    run.checkpoint(label, core, interim);
    assert!(run.other.is_none(), "{label}: {:?}", run.other);
}

#[test]
fn open_computed_layout_and_paint_styles_agree_across_turns() {
    let source = r##"
component App
  state step = 0
  state shown = true
  state tint = "#224466"
  derive w = 100 + step * 25
  derive h = 30 + step * 10
  derive bg = step == 0 ? "#112233" : tint
  derive alpha = step == 0 ? 1 : 0.5
  derive rows = step == 0 ? ["a", "b"] : ["b", "c", "a"]
  action advance
    let next = step + 1
    step = next
    tint = next == 1 ? "#336699" : "#4488aa"
  action toggle
    shown = not shown
  view
    column width="100%" height="100%" color="#123456"
      row position="sticky" top=0 background-color=bg opacity=alpha width=w height=h border-radius=(step * 4) padding=(step * 2) testId="sticky-bar"
        text "Header" color="inherit"
      if shown
        view width=(w + 20) height=h background-color=bg opacity=alpha testId="branch-box"
          text `step=${step}` color=tint
      for item in rows key=item
        view width=(80 + item.length * 10 + step * 5) height=(24 + step * 4) background-color=(item == "a" ? tint : bg) testId=`row-${item}`
          text item color="inherit"
      button press=advance testId="advance"
        text "Advance"
      button press=toggle testId="toggle"
        text "Toggle"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "open computed styles: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "open: {:?}", run.other);

    for (label, ev) in [
        ("advance-1", CaseEvent::Tap("advance".into())),
        ("toggle-off", CaseEvent::Tap("toggle".into())),
        ("advance-2", CaseEvent::Tap("advance".into())),
        ("toggle-on", CaseEvent::Tap("toggle".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "{label}: {:?}", run.other);
    }
}

#[test]
fn sticky_without_z_index_matches_interim_stacking() {
    let source = r##"
component App
  view
    column width="100%" height="100%"
      view position="sticky" top=0 height=40 background-color="#eeeeee" testId="sticky"
        view position="relative" z-index=-1 height=20 background-color="#cccccc" testId="under"
          text "Under"
      view position="relative" height=40 background-color="#dddddd" testId="sibling"
        text "Sibling"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "sticky stacking: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "sticky stacking: {:?}", run.other);
}

#[test]
fn events_app_and_paging_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    for file in [
        "web-fixture/events/app.contract",
        "web-fixture/events/paging.contract",
    ] {
        let plan = contract::compile_path(&root.join(file)).unwrap();
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{file}: {missing:?}");

        let (mut core, mut interim) = hosts(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.other.is_none(), "{file} open: {:?}", run.other);

        deliver_http(
            &mut run,
            "rows",
            &mut core,
            &mut interim,
            br#"[{"id":"1","title":"One"},{"id":"2","title":"Two"}]"#,
        );

        let tap = CaseEvent::Tap("press".into());
        let verdicts = (case_input(&mut core, &tap), case_input(&mut interim, &tap));
        run.compare("press", "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint("press", &mut core, &mut interim);
        assert!(run.other.is_none(), "{file} press: {:?}", run.other);

        send_text(&mut run, "input", "input", "hello", &mut core, &mut interim);

        let sc = generated::find(&mut core, "scroll").unwrap();
        let sr = generated::find(&mut interim, "scroll").unwrap();
        let vc = core.send(Event::Scroll {
            node: sc,
            motion: ScrollMotion::Offset(40.),
            position: None,
        });
        let vr = interim.send(Event::Scroll {
            node: sr,
            motion: ScrollMotion::Offset(40.),
            position: None,
        });
        run.compare("scroll", "scroll verdicts", vc, vr);
        run.checkpoint("scroll", &mut core, &mut interim);
        assert!(run.other.is_none(), "{file} scroll: {:?}", run.other);

        #[cfg(exact_canvas_field_events)]
        {
            use exact_scene::{NativeEvent, Target};
            let target_core = |host: &mut Host<CoreEngine>, name: &str| {
                let node = generated::find(host, name).unwrap();
                let rev = host.scene.header.revision;
                let gen = host.scene.item(node).unwrap().node.generation;
                Target::new(rev, node, gen)
            };
            let target_ref = |host: &mut Host<Interim>, name: &str| {
                let node = generated::find(host, name).unwrap();
                let rev = host.scene.header.revision;
                let gen = host.scene.item(node).unwrap().node.generation;
                Target::new(rev, node, gen)
            };
            let fc = target_core(&mut core, "focus");
            let fr = target_ref(&mut interim, "focus");
            let vc = core.send(Event::Native {
                target: fc,
                kind: NativeEvent::Focus,
                request: 0,
                value: String::new(),
            });
            let vr = interim.send(Event::Native {
                target: fr,
                kind: NativeEvent::Focus,
                request: 0,
                value: String::new(),
            });
            run.compare("focus", "native focus", vc, vr);
            run.checkpoint("focus", &mut core, &mut interim);
            assert!(run.other.is_none(), "{file} focus: {:?}", run.other);

            let bc = target_core(&mut core, "blur");
            let br = target_ref(&mut interim, "blur");
            let vc = core.send(Event::Native {
                target: bc,
                kind: NativeEvent::Blur,
                request: 0,
                value: String::new(),
            });
            let vr = interim.send(Event::Native {
                target: br,
                kind: NativeEvent::Blur,
                request: 0,
                value: String::new(),
            });
            run.compare("blur", "native blur", vc, vr);
            run.checkpoint("blur", &mut core, &mut interim);
            assert!(run.other.is_none(), "{file} blur: {:?}", run.other);
        }
    }
}

#[cfg(exact_canvas_images)]
#[test]
fn apple_images_and_wprops_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");

    let plan = contract::compile_path(&root.join("apple-images/app.contract")).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "apple-images: {missing:?}");
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "apple-images open: {:?}", run.other);
    deliver_http(
        &mut run,
        "photos",
        &mut core,
        &mut interim,
        br#"[{"id":0,"url":"http://127.0.0.1:1/a"},{"id":1,"url":"http://127.0.0.1:1/b"},{"id":11,"url":"http://127.0.0.1:1/c"}]"#,
    );
    for (label, ev) in [
        ("repoint", CaseEvent::Tap("repoint".into())),
        ("cache", CaseEvent::Tap("cache".into())),
        ("retire", CaseEvent::Tap("retire".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "apple-images {label}: {:?}", run.other);
    }

    let wprops = contract::compile_path(&root.join("web-fixture/wprops/app.contract")).unwrap();
    let missing = exact_core_link::admit(&wprops).unwrap().missing;
    assert!(missing.is_empty(), "web-fixture/wprops: {missing:?}");
    let (mut core, mut interim) = hosts(&wprops, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "wprops open: {:?}", run.other);
    deliver_http(
        &mut run,
        "products",
        &mut core,
        &mut interim,
        br#"[{"id":"p1","image":"/p1.png"}]"#,
    );
    let ev = CaseEvent::Tap("change".into());
    let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
    run.compare("change", "input verdicts", verdicts.0, verdicts.1);
    run.checkpoint("change", &mut core, &mut interim);
    assert!(run.other.is_none(), "wprops change: {:?}", run.other);
}

#[cfg(not(exact_native))]
#[test]
fn long_list_sticky_inherit_and_fragment_href_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let plan = contract::compile_path(&root.join("web-fixture/long-list/app.contract")).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "long-list: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "long-list open: {:?}", run.other);

    deliver_http(
        &mut run,
        "rows",
        &mut core,
        &mut interim,
        br#"[{"id":"1","order":1,"code":"A1","title":"Alpha","owner":"Ops","category":"Core","status":"Open","amount":"$10"},{"id":"2","order":2,"code":"B2","title":"Beta","owner":"Eng","category":"UI","status":"Done","amount":"$20"}]"#,
    );

    let tap = CaseEvent::Tap("reverse".into());
    let verdicts = (case_input(&mut core, &tap), case_input(&mut interim, &tap));
    run.compare("reverse", "input verdicts", verdicts.0, verdicts.1);
    run.checkpoint("reverse", &mut core, &mut interim);
    assert!(run.other.is_none(), "long-list reverse: {:?}", run.other);

    send_text(
        &mut run,
        "filter",
        "filter",
        "beta",
        &mut core,
        &mut interim,
    );
}

#[test]
fn data_routes_links_and_words_beside_live_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    for file in [
        "web-fixture/routes/links/app.contract",
        "web-fixture/words-beside-live/app.contract",
    ] {
        let plan = contract::compile_path(&root.join(file)).unwrap();
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{file}: {missing:?}");
        let (mut core, mut interim) = hosts(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.other.is_none(), "{file} open: {:?}", run.other);
    }

    let data = contract::compile_path(&root.join("web-fixture/data/app.contract")).unwrap();
    let missing = exact_core_link::admit(&data).unwrap().missing;
    assert!(missing.is_empty(), "web-fixture/data: {missing:?}");
    let mut core = Host::new(CoreEngine::new(&data, 7, measured()).unwrap(), &data);
    let mut interim = Host::new(
        exact_engine_interim::Calling::<exact_engine_calls::AppSources>::new(
            &data.encode(),
            7,
            Box::new(Measurer),
            VIEWPORT,
            Links::ALL,
        )
        .unwrap(),
        &data,
    );
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "data open /: {:?}", run.other);

    let r = (core.engine.open("/answer"), interim.engine.open("/answer"));
    run.compare("open /answer", "open", r.0, r.1);
    run.checkpoint("open /answer", &mut core, &mut interim);
    assert!(run.other.is_none(), "data open /answer: {:?}", run.other);

    let cc = core.engine.take_calls();
    let rc = interim.engine.take_calls();
    assert_eq!(cc.len(), rc.len());
    assert_eq!(cc.len(), 1);
    let answer = Reply::Called(Ok(exact_plan::Value::Number(6.).to_bytes()));
    let vc = core.engine.deliver(&cc[0].capability, answer.clone());
    let vr = interim.engine.deliver(&rc[0].capability, answer);
    run.compare("countLetters", "deliver", vc, vr);
    run.checkpoint("countLetters", &mut core, &mut interim);
    assert!(run.other.is_none(), "data countLetters: {:?}", run.other);
}
