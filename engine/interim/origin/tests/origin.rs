//! The first slice of LLP 1172.026.006 §9 patch 3 on the hostless runner: one edit through
//! the origin's interim and one acknowledged window.
mod support;
use exact_collection_api::origin::Uncertain;
use exact_collection_door::Write;
use exact_collection_door::*;
use exact_engine_api::*;
use exact_plan::Value;
use exact_runner::runner::{DrawRefusal, Draws, RecordedDraw};
use support::*;

/// Notes with a three-point row action, a named add, an action whose turn is refused after
/// its write, and an action with two adds.
fn wider() -> String {
    let mut source = notes(true);
    source = once(
        &source,
        "  state draft = \"\"\n",
        "  state draft = \"\"\n  state divisor = 1\n",
    );
    source = once(
        &source,
        "  action remove(k: string)\n",
        concat!(
            "  action triple(n: Note)\n",
            "    write notes.add(Note(title=draft))\n",
            "    write tripled = notes.put(Note(id=n.id, title=draft))\n",
            "    write notes.remove(n.id)\n",
            "    draft = \"changed\"\n",
            "  action named\n",
            "    write added = notes.add(Note(title=draft))\n",
            "  action refused\n",
            "    write notes.add(Note(title=draft))\n",
            "    divisor = 0\n",
            "  action two\n",
            "    write notes.add(Note(title=draft))\n",
            "    write notes.add(Note(title=\"second\"))\n",
            "  action remove(k: string)\n",
        ),
    );
    source = once(
        &source,
        "      button \"Add note\" press=add testId=\"add\"\n",
        concat!(
            "      button \"Add note\" press=add testId=\"add\"\n",
            "      button \"Named\" press=named testId=\"named\"\n",
            "      button \"Refused\" press=refused testId=\"refused\"\n",
            "      button \"Two\" press=two testId=\"two\"\n",
            "      for i in range(1 / divisor) key=i\n",
            "        text \"guard\"\n",
        ),
    );
    once(
        &source,
        "            button \"Remove\"",
        "            button \"Triple\" press=triple(n) testId=`triple-${n.title}`\n            button \"Remove\"",
    )
}

fn flag(world: &World, slot: &str) -> bool {
    match world.slot(slot) {
        Value::Bool(b) => b,
        other => panic!("{slot} is {other:?}"),
    }
}

fn failure(world: &World, slot: &str) -> Option<(String, String, String)> {
    match world.slot(slot) {
        Value::Option(None) => None,
        Value::Option(Some(record)) => {
            let Value::Record(f) = &*record else {
                panic!("a Failure")
            };
            let s = |i: usize| f[i].as_str().unwrap().to_owned();
            Some((s(0), s(1), s(2)))
        }
        other => panic!("{slot} is {other:?}"),
    }
}

/// (opening, current, failed(notes)) and a named write's pending.
fn trace(world: &World, named: &str) -> (bool, bool, bool, bool) {
    (
        flag(world, "#collection:pending:notes"),
        flag(world, "#collection:current:notes"),
        failure(world, "#collection:failure:notes").is_some(),
        flag(world, &format!("#collection:pending:{named}")),
    )
}

fn add(world: &mut World, title: &str) -> String {
    world.type_draft(title);
    assert_eq!(world.press("add"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    let (key, _) = world
        .window()
        .into_iter()
        .find(|(_, t)| t == title)
        .expect("the added row is presented");
    key
}

fn opened(source: &str, draws: Draws) -> World {
    let mut world = World::new(source, draws);
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    world
}

fn held_edit(world: &mut World) -> CollectionWork<exact_engine_origin::CollectionCapability> {
    assert_eq!(world.take(), 1);
    let work = world.held.pop_front().unwrap();
    assert!(matches!(work.op, CollectionOp::Edit(_)), "{:?}", work.op);
    work
}

#[test]
fn origin_write_captures_pre_turn_arguments() {
    let mut world = opened(&wider(), counting(1));
    let seed = add(&mut world, "seed");
    world.type_draft("before");
    let before = trace(&world, "tripled");
    assert_eq!(world.press("triple-seed"), Verdict::Accepted);
    let during = trace(&world, "tripled");
    // The reference, read from the source: three points in statement order, each argument
    // reading the draft as it was before the turn; the add's key is the second draw.
    let made = key(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let row = |id: &str| text_row(world.shape, &[id, "before"]);
    let expected = vec![
        Write::Add(row(&made)),
        Write::Put(row(&seed)),
        Write::Remove(vec![exact_collection_api::Value::Text(seed.clone())]),
    ];
    let work = held_edit(&mut world);
    let CollectionOp::Edit(edit) = &work.op else {
        unreachable!()
    };
    assert_eq!(edit.writes, expected);
    assert_eq!(
        edit.op,
        OperationId {
            epoch: 3,
            counter: 2
        }
    );
    assert_eq!(edit.expected_head.seq, 1);
    assert_eq!(world.slot("draft"), Value::str("changed"));
    let reply = world.perform(&work.op);
    assert_eq!(
        world.engine.deliver_collection(&work.capability, reply),
        Verdict::Accepted
    );
    world.present();
    let after = trace(&world, "tripled");
    assert_eq!(world.serve(), [Verdict::Accepted]);
    assert_eq!(
        [before, during, after],
        [
            (false, true, false, false),
            (false, true, false, true),
            (false, true, false, false)
        ]
    );
    assert_eq!(world.window(), [(made, "before".to_owned())]);
}

#[test]
fn origin_refused_action_has_no_admitted_edit() {
    let mut world = opened(&wider(), counting(1));
    add(&mut world, "kept");
    let (head, draws, window) = (world.engine.head(), world.draws().len(), world.window());
    let counts = world.engine.counts();
    world.type_draft("lost");
    assert_eq!(world.press("refused"), Verdict::CommitRefused);
    assert_eq!(world.take(), 0, "a refused turn releases no edit");
    assert!(world.engine.head() == head, "the head is as it was");
    assert_eq!(world.engine.counts().edits, counts.edits);
    assert_eq!(world.window(), window);
    assert_eq!(
        world.draws().len(),
        draws + 1,
        "the refused turn's draw is recorded"
    );
    // The next accepted edit takes the next operation, as if the refused turn never ran.
    world.type_draft("next");
    assert_eq!(world.press("add"), Verdict::Accepted);
    let work = held_edit(&mut world);
    let CollectionOp::Edit(edit) = &work.op else {
        unreachable!()
    };
    assert_eq!(edit.op.counter, 2);
}

#[test]
fn origin_one_add_presents_one_row() {
    let mut world = opened(&notes(true), counting(1));
    let mut model = Model::default();
    assert_eq!(world.window(), model.window(256));
    assert!(world.shown_titles().is_empty());
    // Keys come from the fixture's draws: `counting(1)` draws 1, 2, 3 in turn.
    let drawn = |n: u8| key(&[n, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let alpha = drawn(1);
    model.rows.insert(alpha.clone(), "alpha".into());
    world.type_draft("alpha");
    assert_eq!(world.press("add"), Verdict::Accepted);
    assert_eq!(world.window(), model.window(256), "the admitting turn");
    let work = held_edit(&mut world);
    let reply = world.perform(&work.op);
    assert_eq!(
        world.engine.deliver_collection(&work.capability, reply),
        Verdict::Accepted
    );
    world.present();
    assert_eq!(
        world.window(),
        model.window(256),
        "between reply and window"
    );
    assert_eq!(world.serve(), [Verdict::Accepted]);
    assert_eq!(world.window(), model.window(256));
    assert!(world.node(&format!("row-{alpha}")).is_some());
    for (n, title) in [(2, "beta"), (3, "gamma")] {
        add(&mut world, title);
        model.rows.insert(drawn(n), title.into());
    }
    assert_eq!(world.window(), model.window(256));
    assert_eq!(world.shown_titles(), ["alpha", "beta", "gamma"]);
    // A same-key put binds exactly that row.
    world.type_draft("beta two");
    assert_eq!(world.press("save-beta"), Verdict::Accepted);
    assert!(flag(&world, "#collection:pending:saved"));
    // The admitting turn changes the row; its window keeps the row's object.
    let work = world.engine.runner().unwrap().last_instance_work();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    model.rows.insert(drawn(2), "beta two".into());
    assert_eq!(world.window(), model.window(256));
    assert_eq!(world.shown_titles(), ["alpha", "beta two", "gamma"]);
    assert!(!flag(&world, "#collection:pending:saved"));
    // One changed row: it alone is keyed and bound again; the other two are kept.
    assert_eq!(
        (work.rows_keyed, work.rows_reused),
        (1, 2),
        "an unrelated row was keyed or rebound: {work:?}"
    );
    let counts = world.engine.counts();
    assert_eq!((counts.entering, counts.changed, counts.leaving), (3, 1, 0));
    // Remove.
    assert_eq!(world.press("remove-alpha"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    model.rows.remove(&alpha);
    assert_eq!(world.window(), model.window(256));
    assert_eq!(world.shown_titles(), ["beta two", "gamma"]);
    assert_eq!(world.engine.counts().leaving, 1);
}

fn second_world(session_source: &str) -> World {
    let mut other = World::new(session_source, counting(9));
    other.open();
    other
}

#[test]
fn origin_collection_delivery_has_distinct_authority() {
    let source = once(
        &notes(true),
        "component Notes\n",
        concat!(
            "source read(n: number) as shape Note\n",
            "  url \"https://notes.example/{n}\"\n",
            "component Notes\n",
            "  resource remote = read(1) as shape Note else empty()\n",
        ),
    );
    let mut world = World::new(&source, counting(1));
    world.open();
    // Wrong kind on the open: a window answer to the open's capability.
    assert_eq!(world.take(), 1);
    let open = world.held.pop_front().unwrap();
    let window = CollectionReply::Read(Ok(OriginWindow {
        head: OriginHead::default(),
        rows: vec![],
    }));
    assert_eq!(
        world.engine.deliver_collection(&open.capability, window),
        Verdict::ReplyRefused
    );
    assert!(flag(&world, "#collection:pending:notes"));
    let reply = world.perform(&open.op);
    assert_eq!(
        world.engine.deliver_collection(&open.capability, reply),
        Verdict::Accepted
    );
    assert_eq!(world.serve(), [Verdict::Accepted]);
    let http = world.engine.take_work();
    assert_eq!(http.len(), 1, "the resource asks once");
    world.type_draft("one");
    assert_eq!(world.press("add"), Verdict::Accepted);
    let admitted = world.window();
    assert_eq!(admitted.len(), 1, "the admitting turn presents the row");
    let edit = held_edit(&mut world);
    let reply = world.perform(&edit.op);
    // Foreign: another session's capability. Stale: an earlier construction's.
    let mut other = second_world(&source);
    other.take();
    let foreign = other.held.pop_front().unwrap();
    assert_eq!(
        world
            .engine
            .deliver_collection(&foreign.capability, reply.clone()),
        Verdict::StaleGeneration
    );
    // Wrong kind: an open's answer to the edit's capability.
    let opened = CollectionReply::Opened(Ok(OriginHead::default()));
    assert_eq!(
        world.engine.deliver_collection(&edit.capability, opened),
        Verdict::ReplyRefused
    );
    // Wrong operation: an answer naming another operation.
    let CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) = &reply
    else {
        panic!("{reply:?}")
    };
    let other_op = OperationId {
        epoch: 3,
        counter: 99,
    };
    let wrong = CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed {
        op: other_op,
        head: *head,
    }));
    assert_eq!(
        world.engine.deliver_collection(&edit.capability, wrong),
        Verdict::ReplyRefused
    );
    assert_eq!(
        world.window(),
        admitted,
        "no refused delivery settled anything"
    );
    assert_eq!(world.engine.head().unwrap().seq, 0, "the head is as it was");
    // The admitted answer settles once.
    assert_eq!(
        world
            .engine
            .deliver_collection(&edit.capability, reply.clone()),
        Verdict::Accepted
    );
    assert_eq!(
        world.engine.deliver_collection(&edit.capability, reply),
        Verdict::Consumed
    );
    world.present();
    assert_eq!(world.serve(), [Verdict::Accepted]);
    assert_eq!(world.window().len(), 1);
    // The outstanding HTTP ticket still settles.
    let body = br#"{"id":"r","title":"remote"}"#.to_vec();
    let answer = Reply::Response {
        status: 200,
        headers: vec![],
        body,
    };
    assert_eq!(
        world.engine.deliver(&http[0].capability, answer),
        Verdict::Accepted
    );
}

#[test]
fn origin_collection_delivery_refuses_another_session() {
    let mut world = opened(&notes(true), counting(1));
    let bytes = envelope(&notes(true));
    let origin = exact_engine_origin::Origin {
        app_id: APP.into(),
        epoch: 3,
        draws: counting(1),
    };
    let mut other = exact_engine_origin::Collecting::new(
        &bytes,
        8,
        Box::new(NoText),
        VIEWPORT,
        exact_engine_interim::Links::ALL,
        origin,
    )
    .unwrap();
    other.open("/").unwrap();
    let foreign = other.take_collection_work().remove(0);
    let reply = CollectionReply::Opened(Ok(OriginHead::default()));
    assert_eq!(
        world.engine.deliver_collection(&foreign.capability, reply),
        Verdict::WrongSession
    );
}

struct NoText;
impl Platform for NoText {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 0.,
            height: size,
            baseline: size,
        }
    }
}

/// The session's rows after `two` with the draft "first": the first add titled from the
/// draft, the second "second", each under its draw's key, in key order.
fn session_rows(world: &mut World) -> Vec<(String, String)> {
    world.type_draft("first");
    assert_eq!(world.press("two"), Verdict::Accepted);
    world.serve();
    world.window()
}

/// The rows `two` makes under `counting(5)`: the draws 5 and 6, from the draw function.
fn expected_rows() -> Vec<(String, String)> {
    let drawn = |n: u8| {
        let mut bytes = [0u8; 16];
        bytes[0] = n;
        key(&bytes)
    };
    vec![
        (drawn(5), "first".to_owned()),
        (drawn(6), "second".to_owned()),
    ]
}

#[test]
fn origin_draws_replay() {
    let mut recorded = opened(&wider(), counting(5));
    let rows = session_rows(&mut recorded);
    let draws = recorded.draws();
    assert_eq!(draws.len(), 2);
    assert_eq!(rows, expected_rows());
    let replay = |draws: Vec<RecordedDraw>| {
        let mut world = opened(&wider(), Draws::Replay(draws.into()));
        world.type_draft("first");
        let verdict = world.press("two");
        (world, verdict)
    };
    let (mut same, verdict) = replay(draws.clone());
    assert_eq!(verdict, Verdict::Accepted);
    same.serve();
    assert_eq!(same.window(), expected_rows());
    assert_eq!(same.engine.finish_replay(), Ok(()));
    let turn = draws[0].turn;
    let refused = |draws: Vec<RecordedDraw>| {
        let (world, verdict) = replay(draws);
        assert_eq!(verdict, Verdict::CommitRefused);
        assert_eq!(world.engine.head().map(|h| h.seq), Some(0));
        world.engine.draw_refusal()
    };
    assert_eq!(
        refused(draws[..1].to_vec()),
        Some(DrawRefusal::Missing {
            turn,
            site: draws[1].site
        })
    );
    let mut extra = draws.clone();
    extra.push(RecordedDraw {
        turn,
        site: draws[1].site,
        bytes: vec![7; 16],
    });
    assert_eq!(
        refused(extra),
        Some(DrawRefusal::Extra {
            turn,
            site: draws[1].site
        })
    );
    let mut truncated = draws.clone();
    truncated[1].bytes.truncate(4);
    assert_eq!(
        refused(truncated),
        Some(DrawRefusal::Truncated {
            turn,
            site: draws[1].site,
            len: 4
        })
    );
    let mut swapped = draws.clone();
    swapped.swap(0, 1);
    assert_eq!(
        refused(swapped),
        Some(DrawRefusal::Order {
            turn,
            site: draws[0].site,
            recorded: draws[1].site
        })
    );
    // Draws left over after the session's last turn are refused at its end.
    let mut left = draws.clone();
    left.push(RecordedDraw {
        turn: turn + 5,
        site: 0,
        bytes: vec![1; 16],
    });
    let (mut world, verdict) = replay(left);
    assert_eq!(verdict, Verdict::Accepted);
    world.serve();
    assert_eq!(
        world.engine.finish_replay(),
        Err(DrawRefusal::Extra {
            turn: turn + 5,
            site: 0
        })
    );
}

#[test]
fn origin_ninth_edit_without_an_outcome_is_refused_at_admission() {
    let mut world = opened(&wider(), counting(1));
    world.type_draft("one");
    for n in 1..=8 {
        assert_eq!(world.press("named"), Verdict::Accepted);
        assert!(flag(&world, "#collection:pending:added"));
        assert_eq!(failure(&world, "#collection:failure:added"), None, "{n}");
    }
    let edit = held_edit(&mut world);
    assert_eq!(world.press("named"), Verdict::Accepted);
    let busy = failure(&world, "#collection:failure:added").expect("a refusal the author reads");
    assert_eq!(busy.0, "collection-busy");
    assert!(busy.1.contains("wait"), "{busy:?}");
    assert_eq!(world.take(), 0, "no further edit is released");
    assert_eq!(world.press("add"), Verdict::Accepted);
    assert_eq!(world.take(), 0);
    let journal: Vec<String> = world
        .engine
        .runner()
        .unwrap()
        .journal()
        .map(Into::into)
        .collect();
    assert!(
        journal
            .iter()
            .any(|l| l.contains("refused at admission (collection-busy)")),
        "{journal:?}"
    );
    // The posted edit settles and frees its slot in that turn; admission clears the
    // failure.
    let reply = world.perform(&edit.op);
    assert_eq!(
        world.engine.deliver_collection(&edit.capability, reply),
        Verdict::Accepted
    );
    world.present();
    assert_eq!(world.press("named"), Verdict::Accepted);
    assert_eq!(failure(&world, "#collection:failure:added"), None);
}

#[test]
fn origin_open_refused_fails_the_collection() {
    let mut world = World::new(&notes(true), counting(1));
    world.open();
    assert!(flag(&world, "#collection:pending:notes"));
    assert_eq!(world.take(), 1);
    let open = world.held.pop_front().unwrap();
    let refused = CollectionReply::Opened(Err(OriginRefusal::Descriptor));
    assert_eq!(
        world.engine.deliver_collection(&open.capability, refused),
        Verdict::Accepted
    );
    world.present();
    assert!(!flag(&world, "#collection:pending:notes"));
    assert!(!flag(&world, "#collection:current:notes"));
    let why = failure(&world, "#collection:failure:notes").unwrap();
    assert_eq!(why.1, OriginRefusal::Descriptor.to_string());
    assert_eq!(why.2, "Descriptor");
    assert_eq!(world.take(), 0, "no window is read");
    assert!(world.window().is_empty());
    let shown = world.node("draft").is_some();
    assert!(shown);
}

#[test]
fn origin_refused_reply_sets_the_named_failure_and_changes_no_row() {
    let same = || Draws::Live(Box::new(|| [4; 16]));
    let mut world = opened(&wider(), same());
    world.type_draft("one");
    assert_eq!(world.press("named"), Verdict::Accepted);
    world.serve();
    let window = world.window();
    assert_eq!(window.len(), 1);
    world.type_draft("collides");
    assert_eq!(world.press("named"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted]);
    let why = failure(&world, "#collection:failure:added").expect("the latest attempt failed");
    assert_eq!(why.2, "KeyPresent");
    assert!(!flag(&world, "#collection:pending:added"));
    assert_eq!(world.window(), window);
}

#[test]
fn origin_reconcile_fails_the_collection_and_stops_admitting() {
    let mut world = opened(&wider(), counting(1));
    world.arrange_uncertain(Uncertain::Applied);
    world.type_draft("one");
    assert_eq!(world.press("named"), Verdict::Accepted);
    assert_eq!(world.serve(), [Verdict::Accepted]);
    let why = failure(&world, "#collection:failure:notes").unwrap();
    assert_eq!(why.2, "RecoveryRequired");
    assert!(
        flag(&world, "#collection:pending:added"),
        "the edit stays pending"
    );
    assert_eq!(world.press("named"), Verdict::Accepted);
    assert_eq!(
        failure(&world, "#collection:failure:added").unwrap().0,
        "collection-recovery"
    );
    assert_eq!(world.take(), 0);
}

#[test]
fn the_shell_engine_refuses_a_collection_envelope_by_name() {
    let bytes = envelope(&notes(false));
    let refused = exact_engine_shell::Shell::required_links(&bytes)
        .err()
        .unwrap();
    assert_eq!(
        refused,
        "the shell engine: collection \"notes\": select a target with a collection port"
    );
    let refused = exact_engine_shell::Shell::from_plan(
        &bytes,
        1,
        Box::new(NoText),
        VIEWPORT,
        exact_runner::RunnerLinks::ALL,
    )
    .err()
    .unwrap();
    assert!(
        refused.contains("select a target with a collection port"),
        "{refused}"
    );
}

#[test]
fn the_ordinary_interim_refuses_a_collection_envelope() {
    let bytes = envelope(&notes(false));
    let refused = exact_engine_interim::Interim::required_links(&bytes)
        .err()
        .unwrap();
    // The ordinary interim links no collection code: the envelope fails its magic.
    assert_eq!(refused, "BadMagic");
}

#[test]
fn origin_refused_window_turn_leaves_the_collection_as_it_was() {
    let source = once(
        &notes(true),
        "  state draft = \"\"\n",
        "  state draft = \"\"\n  state zero = 0\n",
    );
    let source = once(
        &source,
        "  action remove(k: string)\n",
        "  action stray\n    write notes.put(Note(id=\"zz\", title=draft))\n  action unstray\n    write notes.remove(\"zz\")\n  action remove(k: string)\n",
    );
    let source = once(
        &source,
        "press=add testId=\"add\"\n",
        "press=add testId=\"add\"\n      button \"Stray\" press=stray testId=\"stray\"\n      button \"Unstray\" press=unstray testId=\"unstray\"\n",
    );
    let source = once(
        &source,
        "            text n.title\n",
        concat!(
            "            text n.title\n",
            "            if n.title == \"boom\"\n",
            "              for i in range(1 / zero) key=i\n",
            "                text \"never\"\n",
        ),
    );
    // A first window the view cannot present leaves the collection opening.
    let mut first = World::new(&source, counting(1));
    let head = first.port.open(APP, "notes").unwrap();
    let row = text_row(first.shape, &["b", "boom"]);
    let seeded = first.port.edit(Edit {
        collection: collection_id(APP, "notes").unwrap(),
        op: OperationId {
            epoch: 1,
            counter: 1,
        },
        expected_head: head,
        writes: vec![Write::Put(row)],
    });
    assert!(matches!(
        seeded,
        EditDelivery::Answer(EditReply::Committed { .. })
    ));
    first.open();
    assert_eq!(first.serve(), [Verdict::Accepted, Verdict::CommitRefused]);
    assert!(flag(&first, "#collection:pending:notes"));
    assert!(!flag(&first, "#collection:current:notes"));
    assert!(first.window().is_empty());
    first.type_draft("next");
    assert_eq!(first.press("add"), Verdict::Accepted);
    assert_eq!(first.take(), 0, "an unpresented collection admits no edit");
    let journal: Vec<String> = first
        .engine
        .runner()
        .unwrap()
        .journal()
        .map(Into::into)
        .collect();
    assert!(
        journal.iter().any(|l| l.contains("collection-opening")),
        "{journal:?}"
    );

    let mut world = opened(&source, counting(1));
    add(&mut world, "kept");
    let window = world.window();
    world.type_draft("boom");
    // An admitting turn whose folded run the view cannot present is refused and admits
    // nothing.
    assert_eq!(world.press("add"), Verdict::CommitRefused);
    assert_eq!(world.take(), 0, "a refused turn admits nothing");
    assert_eq!(world.window(), window);
    // A put of a key the window lacks shows nothing; this port commits it, and its window
    // cannot be presented.
    assert_eq!(world.press("stray"), Verdict::Accepted);
    assert_eq!(world.window(), window, "the fold shows no absent key");
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::CommitRefused]);
    assert_eq!(
        world.window(),
        window,
        "the refused window turn presented nothing"
    );
    assert_eq!(
        world.engine.head().unwrap().seq,
        2,
        "the port's head is settled"
    );
    assert!(flag(&world, "#collection:current:notes"));
    assert!(!flag(&world, "#collection:pending:notes"));
    // An admission presents the base it folds over: while that base holds the row the view
    // cannot present, an admitting turn is refused. Removing the row is admitted at the
    // port's head.
    world.type_draft("after");
    assert_eq!(world.press("add"), Verdict::CommitRefused);
    assert_eq!(world.take(), 0);
    assert_eq!(world.press("unstray"), Verdict::Accepted);
    let work = held_edit(&mut world);
    let CollectionOp::Edit(edit) = &work.op else {
        unreachable!()
    };
    assert_eq!(edit.expected_head.seq, 2);
}
