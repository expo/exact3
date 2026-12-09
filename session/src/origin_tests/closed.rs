//! What a close says it did not save, through the loop the product runs: a session begun as
//! the product begins one, served by `serve`, its writer behind a door the test can hold,
//! driven through its client. The end runs before the close is answered, once, within its
//! wait. A clean close answers `Closed` in the bytes it always had; one that leaves a shown
//! edit unsaved (unanswered, refused or given back during the end, or not confirmed)
//! answers `Unsaved` with the count. An edit refused before the close is counted only while
//! its rollback is owed: one a turn that stood showed rolled back is not. A relaunch on the
//! same directory shows what was saved, and the count says what was not. The seed makes the
//! session's one end call answer nothing and leave its wait to the engine's drop; sequence
//! A refuses it. Each check's door sets the end's wait to [`WAIT`]; one, through the built
//! `exact`, keeps the real one. The wait is timed by the door, on the session's thread:
//! from the end's first pump to the engine letting the door go, which the hand-offs between
//! client and session do not lengthen however loaded the machine is.

use super::*;
use crate::api::{Answer, Input, Op, Range, Until};
use crate::client::Client;
use exact_collection_api::origin::StoreWhy;
use exact_collection_door::{OriginRefusal, ReplaceRefusal};
use exact_partition_writer::Report;
use std::process::Command;
use std::sync::{Arc, Mutex, Weak};

mod dropped;
mod native;
mod owed;
mod refused;
mod store_close;
mod unconfirmed;
mod waiter;

/// The end's wait in these checks, in place of `origin`'s ten seconds.
const WAIT: Duration = Duration::from_millis(200);
/// The end's wait where a check races a client against it: long beside any hand-off
/// between threads.
const LONG: Duration = Duration::from_secs(2);
/// Set in a re-run of this binary: the engine's end returns nothing and leaves its wait to
/// the engine's drop, as a reply built before the end runs would.
pub(crate) const REPLY_FIRST: &str = "EXACT_TEST_CLOSE_REPLY_FIRST";
/// Set in a re-run of this binary: the end counts no served reply it dropped.
pub(crate) const UNCOUNTED: &str = "EXACT_TEST_CLOSE_UNCOUNTED";
/// Set in a re-run of this binary: the end counts no replace the writer refused during it.
pub(crate) const REFUSAL_UNCOUNTED: &str = "EXACT_TEST_CLOSE_REFUSAL_UNCOUNTED";
/// Set in a re-run of this binary: the end drops the store's refusal of its close.
pub(crate) const CLOSE_DROPPED: &str = "EXACT_TEST_CLOSE_DROPPED";

/// The count of the close's reply: 0 for `Closed`, `None` for any other answer.
fn unsaved(answer: &Answer) -> Option<u64> {
    match answer {
        Answer::Closed(_) => {
            let bytes = serde_json::to_string(answer).unwrap();
            assert_eq!(bytes, r#"{"closed":[]}"#, "main's bytes for a clean close");
            Some(0)
        }
        Answer::Unsaved { ended, .. } => Some(ended.unsaved as u64),
        _ => None,
    }
}

/// The door's hold: while `Some`, a post waits here instead of reaching the writer.
#[derive(Default)]
struct Gate {
    held: Mutex<Option<Vec<Posted<CollectionCapability>>>>,
    worker: Mutex<Weak<Worker<CollectionCapability>>>,
    closing: Mutex<Closing>,
    /// While set, a post is given back, as a writer that stopped gives it back.
    give_back: Mutex<bool>,
    /// The writer's answers, which the door joins with a refusal of its own.
    answers: Mutex<Option<mpsc::Sender<Report<CollectionCapability>>>>,
    /// The session's wake for the writer's answers.
    wake: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// The writer's close's answer, once the end asked it.
    closed: Mutex<Option<Result<usize, exact_partition_writer::Refused>>>,
}

/// What the door sees of a close. Once armed, the next pump is the end's first: nothing
/// else reaches the writer while the door holds.
#[derive(Default)]
struct Closing {
    armed: bool,
    /// Give the writer the oldest held post at the end's first pump.
    pass: bool,
    /// Refuse the oldest held post at the end's first pump, as the writer refuses one.
    refuse: bool,
    /// Answer the oldest held post at the end's first pump as a writer that cannot
    /// confirm its outcome.
    reconcile: bool,
    /// After the first pump's step, hold nothing more: later posts reach the writer.
    release: bool,
    /// After the first pump's step, give back every later post.
    give_back: bool,
    /// The end stops the writer without its close, as a drop does.
    stop: bool,
    /// The writer's close runs, and its store refuses it, as a disk that fails the
    /// close's write does.
    close_refuses: bool,
    /// The end's first pump.
    began: Option<Instant>,
    /// The end's pumps, its first included.
    pumps: usize,
    /// The engine let the door go: the end, and any wait after it, is over.
    dropped: Option<Instant>,
}

/// What the door saw of the end: how long it took, from its first pump until the engine let
/// the door go, and how many times it pumped the writer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Waited {
    wait: Duration,
    pumps: usize,
}

impl Gate {
    /// The close is about to be asked; `at_end` says what the end's first pump does.
    fn arm(&self, at_end: impl FnOnce(&mut Closing)) {
        let mut closing = self.closing.lock().unwrap();
        closing.armed = true;
        at_end(&mut closing);
    }

    /// What the door saw of the end: `None` if it never pumped.
    fn waited(&self) -> Option<Waited> {
        let closing = self.closing.lock().unwrap();
        let dropped = closing.dropped.expect("the engine let the door go");
        let pumps = closing.pumps;
        (closing.began).map(|began| Waited {
            wait: dropped - began,
            pumps,
        })
    }

    fn hold(&self) {
        *self.held.lock().unwrap() = Some(Vec::new());
    }

    fn holding(&self) -> usize {
        self.held.lock().unwrap().as_ref().map_or(0, Vec::len)
    }

    /// Hold nothing more: what was held, and every later post, reaches the writer while it
    /// runs.
    fn release_all(&self) {
        let held = self.held.lock().unwrap().take().unwrap_or_default();
        if let Some(worker) = self.worker.lock().unwrap().upgrade() {
            for work in held {
                Door::post(&*worker, work).expect("the writer takes what was held");
            }
        }
    }

    /// Give the writer the oldest held post; later posts are still held.
    fn pass_first(&self) {
        let work = self.held.lock().unwrap().as_mut().unwrap().remove(0);
        let worker = self
            .worker
            .lock()
            .unwrap()
            .upgrade()
            .expect("the writer runs");
        Door::post(&*worker, work).expect("the writer takes what was held");
    }

    /// Answer the oldest held edit or served replace: refused, as the writer answers one it
    /// refuses, or with `reconcile`, as a writer that cannot confirm an edit. A held read
    /// stays held.
    fn refuse_first(&self, reconcile: bool) {
        let work = {
            let mut held = self.held.lock().unwrap();
            let held = held.as_mut().unwrap();
            let edit = |w: &Posted<_>| matches!(w, Posted::Origin(w) if matches!(w.op, CollectionOp::Edit(_) | CollectionOp::Replace { .. }));
            let at = held.iter().position(edit).expect("an edit is held");
            held.remove(at)
        };
        let Posted::Origin(work) = work else {
            unreachable!("the session posts only an origin's work")
        };
        let reply = match work.op {
            CollectionOp::Edit(edit) => {
                let refused = EditReply::Refused {
                    op: edit.op,
                    why: OriginRefusal::IdCollision,
                };
                CollectionReply::Edited(match reconcile {
                    true => EditDelivery::Reconcile { op: edit.op },
                    false => EditDelivery::Answer(refused),
                })
            }
            _ => {
                let busy = OriginRefusal::Store(StoreWhy::RetryWhenAvailable);
                CollectionReply::Replaced(Err(ReplaceRefusal::Port(busy)))
            }
        };
        let answer = exact_partition_writer::Answer::Origin {
            capability: work.capability,
            reply,
        };
        let answers = self.answers.lock().unwrap();
        let answers = answers.as_ref().expect("the writer's answers");
        answers.send(Report::Answered(answer)).unwrap();
    }

    /// Refuse the oldest held edit while the session runs, as the writer refuses one, and
    /// wake the session for it: the session's next request is answered after the refusal
    /// is delivered.
    fn refuse_now(&self) {
        self.refuse_first(false);
        let wake = self.wake.lock().unwrap();
        wake.as_ref().expect("the session's wake")();
    }
}

/// The writer behind the gate.
struct Gated {
    worker: Arc<Worker<CollectionCapability>>,
    gate: Arc<Gate>,
    /// How long the session's end waits.
    wait: Duration,
}

impl Door for Gated {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        if *self.gate.give_back.lock().unwrap() {
            let why = exact_partition_writer::Refused::Ended;
            return Err(Box::new(NotPosted { why, work }));
        }
        if let Some(held) = self.gate.held.lock().unwrap().as_mut() {
            held.push(work);
            return Ok(());
        }
        Door::post(&*self.worker, work)
    }
    fn pumped(&self) {
        let first = {
            let mut closing = self.gate.closing.lock().unwrap();
            let first = std::mem::take(&mut closing.armed);
            if first {
                closing.began = Some(Instant::now());
            }
            closing.pumps += usize::from(closing.began.is_some());
            let Closing {
                pass,
                refuse,
                reconcile,
                release,
                give_back,
                ..
            } = *closing;
            first.then_some((pass, refuse, reconcile, release, give_back))
        };
        if let Some((pass, refuse, reconcile, release, give_back)) = first {
            if pass {
                self.gate.pass_first();
            }
            if refuse || reconcile {
                self.gate.refuse_first(reconcile);
            }
            if release {
                *self.gate.held.lock().unwrap() = None;
            }
            *self.gate.give_back.lock().unwrap() |= give_back;
        }
        self.worker.pumped()
    }
    fn close(&self) -> Result<usize, exact_partition_writer::Refused> {
        if self.gate.closing.lock().unwrap().stop {
            return Ok(0);
        }
        let closed = self.worker.close();
        let closed = match self.gate.closing.lock().unwrap().close_refuses {
            true => closed.and(Err(exact_partition_writer::Refused::Store(
                exact_store_api::Refusal::HostFailure(store_close::DISK_SAYS.into()),
            ))),
            false => closed,
        };
        *self.gate.closed.lock().unwrap() = Some(closed.clone());
        closed
    }
    fn answers(
        &self,
        answers: mpsc::Sender<Report<CollectionCapability>>,
        wake: Box<dyn Fn() + Send>,
    ) {
        *self.gate.answers.lock().unwrap() = Some(answers);
        *self.gate.wake.lock().unwrap() = Some(wake);
    }
    fn wait(&self) -> Duration {
        self.wait
    }
}

impl Drop for Gated {
    fn drop(&mut self) {
        self.gate.closing.lock().unwrap().dropped = Some(Instant::now());
    }
}

/// A session served over `data`, its writer behind the gate, opened and showing "Ready".
struct Served {
    client: Client,
    gate: Arc<Gate>,
    _scratch: tempfile::TempDir,
}

/// A session whose end waits [`WAIT`].
fn served(data: &Path) -> Served {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("s");
    served_at(&app(), &dir, data, scratch, WAIT)
}

/// [`served`] of the app at `app`, at the session directory `dir`, its end waiting `wait`.
fn served_at(
    app: &Path,
    dir: &Path,
    data: &Path,
    scratch: tempfile::TempDir,
    wait: Duration,
) -> Served {
    served_with(app, dir, data, scratch, wait, None)
}

/// [`served_at`], serving `verify` with `verifier`.
fn served_with(
    app: &Path,
    dir: &Path,
    data: &Path,
    scratch: tempfile::TempDir,
    wait: Duration,
    verifier: Option<crate::Verifier>,
) -> Served {
    let gate = Arc::new(Gate::default());
    let gated = gate.clone();
    let data = data.to_path_buf();
    let started = crate::begin(Some(app), dir, Hosts::default(), move |mut begun, ready| {
        begun.verifier = verifier;
        let app = begun.app.clone().expect("an app session");
        let door = move |worker| {
            let worker = Arc::new(worker);
            *gated.worker.lock().unwrap() = Arc::downgrade(&worker);
            Gated {
                worker,
                gate: gated,
                wait,
            }
        };
        super::super::origin::start_with(begun, ready, &app, Some(data), door)
    });
    assert!(matches!(started, Ok(crate::Started::New(_))));
    let client = Client::connect(dir).unwrap();
    let opened = client.call(Op::Open("/".into()));
    assert!(matches!(opened, Ok(Answer::Opened(_))), "{opened:?}");
    let ready = Op::Wait {
        until: Until::Shows {
            test_id: "ready".into(),
            text: "Ready".into(),
        },
        within_ms: BOUND.as_millis() as u64,
        host: None,
    };
    assert!(matches!(client.call(ready), Ok(Answer::Held(_))));
    Served {
        client,
        gate,
        _scratch: scratch,
    }
}

impl Served {
    /// Type `title` and press add, in one accepted run.
    fn add(&self, title: &str) {
        let typed = self.client.call(Op::Type {
            test_id: "draft".into(),
            text: title.into(),
        });
        assert!(typed.is_ok(), "{typed:?}");
        self.press("add");
    }

    /// Press `test_id`, in one accepted run.
    fn press(&self, test_id: &str) {
        let find = Op::Sync(Question::Find {
            test_id: test_id.into(),
        });
        let Ok(Answer::Answered(Answered::Node(Some(node)))) = self.client.call(find) else {
            panic!("find {test_id}");
        };
        let posted = self.client.call(Op::Post(Event::Press { node }));
        assert!(matches!(posted, Ok(Answer::Verdict(Verdict::Queued))));
        let ran = self.client.call(Op::Run);
        assert!(
            matches!(ran, Ok(Answer::Verdict(Verdict::Accepted))),
            "{ran:?}"
        );
    }

    /// How many of the writer's answers the turn record holds.
    fn delivered(&self) -> usize {
        let Ok(Answer::Record(turns)) = self.client.call(Op::Record(Range::Since(None))) else {
            panic!("the turn record");
        };
        let delivered = |t: &&crate::api::Recorded| matches!(t.input, Input::Deliver { .. });
        turns.iter().filter(delivered).count()
    }

    /// How many times the screen shows `text`: the draft's text is shown in its field too.
    fn shown(&self, text: &str) -> usize {
        self.screen().iter().filter(|t| *t == text).count()
    }

    /// The texts the screen shows.
    fn screen(&self) -> Vec<String> {
        let Ok(Answer::Screen(Ok(screen))) = self.client.call(Op::Screen) else {
            panic!("the screen");
        };
        screen
    }

    /// How many rows of the list show `text`: the draft's field is not among them.
    fn listed(&self, text: &str) -> usize {
        let find = Op::Sync(Question::Find {
            test_id: "notes".into(),
        });
        let Ok(Answer::Answered(Answered::Node(Some(node)))) = self.client.call(find) else {
            panic!("find the list");
        };
        let texts = self.client.call(Op::Sync(Question::Text { node }));
        let Ok(Answer::Answered(Answered::Texts(texts))) = texts else {
            panic!("the list's texts: {texts:?}");
        };
        texts.iter().filter(|t| *t == text).count()
    }

    /// Hold the door, add "first" and "second", and pass the first as the end of the close
    /// that follows begins: sequence A up to its close.
    fn sequence_a(&self) {
        self.gate.hold();
        self.add("first");
        self.add("second");
        let shown = (self.shown("first"), self.shown("second"));
        let held = self.gate.holding();
        assert_eq!((held, shown), (1, (1, 2)), "the rows, and the draft");
        self.gate.arm(|c| c.pass = true);
    }

    /// Close; the reply's count, how long the close took, and what the door saw of its end.
    fn close(&self) -> (Option<u64>, Duration, Option<Waited>) {
        self.gate.arm(|_| {});
        let began = Instant::now();
        let closed = self.client.call(Op::Close);
        let took = began.elapsed();
        let Ok(answer) = closed else {
            panic!("the close answered {closed:?}");
        };
        let closed = matches!(answer, Answer::Closed(_) | Answer::Unsaved { .. });
        assert!(closed, "{answer:?}");
        (unsaved(&answer), took, self.gate.waited())
    }
}

/// The titles a relaunch on `data` shows.
fn relaunched(data: &Path) -> Vec<String> {
    let second = launched(data, Counting).unwrap();
    second.window().into_iter().map(|(_, t)| t).collect()
}

/// Sequence A: two adds admitted and shown while the first edit waits at the door. The close
/// begins; as its wait begins the first reaches the writer and commits, which posts the
/// second, and the door holds that past the end. One edit is unsaved: the second.
fn sequence_a() -> (Option<u64>, Duration, Option<Waited>, Vec<String>) {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let session = served(&path);
    session.sequence_a();
    let (count, took, waited) = session.close();
    (count, took, waited, relaunched(&path))
}

/// One wait, whole, not two: the close, timed from before it was sent, took the wait and
/// less than the real one; the end pumped the writer `pumps` times, once for each answer it
/// delivered and once for the wait that ran out, where a second wait pumps again.
fn waited_once(took: Duration, waited: Option<Waited>, pumps: usize) {
    let waited = waited.expect("the end waited");
    assert!(took >= WAIT, "the whole wait: {took:?}");
    assert!(
        took < super::super::origin::END,
        "the check's wait: {took:?}"
    );
    assert_eq!(waited.pumps, pumps, "one wait, not two: {waited:?}");
}

#[test]
fn sequence_a_counts_the_second_edit_unsaved() {
    let (count, took, waited, rows) = sequence_a();
    println!("sequence A: unsaved {count:?}, close took {took:?}, end waited {waited:?}, relaunch shows {rows:?}");
    assert_eq!(count, Some(1), "the close counts the second edit unsaved");
    waited_once(took, waited, 2);
    assert_eq!(rows, ["first"], "the first is saved and the second is not");
}

/// The close's reply carries the checkpoint of the record's last turn: the end delivers the
/// first edit's commit to the engine without recording a turn, so it is the one the close
/// found.
#[test]
fn the_close_carries_the_records_last_checkpoint() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let session = served(&path);
    session.sequence_a();
    let found = session.client.checkpoint();
    session.gate.arm(|_| {});
    let closed = session.client.call(Op::Close);
    assert!(matches!(closed, Ok(Answer::Unsaved { .. })), "{closed:?}");
    let after = session.client.checkpoint();
    println!("checkpoint: found {found}, after the end {after}");
    assert_eq!(after, found, "the end records no turn");
}

/// Two adds while the door holds the first edit through the whole end: the second was
/// admitted and never posted, and both are unsaved.
#[test]
fn an_edit_admitted_and_never_posted_is_counted() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let session = served(&path);
    session.gate.hold();
    session.add("first");
    session.add("second");
    assert_eq!(
        session.gate.holding(),
        1,
        "the second waits behind the first"
    );
    let (count, took, waited) = session.close();
    println!("both held: unsaved {count:?}, close took {took:?}, end waited {waited:?}");
    assert_eq!(count, Some(2));
    waited_once(took, waited, 1);
    assert_eq!(relaunched(&path), Vec::<String>::new());
}

/// Sequence B: one add, shown, its edit posted and unanswered through the end.
#[test]
fn sequence_b_counts_the_unanswered_edit() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let session = served(&path);
    session.gate.hold();
    session.add("only");
    let shown = session.shown("only");
    assert_eq!(
        (session.gate.holding(), shown),
        (1, 2),
        "the row, and the draft"
    );
    let (count, took, waited) = session.close();
    println!("sequence B: unsaved {count:?}, close took {took:?}, end waited {waited:?}");
    assert_eq!(count, Some(1));
    waited_once(took, waited, 1);
    assert_eq!(relaunched(&path), Vec::<String>::new());
}

/// Hold the door and add `titles`, each shown; the end's first pump does `at_end`. The
/// close's count, and the titles a relaunch shows.
fn closed_after(titles: &[&str], at_end: impl FnOnce(&mut Closing)) -> (Option<u64>, Vec<String>) {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let session = served(&path);
    session.gate.hold();
    for title in titles {
        session.add(title);
        assert_eq!(session.listed(title), 1, "{title}'s row is shown");
    }
    session.gate.arm(at_end);
    let (count, took, waited) = session.close();
    println!("{titles:?}: unsaved {count:?}, close took {took:?}, end waited {waited:?}");
    (count, relaunched(&path))
}

/// The writer refuses the first of two shown adds as the end begins, which releases the
/// second, and the writer commits it: the refused one is counted, the second is saved.
#[test]
fn a_refusal_during_the_end_is_counted_beside_a_commit_it_released() {
    let (count, rows) = closed_after(&["first", "second"], |c| {
        c.refuse = true;
        c.release = true;
    });
    assert_eq!(count, Some(1), "the refused first is unsaved");
    assert_eq!(rows, ["second"]);
}

/// The writer refuses the first of two shown adds as the end begins; the second is posted
/// and held past the end: both are counted.
#[test]
fn a_refusal_during_the_end_and_an_unanswered_edit_count_two() {
    let (count, rows) = closed_after(&["first", "second"], |c| c.refuse = true);
    assert_eq!(
        count,
        Some(2),
        "the refused first and the unanswered second"
    );
    assert_eq!(rows, Vec::<String>::new());
}

/// The first of two shown adds commits as the end begins; the door gives the second's post
/// back, which refuses it: it is counted.
#[test]
fn a_post_given_back_during_the_end_is_counted() {
    let (count, rows) = closed_after(&["first", "second"], |c| {
        c.pass = true;
        c.give_back = true;
    });
    assert_eq!(count, Some(1), "the second, given back");
    assert_eq!(rows, ["first"]);
}

/// An add refused before the close began was shown rolled back: the close counts none.
#[test]
fn an_edit_refused_before_the_close_is_not_counted() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let session = served(&path);
    *session.gate.give_back.lock().unwrap() = true;
    session.add("gone");
    assert_eq!(session.listed("gone"), 0, "the row rolled back");
    *session.gate.give_back.lock().unwrap() = false;
    let (count, _, waited) = session.close();
    assert_eq!(count, Some(0));
    assert_eq!(waited, None, "the end did not wait");
    assert_eq!(relaunched(&path), Vec::<String>::new());
}

/// One shown add, refused by the writer as the end begins, closed through the session's
/// own `close` entry: its verdict fails, and the finding says the writer refused it.
#[test]
fn close_after_a_refusal_during_the_end_fails_with_the_finding() {
    let (session, app, _, data) = copied(WAIT);
    session.gate.hold();
    session.add("only");
    session.gate.arm(|c| c.refuse = true);
    let closed = crate::cli::close(&close_request(&app));
    let verdict = exact_op::Verdict::of(&closed.findings, false);
    let said: Vec<_> = closed.findings.iter().map(|d| d.message.as_str()).collect();
    println!(
        "refused during the end: {verdict:?}, {said:?}, {}",
        closed.result
    );
    assert_eq!(closed.result["unsaved"], 1, "{}", closed.result);
    assert_eq!(verdict, exact_op::Verdict::Findings);
    let finding = "1 edit the app took was refused by the collection's writer";
    assert_eq!(said, [finding]);
    assert_eq!(relaunched(&data), Vec::<String>::new());
}

/// One shown add the writer answers as it cannot confirm, as the end begins: the close
/// says it may be saved, having waited only for that answer: the end pumped once, where
/// waiting out its wait pumps again.
#[test]
fn close_after_an_unconfirmed_edit_says_it_may_be_saved() {
    let (session, app, _, _) = copied(WAIT);
    session.gate.hold();
    session.add("only");
    session.gate.arm(|c| c.reconcile = true);
    let closed = crate::cli::close(&close_request(&app));
    let said: Vec<_> = closed.findings.iter().map(|d| d.message.as_str()).collect();
    println!("unconfirmed: {said:?}, {}", closed.result);
    assert_eq!(closed.result["unsaved"], 1, "{}", closed.result);
    let finding = "1 edit the app took may or may not be saved: the writer could not confirm";
    assert_eq!(said, [finding]);
    let waited = session.gate.waited().expect("the end pumped");
    assert_eq!(
        waited.pumps, 1,
        "the end did not wait out its wait: {waited:?}"
    );
}

/// Each way an edit went unsaved has its own sentence, singular and plural.
#[test]
fn each_way_an_edit_went_unsaved_has_its_sentence() {
    let said = |unsaved, refused, unconfirmed, within_ms| {
        let left = crate::api::Ended {
            unsaved,
            refused,
            unconfirmed,
            within_ms,
            ..Default::default()
        };
        let findings = crate::cli::not_saved(&left).into_iter();
        findings.map(|d| d.message).collect::<Vec<_>>()
    };
    let refused = "refused by the collection's writer";
    assert_eq!(said(0, 0, 0, 0), Vec::<String>::new());
    assert_eq!(
        said(1, 1, 0, 3),
        [format!("1 edit the app took was {refused}")]
    );
    assert_eq!(
        said(3, 2, 0, 10_000),
        [
            format!("2 edits the app took were {refused}"),
            "1 edit the app took had no answer from the collection's writer within 10 s".into()
        ]
    );
    assert_eq!(
        said(2, 0, 2, 4),
        ["2 edits the app took may or may not be saved: the writer could not confirm"]
    );
    assert_eq!(
        said(2, 0, 0, 200),
        ["2 edits the app took had no answer from the collection's writer within 200 ms"]
    );
}

/// A client that connects while the end waits reads the session's own `Closed` refusal at
/// once, as a closed session refuses it, not after the end. Its request may meet a
/// connection already closed; the refusal written before that is still read. On the
/// refusal the door holds nothing more: the end, waiting for the held edit, has its commit
/// before its wait runs out only if the refusal came first.
#[test]
fn a_request_during_the_end_is_refused_at_once() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("s");
    let session = served_at(&app(), &dir, &path, scratch, LONG);
    session.gate.hold();
    session.add("only");
    let gate = session.gate.clone();
    let closing = std::thread::spawn(move || session.close());
    let began = Instant::now();
    while gate.closing.lock().unwrap().began.is_none() {
        assert!(began.elapsed() < BOUND, "the end begins");
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut stream = UnixStream::connect(crate::socket(&dir)).expect("the socket accepts");
    stream.set_read_timeout(Some(BOUND)).unwrap();
    let request = api::Request {
        seq: 1,
        op: Op::Url,
    };
    let _ = api::send(&mut stream, &request);
    let reply: Option<api::Reply> = api::receive(&mut std::io::BufReader::new(stream)).unwrap();
    gate.release_all();
    let (count, took, waited) = closing.join().unwrap();
    println!(
        "during the end: {reply:?}; unsaved {count:?}, close took {took:?}, end waited {waited:?}"
    );
    let refused = reply.expect("the session's reply").result.map(drop);
    let refused = refused.map_err(|r| (r.code, r.message));
    assert_eq!(refused, Err((api::Code::Closed, crate::CLOSED.into())));
    assert_eq!(count, Some(0), "refused before the end's wait ran out");
    let waited = waited.expect("the end waited").wait;
    assert!(
        waited < LONG,
        "the end did not wait out its wait: {waited:?}"
    );
    assert_eq!(relaunched(&path), ["only"]);
}

/// The add commits before the close, and the window read its commit demands is held through
/// the end. The read is not an edit: the count is 0 and the close answers `Closed`. A limit:
/// the end still waits for the read's answer, its whole wait when none comes.
#[test]
fn a_close_after_a_commit_with_its_read_held_counts_none() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let session = served(&path);
    session.gate.hold();
    session.add("saved");
    session.gate.pass_first();
    let began = Instant::now();
    while session.gate.holding() == 0 {
        assert!(began.elapsed() < BOUND, "the commit's read is posted");
        std::thread::sleep(Duration::from_millis(1));
    }
    let (count, took, waited) = session.close();
    println!("read held: unsaved {count:?}, close took {took:?}, end waited {waited:?}");
    assert_eq!(count, Some(0));
    waited_once(took, waited, 1);
    assert_eq!(relaunched(&path), ["saved"]);
}

/// Every edit answered before the close: none unsaved, and the end does not wait: it never
/// pumps the writer.
#[test]
fn a_close_with_every_edit_answered_counts_none_at_once() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let session = served(&path);
    let before = session.delivered();
    session.add("saved");
    // The edit's commit and the read it demands are answered.
    let began = Instant::now();
    while session.delivered() < before + 2 {
        assert!(began.elapsed() < BOUND, "the writer answered the add");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (count, took, waited) = session.close();
    println!("answered: unsaved {count:?}, close took {took:?}, end waited {waited:?}");
    assert_eq!(count, Some(0));
    assert_eq!(waited, None, "the end did not wait");
    assert_eq!(relaunched(&path), ["saved"]);
}

/// The seed: `serve` builds the reply before the engine's end runs. Sequence A, re-run with
/// it, fails on its count.
#[test]
fn a_reply_built_before_the_end_is_refused() {
    let name = "origin_tests::closed::sequence_a_counts_the_second_edit_unsaved";
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(REPLY_FIRST, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{said}");
    assert!(said.contains("1 failed"), "{said}");
    assert!(
        said.contains("the close counts the second edit unsaved"),
        "{said}"
    );
}

/// The built `exact`, linked under a name no later Cargo link removes; built here unless the
/// gate built it (`EXACT_SESSION_TEST_PREBUILT`).
fn built_exact() -> PathBuf {
    if std::env::var_os("EXACT_SESSION_TEST_PREBUILT").is_none() {
        let built = Command::new(env!("CARGO"))
            .args(["build", "--quiet", "-p", "exact-cli", "--bins"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .status()
            .expect("cargo runs");
        assert!(built.success(), "`cargo build -p exact-cli --bins` failed");
    }
    let deps = std::env::current_exe().unwrap();
    let dir = deps.parent().unwrap();
    let profile =
        if dir.ends_with("out") && dir.ancestors().nth(3).is_some_and(|p| p.ends_with("build")) {
            dir.ancestors().nth(4).unwrap()
        } else {
            dir.parent().unwrap()
        };
    let linked = profile.join(format!("closed-cli-{}", std::process::id()));
    let _ = std::fs::remove_file(&linked);
    std::fs::hard_link(profile.join("exact"), &linked).expect("the built exact");
    linked
}

/// `exact <words> --json` in `app`, as a person runs it: its exit status, and its envelope.
fn exact_json(exact: &Path, app: &Path, words: &[&str]) -> (Option<i32>, serde_json::Value) {
    let output = Command::new(exact)
        .args(words)
        .arg("--json")
        .current_dir(app)
        .output()
        .unwrap();
    let envelope = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        let said = String::from_utf8_lossy(&output.stdout);
        panic!("`exact {words:?}` printed no envelope: {e}: {said}")
    });
    (output.status.code(), envelope)
}

/// Whether a refused close's result keeps the refused schema `exact ops` lists for the
/// close: only the properties it names, each it requires, and `unsaved` a count.
fn refused_schema_kept(exact: &Path, app: &Path, envelope: &serde_json::Value) {
    let (_, rows) = exact_json(exact, app, &["ops"]);
    let rows = rows["result"]["operations"].as_array().unwrap();
    let row = rows.iter().find(|r| r["verb"] == "close").unwrap();
    let results = row["output_schema"]["properties"]["result"]["anyOf"].clone();
    let refused = results.as_array().unwrap().last().unwrap().clone();
    assert_eq!(refused["required"], serde_json::json!(["checkpoint"]));
    assert_eq!(refused["properties"]["unsaved"]["type"], "integer");
    let named = refused["properties"].as_object().unwrap();
    let result = envelope["result"].as_object().unwrap();
    let unnamed: Vec<_> = result.keys().filter(|k| !named.contains_key(*k)).collect();
    assert!(unnamed.is_empty(), "the schema names none of {unnamed:?}");
    assert!(result.contains_key("checkpoint"), "{envelope}");
    assert!(result["unsaved"].is_u64(), "{envelope}");
}

/// A copy of the app served from its own directory, as `exact open` serves it, its end
/// waiting `wait`: the session, and the app's directory, its session's and its data's.
fn copied(wait: Duration) -> (Served, PathBuf, PathBuf, PathBuf) {
    copied_from(&super::app(), wait)
}

/// [`copied`], of the app at `from`.
fn copied_from(from: &Path, wait: Duration) -> (Served, PathBuf, PathBuf, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let app = root.join("app");
    crate::copy_app(from, &app).unwrap();
    let dir = crate::default_dir(&app).unwrap();
    let data = root.join("data");
    std::fs::create_dir(&data).unwrap();
    (served_at(&app, &dir, &data, scratch, wait), app, dir, data)
}

/// `exact close`, as the command line hands it to the session's entry from `app`.
fn close_request(app: &Path) -> exact_op::Request {
    exact_op::Request {
        verb: "close",
        host: None,
        target: None,
        flags: Default::default(),
        args: Default::default(),
        argv: vec!["exact".into(), "close".into()],
        cwd: app.to_path_buf(),
    }
}

/// Sequence A, closed through the session's own `close` entry from the app's directory:
/// its verdict fails, and its finding says one edit was not saved within the wait the
/// session used. A second close finds no session, as any close of an ended session does.
#[test]
fn close_after_sequence_a_fails_with_the_finding() {
    let (session, app, dir, data) = copied(WAIT);
    session.sequence_a();
    let closed = crate::cli::close(&close_request(&app));
    let again = crate::cli::close(&close_request(&app));
    let verdict = exact_op::Verdict::of(&closed.findings, false);
    assert_eq!(
        verdict,
        exact_op::Verdict::Findings,
        "{:?}",
        closed.findings
    );
    let result = closed.result.as_object().unwrap();
    let mut keys: Vec<_> = result.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["checkpoint", "closed", "session", "unsaved"],
        "{result:?}"
    );
    assert_eq!(result["unsaved"], 1, "{result:?}");
    assert_eq!(result["session"], "closed", "{result:?}");
    let said: Vec<_> = closed.findings.iter().map(|d| d.message.as_str()).collect();
    let finding = "1 edit the app took had no answer from the collection's writer within \
                   200 ms";
    assert_eq!(said, [finding]);
    assert!(!dir.exists(), "the session ended");
    assert_eq!(relaunched(&data), ["first"]);
    let refused: Vec<_> = again.findings.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(refused, ["session.not-running"], "{:?}", again.findings);
}

/// Sequence A, closed by the built `exact` from the app's directory, the end waiting the
/// real ten seconds: its verdict fails, and its finding says one edit was not saved and
/// why. A second close finds no session, as any close of an ended session does.
#[test]
#[ignore = "waits the real ten seconds; runs hourly"]
fn exact_close_after_sequence_a_fails_with_the_finding() {
    let exact = built_exact();
    let (session, app, dir, data) = copied(super::super::origin::END);
    session.sequence_a();
    let began = Instant::now();
    let (exit, envelope) = exact_json(&exact, &app, &["close"]);
    let took = began.elapsed();
    let (again, second) = exact_json(&exact, &app, &["close"]);
    refused_schema_kept(&exact, &app, &envelope);
    let _ = std::fs::remove_file(&exact);
    println!("{envelope:#}\nthe close took {took:?}");
    assert_eq!(exit, Some(1), "the close's verdict fails: {envelope}");
    assert!(
        took >= super::super::origin::END,
        "the whole wait: {took:?}"
    );
    assert_eq!(envelope["verdict"], "findings", "{envelope}");
    assert_eq!(envelope["result"]["unsaved"], 1, "{envelope}");
    assert_eq!(envelope["result"]["session"], "closed", "{envelope}");
    let finding = "1 edit the app took had no answer from the collection's writer within \
                   10 s";
    assert_eq!(envelope["findings"][0]["message"], finding, "{envelope:#}");
    assert_eq!(envelope["findings"].as_array().map(Vec::len), Some(1));
    assert!(!dir.exists(), "the session ended");
    assert_eq!(relaunched(&data), ["first"]);
    assert_ne!(again, Some(0), "{second}");
    assert_eq!(
        second["findings"][0]["id"], "session.not-running",
        "{second}"
    );
}

/// A plain app's close answers as it did before a close could count: no hosts, a count of
/// 0, at once, having waited for nothing.
#[test]
fn a_plain_apps_close_counts_none_at_once() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("s");
    let hello = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
    let started = crate::start(&dir, move || crate::core_engine(&hello));
    assert!(matches!(started, Ok(crate::Started::New(_))));
    let client = Client::connect(&dir).unwrap();
    assert!(matches!(client.call(Op::Url), Ok(Answer::Url(_))));
    let began = Instant::now();
    let closed = client.call(Op::Close);
    let took = began.elapsed();
    println!("plain: {closed:?} in {took:?}");
    let Ok(answer) = closed else {
        panic!("{closed:?}");
    };
    let bytes = serde_json::to_string(&answer).unwrap();
    assert_eq!(bytes, r#"{"closed":[]}"#, "main's bytes");
    assert!(took < Duration::from_secs(1), "{took:?}");
}

/// A close sent while an origin session's start is under way, to a start that then fails,
/// is answered as the transport's end: the session never served.
#[test]
fn a_close_during_a_start_that_never_finished_is_refused_as_closed() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().canonicalize().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    // Canonical before the start makes it: the socket's name is a digest of the path.
    let dir = scratch.path().canonicalize().unwrap().join("s");
    let (go, wait) = mpsc::channel::<()>();
    let starting = {
        let dir = dir.clone();
        std::thread::spawn(move || {
            crate::begin(Some(&app()), &dir, Hosts::default(), move |begun, ready| {
                let app = begun.app.clone().expect("an app session");
                let door = move |worker: Worker<CollectionCapability>| -> Gated {
                    let _ = wait.recv();
                    drop(worker);
                    panic!("the start is abandoned at its last step");
                };
                super::super::origin::start_with(begun, ready, &app, Some(path), door)
            })
        })
    };
    let socket = crate::socket(&dir);
    let began = Instant::now();
    let stream = loop {
        if let Ok(stream) = UnixStream::connect(&socket) {
            break stream;
        }
        assert!(began.elapsed() < BOUND, "the start binds its socket");
        std::thread::sleep(Duration::from_millis(10));
    };
    let closing = std::thread::spawn(move || {
        let client = Client::over(stream).unwrap();
        client.call(Op::Close).map_err(|r| r.code)
    });
    std::thread::sleep(Duration::from_millis(200));
    go.send(()).unwrap();
    let started = starting.join().unwrap();
    assert_eq!(started.err().as_deref(), Some("the engine panicked"));
    assert_eq!(closing.join().unwrap().err(), Some(api::Code::Closed));
}
