//! A served collection under store faults says what is true: a unit parked for retry keeps
//! its own slot, so a retried open never displaces a posted replace; `current(items)` is
//! false from the answer that says a replace landed until a window at that head is shown,
//! and after an answer that leaves the store's rows unknown; a unit the store keeps
//! refusing is answered after [`served::PASSES`] attempts, and one whose epoch another
//! writer took is answered at once, by name.

use super::served_outcome_tests::{open_as, pending, run, status, stored, writer};
use super::served_tests::*;
use crate::tests::*;
use crate::*;
use exact_collection_api::{Row, Value};
use exact_collection_door::{Collections, OriginRefusal, ReplaceRefusal};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_plan::Value as PlanValue;

/// Rows 1 to `n` of the fixture's shape, keyed by their number.
pub(super) fn rows(n: i64) -> Vec<Row> {
    let bytes = envelope(PRODUCTS);
    let opened = CollectionPlan::decode(&bytes, Admission::Open).unwrap();
    let shape = exact_engine_origin::shape_id(&opened).unwrap();
    (1..=n)
        .map(|k| Row {
            shape,
            version: 1,
            fields: vec![Value::Signed(k), Value::Text(format!("Product {k:05}"))],
        })
        .collect()
}

/// Step until the writer is idle, at most `steps` times: the answers, by capability.
pub(super) fn drain(w: &mut Writer<'_, Dir, u32>, steps: usize) -> Vec<(u32, CollectionReply)> {
    let mut answers = Vec::new();
    for _ in 0..steps {
        match w.step() {
            Step::Answered(Answer::Origin { capability, reply }) => {
                answers.push((capability, reply))
            }
            Step::Idle => break,
            _ => {}
        }
    }
    answers
}

pub(super) fn post(w: &mut Writer<'_, Dir, u32>, capability: u32, op: CollectionOp) {
    let work = Posted::Origin(CollectionWork { capability, op });
    assert!(w.post(work).unwrap().is_none());
}

/// An idle slice fails and drops the handle; the app's open and the reply's replace are
/// posted; the open's reopen meets a busy store. Both are answered, and the rows land.
fn retried_open_keeps_the_replace(seed: Seed) -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut w = writer(&dir, &path, seed);
    let opened = run(&mut w, open_as("items"));
    assert!(
        matches!(opened, CollectionReply::Opened(Ok(_))),
        "{opened:?}"
    );
    // A fresh engine owes maintenance; its idle slice fails and drops the handle.
    dir.arm(Fault::MaintainLost);
    assert!(matches!(w.step(), Step::Idle));
    assert!(w.fenced(), "the idle slice dropped the handle");
    dir.schedule(&[(0, Injected::Busy)]);
    post(&mut w, 3, open_as("items"));
    post(&mut w, 4, CollectionOp::Replace { rows: rows(2) });
    let answers = drain(&mut w, 64);
    let replaced = answers.iter().find(|(c, _)| *c == 4);
    if !matches!(replaced, Some((_, CollectionReply::Replaced(Ok(_))))) {
        return Err(format!("the replace is answered: {answers:?}"));
    }
    let open =
        |(c, r): &(u32, CollectionReply)| *c == 3 && matches!(r, CollectionReply::Opened(Ok(_)));
    assert!(answers.iter().any(open), "{answers:?}");
    drop(w);
    assert_eq!(stored(&dir, &path, PRODUCTS).len(), 2, "the rows landed");
    Ok(())
}

#[test]
fn an_open_retried_after_an_idle_failure_keeps_the_posted_replace() {
    retried_open_keeps_the_replace(Seed::None).unwrap();
}

/// Seed: the parked open takes the replace's slot.
#[test]
fn seeded_an_open_parked_in_the_replace_slot_fails_the_check() {
    let refused = retried_open_keeps_the_replace(Seed::ParkedInReplace).unwrap_err();
    assert!(
        refused.starts_with("the replace is answered: [(3, Opened(Ok"),
        "{refused}"
    );
}

pub(super) fn flag(served: &Served, subject: &str) -> bool {
    status(served, subject) == Some(PlanValue::Bool(true))
}

/// The engine's released work, posted one at a time, each stepped to its answer and
/// delivered, at most `steps` steps each; false when one went unanswered.
fn serve_steps(served: &mut Served, steps: usize) -> bool {
    loop {
        let work = served.engine.take_collection_work();
        if work.is_empty() {
            return true;
        }
        for item in work {
            assert!(served.writer.post(Posted::Origin(item)).unwrap().is_none());
            let mut answered = None;
            for _ in 0..steps {
                if let Step::Answered(answer) = served.writer.step() {
                    answered = Some(answer);
                    break;
                }
            }
            let Some(Answer::Origin { capability, reply }) = answered else {
                return false;
            };
            served.engine.deliver_collection(&capability, reply);
            present(&mut served.engine);
        }
    }
}

/// Deliver the source's reply of `n` rows and present it.
pub(super) fn reply_with(served: &mut Served, n: usize) {
    let work = served.request();
    let reply = exact_engine_api::Reply::Response {
        status: 200,
        headers: vec![],
        body: reply(n),
    };
    exact_engine_api::Engine::deliver(&mut served.engine, &work.capability, reply);
    present(&mut served.engine);
}

/// One stored row shown, `current(items)` true, the request out.
pub(super) fn showing_one(dir: &Dir, path: &std::path::Path, source: &str) -> Served {
    let mut first = launch(dir, path, Door::Posts);
    first.answer(&reply(1));
    drop(first);
    let served = launch_source(dir, path, Door::Posts, source);
    assert_eq!(served.shown(), ["Product 00001"]);
    assert!(flag(&served, "current") && pending(&served));
    served
}

/// The replace lands and its answer is delivered; every window read after it fails. While
/// the screen shows the rows the store no longer holds, `current(items)` is false.
#[test]
fn current_is_false_while_a_landed_replace_is_not_shown() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = showing_one(&dir, &path, PRODUCTS);
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    let Some(Answer::Origin { capability, reply }) = answer(&mut served.writer) else {
        panic!("the replace is answered");
    };
    assert!(
        matches!(reply, CollectionReply::Replaced(Ok(_))),
        "{reply:?}"
    );
    served.engine.deliver_collection(&capability, reply);
    present(&mut served.engine);
    dir.schedule(&(0..8).map(|i| (i, Injected::Lost)).collect::<Vec<_>>());
    let [read] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    assert!(served.writer.post(Posted::Origin(read)).unwrap().is_none());
    for _ in 0..3 {
        assert!(matches!(served.writer.step(), Step::Waiting));
    }
    assert_eq!(served.shown(), ["Product 00001"]);
    assert!(
        !flag(&served, "current"),
        "current over rows the store replaced"
    );
    assert!(pending(&served));
}

/// The fixture with a view that traps in every turn in which the request is not pending.
pub(super) fn trapping() -> String {
    let anchor = "component Products:\n  view:\n    column:\n";
    assert_eq!(PRODUCTS.matches(anchor).count(), 1, "the trap's anchor");
    PRODUCTS.replace(
        anchor,
        "component Products:\n  state zero = 0\n  view:\n    column:\n      if !pending(items):\n        for i in range(1 / zero) key=i:\n          text \"never\"\n",
    )
}

/// The view traps when the window that shows the replace clears `pending`: that
/// publication is rolled back, and what stands says nothing false. The request's
/// settlement stands through the rollback: `pending(items)` is false with nothing
/// outstanding, and stays so through a later turn.
#[test]
fn a_trapped_final_window_leaves_current_false_over_the_rows_it_did_not_show() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = showing_one(&dir, &path, &trapping());
    reply_with(&mut served, 3);
    assert!(serve_steps(&mut served, 64));
    let mut seen = Vec::new();
    for turn in ["the trapped window", "a later turn"] {
        let (shown, current) = (served.shown(), flag(&served, "current"));
        seen.push((turn, shown, current, pending(&served), served.failure()));
        assert!(served.engine.take_collection_work().is_empty());
        assert!(matches!(served.writer.step(), Step::Idle | Step::Owed));
        let taller = exact_engine_api::Viewport {
            height: VIEWPORT.height + 48.,
            ..VIEWPORT
        };
        exact_engine_api::Engine::resize(&mut served.engine, taller);
        present(&mut served.engine);
        assert!(serve_steps(&mut served, 64));
    }
    drop(served);
    let held = stored(&dir, &path, PRODUCTS);
    assert_eq!(held.len(), 3);
    for (turn, shown, current, pending, failure) in seen {
        assert!(
            !current || shown == held,
            "after {turn}: current with {shown:?} shown and {held:?} stored"
        );
        assert!(!pending, "after {turn}: pending with nothing outstanding");
        assert_eq!(failure, None, "after {turn}: the replace landed");
    }
}

/// A replace whose commit landed and lost its answer, and then a store that fails every
/// call: the request settles, failed, within the bound, `pending(items)` false and
/// `current(items)` false over rows the store may have replaced.
fn never_recovers(seed: Seed) -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = showing_one(&dir, &path, PRODUCTS);
    served.writer.served.as_mut().expect("served").seed = seed;
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    dir.arm(Fault::FailAfterCommit);
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    assert!(matches!(served.writer.step(), Step::Waiting));
    dir.schedule(
        &(0..100_000)
            .map(|i| (i, Injected::Lost))
            .collect::<Vec<_>>(),
    );
    let mut steps = 0;
    let answered = loop {
        steps += 1;
        match served.writer.step() {
            Step::Answered(answer) => break Some(answer),
            _ if steps == 1_000 => break None,
            _ => {}
        }
    };
    let Some(Answer::Origin { capability, reply }) = answered else {
        return Err(format!("no answer after {steps} steps"));
    };
    assert_eq!(
        steps,
        served::PASSES as usize - 1,
        "the bound, counted from the lost commit"
    );
    served.engine.deliver_collection(&capability, reply);
    present(&mut served.engine);
    let failure = served.failure().unwrap_or_default();
    assert!(failure.contains("RecoveryRequired"), "{failure}");
    assert!(!pending(&served));
    assert!(!flag(&served, "current"));
    Ok(())
}

#[test]
fn a_store_that_never_recovers_settles_the_replace_as_unknown() {
    never_recovers(Seed::None).unwrap();
}

/// Seed: a unit the store refuses for now waits for it however long.
#[test]
fn seeded_an_unbounded_retry_fails_the_check() {
    let refused = never_recovers(Seed::Unbounded).unwrap_err();
    assert_eq!(refused, "no answer after 1000 steps");
}

/// A replace whose commit landed and lost its answer, and then another writer takes the
/// directory (a real second launch, the next epoch): the replace is answered at the next
/// step, naming the other writer.
fn superseded_at_once(seed: Seed) -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = showing_one(&dir, &path, PRODUCTS);
    served.writer.seed = seed;
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    dir.arm(Fault::FailAfterCommit);
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    assert!(matches!(served.writer.step(), Step::Waiting));
    drop(writer(&dir, &path, Seed::None));
    let Step::Answered(Answer::Origin { capability, reply }) = served.writer.step() else {
        return Err("not answered at once".into());
    };
    let named = OriginRefusal::Store(exact_collection_api::origin::StoreWhy::OpenAsCurrentWriter);
    assert_eq!(
        reply,
        CollectionReply::Replaced(Err(ReplaceRefusal::Port(named)))
    );
    served.engine.deliver_collection(&capability, reply);
    present(&mut served.engine);
    let failure = served.failure().unwrap_or_default();
    assert!(failure.contains("open as the current writer"), "{failure}");
    assert!(!pending(&served));
    assert!(!flag(&served, "current"));
    Ok(())
}

#[test]
fn a_superseded_epoch_settles_the_replace_at_once() {
    superseded_at_once(Seed::None).unwrap();
}

/// Seed: a superseded reopen waits like a busy one while the outcome is unknown.
#[test]
fn seeded_a_superseded_reopen_that_waits_fails_the_check() {
    let refused = superseded_at_once(Seed::SupersededWaits).unwrap_err();
    assert_eq!(refused, "not answered at once");
}
