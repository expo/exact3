#![allow(unexpected_cfgs)]

use super::*;
use exact_core_engine::{CoreEngine, HostInputs};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Weak,
};

const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};

struct CallbackPlatform {
    post: Rc<RefCell<Option<Box<dyn FnOnce()>>>>,
}

impl StyledPlatform for CallbackPlatform {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        if text == "1/0" {
            if let Some(callback) = self.post.borrow_mut().take() {
                callback();
            }
        }
        let size = r.runs[0].style.font_size;
        Metrics {
            width: text.len() as f32 * size,
            height: size,
            baseline: size,
        }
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
    let mut source = r#"component App
  state first = 0
  state second = 0
  state armed = true
  action tick
    first = 1
  action late
    second = second + 1
  action cancel
    armed = false
  action observe
    second = second
  task initial mount
    after(1, tick)
  task later when armed key=1
    after(5, late)
  view
    column
      button "Cancel" testId="cancel" press=cancel
      button "Observe" testId="observe" press=observe
      text `${first}/${second}`
"#
    .to_owned();
    source.push_str(&format!(
        "      for row in range({rows}) key=row\n        text `${{row}}`\n"
    ));
    let plan = contract::compile(&source).unwrap();
    let time = Arc::new(AtomicU64::new(0));
    let read = time.clone();
    let queued_at = time.clone();
    let completion = time.clone();
    let samples = Arc::new(AtomicU64::new(0));
    let read_at_enqueue = samples.clone();
    let pause = Arc::new(AtomicBool::new(false));
    let pause_on_wake = pause.clone();
    let (worker_tx, worker_rx) = channel::<Weak<Worker<CoreEngine>>>();
    let (paused, after_wake) = channel();
    let (resume, continue_worker) = channel();
    let continue_worker = Mutex::new(continue_worker);
    let construct = move || {
        let post: Rc<RefCell<Option<Box<dyn FnOnce()>>>> = Rc::new(RefCell::new(None));
        let mut engine = CoreEngine::new(
            plan,
            7,
            HostInputs {
                viewport: DEFAULT_VIEWPORT,
                platform: Box::new(CallbackPlatform { post: post.clone() }),
                column: exact_kernel_style::style::metrics::column(),
            },
        )
        .unwrap();
        engine.open("/").unwrap();
        let shown = engine.take_revision().unwrap().unwrap().header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(
                shown.session,
                shown.revision,
                shown.generation
            )),
            Verdict::Accepted
        );
        let Answered::Node(Some(node)) = engine
            .sync(Question::Find {
                test_id: "cancel".into(),
            })
            .unwrap()
        else {
            panic!("missing cancel button")
        };
        let handle = worker_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        post.replace(Some(Box::new(move || {
            handle
                .upgrade()
                .unwrap()
                .post(Event::Press { node })
                .unwrap();
            if advance_inside_callback {
                completion.store(10, Ordering::Relaxed);
            }
        })));
        assert_eq!(
            engine.live_clock(Box::new(move || read.load(Ordering::Relaxed) as f64)),
            Verdict::Accepted
        );
        let arm = engine.armed_deadline().unwrap();
        assert_eq!(arm.time.at_ms, 1.);
        assert_eq!(engine.post_deadline(arm, 1.), Verdict::Queued);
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
    // Drain the due work before a refusing resize publishes an actionable verdict.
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
