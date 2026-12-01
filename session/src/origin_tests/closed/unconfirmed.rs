//! What a close counts as possibly saved: only an edit that reached the writer and was
//! answered without an outcome. An edit queued behind it never reached the writer and is
//! not saved; an edit answered so is reported so even when the end waits out its wait for
//! something else.

use super::*;

/// The findings of a close through the session's own `close` entry, its count, and how
/// long it took.
fn closed(session: &Served, app: &Path) -> (Vec<String>, serde_json::Value, Duration) {
    session.gate.arm(|_| {});
    let began = Instant::now();
    let closed = crate::cli::close(&close_request(app));
    let took = began.elapsed();
    let said = closed.findings.iter().map(|d| d.message.clone()).collect();
    (said, closed.result["unsaved"].clone(), took)
}

const MAY_BE: &str = "1 edit the app took may or may not be saved: the writer could not confirm";

/// The first of two adds is posted and the second waits behind it; as the end begins the
/// writer answers the first as it cannot confirm it, and takes no more. The first may be
/// saved; the second never reached the writer and is not.
#[test]
fn an_edit_queued_behind_an_unconfirmed_one_is_not_saved() {
    let (session, app, _, _) = copied(WAIT);
    session.gate.hold();
    session.add("first");
    session.add("second");
    assert_eq!(
        session.gate.holding(),
        1,
        "the second waits behind the first"
    );
    session.gate.arm(|c| c.reconcile = true);
    let (said, unsaved, _) = closed(&session, &app);
    println!("queued behind: {said:?}, unsaved {unsaved}");
    assert_eq!(unsaved, 2);
    let none = "1 edit the app took had no answer from the collection's writer within";
    let ways: Vec<_> = said.iter().map(|s| s.starts_with(none)).collect();
    assert_eq!(said.first().map(String::as_str), Some(MAY_BE), "{said:?}");
    assert_eq!(ways, [false, true], "{said:?}");
}

/// The first add commits and the window read its commit demands is held through the end;
/// the second add's edit, posted, is answered as the writer cannot confirm it as the end
/// begins. The end waits out its wait for the read, and the second is reported as one that
/// may be saved, not as one without an answer.
#[test]
fn an_unconfirmed_edit_is_so_when_a_read_runs_out_the_wait() {
    let (session, app, _, _) = copied(WAIT);
    session.gate.hold();
    session.add("first");
    session.gate.pass_first();
    let began = Instant::now();
    while session.gate.holding() == 0 {
        assert!(began.elapsed() < BOUND, "the commit's read is posted");
        std::thread::sleep(Duration::from_millis(1));
    }
    session.add("second");
    assert_eq!(session.gate.holding(), 2, "the read, and the second's edit");
    session.gate.arm(|c| c.reconcile = true);
    let (said, unsaved, took) = closed(&session, &app);
    let waited = session.gate.waited();
    println!("read held: {said:?}, unsaved {unsaved}, end waited {waited:?}");
    assert_eq!(unsaved, 1);
    assert_eq!(said, [MAY_BE]);
    waited_once(took, waited, 2);
}
