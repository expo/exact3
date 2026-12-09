use super::*;
use exact_core_engine::{Capability, CoreEngine, HostInputs};
use std::path::{Path, PathBuf};

const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};

struct Mono;
impl StyledPlatform for Mono {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        use exact_kernel::{
            AxisOffer, FromStyleRows as _, TextMeasureRequest, TextMeasurer, TextRun, TextStyle,
        };
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => AxisOffer::Definite(w),
            exact_scene::text::AxisOffer::MinContent => AxisOffer::MinContent,
            exact_scene::text::AxisOffer::MaxContent => AxisOffer::MaxContent,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs[0].style.font_size;
        let runs = [TextRun::new(
            &text,
            TextStyle {
                font_size: size,
                ..TextStyle::from_style(&Default::default())
            },
        )];
        let m = exact_kernel::MonospaceMeasurer::default().measure(&TextMeasureRequest {
            runs: &runs,
            paragraph: exact_kernel::text::Paragraph::from_style(&Default::default()),
            width,
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        });
        Metrics::new(m.width, m.height, m.first_baseline.unwrap_or(0.))
    }
}

fn core_from_path(path: &Path, session: u64) -> CoreEngine {
    let plan = contract::compile_path(path).unwrap();
    CoreEngine::new(
        plan,
        session,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(Mono),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap()
}

struct Presenter {
    worker: Worker<CoreEngine>,
    held: Published<Capability>,
    posts: VecDeque<Sequence>,
}
impl Presenter {
    fn collect(&mut self) {
        let p = self.worker.drain();
        if !matches!(p.revision, Ok(None)) {
            assert!(!matches!(self.held.revision, Ok(Some(_))));
            self.held.revision = p.revision;
        }
        self.held.work.extend(p.work);
        self.held.cancelled.extend(p.cancelled);
        self.held.notifications.extend(p.notifications);
    }
    fn wait(&mut self, sequence: Sequence) -> Notification {
        self.worker
            .turns(u64::MAX)
            .expect("settle the test adapter's calls");
        self.collect();
        let i = self
            .held
            .notifications
            .iter()
            .position(|n| match n {
                Notification::Verdict { sequence: s, .. }
                | Notification::Opened { sequence: s, .. } => *s == sequence,
                Notification::Stopped { .. } => panic!("worker stopped"),
            })
            .expect("completed call's notification");
        self.held.notifications.remove(i)
    }
    fn verdict(&mut self, sequence: Sequence) -> Verdict {
        match self.wait(sequence) {
            Notification::Verdict { verdict, .. } => verdict,
            _ => panic!("expected verdict"),
        }
    }
}
// Only this test adapter implements Engine; Worker deliberately does not.
impl Engine for Presenter {
    type Capability = Capability;
    fn info(c: &Capability) -> CapabilityInfo {
        c.info()
    }
    fn post(&mut self, e: Event) -> Verdict {
        match self.worker.post(e) {
            Ok(s) => {
                self.posts.push_back(s);
                Verdict::Queued
            }
            Err(v) => v,
        }
    }
    fn run(&mut self) -> Verdict {
        self.posts
            .pop_front()
            .map_or(Verdict::Idle, |s| self.verdict(s))
    }
    fn sync(&mut self, q: Question) -> Result<Answered, Verdict> {
        let result = self.worker.sync(q);
        self.posts.clear();
        self.collect();
        result
    }
    fn deliver(&mut self, c: &Capability, r: Reply) -> Verdict {
        let s = self.worker.deliver(c.clone(), r).unwrap();
        self.verdict(s)
    }
    fn resize(&mut self, v: Viewport) -> Verdict {
        let s = self.worker.resize(v).unwrap();
        self.posts.clear();
        self.verdict(s)
    }
    fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        let s = self.worker.acknowledge(a).unwrap();
        self.verdict(s)
    }
    fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        let s = self.worker.refuse(a).unwrap();
        self.verdict(s)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let s = self.worker.open(url).unwrap();
        match self.wait(s) {
            Notification::Opened { result, .. } => result,
            _ => panic!("expected open"),
        }
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.collect();
        std::mem::replace(&mut self.held.revision, Ok(None))
    }
    fn take_work(&mut self) -> Vec<Work<Capability>> {
        self.collect();
        std::mem::take(&mut self.held.work)
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.collect();
        std::mem::take(&mut self.held.cancelled)
    }
    fn url(&self) -> String {
        self.worker.url().expect("worker constructed")
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.worker.turns(from).unwrap()
    }
}
struct Recorded<E> {
    engine: E,
    observations: std::cell::RefCell<Vec<String>>,
    applied: exact_scene::Snapshot,
    presentations: Vec<(bool, exact_scene::Tables)>,
}
impl<E> Recorded<E> {
    fn note(&self, value: impl std::fmt::Debug) {
        self.observations.borrow_mut().push(format!("{value:?}"));
    }
}
impl<E: Engine> Engine for Recorded<E> {
    type Capability = E::Capability;
    fn info(c: &Self::Capability) -> CapabilityInfo {
        E::info(c)
    }
    fn post(&mut self, e: Event) -> Verdict {
        self.engine.post(e)
    }
    fn run(&mut self) -> Verdict {
        self.engine.run()
    }
    fn sync(&mut self, q: Question) -> Result<Answered, Verdict> {
        let a = self.engine.sync(q);
        self.note(&a);
        a
    }
    fn deliver(&mut self, c: &Self::Capability, r: Reply) -> Verdict {
        self.engine.deliver(c, r)
    }
    fn resize(&mut self, v: Viewport) -> Verdict {
        self.engine.resize(v)
    }
    fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        self.engine.acknowledge(a)
    }
    fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        self.engine.refuse(a)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.engine.open(url)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        let revision = self.engine.take_revision()?;
        if let Some(r) = &revision {
            self.applied.apply(r)?;
            self.presentations
                .push((r.header.whole != 0, self.applied.tables()));
        }
        // Each take is the shared runner's presentation checkpoint, including no revision.
        self.note(self.applied.tables());
        Ok(revision)
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.engine.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.engine.take_cancelled()
    }
    fn url(&self) -> String {
        let u = self.engine.url();
        self.note(&u);
        u
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.engine.turns(from)
    }
}
fn app(label: &str) -> PathBuf {
    let dst =
        std::env::temp_dir().join(format!("exact-worker-slice-{}-{label}", std::process::id()));
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes");
    std::fs::create_dir_all(dst.join("data")).unwrap();
    for file in ["app.contract", "app.forma", "slice.toml"] {
        std::fs::copy(src.join(file), dst.join(file)).unwrap();
    }
    for file in std::fs::read_dir(src.join("data")).unwrap() {
        let f = file.unwrap();
        std::fs::copy(f.path(), dst.join("data").join(f.file_name())).unwrap();
    }
    dst
}
#[test]
fn all_46_notes_steps_equal_direct_applied_scenes_flags_texts_urls_and_turns() {
    let direct_path = app("direct");
    let worker_path = app("worker");
    let mut direct = Recorded {
        engine: core_from_path(&direct_path.join("app.contract"), 1),
        observations: Default::default(),
        applied: Default::default(),
        presentations: vec![],
    };
    let path = worker_path.clone();
    let worker = Worker::start(
        64,
        move || core_from_path(&path.join("app.contract"), 1),
        || {},
    )
    .unwrap();
    let mut worker = Recorded {
        engine: Presenter {
            worker,
            held: Published::default(),
            posts: VecDeque::new(),
        },
        observations: Default::default(),
        applied: Default::default(),
        presentations: vec![],
    };
    let a = exact_engine_slice::run_delivered(&mut direct, &direct_path).unwrap();
    let b = exact_engine_slice::run_delivered(&mut worker, &worker_path).unwrap();
    assert!(
        a.0.len() >= 38,
        "expected delivered notes steps: {}",
        a.0.len()
    );
    assert_eq!(a.0.len(), b.0.len());
    assert!(a.failures().is_empty(), "{:?}", a.failures());
    assert!(b.failures().is_empty(), "{:?}", b.failures());
    for (a, b) in a.0.iter().zip(&b.0) {
        assert_eq!((&a.name, &a.failed), (&b.name, &b.failed));
    }
    assert_eq!(
        direct.observations.into_inner(),
        worker.observations.into_inner()
    );
    assert_eq!(direct.presentations, worker.presentations);
    let normalize = |turns: Vec<Turn>| {
        turns
            .into_iter()
            .map(|mut t| {
                if let Cause::Event(Event::Observed { record, .. }) = &mut t.cause {
                    record.generation = 0;
                }
                t
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        normalize(direct.engine.turns(0)),
        normalize(worker.engine.turns(0))
    );
    drop(worker.engine);
    std::fs::remove_dir_all(direct_path).unwrap();
    std::fs::remove_dir_all(worker_path).unwrap();
}

#[test]
fn the_platform_is_built_measured_and_dropped_on_the_engine_thread() {
    struct Host {
        thread: std::thread::ThreadId,
        calls: mpsc::Sender<std::thread::ThreadId>,
        drop: mpsc::Sender<std::thread::ThreadId>,
        _local: std::rc::Rc<()>,
    }
    impl StyledPlatform for Host {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            assert_eq!(self.thread, std::thread::current().id());
            self.calls.send(self.thread).unwrap();
            let text_len: usize = r.runs.iter().map(|run| run.text.len()).sum();
            let size = r.runs[0].style.font_size;
            Metrics {
                width: text_len as f32 * size,
                height: size,
                baseline: size,
            }
        }
    }
    impl Drop for Host {
        fn drop(&mut self) {
            self.drop.send(std::thread::current().id()).unwrap();
        }
    }
    let plan = contract::compile("component App\n  view\n    text \"worker text\"\n").unwrap();
    let main = std::thread::current().id();
    let (calls, called) = channel();
    let (drop_tx, dropped) = channel();
    let (wake_tx, wake) = channel();
    let w = Worker::start(
        8,
        move || {
            let thread = std::thread::current().id();
            assert_ne!(thread, main);
            let host = Host {
                thread,
                calls,
                drop: drop_tx,
                _local: std::rc::Rc::new(()),
            };
            CoreEngine::new(
                plan,
                1,
                HostInputs {
                    viewport: DEFAULT_VIEWPORT,
                    platform: Box::new(host),
                    column: exact_kernel::style::metrics::column(),
                },
            )
            .unwrap()
        },
        move || {
            let _ = wake_tx.send(());
        },
    )
    .unwrap();
    w.open("/").unwrap();
    wake.recv_timeout(Duration::from_secs(2)).unwrap();
    let thread = called.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_ne!(thread, main);
    let mailbox = w.mailbox();
    drop(w);
    assert_eq!(
        dropped.recv_timeout(Duration::from_secs(2)).unwrap(),
        thread
    );
    assert!(mailbox.take_revision().unwrap().is_some());
}

const TWO_FIELDS: &str = "component App\n  state a = \"a\"\n  state b = \"b\"\n  action editA(v: string)\n    a = v\n  action editB(v: string)\n    b = v\n  view\n    column\n      input value=a input=editA testId=\"a\" aria-label=\"A\"\n      input value=b input=editB testId=\"b\" aria-label=\"B\"\n";
fn tiny() -> CoreEngine {
    let plan = contract::compile(TWO_FIELDS).unwrap();
    struct Fixed;
    impl StyledPlatform for Fixed {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            let text_len: usize = r.runs.iter().map(|run| run.text.len()).sum();
            let size = r.runs[0].style.font_size;
            Metrics {
                width: text_len as f32 * size,
                height: size,
                baseline: size,
            }
        }
    }
    CoreEngine::new(
        plan,
        1,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(Fixed),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap()
}
fn field(e: &mut CoreEngine, id: &str) -> u32 {
    match e.sync(Question::Find { test_id: id.into() }).unwrap() {
        Answered::Node(Some(n)) => n,
        other => panic!("{other:?}"),
    }
}
fn shown(r: &Revision) -> Acknowledgement {
    Acknowledgement::new(r.header.session, r.header.revision, r.header.generation)
}
fn edit(node: u32, text: &str) -> Event {
    Event::Text {
        node,
        text: text.into(),
    }
}
#[test]
fn automatically_presented_whole_cannot_satisfy_a_delta_expectation() {
    let path = app("whole-expectation");
    std::fs::write(path.join("slice.toml"), "[[step]]\nname = \"boot\"\nholds = true\nopen = \"/\"\nurl = \"/\"\n[[step]]\nname = \"expect delta\"\nholds = true\nrevision = true\nwhole = false\n").unwrap();
    let report = exact_engine_slice::run_presented(&mut tiny(), &path).unwrap();
    std::fs::remove_dir_all(path).unwrap();
    assert!(report.0[0].failed.is_empty());
    assert_eq!(report.0[1].failed.len(), 1, "{:?}", report.failures());
    assert_eq!(report.0[1].failed[0].0, "revision");
    assert!(report.0[1].failed[0].1.contains("full flag"));
}
#[test]
fn two_queued_scene_changes_have_one_complete_handover() {
    let (ready, prepared) = channel();
    let (release, wait) = channel();
    let w = Worker::start(
        8,
        move || {
            let mut e = tiny();
            e.open("/").unwrap();
            let nodes = (field(&mut e, "a"), field(&mut e, "b"));
            let first = e.take_revision().unwrap().unwrap();
            assert_eq!(e.acknowledge(shown(&first)), Verdict::Accepted);
            ready.send((nodes, first)).unwrap();
            wait.recv().unwrap();
            e
        },
        || {},
    )
    .unwrap();
    let ((a, b), first) = prepared.recv_timeout(Duration::from_secs(5)).unwrap();
    let one = w.post(edit(a, "alpha")).unwrap();
    let two = w.post(edit(b, "beta")).unwrap();
    release.send(()).unwrap();
    w.turns(0).unwrap();
    let p = w.drain();
    assert!(
        matches!(p.notifications.as_slice(), [Notification::Verdict { sequence: x, verdict: Verdict::Accepted }, Notification::Verdict { sequence: y, verdict: Verdict::Accepted }] if (*x, *y) == (one, two))
    );
    let r = p.revision.unwrap().unwrap();
    assert_eq!(r.header.whole, 0);
    let mut held = exact_scene::Snapshot::default();
    held.apply(&first).unwrap();
    held.apply(&r).unwrap();
    let mut direct = tiny();
    direct.open("/").unwrap();
    let first = direct.take_revision().unwrap().unwrap();
    direct.acknowledge(shown(&first));
    direct.post(edit(a, "alpha"));
    direct.post(edit(b, "beta"));
    while direct.run() != Verdict::Idle {}
    let mut expected = exact_scene::Snapshot::default();
    expected.apply(&first).unwrap();
    expected
        .apply(&direct.take_revision().unwrap().unwrap())
        .unwrap();
    assert_eq!(held.tables(), expected.tables());
    assert!(w.take_revision().unwrap().is_none());
}
#[test]
fn settlement_does_not_replace_an_unread_revision() {
    for refuse in [false, true] {
        let w = Worker::start(
            8,
            || {
                let mut e = tiny();
                e.open("/").unwrap();
                e
            },
            || {},
        )
        .unwrap();
        w.turns(0).unwrap();
        let first = w.drain().revision.unwrap().unwrap();
        w.acknowledge(shown(&first)).unwrap();
        let a = match w
            .sync(Question::Find {
                test_id: "a".into(),
            })
            .unwrap()
        {
            Answered::Node(Some(n)) => n,
            _ => panic!("field"),
        };
        w.post(edit(a, "alpha")).unwrap();
        w.turns(0).unwrap();
        let unread = w
            .shared
            .state
            .lock()
            .unwrap()
            .published
            .revision
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        w.post(edit(a, "beta")).unwrap();
        if refuse {
            w.refuse(shown(&unread)).unwrap();
        } else {
            w.acknowledge(shown(&unread)).unwrap();
        }
        w.turns(0).unwrap();
        let kept = w.drain().revision.unwrap().unwrap();
        assert_eq!(
            kept, unread,
            "unread handover changed after refuse={refuse}"
        );
        w.turns(0).unwrap();
        let next = w.drain().revision.unwrap().unwrap();
        assert_eq!(next.header.whole != 0, refuse);
        let mut held = exact_scene::Snapshot::default();
        held.apply(&first).unwrap();
        held.apply(&kept).unwrap();
        held.apply(&next).unwrap();
        let mut direct = tiny();
        direct.open("/").unwrap();
        let first = direct.take_revision().unwrap().unwrap();
        direct.acknowledge(shown(&first));
        direct.post(edit(a, "beta"));
        direct.run();
        let mut expected = exact_scene::Snapshot::default();
        expected.apply(&first).unwrap();
        expected
            .apply(&direct.take_revision().unwrap().unwrap())
            .unwrap();
        assert_eq!(held.tables(), expected.tables());
    }
}

#[test]
fn repaired_revision_wakes_and_publishes_after_draining_an_earlier_error() {
    let source = r#"component App
  state phase = 0
  state roleName = "status"
  action step
    let next = phase + 1
    phase = next
    roleName = next == 1 ? "doc-abstract" : "status"
  view
    column
      button "Step" press=step testId="step"
      if phase == 1
        text "broken" role=roleName
      if phase == 2
        text "repaired"
"#;
    let plan = contract::compile(source).unwrap();
    struct Fixed;
    impl StyledPlatform for Fixed {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            let text_len: usize = r.runs.iter().map(|run| run.text.len()).sum();
            let size = r.runs[0].style.font_size;
            Metrics {
                width: text_len as f32 * size / 2.,
                height: size,
                baseline: size,
            }
        }
    }
    let (wake_tx, wakes) = channel();
    let w = Worker::start(
        8,
        move || {
            let mut e = CoreEngine::new(
                plan,
                7,
                HostInputs {
                    viewport: DEFAULT_VIEWPORT,
                    platform: Box::new(Fixed),
                    column: exact_kernel::style::metrics::column(),
                },
            )
            .unwrap();
            e.open("/").unwrap();
            e
        },
        move || {
            let _ = wake_tx.send(());
        },
    )
    .unwrap();
    w.turns(0).unwrap();
    let first = w.drain().revision.unwrap().unwrap();
    w.acknowledge(shown(&first)).unwrap();
    let step = match w
        .sync(Question::Find {
            test_id: "step".into(),
        })
        .unwrap()
    {
        Answered::Node(Some(n)) => n,
        _ => panic!("step button"),
    };
    w.drain();
    while wakes.try_recv().is_ok() {}

    // Turn 1 produces a scene publication Err; do not drain yet.
    let seq1 = w.post(Event::Press { node: step }).unwrap();
    wakes.recv_timeout(Duration::from_secs(2)).unwrap();
    // Turn 2 repairs the scene while Err still occupies published.revision.
    let seq2 = w.post(Event::Press { node: step }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let done = {
            let s = w.shared.state.lock().unwrap();
            s.queue.is_empty()
                && s.active.is_none()
                && s.published.notifications.iter().any(|n| {
                    matches!(
                        n,
                        Notification::Verdict {
                            sequence,
                            verdict: Verdict::Accepted
                        } if *sequence == seq2
                    )
                })
        };
        if done {
            break;
        }
        assert!(Instant::now() < deadline, "turn 2 did not finish");
        std::thread::yield_now();
    }
    while wakes.try_recv().is_ok() {}

    let drained = w.drain();
    assert!(drained.revision.is_err(), "expected prior publication Err");
    assert!(drained.notifications.iter().any(|n| matches!(
        n,
        Notification::Verdict {
            sequence,
            verdict: Verdict::Accepted
        } if *sequence == seq1
    )));
    assert!(drained.notifications.iter().any(|n| matches!(
        n,
        Notification::Verdict {
            sequence,
            verdict: Verdict::Accepted
        } if *sequence == seq2
    )));

    // Draining the occupied Err must wake the worker and publish Turn 2's repaired revision without any extra call.
    wakes
        .recv_timeout(Duration::from_secs(2))
        .expect("repaired revision must wake after draining prior Err");
    let repaired = w
        .drain()
        .revision
        .unwrap()
        .expect("repaired revision must publish");
    assert!(
        std::str::from_utf8(&repaired.utf8)
            .unwrap()
            .contains("repaired"),
        "repaired revision text missing: {:?}",
        String::from_utf8_lossy(&repaired.utf8)
    );
}
