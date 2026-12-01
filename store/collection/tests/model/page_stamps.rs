use crate::{counted::Counted, fixture::*, pages::split};
use exact_collection::Engine;
use exact_collection_api::*;
use exact_store_api::StoreDirectory;
use exact_store_memory::{Directories, Memory};
use std::path::Path;

type TestEngine = Engine<'static, Counted<Memory>>;

fn open() -> TestEngine {
    let memory = Directories::default()
        .open(Path::new("page-stamps"), 1)
        .unwrap();
    Engine::new(&SCHEMA, Counted::new(memory)).unwrap()
}

fn capture(engine: &mut TestEngine, span: Span) -> Ticket {
    engine
        .source_grant_for(CHAT, 1)
        .begin_page(MESSAGES, span)
        .unwrap()
}

fn apply(engine: &mut TestEngine, seq: u64, edits: impl IntoIterator<Item = Delta>) -> Counts {
    match engine.source_grant_for(CHAT, 1).apply(&batch(seq, edits)) {
        ApplyReply::Accepted(ack) => {
            assert_eq!(ack.seq, seq);
            ack.counts
        }
        other => panic!("expected batch {seq} to commit, got {other:?}"),
    }
}

fn put(row: Row) -> Delta {
    delta(DeltaEdit::Put(row))
}

fn replace(ticket: Ticket, rows: Vec<Row>) -> Delta {
    delta(DeltaEdit::Replace(Page {
        ticket,
        served_position: None,
        rows,
    }))
}

#[test]
fn late_page_preserves_an_omitted_row_confirmed_by_an_identical_put() {
    let mut engine = open();
    let row = message("row", -1.0);
    apply(&mut engine, 1, [put(row.clone())]);
    let ticket = capture(&mut engine, all());
    assert_eq!(apply(&mut engine, 2, [put(row.clone())]).identical, 1);
    assert_eq!(apply(&mut engine, 3, [replace(ticket, vec![])]).removed, 0);
    assert_eq!(engine.lookup(MESSAGES, &key("row")).unwrap(), Some(row));
}

#[test]
fn late_page_preserves_a_supplied_row_confirmed_by_an_identical_put() {
    let mut engine = open();
    let row = message("row", -1.0);
    apply(&mut engine, 1, [put(row.clone())]);
    let ticket = capture(&mut engine, all());
    assert_eq!(apply(&mut engine, 2, [put(row.clone())]).identical, 1);
    let mut stale = row.clone();
    stale.fields[4] = Value::Text("stale".into());
    assert_eq!(
        apply(&mut engine, 3, [replace(ticket, vec![stale])]),
        Counts::default()
    );
    assert_eq!(engine.lookup(MESSAGES, &key("row")).unwrap(), Some(row));
}

#[test]
fn disjoint_late_page_preserves_a_row_confirmed_by_an_identical_page() {
    let mut engine = open();
    let row = message("row", -1.0);
    apply(&mut engine, 1, [put(row.clone())]);
    let (low, high) = split();
    let older = capture(&mut engine, high);
    apply(&mut engine, 2, []);
    let newer = capture(&mut engine, low);
    assert_eq!(
        apply(&mut engine, 3, [replace(newer, vec![row.clone()])]).identical,
        1
    );
    assert_eq!(
        apply(&mut engine, 4, [replace(older, vec![message("row", 1.0)])]),
        Counts::default()
    );
    assert_eq!(engine.lookup(MESSAGES, &key("row")).unwrap(), Some(row));
}

#[test]
fn page_removes_an_omitted_row_at_its_capture() {
    let mut engine = open();
    apply(&mut engine, 1, [put(message("row", -1.0))]);
    let ticket = capture(&mut engine, all());
    assert_eq!(apply(&mut engine, 2, [replace(ticket, vec![])]).removed, 1);
    assert_eq!(engine.lookup(MESSAGES, &key("row")).unwrap(), None);
}

#[test]
fn a_page_sees_an_identical_put_earlier_in_the_same_batch() {
    let mut engine = open();
    let row = message("row", -1.0);
    apply(&mut engine, 1, [put(row.clone())]);
    let ticket = capture(&mut engine, all());
    let counts = apply(&mut engine, 2, [put(row.clone()), replace(ticket, vec![])]);
    assert_eq!((counts.identical, counts.removed), (1, 0));
    assert_eq!(engine.lookup(MESSAGES, &key("row")).unwrap(), Some(row));
}

#[test]
fn refused_identical_put_does_not_protect_a_row_from_a_late_page() {
    let mut engine = open();
    let row = message("row", -1.0);
    apply(&mut engine, 1, [put(row.clone())]);
    let ticket = capture(&mut engine, all());
    let bad = batch(
        2,
        [
            put(row),
            delta(DeltaEdit::Remove(vec![Value::Boolean(false)])),
        ],
    );
    engine.store().take();
    assert_eq!(
        engine.source_grant_for(CHAT, 1).apply(&bad),
        ApplyReply::Refused(Refusal::WrongKey)
    );
    assert_eq!(engine.store().take().commits, 0);
    assert_eq!(engine.resume(CHAT).unwrap().head, 1);
    assert_eq!(apply(&mut engine, 2, [replace(ticket, vec![])]).removed, 1);
    assert_eq!(engine.lookup(MESSAGES, &key("row")).unwrap(), None);
}

#[test]
fn a_newer_absent_remove_blocks_supply() {
    let mut engine = open();
    let ticket = capture(&mut engine, all());
    assert_eq!(
        apply(&mut engine, 1, [delta(DeltaEdit::Remove(key("row")))]).absent,
        1
    );
    assert_eq!(
        apply(
            &mut engine,
            2,
            [replace(ticket, vec![message("row", -1.0)])]
        ),
        Counts::default()
    );
    assert_eq!(engine.lookup(MESSAGES, &key("row")).unwrap(), None);
}

#[test]
fn repeating_an_identical_refresh_stops_at_the_committed_head() {
    let mut engine = open();
    let row = message("row", -1.0);
    apply(&mut engine, 1, [put(row.clone())]);
    for seq in [2, 3] {
        let edit = if seq == 2 {
            put(row.clone())
        } else {
            replace(capture(&mut engine, all()), vec![row.clone()])
        };
        let input = batch(seq, [edit]);
        let first = engine.source_grant_for(CHAT, 1).apply(&input);
        let ApplyReply::Accepted(ack) = first else {
            panic!("expected a new batch, got {first:?}");
        };
        assert_eq!((ack.seq, ack.counts.identical), (seq, 1));
        engine.store().take();
        let repeated = engine.source_grant_for(CHAT, 1).apply(&input);
        assert_eq!(repeated, ApplyReply::Repeated(seq));
        let work = engine.store().take();
        assert_eq!(
            (
                work.gets,
                work.primary_seeks,
                work.order_reads,
                work.commits
            ),
            (1, 0, 0, 0)
        );
    }
    assert_eq!(engine.lookup(MESSAGES, &key("row")).unwrap(), Some(row));
}

#[test]
fn reopening_keeps_the_confirmation_batch_but_loses_its_older_ticket() {
    let directories = Directories::default();
    let path = Path::new("reopen");
    let storage = || Counted::new(directories.open(path, 1).unwrap());
    let mut engine = Engine::new(&SCHEMA, storage()).unwrap();
    let row = message("row", -1.0);
    apply(&mut engine, 1, [put(row.clone())]);
    let ticket = capture(&mut engine, all());
    let mut input = batch(2, [put(row.clone())]);
    input.state = SourceState::Advance(Advance {
        expected: vec![],
        next: vec![7],
    });
    let reply = engine.source_grant_for(CHAT, 1).apply(&input);
    assert!(matches!(reply, ApplyReply::Accepted(_)));
    assert!(engine.resume(CHAT).unwrap().durable);
    directories.close(engine.into_store().into_inner()).unwrap();

    let mut reopened = Engine::new(&SCHEMA, storage()).unwrap();
    assert_eq!(
        reopened.resume(CHAT).unwrap(),
        Resume {
            head: 2,
            tokens: vec![7],
            durable: false
        }
    );
    let mut grant = reopened.source_grant_for(CHAT, 2);
    assert_eq!(grant.apply(&input), ApplyReply::Repeated(2));
    assert_eq!(
        grant.apply(&batch(3, [replace(ticket, vec![])])),
        ApplyReply::Refused(Refusal::StaleTicket)
    );
    assert_eq!(reopened.lookup(MESSAGES, &key("row")).unwrap(), Some(row));
}

#[test]
fn visible_identical_put_settles_the_window_head_without_a_row_receipt() {
    let mut engine = open();
    let row = message("row", -1.0);
    let ticket = capture(&mut engine, all());
    apply(&mut engine, 1, [replace(ticket, vec![row.clone()])]);
    let held = engine.open(demand(Anchor::Start)).unwrap();
    assert_eq!(held.head, 1);
    assert!(matches!(&held.changes, Changes::Reset(run) if run.len() == 1));
    assert_eq!(apply(&mut engine, 2, [put(row.clone())]).identical, 1);
    assert_eq!(engine.current(held.lease).unwrap().head, 1);
    assert_eq!(engine.take_receipt(held.lease).unwrap(), None);
    assert_eq!(engine.return_credit(held.lease, held.next).unwrap(), None);
    let view = engine.current(held.lease).unwrap();
    assert_eq!(view.head, 2);
    assert_eq!(view.rows().next().unwrap().row, row);
}
