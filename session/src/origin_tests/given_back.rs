//! A post the writer gives back is answered at once with a refusal for its capability: the
//! add's named status fails and the next add commits. The seed is a post that is dropped
//! with no answer, as when the session dropped a post given back: the next add's edit is
//! never released, so it is not there after a relaunch.

use super::*;
use exact_partition_writer::Refused;

/// The counted writer, which gives back the first edit posted to it as a stopped writer
/// does, or, when `swallow`, takes it and never answers.
struct GivesBack {
    counting: Counting,
    gave: Cell<bool>,
    swallow: bool,
}

impl Door for GivesBack {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        let Posted::Origin(item) = &work else {
            unreachable!("an origin's work");
        };
        if !matches!(item.op, CollectionOp::Edit(_)) || self.gave.replace(true) {
            return Door::post(&self.counting, work);
        }
        match self.swallow {
            true => Ok(()),
            false => Err(Box::new(NotPosted {
                why: Refused::Ended,
                work,
            })),
        }
    }
    fn pumped(&self) {
        Door::pumped(&self.counting)
    }
}

/// The fixture with its add named and the add's failure shown.
fn named() -> tempfile::TempDir {
    let mut source = std::fs::read_to_string(app().join("app.contract")).unwrap();
    for (from, to) in [
        (
            "    write notes.add(Note(title=draft))\n",
            "    write added = notes.add(Note(title=draft))\n",
        ),
        (
            "      button \"Add note\" press=add testId=\"add\"\n",
            "      button \"Add note\" press=add testId=\"add\"\n      if failed(added)\n        text \"Add failed\"\n",
        ),
    ] {
        assert_eq!(source.matches(from).count(), 1, "{from:?}");
        source = source.replacen(from, to, 1);
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    std::fs::copy(app().join("app.json"), dir.path().join("app.json")).unwrap();
    dir
}

/// Whether the add's named status failed after the given-back add, and the titles the next
/// launch shows after a second add.
fn given_back(swallow: bool) -> (bool, Vec<String>) {
    let app = named();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let door = move |worker, count| GivesBack {
        counting: Counting(worker, count),
        gave: Cell::new(false),
        swallow,
    };
    let mut first = launched_at(app.path(), &path, door).unwrap();
    first.add("given back");
    first.settle();
    let screen = first.engine.screen().unwrap();
    let failed = screen.iter().any(|t| t == "Add failed");
    first.add("next");
    first.settle();
    // What the seed swallowed is never answered: the end need not wait for it.
    first.engine.outstanding = 0;
    drop(first);
    let second = launched_at(app.path(), &path, Counting).unwrap();
    let titles = second.window().into_iter().map(|(_, t)| t).collect();
    (failed, titles)
}

#[test]
fn a_post_given_back_fails_its_edit_and_the_next_add_commits() {
    assert_eq!(given_back(false), (true, vec!["next".to_owned()]));
}

/// The seed: the swallowed add never fails its named status, and the next add's edit is
/// never released behind it, so the next launch shows no note.
#[test]
fn a_post_dropped_with_no_answer_is_refused() {
    assert_eq!(given_back(true), (false, vec![]));
}

/// Two presses queued on add, drained by one synchronous question: the door gives back the
/// first edit, and delivering its refusal releases the second inside the same posting pass.
/// The pass posts it too, so an end right after the question commits it and the next
/// launch shows it. Nothing else wakes the session: no post is outstanding.
#[test]
fn a_refusal_that_releases_the_next_edit_is_posted_in_the_same_pass() {
    let app = named();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let door = move |worker, count| GivesBack {
        counting: Counting(worker, count),
        gave: Cell::new(false),
        swallow: false,
    };
    let mut first = launched_at(app.path(), &path, door).unwrap();
    first.typed("twice");
    let node = first.node("add");
    for _ in 0..2 {
        let press = Event::Press { node: node.clone() };
        assert_eq!(first.engine.post(press), Verdict::Queued);
    }
    let find = Question::Find {
        test_id: "draft".into(),
    };
    assert!(first.engine.sync(find).is_ok(), "one question drains both");
    drop(first);
    let second = launched_at(app.path(), &path, Counting).unwrap();
    let titles: Vec<String> = second.window().into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["twice"], "the second add committed");
}
