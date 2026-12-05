#![allow(unexpected_cfgs)]

use super::*;
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Weak,
};

const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 1024.,
    height: 768.,
    font: 16.,
};

const CANCEL_NODE: u32 = 1;
const OBSERVE_NODE: u32 = 2;

struct TimedQueueEngine {
    armed: bool,
    fired_later: bool,
    now_ms: f64,
    construction: Construction,
    on_tick: Option<Box<dyn FnOnce()>>,
    clock: Option<Box<dyn FnMut() -> f64>>,
    queue: VecDeque<(Event, Option<f64>)>,
    turns: Vec<Turn>,
}

impl TimedQueueEngine {
    fn new(on_tick: Box<dyn FnOnce()>) -> Self {
        let mut epoch = reply_authority::ReplyEpoch::default();
        let construction = epoch.construction(7);
        Self {
            armed: true,
            fired_later: false,
            now_ms: 0.,
            construction,
            on_tick: Some(on_tick),
            clock: None,
            queue: VecDeque::new(),
            turns: Vec::new(),
        }
    }

    fn post_at(&mut self, event: Event, at: f64) -> Verdict {
        if !at.is_finite() {
            return Verdict::AppRefused;
        }
        self.queue.push_back((event, Some(at)));
        Verdict::Queued
    }

    fn clock_turn(&mut self, scheduled_ms: f64) {
        let arm = ArmedDeadline {
            time: Deadline {
                at_ms: scheduled_ms,
                now_ms: scheduled_ms,
                tolerance_ms: 0.,
            },
            construction: self.construction,
            owner: 1,
        };
        let firing = ClockFiring {
            arm,
            now_ms: scheduled_ms,
            step: Some(ClockStep {
                scheduled_ms: Some(scheduled_ms),
                by_ms: scheduled_ms,
            }),
            live: None,
            arrival: None,
        };
        self.turns.push(Turn {
            index: self.turns.len() as u64,
            cause: Cause::ClockFired(Box::new(firing)),
            reads: Vec::new(),
            writes: Vec::new(),
            verdict: Verdict::Accepted,
            released: Vec::new(),
            cancelled: Vec::new(),
            url: "/".into(),
            arrival: None,
        });
    }

    fn fire_due_before(&mut self, limit_ms: f64) {
        if self.armed && !self.fired_later && limit_ms >= 5. {
            self.fired_later = true;
            self.clock_turn(5.);
        }
    }
}

impl Engine for TimedQueueEngine {
    type Capability = ();

    fn info(_: &()) -> CapabilityInfo {
        CapabilityInfo {
            ticket: 0,
            session: 7,
            generation: 1,
            owner: 1,
            kind: Kind::OneShot,
        }
    }

    fn post(&mut self, event: Event) -> Verdict {
        self.queue.push_back((event, None));
        Verdict::Queued
    }

    fn run(&mut self) -> Verdict {
        let Some((event, stamped)) = self.queue.pop_front() else {
            return Verdict::Idle;
        };
        let observed = self.clock.as_mut().map(|sample| sample());
        match event {
            Event::Clock { .. } => {
                if let Some(cb) = self.on_tick.take() {
                    cb();
                }
                if let Some(sample) = self.clock.as_mut() {
                    self.now_ms = self.now_ms.max(sample());
                }
                self.clock_turn(1.);
                Verdict::Accepted
            }
            Event::Press { node } => {
                let effective = stamped.or(observed).unwrap_or(0.);
                let arrival = observed.map(|obs| {
                    let ingress = stamped.unwrap_or(obs).max(self.now_ms);
                    Arrival::try_from(ingress)
                        .unwrap()
                        .with_observation(obs)
                        .unwrap()
                });
                if stamped.is_some() {
                    self.fire_due_before(effective);
                }
                if node == CANCEL_NODE {
                    self.armed = false;
                }
                if node == OBSERVE_NODE {
                    self.fire_due_before(observed.unwrap_or(effective));
                }
                self.turns.push(Turn {
                    index: self.turns.len() as u64,
                    cause: Cause::Event(Event::Press { node }),
                    reads: Vec::new(),
                    writes: Vec::new(),
                    verdict: Verdict::Accepted,
                    released: Vec::new(),
                    cancelled: Vec::new(),
                    url: "/".into(),
                    arrival,
                });
                Verdict::Accepted
            }
            _ => Verdict::Accepted,
        }
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        match question {
            Question::Find { test_id } if test_id == "cancel" => {
                Ok(Answered::Node(Some(CANCEL_NODE)))
            }
            Question::Find { test_id } if test_id == "observe" => {
                Ok(Answered::Node(Some(OBSERVE_NODE)))
            }
            _ => Ok(Answered::Node(None)),
        }
    }

    fn deliver(&mut self, _: &(), _: Reply) -> Verdict {
        Verdict::UnknownCapability
    }

    fn take_work(&mut self) -> Vec<Work<()>> {
        Vec::new()
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        Vec::new()
    }

    fn resize(&mut self, viewport: Viewport) -> Verdict {
        while self.run() != Verdict::Idle {}
        if viewport.width <= 0. || viewport.height <= 0. || viewport.font <= 0. {
            Verdict::AppRefused
        } else {
            Verdict::Accepted
        }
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

    fn turns(&self, from: u64) -> Vec<Turn> {
        self.turns
            .get(usize::try_from(from).unwrap_or(usize::MAX)..)
            .unwrap_or_default()
            .to_vec()
    }
}

impl Deadlines for TimedQueueEngine {
    fn live_clock(&mut self, clock: Box<dyn FnMut() -> f64>) -> Verdict {
        self.clock = Some(clock);
        Verdict::Accepted
    }

    fn deadline(&self) -> Option<Deadline> {
        None
    }

    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        None
    }

    fn post_deadline(&mut self, _: ArmedDeadline, _: f64) -> Verdict {
        Verdict::AppRefused
    }
}

#[test]
fn worker_stamps_a_callback_post_while_the_wake_runs() {
    for rows in [8, 64] {
        callback_post(rows, false, true);
    }
}

#[test]
fn reader_worker_admits_a_stamp_older_than_callback_completion() {
    for rows in [8, 64] {
        callback_post(rows, true, true);
    }
}

#[test]
fn reader_clockless_worker_does_not_order_a_press_after_a_due_timer() {
    for rows in [8, 64] {
        callback_post(rows, true, false);
    }
}

fn callback_post(rows: usize, advance_inside_callback: bool, timed_worker: bool) {
    let time = Arc::new(AtomicU64::new(0));
    let read = time.clone();
    let queued_at = time.clone();
    let completion = time.clone();
    let samples = Arc::new(AtomicU64::new(0));
    let read_at_enqueue = samples.clone();
    let pause = Arc::new(AtomicBool::new(false));
    let pause_on_wake = pause.clone();
    let (worker_tx, worker_rx) = channel::<Weak<Worker<TimedQueueEngine>>>();
    let (paused, after_wake) = channel();
    let (resume, continue_worker) = channel();
    let continue_worker = Mutex::new(continue_worker);
    let construct = move || {
        let handle = worker_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut engine = TimedQueueEngine::new(Box::new(move || {
            handle
                .upgrade()
                .unwrap()
                .post(Event::Press { node: CANCEL_NODE })
                .unwrap();
            if advance_inside_callback {
                completion.store(10, Ordering::Relaxed);
            }
        }));
        assert_eq!(
            engine.live_clock(Box::new(move || read.load(Ordering::Relaxed) as f64)),
            Verdict::Accepted
        );
        assert_eq!(
            engine.post(Event::Clock { by_ms: Some(1.) }),
            Verdict::Queued
        );
        engine
    };
    let wake = move || {
        if pause_on_wake.swap(false, Ordering::Relaxed) {
            paused.send(()).unwrap();
            continue_worker
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
    };
    let sample = move || {
        read_at_enqueue.fetch_add(1, Ordering::Relaxed);
        let reading = queued_at.load(Ordering::Relaxed);
        if reading == u64::MAX {
            f64::NAN
        } else {
            reading as f64
        }
    };
    let worker = Arc::new(
        if timed_worker {
            Worker::start_with_clock(8, construct, wake, sample, |engine, event, at| {
                engine.post_at(event, at)
            })
        } else {
            Worker::start(8, construct, wake)
        }
        .unwrap(),
    );
    worker_tx.send(Arc::downgrade(&worker)).unwrap();
    let initial = worker.turns(0).unwrap().len() as u64;
    worker.drain();
    let started = Instant::now();
    time.store(1, Ordering::Relaxed);
    pause.store(true, Ordering::Relaxed);
    let resize = worker
        .resize(Viewport {
            width: 0.,
            ..DEFAULT_VIEWPORT
        })
        .unwrap();
    after_wake.recv_timeout(Duration::from_secs(5)).unwrap();
    let after_first = worker.drain();
    assert!(
        matches!(after_first.notifications.as_slice(), [Notification::Verdict { sequence, verdict: Verdict::AppRefused }] if *sequence == resize),
        "{:?}",
        after_first.notifications
    );
    time.store(10, Ordering::Relaxed);
    resume.send(()).unwrap();
    let turns = worker.turns(initial).unwrap();
    let order: Vec<_> = turns
        .iter()
        .map(|turn| match &turn.cause {
            Cause::ClockFired(firing) => firing.step.unwrap().scheduled_ms.unwrap(),
            Cause::Event(Event::Press { .. }) => -1.,
            cause => panic!("unexpected turn {cause:?}"),
        })
        .collect();
    let after_press = worker.drain();
    println!(
        "{rows} retained rows, timed worker={timed_worker}: {order:?}; {:?}",
        after_press.notifications
    );
    if advance_inside_callback {
        let Answered::Node(Some(node)) = worker
            .sync(Question::Find {
                test_id: "observe".into(),
            })
            .unwrap()
        else {
            panic!("missing observation button");
        };
        worker.post(Event::Press { node }).unwrap();
        let settled = worker.turns(initial).unwrap();
        let fired: Vec<_> = settled
            .iter()
            .filter_map(|turn| match &turn.cause {
                Cause::ClockFired(firing) => firing.step.unwrap().scheduled_ms,
                _ => None,
            })
            .collect();
        println!("scheduled firings after driving the worker again: {fired:?}");
        assert_eq!(fired, [1.]);
    }
    assert_eq!(order, [1., -1.]);
    let press = turns.last().unwrap();
    assert_eq!(
        press.arrival.map(|a| (a.ms(), a.observed_ms())),
        Some((if advance_inside_callback { 10. } else { 1. }, Some(10.)))
    );
    assert_eq!(press.verdict, Verdict::Accepted);
    assert_eq!(
        samples.load(Ordering::Relaxed),
        u64::from(timed_worker) * (1 + u64::from(advance_inside_callback))
    );
    println!(
        "{rows} retained rows: {} worker clock reads for {} posts, callback and press in {:?}",
        samples.load(Ordering::Relaxed),
        1 + u64::from(advance_inside_callback),
        started.elapsed()
    );
    if advance_inside_callback {
        return;
    }
    let Cause::Event(Event::Press { node }) = press.cause else {
        unreachable!()
    };
    time.store(u64::MAX, Ordering::Relaxed);
    assert_eq!(worker.post(Event::Press { node }), Err(Verdict::AppRefused));
    assert_eq!(worker.turns(initial).unwrap(), turns);
}
