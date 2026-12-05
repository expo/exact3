use exact_engine_api::*;
use exact_engine_interim::{Interim, Links, DEFAULT_VIEWPORT};
use exact_scene::{Observation, Observed, Phase, Snapshot};
struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}
const FIELD: &str = "component App\n  state draft = \"start\"\n  action edit(v: string)\n    draft = v\n  view\n    column testId=\"root\"\n      input value=draft input=edit testId=\"field\" aria-label=\"Draft\"\n      text draft\n";
fn engine(source: &str) -> Interim {
    let plan = contract::compile(source).unwrap();
    Interim::from_plan(
        &plan.encode(),
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::CORE,
    )
    .unwrap()
}
fn ack(r: &Revision) -> Acknowledgement {
    Acknowledgement::new(r.header.session, r.header.revision, r.header.generation)
}
fn find(e: &mut Interim, id: &str) -> u32 {
    match e.sync(Question::Find { test_id: id.into() }).unwrap() {
        Answered::Node(Some(n)) => n,
        a => panic!("{a:?}"),
    }
}
fn observe(
    e: &mut Interim,
    r: &Revision,
    node: u32,
    kind: Observed,
    phase: Phase,
    text: &str,
) -> Event {
    let record = Observation {
        session: 7,
        revision: r.header.revision,
        generation: 1,
        node,
        node_generation: r.nodes.iter().find(|n| n.node == node).unwrap().generation,
        interaction: 3,
        kind: kind as u32,
        phase: phase as u32,
        value_offset: 0,
        value_count: text.len() as u32,
    };
    let event = Event::Observed {
        record,
        value: text.as_bytes().into(),
    };
    assert_eq!(e.post(event.clone()), Verdict::Queued);
    event
}
fn root_identity(seed: bool) {
    let mut e = engine("component App\n  view\n    text \"Hello\"\n");
    assert_eq!(e.open("/").unwrap(), "/");
    let r = e.take_revision().unwrap().unwrap();
    e.acknowledge(ack(&r));
    let from = e.turns(0).len();
    assert_eq!(e.open("/").unwrap(), "/");
    assert_eq!(if seed { String::new() } else { e.url() }, "/");
    assert!(e.take_revision().unwrap().is_none());
    assert_eq!(e.turns(0).len(), from);
    assert!(e.open("/absent").is_err());
}
#[test]
fn route_free_root_is_an_identity() {
    root_identity(false);
}
#[test]
fn seeded_route_free_url_is_empty() {
    assert!(std::panic::catch_unwind(|| root_identity(true)).is_err());
}
fn recovery(seed: bool) {
    let mut e = engine(FIELD);
    e.open("/").unwrap();
    let n = find(&mut e, "field");
    let first = e.take_revision().unwrap().unwrap();
    e.acknowledge(ack(&first));
    e.post(Event::Text {
        node: n,
        text: "next".into(),
    });
    e.run();
    let second = e.take_revision().unwrap().unwrap();
    let mut consumer = Snapshot::default();
    consumer.apply(&first).unwrap();
    let mut wrong = second.clone();
    wrong.header.base += 1;
    assert!(consumer.apply(&wrong).is_err());
    for (a, v) in [
        (
            Acknowledgement::new(8, second.header.revision, 1),
            Verdict::WrongSession,
        ),
        (
            Acknowledgement::new(7, second.header.revision, 2),
            Verdict::StaleGeneration,
        ),
        (ack(&first), Verdict::OutOfOrder),
        (
            Acknowledgement::new(7, second.header.revision + 1, 1),
            Verdict::OutOfOrder,
        ),
    ] {
        assert_eq!(e.refuse(a), v);
    }
    if !seed {
        assert_eq!(e.refuse(ack(&second)), Verdict::Accepted);
    }
    let whole = e
        .take_revision()
        .unwrap()
        .expect("refusal must recover without a write");
    assert_eq!(whole.header.whole, 1);
    assert_eq!(whole.header.base, 0);
    consumer.apply(&whole).unwrap();
    assert_eq!(Some(consumer.tables()), e.walk().unwrap());
    assert_eq!(e.refuse(ack(&second)), Verdict::OutOfOrder);
    e.acknowledge(ack(&whole));
    assert_eq!(e.refuse(ack(&whole)), Verdict::OutOfOrder);
}
#[test]
fn refused_change_is_answered_whole() {
    recovery(false);
}
#[test]
fn seeded_refusal_leaves_revision_in_flight() {
    assert!(std::panic::catch_unwind(|| recovery(true)).is_err());
}
fn composition(seed: bool) {
    let mut e = engine(FIELD);
    e.open("/").unwrap();
    let n = find(&mut e, "field");
    let r = e.take_revision().unwrap().unwrap();
    e.acknowledge(ack(&r));
    if !seed {
        observe(&mut e, &r, n, Observed::Composition, Phase::Began, "");
        assert_eq!(e.run(), Verdict::Accepted);
    }
    if seed {
        e.post(Event::Text {
            node: n,
            text: "marked".into(),
        });
    } else {
        observe(
            &mut e,
            &r,
            n,
            Observed::Composition,
            Phase::Changed,
            "marked",
        );
    }
    assert_eq!(e.run(), Verdict::Accepted);
    // An authored write while composition holds authority must not change the field's revision.
    e.post(Event::Text {
        node: n,
        text: "authored".into(),
    });
    e.run();
    if let Some(change) = e.take_revision().unwrap() {
        assert!(!change.texts.iter().any(|t| t.node == n));
        e.acknowledge(ack(&change));
    }
    let r = e.take_revision().unwrap();
    assert!(r.is_none());
    let shown = e.turns(0).len();
    // The original observation revision remains the last shown only until another take.
    assert_eq!(
        e.sync(Question::Text { node: n }),
        Ok(Answered::Texts(vec!["authored".into()]))
    );
    assert!(shown > 0);
}
#[test]
fn composition_holds_authored_scene_text() {
    composition(false);
}
#[test]
fn seeded_marked_text_is_dispatched_as_an_authored_write() {
    assert!(std::panic::catch_unwind(|| composition(true)).is_err());
}
#[test]
fn observations_validate_identity_value_and_record_refusals() {
    let mut e = engine(FIELD);
    #[cfg(exact_native)]
    e.install_field_policy();
    e.open("/").unwrap();
    let n = find(&mut e, "field");
    let r = e.take_revision().unwrap().unwrap();
    let event = observe(
        &mut e,
        &r,
        n,
        Observed::Composition,
        Phase::Changed,
        "marked",
    );
    assert_eq!(e.run(), Verdict::Accepted);
    for mutation in 0..7 {
        let Event::Observed {
            mut record,
            mut value,
        } = event.clone()
        else {
            unreachable!()
        };
        match mutation {
            0 => record.session += 1,
            1 => record.generation += 1,
            2 => record.node_generation += 1,
            3 => record.revision += 1,
            4 => record.node = u32::MAX,
            5 => record.value_count += 1,
            _ => value[0] = 255,
        }
        assert_eq!(
            e.post(Event::Observed {
                record,
                value: value.clone(),
            }),
            Verdict::Queued
        );
        assert_ne!(e.run(), Verdict::Accepted);
        let t = e.turns(0).pop().unwrap();
        if cfg!(exact_native) && matches!(mutation, 2 | 4) {
            record.value_offset = 0;
            record.value_count = 0;
            value.clear();
        }
        assert_eq!(t.cause, Cause::Event(Event::Observed { record, value }));
        assert!(t.writes.is_empty());
    }
    observe(
        &mut e,
        &r,
        n,
        Observed::Composition,
        Phase::Completed,
        "done",
    );
    assert_eq!(e.run(), Verdict::Accepted);
    assert_eq!(
        e.sync(Question::Text { node: n }),
        Ok(Answered::Texts(vec!["done".into()]))
    );
}
#[test]
fn delivered_development_map_answers_the_written_range() {
    development(false);
}
fn development(seed: bool) {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    let (plan, map) = contract::compile_path_mapped(&path).unwrap();
    let mut e = Interim::from_plan(
        &plan.encode(),
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::CORE,
    )
    .unwrap();
    if !seed {
        let table = map
            .development_table(&plan.encode(), path.parent().unwrap())
            .unwrap();
        e.development_sites(&table).unwrap();
    }
    e.open("/").unwrap();
    let r = e.take_revision().unwrap().unwrap();
    let node = r.texts[0].node;
    let Answered::Site(site) = e.sync(Question::Site { node }).unwrap() else {
        panic!()
    };
    let source = std::fs::read_to_string(path).unwrap();
    assert!(!source[site.source.start as usize..site.source.end as usize].is_empty());
}
#[test]
fn seeded_delivered_plan_loses_its_development_map() {
    assert!(std::panic::catch_unwind(|| development(true)).is_err());
}

#[test]
fn missing_links_are_refused_together_by_name_at_construction() {
    let mut plan = contract::compile(FIELD).unwrap();
    plan.nodes.to_mut()[0].node_type = exact_kernel::NodeType::List as u8;
    plan.nodes.to_mut()[1].node_type = exact_kernel::NodeType::Canvas as u8;
    let mut asm = exact_plan::asm::Asm::new();
    asm.number(0.).call(exact_plan::Stdlib::Frame);
    let code = asm.finish();
    plan.slots[0].init = exact_plan::Code {
        offset: plan.code.len() as u32,
        len: code.len() as u32,
    };
    plan.code.to_mut().extend_from_slice(&code);
    let err = Interim::from_plan(
        &plan.encode(),
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::CORE,
    )
    .err()
    .unwrap();
    for missing in ["lists", "canvas", "geometry"] {
        assert!(err.contains(missing), "{err}");
    }
    assert!(Interim::from_plan(
        &plan.encode(),
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL
    )
    .is_ok());
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes/app.contract");
    let plan = contract::compile_path(&path).unwrap();
    let err = Interim::from_plan(
        &plan.encode(),
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::CORE,
    )
    .err()
    .unwrap();
    assert!(err.contains("router"), "{err}");
}

#[test]
fn navigation_completion_runs_back_and_cancellation_preserves_entries() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes/app.contract");
    let mut e = Interim::new(&path, 7).unwrap();
    e.open("/").unwrap();
    e.open("/notes/1").unwrap();
    let r = e.take_revision().unwrap().unwrap();
    let n = r.nodes[0].node;
    e.acknowledge(ack(&r));
    let entries = e.walk().unwrap().unwrap().sides.entries;
    for phase in [Phase::Began, Phase::Cancelled] {
        observe(&mut e, &r, n, Observed::Navigation, phase, "");
        assert_eq!(e.run(), Verdict::Accepted);
        assert_eq!(e.url(), "/notes/1");
        assert_eq!(e.walk().unwrap().unwrap().sides.entries, entries);
        assert!(e.take_revision().unwrap().is_none());
        assert!(e.turns(0).last().unwrap().writes.is_empty());
    }
    observe(&mut e, &r, n, Observed::Navigation, Phase::Completed, "");
    assert_eq!(e.run(), Verdict::Accepted);
    assert_eq!(e.url(), "/");
    assert!(e.take_revision().unwrap().is_some());
}

#[test]
fn composition_cancel_releases_the_latest_authored_text_and_rejects_other_interactions() {
    let mut e = engine(FIELD);
    e.open("/").unwrap();
    let n = find(&mut e, "field");
    let r = e.take_revision().unwrap().unwrap();
    e.acknowledge(ack(&r));
    let event = observe(&mut e, &r, n, Observed::Composition, Phase::Began, "");
    assert_eq!(e.run(), Verdict::Accepted);
    let Event::Observed { mut record, value } = event else {
        unreachable!()
    };
    record.interaction += 1;
    e.post(Event::Observed { record, value });
    assert_eq!(e.run(), Verdict::Dropped);
    e.post(Event::Text {
        node: n,
        text: "authored".into(),
    });
    e.run();
    observe(
        &mut e,
        &r,
        n,
        Observed::Composition,
        Phase::Cancelled,
        "discarded",
    );
    assert_eq!(e.run(), Verdict::Accepted);
    let changed = e.take_revision().unwrap().unwrap();
    let text = changed.texts.iter().find(|t| t.node == n).unwrap();
    let range = text.text_offset as usize..(text.text_offset + text.text_count) as usize;
    assert_eq!(&changed.utf8[range], b"authored");
}

#[test]
fn a_formatting_plan_requires_its_format_link() {
    let plan = contract::compile(
        r#"component App
  view
    text formatNumber(3, "decimal")
"#,
    )
    .unwrap();
    let err = Interim::from_plan(
        &plan.encode(),
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::CORE,
    )
    .err()
    .unwrap();
    assert!(err.contains("format"), "{err}");
}

#[test]
fn route_free_root_agrees_with_the_location_table() {
    use exact_location::{Place, Presentation, Route, Routes};
    static ROOT: &[Route] = &[Route {
        name: "root",
        pattern: "/",
        params: &[],
        places: &[Place::Main],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: None,
        presentation: Presentation::Column,
    }];
    let table = Routes::new(ROOT).unwrap();
    let canonical = table.url(&table.open("/").unwrap()).unwrap();
    let mut e = engine("component App\n  view\n    text \"Hello\"\n");
    assert_eq!(e.open("/").unwrap(), canonical);
    assert_eq!(e.open("/").unwrap(), canonical);
}

#[test]
fn delivered_sites_answer_nodes_and_writes_after_sources_are_removed() {
    let directory =
        std::env::temp_dir().join(format!("exact-portable-sites-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("app.contract");
    let source = "component App\n  state draft = \"before\"\n  action edit(v: string)\n    draft = v\n  view\n    input value=draft input=edit testId=\"field\" aria-label=\"Draft\"\n";
    std::fs::write(&path, source).unwrap();
    let (plan, map) = contract::compile_path_mapped(&path).unwrap();
    let bytes = plan.encode();
    let table = map.development_table(&bytes, &directory).unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
    let mut e =
        Interim::from_plan(&bytes, 7, Box::new(Fixed), DEFAULT_VIEWPORT, Links::CORE).unwrap();
    e.development_sites(&table).unwrap();
    e.open("/").unwrap();
    let Answered::Node(Some(node)) = e
        .sync(Question::Find {
            test_id: "field".into(),
        })
        .unwrap()
    else {
        panic!()
    };
    let Answered::Site(site) = e.sync(Question::Site { node }).unwrap() else {
        panic!()
    };
    assert!(source[site.source.start as usize..site.source.end as usize].contains("input"));
    e.post(Event::Text {
        node,
        text: "after".into(),
    });
    assert_eq!(e.run(), Verdict::Accepted);
    let writes: Vec<_> = e.turns(0).into_iter().flat_map(|t| t.writes).collect();
    let range = writes
        .iter()
        .find(|w| w.slot == "draft" && w.value == "\"after\"")
        .unwrap()
        .source
        .as_ref()
        .unwrap();
    assert_eq!(
        &source[range.start as usize..range.end as usize],
        "draft = v"
    );
    assert_eq!(
        e.sync(Question::Sources),
        Ok(Answered::Texts(vec!["app.contract".into()]))
    );
    let other = contract::compile("component App\n  view\n    text \"other\"\n").unwrap();
    let mut wrong = Interim::from_plan(
        &other.encode(),
        9,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::CORE,
    )
    .unwrap();
    assert!(wrong
        .development_sites(&table)
        .unwrap_err()
        .contains("plan digest mismatch"));
}

#[test]
fn basename_entry_with_import_answers_a_relative_site() {
    const CHILD: &str = "EXACT_BASENAME_SITE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/counter");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "basename_entry_with_import_answers_a_relative_site",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .current_dir(directory)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let mut e = Interim::new(std::path::Path::new("app.contract"), 7).unwrap();
    e.open("/").unwrap();
    e.open("/counter").unwrap();
    let r = e.take_revision().unwrap().unwrap();
    for node in &r.nodes {
        assert!(matches!(
            e.sync(Question::Site { node: node.node }),
            Ok(Answered::Site(_))
        ));
    }
    let Answered::Texts(files) = e.sync(Question::Sources).unwrap() else {
        panic!("missing sources")
    };
    assert!(!files.is_empty());
    assert!(files.iter().all(|f| !std::path::Path::new(f).is_absolute()));
}

#[test]
fn readme_describes_the_delivered_table_and_current_link_check() {
    let readme = include_str!("../README.md");
    for fact in [
        "Interim::development_sites(&mut self, bytes: &[u8])",
        "surface_answer",
        "`runner/src/runner/links.rs`",
        "Core passes the absence check",
    ] {
        assert!(readme.contains(fact), "README omits {fact}");
    }
}

#[cfg(exact_native)]
#[test]
fn image_publication_at_posting() {
    use exact_engine_images::Imaged;
    use exact_engine_interim::CapturedInputs;
    use exact_scene::Target;
    use exact_scene_images::FieldHints;

    const SAMPLE: &str = "q7Z";
    let plan = contract::compile(
        r#"component App
  state saved = "old"
  state concealed = false
  action save(value: string)
    saved = value
  action toggle
    concealed = !concealed
  view
    column
      input type=(concealed ? "password" : "text") value=saved input=save keydown=save testId="editor" aria-label="Editor"
      button "Toggle" press=toggle testId="toggle"
"#,
    )
    .unwrap()
    .encode();

    for key_input in [false, true] {
        let mut engine = Interim::<CapturedInputs<false, true>>::from_captured_plan::<false>(
            &plan,
            7,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            Links::ALL,
        )
        .unwrap();
        engine.install_field_policy();
        engine.install_key_receiver();
        engine.open("/").unwrap();
        let mut image = Imaged::new(engine, 7).unwrap();
        let publish = |image: &mut Imaged<_>| {
            let revision = image.take_revision().unwrap().unwrap();
            let h = revision.header;
            assert_eq!(
                image.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
        };
        publish(&mut image);
        let find = |image: &mut Imaged<_>, id| {
            let Answered::Node(Some(node)) = image.sync(Question::Find { test_id: id }).unwrap()
            else {
                panic!("mounted target");
            };
            node
        };
        let editor = find(&mut image, "editor".into());
        let toggle = find(&mut image, "toggle".into());
        let initial = image.scene.producer.snapshot();
        let target = Target::new(
            initial.header.revision,
            editor,
            initial.item(editor).unwrap().node.generation,
        );
        let shown = image.shown_identity();
        let press = Event::Press { node: toggle };
        assert_eq!(image.post(press.clone()), Verdict::Queued);
        assert_eq!(image.run(), Verdict::Accepted);
        publish(&mut image);
        assert_ne!(
            image
                .scene
                .producer
                .snapshot()
                .row::<FieldHints>(editor)
                .unwrap()
                .0
                .secure,
            0
        );
        assert_eq!(image.post(press), Verdict::Queued);
        let input = if key_input {
            ShownInput::key(target, format!("{SAMPLE}\nKeyA\nfalse\nfalse"), false)
        } else {
            ShownInput::text(editor, SAMPLE.into(), false)
        };
        assert_eq!(
            image.post_shown(shown, target.revision, target.generation, input),
            Verdict::Queued
        );
        assert_eq!(image.run(), Verdict::Accepted);
        publish(&mut image);
        assert_eq!(
            image
                .scene
                .producer
                .snapshot()
                .row::<FieldHints>(editor)
                .unwrap()
                .0
                .secure,
            0
        );
        assert_eq!(image.run(), Verdict::Accepted);
        let turn = image.turns(0).pop().unwrap();
        assert_eq!(turn.writes[0].value, "\"q7Z\"");
        assert_eq!(
            serde_json::to_string(&turn.cause).unwrap().contains(SAMPLE),
            !key_input
        );
    }
}

#[test]
fn composition_end_dropped_on_newer_revision_or_disabled_field_releases_authority() {
    const SOURCE: &str = r#"component App
  state draft = "start"
  state label = "a"
  state off = false
  action edit(v: string)
    draft = v
  action bump
    label = "b"
  action toggle
    off = not off
  view
    column
      input value=draft disabled=off input=edit testId="field" aria-label="Draft"
      button "Bump" press=bump testId="bump"
      button "Toggle" press=toggle testId="toggle"
      text label
"#;
    let field_text = |r: &Revision, n: u32| -> Option<String> {
        let row = r.texts.iter().find(|t| t.node == n)?;
        let range = row.text_offset as usize..(row.text_offset + row.text_count) as usize;
        Some(String::from_utf8(r.utf8[range].to_vec()).unwrap())
    };
    let send_obs = |e: &mut Interim,
                    r: &Revision,
                    node: u32,
                    g: u32,
                    interaction: u32,
                    kind: Observed,
                    phase: Phase,
                    value: &str| {
        let bytes = value.as_bytes().to_vec();
        let mut record = Observation::new(
            r.header.session,
            r.header.revision,
            r.header.generation,
            node,
            g,
            interaction,
            kind as u32,
            phase as u32,
        );
        record.value_count = bytes.len() as u32;
        e.post(Event::Observed {
            record,
            value: bytes,
        });
        e.run()
    };

    let mut e = engine(SOURCE);
    e.open("/").unwrap();
    let field = find(&mut e, "field");
    let bump = find(&mut e, "bump");
    let toggle = find(&mut e, "toggle");
    let r1 = e.take_revision().unwrap().unwrap();
    let field_gen = r1
        .nodes
        .iter()
        .find(|x| x.node == field)
        .unwrap()
        .generation;
    assert_eq!(e.acknowledge(ack(&r1)), Verdict::Accepted);

    // (a) Newer revision publishes while composition is open; prior-revision completion drops and retires.
    assert_eq!(
        send_obs(
            &mut e,
            &r1,
            field,
            field_gen,
            1,
            Observed::Composition,
            Phase::Began,
            ""
        ),
        Verdict::Accepted
    );
    e.post(Event::Press { node: bump });
    assert_eq!(e.run(), Verdict::Accepted);
    let r2 = e.take_revision().unwrap().unwrap();
    assert_eq!(e.acknowledge(ack(&r2)), Verdict::Accepted);
    assert_eq!(
        send_obs(
            &mut e,
            &r1,
            field,
            field_gen,
            1,
            Observed::Composition,
            Phase::Completed,
            "done"
        ),
        Verdict::Dropped
    );
    assert_eq!(
        send_obs(
            &mut e,
            &r2,
            field,
            field_gen,
            2,
            Observed::Value,
            Phase::Completed,
            "after-prior"
        ),
        Verdict::Accepted
    );
    let r3 = e.take_revision().unwrap().unwrap();
    assert_eq!(field_text(&r3, field).as_deref(), Some("after-prior"));
    assert_eq!(e.acknowledge(ack(&r3)), Verdict::Accepted);

    // (b) Field becomes disabled while composition is open; dropped cancellation retires it.
    assert_eq!(
        send_obs(
            &mut e,
            &r3,
            field,
            field_gen,
            3,
            Observed::Composition,
            Phase::Began,
            ""
        ),
        Verdict::Accepted
    );
    e.post(Event::Press { node: toggle });
    assert_eq!(e.run(), Verdict::Accepted);
    let r4 = e.take_revision().unwrap().unwrap();
    assert_eq!(e.acknowledge(ack(&r4)), Verdict::Accepted);
    assert_eq!(
        send_obs(
            &mut e,
            &r4,
            field,
            field_gen,
            3,
            Observed::Composition,
            Phase::Cancelled,
            ""
        ),
        Verdict::Dropped
    );
    e.post(Event::Press { node: toggle });
    assert_eq!(e.run(), Verdict::Accepted);
    let r5 = e.take_revision().unwrap().unwrap();
    assert_eq!(e.acknowledge(ack(&r5)), Verdict::Accepted);
    assert_eq!(
        send_obs(
            &mut e,
            &r5,
            field,
            field_gen,
            4,
            Observed::Value,
            Phase::Completed,
            "re-enabled"
        ),
        Verdict::Accepted
    );
    let r6 = e.take_revision().unwrap().unwrap();
    assert_eq!(field_text(&r6, field).as_deref(), Some("re-enabled"));
}

#[test]
fn composition_preserves_held_text_across_empty_transitions_and_unrelated_edits() {
    // Case 1: non-empty "hello" -> "" mid-composition must keep "hello" with no Text removal.
    {
        let mut e = engine(concat!(
            "component App\n",
            "  state draft = \"hello\"\n",
            "  state note = \"a\"\n",
            "  action edit(v: string)\n",
            "    draft = v\n",
            "  action clear\n",
            "    draft = \"\"\n",
            "  action bump\n",
            "    note = \"b\"\n",
            "  view\n",
            "    column\n",
            "      input value=draft input=edit testId=\"field\" aria-label=\"Draft\"\n",
            "      button press=clear testId=\"clear\"\n",
            "        text \"Clear\"\n",
            "      button press=bump testId=\"bump\"\n",
            "        text note\n",
        ));
        e.open("/").unwrap();
        let field = find(&mut e, "field");
        let clear = find(&mut e, "clear");
        let bump = find(&mut e, "bump");
        let first = e.take_revision().unwrap().unwrap();
        let mut shown = Snapshot::default();
        shown.apply(&first).unwrap();
        e.acknowledge(ack(&first));
        assert_eq!(
            shown
                .row::<exact_scene::Text>(field)
                .map(|(_, s)| s.as_str()),
            Some("hello")
        );

        observe(
            &mut e,
            &first,
            field,
            Observed::Composition,
            Phase::Began,
            "",
        );
        assert_eq!(e.run(), Verdict::Accepted);

        // Clearing draft to "" while composing must neither remove Text nor clear Host::walk.
        e.post(Event::Press { node: clear });
        assert_eq!(e.run(), Verdict::Accepted);
        assert!(
            e.take_revision().unwrap().is_none(),
            "clearing kernel value while composing must not emit a Text removal revision"
        );
        assert_eq!(
            e.walk()
                .unwrap()
                .unwrap()
                .sides
                .texts
                .get(&u64::from(field))
                .map(|(_, s)| s.as_str()),
            Some("hello")
        );

        // An unrelated edit while composing must not emit a spurious Text row for the composing field.
        e.post(Event::Press { node: bump });
        assert_eq!(e.run(), Verdict::Accepted);
        let unrelated = e.take_revision().unwrap().unwrap();
        assert!(!unrelated.texts.iter().any(|t| t.node == field));
        assert!(!unrelated
            .removals
            .iter()
            .any(|r| r.table == exact_scene::Table::Text as u32 && r.key == u64::from(field)));
        shown.apply(&unrelated).unwrap();
        e.acknowledge(ack(&unrelated));
        assert_eq!(
            shown
                .row::<exact_scene::Text>(field)
                .map(|(_, s)| s.as_str()),
            Some("hello")
        );

        // Cancelling composition releases the empty kernel value and removes the Text row.
        let cancel = Observation {
            session: 7,
            revision: unrelated.header.revision,
            generation: 1,
            node: field,
            node_generation: shown.item(field).unwrap().node.generation,
            interaction: 3,
            kind: Observed::Composition as u32,
            phase: Phase::Cancelled as u32,
            value_offset: 0,
            value_count: 0,
        };
        assert_eq!(
            e.post(Event::Observed {
                record: cancel,
                value: vec![]
            }),
            Verdict::Queued
        );
        assert_eq!(e.run(), Verdict::Accepted);
        let released = e.take_revision().unwrap().unwrap();
        shown.apply(&released).unwrap();
        assert!(shown.row::<exact_scene::Text>(field).is_none());
        assert_eq!(Some(shown.tables()), e.walk().unwrap());
    }

    // Case 2: empty "" -> "draft" mid-composition must omit Text row and publish no revision.
    {
        let mut e = engine(concat!(
            "component App\n",
            "  state draft = \"\"\n",
            "  state note = \"a\"\n",
            "  action edit(v: string)\n",
            "    draft = v\n",
            "  action fill\n",
            "    draft = \"draft\"\n",
            "  action bump\n",
            "    note = \"b\"\n",
            "  view\n",
            "    column\n",
            "      input value=draft input=edit testId=\"field\" aria-label=\"Draft\"\n",
            "      button press=fill testId=\"fill\"\n",
            "        text \"Fill\"\n",
            "      button press=bump testId=\"bump\"\n",
            "        text note\n",
        ));
        e.open("/").unwrap();
        let field = find(&mut e, "field");
        let fill = find(&mut e, "fill");
        let bump = find(&mut e, "bump");
        let first = e.take_revision().unwrap().unwrap();
        let mut shown = Snapshot::default();
        shown.apply(&first).unwrap();
        e.acknowledge(ack(&first));
        assert!(shown.row::<exact_scene::Text>(field).is_none());

        observe(
            &mut e,
            &first,
            field,
            Observed::Composition,
            Phase::Began,
            "",
        );
        assert_eq!(e.run(), Verdict::Accepted);

        // Writing "draft" while composing over "" must emit no revision and no empty Text row.
        e.post(Event::Press { node: fill });
        assert_eq!(e.run(), Verdict::Accepted);
        assert!(
            e.take_revision().unwrap().is_none(),
            "spurious empty Text row must not be published when composition started empty"
        );
        assert!(
            !e.walk()
                .unwrap()
                .unwrap()
                .sides
                .texts
                .contains_key(&u64::from(field)),
            "Host::walk must omit empty kept composition text"
        );

        // An unrelated edit while composing over "" emits no Text row for the composing field.
        e.post(Event::Press { node: bump });
        assert_eq!(e.run(), Verdict::Accepted);
        let unrelated = e.take_revision().unwrap().unwrap();
        assert!(!unrelated.texts.iter().any(|t| t.node == field));
        shown.apply(&unrelated).unwrap();
        e.acknowledge(ack(&unrelated));

        // Cancelling composition publishes the pending "draft" text.
        let cancel = Observation {
            session: 7,
            revision: unrelated.header.revision,
            generation: 1,
            node: field,
            node_generation: shown.item(field).unwrap().node.generation,
            interaction: 3,
            kind: Observed::Composition as u32,
            phase: Phase::Cancelled as u32,
            value_offset: 0,
            value_count: 0,
        };
        assert_eq!(
            e.post(Event::Observed {
                record: cancel,
                value: vec![]
            }),
            Verdict::Queued
        );
        assert_eq!(e.run(), Verdict::Accepted);
        let released = e.take_revision().unwrap().unwrap();
        shown.apply(&released).unwrap();
        assert_eq!(
            shown
                .row::<exact_scene::Text>(field)
                .map(|(_, s)| s.as_str()),
            Some("draft")
        );
        assert_eq!(Some(shown.tables()), e.walk().unwrap());
    }
}
