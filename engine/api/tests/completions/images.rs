use super::harness::*;
use super::image_scene::{ImageScene, Imaged};
#[cfg(exact_native)]
use exact_core_engine::CoreEngine;
use exact_engine_api::*;
use exact_image_api::*;
use exact_scene_images::{ImageSource, Snapshot};

const SOURCE: &str = r#"component App
  state identity = 1
  state count = 0
  state draft = "start"
  state visible = true
  action add
    count = count + 1
  action hide
    visible = false
  view
    column testId="root"
      button press=add testId="add"
        text "Add"
      button press=hide testId="hide"
        text "Hide"
      if visible
        image "https://door.example/image" testId="image"
      text `${count}`
"#;
fn present(e: &mut Imaged, s: &mut Snapshot) {
    while let Some(r) = e.take_revision().unwrap() {
        s.apply(&r).unwrap();
        assert_eq!(
            e.acknowledge(Acknowledgement::new(
                r.header.session,
                r.header.revision,
                r.header.generation
            )),
            Verdict::Accepted
        );
    }
}
fn report(e: &mut Imaged, s: &Snapshot) -> ImageSize {
    let node = node(&mut e.engine, "image");
    ImageSize {
        session: s.header.session,
        revision: s.header.revision,
        node,
        generation: s.item(node).unwrap().node.generation,
        source: s.row::<ImageSource>(node).unwrap().1.clone(),
        width: 40.,
        height: 20.,
    }
}
fn sizes(fault: usize, bypass: bool) -> Result<(), String> {
    let mut base = interim(SOURCE, 7);
    base.open("/").unwrap();
    let mut e = Imaged::new(base, 7).unwrap();
    let mut shown = Snapshot::default();
    present(&mut e, &mut shown);
    let valid = report(&mut e, &shown);
    let mut bad = valid.clone();
    match fault {
        0 => bad.session += 1,
        1 => bad.generation += 1,
        2 => {
            assert_eq!(press(&mut e.engine, "hide"), Verdict::Accepted);
            present(&mut e, &mut shown);
        }
        3 => bad.source.push_str("/replaced"),
        4 => bad.revision += 1,
        _ => unreachable!(),
    }
    let state = Inspect::state(&e.engine);
    let scene = format!("{shown:?}");
    let verdict = e.image_sizes(&[if bypass { valid } else { bad }]);
    present(&mut e, &mut shown);
    if verdict == Verdict::Accepted {
        return Err("stale image was accepted".into());
    }
    if state != Inspect::state(&e.engine) {
        return Err("image refusal changed state".into());
    }
    if scene != format!("{shown:?}") {
        return Err("image refusal changed scene or revision".into());
    }
    let from = shown.header.revision;
    assert_eq!(press(&mut e.engine, "add"), Verdict::Accepted);
    present(&mut e, &mut shown);
    assert!(shown.header.revision > from);
    Ok(())
}
#[test]
pub(super) fn completion_image_observations_compare_identity_and_keep_the_session_usable() {
    for fault in 0..5 {
        sizes(fault, false).unwrap();
    }
    for fault in [0, 1, 3, 4] {
        assert!(sizes(fault, true).is_err());
    }
    // Dimensions are an idempotent observation, not a one-shot reply. The second creates
    // neither a turn nor a new revision.
    let mut base = interim(SOURCE, 7);
    base.open("/").unwrap();
    let mut e = Imaged::new(base, 7).unwrap();
    let mut shown = Snapshot::default();
    present(&mut e, &mut shown);
    let value = report(&mut e, &shown);
    assert_eq!(
        e.image_sizes(std::slice::from_ref(&value)),
        Verdict::Accepted
    );
    present(&mut e, &mut shown);
    let before = (
        e.turns(0).len(),
        format!("{shown:?}"),
        Inspect::state(&e.engine),
    );
    assert_eq!(e.image_sizes(&[value]), Verdict::Idle);
    present(&mut e, &mut shown);
    assert_eq!(
        before,
        (
            e.turns(0).len(),
            format!("{shown:?}"),
            Inspect::state(&e.engine)
        )
    );
}

#[test]
fn apple_image_target_resolves_against_its_own_publication() {
    use exact_scene::Target;

    let source = format!(
        "{}      image \"https://door.example/image\"\n",
        super::harness::SOURCE
    );
    let mut engine = captured::<false, true>(&source, 7);
    engine.open("/").unwrap();
    let mut images = ImageScene::new(7).unwrap();
    let revision = images.take(&mut engine).unwrap().unwrap();
    let header = revision.header;
    assert_eq!(
        images.acknowledge(Acknowledgement::new(
            header.session,
            header.revision,
            header.generation,
        )),
        Verdict::Accepted
    );
    let mut target = |id| {
        let node = node(&mut engine, id);
        Target::new(
            header.revision,
            node,
            images
                .producer
                .snapshot()
                .item(node)
                .unwrap()
                .node
                .generation,
        )
    };
    let add = target("add");
    let abort = target("abort");
    let field = target("field");
    let identity = engine.shown_identity();
    let press = Event::Press { node: add.node };
    let before = engine.turns(0);

    // Using the core publisher for the same input drops a valid companion target.
    assert_eq!(
        engine.post_shown(identity, add.revision, add.generation, press.clone()),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Dropped);
    assert_eq!(engine.turns(0), before);

    let mut foreign = captured::<false, true>(SOURCE, 8);
    let mut reopened = captured::<false, true>(SOURCE, 7);
    for (identity, target, expected) in [
        (foreign.shown_identity(), add, Verdict::WrongSession),
        (reopened.shown_identity(), add, Verdict::StaleGeneration),
        (
            identity,
            Target::new(add.revision + 1, add.node, add.generation),
            Verdict::Dropped,
        ),
        (
            identity,
            Target::new(add.revision, add.node, add.generation + 1),
            Verdict::Dropped,
        ),
    ] {
        assert_eq!(
            images.dispatch_shown(&mut engine, identity, target, press.clone()),
            expected
        );
        assert_eq!(engine.turns(0), before);
        assert!(images.take(&mut engine).unwrap().is_none());
    }

    let hide = node(&mut engine, "hide");
    assert_eq!(engine.post(Event::Press { node: hide }), Verdict::Queued);
    assert_eq!(
        images.dispatch_shown(&mut engine, identity, add, press.clone()),
        Verdict::OutOfOrder
    );
    assert_eq!(engine.turns(0), before);
    assert_eq!(engine.run(), Verdict::Accepted);
    let before = engine.turns(0);
    let text = Event::Text {
        node: field.node,
        text: "Late".into(),
    };
    assert_eq!(
        images.dispatch_shown(&mut engine, identity, field, text),
        Verdict::Dropped
    );
    assert_eq!(engine.turns(0), before);
    assert_eq!(engine.state(&["draft".into()]).unwrap(), [r#""start""#]);

    let before_state = engine.state(&["identity".into()]).unwrap();
    let failed = images.take(&mut engine).unwrap().unwrap();
    let h = failed.header;
    assert_eq!(
        images.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    assert_eq!(
        images.dispatch_shown(
            &mut engine,
            identity,
            abort,
            Event::Press { node: abort.node }
        ),
        Verdict::CommitRefused
    );
    assert_eq!(engine.state(&["identity".into()]).unwrap(), before_state);
    assert!(images.take(&mut engine).unwrap().is_none());

    let before = engine.turns(0).len();
    assert_eq!(
        images.dispatch_shown(&mut engine, identity, add, press.clone()),
        Verdict::Accepted
    );
    assert_eq!(engine.turns(0).len(), before + 1);
    assert_eq!(engine.turns(before as u64)[0].cause, Cause::Event(press));
    assert_eq!(engine.state(&["count".into()]).unwrap(), ["1"]);
    let next = images.take(&mut engine).unwrap().unwrap();
    assert_eq!(next.header.revision, h.revision + 1);
    let mut applied = exact_scene_images::Snapshot::default();
    for revision in [revision, failed, next] {
        applied.apply(&revision).unwrap();
    }
    let shown = node(&mut engine, "state");
    let (_, value) = applied.row::<exact_scene_images::Text>(shown).unwrap();
    assert!(
        value.starts_with("1|1|start|false|"),
        "companion published {value}"
    );

    // The core identity and node are current. Only the publisher can refuse this revision.
    let future = Target::new(applied.header.revision + 1, add.node, add.generation);
    let press = Event::Press { node: add.node };
    let before = engine.turns(0);
    assert_eq!(
        images.dispatch_shown(&mut engine, identity, future, press.clone()),
        Verdict::Dropped
    );
    assert_eq!(engine.turns(0), before);
    assert_eq!(engine.state(&["count".into()]).unwrap(), ["1"]);
    assert_eq!(
        engine.dispatch_published_shown(identity, future, press, |_, _| true),
        Verdict::Accepted
    );
    assert_eq!(engine.turns(0).len(), before.len() + 1);
    assert_eq!(engine.state(&["count".into()]).unwrap(), ["2"]);
}

#[test]
fn a_foreign_image_companion_cannot_dispatch_a_current_core_identity() {
    use exact_scene::Target;

    fn check(skip_companion_session: bool) -> Result<(), (Verdict, usize, Vec<String>)> {
        let mut engine = captured::<false, true>(SOURCE, 7);
        engine.open("/").unwrap();
        let node = node(&mut engine, "add");
        let identity = engine.shown_identity();
        let mut images = ImageScene::new(8).unwrap();
        let header = images.take(&mut engine).unwrap().unwrap().header;
        assert_eq!(header.session, 8);
        let shown = images.producer.snapshot();
        let generation = shown.item(node).unwrap().node.generation;
        let target = Target::new(header.revision, node, generation);
        let press = Event::Press { node };
        let before = engine.turns(0).len();

        let verdict = if skip_companion_session {
            engine.dispatch_published_shown(identity, target, press, |engine, target| {
                images.target(engine, target)
            })
        } else {
            images.dispatch_shown(&mut engine, identity, target, press)
        };
        let turns = engine.turns(0).len() - before;
        let count = engine.state(&["count".into()]).unwrap();
        if verdict == Verdict::WrongSession && turns == 0 && count == ["0"] {
            Ok(())
        } else {
            Err((verdict, turns, count))
        }
    }

    assert_eq!(check(false), Ok(()));
    assert_eq!(check(true), Err((Verdict::Accepted, 1, vec!["1".into()])));
}

#[cfg(exact_native)]
const NATIVE_COVER: &str = r#"component App
  state count = 0
  state covered = false
  action add
    count = count + 1
  action cover
    covered = true
  view
    main navigationKey="root"
      column navigationKey="1" navigationBar=(covered ? "auto" : "none")
        header
          button "Add" press=add testId="add"
        button "Cover" press=cover testId="cover"
"#;

#[cfg(exact_native)]
fn cover_target(engine: &mut CoreEngine) -> (ImageScene, exact_scene::Target) {
    engine.open("/").unwrap();
    let mut images = ImageScene::new(7).unwrap();
    let header = images.take(engine).unwrap().unwrap().header;
    assert_eq!(
        images.acknowledge(Acknowledgement::new(7, header.revision, header.generation)),
        Verdict::Accepted
    );
    let node = node(engine, "add");
    let shown = images.producer.snapshot();
    let generation = shown.item(node).unwrap().node.generation;
    let held = exact_scene::Target::new(header.revision, node, generation);
    assert!(images.target(engine, held));
    assert_eq!(press(engine, "cover"), Verdict::Accepted);
    (images, held)
}

#[cfg(exact_native)]
#[test]
fn a_live_companion_target_reflects_its_native_header_cover() {
    let mut engine = captured::<false, true>(NATIVE_COVER, 7);
    let (images, target) = cover_target(&mut engine);
    let identity = engine.shown_identity();
    let event = Event::Press { node: target.node };
    let turns = engine.turns(0);
    assert_eq!(
        images.dispatch_shown(&mut engine, identity, target, event),
        Verdict::Dropped
    );
    assert_eq!(engine.turns(0), turns);
    assert_eq!(engine.state(&["count".into()]).unwrap(), ["0"]);

    let mut rebuilt = ImageScene::new(7).unwrap();
    let header = rebuilt.take(&mut engine).unwrap().unwrap().header;
    assert!(rebuilt.producer.snapshot().inert(target.node));
    assert!(!rebuilt.target(
        &engine,
        exact_scene::Target::new(header.revision, target.node, target.generation)
    ));
}

#[test]
fn a_size_report_names_its_image_publication_construction() {
    let published = || {
        let mut base = interim(SOURCE, 7);
        base.open("/").unwrap();
        let mut engine = Imaged::new(base, 7).unwrap();
        let mut shown = Snapshot::default();
        present(&mut engine, &mut shown);
        let size = report(&mut engine, &shown);
        let scope = engine.scene.size_scope();
        (engine, shown, scope, size)
    };
    let (original, _, old_scope, old) = published();
    let (mut replacement, mut shown, current_scope, mut current) = published();
    assert_eq!(old, current, "all numeric fields and the source are reused");
    current.width = 80.;
    assert_eq!(
        replacement.image_sizes_scoped(&current_scope, &[current]),
        Verdict::Accepted
    );
    present(&mut replacement, &mut shown);
    let before = Inspect::state(&replacement.engine);
    let held = format!("{shown:?}");
    drop(original);
    assert_eq!(
        replacement.image_sizes_scoped(&old_scope, std::slice::from_ref(&old)),
        Verdict::StaleGeneration
    );
    assert_eq!(Inspect::state(&replacement.engine), before);
    present(&mut replacement, &mut shown);
    assert_eq!(format!("{shown:?}"), held);
    assert_eq!(
        replacement.image_sizes_scoped(&current_scope, &[old]),
        Verdict::Accepted,
        "the unscoped fields would name the replacement image"
    );
}

#[cfg(debug_assertions)]
#[test]
fn size_report_scope_admission_reads_one_identity_per_batch() {
    for retained in [8, 64] {
        let source = format!("{SOURCE}{}", "      text \"retained\"\n".repeat(retained));
        let mut base = interim(&source, 7);
        base.open("/").unwrap();
        let mut engine = Imaged::new(base, 7).unwrap();
        let mut shown = Snapshot::default();
        present(&mut engine, &mut shown);
        let value = report(&mut engine, &shown);
        let scope = engine.scene.size_scope();
        let reports = [value.clone(), value];
        assert_eq!(
            engine.image_sizes_scoped(&scope, &reports),
            Verdict::Accepted
        );
        assert_eq!(engine.scene.take_size_scope_reads(), 1);
        for seeded in [false, true] {
            let start = std::time::Instant::now();
            let verdict = if seeded {
                engine
                    .scene
                    .seed_second_size_scope_read(&mut engine.engine, &scope, &reports)
            } else {
                engine.image_sizes_scoped(&scope, &reports)
            };
            assert_eq!(verdict, Verdict::Idle);
            let reads = engine.scene.take_size_scope_reads();
            println!(
                "{retained} retained, seed {seeded}: {reads} scope reads in {:?}",
                start.elapsed()
            );
            assert_eq!(reads <= 1, !seeded);
        }
    }
}
