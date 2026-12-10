//! The session's queue of admitted edits and the fold over the committed run (LLP
//! 1172.026.006 §4 and §5, §10 row 2): up to eight edits without an outcome, one posted at
//! a time in admission order, and a written row in the list in the turn that admitted it.
mod support;
use exact_collection_door::Write;
use exact_collection_door::*;
use exact_engine_api::*;
use exact_engine_origin::CollectionCapability;
use exact_origin_state::Draws;
use exact_plan::Value;
use support::*;

/// Notes whose add and put are named, with a turn of two adds (`paired` names the first)
/// and a second named add.
fn queued() -> String {
    let mut source = notes(true);
    source = once(
        &source,
        "    write notes.add(",
        "    write added = notes.add(",
    );
    source = once(
        &source,
        "  action remove(k: string):\n",
        concat!(
            "  action two:\n",
            "    write paired = notes.add(Note(title=draft))\n",
            "    write notes.add(Note(title=\"second\"))\n",
            "  action third:\n",
            "    write thirded = notes.add(Note(title=draft))\n",
            "  action stray:\n",
            "    write strayed = notes.put(Note(id=\"zz\", title=draft))\n",
            "  action unstray:\n",
            "    write unstrayed = notes.remove(\"zz\")\n",
            "  action both:\n",
            "    write left = notes.add(Note(title=draft))\n",
            "    write right = notes.add(Note(title=\"other\"))\n",
            "  action remove(k: string):\n",
        ),
    );
    once(
        &source,
        "      button \"Add note\" press=add testId=\"add\"\n",
        concat!(
            "      button \"Add note\" press=add testId=\"add\"\n",
            "      button \"Two\" press=two testId=\"two\"\n",
            "      button \"Third\" press=third testId=\"third\"\n",
            "      button \"Stray\" press=stray testId=\"stray\"\n",
            "      button \"Unstray\" press=unstray testId=\"unstray\"\n",
            "      button \"Both\" press=both testId=\"both\"\n",
        ),
    )
}

/// Draws whose first byte is each of `firsts` in turn, so a repeated byte forces a
/// duplicate key.
fn drawing(firsts: &'static [u8]) -> Draws {
    let mut next = 0;
    Draws::Live(Box::new(move || {
        let mut bytes = [0u8; 16];
        bytes[0] = firsts[next];
        next += 1;
        bytes
    }))
}

/// The key the draw with first byte `n` makes.
fn draw(n: u8) -> String {
    let mut bytes = [0u8; 16];
    bytes[0] = n;
    key(&bytes)
}

fn rows(expected: &[(u8, &str)]) -> Vec<(String, String)> {
    (expected.iter())
        .map(|(n, title)| (draw(*n), (*title).to_owned()))
        .collect()
}

fn opened(source: &str, draws: Draws) -> World {
    let mut world = World::new(source, draws);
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

/// A named write's failure code and message, if it has one.
fn failure(world: &World, named: &str) -> Option<(String, String)> {
    match world.slot(&format!("#collection:failure:{named}")) {
        Value::Option(None) => None,
        Value::Option(Some(record)) => {
            let Value::Record(f) = &*record else {
                panic!("a Failure")
            };
            let s = |i: usize| f[i].as_str().unwrap().to_owned();
            Some((s(0), s(1)))
        }
        other => panic!("{named} is {other:?}"),
    }
}

fn pending(world: &World, named: &str) -> bool {
    flag(world, &format!("#collection:pending:{named}"))
}

type Held = CollectionWork<CollectionCapability>;

/// Take released work: the edit released, if any, and the reads.
fn released(world: &mut World) -> (Option<Held>, Vec<Held>) {
    world.take();
    let mut edit = None;
    let mut reads = Vec::new();
    for work in world.held.drain(..) {
        match work.op {
            CollectionOp::Edit(_) => {
                assert!(edit.is_none(), "one edit posted at a time");
                edit = Some(work);
            }
            CollectionOp::Read { .. } => reads.push(work),
            CollectionOp::Open { .. } => panic!("no open"),
            CollectionOp::Replace { .. } | CollectionOp::CommitPage(_) => {
                panic!("an origin collection replaces nothing")
            }
        }
    }
    (edit, reads)
}

fn edit_of(work: &Held) -> &Edit {
    match &work.op {
        CollectionOp::Edit(edit) => edit,
        other => panic!("an edit, not {other:?}"),
    }
}

fn deliver(world: &mut World, work: &Held, reply: CollectionReply) -> Verdict {
    let verdict = world.engine.deliver_collection(&work.capability, reply);
    world.present();
    verdict
}

/// Perform `work` at the port and deliver its answer.
fn answer(world: &mut World, work: &Held) -> Verdict {
    let reply = world.perform(&work.op);
    deliver(world, work, reply)
}

fn add(world: &mut World, title: &str) {
    world.type_draft(title);
    assert_eq!(world.press("add"), Verdict::Accepted);
}

fn committed_head(reply: &CollectionReply) -> OriginHead {
    match reply {
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) => *head,
        other => panic!("a commit, not {other:?}"),
    }
}

/// (a) Two adds in two turns with the first reply held: both rows are in the list after
/// the second turn, in key order, with one posted edit; the second posts when the first's
/// reply lands, stamped with the head the first produced.
#[test]
fn a_second_add_shows_while_the_first_reply_is_held_and_posts_after_it() {
    let mut world = opened(&queued(), counting(1));
    add(&mut world, "one");
    let (first, reads) = released(&mut world);
    let first = first.expect("the first edit posts at once");
    assert!(reads.is_empty());
    add(&mut world, "two");
    assert_eq!(failure(&world, "added"), None, "the second is admitted");
    assert!(pending(&world, "added"));
    assert_eq!(world.window(), rows(&[(1, "one"), (2, "two")]));
    assert_eq!(world.shown_titles(), ["one", "two"]);
    let (none, reads) = released(&mut world);
    assert!(none.is_none() && reads.is_empty(), "one posted edit");

    let reply = world.perform(&first.op);
    let head = committed_head(&reply);
    assert_eq!(deliver(&mut world, &first, reply), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "one"), (2, "two")]));
    let (second, _) = released(&mut world);
    let second = second.expect("the second posts when the first's outcome lands");
    let (a, b) = (edit_of(&first), edit_of(&second));
    assert_eq!(
        b.expected_head, head,
        "stamped at posting with the settled head"
    );
    assert_eq!(a.expected_head.seq, 0);
    assert_eq!(b.op.counter, a.op.counter + 1, "ids in admission order");
    assert_eq!(answer(&mut world, &second), Verdict::Accepted);
    world.serve();
    assert_eq!(world.window(), rows(&[(1, "one"), (2, "two")]));
    assert_eq!(world.engine.head().map(|h| h.seq), Some(2));
}

/// (b) Eight edits without an outcome are admitted; the ninth is refused at admission by
/// name, with no row, no posted work and no head use; a reply frees a slot in its turn.
#[test]
fn the_ninth_write_is_refused_and_a_reply_frees_a_slot() {
    let mut world = opened(&queued(), counting(1));
    let mut expected = Vec::new();
    let mut first = None;
    for n in 1..=8u8 {
        let title = format!("n{n}");
        add(&mut world, &title);
        assert_eq!(failure(&world, "added"), None, "write {n} is admitted");
        expected.push((draw(n), title));
        let (edit, _) = released(&mut world);
        if n == 1 {
            first = edit;
        } else {
            assert!(edit.is_none(), "write {n} waits");
        }
    }
    assert_eq!(world.window(), expected);
    let edits = world.engine.counts().edits;
    add(&mut world, "nine");
    let (code, message) = failure(&world, "added").expect("the ninth is refused by name");
    assert_eq!(code, "collection-busy");
    assert!(message.contains("eight"), "{message}");
    assert_eq!(world.window(), expected, "no row for the ninth");
    let (none, reads) = released(&mut world);
    assert!(none.is_none() && reads.is_empty(), "no posted work");
    assert_eq!(world.engine.counts().edits, edits, "no head use");
    assert_eq!(world.engine.head().map(|h| h.seq), Some(0));

    let first = first.expect("the first posted");
    assert_eq!(answer(&mut world, &first), Verdict::Accepted);
    world.type_draft("ten");
    assert_eq!(world.press("third"), Verdict::Accepted);
    assert_eq!(failure(&world, "thirded"), None, "the freed slot admits");
    assert!(pending(&world, "thirded"));
    expected.push((draw(10), "ten".into()));
    assert_eq!(
        world.window(),
        expected,
        "the committed row stays in the list"
    );
    // The status belongs to the newest attempt, and the newest attempt was not saved: the
    // ninth's refusal stays the site's result after the eight before it commit.
    world.serve();
    assert!(!pending(&world, "added"));
    assert_eq!(failure(&world, "added").unwrap().0, "collection-busy");
    assert_eq!(world.window(), expected, "eight rows saved, and the tenth");
    assert_eq!(world.engine.head().map(|h| h.seq), Some(9));
}

/// (c) A middle refusal: of three queued adds, the second (a turn whose two adds draw one
/// key) is refused by the port. Rows one and three stay, two leaves at once, its site
/// shows the failure and the others' statuses are untouched.
#[test]
fn a_middle_refusal_takes_out_only_its_rows() {
    let mut world = opened(&queued(), drawing(&[1, 2, 2, 4]));
    add(&mut world, "one");
    let (first, _) = released(&mut world);
    let first = first.unwrap();
    world.type_draft("two");
    assert_eq!(world.press("two"), Verdict::Accepted);
    world.type_draft("three");
    assert_eq!(world.press("third"), Verdict::Accepted);
    assert_eq!(
        world.window(),
        rows(&[(1, "one"), (2, "two"), (4, "three")])
    );
    assert!(pending(&world, "paired") && pending(&world, "thirded"));

    assert_eq!(answer(&mut world, &first), Verdict::Accepted);
    let (second, _) = released(&mut world);
    let second = second.unwrap();
    assert_eq!(edit_of(&second).writes.len(), 2);
    let reply = world.perform(&second.op);
    assert!(
        matches!(
            reply,
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
                why: OriginRefusal::KeyPresent { index: 1 },
                ..
            }))
        ),
        "{reply:?}"
    );
    assert_eq!(deliver(&mut world, &second, reply), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "one"), (4, "three")]));
    assert_eq!(world.shown_titles(), ["one", "three"]);
    assert_eq!(
        failure(&world, "paired").map(|f| f.0),
        Some("collection-edit".into())
    );
    assert!(!pending(&world, "paired"));
    assert!(pending(&world, "thirded"), "the third still waits");
    assert_eq!(failure(&world, "thirded"), None);
    assert!(!pending(&world, "added"));
    assert_eq!(failure(&world, "added"), None);

    world.serve();
    assert_eq!(world.window(), rows(&[(1, "one"), (4, "three")]));
    assert!(!pending(&world, "thirded"));
    assert_eq!(failure(&world, "thirded"), None);
}

/// (d) Receipt before reply: the window at `H + 1` delivered while the add's reply is
/// held covers it: one row, not two, no fold entry, the site pending; the reply then
/// settles the site once and asks for no read.
#[test]
fn a_window_past_the_posted_edits_head_covers_it_before_its_reply() {
    let mut world = opened(&queued(), counting(1));
    add(&mut world, "a");
    let (first, _) = released(&mut world);
    assert_eq!(answer(&mut world, &first.unwrap()), Verdict::Accepted);
    let (none, mut reads) = released(&mut world);
    assert!(none.is_none());
    let read = reads
        .pop()
        .expect("a read for the committed edit's receipt");
    add(&mut world, "b");
    let (second, _) = released(&mut world);
    let second = second.expect("nothing else is outstanding, so b posts");
    let held_reply = world.perform(&second.op);
    let window = world.perform(&read.op);
    assert_eq!(deliver(&mut world, &read, window), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "a"), (2, "b")]));
    assert_eq!(world.shown_titles(), ["a", "b"]);
    assert!(pending(&world, "added"), "only the reply gives the outcome");
    assert_eq!(failure(&world, "added"), None);
    // A head past the edit's stamped head holds it: a refusal for it is malformed.
    let contradicted = CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
        op: edit_of(&second).op,
        why: OriginRefusal::Damaged,
    }));
    assert_eq!(
        deliver(&mut world, &second, contradicted),
        Verdict::ReplyRefused
    );

    assert_eq!(
        deliver(&mut world, &second, held_reply.clone()),
        Verdict::Accepted
    );
    assert!(!pending(&world, "added"));
    assert_eq!(failure(&world, "added"), None);
    let (none, reads) = released(&mut world);
    assert!(
        none.is_none() && reads.is_empty(),
        "no fold entry is left for a read to cover"
    );
    assert_eq!(world.window(), rows(&[(1, "a"), (2, "b")]));
    assert_eq!(
        deliver(&mut world, &second, held_reply),
        Verdict::Consumed,
        "settled once"
    );
}

/// (e) Reply before receipt: the row never leaves the list between the two deliveries.
#[test]
fn a_committed_row_stays_between_its_reply_and_its_receipt() {
    let mut world = opened(&queued(), counting(1));
    add(&mut world, "a");
    assert_eq!(world.window(), rows(&[(1, "a")]), "in the admitting turn");
    assert_eq!(world.shown_titles(), ["a"]);
    let (edit, _) = released(&mut world);
    assert_eq!(answer(&mut world, &edit.unwrap()), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "a")]), "after the reply");
    assert_eq!(world.shown_titles(), ["a"]);
    assert!(!pending(&world, "added"));
    let (_, mut reads) = released(&mut world);
    let read = reads.pop().expect("the receipt's read");
    assert_eq!(answer(&mut world, &read), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "a")]), "after the receipt");
    assert_eq!(world.shown_titles(), ["a"]);
}

/// (f) A put over a row whose earlier queued put is then refused keeps the later captured
/// value; a draft changed after admission changes no admitted edit's row.
#[test]
fn a_later_put_keeps_its_captured_value_when_an_earlier_one_is_refused() {
    let mut world = opened(&queued(), counting(1));
    add(&mut world, "seed");
    world.serve();
    assert_eq!(world.window(), rows(&[(1, "seed")]));
    world.type_draft("p1");
    assert_eq!(world.press("save-seed"), Verdict::Accepted);
    let (put1, _) = released(&mut world);
    let put1 = put1.unwrap();
    assert_eq!(world.window(), rows(&[(1, "p1")]));
    world.type_draft("p2");
    assert_eq!(world.press("save-p1"), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "p2")]));
    world.type_draft("later");
    assert_eq!(world.window(), rows(&[(1, "p2")]), "captured at admission");

    let refused = CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
        op: edit_of(&put1).op,
        why: OriginRefusal::Damaged,
    }));
    assert_eq!(deliver(&mut world, &put1, refused), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "p2")]), "the later put keeps p2");
    assert_eq!(world.shown_titles(), ["p2"]);
    assert_eq!(
        failure(&world, "saved"),
        None,
        "the newer attempt's status stands"
    );
    assert!(pending(&world, "saved"));

    // A later put over p2, refused: the earlier queued value shows again.
    let (put2, _) = released(&mut world);
    let put2 = put2.expect("p2 posts after p1's refusal");
    world.type_draft("p3");
    assert_eq!(world.press("save-p2"), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "p3")]));
    assert_eq!(answer(&mut world, &put2), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "p3")]));
    let (put3, _) = released(&mut world);
    let put3 = put3.expect("p3 posts after p2's reply");
    let refused = CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
        op: edit_of(&put3).op,
        why: OriginRefusal::Damaged,
    }));
    assert_eq!(deliver(&mut world, &put3, refused), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "p2")]), "p2 shows again");
    assert_eq!(world.shown_titles(), ["p2"]);
    world.serve();
    assert_eq!(world.window(), rows(&[(1, "p2")]));
    assert!(!pending(&world, "saved"));
}

/// A put of a key the run lacks, refused by the port, before a queued remove of the same
/// key: the remove still posts, stamped with the unchanged head, and the port's answer for
/// it stands.
#[test]
fn a_remove_queued_behind_a_refused_absent_put_posts_and_its_answer_stands() {
    let mut world = opened(&queued(), counting(1));
    add(&mut world, "kept");
    world.serve();
    let window = world.window();
    world.type_draft("stray");
    assert_eq!(world.press("stray"), Verdict::Accepted);
    assert_eq!(world.window(), window, "an absent key's put shows nothing");
    let (put, _) = released(&mut world);
    let put = put.unwrap();
    assert_eq!(world.press("unstray"), Verdict::Accepted);
    assert_eq!(
        world.window(),
        window,
        "an absent key's remove shows nothing"
    );
    assert!(pending(&world, "strayed") && pending(&world, "unstrayed"));
    let head = world.engine.head().unwrap();
    // A port that refuses a put of an absent key (this interim one stores it).
    let refused = CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
        op: edit_of(&put).op,
        why: OriginRefusal::InvalidWrite {
            index: 0,
            reason: exact_collection_api::Invalid::Projection,
        },
    }));
    assert_eq!(deliver(&mut world, &put, refused), Verdict::Accepted);
    assert!(failure(&world, "strayed").is_some());
    assert!(pending(&world, "unstrayed"), "the remove still waits");
    let (remove, reads) = released(&mut world);
    let remove = remove.expect("the remove posts");
    assert!(reads.is_empty(), "a refusal reads nothing");
    let e = edit_of(&remove);
    assert_eq!(
        e.writes,
        [Write::Remove(vec![exact_collection_api::Value::Text(
            "zz".into()
        )])]
    );
    assert_eq!(
        e.expected_head,
        exact_collection_door::OriginHead {
            seq: head.seq,
            last_op: head.last_op.map(|op| OperationId {
                epoch: op.epoch,
                counter: op.counter
            }),
        }
    );
    assert_eq!(answer(&mut world, &remove), Verdict::Accepted);
    assert!(!pending(&world, "unstrayed"));
    assert_eq!(
        failure(&world, "unstrayed"),
        None,
        "the port's answer stands"
    );
    assert_eq!(world.engine.head().unwrap().seq, head.seq + 1);
    world.serve();
    assert_eq!(world.window(), window);
}

/// Two named sites in one turn each get one result, at admission and at the outcome.
#[test]
fn two_sites_in_one_turn_each_get_one_result() {
    let mut world = opened(&queued(), counting(1));
    let written = |world: &World, from: u64| -> Vec<String> {
        (world.engine.turns(from).iter())
            .flat_map(|turn| turn.writes.iter().map(|w| w.slot.clone()))
            .collect()
    };
    let count = |slots: &[String], slot: &str| slots.iter().filter(|s| *s == slot).count();
    world.type_draft("pair");
    let from = world.engine.next_turn_index();
    assert_eq!(world.press("both"), Verdict::Accepted);
    let slots = written(&world, from);
    for site in ["left", "right"] {
        assert_eq!(
            count(&slots, &format!("#collection:pending:{site}")),
            1,
            "{slots:?}"
        );
        assert!(pending(&world, site));
    }
    assert_eq!(world.window().len(), 2);
    let (edit, _) = released(&mut world);
    let edit = edit.unwrap();
    let refused = CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
        op: edit_of(&edit).op,
        why: OriginRefusal::Damaged,
    }));
    let from = world.engine.next_turn_index();
    assert_eq!(deliver(&mut world, &edit, refused), Verdict::Accepted);
    let slots = written(&world, from);
    for site in ["left", "right"] {
        assert_eq!(
            count(&slots, &format!("#collection:failure:{site}")),
            1,
            "{slots:?}"
        );
        assert_eq!(
            count(&slots, &format!("#collection:pending:{site}")),
            1,
            "{slots:?}"
        );
        assert!(!pending(&world, site));
        assert!(failure(&world, site).is_some());
    }
    assert!(
        world.window().is_empty(),
        "the refused edit's rows leave at once"
    );
}

/// A faithful window is at the settled head, or at its successor while the posted edit's
/// reply is held. A window past the settled head with no posted edit, two past it, or
/// behind it is refused before it is spent.
#[test]
fn a_window_neither_at_the_settled_head_nor_at_the_posted_successor_is_refused() {
    let mut world = opened(&queued(), counting(1));
    add(&mut world, "a");
    let (edit, _) = released(&mut world);
    let edit = edit.unwrap();
    let op = edit_of(&edit).op;
    assert_eq!(answer(&mut world, &edit), Verdict::Accepted);
    let (_, mut reads) = released(&mut world);
    let read = reads.pop().expect("the receipt's read");
    let window = |seq: u64, last: Option<OperationId>| {
        CollectionReply::Read(Ok(exact_collection_api::origin::OriginWindow {
            head: OriginHead { seq, last_op: last },
            rows: Vec::new(),
        }))
    };
    let other = OperationId {
        epoch: op.epoch,
        counter: op.counter + 1,
    };
    for (seq, last, why) in [
        (2, Some(other), "past the settled head with no posted edit"),
        (3, Some(other), "two past it"),
        (0, None, "behind it"),
    ] {
        assert_eq!(
            deliver(&mut world, &read, window(seq, last)),
            Verdict::ReplyRefused,
            "{why}"
        );
    }
    assert_eq!(world.window(), rows(&[(1, "a")]));
    assert_eq!(answer(&mut world, &read), Verdict::Accepted);
    assert_eq!(world.window(), rows(&[(1, "a")]));
}

/// Notes whose port holds `rows` rows keyed by the draws whose first byte is `0x10`
/// onwards, titled `k10…`, with a named add and a remove of the typed key. The window
/// reads 136 of them, so the base is open.
fn known(rows: u8, draws: Draws) -> World {
    let mut source = once(
        &notes(false),
        "    write notes.add(",
        "    write added = notes.add(",
    );
    source = once(
        &source,
        "  action remove(k: string):\n",
        "  action removeTyped:\n    write notes.remove(draft)\n  action remove(k: string):\n",
    );
    source = once(
        &source,
        "      button \"Add note\" press=add testId=\"add\"\n",
        concat!(
            "      button \"Add note\" press=add testId=\"add\"\n",
            "      button \"Remove typed\" press=removeTyped testId=\"remove-typed\"\n",
        ),
    );
    let mut world = World::new(&source, draws);
    let id = collection_id(APP, "notes").unwrap();
    let mut head = world.port.open(APP, "notes").unwrap();
    let keys: Vec<u8> = (0x10..0x10 + rows).collect();
    for (counter, chunk) in keys.chunks(8).enumerate() {
        let writes = (chunk.iter())
            .map(|&n| {
                Write::Put(exact_collection_api::Row {
                    shape: world.shape,
                    version: VERSION,
                    fields: vec![
                        exact_collection_api::Value::Text(draw(n)),
                        exact_collection_api::Value::Text(format!("k{n:02x}")),
                    ],
                })
            })
            .collect();
        let op = OperationId {
            epoch: 1,
            counter: counter as u64 + 1,
        };
        let edit = Edit {
            collection: id,
            op,
            expected_head: head,
            writes,
        };
        let EditDelivery::Answer(EditReply::Committed { head: next, .. }) = world.port.edit(edit)
        else {
            panic!("seeding rows");
        };
        head = next;
    }
    world.open();
    assert_eq!(world.serve(), [Verdict::Accepted, Verdict::Accepted]);
    assert_eq!(world.window().len(), 136);
    world
}

/// The fold keeps every row it knows: an add that pushes the base's last row out of the
/// presented run, then a remove of that add, presents all 136 base rows again.
#[test]
fn a_remove_after_an_add_that_pushed_a_row_out_presents_every_known_row() {
    let mut world = known(140, drawing(&[1]));
    let base = world.window();
    add(&mut world, "first");
    assert_eq!(world.window()[0], (draw(1), "first".to_owned()));
    assert_eq!(world.window()[1..], base[..135], "the last row gives way");
    assert_eq!(world.press("remove-first"), Verdict::Accepted);
    assert_eq!(world.window(), base, "all 136 base rows are known");
}

/// An add past the presented run's end whose key is at or before the base's last key is
/// on known ground: the base's last key, removed and added back, shows at the end.
#[test]
fn a_key_removed_from_the_base_and_added_back_shows_inside_the_base_range() {
    const LAST: u8 = 0x10 + 135;
    let last = LAST;
    let mut world = known(140, drawing(&[LAST]));
    let base = world.window();
    world.type_draft(&draw(last));
    assert_eq!(world.press("remove-typed"), Verdict::Accepted);
    assert_eq!(world.window(), base[..135]);
    add(&mut world, "back");
    let mut expected = base[..135].to_vec();
    expected.push((draw(last), "back".to_owned()));
    assert_eq!(world.window(), expected, "inside the base's own range");
}

/// The presented run is the first `limit` rows of the untrimmed fold, taken again when the
/// limit changes: after a resize between two admissions it equals a full fold at the new
/// limit.
#[test]
fn a_limit_changed_between_two_admissions_presents_a_full_fold_at_the_new_limit() {
    for (height, limit) in [(768.0, 144), (48.0, 129)] {
        let mut world = known(150, drawing(&[1, 2]));
        let base = world.window();
        add(&mut world, "one");
        let viewport = Viewport {
            width: 390.,
            height,
            font: 16.,
        };
        assert_eq!(world.engine.resize(viewport), Verdict::Accepted);
        world.present();
        assert_eq!(world.engine.window_limit(), Some(limit));
        let mut expected = vec![(draw(1), "one".to_owned())];
        expected.extend(base.iter().cloned());
        expected.truncate(limit);
        assert_eq!(world.window(), expected, "retaken at limit {limit}");
        add(&mut world, "two");
        expected.insert(1, (draw(2), "two".to_owned()));
        expected.truncate(limit);
        assert_eq!(world.window(), expected, "admitted at limit {limit}");
    }
}

/// 64 committed edits that no window holds yet refuse the next write by name, with no row,
/// no posted work and no head use; one covering window frees them at once.
#[test]
fn sixty_four_committed_edits_no_window_holds_refuse_the_next_write() {
    let mut world = opened(&queued(), counting(1));
    let mut read = None;
    for n in 1..=64u8 {
        add(&mut world, &format!("c{n}"));
        assert_eq!(failure(&world, "added"), None, "write {n} is admitted");
        let (edit, reads) = released(&mut world);
        read = reads.into_iter().last().or(read);
        let edit = edit.expect("nothing waits, so it posts");
        assert_eq!(answer(&mut world, &edit), Verdict::Accepted);
        let (none, reads) = released(&mut world);
        assert!(none.is_none());
        read = reads.into_iter().last().or(read);
    }
    let counts = world.engine.counts();
    let shown = world.window();
    assert_eq!(shown.len(), 64);
    add(&mut world, "sixty-five");
    let (code, message) = failure(&world, "added").expect("the 65th is refused by name");
    assert_eq!(code, "collection-busy");
    assert!(message.contains("64"), "{message}");
    assert_eq!(world.window(), shown, "no row");
    let (none, reads) = released(&mut world);
    assert!(none.is_none() && reads.is_empty(), "no posted work");
    assert_eq!(world.engine.counts().edits, counts.edits, "no post");
    assert_eq!(
        world.engine.counts().head_uses,
        counts.head_uses,
        "no head use"
    );
    let read = read.expect("the latest receipt's read");
    assert_eq!(answer(&mut world, &read), Verdict::Accepted);
    add(&mut world, "after");
    assert_eq!(
        failure(&world, "added"),
        None,
        "a covering window frees them"
    );
    let (edit, _) = released(&mut world);
    assert!(edit.is_some(), "and the write posts");
}

/// Stated, not changed: after a final `Reconcile` the edit stays pending and the unposted
/// tail waits (LLP 1172.026.006 §6); reconciliation is a later slice. The rows stay shown,
/// the sites pending, nothing is posted and a new write is refused.
#[test]
fn after_a_final_reconcile_the_edits_behind_it_stay_shown_and_pending() {
    let mut world = opened(&queued(), counting(1));
    world.arrange_uncertain(exact_collection_api::origin::Uncertain::Applied);
    add(&mut world, "one");
    let (first, _) = released(&mut world);
    add(&mut world, "two");
    world.type_draft("three");
    assert_eq!(world.press("third"), Verdict::Accepted);
    assert_eq!(answer(&mut world, &first.unwrap()), Verdict::Accepted);
    let shown = rows(&[(1, "one"), (2, "two"), (3, "three")]);
    assert_eq!(world.window(), shown);
    assert!(pending(&world, "added") && pending(&world, "thirded"));
    assert_eq!(failure(&world, "notes").unwrap().0, "collection-recovery");
    let (none, reads) = released(&mut world);
    assert!(none.is_none() && reads.is_empty(), "nothing posted");
    add(&mut world, "four");
    assert_eq!(failure(&world, "added").unwrap().0, "collection-recovery");
    assert_eq!(world.window(), shown);
    assert_eq!(world.take(), 0);
}
