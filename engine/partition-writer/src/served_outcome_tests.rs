//! After every outcome of a served reply, what the screen shows is what the store holds,
//! and the collection's status says where the request stands: a commit whose
//! acknowledgement is lost is recovered from the source's head, and one that did not land
//! is committed again; a window at a row pitch of one reads its limit's rows, the anchor
//! among them; `pending(items)` holds exactly while the request is out and
//! `failure(items)` is the last settled outcome; a replace is refused unless the collection
//! was open when it was posted and still is; a served read starts at the low cut; a reply
//! that shrinks a populated collection leaves the store holding exactly the reply.

use super::served_tests::*;
use crate::tests::*;
use crate::*;
use exact_collection_door::{OriginRefusal, ReplaceRefusal};
use exact_engine_api::{Engine, Reply, Verdict};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_plan::Value as PlanValue;

/// The fixture at a row pitch of one: its window's limit is the most one window holds.
fn pitch_one() -> String {
    let source = PRODUCTS
        .replace("estimated-item-height=48", "estimated-item-height=1")
        .replace("row height=48", "row height=1");
    assert_eq!(
        source.matches("row height=1 ").count(),
        1,
        "the row's pitch"
    );
    assert_eq!(source.matches("estimated-item-height=1 ").count(), 1);
    source
}

pub(super) fn status(served: &Served, subject: &str) -> Option<PlanValue> {
    let runner = served.engine.runner().expect("open");
    runner
        .slot(&format!("#collection:{subject}:items"))
        .cloned()
}

pub(super) fn pending(served: &Served) -> bool {
    status(served, "pending") == Some(PlanValue::Bool(true))
}

/// The titles a fresh session on `path` shows: what the store holds, up to its window.
pub(super) fn stored(dir: &Dir, path: &std::path::Path, source: &str) -> Vec<String> {
    let again = launch_source(dir, path, Door::Posts, source);
    again.shown()
}

/// A replace whose commit lands and whose acknowledgement is lost: the screen shows the
/// rows the store holds, and `failure(items)` is none, since the reply's rows are the
/// collection's.
#[test]
fn a_commit_whose_acknowledgement_is_lost_shows_what_the_store_holds() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut first = launch(&dir, &path, Door::Posts);
    first.answer(&reply(1));
    drop(first);
    let mut served = launch(&dir, &path, Door::Posts);
    assert_eq!(served.shown(), ["Product 00001"]);
    dir.arm(Fault::FailAfterCommit);
    served.answer(&reply(3));
    let (shown, failure, pending) = (served.shown(), served.failure(), pending(&served));
    drop(served);
    let held = stored(&dir, &path, PRODUCTS);
    assert_eq!(held.len(), 3, "the commit landed: {held:?}");
    assert_eq!(shown, held, "the screen shows what the store holds");
    assert_eq!(failure, None);
    assert!(!pending);
}

/// A replace whose commit does not land and whose answer is a host failure: its outcome
/// is unknown until the head on a reopened handle says it did not land; the writer then
/// commits it again, without the author, and the screen shows the rows the store holds.
#[test]
fn a_lost_commit_is_committed_again_and_its_rows_are_shown() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut first = launch(&dir, &path, Door::Posts);
    first.answer(&reply(1));
    drop(first);
    let mut served = launch(&dir, &path, Door::Posts);
    dir.arm(Fault::LostCommit);
    let before = dir.counts().strict;
    served.answer(&reply(3));
    let (shown, failure, pending) = (served.shown(), served.failure(), pending(&served));
    let strict = dir.counts().strict - before;
    drop(served);
    let held = stored(&dir, &path, PRODUCTS);
    assert_eq!(held.len(), 3, "the second attempt landed");
    assert_eq!(strict, 2, "two attempts");
    assert_eq!(shown, held, "the screen shows what the store holds");
    assert_eq!(failure, None);
    assert!(!pending);
}

/// At a row pitch of one the window's limit is 256: a collection of 256, 257 and 300 rows
/// shows its first 256, and the store is never asked for more than the limit.
#[test]
fn a_window_at_a_pitch_of_one_reads_the_limit() {
    let source = pitch_one();
    for n in [256, 257, 300] {
        let (dir, (_root, path)) = (Dir::default(), directory());
        let mut served = launch_source(&dir, &path, Door::Posts, &source);
        assert_eq!(served.engine.window_limit(), Some(256));
        served.answer(&reply(n));
        assert_eq!(served.failure(), None, "{n} rows");
        assert_eq!(served.shown().len(), 256, "{n} rows");
        assert!(!pending(&served));
    }
}

/// The first window read fails on a host failure while the request is out: the writer
/// reopens its handle and reads again, unasked, so the stored rows show and `pending(items)`
/// holds until the reply's rows land; then the success clears it.
#[test]
fn a_failed_first_window_is_read_again_and_pending_holds_until_the_reply() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut first = launch(&dir, &path, Door::Posts);
    first.answer(&reply(1));
    drop(first);
    let mut served = launch_held(&dir, &path, Door::Posts, PRODUCTS);
    let opens = dir.counts().opens;
    dir.arm(Fault::GetFails);
    served.serve();
    assert_eq!(
        dir.counts().opens,
        opens + 1,
        "the writer reopened its handle"
    );
    assert_eq!(served.shown(), ["Product 00001"], "the stored rows show");
    assert_eq!(served.failure(), None);
    assert!(pending(&served), "the request is still out");
    assert_eq!(status(&served, "current"), Some(PlanValue::Bool(true)));
    served.answer(&reply(3));
    assert_eq!(served.shown().len(), 3);
    assert_eq!(served.failure(), None);
    assert!(!pending(&served));
    assert_eq!(status(&served, "current"), Some(PlanValue::Bool(true)));
}

/// A writer over the fixture's catalog, with `seed`.
pub(super) fn writer(dir: &Dir, path: &std::path::Path, seed: Seed) -> Writer<'static, Dir, u32> {
    writer_of(dir, path, PRODUCTS, seed)
}

/// A writer over the catalog of the app `source`, with `seed`.
fn writer_of(
    dir: &Dir,
    path: &std::path::Path,
    source: &str,
    seed: Seed,
) -> Writer<'static, Dir, u32> {
    let bytes = envelope(source);
    let opened = CollectionPlan::decode_extended(&bytes, Admission::Open).unwrap();
    let schema = Box::leak(Box::new(
        exact_core_origin::descriptor(&opened, "dev.exact.products").unwrap(),
    ));
    let partition = Partition {
        origin_links: None,
        schema,
        app_id: "dev.exact.products",
        name: "items",
    };
    seeded(dir.clone(), path, partition, seed).unwrap()
}

pub(super) fn open_as(name: &str) -> CollectionOp {
    CollectionOp::Open {
        app_id: "dev.exact.products".into(),
        name: name.into(),
    }
}

/// Post `op` and step to its answer.
pub(super) fn run(writer: &mut Writer<'_, Dir, u32>, op: CollectionOp) -> CollectionReply {
    let work = CollectionWork { capability: 1, op };
    assert!(writer.post(Posted::Origin(work)).unwrap().is_none());
    match answer(writer) {
        Some(Answer::Origin { reply, .. }) => reply,
        other => panic!("an answer: {:?}", other.is_some()),
    }
}

/// A replace commits only when the collection was open when it was posted and still is:
/// after a refused open, after a successful open and a later one the store refused busy at
/// every attempt up to the bound, and when it was posted before the open in one step, it
/// is refused `NotOpened` and commits nothing; after a successful open it commits.
fn replace_needs_the_open(seed: Seed) -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut first = launch(&dir, &path, Door::Posts);
    first.answer(&reply(3));
    drop(first);
    let not_opened = |reply: CollectionReply| match reply {
        CollectionReply::Replaced(Err(ReplaceRefusal::NotOpened)) => Ok(()),
        other => Err(format!("{other:?}")),
    };
    let replace = || CollectionOp::Replace { rows: vec![] };
    let before = dir.counts().strict;
    // A refused open.
    let mut w = writer(&dir, &path, seed);
    let opened = run(&mut w, open_as("other"));
    assert!(
        matches!(opened, CollectionReply::Opened(Err(_))),
        "{opened:?}"
    );
    not_opened(run(&mut w, replace())).map_err(|e| format!("after a refused open: {e}"))?;
    drop(w);
    // A successful open, then one the store refuses busy at each head read it attempts.
    let mut w = writer(&dir, &path, seed);
    let opened = run(&mut w, open_as("items"));
    assert!(
        matches!(opened, CollectionReply::Opened(Ok(_))),
        "{opened:?}"
    );
    let busy = (0..served::PASSES as usize).map(|i| (i, Injected::Busy));
    dir.schedule(&busy.collect::<Vec<_>>());
    let busy = run(&mut w, open_as("items"));
    assert!(matches!(busy, CollectionReply::Opened(Err(_))), "{busy:?}");
    not_opened(run(&mut w, replace())).map_err(|e| format!("after a busy open: {e}"))?;
    drop(w);
    // A replace posted before the open, one step.
    let mut w = writer(&dir, &path, seed);
    let work = |op| Posted::Origin(CollectionWork { capability: 2, op });
    w.post(work(replace())).unwrap();
    w.post(work(open_as("items"))).unwrap();
    let opened = answer(&mut w);
    assert!(matches!(
        opened,
        Some(Answer::Origin {
            reply: CollectionReply::Opened(Ok(_)),
            ..
        })
    ));
    let Some(Answer::Origin { reply, .. }) = answer(&mut w) else {
        return Err("no answer to the replace".into());
    };
    not_opened(reply).map_err(|e| format!("posted before the open: {e}"))?;
    if dir.counts().strict != before {
        return Err("a refused replace committed".into());
    }
    // A successful open: the replace commits.
    let replaced = run(&mut w, replace());
    assert!(
        matches!(replaced, CollectionReply::Replaced(Ok(_))),
        "{replaced:?}"
    );
    drop(w);
    assert_eq!(stored(&dir, &path, PRODUCTS).len(), 0);
    Ok(())
}

#[test]
fn a_replace_needs_the_collection_open_when_posted_and_when_run() {
    replace_needs_the_open(Seed::None).unwrap();
}

/// Seed: the open flag survives a later failed open and is read only when the replace runs.
#[test]
fn seeded_an_open_flag_that_outlives_its_open_fails_the_check() {
    let refused = replace_needs_the_open(Seed::OpenedSticks).unwrap_err();
    assert!(
        refused.contains("after a busy open: Replaced(Ok"),
        "{refused}"
    );
}

/// A served read starts at the low cut: a read from the high cut is refused by name, and
/// one from the low cut answers the stored rows.
#[test]
fn a_served_read_from_another_cut_is_refused() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut first = launch(&dir, &path, Door::Posts);
    first.answer(&reply(2));
    drop(first);
    let mut w = writer(&dir, &path, Seed::None);
    run(&mut w, open_as("items"));
    let read = |from| CollectionOp::Read { from, limit: 1 };
    let high = run(&mut w, read(exact_collection_api::Cut::High));
    let span = OriginRefusal::InvalidWindow(exact_collection_api::Invalid::Span);
    assert_eq!(high, CollectionReply::Read(Err(span)));
    let CollectionReply::Read(Ok(low)) = run(&mut w, read(exact_collection_api::Cut::Low)) else {
        panic!("the low cut is read");
    };
    assert_eq!(low.rows.len(), 1);
}

/// 2,048 stored rows, then a reply of none, and of ten: the store holds exactly the reply.
/// A replace of n rows over m stored rows reads at most 2n + 3m + 16 store entries: per
/// row written its prior record and its place, per stored row its order entry and, when the
/// reply omits it, its record gathered to delete it; and the source's head and page.
#[test]
fn a_reply_that_shrinks_the_collection_leaves_exactly_its_rows() {
    let source = pitch_one();
    for m in [0, 10] {
        let (dir, (_root, path)) = (Dir::default(), directory());
        let mut first = launch_source(&dir, &path, Door::Posts, &source);
        first.answer(&reply(2048));
        drop(first);
        let mut served = launch_source(&dir, &path, Door::Posts, &source);
        let (before, replaces_before) = (dir.counts(), served.read_by_replaces);
        served.answer(&reply(m));
        let used = dir.counts() - before;
        let entries = served.read_by_replaces - replaces_before;
        println!("2048 -> {m}: replace read {entries} entries, {used:?}");
        assert!(entries <= 2 * m + 3 * 2048 + 16, "{entries} entries");
        assert_eq!(used.strict, 1);
        assert_eq!(served.failure(), None);
        assert_eq!(served.shown().len(), m);
        drop(served);
        assert_eq!(
            stored(&dir, &path, &source).len(),
            m,
            "the store holds the reply"
        );
    }
}

/// A reply delivered to the engine is answered as the engine answers it.
#[allow(dead_code)]
fn deliver(served: &mut Served, body: &[u8]) -> Verdict {
    let work = served.request();
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: body.to_vec(),
    };
    served.engine.deliver(&work.capability, reply)
}

/// A partition whose catalog names no source (an origin's) looks for none: the launch
/// computes no collection id to find one. A served partition looks once.
#[test]
fn an_origin_partition_computes_no_served_id() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let bytes = envelope(NOTES);
    let writer: Writer<'_, Dir, u32> =
        Writer::launch(dir.clone(), &path, partition(&bytes)).unwrap();
    assert!(writer.served.is_none());
    assert_eq!(writer.served_lookups, 0);
    drop(writer);
    let (dir, (_root, path)) = (Dir::default(), directory());
    let served = launch(&dir, &path, Door::Posts);
    assert_eq!(served.writer.served_lookups, 1);
}

/// A store holding a number key past 2^53 - 1 (written before such keys were refused at
/// convert): the window is refused by name, so no row shows as another key, the request stays
/// out, and the reply's rows then replace it and show.
#[test]
fn a_stored_key_past_two_to_the_fifty_three_is_refused_at_open() {
    for keys in [vec![(1i64 << 53) + 1], vec![1i64 << 53, (1i64 << 53) + 1]] {
        let (dir, (_root, path)) = (Dir::default(), directory());
        let bytes = envelope(PRODUCTS);
        let opened = CollectionPlan::decode(&bytes, Admission::Open).unwrap();
        let shape = exact_core_origin::shape_id(&opened).unwrap();
        let mut w = writer(&dir, &path, Seed::None);
        run(&mut w, open_as("items"));
        let rows = (keys.iter())
            .map(|&k| exact_collection_api::Row {
                shape,
                version: 1,
                fields: vec![
                    exact_collection_api::Value::Signed(k),
                    exact_collection_api::Value::Text(format!("key {k}")),
                ],
            })
            .collect();
        let stored = run(&mut w, CollectionOp::Replace { rows });
        assert!(
            matches!(stored, CollectionReply::Replaced(Ok(_))),
            "{stored:?}"
        );
        drop(w);
        let mut served = launch(&dir, &path, Door::Posts);
        let failure = served.failure().unwrap_or_default();
        assert!(failure.contains("InexactNumber"), "{keys:?}: {failure}");
        assert!(served.shown().is_empty(), "{keys:?}");
        assert!(pending(&served));
        assert_eq!(status(&served, "current"), Some(PlanValue::Bool(false)));
        served.answer(&reply(3));
        assert_eq!(served.shown().len(), 3);
        assert_eq!(served.failure(), None);
        assert!(!pending(&served));
    }
}

/// The fixture in served order.
fn served_order() -> String {
    assert_eq!(PRODUCTS.matches("  order (id)\n").count(), 1);
    PRODUCTS.replace("  order (id)\n", "  order served\n")
}

/// A replace posted to the writer of a collection in served order, its two rows' keys
/// distinct and their positions tied, over two rows a reply stored: refused as the store
/// refuses a page that repeats a key, before it commits, with the source's head and the
/// stored window as they were, which a later session shows.
fn tied_replace(seed: Seed) -> Result<(), String> {
    use exact_collection_api::{Cut, Refusal, Value};
    let source = served_order();
    let (dir, (_root, path)) = (Dir::default(), directory());
    let in_order = exact_engine_origin::CollectionLinks::FLAT.with_served_order();
    let mut first = launch_selected(&dir, &path, &source, in_order);
    first.answer(&reply(2));
    let shown = first.shown();
    assert_eq!(shown.len(), 2, "{shown:?}");
    drop(first);
    let mut w = writer_of(&dir, &path, &source, seed);
    w.served.as_mut().expect("served").seed = seed;
    run(&mut w, open_as("items"));
    let read = || CollectionOp::Read {
        from: Cut::Low,
        limit: 16,
    };
    let CollectionReply::Read(Ok(before)) = run(&mut w, read()) else {
        panic!("the stored window is read");
    };
    let mut rows: Vec<_> = before.rows.iter().map(|at| at.row.clone()).collect();
    assert_eq!(rows.len(), 2);
    for row in &mut rows {
        *row.fields.last_mut().expect("a position") = Value::Unsigned(0);
    }
    let strict = dir.counts().strict;
    let replaced = run(&mut w, CollectionOp::Replace { rows });
    let read_after = run(&mut w, read());
    drop(w);
    let again = launch_selected(&dir, &path, &source, in_order);
    let refused = ReplaceRefusal::Store(Refusal::WrongPage);
    if replaced != CollectionReply::Replaced(Err(refused)) {
        return Err(format!(
            "a tied replace was answered {replaced:?}; a later session shows {:?}, failure {:?}",
            again.shown(),
            again.failure()
        ));
    }
    assert_eq!(dir.counts().strict, strict, "nothing committed");
    assert_eq!(
        read_after,
        CollectionReply::Read(Ok(before)),
        "head and rows"
    );
    assert_eq!(again.shown(), shown);
    Ok(())
}

#[test]
fn a_served_order_replace_whose_positions_tie_is_refused_before_it_commits() {
    tied_replace(Seed::None).unwrap();
}

/// Seed: the writer commits the tied rows; the stored window is gone, and a later session
/// shows none of its rows.
#[test]
fn seeded_a_tied_replace_that_commits_fails_the_check() {
    let refused = tied_replace(Seed::TiedPositions).unwrap_err();
    assert!(
        refused.contains("answered Replaced(Ok") && refused.contains("a later session shows [],"),
        "{refused}"
    );
}
