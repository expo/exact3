//! A refusal the engine consumed is counted whatever its publication's verdict: the writer
//! refuses a shown add during the end, the engine takes the edit out of what it holds, and
//! the app's view refuses the rollback's turn. The edit is unsaved and the close says so.

use super::*;

/// The fixture with its add named, a `plain` add that is not, and a view that refuses
/// every turn in which the named add's status failed until `disarm` is pressed: the turn
/// showing a refusal of the named add is refused.
pub(super) fn refusing() -> tempfile::TempDir {
    edited(&[
        (
            "    write notes.add(Note(title=draft))\n",
            "    write added = notes.add(Note(title=draft))\n",
        ),
        (
            "  action remove(k: string):\n",
            concat!(
                "  action plain:\n",
                "    write notes.add(Note(title=draft))\n",
                "  action disarm:\n",
                "    armed = false\n",
                "  action remove(k: string):\n",
            ),
        ),
        (
            "  state draft = \"\"\n",
            "  state draft = \"\"\n  state zero = 0\n  state armed = true\n",
        ),
        (
            "      button \"Add note\" press=add testId=\"add\"\n",
            concat!(
                "      button \"Add note\" press=add testId=\"add\"\n",
                "      button \"Plain\" press=plain testId=\"plain\"\n",
                "      button \"Disarm\" press=disarm testId=\"disarm\"\n",
                "      if armed:\n",
                "        if failed(added):\n",
                "          for i in range(1 / zero) key=i:\n",
                "            text \"never\"\n",
            ),
        ),
    ])
}

/// The fixture with each `(from, to)` replaced, each `from` found exactly once.
fn edited(edits: &[(&str, &str)]) -> tempfile::TempDir {
    let mut source = std::fs::read_to_string(app().join("app.contract")).unwrap();
    for (from, to) in edits {
        assert_eq!(source.matches(from).count(), 1, "{from:?}");
        source = source.replacen(from, to, 1);
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    std::fs::copy(app().join("app.json"), dir.path().join("app.json")).unwrap();
    dir
}

/// One shown add, refused by the writer as the end begins; the view refuses the turn that
/// rolls it back. The close fails with the refusal's finding, and `exact close` exits 1.
#[test]
fn a_refusal_whose_rollback_the_view_refuses_is_counted() {
    let fixture = refusing();
    let (session, app, _, data) = copied_from(fixture.path(), WAIT);
    session.gate.hold();
    session.add("only");
    assert_eq!(session.listed("only"), 1, "the add's row is shown");
    session.gate.arm(|c| c.refuse = true);
    let closed = crate::cli::close(&close_request(&app));
    let verdict = exact_op::Verdict::of(&closed.findings, false);
    let said: Vec<_> = closed.findings.iter().map(|d| d.message.as_str()).collect();
    println!("rollback refused: {verdict:?}, {said:?}, {}", closed.result);
    assert_eq!(closed.result["unsaved"], 1, "{}", closed.result);
    assert_eq!(verdict.exit_code(), 1, "`exact close` exits 1");
    let finding = "1 edit the app took was refused by the collection's writer";
    assert_eq!(said, [finding]);
    assert_eq!(relaunched(&data), Vec::<String>::new());
}

/// The counted writer, which holds every edit posted to it for the check to answer.
struct HoldsEdits {
    counting: Counting,
    held: Held,
}

type Held = Rc<std::cell::RefCell<Vec<CollectionWork<CollectionCapability>>>>;

impl Door for HoldsEdits {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        match work {
            Posted::Origin(work) if matches!(work.op, CollectionOp::Edit(_)) => {
                self.held.borrow_mut().push(work);
                Ok(())
            }
            work => Door::post(&self.counting, work),
        }
    }
    fn pumped(&self) {
        Door::pumped(&self.counting)
    }
    fn close(&self) -> Result<usize, exact_partition_writer::Refused> {
        Door::close(&self.counting)
    }
}

/// A shown add's refusal delivered twice: the first is counted, and the second, to the
/// capability the first spent, is refused by the engine before it takes anything and adds
/// nothing.
#[test]
fn a_refusal_to_a_spent_capability_adds_nothing() {
    let fixture = refusing();
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let held = Held::default();
    let holds = held.clone();
    let door = move |worker, count| HoldsEdits {
        counting: Counting(worker, count),
        held: holds,
    };
    let mut first = launched_at(fixture.path(), &path, door).unwrap();
    first.add("only");
    let work = held.borrow_mut().pop().expect("the edit is held");
    let CollectionOp::Edit(edit) = &work.op else {
        panic!("an edit");
    };
    let refused = || {
        let why = OriginRefusal::IdCollision;
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
            op: edit.op,
            why,
        }))
    };
    first.engine.hand(&work.capability, refused());
    assert_eq!(first.engine.refused, 1, "the refusal the engine took");
    first.engine.hand(&work.capability, refused());
    assert_eq!(
        first.engine.refused, 1,
        "the spent capability's adds nothing"
    );
    // The held post was answered here, not through the writer's reports.
    first.engine.outstanding = 0;
}

/// The authored test driver's and the replay's teardown, over a session whose writer refuses
/// a shown add as its end begins: the run passed, and the close fails it with one finding
/// that gives the count and says the way as `exact close` says it.
#[test]
fn a_run_whose_close_leaves_an_edit_unsaved_fails() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("s");
    let session = served_at(&app(), &dir, &path, scratch, WAIT);
    session.gate.hold();
    session.add("only");
    session.gate.arm(|c| c.refuse = true);
    let closed = crate::close(&dir).map_err(|r| r.message);
    let after = crate::after_close(Ok("passed"), closed);
    println!("teardown: {after:?}");
    let finding = "the session closed with 1 edit unsaved: 1 edit the app took was refused \
                   by the collection's writer";
    assert_eq!(after, Err(finding.into()));
    assert!(!dir.exists(), "the session ended");
}

/// An unnamed `set` on a key the collection does not hold: the app takes it and the screen
/// does not change. The door holds it until the end begins and then gives it to the writer,
/// which refuses it, `KeyMissing`. It is one edit the app took and did not save, and the
/// finding says so without saying the app showed it.
#[test]
fn a_set_on_a_missing_key_is_an_edit_the_app_took() {
    let fixture = edited(&[
        (
            "  action remove(k: string):\n",
            "  action touch:\n    write notes.set(\"missing\", title=draft)\n  action remove(k: string):\n",
        ),
        (
            "      button \"Add note\" press=add testId=\"add\"\n",
            "      button \"Add note\" press=add testId=\"add\"\n      button \"Touch\" press=touch testId=\"touch\"\n",
        ),
    ]);
    let (session, app, _, _) = copied_from(fixture.path(), WAIT);
    session.gate.hold();
    let before = session.screen();
    session.press("touch");
    assert_eq!(session.gate.holding(), 1, "the set is taken and posted");
    assert_eq!(
        session.screen(),
        before,
        "the set changed nothing on screen"
    );
    session.gate.arm(|c| c.pass = true);
    let closed = crate::cli::close(&close_request(&app));
    let said: Vec<_> = closed.findings.iter().map(|d| d.message.as_str()).collect();
    println!("missing key: {said:?}, {}", closed.result);
    assert_eq!(closed.result["unsaved"], 1, "{}", closed.result);
    let finding = "1 edit the app took was refused by the collection's writer";
    assert_eq!(said, [finding]);
}
