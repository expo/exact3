//! An answer is checked against the work it answers before anything is spent, one read is
//! live at a time, a marker fires once, capture refuses what the port cannot take, and a
//! reconciliation is final (LLP 1172.026.006 §4–6).
mod support;
use exact_collection_door::*;
use exact_engine_api::*;
use exact_origin_state::{Draws, RecordedDraw};
use exact_plan::collection::{CollectionPlan, Declaration, Operation, WriteSite};
use exact_plan::{asm::Asm, builder::PlanBuilder, ActionsId, Opcode, Value};
use support::*;

fn opened(source: &str, rows: usize) -> World {
    let mut world = World::with_rows(source, counting(1), rows);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    world
}

fn held(world: &mut World) -> CollectionWork<exact_engine_origin::CollectionCapability> {
    assert_eq!(world.take(), 1);
    world.held.pop_front().unwrap()
}

fn deliver(
    world: &mut World,
    work: &CollectionWork<exact_engine_origin::CollectionCapability>,
    reply: CollectionReply,
) -> Verdict {
    let verdict = world.engine.deliver_collection(&work.capability, reply);
    world.present();
    verdict
}

/// The collection's failure code, if it failed.
fn failed(world: &World) -> Option<String> {
    match world.slot("#collection:failure:notes") {
        Value::Option(None) => None,
        Value::Option(Some(record)) => {
            let Value::Record(f) = &*record else {
                panic!("a Failure")
            };
            Some(f[0].as_str().unwrap().to_owned())
        }
        other => panic!("failure is {other:?}"),
    }
}

fn read_reply(reply: CollectionReply) -> OriginWindow {
    match reply {
        CollectionReply::Read(Ok(window)) => window,
        other => panic!("a window: {other:?}"),
    }
}

#[test]
fn an_open_answer_whose_head_is_malformed_is_refused_before_it_is_spent() {
    let mut world = World::new(NOTES, counting(1));
    world.open();
    let open = held(&mut world);
    for head in [
        OriginHead {
            seq: 1,
            last_op: None,
        },
        OriginHead {
            seq: 0,
            last_op: Some(OperationId {
                epoch: 1,
                counter: 1,
            }),
        },
    ] {
        let malformed = CollectionReply::Opened(Ok(head));
        assert_eq!(
            deliver(&mut world, &open, malformed),
            Verdict::ReplyRefused,
            "{head:?}"
        );
    }
    let reply = world.perform(&open.op);
    assert_eq!(deliver(&mut world, &open, reply), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted]);
    assert_eq!(failed(&world), None);
}

/// A world whose open is answered and whose first read is held.
fn reading(
    rows: usize,
) -> (
    World,
    CollectionWork<exact_engine_origin::CollectionCapability>,
) {
    let mut world = World::with_rows(NOTES, counting(1), rows);
    world.open();
    let open = held(&mut world);
    let reply = world.perform(&open.op);
    assert_eq!(deliver(&mut world, &open, reply), Verdict::Accepted);
    let read = held(&mut world);
    (world, read)
}

#[test]
fn a_malformed_window_is_refused_before_it_is_spent() {
    let (mut world, read) = reading(3);
    let faithful = read_reply(world.perform(&read.op));
    let mut wrong_shape = faithful.clone();
    wrong_shape.rows[1].row.shape += 1;
    let mut wrong_field = faithful.clone();
    wrong_field.rows[2].row.fields[1] = exact_collection_api::Value::Number(1.);
    let mut reversed = faithful.clone();
    reversed.rows.reverse();
    let mut repeated = faithful.clone();
    repeated.rows[1] = repeated.rows[0].clone();
    for (name, window) in [
        ("a row of another shape", wrong_shape),
        ("a field of another kind", wrong_field),
        ("keys out of order", reversed),
        ("a key twice", repeated),
    ] {
        let verdict = deliver(&mut world, &read, CollectionReply::Read(Ok(window)));
        assert_eq!(verdict, Verdict::ReplyRefused, "{name}");
        assert_eq!(failed(&world), None, "{name} fails nothing");
    }
    let verdict = deliver(&mut world, &read, CollectionReply::Read(Ok(faithful)));
    assert_eq!(verdict, Verdict::Accepted, "the read was not spent");
    assert_eq!(world.window().len(), 3);

    let (mut world, _) = ordered_world("desc", 0);
    world.open();
    let open = held(&mut world);
    let reply = world.perform(&open.op);
    assert_eq!(deliver(&mut world, &open, reply), Verdict::Accepted);
    let read = held(&mut world);
    let faithful = read_reply(world.perform(&read.op));
    let mut reversed = faithful.clone();
    reversed.rows.reverse();
    let mut duplicate = faithful.clone();
    duplicate.rows[2] = duplicate.rows[0].clone();
    duplicate.rows[2].row.fields[1] = exact_collection_api::Value::Number(10.);
    for window in [reversed, duplicate] {
        assert_eq!(
            deliver(&mut world, &read, CollectionReply::Read(Ok(window))),
            Verdict::ReplyRefused
        );
        assert!(ordered_keys(&world).is_empty());
        assert_eq!(failed(&world), None);
    }
    assert_eq!(
        deliver(&mut world, &read, CollectionReply::Read(Ok(faithful))),
        Verdict::Accepted,
        "the descending read was not spent"
    );
    assert_eq!(&ordered_keys(&world)[..3], ["b", "a", "c"]);
}

const ORDERED: &str = r#"type Note = {
  id: string,
  updatedAt: number,
  title: string,
}
collection notes: Note:
  key id
  order (updatedAt desc)
component Notes:
  view:
    list virtualized=true height=384 estimated-item-height=48:
      for n in notes:
        row height=48:
          text n.title
"#;

#[test]
fn a_projected_origin_refuses_flat_product_links_at_open() {
    let mut bytes = envelope(ORDERED);
    let mut declaration = exact_plan::bytes::Reader::new(&bytes[16..]);
    assert_eq!(declaration.u8().unwrap(), 1);
    assert_eq!(declaration.str().unwrap(), "notes");
    let named_bytes = declaration.position();
    bytes.truncate(16 + named_bytes);
    bytes[12..16].copy_from_slice(&(named_bytes as u32).to_le_bytes());
    let result = exact_engine_origin::Collecting::new(
        &bytes,
        7,
        Box::new(Fixed),
        VIEWPORT,
        exact_engine_origin::Origin {
            app_id: APP.into(),
            epoch: 3,
            draws: counting(1),
        },
    );
    assert_eq!(
        result.err().as_deref(),
        Some("collection \"notes\": regenerate its product links from the admitted plan"),
        "flat product links admitted a projected origin"
    );
}

#[test]
fn a_default_origin_refuses_projected_product_links_at_open() {
    use exact_engine_origin::{Collecting, CollectionLinks, Origin};
    let bytes = envelope(NOTES);
    let result = Collecting::new_selected(
        &bytes,
        7,
        Box::new(Fixed),
        VIEWPORT,
        CollectionLinks::FLAT.with_projected_order(),
        Origin {
            app_id: APP.into(),
            epoch: 3,
            draws: counting(1),
        },
    );
    assert_eq!(
        result.err().as_deref(),
        Some("collection \"notes\": regenerate its product links from the admitted plan"),
        "projected product links admitted an ascending-key origin"
    );
}

fn ordered_source(direction: &str) -> String {
    let source = once(ORDERED, "updatedAt desc", &format!("updatedAt {direction}"));
    let source = once(
        &source,
        "component Notes:\n  view:\n",
        concat!(
            "component Notes:\n",
            "  state divisor = 1\n",
            "  action moveInside:\n",
            "    write notes.set(\"a\", updatedAt=40)\n",
            "  action moveIn:\n",
            "    write notes.put(Note(id=\"outside\", updatedAt=50, title=\"outside\"))\n",
            "  action moveOut:\n",
            "    write notes.set(\"b\", updatedAt=-20)\n",
            "  action lowerA:\n",
            "    write notes.set(\"a\", updatedAt=-20, title=\"committed title\")\n",
            "  action renameB:\n",
            "    write notes.set(\"b\", title=\"renamed\")\n",
            "  action refuseMove:\n",
            "    write notes.set(\"a\", updatedAt=40)\n",
            "    write notes.set(\"missing\", updatedAt=50)\n",
            "  action abortMove:\n",
            "    write notes.set(\"a\", updatedAt=40)\n",
            "    divisor = 0\n",
            "  view:\n",
            "    column:\n",
            "      for guard in [0] key=range(2 / divisor).length:\n",
            "        text \"\"\n",
            "      button \"Move inside\" press=moveInside testId=\"inside\"\n",
            "      button \"Move in\" press=moveIn testId=\"enter\"\n",
            "      button \"Move out\" press=moveOut testId=\"leave\"\n",
            "      button \"Lower a\" press=lowerA testId=\"lower-a\"\n",
            "      button \"Rename b\" press=renameB testId=\"rename-b\"\n",
            "      button \"Refuse\" press=refuseMove testId=\"refuse\"\n",
            "      button \"Abort\" press=abortMove testId=\"abort\"\n",
        ),
    );
    let list = "    list virtualized=true height=384 estimated-item-height=48:\n      for n in notes:\n        row height=48:\n          text n.title";
    once(
        &source,
        list,
        "      list virtualized=true height=384 estimated-item-height=48:\n        for n in notes:\n          row height=48 testId=`row-${n.id}`:\n            text n.title",
    )
}

fn ordered_world(
    direction: &str,
    fill: usize,
) -> (World, &'static exact_collection_api::Descriptor<'static>) {
    ordered_from_envelope(&envelope(&ordered_source(direction)), fill)
}

fn ordered_from_envelope(
    bytes: &[u8],
    fill: usize,
) -> (World, &'static exact_collection_api::Descriptor<'static>) {
    ordered_with_draws(bytes, fill, counting(1))
}

fn ordered_with_draws(
    bytes: &[u8],
    fill: usize,
    draws: Draws,
) -> (World, &'static exact_collection_api::Descriptor<'static>) {
    use exact_collection_api::{Row, Value as Field};
    let plan = CollectionPlan::decode(bytes, exact_plan::collection::Admission::Open).unwrap();
    let catalog = Box::leak(Box::new(
        exact_engine_origin::descriptor(&plan, APP).unwrap(),
    ));
    let mut world = World::with_catalog(bytes, draws, catalog);
    let shape = world.shape;
    let row = |id: String, rank| Row {
        shape,
        version: VERSION,
        fields: vec![
            Field::Text(id.clone()),
            Field::Number(rank),
            Field::Text(id),
        ],
    };
    world.seed(
        [("a", 20.), ("c", 20.), ("b", 30.), ("outside", -10.)]
            .map(|(id, rank)| row(id.into(), rank))
            .into_iter()
            .chain((0..fill).map(|i| row(format!("extra-{i:04}"), 0.))),
    );
    (world, catalog)
}

fn ordered_keys(world: &World) -> Vec<String> {
    let Value::List(rows) = world.slot("notes") else {
        panic!("a window")
    };
    rows.iter()
        .map(|row| match row {
            Value::Record(fields) => fields[0].as_str().unwrap().to_owned(),
            _ => panic!("a row"),
        })
        .collect()
}

fn newest_first(world: &World) -> Result<(), String> {
    let keys = ordered_keys(world);
    if keys.starts_with(&["b".into(), "a".into(), "c".into()]) {
        Ok(())
    } else {
        Err(format!(
            "expected newest-first with ascending ties, got {:?}",
            &keys[..keys.len().min(3)]
        ))
    }
}

#[test]
fn a_held_covering_read_never_shows_a_colliding_add() {
    let mut draw = [0; 16];
    draw[0] = 1;
    let key = key(&draw);
    let source = once(
        &ordered_source("desc"),
        "  action lowerA:\n",
        "  action collide:\n    write notes.add(Note(updatedAt=100, title=\"collision\"))\n  action lowerA:\n",
    );
    let source = once(
        &source,
        "      button \"Lower a\"",
        "      button \"Collide\" press=collide testId=\"collide\"\n      button \"Lower a\"",
    );
    let source = once(
        &source,
        "\"a\", updatedAt=-20",
        &format!("\"{key}\", updatedAt=-20"),
    );
    let bytes = envelope(&source);
    let recorded = check_held_collision(&bytes, 140, &draw, Draws::Live(Box::new(move || draw)));
    check_held_collision(&bytes, 1155, &draw, Draws::Replay(recorded.into()));
}

fn check_held_collision(
    bytes: &[u8],
    fill: usize,
    draw: &[u8; 16],
    draws: Draws,
) -> Vec<RecordedDraw> {
    let key = key(draw);
    let (mut world, catalog) = ordered_with_draws(bytes, fill, draws);
    world.seed([exact_collection_api::Row {
        shape: world.shape,
        version: VERSION,
        fields: vec![
            exact_collection_api::Value::Text(key.clone()),
            exact_collection_api::Value::Number(25.),
            exact_collection_api::Value::Text("original".into()),
        ],
    }]);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(ordered_keys(&world)[1], key);

    assert_eq!(world.press("lower-a"), Verdict::Accepted);
    let edit = held(&mut world);
    let reply = world.perform(&edit.op);
    assert!(matches!(
        reply,
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { .. }))
    ));
    assert_eq!(deliver(&mut world, &edit, reply), Verdict::Accepted);
    let read = held(&mut world);
    let window = read_reply(world.perform(&read.op));
    assert_eq!(window.rows.len(), 136);
    assert!(window
        .rows
        .iter()
        .all(|row| row.row.fields[0] != exact_collection_api::Value::Text(key.clone())));

    assert_eq!(world.press("collide"), Verdict::Accepted);
    let draws = world.draws();
    assert_eq!(draws.len(), 1);
    assert_eq!(draws[0].bytes.as_slice(), draw);
    assert!(
        !ordered_keys(&world).contains(&key),
        "collision before the read"
    );
    let revision = ordered_keys(&world);
    let add = held(&mut world);
    let before = world.engine.counts();
    let then = std::time::Instant::now();
    assert_eq!(
        deliver(&mut world, &read, CollectionReply::Read(Ok(window))),
        Verdict::Accepted
    );
    let diffed = world.engine.counts().diffed - before.diffed;
    println!(
        "{} stored rows, {diffed} diffed at covering read, {:?}",
        fill + 5,
        then.elapsed()
    );
    let after = ordered_keys(&world);
    assert!(!after.contains(&key), "collision after the read");
    assert!(
        after.starts_with(&revision),
        "the covering read only fills the last slot"
    );
    assert_eq!(
        diffed,
        2 * 136 + 1,
        "visit the two windows and the uncovered add"
    );
    let reply = world.perform(&add.op);
    assert!(matches!(
        reply,
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
            why: OriginRefusal::KeyPresent { index: 0 },
            ..
        }))
    ));
    assert_eq!(deliver(&mut world, &add, reply), Verdict::Accepted);
    assert_eq!(ordered_keys(&world), after);
    let mut cold = World::with_catalog(bytes, counting(1), catalog);
    cold.port = world.port;
    cold.open();
    assert_eq!(cold.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(ordered_keys(&cold), after);
    draws
}

#[test]
fn a_held_covering_read_keeps_the_body_needed_by_a_later_move() {
    let (mut world, _) = ordered_world("desc", 140);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    let mut expected = ordered_keys(&world);
    expected.swap(0, 1);
    assert_eq!(world.press("lower-a"), Verdict::Accepted);
    let edit = held(&mut world);
    let reply = world.perform(&edit.op);
    assert_eq!(deliver(&mut world, &edit, reply), Verdict::Accepted);
    let read = held(&mut world);
    let window = read_reply(world.perform(&read.op));
    assert_eq!(window.rows.len(), 136);
    assert!(window
        .rows
        .iter()
        .all(|row| row.row.fields[0] != exact_collection_api::Value::Text("a".into())));

    assert_eq!(world.press("inside"), Verdict::Accepted);
    assert_eq!(ordered_keys(&world), expected);
    assert_eq!(
        deliver(&mut world, &read, CollectionReply::Read(Ok(window))),
        Verdict::Accepted
    );
    assert_eq!(
        ordered_keys(&world),
        expected,
        "the held read preserves the newer move"
    );
    let node = world.node("row-a").unwrap();
    assert!(matches!(
        world.engine.sync(Question::Text { node }),
        Ok(Answered::Texts(texts)) if texts == ["committed title"]
    ));
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(ordered_keys(&world), expected);
}

#[test]
fn an_ordered_collection_opens_and_presents_rows_moving_inside_into_and_out_of_its_window() {
    let (mut world, catalog) = ordered_world("desc", 140);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    newest_first(&world).unwrap();
    let mut expected = ordered_keys(&world);
    assert_eq!(expected.len(), 136);
    assert_eq!(expected.last().unwrap(), "extra-0132");
    let kept = world.node("row-c").unwrap();

    expected.swap(0, 1);
    assert_eq!(world.press("inside"), Verdict::Accepted);
    assert_eq!(
        ordered_keys(&world),
        expected,
        "moved inside before the answer"
    );
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(
        ordered_keys(&world),
        expected,
        "moved inside after the read"
    );
    assert_eq!(world.node("row-c"), Some(kept));

    expected.insert(0, "outside".into());
    expected.pop();
    assert_eq!(world.press("enter"), Verdict::Accepted);
    assert_eq!(ordered_keys(&world), expected, "entered before the answer");
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(ordered_keys(&world), expected, "entered after the read");
    let first = world.node("row-outside").unwrap();
    assert!(matches!(
        world.engine.sync(Question::Text { node: first }),
        Ok(Answered::Texts(texts)) if texts == ["outside"]
    ));

    expected.remove(2);
    assert_eq!(world.press("leave"), Verdict::Accepted);
    assert_eq!(ordered_keys(&world), expected, "left before the answer");
    assert_eq!(world.node("row-b"), None);
    expected.push("extra-0132".into());
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(ordered_keys(&world), expected, "the read fills the vacancy");

    let mut cold = World::with_catalog(&envelope(&ordered_source("desc")), counting(1), catalog);
    cold.port = world.port;
    cold.open();
    assert_eq!(cold.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(
        ordered_keys(&cold),
        expected,
        "cold publication matches the live window"
    );
}

#[test]
fn seeded_lowering_to_ascending_fails_the_newest_first_check() {
    use exact_plan::collection::{encode_origin_order, Admission};
    let emitted = envelope(&ordered_source("desc"));
    let plan = CollectionPlan::decode(&emitted, Admission::Open).unwrap();
    let mut decl = plan.declaration().clone();
    let (field, true) = decl.projected_order().unwrap() else {
        panic!("a descending order")
    };
    decl.order = encode_origin_order(decl.key, field, false);
    let seeded = CollectionPlan::encode(plan.plan(), &[decl]).unwrap();
    assert_eq!(seeded, envelope(&ordered_source("asc")));
    let (mut world, _) = ordered_from_envelope(&seeded, 0);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    let refusal = newest_first(&world).unwrap_err();
    assert_eq!(
        refusal,
        "expected newest-first with ascending ties, got [\"outside\", \"a\", \"c\"]"
    );
}

#[test]
fn an_aborted_turn_and_a_refused_edit_keep_the_previous_order() {
    let (mut world, _) = ordered_world("desc", 0);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    let before = ordered_keys(&world);
    let head = world.engine.head();
    assert_eq!(world.press("abort"), Verdict::CommitRefused);
    assert_eq!(world.take(), 0);
    assert_eq!(ordered_keys(&world), before);
    assert!(
        world.engine.head() == head,
        "an aborted turn keeps the head"
    );

    assert_eq!(world.press("refuse"), Verdict::Accepted);
    assert_eq!(ordered_keys(&world), ["a", "b", "c", "outside"]);
    assert_eq!(world.serve(), [Verdict::Accepted]);
    assert_eq!(ordered_keys(&world), before);
    assert!(world.engine.head() == head, "a refused edit keeps the head");
    let raw = world
        .port
        .read(&exact_collection_api::Cut::Low, false, 4)
        .unwrap();
    assert_eq!(
        raw.rows[1].row.fields[1],
        exact_collection_api::Value::Number(20.)
    );
}

fn projected_work(rows: usize, worker: Worker) -> Result<[usize; 8], &'static str> {
    let (mut world, _) = ordered_world("desc", rows - 4);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    newest_first(&world).unwrap();
    let w = world.engine.window_limit().unwrap();
    let cold = world.engine.counts();
    assert_eq!(world.port_reads, 1);
    assert_eq!((cold.validated, cold.diffed, cold.probes), (w, w, 0));
    world.worker = worker;

    let then = std::time::Instant::now();
    assert_eq!(world.press("enter"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(ordered_keys(&world)[0], "outside");
    let live = world.engine.counts();
    let [reads, probes, validated, diffed, copied, updates, publications, port_reads] = [
        live.reads - cold.reads,
        live.probes - cold.probes,
        live.validated - cold.validated,
        live.diffed - cold.diffed,
        live.copied - cold.copied,
        live.updates - cold.updates,
        live.publications - cold.publications,
        world.port_reads - 1,
    ];
    let counts = [
        reads,
        probes,
        validated,
        diffed,
        copied,
        updates,
        publications,
        port_reads,
    ];
    println!(
        "{rows} stored, window {w}: {counts:?}, {:?}",
        then.elapsed()
    );
    if reads != 1 || port_reads != 1 {
        return Err("a projected edit needs one covering read");
    }
    if probes > w + w.ilog2() as usize + 3
        || validated != w
        || diffed > 2 * w + 1
        || copied > 7 * w + 4
        || updates != 2
        || publications > 2
    {
        return Err("a projected edit exceeded its window work bound");
    }
    Ok(counts)
}

#[test]
fn projected_window_work_is_bounded_at_two_store_sizes() {
    assert_eq!(
        projected_work(1_000, Worker::Faithful).unwrap(),
        projected_work(8_000, Worker::Faithful).unwrap()
    );
    assert_eq!(
        projected_work(1_000, Worker::ReadsTwice),
        Err("a projected edit needs one covering read")
    );
}

#[test]
fn a_title_edit_in_the_projected_window_keeps_its_position() {
    for rows in [1_000, 8_000] {
        let (mut world, _) = ordered_world("desc", rows - 4);
        world.open();
        assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
        let keys = ordered_keys(&world);
        assert_eq!(keys.len(), 136);
        assert_eq!(world.press("rename-b"), Verdict::Accepted);
        let node = world.node("row-b").unwrap();
        assert!(matches!(
            world.engine.sync(Question::Text { node }),
            Ok(Answered::Texts(texts)) if texts == ["renamed"]
        ));
        assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
        assert_eq!(ordered_keys(&world), keys);
        assert!(matches!(
            world.engine.sync(Question::Text { node }),
            Ok(Answered::Texts(texts)) if texts == ["renamed"]
        ));
    }
}

#[test]
fn resizing_to_the_number_of_shown_rows_owes_no_publication() {
    let (mut world, _) = ordered_world("desc", 140);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(world.press("leave"), Verdict::Accepted);
    let keys = ordered_keys(&world);
    assert_eq!(keys.len(), 135);
    let before = world.engine.counts();
    assert_eq!(
        world.engine.resize(Viewport {
            height: 7. * 48.,
            ..VIEWPORT
        }),
        Verdict::Accepted
    );
    world.present();
    assert_eq!(world.engine.window_limit(), Some(135));
    assert_eq!(world.engine.counts().publications, before.publications);
    assert_eq!(ordered_keys(&world), keys);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(ordered_keys(&world).len(), 135);
}

#[test]
fn a_window_over_the_issued_limit_is_refused_before_it_is_spent() {
    let (mut world, read) = reading(140);
    let CollectionOp::Read { limit, .. } = read.op else {
        panic!("a read")
    };
    assert!(limit < 140, "the fixture holds more rows than one window");
    world.worker = Worker::ReadsAll;
    let over = world.perform(&read.op);
    assert_eq!(deliver(&mut world, &read, over), Verdict::ReplyRefused);
    world.worker = Worker::Faithful;
    let reply = world.perform(&read.op);
    assert_eq!(deliver(&mut world, &read, reply), Verdict::Accepted);
    assert_eq!(world.window().len(), limit);
}

/// Commit "a" and hold its read; shrink the viewport; commit "b": two reads issued.
fn two_reads() -> (
    World,
    CollectionWork<exact_engine_origin::CollectionCapability>,
    CollectionReply,
    CollectionWork<exact_engine_origin::CollectionCapability>,
) {
    let mut world = opened(NOTES_WITH_IDS.get_or_init(|| notes(false)), 0);
    world.type_draft("a");
    assert_eq!(world.press("add"), Verdict::Accepted);
    let edit = held(&mut world);
    let reply = world.perform(&edit.op);
    assert_eq!(deliver(&mut world, &edit, reply), Verdict::Accepted);
    let first = held(&mut world);
    // Performed when it was issued, at the first head: a faithful answer, delivered late.
    let first_reply = world.perform(&first.op);
    let smaller = Viewport {
        height: 96.,
        ..VIEWPORT
    };
    assert_eq!(world.engine.resize(smaller), Verdict::Accepted);
    world.present();
    world.type_draft("b");
    assert_eq!(world.press("add"), Verdict::Accepted);
    let edit = held(&mut world);
    let reply = world.perform(&edit.op);
    assert_eq!(deliver(&mut world, &edit, reply), Verdict::Accepted);
    let second = held(&mut world);
    (world, first, first_reply, second)
}

static NOTES_WITH_IDS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn titles(world: &World) -> Vec<String> {
    world.window().into_iter().map(|(_, t)| t).collect()
}

#[test]
fn a_superseded_read_changes_nothing_in_either_order() {
    // The newer read first, then the superseded one, performed late at the newer head.
    let (mut world, first, _, second) = two_reads();
    let reply = world.perform(&second.op);
    assert_eq!(deliver(&mut world, &second, reply), Verdict::Accepted);
    assert_eq!(titles(&world), ["a", "b"]);
    let late = world.perform(&first.op);
    assert_eq!(deliver(&mut world, &first, late), Verdict::Cancelled);
    assert_eq!(titles(&world), ["a", "b"]);
    // The superseded read's faithful answer first, then the newer read.
    let (mut world, first, first_reply, second) = two_reads();
    assert_eq!(deliver(&mut world, &first, first_reply), Verdict::Cancelled);
    let reply = world.perform(&second.op);
    assert_eq!(deliver(&mut world, &second, reply), Verdict::Accepted);
    assert_eq!(titles(&world), ["a", "b"]);
    assert_eq!(failed(&world), None);
    // A delayed failure of the superseded read, after the newer one succeeded.
    let (mut world, first, _, second) = two_reads();
    let reply = world.perform(&second.op);
    assert_eq!(deliver(&mut world, &second, reply), Verdict::Accepted);
    let refused = CollectionReply::Read(Err(OriginRefusal::NotOpen));
    assert_eq!(deliver(&mut world, &first, refused), Verdict::Cancelled);
    assert_eq!(failed(&world), None, "a superseded read fails nothing");
    assert_eq!(titles(&world), ["a", "b"]);
    world.type_draft("c");
    assert_eq!(world.press("add"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(titles(&world), ["a", "b", "c"]);
}

/// The Notes envelope with `add`'s body an inline two-item `Map` whose callback ends where
/// one add's `Unit; Pop` marker begins.
fn marker_after_callback() -> Vec<u8> {
    let bytes = callback_marker(false).expect("the encoder admits the hand-built plan");
    CollectionPlan::decode(&bytes, exact_plan::collection::Admission::Open)
        .expect("the decoder admits the hand-built plan");
    bytes
}

#[test]
fn a_marker_inside_a_callback_body_is_refused_at_decode() {
    let refused = callback_marker(true);
    assert!(
        matches!(
            refused,
            Err(exact_plan::collection::Error::Collection {
                reason: exact_plan::collection::Refusal::Statement,
                ..
            })
        ),
        "{:?}",
        refused.map(|_| ())
    );
}

/// The Notes envelope with `add`'s body an inline two-item `Map` and one add's `Unit; Pop`
/// marker at the callback's end, or `inside` its body.
fn callback_marker(inside: bool) -> Result<Vec<u8>, exact_plan::collection::Error> {
    let opened = CollectionPlan::decode(
        &envelope(&notes(false)),
        exact_plan::collection::Admission::Open,
    )
    .unwrap();
    let plan = opened.plan().clone();
    let mut declaration: Declaration = opened.declaration().clone();
    let add = ActionsId(
        plan.actions
            .iter()
            .position(|a| plan.str(a.name) == "add")
            .unwrap() as u32,
    );
    let argument = (declaration.sites.iter())
        .find(|s| s.action == add)
        .unwrap()
        .argument;
    let mut builder = PlanBuilder::from_plan(plan);
    let mut body = Asm::new();
    let end = body.label();
    body.number(1.)
        .number(2.)
        .list(2)
        .each_item(Opcode::Map, end);
    let mut marker = body.position();
    if inside {
        body.simple(Opcode::Unit).simple(Opcode::Pop);
    }
    body.number(0.);
    body.place(end);
    if !inside {
        marker = body.position();
        body.simple(Opcode::Unit).simple(Opcode::Pop);
    }
    body.simple(Opcode::Pop).simple(Opcode::Unit);
    let body = builder.code(body);
    builder.set_action_body(add, body);
    let mut sites = vec![WriteSite {
        action: add,
        statement_offset: marker,
        operation: Operation::Add,
        argument,
        result: None,
        pending: None,
    }];
    sites.extend(
        declaration
            .sites
            .iter()
            .filter(|s| s.action != add)
            .cloned(),
    );
    sites.sort_by_key(|s| (s.action.0, s.statement_offset));
    declaration.sites = sites.into();
    let plan = builder.finish().unwrap();
    CollectionPlan::encode(&plan, &[declaration])
}

#[test]
fn a_marker_fires_once_when_its_instruction_runs() {
    let mut world = World::from_envelope(&marker_after_callback(), counting(1), 0);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    world.type_draft("once");
    assert_eq!(world.press("add"), Verdict::Accepted);
    assert_eq!(world.engine.counts().captures, 1, "one point");
    assert_eq!(world.draws().len(), 1, "one draw");
    let edit = held(&mut world);
    let CollectionOp::Edit(edit) = &edit.op else {
        panic!("an edit")
    };
    assert_eq!(edit.writes.len(), 1);
}

#[test]
fn capture_refuses_a_number_the_port_cannot_take() {
    let mut source = once(
        &notes(false),
        "  title: string,\n",
        "  title: string,\n  rank: number,\n",
    );
    source = once(
        &source,
        "  state draft = \"\"\n",
        "  state draft = \"\"\n  state zero = 0\n",
    );
    source = once(
        &source,
        "notes.add(Note(title=draft))",
        "notes.add(Note(title=draft, rank=1 / zero))",
    );
    source = once(
        &source,
        "Note(id=n.id, title=draft)",
        "Note(id=n.id, title=draft, rank=0)",
    );
    let mut world = opened(&source, 0);
    world.type_draft("infinite");
    let turn = world.engine.next_turn_index();
    assert_eq!(world.press("add"), Verdict::CommitRefused);
    assert_eq!(world.take(), 0, "nothing is released");
    assert_eq!(world.port_edits, 0);
    let mut notes = world.engine.engine().journal_lines();
    if let Some(refused) = world.engine.engine().action_refusal(turn) {
        notes.push(refused.message(world.engine.engine().plan()));
    }
    assert!(
        notes.iter().any(|line| line.contains("finite")),
        "{notes:?}"
    );
}

#[test]
fn a_reconciliation_is_final() {
    let mut world = opened(NOTES_WITH_IDS.get_or_init(|| notes(false)), 0);
    world.type_draft("a");
    assert_eq!(world.press("add"), Verdict::Accepted);
    let edit = held(&mut world);
    let CollectionOp::Edit(sent) = &edit.op else {
        panic!("an edit")
    };
    let op = sent.op;
    let reconcile = CollectionReply::Edited(EditDelivery::Reconcile { op });
    assert_eq!(deliver(&mut world, &edit, reconcile), Verdict::Accepted);
    assert_eq!(failed(&world).as_deref(), Some("collection-recovery"));
    // A late answer for that operation is refused and changes nothing.
    let late = CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed {
        op,
        head: OriginHead {
            seq: 1,
            last_op: Some(op),
        },
    }));
    assert!(
        world.engine.fits(&edit.capability, late.clone()).is_err(),
        "fits refuses it"
    );
    let verdict = deliver(&mut world, &edit, late);
    assert!(matches!(verdict, Verdict::Consumed | Verdict::ReplyRefused));
    let refused = CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
        op,
        why: OriginRefusal::NotOpen,
    }));
    assert!(world.engine.fits(&edit.capability, refused).is_err());
    assert_eq!(world.take(), 0, "no read follows");
    assert_eq!(world.engine.head().map(|h| h.seq), Some(0));
    world.type_draft("b");
    assert_eq!(world.press("add"), Verdict::Accepted);
    assert_eq!(
        world.take(),
        0,
        "no write is admitted after a reconciliation"
    );
    assert_eq!(failed(&world).as_deref(), Some("collection-recovery"));
}
