//! The frame executor as its frame loop drives it, on a real display link: what
//! the loop does is held, and what no host does is refused by name before
//! anything is touched (LLP 1187 D7, LLP 1187.001 B4).
use super::tests::*;
use super::*;
use pacing_tests::SURFACE;
use std::time::{Duration, Instant};

/// The wake is signalled from another thread, and ends a wait of `rig`'s.
fn wakes(rig: &mut Rig, what: &str) {
    let armed = rig.wake.arm();
    let far = rig.wake.clone();
    let signaller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        far.signal();
    });
    let began = Instant::now();
    let deadline = Executor::now() + 2 * SECOND;
    let answer = rig.e.wait(&armed, Some(deadline), SECOND);
    signaller.join().unwrap();
    assert!(
        matches!(answer, Ok(Wait::Wake)) && began.elapsed() < Duration::from_secs(1),
        "{what}: {} after {:?}",
        named(&answer),
        began.elapsed()
    );
}

/// A run loop holds one executor's wake source. A second executor on the
/// thread is refused by name before its source is added, with an interrupt of
/// its own or the first's, and so is one made on another thread with the
/// first's. The first still wakes, and its thread takes another once it ends.
#[test]
fn a_second_executor_on_a_thread_is_refused_and_the_first_still_wakes() {
    let mut first = rig();
    let second = MetalInterrupt::new();
    for interrupt in [second.clone(), first.interrupt.clone()] {
        let refused = Executor::new(Capabilities::default(), &interrupt)
            .map(drop)
            .expect_err("a second executor on the thread");
        assert!(
            refused.contains("already") && refused.contains("fix:"),
            "{refused}"
        );
        wakes(&mut first, "the first executor, after a second was refused");
    }
    let interrupt = first.interrupt.clone();
    let refused = std::thread::spawn(move || {
        Executor::new(Capabilities::default(), &interrupt)
            .map(drop)
            .expect_err("an interrupt that wakes another thread")
    })
    .join()
    .unwrap();
    assert!(
        refused.contains("already wakes a frame thread") && refused.contains("fix:"),
        "{refused}"
    );
    wakes(&mut first, "the first executor, after another thread's");
    drop(first);
    Executor::new(Capabilities::default(), &second).unwrap();
}

/// A surface is one executor's. Another's follow of it is refused by name
/// before a link is made, while the first follows it and once the first has
/// been dropped, until the surface is detached. The first gives its next
/// update and still wakes.
#[test]
fn a_surface_another_executor_follows_is_refused_and_the_first_still_wakes() {
    let Some((mut first, mut d)) = followed() else {
        return;
    };
    first.e.updates(true).unwrap();
    let mut other = unregistered();
    let refused = |other: &mut Executor, d: &mut MetalDevice| {
        let refused = other.follow(d, SURFACE).expect_err("a surface followed");
        assert!(
            refused.contains("another frame executor") && refused.contains("fix:"),
            "{refused}"
        );
        assert!(other.core.machine.borrow().followed().is_none());
        assert_eq!(d.metal_pacing(SURFACE), Some(Pacing::FrameExecutor));
    };
    refused(&mut other, &mut d);
    let (.., binding) = update(&mut first).unwrap();
    drop(binding);
    first.e.updates(false).unwrap();
    wakes(&mut first, "the executor whose surface was offered");
    drop(first);
    refused(&mut other, &mut d);
    d.detach_surface(SURFACE);
}

/// A link that could not be started leaves nothing: its layer is followed at
/// once. One whose own cleanup failed as well holds its layer: the surface
/// keeps its claim, through its detach, and the executor takes neither a
/// follow nor a recovery after it.
#[test]
fn a_start_whose_cleanup_failed_holds_its_layer() {
    if !pacing_tests::runs_here() {
        return;
    }
    for cleans in [true, false] {
        let mut rig = rig();
        let (mut d, layer) = layered();
        let raises: &[&str] = match cleans {
            true => &["schedule display link"],
            false => &["schedule display link", "invalidate display link"],
        };
        let refused = refusing(raises, || rig.e.follow(&mut d, SURFACE));
        let refused = refused.expect_err("a link that could not be started");
        assert!(
            refused.contains("schedule display link") && refused.contains("fix:"),
            "{refused}"
        );
        assert!(rig.e.core.machine.borrow().followed().is_none());
        if cleans {
            rig.e.follow(&mut d, SURFACE).unwrap();
            rig.e.updates(true).unwrap();
            let (.., binding) = update(&mut rig).unwrap();
            drop(binding);
            continue;
        }
        d.detach_surface(SURFACE);
        assert!(
            d.attach_metal_layer(SURFACE, layer, CONFIG).is_err(),
            "the layer of a link that may still hold it was attached"
        );
        d.attach_metal_layer(SURFACE, objc2_quartz_core::CAMetalLayer::new(), CONFIG)
            .unwrap();
        for refused in [
            rig.e.follow(&mut d, SURFACE).unwrap_err(),
            rig.e.recover(Some(d), 2).map(drop).unwrap_err(),
        ] {
            assert!(
                refused.contains("could not be ended") && refused.contains("fix:"),
                "{refused}"
            );
        }
    }
}

/// A dispatcher at rest enters no wait: the completion of what is in flight is
/// told to the wake when its callback learns of it, whatever the frame thread
/// is doing. `plant` is run on the executor with the buffer still to submit.
fn a_completion_is_told_in_no_wait(plant: fn(&Executor)) -> Result<(), String> {
    let mut rig = rig();
    let mut d = rig.e.recover(None, 1)?;
    let armed = rig.wake.arm();
    if let Some(at) = rig.e.poll_by(&d) {
        return Err(format!("a poll time {at} with nothing in flight"));
    }
    plant(&rig.e);
    d.submit(SubmissionId(1), &reads_back(d.generation()));
    // The callback asks for the poll and then raises the epoch: the epoch is
    // what is waited for, and the request is there once it has changed.
    let limit = Instant::now() + Duration::from_secs(5);
    while !armed.interrupted() {
        if Instant::now() > limit {
            return Err("no wake was told of the reply".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    match rig.wake.take_feedback() && has_readback(&d.poll()) {
        true => Ok(()),
        false => Err("the wake was signalled for no reply".into()),
    }
}

#[test]
fn a_completion_is_told_to_the_wake_of_a_thread_in_no_wait() {
    a_completion_is_told_in_no_wait(|_| {}).unwrap();
}

/// The wrong executor: one that serves another generation than its device's.
#[test]
fn seeded_a_reply_of_a_generation_taken_as_lost_is_refused() {
    let refusal = a_completion_is_told_in_no_wait(|e| e.core.interrupt.serve(Some(9))).unwrap_err();
    assert!(refusal.contains("no wake was told"), "{refusal}");
}

/// Before its first wait the executor knows no wake to tell, so it gives a
/// time to poll by; that wait asks for the poll of what completed before it.
#[test]
fn a_device_is_polled_for_until_the_first_wait_gives_the_wake() {
    let mut rig = unwaited();
    let mut d = rig.e.recover(None, 1).unwrap();
    assert_eq!(rig.e.poll_by(&d), None, "nothing is in flight");
    d.submit(SubmissionId(1), &reads_back(d.generation()));
    assert!(rig.e.poll_by(&d).is_some(), "no wake to tell, and no time");
    let first = rig.e.wait(&rig.wake.arm(), Some(0), SECOND);
    assert!(matches!(first, Ok(Wait::Wake)), "{}", named(&first));
    assert!(rig.wake.take_feedback());
}

/// A device no frame executor was handed is polled with no instant kept of it.
/// Once one is, its first poll time is due at once, so what was submitted
/// before is polled for, and each poll moves the time to four milliseconds
/// past itself. `poll` is the device's and `poll_by` the executor's.
fn a_poll_is_timed_once_a_device_is_adopted(
    poll: fn(&mut MetalDevice) -> Vec<Reply>,
    poll_by: fn(&Executor, &MetalDevice) -> Option<u64>,
) -> Result<(), String> {
    const NONE: &str = "no poll time for a buffer submitted before the adoption";
    let mut rig = rig();
    let mut d = MetalDevice::new(Capabilities::default())?;
    d.hold_completion_at(Some(0));
    d.submit(SubmissionId(1), &reads_back(d.generation()));
    poll(&mut d);
    if d.polled != 0 {
        return Err("a poll of a device no executor was handed read the clock".into());
    }
    rig.e
        .register(&mut d, &encode_metal_manifest(&[]).unwrap())?;
    let first = poll_by(&rig.e, &d).ok_or(NONE)?;
    if first > Executor::now() {
        return Err("the first poll time is not due at once".into());
    }
    for _ in 0..3 {
        let began = Executor::now();
        poll(&mut d);
        let at = poll_by(&rig.e, &d).ok_or(NONE)?;
        if !(began..=Executor::now()).contains(&at.saturating_sub(4 * MILLI)) {
            return Err(format!("a poll at {began} gave {at} for the next"));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    d.hold_completion_at(None);
    let limit = Instant::now() + Duration::from_secs(5);
    while !has_readback(&poll(&mut d)) {
        if Instant::now() > limit {
            return Err("the readback never came".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    match poll_by(&rig.e, &d) {
        None => Ok(()),
        Some(at) => Err(format!("a poll time {at} with nothing in flight")),
    }
}

#[test]
fn a_poll_is_timed_only_once_a_device_is_adopted() {
    a_poll_is_timed_once_a_device_is_adopted(|d| d.poll(), |e, d| e.poll_by(d)).unwrap();
}

/// The wrong device: one that reads the clock at every poll.
#[test]
fn seeded_an_unadopted_poll_that_reads_the_clock_is_refused() {
    let reads: fn(&mut MetalDevice) -> Vec<Reply> = |d| {
        d.polled = feedback::now();
        d.poll()
    };
    let refusal = a_poll_is_timed_once_a_device_is_adopted(reads, |e, d| e.poll_by(d)).unwrap_err();
    assert!(refusal.contains("read the clock"), "{refusal}");
}

/// The wrong device: one that keeps no instant of an adopted poll.
#[test]
fn seeded_an_adopted_poll_that_keeps_no_instant_is_refused() {
    let forgets: fn(&mut MetalDevice) -> Vec<Reply> = |d| {
        let replies = d.poll();
        d.polled = 0;
        replies
    };
    let refusal =
        a_poll_is_timed_once_a_device_is_adopted(forgets, |e, d| e.poll_by(d)).unwrap_err();
    assert!(refusal.contains("for the next"), "{refusal}");
}

/// The wrong executor: one whose first poll time is counted from its adoption.
#[test]
fn seeded_a_first_poll_time_still_ahead_is_refused() {
    let ahead: fn(&Executor, &MetalDevice) -> Option<u64> = |e, d| {
        let at = e.poll_by(d)?;
        Some(at.max(Executor::now() + 4 * MILLI))
    };
    let refusal = a_poll_is_timed_once_a_device_is_adopted(|d| d.poll(), ahead).unwrap_err();
    assert!(refusal.contains("not due at once"), "{refusal}");
}

/// A late reply of a generation dropped is told to nothing: it ends no run,
/// and the reply of the device that replaced it is told, whichever number is
/// the larger.
#[test]
fn a_late_reply_of_a_dropped_generation_displaces_no_live_one() {
    let mut rig = rig();
    drop(rig.e.recover(None, 9).unwrap());
    let d = rig.e.recover(None, 1).unwrap();
    let told = |generation: u32| {
        let interrupt = rig.e.core.interrupt.clone();
        let done = Some(MTLCommandBufferStatus::Completed);
        std::thread::spawn(move || completed(&interrupt, generation, true, done))
            .join()
            .unwrap();
    };
    let armed = rig.wake.arm();
    // The first wait's own signal, which no run has handled yet.
    rig.e.core.interrupt.run(0.0).unwrap();
    told(9);
    let began = Instant::now();
    rig.e.core.interrupt.run(slice(Some(80 * MILLI))).unwrap();
    assert!(
        began.elapsed() >= Duration::from_millis(80) && !armed.interrupted(),
        "a late reply of a dropped generation ended a run"
    );
    told(9);
    told(d.generation());
    let answer = rig
        .e
        .wait(&armed, Some(Executor::now() + 200 * MILLI), SECOND);
    assert!(
        matches!(answer, Ok(Wait::Wake)) && rig.wake.take_feedback(),
        "the live generation's reply: {}",
        named(&answer)
    );
}

/// A recovery refused with no device handed over leaves the device the frame
/// thread keeps as it was: its completions are told still.
#[test]
fn a_refused_recovery_leaves_the_device_that_stays_served() {
    let Some((mut rig, mut d)) = followed() else {
        return;
    };
    let refused = rig.e.recover(None, 2).map(drop).unwrap_err();
    assert!(refused.contains("one at a time"), "{refused}");
    // Armed before the submission, whose reply may come before the wait.
    let armed = rig.wake.arm();
    d.submit(SubmissionId(1), &reads_back(d.generation()));
    assert_eq!(rig.e.poll_by(&d), None);
    let answer = rig
        .e
        .wait(&armed, Some(Executor::now() + 2 * SECOND), SECOND);
    assert!(
        matches!(answer, Ok(Wait::Wake)) && rig.wake.take_feedback(),
        "a reply of the device that stayed: {}",
        named(&answer)
    );
    assert!(has_readback(&d.poll()));
}

/// A wake the executor saw to be wired vouches for itself alone: another is
/// refused by name at the wait it is given to, after that one as before it,
/// and a wait given the first again goes on.
#[test]
fn a_wake_validated_once_vouches_for_no_other() {
    let mut rig = rig();
    let stray = NoticeWake::default();
    stray.bind();
    let wired = NoticeWake::with_signal(rig.interrupt.signal());
    wired.bind();
    for other in [&stray, &wired] {
        let armed = other.arm();
        let refused = rig
            .e
            .wait(&armed, Some(Executor::now() + 20 * MILLI), SECOND)
            .map(drop)
            .expect_err("another wake");
        assert!(
            refused.contains("wake given to wait") && refused.contains("fix:"),
            "{refused}"
        );
        assert!(!armed.interrupted(), "a wake refused was signalled");
    }
    wakes(&mut rig, "the wake the executor knows");
}

/// An update no frame took is not handed once the link's deadline for it
/// (`targetTimestamp`) has passed, though when it would be shown has not: the
/// next wait discards it and gives the display's next.
#[test]
fn an_update_past_its_deadline_is_not_handed() {
    let Some((mut rig, _d)) = followed() else {
        return;
    };
    rig.e.updates(true).unwrap();
    let (.., binding) = update(&mut rig).unwrap();
    drop(binding);
    // An update arrives and no look takes it, as where a wake is answered.
    let before = rig.e.link().0;
    let limit = Instant::now() + Duration::from_secs(2);
    while rig.e.link().0 == before {
        assert!(Instant::now() < limit, "the link gave no update");
        rig.e.core.interrupt.run(slice(Some(50 * MILLI))).unwrap();
    }
    let calls = rig.e.core.tap().calls.clone();
    let stale = feedback::nanos(calls.last().unwrap().0).unwrap();
    // The deadline kept is the update's own, which is before it is shown.
    let due = feedback::nanos(rig.e.core.tap().due).unwrap();
    assert!(due < stale, "to be presented by {due}, to be shown {stale}");
    assert_eq!(rig.e.core.machine.borrow().due(), Some(due));
    while Executor::now() < due {
        std::thread::sleep(Duration::from_millis(1));
    }
    let (target, _, binding) = update(&mut rig).unwrap();
    assert!(
        target > stale,
        "an update {} ns past its deadline was handed",
        Executor::now() - due
    );
    drop(binding);
}

/// A pause or a resume the platform refuses is the call's own error, at once,
/// and leaves what was asked for as it was: the thread that asked again after
/// it is answered.
#[test]
fn a_pause_or_a_resume_the_link_refuses_is_the_calls_error() {
    let Some((mut rig, _d)) = followed() else {
        return;
    };
    rig.e.updates(true).unwrap();
    let (.., binding) = update(&mut rig).unwrap();
    drop(binding);
    let refused = |rig: &mut Rig, operation: &'static [&'static str], enabled: bool| {
        let refused = refusing(operation, || rig.e.updates(enabled)).unwrap_err();
        assert!(
            refused.contains(operation[0]) && refused.contains("fix:"),
            "{refused}"
        );
    };
    refused(&mut rig, &["pause display link"], false);
    let (.., binding) = update(&mut rig).expect("updates are still asked for");
    drop(binding);
    rig.e.updates(false).unwrap();
    refused(&mut rig, &["resume display link"], true);
    let quiet = rig.e.wait(
        &rig.wake.arm(),
        Some(Executor::now() + 60 * MILLI),
        20 * MILLI,
    );
    assert!(
        matches!(quiet, Ok(Wait::Deadline)),
        "updates are still disabled: {}",
        named(&quiet)
    );
    rig.e.updates(true).unwrap();
    let (.., binding) = update(&mut rig).unwrap();
    drop(binding);
}

/// A surface whose supplied slot is empty holds no drawable, and is followed.
#[test]
fn an_empty_drawable_slot_holds_nothing() {
    if !pacing_tests::runs_here() {
        return;
    }
    let mut rig = rig();
    let (mut d, _) = layered();
    d.supply_next_drawable(SURFACE, None).unwrap();
    rig.e.follow(&mut d, SURFACE).unwrap();
    rig.e.updates(true).unwrap();
    let (.., binding) = update(&mut rig).unwrap();
    drop(binding);
}

/// Each native run ends: a deadline however far is reached in runs, and a wait
/// with none looks again.
#[test]
fn a_run_is_a_slice_of_a_distant_deadline() {
    // Core Foundation gives a longer run no timeout at all.
    const LONGEST: f64 = 504_911_232.0;
    for left in [None, Some(u64::MAX), Some(u64::MAX / 2)] {
        assert!(slice(left) <= LONGEST, "{left:?}: {} s", slice(left));
    }
    assert_eq!(slice(Some(SECOND)), 1.0);
}
