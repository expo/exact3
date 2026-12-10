//! A publication against the public entry it follows, a status load against the pre-turn
//! snapshot, a discard against what its attempt wrote, a retry against what changed, and a
//! window at the posted edit's successor against the edit it holds (LLP 1172.026.006 §4–6).
mod support;
use exact_collection_api::origin::Uncertain;
use exact_collection_door::Write;
use exact_collection_door::*;
use exact_engine_api::ScrollMotion;
use exact_engine_api::*;
use exact_plan::Value;
use support::*;

/// Notes with a named add that marks itself sent, an action that disarms the view's trap,
/// a list with a test identity and edges `start` and `end` (when given), and a view that
/// refuses every turn in which each of `conditions` holds while the trap is armed.
fn guarded(conditions: &[&str], actions: &str, edges: Option<(&str, &str)>) -> String {
    let mut source = once(
        &notes(true),
        "  state draft = \"\"\n",
        "  state draft = \"\"\n  state armed = true\n  state sent = false\n  state zero = 0\n",
    );
    source = once(
        &source,
        "  action remove(k: string):\n",
        &format!(
            "  action named:\n    write added = notes.add(Note(title=draft))\n    sent = true\n  action disarm:\n    armed = false\n{actions}  action remove(k: string):\n"
        ),
    );
    let reach = match edges {
        Some((start, end)) => format!(" reach-margin=\"0px\" reachstart={start} reachend={end}"),
        None => String::new(),
    };
    source = once(
        &source,
        "estimated-item-height=48:\n",
        &format!("estimated-item-height=48{reach} testId=\"list\":\n"),
    );
    let mut guard = String::from("      if armed:\n");
    let mut indent = String::from("        ");
    for condition in conditions {
        guard.push_str(&format!("{indent}if {condition}:\n"));
        indent.push_str("  ");
    }
    guard.push_str(&format!("{indent}for i in range(1 / zero) key=i:\n"));
    guard.push_str(&format!("{indent}  text \"never\"\n"));
    if conditions.is_empty() {
        guard.clear();
    }
    once(
        &source,
        "      button \"Add note\" press=add testId=\"add\"\n",
        &format!(
            "      button \"Add note\" press=add testId=\"add\"\n      button \"Named\" press=named testId=\"named\"\n      button \"Disarm\" press=disarm testId=\"disarm\"\n{guard}"
        ),
    )
}

fn opened_with(source: &str, rows: usize) -> World {
    let mut world = World::with_rows(source, counting(1), rows);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    world
}

fn flag(world: &World, slot: &str) -> bool {
    match world.slot(slot) {
        Value::Bool(b) => b,
        other => panic!("{slot} is {other:?}"),
    }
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

fn written(turn: &Turn) -> Vec<String> {
    turn.writes.iter().map(|w| w.slot.clone()).collect()
}

/// Post `event` and run it as one public entry.
fn post_run(world: &mut World, event: Event) -> Verdict {
    let posted = world.engine.post(event);
    let verdict = if posted == Verdict::Queued {
        world.engine.run()
    } else {
        posted
    };
    world.present();
    verdict
}

fn scroll(world: &mut World) -> Verdict {
    let node = world.node("list").expect("the list");
    let event = Event::Scroll {
        node,
        motion: ScrollMotion::By(0.0),
        position: None,
    };
    post_run(world, event)
}

/// Open, name an add, and leave its committed answer and window owed: both of their turns
/// are refused by the armed view.
fn owing(conditions: &[&str]) -> World {
    owing_in(&guarded(conditions, "", None))
}

fn owing_in(source: &str) -> World {
    let mut world = opened_with(source, 0);
    world.type_draft("one");
    assert_eq!(world.press("named"), Verdict::Accepted);
    for _ in 0..2 {
        let work = held(&mut world);
        let reply = world.perform(&work.op);
        assert_eq!(deliver(&mut world, &work, reply), Verdict::CommitRefused);
    }
    assert!(flag(&world, "#collection:pending:added"));
    world
}

#[test]
fn an_owed_publication_follows_the_scroll_whose_record_keeps_its_position() {
    let mut world = owing(&["sent", "!pending(added)"]);
    let from = world.engine.next_turn_index();
    assert_eq!(scroll(&mut world), Verdict::Accepted);
    let turns = world.engine.turns(from);
    assert_eq!(
        turns.len(),
        2,
        "the scroll's turn and the publication's: {turns:?}"
    );
    assert!(
        matches!(
            turns[0].cause,
            Cause::Event(Event::Scroll {
                position: Some(_),
                ..
            })
        ),
        "the scroll's own record holds its resolved position: {:?}",
        turns[0].cause
    );
    assert!(
        matches!(turns[1].cause, Cause::Deliver(_)),
        "the publication keeps its own cause: {:?}",
        turns[1].cause
    );
    assert_eq!(
        turns[1].verdict,
        Verdict::CommitRefused,
        "the view refuses it"
    );
}

#[test]
fn a_later_edge_reads_the_status_an_earlier_edge_wrote_as_it_was_before_the_turn() {
    let actions = concat!(
        "  action edgeSave:\n",
        "    write edged = notes.add(Note(title=\"first\"))\n",
        "  action edgeRead:\n",
        "    write notes.add(Note(title=`${pending(edged)}`))\n",
    );
    let mut world = opened_with(&guarded(&[], actions, Some(("edgeSave", "edgeRead"))), 2);
    assert_eq!(scroll(&mut world), Verdict::Accepted);
    let edit = held(&mut world);
    let CollectionOp::Edit(edit) = &edit.op else {
        panic!("an edit")
    };
    let titles: Vec<String> = (edit.writes.iter())
        .map(|write| match write {
            Write::Add(row) => match &row.fields[1] {
                exact_collection_api::Value::Text(title) => title.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        })
        .collect();
    // Each edge's add enters the list in its turn, so the edges, reached again, run again.
    assert_eq!(
        titles,
        ["first", "first", "first", "false", "false", "false", "false"],
        "a status load in a write argument sees the pre-turn snapshot"
    );
}

#[test]
fn a_discarded_busy_attempt_owes_back_only_the_result_it_wrote() {
    let actions = concat!(
        "  action edgeSave:\n",
        "    write edged = notes.remove(\"absent\")\n",
        "  action edgeTrap:\n",
        "    zero = range(1 / zero).length\n",
    );
    let source = once(
        &guarded(&[], actions, Some(("edgeSave", "edgeTrap"))),
        "      button \"Disarm\"",
        "      button \"Edge\" press=edgeSave testId=\"edge\"\n      button \"Disarm\"",
    );
    let mut world = opened_with(&source, 2);
    // Eight earlier attempts wait for their outcome.
    for _ in 0..8 {
        assert_eq!(world.press("edge"), Verdict::Accepted);
    }
    assert_eq!(world.take(), 1);
    assert!(flag(&world, "#collection:pending:edged"));
    // The start edge's commit stands and writes collection-busy; the end edge traps. The
    // publication of what the refused scroll discarded follows it before it returns.
    let from = world.engine.next_turn_index();
    assert_eq!(scroll(&mut world), Verdict::CommitRefused);
    let turns = world.engine.turns(from);
    assert_eq!(
        turns.len(),
        2,
        "the scroll's turn and the publication's: {turns:?}"
    );
    assert_eq!(
        written(&turns[1]),
        ["#collection:failure:edged"],
        "only the result slot the busy attempt wrote is owed back"
    );
    assert!(
        flag(&world, "#collection:pending:edged"),
        "still outstanding"
    );
}

#[test]
fn a_refused_publication_is_not_retried_after_turns_that_wrote_nothing() {
    let mut world = opened_with(&guarded(&["failed(notes)"], "", None), 0);
    world.arrange_uncertain(Uncertain::Applied);
    world.type_draft("one");
    assert_eq!(world.press("named"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::CommitRefused]);
    let clock = Event::Clock { by_ms: Some(5.0) };
    // What is owed and not yet attempted is published after the next accepted entry.
    let from = world.engine.next_turn_index();
    assert_eq!(post_run(&mut world, clock.clone()), Verdict::Accepted);
    let turns = world.engine.turns(from);
    assert_eq!(
        turns.len(),
        2,
        "the clock's turn and one publication: {turns:?}"
    );
    assert_eq!(turns[1].verdict, Verdict::CommitRefused);
    // Quiet accepted advances change nothing the view reads: no further attempt.
    let from = world.engine.next_turn_index();
    for _ in 0..8 {
        assert_eq!(post_run(&mut world, clock.clone()), Verdict::Accepted);
    }
    let turns = world.engine.turns(from);
    assert_eq!(
        turns.len(),
        8,
        "eight quiet advances record eight turns: {turns:?}"
    );
    assert!(turns.iter().all(|t| matches!(t.cause, Cause::Event(_))));
    // An accepted turn that writes a slot retries it.
    let from = world.engine.next_turn_index();
    assert_eq!(world.press("disarm"), Verdict::Accepted);
    let turns = world.engine.turns(from);
    assert_eq!(turns.len(), 2, "{turns:?}");
    assert_eq!(turns[1].verdict, Verdict::Accepted);
}

#[test]
fn a_faithful_window_at_the_posted_edits_successor_covers_it_and_asks_no_second_read() {
    let mut world = opened_with(&notes(false), 0);
    world.type_draft("a");
    assert_eq!(world.press("add"), Verdict::Accepted);
    let edit = held(&mut world);
    let reply = world.perform(&edit.op);
    assert_eq!(deliver(&mut world, &edit, reply), Verdict::Accepted);
    let first_read = held(&mut world);
    world.type_draft("b");
    assert_eq!(world.press("add"), Verdict::Accepted);
    let second = held(&mut world);
    let second_reply = world.perform(&second.op);
    // The first read, performed now, answers at the second edit's head: the settled
    // head's successor, while the second edit's reply is held. It holds both edits.
    let ahead = world.perform(&first_read.op);
    assert_eq!(
        deliver(&mut world, &first_read, ahead.clone()),
        Verdict::Accepted
    );
    assert_eq!(
        world
            .engine
            .deliver_collection(&first_read.capability, ahead),
        Verdict::Consumed,
        "the ticket is spent"
    );
    assert_eq!(world.slot("#collection:failure:notes"), Value::Option(None));
    let titles: Vec<String> = world.window().into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["a", "b"]);
    assert_eq!(
        deliver(&mut world, &second, second_reply),
        Verdict::Accepted
    );
    assert_eq!(world.take(), 0, "a window already holds the edit: no read");
    let titles: Vec<String> = world.window().into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["a", "b"]);
}

#[test]
fn a_clock_advance_that_fires_several_callbacks_publishes_once_after_it() {
    let actions = concat!(
        "  action tick:\n",
        "    sent = !sent\n",
        "  task ticker mount:\n",
        "    every(10, tick)\n",
    );
    let mut world = owing_in(&guarded(&["sent", "!pending(added)"], actions, None));
    let from = world.engine.next_turn_index();
    let clock = Event::Clock { by_ms: Some(35.0) };
    post_run(&mut world, clock);
    let turns = world.engine.turns(from);
    let publications = turns
        .iter()
        .filter(|t| matches!(t.cause, Cause::Deliver(_)));
    assert_eq!(publications.count(), 1, "one publication: {turns:?}");
    assert!(
        matches!(turns.last().map(|t| &t.cause), Some(Cause::Deliver(_))),
        "after the advance: {turns:?}"
    );
    let callbacks = turns
        .iter()
        .filter(|t| !matches!(t.cause, Cause::Deliver(_)));
    assert!(
        callbacks.count() >= 3,
        "each callback is its own turn: {turns:?}"
    );
}
