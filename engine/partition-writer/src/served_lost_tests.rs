//! A served collection through a lost answer: `current(items)` is false from the moment a
//! reply's replace is released until a window at the head it produced is shown, and a
//! settlement survives the rollback of the turn that failed to show it; a replace's
//! terminal answer ends the record of its unknown commit, and each of the open, the read
//! and the replace counts its own refusals toward [`served::PASSES`].

use super::served_outcome_tests::{open_as, pending, run, stored, writer};
use super::served_settles_tests::{drain, flag, post, reply_with, rows, showing_one};
use super::served_tests::*;
use crate::tests::*;
use crate::*;
use exact_collection_door::{Collections, OriginRefusal, ReplaceRefusal};
use exact_engine_origin::CollectionCapability;

/// Step the writer to its next answer, at most `steps` steps.
pub(super) fn answered(
    w: &mut Writer<'static, Dir, CollectionCapability>,
    steps: usize,
) -> Option<Answer<CollectionCapability>> {
    for _ in 0..steps {
        if let Step::Answered(answer) = w.step() {
            return Some(answer);
        }
    }
    None
}

/// Deliver `answer` to the engine and present what it publishes.
pub(super) fn deliver(served: &mut Served, answer: Answer<CollectionCapability>) {
    let Answer::Origin { capability, reply } = answer;
    served.engine.deliver_collection(&capability, reply);
    present(&mut served.engine);
}

/// Every store call from now fails as `fault`.
pub(super) fn every_call(dir: &Dir, fault: Injected) {
    dir.schedule(&(0..100_000).map(|i| (i, fault)).collect::<Vec<_>>());
}

/// A replace's commit lands and its answer is lost: the store holds the reply's rows, the
/// screen the rows before them. Through the recovery `current(items)` is false; the
/// window at the head the replace produced sets it again.
#[test]
fn current_is_false_while_a_lost_replace_recovers() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = showing_one(&dir, &path, PRODUCTS);
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    dir.arm(Fault::FailAfterCommit);
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    // The commit landed (`Fault::FailAfterCommit`); its answer is lost.
    assert!(matches!(served.writer.step(), Step::Waiting));
    assert_eq!(served.shown(), ["Product 00001"]);
    assert!(
        !flag(&served, "current"),
        "current over rows the store replaced while the replace recovers"
    );
    let answer = answered(&mut served.writer, 8).expect("recovered");
    deliver(&mut served, answer);
    served.serve();
    assert_eq!(served.shown().len(), 3);
    assert!(flag(&served, "current") && !pending(&served));
}

/// The first window's read is out when the source's reply releases its replace; the window
/// arrives, read at the head before the replace, and then the replace's commit lands and
/// its answer is lost. That window does not set `current(items)`.
#[test]
fn a_first_window_read_before_the_release_does_not_set_current() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut first = launch(&dir, &path, Door::Posts);
    first.answer(&reply(1));
    drop(first);
    let mut served = launch_held(&dir, &path, Door::Posts, PRODUCTS);
    let [open] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    assert!(served.writer.post(Posted::Origin(open)).unwrap().is_none());
    let opened = answered(&mut served.writer, 8).expect("opened");
    deliver(&mut served, opened);
    let [read] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    assert!(served.writer.post(Posted::Origin(read)).unwrap().is_none());
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    let window = answered(&mut served.writer, 8).expect("the window");
    deliver(&mut served, window);
    assert_eq!(served.shown(), ["Product 00001"]);
    dir.arm(Fault::FailAfterCommit);
    // The commit landed (`Fault::FailAfterCommit`); its answer is lost.
    assert!(matches!(served.writer.step(), Step::Waiting));
    assert!(
        !flag(&served, "current"),
        "current over rows the store replaced, set by a window read before the release"
    );
    let answer = answered(&mut served.writer, 8).expect("recovered");
    deliver(&mut served, answer);
    served.serve();
    assert_eq!(served.shown().len(), 3);
    assert!(flag(&served, "current") && !pending(&served));
}

/// The writer answers the open, then the replace's commit lands, its answer is lost, and
/// the store refuses every call to the bound: the replace is answered recovery required.
/// The open's answer is delivered after that, so the first window's read is issued before
/// the replace settled and runs after it: that read never sets `current(items)`.
#[test]
fn a_first_window_read_issued_before_a_recovery_does_not_set_current() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut first = launch(&dir, &path, Door::Posts);
    first.answer(&reply(1));
    drop(first);
    let mut served = launch_held(&dir, &path, Door::Posts, PRODUCTS);
    let [open] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    assert!(served.writer.post(Posted::Origin(open)).unwrap().is_none());
    let opened = answered(&mut served.writer, 8).expect("opened");
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    dir.arm(Fault::FailAfterCommit);
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    assert!(matches!(served.writer.step(), Step::Waiting));
    every_call(&dir, Injected::Lost);
    let recovery = answered(&mut served.writer, 1_000).expect("answered at the bound");
    dir.schedule(&[]);
    deliver(&mut served, opened);
    deliver(&mut served, recovery);
    served.serve();
    assert!(
        !flag(&served, "current"),
        "current from a read issued before the replace settled, over {:?}",
        served.shown()
    );
}

/// A replace whose handle fails at every attempt and cannot be reopened is answered
/// `ReopenStore`: this writer can no longer read what the store holds, so the answer
/// clears `current(items)` as one of code `RECOVERY` does, and asks for no window.
fn handle_gone() -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = showing_one(&dir, &path, PRODUCTS);
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    every_call(&dir, Injected::Lost);
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    let answer = answered(&mut served.writer, 1_000).expect("answered at the bound");
    let Answer::Origin { capability, reply } = answer;
    let gone = OriginRefusal::Store(exact_collection_api::origin::StoreWhy::ReopenStore);
    assert_eq!(
        reply,
        CollectionReply::Replaced(Err(ReplaceRefusal::Port(gone)))
    );
    served.engine.deliver_collection(&capability, reply);
    present(&mut served.engine);
    let failure = served.failure().unwrap_or_default();
    if flag(&served, "current") {
        return Err(format!("current after the handle is gone: {failure}"));
    }
    let released = served.engine.take_collection_work();
    if !released.is_empty() {
        return Err(format!(
            "a window asked of a store it cannot read: {}",
            released.len()
        ));
    }
    assert!(failure.contains("collection-recovery"), "{failure}");
    assert!(!pending(&served));
    Ok(())
}

#[test]
fn a_replace_whose_handle_is_gone_clears_current() {
    handle_gone().unwrap();
}

/// The fixture with a view that traps in every turn in which the request is settled and
/// the rows are not current.
fn trapping_stale() -> String {
    let anchor = "component Products:\n  view:\n    column:\n";
    assert_eq!(PRODUCTS.matches(anchor).count(), 1, "the trap's anchor");
    PRODUCTS.replace(
        anchor,
        "component Products:\n  state zero = 0\n  view:\n    column:\n      if !pending(items):\n        if !current(items):\n          for i in range(1 / zero) key=i:\n            text \"never\"\n",
    )
}

/// A replace whose commit landed is answered recovery required, and the view traps when
/// that answer clears `pending` and `current`: the settlement stands through the rollback,
/// so `current(items)` is not left true over rows the store may have replaced.
#[test]
fn a_trapped_recovery_leaves_current_false() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = showing_one(&dir, &path, &trapping_stale());
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    dir.arm(Fault::FailAfterCommit);
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    assert!(matches!(served.writer.step(), Step::Waiting));
    every_call(&dir, Injected::Lost);
    let recovery = answered(&mut served.writer, 1_000).expect("answered at the bound");
    dir.schedule(&[]);
    deliver(&mut served, recovery);
    let (shown, current, pending) = (served.shown(), flag(&served, "current"), pending(&served));
    let failure = served.failure().unwrap_or_default();
    drop(served);
    let held = stored(&dir, &path, PRODUCTS);
    assert!(
        !current || shown == held,
        "current with {shown:?} shown and {held:?} stored"
    );
    assert!(!pending, "pending with nothing outstanding");
    assert!(
        failure.contains("collection-recovery"),
        "the settled failure stands: {failure:?}"
    );
}

/// Replace A's commit lands and its answer is lost; while A waits, an open is posted that
/// the store refuses for now to the bound. A is answered after it, and then, after a good
/// open, replace B of other rows: A answered as landed, and B written.
fn landed_then_refused_open(seed: Seed) -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut w = writer(&dir, &path, seed);
    let opened = run(&mut w, open_as("items"));
    assert!(
        matches!(opened, CollectionReply::Opened(Ok(_))),
        "{opened:?}"
    );
    dir.arm(Fault::FailAfterCommit);
    post(&mut w, 2, CollectionOp::Replace { rows: rows(2) });
    assert!(matches!(w.step(), Step::Waiting));
    every_call(&dir, Injected::Busy);
    post(&mut w, 3, open_as("items"));
    let refused = loop {
        match w.step() {
            Step::Answered(Answer::Origin {
                capability: 3,
                reply,
            }) => break reply,
            Step::Answered(Answer::Origin { capability, reply }) => {
                return Err(format!("answered {capability} first: {reply:?}"))
            }
            _ => {}
        }
    };
    assert!(
        matches!(refused, CollectionReply::Opened(Err(_))),
        "{refused:?}"
    );
    dir.schedule(&[]);
    let a = drain(&mut w, 64);
    let opened = run(&mut w, open_as("items"));
    assert!(
        matches!(opened, CollectionReply::Opened(Ok(_))),
        "{opened:?}"
    );
    post(&mut w, 5, CollectionOp::Replace { rows: rows(3) });
    let b = drain(&mut w, 64);
    drop(w);
    let held = stored(&dir, &path, PRODUCTS);
    match (&a[..], &b[..]) {
        ([(2, CollectionReply::Replaced(Ok(_)))], [(5, CollectionReply::Replaced(Ok(_)))])
            if held.len() == 3 =>
        {
            Ok(())
        }
        _ => Err(format!("A: {a:?}; B: {b:?}; stored {} rows", held.len())),
    }
}

#[test]
fn a_landed_replace_is_settled_from_the_head_before_not_opened() {
    landed_then_refused_open(Seed::None).unwrap();
}

/// Seed: a replace's terminal answer keeps the unknown record, and `NotOpened` comes first.
#[test]
fn seeded_an_unknown_record_kept_past_its_answer_fails_the_check() {
    let refused = landed_then_refused_open(Seed::KeepsUnknown).unwrap_err();
    assert!(
        refused.starts_with("A: [(2, Replaced(Err(NotOpened)))]; B: [(5, Replaced(Ok("),
        "{refused}"
    );
    assert!(refused.ends_with("stored 2 rows"), "{refused}");
}

/// A replace refused for now [`served::PASSES`] - 1 times, then a read posted into a store
/// still busy: the read waits at its first refusal.
fn read_after_a_waiting_replace(seed: Seed) -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut w = writer(&dir, &path, seed);
    w.served.as_mut().expect("served").seed = seed;
    let opened = run(&mut w, open_as("items"));
    assert!(
        matches!(opened, CollectionReply::Opened(Ok(_))),
        "{opened:?}"
    );
    every_call(&dir, Injected::Busy);
    post(&mut w, 2, CollectionOp::Replace { rows: rows(2) });
    for _ in 1..served::PASSES {
        assert!(matches!(w.step(), Step::Waiting));
    }
    let read = CollectionOp::Read {
        from: exact_collection_api::Cut::Low,
        limit: 8,
    };
    post(&mut w, 3, read);
    match w.step() {
        Step::Answered(Answer::Origin { capability, reply }) => Err(format!(
            "answered at its first refusal: {capability} {reply:?}"
        )),
        _ => Ok(()),
    }
}

#[test]
fn a_read_counts_its_own_refusals() {
    read_after_a_waiting_replace(Seed::None).unwrap();
}

/// Seed: one count serves every unit of the partition.
#[test]
fn seeded_a_count_shared_by_the_units_fails_the_check() {
    let refused = read_after_a_waiting_replace(Seed::SharedCount).unwrap_err();
    assert!(
        refused.starts_with("answered at its first refusal: 3 Read(Err("),
        "{refused}"
    );
    let refused = reads_between_refusals(Seed::SharedCount).unwrap_err();
    assert_eq!(refused, "the replace is not answered after 100 refusals");
}

/// The app's open is refused for now and waits; the source's reply is posted behind it as
/// a replace; the open then succeeds. The replace is admitted on that open's answer.
fn behind_a_waiting_open(seed: Seed) -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut w = writer(&dir, &path, seed);
    dir.schedule(&[(0, Injected::Busy), (1, Injected::Busy)]);
    post(&mut w, 1, open_as("items"));
    assert!(matches!(w.step(), Step::Waiting));
    post(&mut w, 2, CollectionOp::Replace { rows: rows(2) });
    let answers = drain(&mut w, 64);
    drop(w);
    let held = stored(&dir, &path, PRODUCTS);
    match &answers[..] {
        [(1, CollectionReply::Opened(Ok(_))), (2, CollectionReply::Replaced(Ok(_)))]
            if held.len() == 2 =>
        {
            Ok(())
        }
        _ => Err(format!("{answers:?}; stored {} rows", held.len())),
    }
}

#[test]
fn a_replace_posted_behind_a_waiting_open_is_admitted_on_its_answer() {
    behind_a_waiting_open(Seed::None).unwrap();
}

/// Seed: the replace is admitted by the open flag at its post alone (the rule before).
#[test]
fn seeded_a_replace_ahead_of_its_open_fails_the_check() {
    let refused = behind_a_waiting_open(Seed::AheadOfTheOpen).unwrap_err();
    assert!(
        refused.contains("(2, Replaced(Err(NotOpened)))"),
        "{refused}"
    );
}

/// A replace refused for now at every attempt, a read that succeeds between each two: the
/// replace is answered at its own [`served::PASSES`]-th refusal.
fn reads_between_refusals(seed: Seed) -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut w = writer(&dir, &path, seed);
    w.served.as_mut().expect("served").seed = seed;
    let opened = run(&mut w, open_as("items"));
    assert!(
        matches!(opened, CollectionReply::Opened(Ok(_))),
        "{opened:?}"
    );
    post(&mut w, 2, CollectionOp::Replace { rows: rows(2) });
    for attempt in 1..=100 {
        dir.schedule(&[(0, Injected::Busy)]);
        if let Step::Answered(Answer::Origin { capability, reply }) = w.step() {
            assert_eq!(capability, 2, "{reply:?}");
            return match attempt == served::PASSES as usize {
                true => Ok(()),
                false => Err(format!("answered at attempt {attempt}")),
            };
        }
        dir.schedule(&[]);
        let read = CollectionOp::Read {
            from: exact_collection_api::Cut::Low,
            limit: 8,
        };
        post(&mut w, 100 + attempt as u32, read);
        let Step::Answered(Answer::Origin { reply, .. }) = w.step() else {
            panic!("the read is answered");
        };
        assert!(matches!(reply, CollectionReply::Read(Ok(_))), "{reply:?}");
    }
    Err("the replace is not answered after 100 refusals".into())
}

#[test]
fn a_replace_counts_its_own_refusals_between_reads() {
    reads_between_refusals(Seed::None).unwrap();
}

/// After the store recovers, a taller viewport: the screen shows what the store holds,
/// with `current(items)` true, and a window's failure ended, a replace's standing; or why
/// not.
fn shown_after_a_later_demand(
    served: &mut Served,
    held: usize,
    replace_failed: bool,
) -> Result<(), String> {
    dir_recovered(served);
    let taller = exact_engine_api::Viewport {
        height: VIEWPORT.height + 48.,
        ..VIEWPORT
    };
    exact_engine_api::Engine::resize(&mut served.engine, taller);
    present(&mut served.engine);
    served.serve();
    let (shown, current) = (served.shown(), flag(served, "current"));
    let failure = served.failure();
    let said = failure.is_some() == replace_failed;
    match shown.len() == held && current && said && !pending(served) {
        true => Ok(()),
        false => Err(format!(
            "after a later demand: shown {shown:?}, current {current}, failure {failure:?}"
        )),
    }
}

/// The writer's handle is taken again at its next unit, with no fault scheduled.
fn dir_recovered(served: &mut Served) {
    let _ = served;
}

/// A replace whose commit landed is answered recovery required after the store refused
/// every attempt to the bound. The store recovers; at the next demand the screen shows
/// the rows the store holds, and the replace's failure stands.
#[test]
fn a_recovery_after_a_landed_commit_shows_the_rows_at_the_next_demand() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = showing_one(&dir, &path, PRODUCTS);
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    dir.arm(Fault::FailAfterCommit);
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    assert!(matches!(served.writer.step(), Step::Waiting));
    every_call(&dir, Injected::Lost);
    let recovery = answered(&mut served.writer, 1_000).expect("answered at the bound");
    dir.schedule(&[]);
    deliver(&mut served, recovery);
    assert!(served
        .failure()
        .is_some_and(|f| f.contains("RecoveryRequired")));
    shown_after_a_later_demand(&mut served, 3, true).unwrap();
}

/// The replace lands and is answered; the window that would show it is refused to the
/// bound. The store recovers; at the next demand the screen shows the rows.
#[test]
fn a_window_refused_to_the_bound_shows_the_rows_at_the_next_demand() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = showing_one(&dir, &path, PRODUCTS);
    reply_with(&mut served, 3);
    let [replace] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    assert!(served
        .writer
        .post(Posted::Origin(replace))
        .unwrap()
        .is_none());
    let replaced = answered(&mut served.writer, 8).expect("replaced");
    deliver(&mut served, replaced);
    let [read] = <[_; 1]>::try_from(served.engine.take_collection_work()).unwrap();
    every_call(&dir, Injected::Busy);
    assert!(served.writer.post(Posted::Origin(read)).unwrap().is_none());
    let refused = answered(&mut served.writer, 1_000).expect("answered at the bound");
    dir.schedule(&[]);
    deliver(&mut served, refused);
    assert!(served.failure().is_some(), "the window's refusal is said");
    shown_after_a_later_demand(&mut served, 3, false).unwrap();
}

/// Another writer takes the directory: the read that meets it is answered by name, and so is
/// every later unit, at once, with no store call.
fn superseded_calls(seed: Seed) -> Result<(), String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut w = writer(&dir, &path, Seed::None);
    w.served.as_mut().expect("served").seed = seed;
    let opened = run(&mut w, open_as("items"));
    assert!(
        matches!(opened, CollectionReply::Opened(Ok(_))),
        "{opened:?}"
    );
    let read = || CollectionOp::Read {
        from: exact_collection_api::Cut::Low,
        limit: 8,
    };
    dir.schedule(&[(0, Injected::Superseded)]);
    post(&mut w, 2, read());
    let first = drain(&mut w, 8);
    assert!(
        matches!(
            &first[..],
            [(2, CollectionReply::Read(Err(OriginRefusal::Store(_))))]
        ),
        "{first:?}"
    );
    let before = dir.counts();
    post(&mut w, 3, read());
    let later = drain(&mut w, 8);
    let calls = dir.counts() - before;
    let named = OriginRefusal::Store(exact_collection_api::origin::StoreWhy::OpenAsCurrentWriter);
    assert_eq!(later, [(3, CollectionReply::Read(Err(named)))]);
    match calls.opens {
        0 => Ok(()),
        n => Err(format!("a later unit made {n} opens")),
    }
}

#[test]
fn a_superseded_writer_answers_later_units_with_no_store_call() {
    superseded_calls(Seed::None).unwrap();
}

/// Seed: the writer forgets it was superseded and reopens for the next unit.
#[test]
fn seeded_a_superseded_writer_that_forgets_fails_the_check() {
    assert_eq!(
        superseded_calls(Seed::SupersededOnce).unwrap_err(),
        "a later unit made 1 opens"
    );
}
