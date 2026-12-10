mod support;
use exact_scene::*;
use support::*;

#[test]
fn a_scroll_descendant_carries_its_clip() {
    let runner = source("component Clipped\n  view\n    column\n      scroll width=100 height=50\n        text \"Inside\"\n      text \"Sibling\"\n");
    let output = exact_painted::read(runner.snapshot()).unwrap();
    let inside = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Inside"))
        .unwrap();
    assert_eq!(
        inside.clip,
        exact_painted::Clip::Rectangle((0., 0., 100., 50.))
    );
}

fn check_clips(s: &Snapshot, output: &exact_painted::Read) -> Result<(), String> {
    use exact_painted::Clip;
    for item in &output.display {
        let expected = s.scroll_clip(item.node).map_or(Clip::Unclipped, Clip::Rectangle);
        if item.clip != expected {
            return Err(format!("clip differs for {}", item.node));
        }
    }
    Ok(())
}

#[test]
fn scroll_fixture_keeps_items_outside_their_clip() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../contract/corpus/scroll.contract");
    let input = std::fs::read_to_string(path)
        .unwrap()
        .replace(" scroll-behavior=\"smooth\"", "");
    let mut runner = source(&input);
    let s = runner.snapshot().clone();
    let output = exact_painted::read(&s).unwrap();
    check_clips(&s, &output).unwrap();
    assert_eq!(s.tables().sides.clips.len(), 1);
    let outside = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Row 39"))
        .unwrap();
    let exact_painted::Clip::Rectangle((_, y, _, h)) = outside.clip else {
        panic!("clip")
    };
    assert!(outside.rectangle.1 >= y + h);
    assert!(
        output
            .display
            .iter()
            .find(|d| d.text.as_deref() == Some("Below 0"))
            .unwrap()
            .clip
            == exact_painted::Clip::Unclipped
    );
    press(&mut runner, "above");
    let after = exact_painted::read(runner.snapshot()).unwrap();
    assert_eq!(after.display, output.display, "scrollTop intent is not an observed offset");
}

const NESTED: &str = "component Nested\n  view\n    column padding=12\n      scroll width=100 height=50\n        column padding=20\n          scroll width=100 height=80\n            text \"Nested\"\n      text \"Sibling\"\n";

#[test]
fn nested_clips_intersect_and_do_not_reach_siblings() {
    let runner = source(NESTED);
    let s = runner.snapshot();
    let output = exact_painted::read(s).unwrap();
    check_clips(s, &output).unwrap();
    let nested = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Nested"))
        .unwrap();
    assert_eq!(
        nested.clip,
        exact_painted::Clip::Rectangle((32., 32., 80., 30.))
    );
    let sibling = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Sibling"))
        .unwrap();
    assert_eq!(sibling.clip, exact_painted::Clip::Unclipped);
}

#[test]
fn seeded_clip_applied_to_a_sibling_is_refused() {
    let runner = source(NESTED);
    let s = runner.snapshot();
    let mut output = exact_painted::read(s).unwrap();
    check_clips(s, &output).unwrap();
    let clip = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Nested"))
        .unwrap()
        .clip;
    let sibling = output
        .display
        .iter_mut()
        .find(|d| d.text.as_deref() == Some("Sibling"))
        .unwrap();
    sibling.clip = clip;
    assert!(check_clips(s, &output)
        .unwrap_err()
        .contains("clip differs"));
}

fn fresh(tables: Tables) -> Snapshot {
    let mut s = Snapshot::default();
    s.apply(&Producer::new(1, 1).unwrap().next(tables).unwrap().unwrap())
        .unwrap();
    s
}

fn same(a: &Snapshot, b: &Snapshot) -> Result<(), &'static str> {
    let mut a = exact_painted::read(a).unwrap();
    let mut b = exact_painted::read(b).unwrap();
    a.revision = 0;
    b.revision = 0;
    if a == b {
        Ok(())
    } else {
        Err("output differs from a whole snapshot")
    }
}

fn clip_change() -> (Snapshot, Revision, Tables) {
    let runner = source(NESTED);
    let mut tables = runner.snapshot().tables();
    let mut producer = Producer::new(1, 1).unwrap();
    let first = producer.next(tables.clone()).unwrap().unwrap();
    let mut s = Snapshot::default();
    s.apply(&first).unwrap();
    producer
        .acknowledge(&Acknowledgement::new(1, first.header.revision, 1))
        .unwrap();
    tables.sides.clips.values_mut().next().unwrap().0.height = 40.;
    (s, producer.next(tables.clone()).unwrap().unwrap(), tables)
}

#[test]
fn clip_only_changes_use_the_keyed_rule() {
    let (mut s, change, tables) = clip_change();
    assert_eq!(change.header.tables, 1 << Table::ClipRect as u32);
    assert!(change.nodes.is_empty() && change.removals.is_empty());
    assert_eq!(change.clips.len(), 1);
    s.apply(&change).unwrap();
    same(&s, &fresh(tables.clone())).unwrap();
    let mut producer = Producer::new(1, 1).unwrap();
    let first = producer.next(tables.clone()).unwrap().unwrap();
    let mut s = Snapshot::default();
    s.apply(&first).unwrap();
    producer
        .acknowledge(&Acknowledgement::new(1, first.header.revision, 1))
        .unwrap();
    let mut removed = tables;
    removed.sides.clips.clear();
    let change = producer.next(removed.clone()).unwrap().unwrap();
    assert_eq!(change.removals.len(), 2);
    assert_eq!(change.header.tables, 1 << Table::ClipRect as u32);
    s.apply(&change).unwrap();
    same(&s, &fresh(removed)).unwrap();
}

#[test]
fn seeded_clip_dropped_on_a_change_is_refused() {
    let (s, mut change, tables) = clip_change();
    let mut normal = s.clone();
    normal.apply(&change).unwrap();
    let expected = fresh(tables);
    same(&normal, &expected).unwrap();
    change.clips.clear();
    let mut broken = s;
    broken.apply(&change).unwrap();
    assert_eq!(
        same(&broken, &expected),
        Err("output differs from a whole snapshot")
    );
}

#[test]
fn seeded_unused_clip_grows_hello_and_is_refused() {
    let runner = boot("apps/hello/app.contract");
    let mut r = runner.last_revision.clone().unwrap();
    let ceiling = |r: &Revision| {
        if r.size() <= 115 {
            Ok(())
        } else {
            Err("hello snapshot grows")
        }
    };
    ceiling(&r).unwrap();
    assert!(r.clips.is_empty());
    r.clips
        .push(ClipRect::new(r.nodes[0].node, 0., 0., 390., 844.));
    assert_eq!(ceiling(&r), Err("hello snapshot grows"));
    let empty = source("component Empty\n  view\n    scroll width=100 height=50\n");
    assert!(empty.snapshot().tables().sides.clips.is_empty());
}

#[test]
fn clip_record_is_appended_without_changing_existing_records() {
    assert_eq!(std::mem::size_of::<ClipRect>(), 20);
    assert_eq!(Table::ClipRect as u32, 11);
    assert_eq!(std::mem::size_of::<Node>(), 40);
    assert!(C_HEADER.contains("ExactSceneClipRect"));
    assert!(SWIFT.contains("var clips: UnsafeBufferPointer<ExactSceneClipRect>"));
}

#[test]
fn smallest_forma_dial_input_keeps_the_diagnostic() {
    // Inheritance is admitted; a dial still has to move a token.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/forma-dial/app.contract");
    let error = contract::compile_path(&path).unwrap_err();
    assert_eq!(error.id, "forma-dial-inert");
    assert_eq!(
        error.message,
        "`a` moves no token; every dial moves at least one (D4)"
    );
    contract::compile(&std::fs::read_to_string(&path).unwrap()).unwrap();
    contract::compile_path(&path.parent().unwrap().join("literal/app.contract")).unwrap();
}

#[test]
fn long_notes_list_keeps_offscreen_rows_with_their_clip() {
    use exact_engine_api::{Engine, Reply, Verdict};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract");
    let input = std::fs::read_to_string(&path).unwrap();
    let mutated = input.replace(
        "column position=\"absolute\" inset=0 testId=\"list\"",
        "scroll position=\"absolute\" inset=0 testId=\"list\"",
    );
    assert_ne!(
        mutated, input,
        "apps/notes list container line changed; update pass2 scroll fixture"
    );
    let mut runner = start(contract::compile_path_source(&path, &mutated).unwrap());
    let body = format!(
        "[{}]",
        (1..=80)
            .map(|id| format!("{{\"id\":{id},\"title\":\"Note {id}\"}}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let work = runner.engine.take_work();
    assert_eq!(
        runner.engine.deliver(
            &work[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: body.into_bytes(),
            },
        ),
        Verdict::Accepted
    );
    runner.sync_scene();
    let s = runner.snapshot();
    let output = exact_painted::read(s).unwrap();
    check_clips(s, &output).unwrap();
    let last = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Note 80"))
        .unwrap();
    let exact_painted::Clip::Rectangle((_, y, _, height)) = last.clip else {
        panic!("scroll clip")
    };
    assert!(last.rectangle.1 >= y + height);
    assert_eq!(s.tables().sides.clips.len(), 1);
}

#[test]
fn disjoint_ancestor_clips_remain_an_empty_rectangle() {
    let runner = source("component EmptyClip\n  view\n    scroll width=100 height=50\n      column padding=120\n        scroll width=50 height=50\n          text \"Outside\"\n");
    let s = runner.snapshot();
    let output = exact_painted::read(s).unwrap();
    check_clips(s, &output).unwrap();
    let outside = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Outside"))
        .unwrap();
    assert_eq!(
        outside.clip,
        exact_painted::Clip::Rectangle((120., 120., 0., 0.))
    );
}

#[test]
fn bordered_scroll_clips_to_the_padding_box() {
    for (style, expected_x) in [("solid", 11.0), ("none", 0.0), ("hidden", 0.0)] {
        let runner = source(&BORDERED.replace(
            "border-left-style=\"solid\"",
            &format!("border-left-style=\"{style}\""),
        ));
        let s = runner.snapshot();
        let output = exact_painted::read(s).unwrap();
        check_clips(s, &output).unwrap();
        let child = output.display.iter().find(|d| d.clip != exact_painted::Clip::Unclipped).unwrap();
        assert_eq!(
            child.clip,
            exact_painted::Clip::Rectangle((expected_x, 3.0, 120.0, 80.0)),
            "style={style}"
        );
    }
}

#[test]
fn visible_scroll_does_not_clip_its_outside_child() {
    let runner = source("component Open\n  view\n    scroll width=100 height=50 overflow=\"visible\"\n      box width=200 height=100 flex-shrink=0\n");
    let s = runner.snapshot();
    assert!(s.tables().sides.clips.is_empty());
    let output = exact_painted::read(s).unwrap();
    check_clips(s, &output).unwrap();
    assert!(output.display.iter().any(|d| d.rectangle.2 > 100.));
}
