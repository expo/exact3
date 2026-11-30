//! An answer is checked against the work it answers before anything is spent, one read is
//! live at a time, a marker fires once, capture refuses what the port cannot take, and a
//! reconciliation is final (LLP 1172.026.006 §4–6).
mod support;
use exact_collection_door::*;
use exact_engine_api::*;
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
    declaration.sites = sites;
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
        "  title: string\n",
        "  title: string\n  rank: number\n",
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
    assert_eq!(world.press("add"), Verdict::CommitRefused);
    assert_eq!(world.take(), 0, "nothing is released");
    assert_eq!(world.port_edits, 0);
    let journal: Vec<String> = (world.engine.runner().unwrap().journal())
        .map(Into::into)
        .collect();
    assert!(
        journal.iter().any(|line| line.contains("finite")),
        "{journal:?}"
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
