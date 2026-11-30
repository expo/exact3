//! A hostless session: the origin engine on the test's thread and the partition's writer on
//! its worker, with one pump between them. The pump takes the door's work and posts it;
//! on a wake it takes every answer the reply closure queued and delivers each on the
//! engine's thread, then presents. It waits for a wake on a condition variable with a
//! bound, never by sleeping.

use crate::tests::*;
use crate::worker::{Report, Start, Worker};
use crate::*;
use exact_collection_door::CollectionKind::{self, Edit, Open, Read};
use exact_collection_door::Collections;
use exact_engine_api::{Engine, Verdict};
use exact_engine_interim::Links;
use exact_engine_origin::{Collecting, CollectionCapability, Origin};
use exact_runner::runner::Draws;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// How long a test waits for an event before it fails: a bound that only ends a test
/// that would otherwise hang, long enough for a loaded machine's slowest launch.
pub const BOUND: Duration = Duration::from_secs(120);

/// The owner's wake: a count of wakes, and a condition variable the pump waits on.
#[derive(Default)]
pub struct Signal {
    wakes: Mutex<u64>,
    changed: Condvar,
}

impl Signal {
    pub fn wake(&self) {
        *self.wakes.lock().unwrap() += 1;
        self.changed.notify_all();
    }

    pub fn wakes(&self) -> u64 {
        *self.wakes.lock().unwrap()
    }

    /// Wait until the count passes `seen`, or `bound` passes; the count either way.
    pub fn after(&self, seen: u64, bound: Duration) -> u64 {
        let wakes = self.wakes.lock().unwrap();
        let (wakes, _) = (self.changed)
            .wait_timeout_while(wakes, bound, |wakes| *wakes == seen)
            .unwrap();
        *wakes
    }
}

/// What the owner counted: wakes, posts the worker took, answers pumped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pumped {
    pub wakes: u64,
    pub posts: u64,
    pub answers: u64,
}

/// One launch of the session: a worker over the directory, then an engine at its epoch.
pub struct Session {
    pub engine: Collecting,
    pub worker: Worker<CollectionCapability>,
    reports: Receiver<Report<CollectionCapability>>,
    pub signal: Arc<Signal>,
    seen: u64,
    outstanding: usize,
    pub pumped: Pumped,
}

/// The worker's launch over `dir` at `path`.
pub fn start<B: Backing>(
    dir: &Dir<B>,
    path: &Path,
    bytes: &[u8],
) -> Start<impl FnOnce() -> Dir<B> + Send + 'static> {
    Start {
        directory: dir.fresh(),
        path: path.to_owned(),
        schema: descriptor(bytes),
        app_id: APP.into(),
        name: NAME.into(),
    }
}

impl Session {
    /// Start a worker, wait for its launch, then open a Notes engine at its epoch.
    pub fn new<B: Backing>(dir: &Dir<B>, path: &Path, bytes: &[u8], draws: Draws) -> Self {
        let (send, reports) = mpsc::channel();
        let signal = Arc::new(Signal::default());
        let waker = signal.clone();
        let reply = move |report| send.send(report).unwrap();
        let worker = Worker::start(start(dir, path, bytes), reply, move || waker.wake());
        let worker = worker.unwrap();
        let seen = signal.after(0, BOUND);
        assert_eq!(seen, 1, "the worker reports its launch within {BOUND:?}");
        worker.pumped();
        let epoch = match reports.try_recv() {
            Ok(Report::Launched(Ok(epoch))) => epoch,
            other => panic!("the first report is the launch: {other:?}"),
        };
        let origin = Origin {
            app_id: APP.into(),
            epoch,
            draws,
        };
        let engine =
            Collecting::new(bytes, 7, Box::new(Fixed), VIEWPORT, Links::ALL, origin).unwrap();
        let mut session = Self {
            engine,
            worker,
            reports,
            signal,
            seen,
            outstanding: 0,
            pumped: Pumped {
                wakes: 1,
                ..Pumped::default()
            },
        };
        session.engine.open("/").unwrap();
        present(&mut session.engine);
        session
    }

    /// Post the door's released work; until nothing is outstanding, wait for a wake, pump
    /// and post what the delivered answers released. Every verdict with the kind of work
    /// it answered, in delivery order.
    pub fn serve(&mut self) -> Vec<(CollectionKind, Verdict)> {
        let mut verdicts = Vec::new();
        loop {
            for work in self.engine.take_collection_work() {
                self.worker.post(Posted::Origin(work)).unwrap();
                self.pumped.posts += 1;
                self.outstanding += 1;
            }
            if self.outstanding == 0 {
                return verdicts;
            }
            let wakes = self.signal.after(self.seen, BOUND);
            assert!(wakes > self.seen, "no wake within {BOUND:?}");
            self.seen = wakes;
            self.pumped.wakes += 1;
            verdicts.extend(self.pump());
        }
    }

    /// The one pump: take every queued answer and deliver each, then present.
    pub fn pump(&mut self) -> Vec<(CollectionKind, Verdict)> {
        self.worker.pumped();
        let mut verdicts = Vec::new();
        while let Ok(report) = self.reports.try_recv() {
            let Report::Answered(Answer::Origin { capability, reply }) = report else {
                panic!("a second launch report: {report:?}");
            };
            self.pumped.answers += 1;
            self.outstanding -= 1;
            let kind = reply.kind();
            verdicts.push((kind, self.engine.deliver_collection(&capability, reply)));
        }
        present(&mut self.engine);
        verdicts
    }
}

/// Notes through the worker: two adds, a title saved over one, the other removed and then
/// eight adds queued at one point, a relaunch of engine and worker after each step. The
/// window equals the independent model in place and after each relaunch, and the head's
/// seq counts the committed edits.
fn relaunches_through_the_worker<B: Backing>() {
    let (_root, path) = directory();
    let dir = Dir::<B>::default();
    let bytes = envelope(NOTES);
    let next = Rc::new(Cell::new(1));
    let launch = || {
        let mut session = Session::new(&dir, &path, &bytes, counting(next.clone()));
        let opened = [(Open, Verdict::Accepted), (Read, Verdict::Accepted)];
        assert_eq!(session.serve(), opened);
        session
    };
    let check = |session: &Session, model: &BTreeMap<String, String>, edits, when: &str| {
        assert_eq!(window(&session.engine), ordered(model), "{when}");
        let seq = session.engine.head().map(|head| head.seq);
        assert_eq!(seq, Some(edits), "{when}: the head");
    };
    let mut model = BTreeMap::new();
    let mut edits = 0;
    let mut session = launch();
    check(&session, &model, 0, "a new directory");
    let eight: Vec<_> = (1..=8).map(|n| format!("queued {n}")).collect();
    let steps: [&[(Option<&str>, &str)]; 5] = [
        &[(Some("alpha"), "add")],
        &[(Some("beta"), "add")],
        &[(Some("alpha two"), "save-alpha")],
        &[(None, "remove-beta")],
        &eight
            .iter()
            .map(|title| (Some(title.as_str()), "add"))
            .collect::<Vec<_>>(),
    ];
    for presses in steps {
        for &(typed, pressed) in presses {
            if let Some(typed) = typed {
                type_draft(&mut session.engine, typed);
            }
            assert_eq!(press(&mut session.engine, pressed), Verdict::Accepted);
            match (pressed, typed) {
                ("add", Some(title)) => {
                    let key = drawn(next.get() - 1);
                    model.insert(key, title.to_owned());
                }
                ("save-alpha", Some(title)) => {
                    model.insert(drawn(1), title.to_owned());
                }
                ("remove-beta", None) => {
                    model.remove(&drawn(2));
                }
                other => panic!("an unplanned press {other:?}"),
            }
        }
        // Every edit is accepted; a read a newer demand superseded before its answer was
        // pumped is cancelled, which commits and fails nothing.
        let verdicts = session.serve();
        let held = |&(kind, verdict): &(CollectionKind, Verdict)| match kind {
            Read => matches!(verdict, Verdict::Accepted | Verdict::Cancelled),
            _ => verdict == Verdict::Accepted,
        };
        let edited = verdicts.iter().filter(|(kind, _)| *kind == Edit).count();
        assert!(verdicts.iter().all(held), "{verdicts:?}");
        assert_eq!(edited, presses.len(), "{verdicts:?}");
        edits += presses.len() as u64;
        let pressed = presses[0].1;
        check(
            &session,
            &model,
            edits,
            &format!("in place after {pressed}"),
        );
        drop(session);
        session = launch();
        check(
            &session,
            &model,
            edits,
            &format!("relaunched after {pressed}"),
        );
    }
}

#[test]
fn notes_origin_session_relaunches_through_the_worker() {
    relaunches_through_the_worker::<Lite>();
    relaunches_through_the_worker::<Native>();
}
