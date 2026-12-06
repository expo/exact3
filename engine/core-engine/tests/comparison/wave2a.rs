use super::*;
use contract_difftest::script::Event as CaseEvent;

#[test]
fn state_inputs_late_slots_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let plan = contract::compile_path(&root.join("web-fixture/state-inputs/app.contract")).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "web-fixture/state-inputs: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "state-inputs open: {:?}", run.other);

    for (label, ev) in [
        ("toggle-off", CaseEvent::Tap("toggle".into())),
        ("toggle-on", CaseEvent::Tap("toggle".into())),
        ("reload", CaseEvent::Tap("reload".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "state-inputs {label}: {:?}", run.other);
    }

    // Chained late slots reading earlier root slots, derives, and earlier late slots.
    let source = r#"
component App
  state base = 2
  derive doubled = base * 10
  action bump
    base = base + 1
  view
    column
      text `${base}-${doubled}` testId="root"
      Child(start=doubled, label=`v${base}`)
      button press=bump testId="bump"
        text "Bump"

component Child
  props
    start: number
    label: string
  state mine = start + 1
  state tag = `${label}/${mine}`
  action inc
    mine = mine + 1
  view
    column
      text `${mine} ${tag} ${start}` testId="child"
      button press=inc testId="inc"
        text "Inc"
"#;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "chained late slots: {missing:?}");
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "chained open: {:?}", run.other);
    for (label, ev) in [
        ("bump", CaseEvent::Tap("bump".into())),
        ("inc", CaseEvent::Tap("inc".into())),
        ("bump-2", CaseEvent::Tap("bump".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "chained {label}: {:?}", run.other);
    }
}

#[test]
fn studio_auto_fill_rem_grid_matches_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    for file in ["studio/app.contract", "studio/whole.contract"] {
        let plan = contract::compile_path(&root.join(file)).unwrap();
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{file}: {missing:?}");
    }

    let plan = contract::compile_path(&root.join("studio/app.contract")).unwrap();
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "studio open: {:?}", run.other);

    // Direct auto-fill and auto-fit grids with rem and px tracks across viewport & font resizes.
    let source = r#"
component App
  view
    column gap=12 padding=8
      column display="grid" grid-template-columns="repeat(auto-fill, minmax(16rem, 1fr))" gap=12 testId="fill"
        view height=40 testId="a1"
        view height=40 testId="a2"
        view height=40 testId="a3"
        view height=40 testId="a4"
        view height=40 testId="a5"
      column display="grid" grid-template-columns="repeat(auto-fit, minmax(100px, 1fr))" gap=8 testId="fit"
        view height=30 testId="b1"
        view height=30 testId="b2"
"#;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "auto-repeat grid: {missing:?}");
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "grid open 320@16: {:?}", run.other);

    for (label, vp) in [
        (
            "wide-900-16",
            Viewport {
                width: 900.,
                height: 640.,
                font: 16.,
            },
        ),
        (
            "wide-900-20",
            Viewport {
                width: 900.,
                height: 640.,
                font: 20.,
            },
        ),
        (
            "narrow-280-16",
            Viewport {
                width: 280.,
                height: 640.,
                font: 16.,
            },
        ),
    ] {
        let verdicts = (core.engine.resize(vp), interim.engine.resize(vp));
        run.compare(label, "resize verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "grid {label}: {:?}", run.other);
    }
}

#[cfg(exact_canvas_images)]
#[test]
fn forma_starter_unsized_symbol_image_matches_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let plan = contract::compile_path(&root.join("forma-starter/app.contract")).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "forma-starter: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "forma-starter open: {:?}", run.other);

    for (label, ev) in [
        ("press-primary", CaseEvent::Tap("starter-primary".into())),
        ("press-icon", CaseEvent::Tap("starter-icon".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(
            run.other.is_none(),
            "forma-starter {label}: {:?}",
            run.other
        );
    }
}

#[cfg(exact_canvas_images)]
#[test]
fn replaced_image_intrinsics_match_interim() {
    let source = r#"
component App
  view
    column gap=8 align-items="start"
      image "assets/a.png" testId="img-auto"
      image "assets/b.png" width=80 testId="img-w"
      image "assets/c.png" height=60 testId="img-h"
      image "assets/d.png" width=80 height=40 testId="img-both"
      view width=200
        image "assets/e.png" testId="img-in-block"
      row gap=8
        image "assets/f.png" width=40 testId="img-in-row"
"#;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "replaced images: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "images unloaded: {:?}", run.other);

    let find_both = |core: &mut Host<CoreEngine>, interim: &mut Host<Interim>, id: &str| {
        let q = Question::Find { test_id: id.into() };
        let Answered::Node(Some(c)) = core.engine.sync(q.clone()).unwrap() else {
            panic!("missing core node {id}");
        };
        let Answered::Node(Some(i)) = interim.engine.sync(q).unwrap() else {
            panic!("missing interim node {id}");
        };
        (c, i)
    };

    let set_both = |core: &mut Host<CoreEngine>,
                    interim: &mut Host<Interim>,
                    id: &str,
                    size: Option<(f32, f32)>| {
        let (cn, in_) = find_both(core, interim, id);
        assert_eq!(core.engine.set_image_intrinsic(cn, size), Verdict::Accepted);
        assert_eq!(
            interim.engine.image_turn(
                Cause::Event(Event::Observed {
                    record: exact_scene::Observation::default(),
                    value: Vec::new(),
                }),
                |kernel| {
                    kernel.set_intrinsic_size(in_, size).unwrap();
                    Verdict::Accepted
                },
            ),
            Verdict::Accepted
        );
    };

    for id in [
        "img-auto",
        "img-w",
        "img-h",
        "img-both",
        "img-in-block",
        "img-in-row",
    ] {
        set_both(&mut core, &mut interim, id, Some((320., 120.)));
    }
    core.receive().unwrap();
    interim.receive().unwrap();
    assert_eq!(
        frames_by_path(&core.scene),
        frames_by_path(&interim.scene),
        "loaded replaced image frames must match interim pixel-for-pixel"
    );

    // Verify exact expected aspect-ratio dimensions directly on core's published frames.
    for (id, expected) in [
        ("img-auto", (320., 120.)),
        ("img-w", (80., 30.)),
        ("img-h", (160., 60.)),
        ("img-both", (80., 40.)),
        ("img-in-block", (320., 120.)),
        ("img-in-row", (40., 15.)),
    ] {
        let (cn, _) = find_both(&mut core, &mut interim, id);
        let node = &core.scene.item(cn).unwrap().node;
        assert_eq!(
            (node.width, node.height),
            expected,
            "image {id} loaded size"
        );
    }

    // Clear back to None -> 0x0 / definite axis only, matching interim.
    set_both(&mut core, &mut interim, "img-auto", None);
    set_both(&mut core, &mut interim, "img-w", None);
    core.receive().unwrap();
    interim.receive().unwrap();
    assert_eq!(
        frames_by_path(&core.scene),
        frames_by_path(&interim.scene),
        "cleared replaced image frames must match interim pixel-for-pixel"
    );
    let (cn, _) = find_both(&mut core, &mut interim, "img-auto");
    let node = &core.scene.item(cn).unwrap().node;
    assert_eq!((node.width, node.height), (0., 0.));
}
