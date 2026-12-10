use super::*;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Seed {
    #[default]
    None,
    Wait,
    PerItem,
    AcceptedWake,
    QuietDelay,
    LostWake,
    Reorder,
    Unbounded,
}
pub(super) fn wake_on_acceptance(seed: Seed, n: Option<&Notification>) -> bool {
    seed == Seed::AcceptedWake
        && matches!(
            n,
            Some(Notification::Verdict {
                verdict: Verdict::Accepted,
                ..
            })
        )
}
pub(super) fn quiet_delay(seed: Seed, n: Option<&Notification>) -> bool {
    seed == Seed::QuietDelay
        && matches!(
            n,
            Some(Notification::Verdict {
                verdict: Verdict::Delayed,
                ..
            })
        )
}
pub(super) fn after_drain<C>(s: &mut State<C>) {
    // A stale drain races a queued publication and leaves its wake marked as sent.
    if s.seed == Seed::LostWake && !s.queue.is_empty() {
        s.notified = true;
    }
}
pub(super) fn after_enqueue<C>(s: &mut State<C>) {
    if s.seed == Seed::Reorder && s.queue.len() > 1 {
        let last = s.queue.len() - 1;
        if matches!(s.queue[last].1, Call::Acknowledge(_)) {
            s.queue.swap(last - 1, last);
        }
    }
}
struct Probe {
    log: mpsc::Sender<String>,
    _log_rx: Option<Receiver<String>>,
    entered: mpsc::Sender<()>,
    release: Receiver<()>,
    slow: bool,
    retry_due: bool,
    queued: Option<Event>,
    revision: Option<Revision>,
    // An engine need not be Send.
    _local: std::rc::Rc<()>,
}
impl Probe {
    fn record(&self, value: String) -> Verdict {
        self.log.send(value).unwrap();
        Verdict::Accepted
    }
}
impl Engine for Probe {
    type Capability = u64;
    fn info(_: &u64) -> CapabilityInfo {
        panic!("no work")
    }
    fn post(&mut self, e: Event) -> Verdict {
        self.queued = Some(e);
        Verdict::Queued
    }
    fn run(&mut self) -> Verdict {
        let Some(e) = self.queued.take() else {
            return Verdict::Idle;
        };
        if self.slow {
            self.slow = false;
            self.entered.send(()).unwrap();
            self.release.recv().unwrap();
            std::thread::sleep(Duration::from_millis(300));
        }
        if let Event::Clock { by_ms: Some(0.) } = e {
            if std::mem::take(&mut self.retry_due) {
                return Verdict::Delayed;
            }
        }
        self.record(format!("{e:?}"))
    }
    fn sync(&mut self, _: Question) -> Result<Answered, Verdict> {
        Ok(Answered::Texts(vec![]))
    }
    fn deliver(&mut self, c: &u64, _: Reply) -> Verdict {
        self.record(format!("deliver {c}"))
    }
    fn resize(&mut self, v: Viewport) -> Verdict {
        self.record(format!("resize {}", v.width))
    }
    fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        self.record(format!("ack {}", a.revision))
    }
    fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        self.record(format!("refuse {}", a.revision))
    }
    fn open(&mut self, u: &str) -> Result<String, Refusal> {
        self.record(format!("open {u}"));
        Ok(u.into())
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        Ok(self.revision.take())
    }
    fn take_work(&mut self) -> Vec<Work<u64>> {
        vec![]
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        vec![]
    }
    fn url(&self) -> String {
        "/previous".into()
    }
    fn turns(&self, _: u64) -> Vec<Turn> {
        vec![]
    }
}
struct Harness {
    worker: Worker<Probe>,
    wakes: Receiver<()>,
    log: Receiver<String>,
    entered: Receiver<()>,
    release: mpsc::Sender<()>,
    previous: Revision,
}
fn harness(capacity: usize, slow: bool, seed: Seed) -> Harness {
    let (wake, wakes) = channel();
    let (log_tx, log) = channel();
    let (enter, entered) = channel();
    let (release, released) = channel();
    let worker = Worker::start(
        capacity,
        move || Probe {
            log: log_tx,
            _log_rx: None,
            entered: enter,
            release: released,
            slow,
            retry_due: true,
            queued: None,
            revision: Some(Revision {
                utf8: b"previous".to_vec(),
                ..Revision::default()
            }),
            _local: std::rc::Rc::new(()),
        },
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    worker.mailbox.shared.state.lock().unwrap().seed = seed;
    worker.turns(0).unwrap();
    let previous = worker.drain().revision.unwrap().unwrap();
    while wakes.try_recv().is_ok() {}
    Harness {
        worker,
        wakes,
        log,
        entered,
        release,
        previous,
    }
}
fn barrier(w: &Worker<Probe>) {
    w.turns(0).unwrap();
}
fn reply() -> Reply {
    Reply::Failed {
        kind: FailureKind::Network,
        message: String::new(),
    }
}
fn viewport(n: u32) -> Viewport {
    Viewport {
        width: n as f32,
        height: 20.,
        font: 12.,
    }
}
fn ack(n: u64) -> Acknowledgement {
    Acknowledgement::new(1, n, 1)
}
fn latency(seed: Seed) -> Duration {
    let h = harness(2048, true, seed);
    // Release the deliberate slow turn before a potentially blocking mutation.
    h.release.send(()).unwrap();
    let start = Instant::now();
    h.worker.post(Event::Back).unwrap();
    let initial = start.elapsed();
    h.entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut maximum = initial;
    let mut mailbox_maximum = Duration::ZERO;
    for i in 0..100 {
        let mut timed = |f: &mut dyn FnMut()| {
            let start = Instant::now();
            f();
            maximum = maximum.max(start.elapsed());
        };
        timed(&mut || {
            h.worker.post(Event::Press { node: i }).unwrap();
        });
        timed(&mut || {
            h.worker.deliver(i as u64, reply()).unwrap();
        });
        timed(&mut || {
            h.worker.resize(viewport(i + 1)).unwrap();
        });
        timed(&mut || {
            h.worker.acknowledge(ack(i as u64)).unwrap();
        });
        timed(&mut || {
            h.worker.refuse(ack(i as u64)).unwrap();
        });
        timed(&mut || {
            h.worker.open("/").unwrap();
        });
        let reads = Instant::now();
        timed(&mut || {
            assert_eq!(h.worker.url(), Some("/previous".into()));
            assert_eq!(h.previous.utf8, b"previous");
        });
        timed(&mut || {
            assert!(h.worker.take_revision().unwrap().is_none());
        });
        timed(&mut || {
            assert!(h.worker.take_work().is_empty());
        });
        timed(&mut || {
            assert!(h.worker.take_cancelled().is_empty());
        });
        mailbox_maximum = mailbox_maximum.max(reads.elapsed());
    }
    if seed == Seed::None {
        assert!(
            h.log.try_recv().is_err(),
            "the turn still runs while the host reads"
        );
        assert!(
            h.worker.drain().notifications.is_empty(),
            "no verdict before the turn ends"
        );
    }
    barrier(&h.worker);
    h.wakes.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(h.worker.drain().notifications.iter().any(|n| matches!(
        n,
        Notification::Verdict {
            sequence: 1,
            verdict: Verdict::Accepted
        }
    )));
    println!("maximum mailbox batch (four reads), 100 batches: {mailbox_maximum:?}");
    assert!(mailbox_maximum < Duration::from_millis(5));
    println!("maximum host call over 1000 calls: {maximum:?}");
    maximum
}
#[test]
fn host_calls_do_not_wait_for_a_slow_turn() {
    assert!(latency(Seed::None) < Duration::from_millis(5));
}
#[test]
fn seeded_post_waits_for_a_turn() {
    assert!(latency(Seed::Wait) >= Duration::from_millis(300));
}

fn bounded(seed: Seed) -> bool {
    let h = harness(2, true, seed);
    h.worker.post(Event::Back).unwrap();
    h.entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let first = h.worker.post(Event::Press { node: 1 }).unwrap();
    let second = h.worker.post(Event::Press { node: 2 }).unwrap();
    let start = Instant::now();
    let full = h.worker.post(Event::Press { node: 3 });
    let elapsed = start.elapsed();
    h.release.send(()).unwrap();
    barrier(&h.worker);
    let notifications = h.worker.drain().notifications;
    let log: Vec<_> = h.log.try_iter().collect();
    full == Err(Verdict::QueueFull)
        && elapsed < Duration::from_millis(5)
        && log == ["Back", "Press { node: 1 }", "Press { node: 2 }"]
        && [first, second].iter().all(|s| {
            notifications
                .iter()
                .any(|n| matches!(n, Notification::Verdict { sequence, .. } if sequence == s))
        })
}
#[test]
fn a_full_queue_refuses_and_preserves_accepted_calls() {
    assert!(bounded(Seed::None));
}
#[test]
fn seeded_the_queue_grows_without_a_bound() {
    assert!(!bounded(Seed::Unbounded));
}

fn schedules() -> Vec<Vec<u64>> {
    let mut rng = 17u64;
    (0..1000)
        .map(|_| {
            (0..16)
                .map(|_| {
                    rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (rng >> 32) % 4
                })
                .collect()
        })
        .collect()
}
#[test]
fn generated_schedules_are_distinct_and_cover_all_adjacent_calls() {
    use std::collections::BTreeSet;
    let schedules = schedules();
    let distinct: BTreeSet<_> = schedules.iter().collect();
    println!("distinct schedules: {}", distinct.len());
    assert_eq!(distinct.len(), 1000);
    let pairs: BTreeSet<_> = schedules
        .iter()
        .flat_map(|s| s.windows(2).map(|p| (p[0], p[1])))
        .collect();
    assert!(
        pairs.contains(&(0, 2)),
        "a post immediately followed by acknowledgement"
    );
    assert_eq!(pairs.len(), 16);
}
fn ordered(seed: Seed) -> bool {
    let h = harness(128, true, seed);
    h.worker.post(Event::Back).unwrap();
    h.entered.recv_timeout(Duration::from_secs(2)).unwrap();
    for (round, schedule) in schedules().into_iter().enumerate() {
        let mut expected = if round == 0 {
            vec!["Back".into()]
        } else {
            vec![]
        };
        for (i, call) in schedule.into_iter().enumerate() {
            let i = i as u32;
            match call {
                0 => {
                    h.worker.post(Event::Press { node: i }).unwrap();
                    expected.push(format!("Press {{ node: {i} }}"));
                }
                1 => {
                    h.worker.deliver(i as u64, reply()).unwrap();
                    expected.push(format!("deliver {i}"));
                }
                2 => {
                    h.worker.acknowledge(ack(i as u64)).unwrap();
                    expected.push(format!("ack {i}"));
                }
                _ => {
                    h.worker.resize(viewport(i)).unwrap();
                    expected.push(format!("resize {i}"));
                }
            }
        }
        if round == 0 {
            h.release.send(()).unwrap();
        }
        barrier(&h.worker);
        let got: Vec<_> = h.log.try_iter().collect();
        h.worker.drain();
        if got != expected {
            return false;
        }
    }
    true
}
#[test]
fn a_thousand_seeded_interleavings_keep_posting_order() {
    assert!(ordered(Seed::None));
}
#[test]
fn seeded_an_acknowledgement_overtakes_input() {
    assert!(!ordered(Seed::Reorder));
}
#[test]
fn two_posting_threads_keep_each_threads_order() {
    let h = harness(4096, false, Seed::None);
    std::thread::scope(|scope| {
        for lane in 0..2 {
            let w = &h.worker;
            scope.spawn(move || {
                for i in 0..1000 {
                    w.post(Event::Press {
                        node: lane * 1000 + i,
                    })
                    .unwrap();
                }
            });
        }
    });
    barrier(&h.worker);
    let all: Vec<u32> = h
        .log
        .try_iter()
        .map(|s| s.split_whitespace().nth(3).unwrap().parse().unwrap())
        .collect();
    for lane in 0..2 {
        assert_eq!(
            all.iter()
                .copied()
                .filter(|i| i / 1000 == lane)
                .collect::<Vec<_>>(),
            (lane * 1000..lane * 1000 + 1000).collect::<Vec<_>>()
        );
    }
}
fn coalesced(seed: Seed) -> bool {
    let h = harness(128, false, seed);
    assert!(h.wakes.try_recv().is_err());
    for _ in 0..40 {
        h.worker.open("/").unwrap();
    }
    barrier(&h.worker);
    let count = h.wakes.try_iter().count();
    assert_eq!(h.worker.drain().notifications.len(), 40);
    barrier(&h.worker);
    count == 1 && h.wakes.try_recv().is_err()
}
#[test]
fn exactly_one_wake_between_drains_and_none_for_idle() {
    assert!(coalesced(Seed::None));
}
#[test]
fn seeded_a_wake_per_item() {
    assert!(!coalesced(Seed::PerItem));
}

fn accepted_acknowledgements_are_quiet(seed: Seed) {
    for calls in [1, 8] {
        let h = harness(16, false, seed);
        let start = Instant::now();
        let sequences: Vec<_> = (0..calls)
            .map(|n| h.worker.acknowledge(ack(n)).unwrap())
            .collect();
        assert_eq!(
            h.worker.sync(Question::Sources),
            Ok(Answered::Texts(vec![]))
        );
        barrier(&h.worker);
        assert!(
            h.wakes.try_recv().is_err(),
            "an accepted acknowledgement woke the host"
        );
        let opened = h.worker.open("/").unwrap();
        h.wakes.recv_timeout(Duration::from_secs(2)).unwrap();
        let published = h.worker.drain();
        assert!(published.revision.unwrap().is_none());
        assert_eq!(published.notifications.len(), sequences.len() + 1);
        for (n, sequence) in published.notifications.iter().zip(sequences) {
            assert!(
                matches!(n, Notification::Verdict { sequence: got, verdict: Verdict::Accepted } if *got == sequence)
            );
        }
        assert!(
            matches!(published.notifications.last(), Some(Notification::Opened { sequence, .. }) if *sequence == opened)
        );
        println!(
            "{calls} accepted acknowledgements, 0 wakes before open: {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn accepted_acknowledgements_do_not_wake_or_latch_the_mailbox() {
    accepted_acknowledgements_are_quiet(Seed::None);
}

#[test]
#[should_panic(expected = "an accepted acknowledgement woke the host")]
fn seeded_an_accepted_acknowledgement_wakes() {
    accepted_acknowledgements_are_quiet(Seed::AcceptedWake);
}
fn stress(seed: Seed) -> bool {
    let h = harness(8, false, seed);
    for _ in 0..2000 {
        h.worker.drain();
        h.worker.open("/").unwrap();
        let raced = h.worker.drain().notifications.len();
        if h.wakes.recv_timeout(Duration::from_millis(100)).is_err() {
            return false;
        }
        barrier(&h.worker);
        if raced + h.worker.drain().notifications.len() != 1 {
            return false;
        }
    }
    true
}
#[test]
fn drains_racing_publication_never_lose_a_wake() {
    assert!(stress(Seed::None));
}
#[test]
fn seeded_a_wake_is_lost_after_a_drain() {
    assert!(drain_race(Seed::None));
    assert!(!drain_race(Seed::LostWake));
}
fn drain_race(seed: Seed) -> bool {
    let (tx, rx) = channel();
    let (release, wait) = channel();
    let (started, start) = channel();
    let w = Worker::start(
        8,
        move || {
            started.send(()).unwrap();
            wait.recv().unwrap();
            let (log, log_rx) = channel();

            let (entered, _) = channel();
            let (_, release) = channel();
            Probe {
                log,
                _log_rx: Some(log_rx),
                entered,
                release,
                slow: false,
                retry_due: true,
                queued: None,
                revision: None,
                _local: std::rc::Rc::new(()),
            }
        },
        move || {
            let _ = tx.send(());
        },
    )
    .unwrap();
    start.recv_timeout(Duration::from_secs(2)).unwrap();
    w.mailbox.shared.state.lock().unwrap().seed = seed;
    w.open("/").unwrap();
    w.drain();
    release.send(()).unwrap();
    w.turns(0).unwrap();
    assert_eq!(w.drain().notifications.len(), 1);
    rx.recv_timeout(Duration::from_millis(100)).is_ok()
}

#[test]
fn drop_reports_queued_input_through_the_retained_mailbox() {
    let h = harness(8, true, Seed::None);
    h.worker.post(Event::Back).unwrap();
    h.entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let unrun = h.worker.post(Event::Press { node: 77 }).unwrap();
    let mailbox = h.worker.mailbox();
    let start = Instant::now();
    drop(h.worker);
    assert!(start.elapsed() < Duration::from_millis(5));
    h.release.send(()).unwrap();
    loop {
        h.wakes.recv_timeout(Duration::from_secs(2)).unwrap();
        if let Some(Notification::Stopped {
            unrun: got,
            panicked,
        }) = mailbox
            .drain()
            .notifications
            .into_iter()
            .find(|n| matches!(n, Notification::Stopped { .. }))
        {
            assert_eq!(got, [unrun]);
            assert!(!panicked);
            break;
        }
    }
    assert_eq!(h.log.try_iter().collect::<Vec<_>>(), ["Back"]);
}
mod shutdown;
mod slice;

#[test]
fn zero_capacity_is_refused_with_its_fix() {
    let result = Worker::<Probe>::start(0, || panic!("must refuse before construction"), || {});
    assert!(result
        .err()
        .unwrap()
        .to_string()
        .contains("positive queue capacity"));
}
#[test]
fn a_constructor_panic_reports_all_unrun_sequences_and_closes_admission() {
    let (tx, rx) = channel();
    let (release, wait) = channel();
    let w = Worker::<Probe>::start(
        8,
        move || {
            wait.recv().unwrap();
            panic!("seeded construction refusal")
        },
        move || {
            let _ = tx.send(());
        },
    )
    .unwrap();
    let sequence = w.post(Event::Back).unwrap();
    release.send(()).unwrap();
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        matches!(w.drain().notifications.as_slice(), [Notification::Stopped { unrun, panicked: true }] if *unrun == [sequence])
    );
    assert_eq!(w.post(Event::Back), Err(Verdict::Ended));
    assert_eq!(w.turns(0), Err(Verdict::Ended));
}

#[path = "tests/reader.rs"]
mod reader;

fn retry_due_clock(seed: Seed) {
    // The core engine reports Delayed when action.retry leaves a continuation due.
    let h = harness(8, false, seed);
    let clock = || Event::Clock { by_ms: Some(0.) };
    let delayed = h.worker.post(clock()).unwrap();
    barrier(&h.worker);
    assert_eq!(
        h.wakes.try_recv(),
        Ok(()),
        "a delayed clock did not wake for retry"
    );
    let batch = h.worker.drain();
    assert!(batch.revision.unwrap().is_none());
    assert!(batch.work.is_empty() && batch.cancelled.is_empty());
    assert!(
        matches!(&batch.notifications[..], [Notification::Verdict { sequence, verdict: Verdict::Delayed }]
        if *sequence == delayed)
    );

    let retried = h.worker.post(clock()).unwrap();
    barrier(&h.worker);
    assert_eq!(h.wakes.try_recv(), Err(mpsc::TryRecvError::Empty));
    let batch = h.worker.drain();
    assert!(
        matches!(&batch.notifications[..], [Notification::Verdict { sequence, verdict: Verdict::Accepted }]
        if *sequence == retried)
    );
}

#[test]
fn a_delayed_clock_wakes_for_retry() {
    retry_due_clock(Seed::None);
}

#[test]
#[should_panic(expected = "a delayed clock did not wake for retry")]
fn seeded_a_delayed_clock_stays_quiet() {
    retry_due_clock(Seed::QuietDelay);
}

#[test]
fn worker_shutdown_polls_engine_retire_step_to_completion() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Retiring {
        steps_left: usize,
        observed: Arc<AtomicUsize>,
    }
    impl Engine for Retiring {
        type Capability = ();
        fn info(_: &Self::Capability) -> CapabilityInfo {
            unreachable!()
        }
        fn post(&mut self, _: Event) -> Verdict {
            Verdict::Accepted
        }
        fn run(&mut self) -> Verdict {
            Verdict::Idle
        }
        fn sync(&mut self, _: Question) -> Result<Answered, Verdict> {
            Err(Verdict::AppRefused)
        }
        fn deliver(&mut self, _: &Self::Capability, _: Reply) -> Verdict {
            Verdict::Accepted
        }
        fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
            vec![]
        }
        fn take_cancelled(&mut self) -> Vec<Ticket> {
            vec![]
        }
        fn resize(&mut self, _: Viewport) -> Verdict {
            Verdict::Accepted
        }
        fn acknowledge(&mut self, _: Acknowledgement) -> Verdict {
            Verdict::Accepted
        }
        fn refuse(&mut self, _: Acknowledgement) -> Verdict {
            Verdict::Accepted
        }
        fn take_revision(&mut self) -> Result<Option<Revision>, String> {
            Ok(None)
        }
        fn open(&mut self, url: &str) -> Result<String, Refusal> {
            Ok(url.into())
        }
        fn url(&self) -> String {
            "/".into()
        }
        fn turns(&self, _: u64) -> Vec<Turn> {
            vec![]
        }
        fn retire_step(&mut self) -> bool {
            self.observed.fetch_add(1, Ordering::SeqCst);
            if self.steps_left > 0 {
                self.steps_left -= 1;
                false
            } else {
                true
            }
        }
    }
    let observed = Arc::new(AtomicUsize::new(0));
    let observed_worker = observed.clone();
    let (tx, rx) = channel();
    let w = Worker::start(
        4,
        move || Retiring {
            steps_left: 3,
            observed: observed_worker,
        },
        move || {
            let _ = tx.send(());
        },
    )
    .unwrap();
    let mailbox = w.mailbox();
    drop(w);
    loop {
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        if mailbox.drain().notifications.iter().any(|n| {
            matches!(
                n,
                Notification::Stopped {
                    panicked: false,
                    ..
                }
            )
        }) {
            break;
        }
    }
    assert_eq!(observed.load(Ordering::SeqCst), 4);
}

#[test]
fn scroll_coalesce_merges_only_contiguous_tail_and_reserves_settlement() {
    let h = harness(5, true, Seed::None);
    let scroll_ev = |node: u32, offset: &str| {
        let value = offset.as_bytes().to_vec();
        Event::Observed {
            record: Observation {
                session: 1,
                revision: 1,
                generation: 1,
                node,
                node_generation: 1,
                interaction: 0,
                kind: Observed::Scroll as u32,
                phase: Phase::Changed as u32,
                value_offset: 0,
                value_count: value.len() as u32,
            },
            value,
        }
    };
    // Block the worker thread on a slow event so queued events accumulate deterministically.
    h.worker.post(Event::Press { node: 99 }).unwrap();
    h.entered.recv_timeout(Duration::from_secs(2)).unwrap();

    // Two contiguous scrolls for node 7 coalesce into the latest offset (200), keeping one slot.
    let s1 = h.worker.post_scroll_coalesced(scroll_ev(7, "100")).unwrap();
    let s2 = h.worker.post_scroll_coalesced(scroll_ev(7, "200")).unwrap();
    assert_eq!(s1, s2, "contiguous tail scrolls must coalesce in place");

    // An intervening Press breaks contiguity: the next scroll for node 7 must NOT merge across it.
    h.worker
        .post_reserving_slot(Event::Press { node: 5 })
        .unwrap();
    let s3 = h.worker.post_scroll_coalesced(scroll_ev(7, "300")).unwrap();
    assert_ne!(s3, s2, "must never coalesce across an intervening Press");

    // Settlement slot stays available even at the reserved capacity limit.
    h.worker.acknowledge(ack(1)).unwrap();

    h.release.send(()).unwrap();
    barrier(&h.worker);
    let got: Vec<String> = h.log.try_iter().collect();
    assert_eq!(got.len(), 5);
    assert!(
        got[1].contains("[50, 48, 48]"),
        "expected coalesced 200: {}",
        got[1]
    );
    assert!(
        got[2].contains("Press { node: 5 }"),
        "expected Press in order: {}",
        got[2]
    );
    assert!(
        got[3].contains("[51, 48, 48]"),
        "expected post-Press 300: {}",
        got[3]
    );
    assert_eq!(got[4], "ack 1");
}
