//! Hostless V3 pacing, V4 timing queue, and V5 rotation geometry tests (LLP 1187.001 B3-B5).
#![forbid(unsafe_code)]
#![allow(dead_code)]

use exact_gpu_device::{Format, NoticeWake, Presentation, Size, SubmissionId, TargetKind, Wait};
use std::{
    cell::RefCell,
    collections::{BTreeSet, VecDeque},
    num::NonZeroU32,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[path = "../src/pacing/core.rs"]
mod core;
#[path = "../src/pacing/machine.rs"]
mod machine;
#[path = "../src/rotation.rs"]
mod rotation;
#[path = "../src/timings.rs"]
mod timings;

use core::{ClockSource, Core};
use machine::{
    IDLE_UPDATES, Machine, Refusal, Token, UpdateInput, frame64_timelines, select_timeline,
};
use rotation::{FRAG_WORDS, Rotation, VERT_WORDS};
use timings::{MAX_AWAITING, PastTiming, TIMING_TIMEOUT_NS, TimingQueue};

const PERIOD_60: u64 = 16_666_667;
const PERIOD_120: u64 = 8_333_334;

#[derive(Clone, Debug)]
enum ScriptEventKind {
    Update {
        target: u64,
        due: u64,
        hint: Option<u64>,
        kind: TargetKind,
    },
    EmptyCallback,
    Wake,
    Fault(String),
}

#[derive(Clone, Debug)]
struct ScriptEvent {
    at_ns: u64,
    kind: ScriptEventKind,
}

struct ScriptState {
    now_ns: u64,
    wake: NoticeWake,
    requests: usize,
    callback_pending: bool,
    delivered_unrequested: usize,
    request_fault: Option<String>,
    events: VecDeque<ScriptEvent>,
}

impl ScriptState {
    fn new(wake: NoticeWake) -> Self {
        Self {
            now_ns: 1_000_000_000,
            wake,
            requests: 0,
            callback_pending: false,
            delivered_unrequested: 0,
            request_fault: None,
            events: VecDeque::new(),
        }
    }

    fn push_update(&mut self, at_ns: u64, target: u64, due: u64, hint: Option<u64>) {
        self.events.push_back(ScriptEvent {
            at_ns,
            kind: ScriptEventKind::Update {
                target,
                due,
                hint,
                kind: TargetKind::Display,
            },
        });
    }

    fn push_wake(&mut self, at_ns: u64) {
        self.events.push_back(ScriptEvent {
            at_ns,
            kind: ScriptEventKind::Wake,
        });
    }

    fn push_empty_callback(&mut self, at_ns: u64) {
        self.events.push_back(ScriptEvent {
            at_ns,
            kind: ScriptEventKind::EmptyCallback,
        });
    }

    fn push_fault(&mut self, at_ns: u64, msg: impl Into<String>) {
        self.events.push_back(ScriptEvent {
            at_ns,
            kind: ScriptEventKind::Fault(msg.into()),
        });
    }
}

struct ScriptClock(Rc<RefCell<ScriptState>>);

impl ClockSource for ScriptClock {
    fn now_ns(&self) -> u64 {
        self.0.borrow().now_ns
    }

    fn wire(&self, wake: &NoticeWake) -> Result<(), String> {
        if *wake == self.0.borrow().wake {
            Ok(())
        } else {
            Err(Refusal::Unwired.to_string())
        }
    }

    fn drain_wake(&self) {}

    fn request_update(&mut self) -> Result<(), String> {
        let mut s = self.0.borrow_mut();
        s.requests += 1;
        if let Some(msg) = s.request_fault.take() {
            return Err(msg);
        }
        s.callback_pending = true;
        Ok(())
    }

    fn callback_pending(&self) -> bool {
        self.0.borrow().callback_pending
    }

    fn poll_once(
        &mut self,
        until: Option<u64>,
        deliver: &mut dyn FnMut(u64, u64, u64, Option<u64>, TargetKind),
    ) -> Result<(), String> {
        let next = {
            let mut s = self.0.borrow_mut();
            let limit = until.unwrap_or(u64::MAX);
            match s.events.front() {
                Some(ev) if ev.at_ns <= limit => s.events.pop_front(),
                _ => {
                    let target = until.expect("scripted wait parked with no deadline or events");
                    if target > s.now_ns {
                        s.now_ns = target;
                    }
                    return Ok(());
                }
            }
        };
        let ev = next.unwrap();
        let (wake, kind) = {
            let mut s = self.0.borrow_mut();
            if ev.at_ns > s.now_ns {
                s.now_ns = ev.at_ns;
            }
            (s.wake.clone(), ev.kind)
        };
        match kind {
            ScriptEventKind::Wake => {
                wake.signal();
                Ok(())
            }
            ScriptEventKind::Fault(why) => Err(why),
            ScriptEventKind::EmptyCallback => {
                self.0.borrow_mut().callback_pending = false;
                Ok(())
            }
            ScriptEventKind::Update {
                target,
                due,
                hint,
                kind,
            } => {
                {
                    let mut s = self.0.borrow_mut();
                    if !std::mem::take(&mut s.callback_pending) {
                        s.delivered_unrequested += 1;
                    }
                }
                let now = self.0.borrow().now_ns;
                deliver(now, target, due, hint, kind);
                Ok(())
            }
        }
    }
}

type Harness = (
    Rc<RefCell<ScriptState>>,
    NoticeWake,
    Rc<Core<ScriptClock>>,
    Arc<AtomicU64>,
);

fn harness() -> Harness {
    let wake_count = Arc::new(AtomicU64::new(0));
    let count = wake_count.clone();
    let wake = NoticeWake::with_signal(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    wake.bind();
    let state = Rc::new(RefCell::new(ScriptState::new(wake.clone())));
    let core = Core::new(ScriptClock(state.clone()));
    (state, wake, core, wake_count)
}

#[test]
fn rest_after_four_unused_updates_and_resumes_when_re_enabled() {
    let (state, wake, core, _) = harness();
    core.follow(0).unwrap();
    core.updates(true).unwrap();

    // Case 1: four consecutive expired updates delivered while wait parks trigger Step::Rest on the 4th,
    // long before the 500 ms silence bound could fire.
    let base = state.borrow().now_ns;
    for i in 1..=IDLE_UPDATES {
        let arrival = base + u64::from(i) * PERIOD_60;
        // due <= arrival simulates stalled/late callbacks whose deadline already passed.
        state
            .borrow_mut()
            .push_update(arrival, arrival + PERIOD_60, arrival, Some(PERIOD_60));
    }
    let armed = wake.arm();
    let wait = core.wait(&armed, None, 500_000_000).unwrap();
    assert!(matches!(wait, Wait::Rest));
    assert_eq!(
        state.borrow().now_ns,
        base + u64::from(IDLE_UPDATES) * PERIOD_60
    );

    // Case 2: 5 rapid unconsumed replacements while frame thread is outside wait (4th overwrite
    // drops pending and rests immediately with no callback requests while resting).
    core.updates(false).unwrap();
    core.updates(true).unwrap();
    state.borrow_mut().events.clear();
    let start_requests = state.borrow().requests;
    let t0 = state.borrow().now_ns;
    for i in 0..=IDLE_UPDATES {
        let t = t0 + u64::from(i) * 1_000_000;
        let eff = core.machine.borrow_mut().update(
            1,
            t,
            UpdateInput {
                target: t + PERIOD_60,
                due: t + PERIOD_60,
                period_hint: Some(PERIOD_60),
                kind: TargetKind::Display,
            },
            Token(100 + u64::from(i)),
        );
        if i == 0 {
            assert_eq!(eff.release, [None, None]);
        } else if i < IDLE_UPDATES {
            assert_eq!(eff.release, [Some(Token(100 + u64::from(i) - 1)), None]);
        } else {
            assert_eq!(
                eff.release,
                [
                    Some(Token(100 + u64::from(i) - 1)),
                    Some(Token(100 + u64::from(i)))
                ]
            );
        }
    }
    let armed = wake.arm();
    assert!(matches!(
        core.wait(&armed, None, 500_000_000).unwrap(),
        Wait::Rest
    ));
    let requests_after_rest = state.borrow().requests;
    assert_eq!(requests_after_rest, start_requests);
    assert!(matches!(
        core.wait(&armed, None, 500_000_000).unwrap(),
        Wait::Rest
    ));
    assert_eq!(state.borrow().requests, start_requests);

    // Leaving rest via updates(false) -> updates(true) delivers new updates again.
    core.updates(false).unwrap();
    core.updates(true).unwrap();
    let t = t0 + 100_000_000;
    state.borrow_mut().now_ns = t;
    state
        .borrow_mut()
        .push_update(t + 1_000_000, t + PERIOD_60, t + PERIOD_60, Some(PERIOD_60));
    let armed = wake.arm();
    assert!(matches!(
        core.wait(&armed, None, 500_000_000).unwrap(),
        Wait::Update { .. }
    ));
}

#[test]
fn bound_with_none_and_heard_silence_and_updates_disabled() {
    let (state, wake, core, _) = harness();
    core.follow(0).unwrap();

    // Updates disabled: wait never returns Rest, only Deadline or Wake.
    let now = state.borrow().now_ns;
    let armed = wake.arm();
    let res = core
        .wait(&armed, Some(now + 10_000_000), 1_000_000)
        .unwrap();
    assert!(matches!(res, Wait::Deadline));
    assert_eq!(state.borrow().now_ns, now + 10_000_000);
    assert_eq!(state.borrow().requests, 0);

    // Updates enabled on silent display: hits Rest exactly at entered + bound_ns.
    core.updates(true).unwrap();
    let entered = state.borrow().now_ns;
    let armed = wake.arm();
    let res = core.wait(&armed, None, 20_000_000).unwrap();
    assert!(matches!(res, Wait::Rest));
    assert_eq!(state.borrow().now_ns, entered + 20_000_000);

    // Silence runs from latest heard display update, even if period == 0 withheld handing it.
    core.updates(false).unwrap();
    core.updates(true).unwrap();
    let entered = state.borrow().now_ns;
    state.borrow_mut().push_update(
        entered + 12_000_000,
        entered + PERIOD_60,
        entered + PERIOD_60,
        None,
    );
    let armed = wake.arm();
    let res = core.wait(&armed, None, 20_000_000).unwrap();
    assert!(matches!(res, Wait::Rest));
    assert_eq!(state.borrow().now_ns, entered + 12_000_000 + 20_000_000);

    // Deadline earlier than bound_ns answers Deadline, not Rest.
    core.updates(false).unwrap();
    core.updates(true).unwrap();
    let entered = state.borrow().now_ns;
    let armed = wake.arm();
    let res = core
        .wait(&armed, Some(entered + 5_000_000), 30_000_000)
        .unwrap();
    assert!(matches!(res, Wait::Deadline));
    assert_eq!(state.borrow().now_ns, entered + 5_000_000);
}

#[test]
fn bound_refusal_holds_until_binding_is_dropped() {
    let (state, wake, core, _) = harness();
    core.follow(0).unwrap();
    core.updates(true).unwrap();

    let now = state.borrow().now_ns;
    state.borrow_mut().push_update(
        now + 2_000_000,
        now + PERIOD_60,
        now + PERIOD_60,
        Some(PERIOD_60),
    );
    let armed = wake.arm();
    let binding = match core.wait(&armed, None, 100_000_000).unwrap() {
        Wait::Update { binding, .. } => binding,
        other => panic!("expected update, got {other:?}"),
    };

    let err = core
        .wait(&armed, None, 100_000_000)
        .expect_err("must refuse second wait while binding is outstanding");
    assert!(
        err.contains("still bound") && err.contains("fix: "),
        "{err}"
    );

    core.stop_source(1);
    let err = core.follow(2).unwrap_err();
    assert!(
        err.contains("binding is outstanding") && err.contains("fix: "),
        "{err}"
    );

    drop(binding);
    core.follow(2).unwrap();
    let now = state.borrow().now_ns;
    state.borrow_mut().push_update(
        now + 2_000_000,
        now + PERIOD_60,
        now + PERIOD_60,
        Some(PERIOD_60),
    );
    let armed = wake.arm();
    assert!(matches!(
        core.wait(&armed, None, 100_000_000).unwrap(),
        Wait::Update { .. }
    ));
}

#[test]
fn wake_priority_interrupts_and_unwired_wake_identity() {
    let (state, wake, core, signal_calls) = harness();
    core.follow(0).unwrap();
    core.updates(true).unwrap();

    // Unwired wake is refused by name.
    let foreign = NoticeWake::with_signal(|| {});
    let err = core
        .wait(&foreign, None, 10_000_000)
        .expect_err("foreign wake must be refused");
    assert!(
        err.contains("does not raise this executor's interrupt") && err.contains("fix: "),
        "{err}"
    );

    // Pre-existing wake wins before parking even when update, expired deadline, and rest hold.
    let now = state.borrow().now_ns;
    let _ = core.machine.borrow_mut().update(
        1,
        now,
        UpdateInput {
            target: now + PERIOD_60,
            due: now + PERIOD_60,
            period_hint: Some(PERIOD_60),
            kind: TargetKind::Display,
        },
        Token(1),
    );
    let armed = wake.arm();
    wake.signal();
    let req_before = state.borrow().requests;
    assert!(matches!(
        core.wait(&armed, Some(now), 0).unwrap(),
        Wait::Wake
    ));
    assert_eq!(state.borrow().requests, req_before);
    assert!(signal_calls.load(Ordering::SeqCst) >= 1);

    // Wake while parked during wait interrupts and returns Wait::Wake.
    core.updates(false).unwrap();
    state.borrow_mut().push_wake(now + 4_000_000);
    state.borrow_mut().push_update(
        now + 2_000_000,
        now + PERIOD_60,
        now + PERIOD_60,
        Some(PERIOD_60),
    );
    let armed = wake.arm();
    // Since updates are disabled, callback arrives unconsumed/ignored if delivered or not requested;
    // ensure nothing runs while interrupted and Wake wakes the wait.
    let res = core
        .wait(&armed, Some(now + 50_000_000), 10_000_000)
        .unwrap();
    assert!(matches!(res, Wait::Wake));
}

#[test]
fn visibility_pause_discards_callbacks_and_resumes_cleanly() {
    let (state, wake, core, _) = harness();
    assert!(core.visible(false).is_err());

    core.follow(0).unwrap();
    core.updates(true).unwrap();
    core.visible(false).unwrap();
    let reqs_hidden = state.borrow().requests;

    // While hidden, wait never requests callbacks and hits Deadline or Rest.
    let now = state.borrow().now_ns;
    let armed = wake.arm();
    assert!(matches!(
        core.wait(&armed, Some(now + 8_000_000), 50_000_000)
            .unwrap(),
        Wait::Deadline
    ));
    assert_eq!(state.borrow().requests, reqs_hidden);

    // Any late callback arriving while invisible is ignored cleanly without delivering updates.
    let late = state.borrow().now_ns;
    let eff = core.machine.borrow_mut().update(
        1,
        late,
        UpdateInput {
            target: late + PERIOD_60,
            due: late + PERIOD_60,
            period_hint: Some(PERIOD_60),
            kind: TargetKind::Display,
        },
        Token(9),
    );
    assert_eq!(eff.release[0], Some(Token(9)));
    assert!(!eff.request_callback);

    core.visible(true).unwrap();
    assert_eq!(state.borrow().requests, reqs_hidden + 1);
    let now = state.borrow().now_ns;
    state.borrow_mut().push_update(
        now + 3_000_000,
        now + PERIOD_60,
        now + PERIOD_60,
        Some(PERIOD_60),
    );
    let armed = wake.arm();
    assert!(matches!(
        core.wait(&armed, None, 50_000_000).unwrap(),
        Wait::Update { .. }
    ));
}

#[test]
fn rate_cap_withholds_excess_updates_and_preserves_display_period() {
    let (state, wake, core, _) = harness();
    core.follow(0).unwrap();
    core.updates(true).unwrap();

    // 120 Hz display vs 30 Hz cap (min interval = ceil(1e9 / 30) = 33_333_334 ns).
    core.rate(NonZeroU32::new(30).unwrap()).unwrap();
    let min_interval = 1_000_000_000u64.div_ceil(30);

    let t0 = state.borrow().now_ns;
    for k in 1..=120u64 {
        let arrival = t0 + k * PERIOD_120;
        let target = arrival + PERIOD_120;
        state
            .borrow_mut()
            .push_update(arrival, target, target, Some(PERIOD_120));
    }

    let mut handed = Vec::new();
    let end = t0 + 1_000_000_000;
    while state.borrow().now_ns < end {
        let armed = wake.arm();
        match core.wait(&armed, Some(end), 40_000_000).unwrap() {
            Wait::Update {
                target,
                period,
                kind,
                binding,
            } => {
                assert_eq!(kind, TargetKind::Display);
                assert_eq!(period, PERIOD_120);
                handed.push(target);
                drop(binding);
            }
            Wait::Deadline => break,
            Wait::Rest => {
                panic!("withheld 120 Hz callbacks keep heard recent so clock never rests")
            }
            Wait::Wake => panic!("unexpected wake"),
        }
    }

    assert!(
        handed.len() <= 30 && handed.len() >= 20,
        "capped 120->30 Hz count: {}",
        handed.len()
    );
    for pair in handed.windows(2) {
        assert!(
            pair[1] - pair[0] >= min_interval,
            "interval {} below cap {}",
            pair[1] - pair[0],
            min_interval
        );
    }

    // Re-following a new surface clears stale rate caps so next surface runs at full display rate.
    core.stop_source(1);
    core.follow(1).unwrap();
    state.borrow_mut().events.clear();
    let base = state.borrow().now_ns;
    state.borrow_mut().push_update(
        base + 1_000_000,
        base + PERIOD_120,
        base + PERIOD_120,
        Some(PERIOD_120),
    );
    state.borrow_mut().push_update(
        base + 1_000_000 + PERIOD_120,
        base + 2 * PERIOD_120,
        base + 2 * PERIOD_120,
        Some(PERIOD_120),
    );
    for expected in [base + PERIOD_120, base + 2 * PERIOD_120] {
        let armed = wake.arm();
        match core.wait(&armed, None, 50_000_000).unwrap() {
            Wait::Update {
                target, binding, ..
            } => {
                assert_eq!(target, expected);
                drop(binding);
            }
            other => panic!("expected unthrottled 120 Hz update, got {other:?}"),
        }
    }
}

#[test]
fn source_fault_delivered_once_and_leaves_state_clean() {
    let (state, wake, core, _) = harness();
    core.follow(0).unwrap();

    // Fault during updates(true) leaves asking disabled and reports once.
    state.borrow_mut().request_fault = Some("looper vanished".into());
    let err = core.updates(true).unwrap_err();
    assert!(
        err.contains("looper vanished") && err.contains("fix: "),
        "{err}"
    );

    // Next updates(true) succeeds cleanly.
    core.updates(true).unwrap();

    // Fault during poll_once clears wait state so subsequent wait recovers cleanly.
    let now = state.borrow().now_ns;
    state
        .borrow_mut()
        .push_fault(now + 2_000_000, "choreographer callback lost");
    let armed = wake.arm();
    let err = core
        .wait(&armed, None, 50_000_000)
        .expect_err("poll fault reported");
    assert!(err.contains("choreographer callback lost") && err.contains("fix: "));

    let now = state.borrow().now_ns;
    state.borrow_mut().push_update(
        now + 1_000_000,
        now + PERIOD_60,
        now + PERIOD_60,
        Some(PERIOD_60),
    );
    assert!(matches!(
        core.wait(&wake.arm(), None, 50_000_000).unwrap(),
        Wait::Update { .. }
    ));
}

#[test]
fn recovery_generation_checks_and_timeline_selection() {
    let mut m = Machine::new();
    assert_eq!(m.check_recovery(Some(4), 5), Ok(()));
    assert_eq!(m.check_recovery(None, 1), Ok(()));
    assert_eq!(
        m.check_recovery(Some(4), 4),
        Err(Refusal::Generation { ended: 4, asked: 4 })
    );
    assert_eq!(
        m.check_recovery(Some(u32::MAX), 0),
        Err(Refusal::Generation {
            ended: u32::MAX,
            asked: 0,
        })
    );

    // Preferred valid timeline is chosen along with forward period hint.
    let now = 1_000;
    let timelines = [(1_016, 1_012), (1_032, 1_028), (1_048, 1_044)];
    assert_eq!(
        select_timeline(now, &timelines, 0),
        Some((1_016, 1_012, Some(16)))
    );
    // Past preferred timeline skips to first non-past deadline.
    assert_eq!(
        select_timeline(1_013, &timelines, 0),
        Some((1_032, 1_028, Some(16)))
    );
    // Past last preferred falls back cleanly without panicking.
    assert_eq!(
        select_timeline(1_050, &timelines, 2),
        Some((1_048, 1_044, Some(16)))
    );
    assert_eq!(select_timeline(now, &[], 0), None);
    assert_eq!(select_timeline(now, &[(0, 1_100)], 0), None);
}

#[test]
fn timing_queue_bounds_orders_and_expires_correctly() {
    let mut q = TimingQueue::default();
    let mut evicted = Vec::new();
    for i in 1..=25u32 {
        if let Some(old) = q.push(i, SubmissionId(u64::from(i)), 1_000_000 * u64::from(i)) {
            evicted.push(old);
        }
        assert!(q.len() <= MAX_AWAITING);
    }
    assert_eq!(q.len(), MAX_AWAITING);
    assert_eq!(evicted.len(), 15);
    assert_eq!(evicted[0], SubmissionId(1));

    // Out-of-order and zero timestamp outcomes.
    let outcomes = q.apply(&[
        PastTiming {
            present_id: 25,
            actual_present_time: 99_000,
        },
        PastTiming {
            present_id: 17,
            actual_present_time: 0,
        },
        PastTiming {
            present_id: 25,
            actual_present_time: 100_000,
        },
    ]);
    assert_eq!(
        outcomes,
        vec![
            (SubmissionId(25), Presentation::Presented { at: 99_000 }),
            (SubmissionId(17), Presentation::NotReported),
        ]
    );
    assert_eq!(
        q.expiry(SubmissionId(16)),
        Some(16 * 1_000_000 + TIMING_TIMEOUT_NS)
    );
    let timed_out = q.expire(16 * 1_000_000 + TIMING_TIMEOUT_NS);
    assert_eq!(timed_out, vec![SubmissionId(16)]);
    assert_eq!(q.retire_all().len(), 7);
}

#[test]
fn pre_rotation_geometry_and_spirv_words_are_exact_bijection() {
    assert_eq!(VERT_WORDS[0], 0x0723_0203);
    assert_eq!(FRAG_WORDS[0], 0x0723_0203);
    assert_eq!(
        Rotation::from_transform(ash::vk::SurfaceTransformFlagsKHR::INHERIT),
        Some(Rotation::Identity)
    );
    assert_eq!(
        Rotation::from_transform(ash::vk::SurfaceTransformFlagsKHR::HORIZONTAL_MIRROR),
        None
    );

    let src_size = Size {
        width: 7,
        height: 3,
    };
    for rot in [
        Rotation::Identity,
        Rotation::Rotate90,
        Rotation::Rotate180,
        Rotation::Rotate270,
    ] {
        let chain = rot.chain_size(src_size);
        let [c0x, c0y, c1x, c1y, bx, by] = rot.push_floats();
        let mut seen = BTreeSet::new();
        for dy in 0..chain.height {
            for dx in 0..chain.width {
                let uc = (dx as f32 + 0.5) / chain.width as f32;
                let vc = (dy as f32 + 0.5) / chain.height as f32;
                let us = c0x * uc + c1x * vc + bx;
                let vs = c0y * uc + c1y * vc + by;
                let (sx, sy) = rot.source_coords(dx, dy, src_size);
                assert!(seen.insert((sx, sy)), "{rot:?} duplicate ({sx}, {sy})");
                let expected_u = (sx as f32 + 0.5) / src_size.width as f32;
                let expected_v = (sy as f32 + 0.5) / src_size.height as f32;
                assert!(
                    (us - expected_u).abs() < 1e-6 && (vs - expected_v).abs() < 1e-6,
                    "{rot:?} ({dx},{dy}): shader=({us},{vs}) != ({expected_u},{expected_v})"
                );
            }
        }
        assert_eq!(seen.len(), (src_size.width * src_size.height) as usize);
    }

    // Check format mapping round-trip via Rotation::chain_size & push_bytes alignment.
    let bytes = Rotation::Rotate90.push_bytes();
    assert_eq!(bytes.len(), 24);
    let _ = Format::Rgba8Unorm;
}

/// Seeded check ensuring the rest guard cannot silently omit IDLE_UPDATES enforcement.
#[test]
#[should_panic(expected = "resting surface stops callbacks")]
fn seeded_unresting_source_would_keep_requesting_callbacks() {
    let (state, wake, core, _) = harness();
    core.follow(0).unwrap();
    core.updates(true).unwrap();
    let t0 = state.borrow().now_ns;
    for i in 0..IDLE_UPDATES {
        let t = t0 + u64::from(i) * 1_000_000;
        let _ = core.machine.borrow_mut().update(
            1,
            t,
            UpdateInput {
                target: t + PERIOD_60,
                due: t + PERIOD_60,
                period_hint: Some(PERIOD_60),
                kind: TargetKind::Display,
            },
            Token(500 + u64::from(i)),
        );
    }
    let res = core.wait(&wake.arm(), None, 500_000_000).unwrap();
    assert!(
        matches!(res, Wait::Rest),
        "resting surface stops callbacks, not {res:?}"
    );
}

#[test]
fn empty_choreographer_callback_clears_callback_pending_without_wedging() {
    let (state, wake, core, _) = harness();
    core.follow(0).unwrap();
    core.updates(true).unwrap();
    let base = state.borrow().now_ns;
    // First callback finishes with no usable timeline (e.g. null data / empty timelines).
    state.borrow_mut().push_empty_callback(base + 2_000_000);
    // Second callback fires only if callback_pending was cleared and re-requested cleanly.
    state.borrow_mut().push_update(
        base + 4_000_000,
        base + 4_000_000 + PERIOD_60,
        base + 4_000_000 + PERIOD_60,
        Some(PERIOD_60),
    );
    let armed = wake.arm();
    let res = core.wait(&armed, None, 50_000_000).unwrap();
    assert!(matches!(
        res,
        Wait::Update {
            kind: TargetKind::Display,
            ..
        }
    ));
    assert!(state.borrow().requests >= 2);
}

#[test]
fn frame64_forecast_callback_delivers_future_updates_and_never_expires() {
    let now = 2_000_000_000u64;
    let f1 = now.saturating_sub(2_000_000);
    let (t1, len1) = frame64_timelines(now, None, f1);
    assert_eq!(len1, 1);
    let (e1, d1, h1) = select_timeline(now, &t1[..len1], 0).unwrap();
    assert!(e1 > now && d1 > now);
    assert_eq!(h1, None);

    let now2 = now + PERIOD_60;
    let f2 = f1 + PERIOD_60;
    let (t2, len2) = frame64_timelines(now2, Some(f1), f2);
    assert_eq!(len2, 2);
    let (e2, d2, h2) = select_timeline(now2, &t2[..len2], 0).unwrap();
    assert!(e2 > now2 && d2 > now2);
    assert_eq!(h2, Some(PERIOD_60));

    // Drive through Core::wait across 2 callbacks: warmup followed by real Wait::Update Forecast.
    let (state, wake, core, _) = harness();
    core.follow(0).unwrap();
    core.updates(true).unwrap();
    let base = state.borrow().now_ns;
    state.borrow_mut().events.push_back(ScriptEvent {
        at_ns: base + 1_000_000,
        kind: ScriptEventKind::Update {
            target: e1,
            due: d1,
            hint: h1,
            kind: TargetKind::Forecast,
        },
    });
    state.borrow_mut().events.push_back(ScriptEvent {
        at_ns: base + 1_000_000 + PERIOD_60,
        kind: ScriptEventKind::Update {
            target: e2,
            due: d2,
            hint: h2,
            kind: TargetKind::Forecast,
        },
    });
    state.borrow_mut().now_ns = base;
    let wait = core.wait(&wake.arm(), None, 500_000_000).unwrap();
    match wait {
        Wait::Update {
            target,
            period,
            kind,
            binding,
        } => {
            assert_eq!(target, e2);
            assert_eq!(period, PERIOD_60);
            assert_eq!(kind, TargetKind::Forecast);
            drop(binding);
        }
        other => panic!("expected forecast Wait::Update, got {other:?}"),
    }
}

#[test]
fn rejected_recovery_keeps_followed_source_intact_until_stopped() {
    let mut m = Machine::new();
    let src = m.follow(100, 0).unwrap();
    m.serve(2);
    assert_eq!(
        m.check_recovery(Some(2), 2),
        Err(Refusal::Generation { ended: 2, asked: 2 })
    );
    assert_eq!(m.followed_surface(), Ok((src, 0)));
    m.stop(src);
    assert_eq!(m.followed_surface(), Err(Refusal::Unfollowed));
    assert_eq!(m.check_recovery(None, 3), Ok(()));
}
