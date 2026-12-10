//! Five scenarios of the slice stated apart from this engine, each written here from its
//! inputs and expected outputs: captured points with a copied local, a refused turn whose
//! three markers were reached, the ordered-map lifecycle, the door's refusals, and draw
//! replay.
mod support;
use exact_collection_door::Write;
use exact_collection_door::*;
use exact_engine_api::*;
use exact_origin_state::{DrawRefusal, Draws, RecordedDraw};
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
        "  action remove(k: string):\n",
        &format!("{actions}  action remove(k: string):\n"),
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
            "  action locals(n: Note):\n",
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
                "  action three(n: Note):\n",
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
        "      for guard in [0] key=range(2 / divisor).length:\n        text \"Mounted\"\n      list virtualized=true",
    );
    let mut world = opened(&source, counting(1));
    add(&mut world, "kept");
    let (head, captures) = (world.engine.head(), world.engine.counts().captures);
    world.type_draft("lost");
    let turn = world.engine.next_turn_index();
    assert_eq!(world.press("three-kept"), Verdict::CommitRefused);
    let mut notes = world.engine.engine().journal_lines();
    if let Some(refused) = world.engine.engine().action_refusal(turn) {
        notes.push(format!("{:?}", refused.error));
    }
    assert!(notes.iter().any(|l| l.contains("RangeCount")), "{notes:?}");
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
        "component Notes:\n",
        concat!(
            "source read() -> number:\n",
            "  url \"https://example.test/value\"\n",
            "component Notes:\n",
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

#[test]
fn route_arm_collection_window_survives_leave_reenter_and_second_stacked_instance() {
    let source = r#"routes nav:
  tab list "/":
    note "/notes/:id"
  tab settings "/settings"
type Note = {
  id: string,
  title: string,
}
collection notes: Note key id origin:
  order (id)
component Notes:
  state draft = ""
  action typeDraft(v: string):
    draft = v
  action add:
    write notes.add(Note(title=draft))
  action openNote(id: string):
    nav = push(nav, path("note", id))
  action goBack:
    nav = back(nav)
  action goAway:
    nav = open(nav, path("settings"))
  action goList:
    nav = open(nav, path("list"))
  action pushList:
    nav = push(nav, path("list"))
  view:
    main navigationKey=`${top(nav).id}` width="100%" height="100%":
      for e in stack(nav) key=e.id:
        if e.name == "list":
          column navigationKey=`${e.id}` testId=`list-arm-${e.id}`:
            input value=draft input=typeDraft aria-label="Title" testId=`draft-${e.id}`
            button "Add" press=add testId=`add-${e.id}`
            button "Open" press=openNote("r00000000") testId=`open-${e.id}`
            button "Away" press=goAway testId=`away-${e.id}`
            list virtualized=true height=384 estimated-item-height=48 testId=`notes-list-${e.id}`:
              for n in notes:
                row height=48 testId=`row-${e.id}-${n.id}`:
                  text n.title
        if e.name == "note":
          column navigationKey=`${e.id}` testId="note-arm":
            text e.params.id testId="note-id"
            button "Back" press=goBack testId="back"
            button "Push list" press=pushList testId="push-list"
        if e.name == "settings":
          column navigationKey=`${e.id}` testId="settings-arm":
            button "Home" press=goList testId="go-list"
"#;
    let mut world = World::with_rows(source, counting(1), 2);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);

    let titles_for = |world: &mut World, entry_id: u64| -> Vec<String> {
        let keys: Vec<String> = world.window().into_iter().map(|(k, _)| k).collect();
        let mut out = Vec::new();
        for key in keys {
            let node = world
                .node(&format!("row-{entry_id}-{key}"))
                .unwrap_or_else(|| panic!("missing row-{entry_id}-{key}"));
            let Ok(Answered::Texts(texts)) = world.engine.sync(Question::Text { node }) else {
                panic!("row text");
            };
            out.push(texts.first().cloned().unwrap_or_default());
        }
        out
    };

    // 1. Initial entry into the list arm (entry id 0) shows the collection's rows.
    assert!(world.node("notes-list-0").is_some());
    assert_eq!(titles_for(&mut world, 0), ["note 0", "note 1"]);

    // 2. Push detail arm and return with Back: the list arm still shows the rows.
    assert_eq!(world.press("open-0"), Verdict::Accepted);
    assert_eq!(world.engine.url(), "/notes/r00000000");
    assert!(world.node("note-arm").is_some());
    assert_eq!(world.press("back"), Verdict::Accepted);
    assert_eq!(world.engine.url(), "/");
    assert_eq!(titles_for(&mut world, 0), ["note 0", "note 1"]);

    // 3. Leave the list arm completely (unmount it by switching to settings tab),
    // then re-enter it and confirm the remounted list shows the collection's rows.
    assert_eq!(world.press("away-0"), Verdict::Accepted);
    assert_eq!(world.engine.url(), "/settings");
    assert!(world.node("settings-arm").is_some());
    assert!(world.node("notes-list-0").is_none());
    assert!(world.node("row-0-r00000000").is_none());
    assert_eq!(world.press("go-list"), Verdict::Accepted);
    assert_eq!(world.engine.url(), "/");
    assert!(world.node("notes-list-0").is_some());
    assert_eq!(titles_for(&mut world, 0), ["note 0", "note 1"]);

    // 4. Candidate (b): push a second list arm onto the stack so two mounted instances exist
    // at once (entry 0 beneath note beneath the new list entry). Both read the collection's
    // single root window slot and stay identical across an add.
    assert_eq!(world.press("open-0"), Verdict::Accepted);
    assert_eq!(world.press("push-list"), Verdict::Accepted);
    assert_eq!(world.engine.url(), "/");
    // Seeded roots spent ids 0 (list) and 1 (settings); first note spent 2; second note spent 3;
    // pushed list spent 4.
    assert!(world.node("notes-list-0").is_some());
    assert!(world.node("notes-list-4").is_some());
    assert_eq!(titles_for(&mut world, 0), ["note 0", "note 1"]);
    assert_eq!(titles_for(&mut world, 4), ["note 0", "note 1"]);

    // Type a draft into the top list arm and add a note: both mounted windows update together.
    let draft_node = world.node("draft-4").expect("draft-4");
    assert_eq!(
        world.engine.post(Event::Text {
            node: draft_node,
            text: "fresh".into(),
        }),
        Verdict::Queued
    );
    assert_eq!(world.engine.run(), Verdict::Accepted);
    world.present();
    assert_eq!(world.press("add-4"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(titles_for(&mut world, 0), ["fresh", "note 0", "note 1"]);
    assert_eq!(titles_for(&mut world, 4), ["fresh", "note 0", "note 1"]);
}

#[test]
fn a_lifted_add_and_remove_leaves_the_parents_note_in_the_store() {
    let source = r#"type Note = {
  id: string,
  title: string,
}
collection notes: Note key id origin:
  order (id)
component Notes:
  state added = Note(id="keep", title="")
  action seed:
    write notes.put(Note(id="keep", title=""))
  view:
    column:
      button "Seed" press=seed testId="seed"
      Replace()
      list virtualized=true height=384 estimated-item-height=48:
        for n in notes:
          row height=48:
            text n.title
component Replace:
  action replace:
    write added = notes.add(Note(title="new"))
    write notes.remove(added.id)
  view:
    button "Replace" press=replace testId="replace"
"#;
    let mut world = opened(source, counting(1));
    let stored = |world: &World| {
        world
            .port
            .read(&exact_collection_api::Cut::Low, false, 8)
            .unwrap()
            .rows
            .into_iter()
            .map(|r| r.row)
            .collect::<Vec<_>>()
    };
    assert_eq!(world.press("seed"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    let keep = row(&world, "keep", "");
    assert_eq!(stored(&world), [keep.clone()]);

    assert_eq!(world.press("replace"), Verdict::Accepted);
    let (work, captured) = edit(&mut world);
    world.held.push_front(work);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(stored(&world), [keep]);
    let key = drawn(1);
    assert_eq!(
        captured.writes,
        [
            Write::Add(row(&world, &key, "new")),
            Write::Remove(vec![exact_collection_api::Value::Text(key)])
        ]
    );
}

#[cfg(debug_assertions)]
#[test]
fn named_add_builds_a_write_result_value_only_when_read() {
    let source = once(
        &notes(false),
        "write notes.add(",
        "write added = notes.add(",
    );
    let source = once(
        &source,
        "      if failed(notes):",
        "      if pending(added):\n        text \"Adding…\"\n      if failed(notes):",
    );
    let reads_id = once(
        &source,
        "  state draft",
        "  state lastId = \"\"\n  state draft",
    );
    let reads_id = once(
        &reads_id,
        "    write added = notes.add(Note(title=draft))\n",
        "    write added = notes.add(Note(title=draft))\n    lastId = added.id\n",
    );
    let mut counts_by_size = Vec::new();
    for rows in [2, 16] {
        for (reads_id, source) in [(false, source.as_str()), (true, reads_id.as_str())] {
            let mut world = World::with_rows(source, counting(1), rows);
            world.open();
            assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
            world.type_draft("new note");
            let start = std::time::Instant::now();
            assert_eq!(world.press("add"), Verdict::Accepted);
            assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
            let elapsed = start.elapsed();
            let counts = world.engine.counts();
            println!(
                "Origin rows={rows} reads_id={reads_id} add_result_values={} turn={elapsed:?}",
                counts.add_result_values
            );
            assert_eq!(counts.captures, 1);
            assert_eq!(world.window().len(), rows + 1);
            if reads_id {
                assert_eq!(world.slot("lastId"), exact_plan::Value::str(&drawn(1)));
            }
            counts_by_size.push(counts.add_result_values);
        }
    }
    assert_eq!(counts_by_size, [0, 1, 0, 1]);
}

#[test]
fn add_result_id_drives_same_turn_navigation_follow_up_write_and_rollback() {
    let source = r#"routes nav:
  list "/":
    note "/notes/:id"
  notfound
type Note = {
  id: string,
  title: string,
}
collection notes: Note key id origin:
  order (id)
component Notes:
  state newTitle = ""
  state divisor = 1
  derive saving = pending(added)
  derive saveFailed = failed(added)
  action typeTitle(v: string):
    newTitle = v
  action createNote:
    let trimmed = newTitle.trim()
    if trimmed != "":
      write added = notes.add(Note(title=trimmed))
      newTitle = ""
      nav = push(nav, path("note", added.id))
  action createAndPatch:
    write patched = notes.add(Note(title="initial"))
    write notes.set(patched.id, title="patched")
    nav = push(nav, path("note", patched.id))
  action createThenRefuse:
    write rolled = notes.add(Note(title="rolled-back"))
    nav = push(nav, path("note", rolled.id))
    divisor = 0
  action goBack:
    nav = back(nav)
  view:
    main navigationKey=`${top(nav).id}` width="100%" height="100%":
      for guard in [0] key=range(2 / divisor).length:
        text ""
      for e in stack(nav) key=e.id:
        if e.name == "list":
          column navigationKey=`${e.id}` testId="list-arm":
            input value=newTitle input=typeTitle aria-label="Title" testId="new-title"
            button "Create" press=createNote testId="create"
            button "CreatePatch" press=createAndPatch testId="create-patch"
            button "Refuse" press=createThenRefuse testId="create-refuse"
            text saving ? "saving" : (saveFailed ? "failed" : "idle") testId="status"
            list virtualized=true height=384 estimated-item-height=48 testId="notes-list":
              for n in notes:
                row height=48 testId=`row-${n.id}`:
                  text n.title
        if e.name == "note":
          column navigationKey=`${e.id}` testId="note-arm":
            text e.params.id testId="note-id"
            text saving ? "saving" : (saveFailed ? "failed" : "idle") testId="note-status"
            button "Back" press=goBack testId="back"
"#;
    let text_of = |world: &mut World, id: &str| -> String {
        let node = world.node(id).unwrap_or_else(|| panic!("missing {id}"));
        let Ok(Answered::Texts(texts)) = world.engine.sync(Question::Text { node }) else {
            panic!("text for {id}");
        };
        texts.first().cloned().unwrap_or_default()
    };
    let type_title = |world: &mut World, value: &str| {
        let node = world.node("new-title").expect("new-title");
        assert_eq!(
            world.engine.post(Event::Text {
                node,
                text: value.into(),
            }),
            Verdict::Queued
        );
        assert_eq!(world.engine.run(), Verdict::Accepted);
        world.present();
    };

    let mut world = opened(source, counting(1));
    type_title(&mut world, "  First note  ");

    // 1. Same-turn navigation uses added.id BEFORE commit settles.
    assert_eq!(world.press("create"), Verdict::Accepted);
    let recorded_draws = world.draws();
    assert_eq!(recorded_draws.len(), 1);
    let id1 = drawn(1);
    assert_eq!(world.engine.url(), format!("/notes/{id1}"));
    assert_eq!(text_of(&mut world, "note-id"), id1);
    assert_eq!(text_of(&mut world, "note-status"), "saving");
    assert_eq!(world.slot("newTitle"), exact_plan::Value::str(""));
    assert_eq!(world.window(), [(id1.clone(), "First note".into())]);
    // Settle the commit and confirm status clears while window keeps the matching row.
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(text_of(&mut world, "note-status"), "idle");
    assert_eq!(world.window(), [(id1.clone(), "First note".into())]);

    // 2. Follow-up write in the same action (`notes.set(first.id, ...)`) + navigation.
    assert_eq!(world.press("back"), Verdict::Accepted);
    assert_eq!(world.engine.url(), "/");
    assert_eq!(world.press("create-patch"), Verdict::Accepted);
    let id2 = drawn(2);
    assert_eq!(world.engine.url(), format!("/notes/{id2}"));
    assert_eq!(text_of(&mut world, "note-id"), id2);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(
        world.window(),
        [
            (id1.clone(), "First note".into()),
            (id2.clone(), "patched".into()),
        ]
    );

    // 3. Refused turn leaves nav, divisor, window, and door unchanged.
    assert_eq!(world.press("back"), Verdict::Accepted);
    assert_eq!(world.engine.url(), "/");
    let before_window = world.window();
    let head = world.engine.head();
    assert_eq!(world.press("create-refuse"), Verdict::CommitRefused);
    assert_eq!(world.engine.url(), "/");
    assert_eq!(world.slot("divisor"), exact_plan::Value::Number(1.0));
    assert_eq!(world.window(), before_window);
    assert_eq!(world.take(), 0, "refused turn admits no write");
    assert!(world.engine.head() == head);
    assert_eq!(text_of(&mut world, "status"), "idle");

    // 4. Origin refusal on delivery sets failed(added) and drops the unconfirmed row.
    type_title(&mut world, "Rejected at origin");
    assert_eq!(world.press("create"), Verdict::Accepted);
    let (work, edit) = edit(&mut world);
    assert_eq!(
        world.engine.deliver_collection(
            &work.capability,
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
                op: edit.op,
                why: OriginRefusal::NotOpen,
            }))
        ),
        Verdict::Accepted
    );
    world.present();
    assert_eq!(text_of(&mut world, "note-status"), "failed");
    assert_eq!(world.window(), before_window);

    // 5. Draw replay reproduces the exact same key and navigated URL.
    let mut replay = opened(source, Draws::Replay(recorded_draws.into()));
    type_title(&mut replay, "  First note  ");
    assert_eq!(replay.press("create"), Verdict::Accepted);
    assert_eq!(replay.engine.url(), format!("/notes/{id1}"));
    assert_eq!(text_of(&mut replay, "note-id"), id1);
    assert_eq!(replay.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(replay.window(), [(id1, "First note".into())]);
}
