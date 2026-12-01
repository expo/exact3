//! An edit the writer refused before the close began, whose rollback the app's view refused
//! to publish: the screen still shows it as made and the store does not hold it, so the
//! close counts it. A rollback a later turn that stood published, by publishing what was
//! owed or by writing over it, is not counted: the user saw it.

use super::refused::refusing;
use super::*;

/// Type `title` and press `button`, each in one accepted run.
fn typed_and_pressed(session: &Served, title: &str, button: &str) {
    let typed = session.client.call(Op::Type {
        test_id: "draft".into(),
        text: title.into(),
    });
    assert!(typed.is_ok(), "{typed:?}");
    session.press(button);
}

/// The session over the refusing fixture with `titles` added by the named add, each held
/// at the door, the oldest refused while the session runs: its rollback's turn is refused
/// and the screen still shows it.
fn refused_before(titles: &[&str]) -> (Served, PathBuf, PathBuf) {
    let fixture = refusing();
    let (session, app, _, data) = copied_from(fixture.path(), WAIT);
    session.gate.hold();
    for title in titles {
        session.add(title);
    }
    session.gate.refuse_now();
    assert_eq!(session.listed(titles[0]), 1, "the rollback was not shown");
    (session, app, data)
}

/// `exact close` through the session's own entry from `app`: its count, its verdict and
/// what it said.
fn closed(app: &Path) -> (serde_json::Value, exact_op::Verdict, Vec<String>) {
    let closed = crate::cli::close(&close_request(app));
    let verdict = exact_op::Verdict::of(&closed.findings, false);
    let said: Vec<_> = closed.findings.iter().map(|d| d.message.clone()).collect();
    println!("{verdict:?}, {said:?}, {}", closed.result);
    (closed.result["unsaved"].clone(), verdict, said)
}

const REFUSED: &str = "refused by the collection's writer";

/// The defect: a shown add refused before the close, its rollback's turn refused, and
/// nothing outstanding when the close begins. The close answers `Unsaved` with 1, without
/// waiting, and `exact close` exits 1 with the refusal's finding.
#[test]
fn a_refusal_before_the_close_whose_rollback_is_owed_is_counted() {
    let (session, app, data) = refused_before(&["only"]);
    let (unsaved, verdict, said) = closed(&app);
    assert_eq!(unsaved, 1, "the shown, refused edit");
    assert_eq!(verdict.exit_code(), 1, "`exact close` exits 1");
    assert_eq!(said, [format!("1 edit the app took was {REFUSED}")]);
    assert_eq!(session.gate.waited(), None, "nothing was outstanding");
    assert_eq!(relaunched(&data), Vec::<String>::new());
}

/// The same, then a turn that stands publishes the owed rollback: the close answers
/// `Closed`, in its old bytes, with 0.
#[test]
fn a_rollback_a_later_turn_published_is_not_counted() {
    let (session, _, data) = refused_before(&["only"]);
    session.press("disarm");
    assert_eq!(
        session.listed("only"),
        0,
        "the disarmed turn showed the rollback"
    );
    let (count, _, waited) = session.close();
    assert_eq!(count, Some(0));
    assert_eq!(waited, None, "the end did not wait");
    assert_eq!(relaunched(&data), Vec::<String>::new());
}

/// Two shown adds, the second unnamed and waiting behind the first. The first is refused
/// and the turn of its rollback refused; that releases the second, which is refused too,
/// and its rollback's turn refused again. Both rows are still shown: the count is 2.
#[test]
fn two_refusals_with_an_owed_publication_between_them_count_two() {
    let fixture = refusing();
    let (session, app, _, data) = copied_from(fixture.path(), WAIT);
    session.gate.hold();
    session.add("one");
    typed_and_pressed(&session, "two", "plain");
    assert_eq!(
        session.gate.holding(),
        1,
        "the second waits behind the first"
    );
    session.gate.refuse_now();
    assert_eq!(
        session.listed("one"),
        1,
        "the first's rollback was not shown"
    );
    assert_eq!(session.gate.holding(), 1, "the refusal released the second");
    session.gate.refuse_now();
    let shown = (session.listed("one"), session.listed("two"));
    assert_eq!(shown, (1, 1), "neither rollback was shown");
    let (unsaved, verdict, said) = closed(&app);
    assert_eq!(unsaved, 2, "both refused edits");
    assert_eq!(verdict.exit_code(), 1);
    assert_eq!(said, [format!("2 edits the app took were {REFUSED}")]);
    assert_eq!(relaunched(&data), Vec::<String>::new());
}

/// After the refusal whose rollback is owed, a second named add stands: its turn shows the
/// list without the refused row and writes the add's status over the refusal's, so nothing
/// is owed. The second is held through the end: the count is 1, that edit, unanswered.
#[test]
fn an_add_that_writes_over_an_owed_rollback_shows_it() {
    let (session, app, data) = refused_before(&["one"]);
    session.add("two");
    let shown = (session.listed("one"), session.listed("two"));
    assert_eq!(shown, (0, 1), "the second add's turn showed the rollback");
    assert_eq!(session.gate.holding(), 1, "the second is held");
    let (unsaved, verdict, said) = closed(&app);
    assert_eq!(unsaved, 1, "the second, unanswered");
    assert_eq!(verdict.exit_code(), 1);
    let none = "1 edit the app took had no answer from the collection's writer within 200 ms";
    assert_eq!(said, [none]);
    assert_eq!(relaunched(&data), Vec::<String>::new());
}
