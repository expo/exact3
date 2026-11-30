//! Five scenarios of the slice stated apart from this engine, each written here from its
//! inputs and expected outputs: captured points with a copied local, a refused turn whose
//! three markers were reached, the ordered-map lifecycle, the door's refusals, and draw
//! replay.
mod support;
use exact_collection_door::Write;
use exact_collection_door::*;
use exact_engine_api::*;
use exact_runner::runner::{DrawRefusal, Draws, RecordedDraw};
use std::collections::BTreeMap;
use support::*;

fn row(world: &World, id: &str, title: &str) -> exact_collection_api::Row {
    text_row(world.shape, &[id, title])
}

fn drawn(n: u8) -> String {
    let mut bytes = [0u8; 16];
    bytes[0] = n;
    key(&bytes)
}

/// Notes with three extra actions and their buttons.
fn with_actions(actions: &str, buttons: &str) -> String {
    let source = once(
        &notes(false),
        "  action remove(k: string)\n",
        &format!("{actions}  action remove(k: string)\n"),
    );
    once(
        &source,
        "            button \"Remove\"",
        &format!("{buttons}            button \"Remove\""),
    )
}

fn opened(source: &str, draws: Draws) -> World {
    let mut world = World::new(source, draws);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    world
}

fn add(world: &mut World, title: &str) {
    world.type_draft(title);
    assert_eq!(world.press("add"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
}

fn edit(
    world: &mut World,
) -> (
    CollectionWork<exact_engine_origin::CollectionCapability>,
    Edit,
) {
    assert_eq!(world.take(), 1);
    let work = world.held.pop_front().unwrap();
    let CollectionOp::Edit(edit) = work.op.clone() else {
        panic!("an edit: {:?}", work.op)
    };
    (work, edit)
}

/// The source cannot read `draft` after assigning it (the analyzer refuses it), so the
/// scenario's third point, a slot read after its assignment, is not written here.
#[test]
fn a_local_copied_before_the_draft_changes_is_what_the_point_captures() {
    let source = with_actions(
        concat!(
            "  action locals(n: Note)\n",
            "    let before = draft\n",
            "    draft = \"changed\"\n",
            "    write notes.put(Note(id=n.id, title=before))\n",
            "    write notes.put(Note(id=n.id, title=n.title))\n",
        ),
        "            button \"Locals\" press=locals(n) testId=`locals-${n.title}`\n",
    );
    let mut world = opened(&source, counting(1));
    add(&mut world, "param");
    world.type_draft("pre");
    assert_eq!(world.press("locals-param"), Verdict::Accepted);
    let (_, edit) = edit(&mut world);
    let k = drawn(1);
    assert_eq!(
        edit.writes,
        [
            Write::Put(row(&world, &k, "pre")),
            Write::Put(row(&world, &k, "param")),
        ]
    );
    assert_eq!(world.slot("draft"), exact_plan::Value::str("changed"));
}

#[test]
fn a_turn_refused_after_three_reached_markers_admits_nothing() {
    let source = once(
        &with_actions(
            concat!(
                "  action three(n: Note)\n",
                "    write notes.put(Note(id=n.id, title=draft))\n",
                "    write notes.put(Note(id=n.id, title=n.title))\n",
                "    write notes.remove(n.id)\n",
                "    divisor = 0\n",
            ),
            "            button \"Three\" press=three(n) testId=`three-${n.title}`\n",
        ),
        "  state draft = \"\"\n",
        "  state draft = \"\"\n  state divisor = 1\n",
    );
    let source = once(
        &source,
        "      list virtualized=true",
        "      for guard in [0] key=range(2 / divisor).length\n        text \"Mounted\"\n      list virtualized=true",
    );
    let mut world = opened(&source, counting(1));
    add(&mut world, "kept");
    let (head, captures) = (world.engine.head(), world.engine.counts().captures);
    world.type_draft("lost");
    assert_eq!(world.press("three-kept"), Verdict::CommitRefused);
    let journal: Vec<String> = (world.engine.runner().unwrap().journal())
        .map(Into::into)
        .collect();
    assert!(
        journal.iter().any(|l| l.contains("RangeCount")),
        "{journal:?}"
    );
    assert_eq!(
        world.engine.counts().captures,
        captures + 3,
        "three markers reached"
    );
    assert_eq!(world.take(), 0, "nothing is admitted");
    assert!(world.engine.head() == head);
    assert_eq!(world.slot("divisor"), exact_plan::Value::Number(1.));
    // An unrelated accepted turn admits nothing the refused turn staged.
    world.type_draft("unrelated");
    assert_eq!(world.take(), 0);
}

#[test]
fn the_window_follows_an_ordered_map_through_adds_a_put_and_a_remove() {
    let mut world = opened(&notes(false), counting(1));
    let mut model: BTreeMap<String, String> = BTreeMap::new();
    // The window as presented, in order, against the model's ascending keys.
    let presented = |world: &World| world.window();
    let model_rows = |model: &BTreeMap<String, String>| -> Vec<(String, String)> {
        model.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    };
    assert_eq!(world.engine.window_limit(), Some(136));
    assert_eq!(presented(&world), model_rows(&model));
    for (n, title) in [(1, "first"), (2, "second"), (3, "third")] {
        world.type_draft(title);
        assert_eq!(world.press("add"), Verdict::Accepted);
        model.insert(drawn(n), title.into());
        assert_eq!(
            presented(&world),
            model_rows(&model),
            "the row in the admitting turn"
        );
        let (work, edit) = edit(&mut world);
        assert_eq!(edit.writes, [Write::Add(row(&world, &drawn(n), title))]);
        let reply = world.perform(&work.op);
        assert_eq!(
            world.engine.deliver_collection(&work.capability, reply),
            Verdict::Accepted
        );
        world.present();
        assert_eq!(
            presented(&world),
            model_rows(&model),
            "the row between its reply and its window"
        );
        assert_eq!(world.serve(), [Verdict::Accepted]);
        assert_eq!(presented(&world), model_rows(&model));
    }
    world.type_draft("edited");
    assert_eq!(world.press("save-second"), Verdict::Accepted);
    model.insert(drawn(2), "edited".into());
    assert_eq!(presented(&world), model_rows(&model));
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(presented(&world), model_rows(&model));
    assert_eq!(world.press("remove-edited"), Verdict::Accepted);
    model.remove(&drawn(2));
    assert_eq!(presented(&world), model_rows(&model));
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(presented(&world), model_rows(&model));
}

#[test]
fn the_door_refuses_foreign_stale_and_wrong_answers_and_settles_once() {
    let source = once(
        &notes(false),
        "component Notes\n",
        concat!(
            "source read() as shape number\n",
            "  url \"https://example.test/value\"\n",
            "component Notes\n",
            "  resource answer = read() as shape number else empty()\n",
        ),
    );
    let mut world = World::new(&source, counting(1));
    world.open();
    let ordinary = world.engine.take_work();
    assert_eq!(ordinary.len(), 1, "one HTTP request");
    assert_eq!(world.take(), 1);
    let work = world.held.pop_front().unwrap();
    let known = world.perform(&work.op);
    let mut foreign = World::new(&source, counting(1));
    let bytes = envelope(&source);
    let mut other_session = exact_engine_origin::Collecting::new(
        &bytes,
        8,
        Box::new(Fixed),
        VIEWPORT,
        exact_engine_interim::Links::ALL,
        exact_engine_origin::Origin {
            app_id: APP.into(),
            epoch: 3,
            draws: counting(1),
        },
    )
    .unwrap();
    other_session.open("/").unwrap();
    let wrong_session = other_session.take_collection_work().remove(0);
    assert_eq!(
        world
            .engine
            .deliver_collection(&wrong_session.capability, known.clone()),
        Verdict::WrongSession
    );
    foreign.open();
    foreign.take();
    let stale = foreign.held.pop_front().unwrap();
    assert_eq!(
        world
            .engine
            .deliver_collection(&stale.capability, known.clone()),
        Verdict::StaleGeneration
    );
    let incorrect = CollectionReply::Read(Err(OriginRefusal::NotOpen));
    assert_ne!(
        world.engine.deliver_collection(&work.capability, incorrect),
        Verdict::Accepted
    );
    assert_eq!(
        world
            .engine
            .deliver_collection(&work.capability, known.clone()),
        Verdict::Accepted
    );
    assert_eq!(
        world.engine.deliver_collection(&work.capability, known),
        Verdict::Consumed
    );
    world.present();
    assert_eq!(world.serve(), [Verdict::Accepted], "the read completes");
    let response = Reply::Response {
        status: 200,
        headers: vec![],
        body: b"42".to_vec(),
    };
    assert_eq!(
        world.engine.deliver(&ordinary[0].capability, response),
        Verdict::Accepted
    );
}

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

#[test]
fn replayed_draws_give_the_same_edit_and_each_fault_refuses_by_name() {
    let source = once(
        &notes(false),
        "    write notes.add(Note(title=draft))\n",
        "    write notes.add(Note(title=draft))\n    write notes.add(Note(title=draft))\n",
    );
    let mut recorded = opened(&source, counting(1));
    recorded.type_draft("t");
    assert_eq!(recorded.press("add"), Verdict::Accepted);
    let records = recorded.draws();
    assert_eq!(records.len(), 2);
    let (_, original) = edit(&mut recorded);
    let replay = |draws: Vec<RecordedDraw>| {
        let mut world = opened(&source, Draws::Replay(draws.into()));
        world.type_draft("t");
        let verdict = world.press("add");
        (world, verdict)
    };
    let mut truncated = records.clone();
    truncated[0].bytes.pop();
    let mut swapped = records.clone();
    swapped.swap(0, 1);
    let faults: [(&str, Vec<RecordedDraw>); 4] = [
        ("missing", records[..1].to_vec()),
        ("extra", [records.clone(), records[..1].to_vec()].concat()),
        ("truncated", truncated),
        ("swapped", swapped),
    ];
    for (name, fault) in faults {
        let (mut world, verdict) = replay(fault);
        assert_eq!(verdict, Verdict::CommitRefused, "{name}");
        let refusal = world.engine.draw_refusal();
        let named = match (name, refusal) {
            ("missing", Some(DrawRefusal::Missing { .. })) => true,
            ("extra", Some(DrawRefusal::Extra { .. })) => true,
            ("truncated", Some(DrawRefusal::Truncated { .. })) => true,
            ("swapped", Some(DrawRefusal::Order { .. })) => true,
            _ => false,
        };
        assert!(named, "{name}: {refusal:?}");
        assert_eq!(world.take(), 0, "{name}: nothing is released");
    }
    let (mut same, verdict) = replay(records.clone());
    assert_eq!(verdict, Verdict::Accepted);
    assert!(same.draws() == records, "the same draws are consumed");
    let (_, replayed) = edit(&mut same);
    // From the source, the draw function and the typed title: two adds of "t" under the
    // draws 1 and 2.
    let expected = [
        Write::Add(row(&same, &drawn(1), "t")),
        Write::Add(row(&same, &drawn(2), "t")),
    ];
    assert_eq!(original.writes, expected);
    assert_eq!(replayed.writes, expected);
}

#[test]
fn a_window_kept_in_place_equals_a_cold_open_of_the_same_rows() {
    let source = notes(false);
    let mut live = opened(&source, counting(1));
    for title in ["first", "second", "third"] {
        add(&mut live, title);
    }
    live.type_draft("edited");
    assert_eq!(live.press("save-second"), Verdict::Accepted);
    assert_eq!(live.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(live.press("remove-first"), Verdict::Accepted);
    assert_eq!(live.serve(), [Verdict::Accepted, Verdict::Accepted]);
    let expected = vec![
        (drawn(2), "edited".to_owned()),
        (drawn(3), "third".to_owned()),
    ];
    assert_eq!(live.window(), expected);
    let shown = live.shown_titles();
    assert_eq!(shown, ["edited", "third"]);
    // A fresh session over the same origin presents the same rows and nodes.
    let mut cold = World::new(&source, counting(9));
    cold.port = live.port;
    cold.open();
    assert_eq!(cold.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(cold.window(), expected);
    assert_eq!(cold.shown_titles(), shown);
}
