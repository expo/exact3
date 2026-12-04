//! The frame thread's wait on a real display link in that thread's own run
//! loop, a layer in no window, each law with a wrong implementation it refuses
//! (LLP 1187 D7, LLP 1187.001 B4).
use super::*;
use pacing_tests::SURFACE;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

pub(super) type Executor = MetalFrameExecutor;
pub(super) type Answer = Result<Wait<MetalBinding>, String>;

/// The longest a wait may run past what should have ended it.
pub(super) const PROMPT: Duration = Duration::from_millis(250);
/// How long a wait that nothing ends is left before a wake rescues it.
const LEFT: Duration = Duration::from_secs(1);
pub(super) const SECOND: u64 = 1_000_000_000;
pub(super) const MILLI: u64 = 1_000_000;

/// What a check plants in the glue and reads of it.
#[derive(Default)]
pub(super) struct Tap {
    /// The link's own target of each update its delegate was called with, in
    /// seconds, and the thread it was called on.
    pub calls: Vec<(f64, std::thread::ThreadId)>,
    /// The link's own deadline of the last, in seconds.
    pub due: f64,
    /// Seeded: what the delegate's body does first.
    pub fail: Option<fn()>,
    /// What reading the bound drawable's extent gives, in place of the read.
    pub extent: Option<Extent>,
}

impl Tap {
    /// The link's update carries this deadline.
    pub(super) fn deadline(&mut self, due: f64) {
        self.due = due;
    }
    /// The delegate was called with an update of this target. A seeded
    /// failure is run with the tap let go, as the delegate's own body is.
    pub(super) fn called(tap: &std::cell::RefCell<Self>, target: f64) {
        let call = (target, std::thread::current().id());
        tap.borrow_mut().calls.push(call);
        let fail = tap.borrow().fail;
        if let Some(fail) = fail {
            fail();
        }
    }
}

/// What a check plants between a wait's steps.
#[derive(Default)]
pub(super) struct Hooks {
    /// Run once after a wait's look, before its run reads the clock.
    pub before_run: Option<Box<dyn FnOnce()>>,
    /// Seeded: run once between a run's reading of the clock and the run.
    pub after_clock: Option<Box<dyn FnOnce()>>,
    /// Seeded: a wake is taken as wired without being asked.
    pub trusts: bool,
}

impl Hooks {
    pub(super) fn run(&mut self, before_the_clock: bool) {
        let hook = match before_the_clock {
            true => self.before_run.take(),
            false => self.after_clock.take(),
        };
        if let Some(hook) = hook {
            hook();
        }
    }
}

impl Core {
    pub(super) fn tap(&self) -> std::cell::RefMut<'_, Tap> {
        self.tap.borrow_mut()
    }
    /// The followed link itself, for a check to reach behind the machine.
    pub(super) fn link(&self) -> Rc<ffi::FrameLink> {
        self.link.borrow().clone().expect("a followed link").1
    }
}

/// An executor on this thread, its wake and the interrupt both were made with.
pub(super) struct Rig {
    pub e: Executor,
    pub wake: NoticeWake,
    pub interrupt: MetalInterrupt,
}

/// An executor and a wake made with its interrupt, as a host makes them, with
/// no wait made yet.
pub(super) fn unwaited() -> Rig {
    let interrupt = MetalInterrupt::new();
    let wake = NoticeWake::with_signal(interrupt.signal());
    wake.bind();
    let e = Executor::new(Capabilities::default(), &interrupt).unwrap();
    Rig { e, wake, interrupt }
}

/// An executor whose wake source is in no run loop: what it refuses comes
/// before any wait.
pub(super) fn unregistered() -> Executor {
    Executor {
        host: None,
        requested: Capabilities::default(),
        core: Rc::new(Core {
            machine: RefCell::new(Machine::new(LIMITS)),
            drawables: RefCell::default(),
            tokens: Cell::new(0),
            link: RefCell::default(),
            interrupt: Arc::default(),
            tap: RefCell::default(),
        }),
        hooks: Default::default(),
    }
}

/// As [`unwaited`], past the first wait, which answers the wake the executor
/// signalled itself to see that it is wired, and asks for a poll.
pub(super) fn rig() -> Rig {
    let mut rig = unwaited();
    let first = rig.e.wait(&rig.wake.arm(), Some(0), 0);
    assert!(matches!(first, Ok(Wait::Wake)), "{}", named(&first));
    assert!(rig.wake.take_feedback(), "the first wait asks for a poll");
    rig
}

pub(super) fn named(answer: &Answer) -> String {
    match answer {
        Ok(Wait::Update { target, period, .. }) => format!("Update at {target} every {period}"),
        Ok(Wait::Wake) => "Wake".into(),
        Ok(Wait::Deadline) => "Deadline".into(),
        Ok(Wait::Rest) => "Rest".into(),
        Err(reason) => format!("Err({reason})"),
    }
}

/// Runs one wait, which a wake from another thread ends after [`LEFT`] if
/// nothing has: a wait a seed leaves running answers `Wake`, late. A wait that
/// ended by itself is sent nothing.
pub(super) fn timed(wake: &NoticeWake, wait: impl FnOnce() -> Answer) -> (Answer, Duration) {
    let (answer, ran, _) = rescued(wake, wait);
    (answer, ran)
}

/// As [`timed`], and whether the watchdog ended the wait: it says so itself,
/// and no clock is read to tell a rescue from an answer.
pub(super) fn rescued(
    wake: &NoticeWake,
    wait: impl FnOnce() -> Answer,
) -> (Answer, Duration, bool) {
    watched(wake, wait, |ended| ended == Err(RecvTimeoutError::Timeout))
}

/// What the watchdog learned of the wait: that it ended, or that [`LEFT`] passed.
type Ended = Result<(), RecvTimeoutError>;

fn watched(
    wake: &NoticeWake,
    wait: impl FnOnce() -> Answer,
    rescues: fn(Ended) -> bool,
) -> (Answer, Duration, bool) {
    let (done, ended) = std::sync::mpsc::channel::<()>();
    let far = wake.clone();
    let rescue = std::thread::spawn(move || {
        let signals = rescues(ended.recv_timeout(LEFT));
        if signals {
            far.signal();
        }
        signals
    });
    let began = Instant::now();
    let answer = wait();
    let ran = began.elapsed();
    drop(done);
    (answer, ran, rescue.join().unwrap())
}

/// The watchdog wakes a wait it rescues and no other: a wait that ended by
/// itself leaves the wake unsignalled, so the wait after it starts as a frame
/// thread's does. Whether it rescued is what it reports, not a time measured
/// beside it.
fn the_watchdog_wakes_what_it_rescues(rescues: fn(Ended) -> bool) -> Result<(), String> {
    let wake = NoticeWake::default();
    wake.bind();
    let armed = wake.arm();
    let (.., signalled) = watched(&wake, || Ok(Wait::Deadline), rescues);
    if signalled || armed.interrupted() {
        return Err("the watchdog signalled a wait that had ended".into());
    }
    let parked = || {
        while !armed.interrupted() {
            std::thread::park();
        }
        Ok(Wait::Wake)
    };
    match watched(&wake, parked, rescues) {
        (Ok(Wait::Wake), _, true) => Ok(()),
        (answer, ran, signalled) => Err(format!(
            "a wait left parked: {} after {ran:?}, rescued: {signalled}",
            named(&answer)
        )),
    }
}

#[test]
fn the_watchdog_wakes_a_wait_it_rescues_and_no_other() {
    the_watchdog_wakes_what_it_rescues(|ended| ended == Err(RecvTimeoutError::Timeout)).unwrap();
}

#[test]
fn seeded_a_watchdog_that_signals_every_wait_is_refused() {
    let refusal = the_watchdog_wakes_what_it_rescues(|ended| ended.is_err()).unwrap_err();
    assert!(refusal.contains("a wait that had ended"), "{refusal}");
}

impl MetalFrameExecutor {
    /// A watch on the bound update's drawable, while no present has taken it.
    pub(super) fn watch_bound(&self) -> Option<ffi::WatchDrawable> {
        let token = self.core.machine.borrow().held()?;
        let held = self.core.drawables.borrow();
        let drawable = held.iter().find(|drawable| drawable.0 == token)?;
        Some(ffi::WatchDrawable::new(&drawable.1))
    }
    /// How many updates the links followed have given, and whether the one
    /// followed now is paused, as the machine has it.
    pub(super) fn link(&self) -> (usize, bool) {
        let calls = self.core.tap().calls.len();
        (calls, self.core.machine.borrow().paused())
    }
}

/// A layer in no window, attached to a new device as [`SURFACE`].
pub(super) fn layered() -> (MetalDevice, Retained<objc2_quartz_core::CAMetalLayer>) {
    let layer = objc2_quartz_core::CAMetalLayer::new();
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    d.attach_metal_layer(SURFACE, layer.clone(), CONFIG)
        .unwrap();
    (d, layer)
}

pub(super) const CONFIG: MetalSurfaceConfig = MetalSurfaceConfig {
    width: 32,
    height: 32,
    format: Format::Bgra8Unorm,
    allows_next_drawable_timeout: true,
};

/// An executor following a layer, or none, with the reason printed, where no
/// display link runs.
pub(super) fn followed() -> Option<(Rig, MetalDevice)> {
    if !pacing_tests::runs_here() {
        return None;
    }
    let mut rig = rig();
    let (mut d, _) = layered();
    rig.e.follow(&mut d, SURFACE).unwrap();
    Some((rig, d))
}

/// The next update, taken within a second. A wake that says a poll has a
/// reply, as a frame's completion does, is no update and is waited past.
pub(super) fn update(rig: &mut Rig) -> Result<(u64, u64, MetalBinding), String> {
    loop {
        let armed = rig.wake.arm();
        match timed(&rig.wake, || rig.e.wait(&armed, None, SECOND)) {
            (
                Ok(Wait::Update {
                    target,
                    period,
                    kind: TargetKind::Display,
                    binding,
                }),
                _,
            ) => return Ok((target, period, binding)),
            (Ok(Wait::Wake), _) if rig.wake.take_feedback() => {}
            (other, ran) => {
                return Err(format!(
                    "no display update: {} after {ran:?}",
                    named(&other)
                ));
            }
        }
    }
}

pub(super) type Waits = dyn Fn(&mut Executor, &NoticeWake, Option<u64>, u64) -> Answer;

pub(super) fn waits(
    e: &mut Executor,
    wake: &NoticeWake,
    deadline: Option<u64>,
    bound_ns: u64,
) -> Answer {
    e.wait(wake, deadline, bound_ns)
}

/// Signals `wake` from another thread, which has ended when this returns.
fn signal_elsewhere(wake: &NoticeWake) {
    let far = wake.clone();
    std::thread::spawn(move || far.signal()).join().unwrap();
}

/// A wake ends a wait wherever it is signalled from another thread: before
/// the wait, between its look and its run, and inside its run. It is the
/// answer of every wait given the copy armed before it, since the executor
/// reads the wake and never clears it, and of none given a copy armed after.
/// Each wait has a deadline well past the signal, so a wake that ends nothing
/// is answered late, at the deadline.
fn a_wake_ends_a_wait_wherever_it_is_signalled(make: fn() -> Rig) -> Result<(), String> {
    let mut rig = make();
    let far = Executor::now() + 600 * MILLI;
    let prompt = |what: &str, (answer, ran): (Answer, Duration)| match answer {
        Ok(Wait::Wake) if ran < PROMPT => Ok(()),
        other => Err(format!("{what}: {} after {ran:?}", named(&other))),
    };
    // Before the wait.
    let armed = rig.wake.arm();
    signal_elsewhere(&rig.wake);
    let began = Instant::now();
    let answer = rig.e.wait(&armed, Some(far), SECOND);
    prompt(
        "a wake signalled before the wait",
        (answer, began.elapsed()),
    )?;
    // After its answer: the copy armed before it reads it again, and a copy
    // armed after it does not.
    let again = rig.e.wait(&armed, Some(far), SECOND);
    prompt(
        "the wake read again by the copy armed before it",
        (again, began.elapsed()),
    )?;
    let soon = Executor::now() + 60 * MILLI;
    let armed = rig.wake.arm();
    let later = rig.e.wait(&armed, Some(soon), SECOND);
    if !matches!(later, Ok(Wait::Deadline)) {
        return Err(format!("a copy armed after the wake: {}", named(&later)));
    }
    // Between the look and the run: the look has read the wake unsignalled.
    let far = Executor::now() + 600 * MILLI;
    let wake = rig.wake.clone();
    rig.e.hooks.before_run = Some(Box::new(move || signal_elsewhere(&wake)));
    let began = Instant::now();
    let answer = rig.e.wait(&armed, Some(far), SECOND);
    prompt(
        "a wake signalled between the look and the run",
        (answer, began.elapsed()),
    )?;
    // Inside the run.
    let far = Executor::now() + 600 * MILLI;
    let (armed, wake) = (rig.wake.arm(), rig.wake.clone());
    let pause = Duration::from_millis(50);
    let signaller = std::thread::spawn(move || {
        std::thread::sleep(pause);
        wake.signal();
    });
    let began = Instant::now();
    let answer = rig.e.wait(&armed, Some(far), SECOND);
    let ran = began.elapsed();
    signaller.join().unwrap();
    if ran < pause {
        return Err(format!("a wait ended {ran:?} in, before its wake"));
    }
    prompt("a wake signalled inside the run", (answer, ran - pause))
}

#[test]
fn a_wake_signalled_before_between_and_inside_a_wait_ends_it() {
    a_wake_ends_a_wait_wherever_it_is_signalled(rig).unwrap();
}

/// The wrong executor: one that takes any wake for its own. A wake made
/// without its interrupt signals no source in its run loop.
#[test]
fn seeded_a_wake_that_raises_no_interrupt_ends_no_run() {
    let unwired = || {
        let mut rig = unwaited();
        rig.wake = NoticeWake::default();
        rig.wake.bind();
        rig.e.hooks.trusts = true;
        rig
    };
    let refusal = a_wake_ends_a_wait_wherever_it_is_signalled(unwired).unwrap_err();
    assert!(
        refusal.contains("between the look and the run: Wake after"),
        "{refusal}"
    );
}

/// A wake that does not raise the executor's interrupt is refused by name at
/// the wait it is given to, before anything waits on it; one that does is the
/// first wait's answer, once.
#[test]
fn a_wake_made_without_the_executors_interrupt_is_refused_by_name() {
    let mut rig = unwaited();
    let stray = NoticeWake::default();
    stray.bind();
    for _ in 0..2 {
        let refused = rig
            .e
            .wait(&stray.arm(), None, SECOND)
            .map(drop)
            .unwrap_err();
        assert!(
            refused.contains("does not raise this executor's interrupt")
                && refused.contains("fix:"),
            "{refused}"
        );
    }
    let first = rig.e.wait(&rig.wake.arm(), None, SECOND);
    assert!(matches!(first, Ok(Wait::Wake)), "{}", named(&first));
    let second = rig.e.wait(&rig.wake.arm(), Some(0), SECOND);
    assert!(matches!(second, Ok(Wait::Deadline)), "{}", named(&second));
}

/// An interrupt wakes one executor: a second made with it is refused by name.
#[test]
fn an_interrupt_wakes_one_executor() {
    let rig = unwaited();
    let refused = Executor::new(Capabilities::default(), &rig.interrupt)
        .map(drop)
        .unwrap_err();
    assert!(
        refused.contains("already wakes a frame thread") && refused.contains("fix:"),
        "{refused}"
    );
}

/// How a check delays a wait between its look and its run.
#[derive(Clone, Copy)]
enum Delay {
    /// Before the run reads the clock, as a descheduled thread is.
    BeforeTheClock,
    /// Seeded: after it, so the run is as long as the look found it.
    AfterTheClock,
}

/// A deadline already past is answered at once, a wake beside it first; one
/// ahead is answered when the clock reaches it and no sooner; and a frame
/// thread held up between its look and its run still ends at its deadline,
/// because the run reads the clock itself.
fn a_wait_ends_at_its_deadline(delay: Delay) -> Result<(), String> {
    let mut rig = rig();
    let armed = rig.wake.arm();
    let (answer, ran) = timed(&rig.wake, || rig.e.wait(&armed, Some(0), SECOND));
    if !matches!(answer, Ok(Wait::Deadline)) || ran > PROMPT {
        return Err(format!("a past deadline: {} after {ran:?}", named(&answer)));
    }
    rig.wake.signal();
    let both = rig.e.wait(&armed, Some(0), SECOND);
    if !matches!(both, Ok(Wait::Wake)) {
        return Err(format!("a wake and a past deadline: {}", named(&both)));
    }
    let armed = rig.wake.arm();
    let ahead = Duration::from_millis(120);
    let began = Instant::now();
    let deadline = Executor::now() + ahead.as_nanos() as u64;
    let answer = rig.e.wait(&armed, Some(deadline), SECOND);
    let ran = began.elapsed();
    if !matches!(answer, Ok(Wait::Deadline)) || ran < ahead || ran > ahead + PROMPT {
        return Err(format!(
            "a deadline {ahead:?} ahead: {} after {ran:?}",
            named(&answer)
        ));
    }
    // Held up for most of the time to its deadline.
    let (ahead, held) = (Duration::from_millis(300), Duration::from_millis(220));
    let hold: Box<dyn FnOnce()> = Box::new(move || std::thread::sleep(held));
    match delay {
        Delay::BeforeTheClock => rig.e.hooks.before_run = Some(hold),
        Delay::AfterTheClock => rig.e.hooks.after_clock = Some(hold),
    }
    let began = Instant::now();
    let deadline = Executor::now() + ahead.as_nanos() as u64;
    let answer = rig.e.wait(&armed, Some(deadline), SECOND);
    let ran = began.elapsed();
    match answer {
        Ok(Wait::Deadline) if ran >= ahead && ran < ahead + held / 2 => Ok(()),
        other => Err(format!(
            "a wait held up {held:?} before its run, due in {ahead:?}: {} after {ran:?}",
            named(&other)
        )),
    }
}

#[test]
fn a_deadline_is_answered_when_the_clock_reaches_it_however_late_the_run_begins() {
    a_wait_ends_at_its_deadline(Delay::BeforeTheClock).unwrap();
}

/// The wrong wait: one whose run is as long as its look found the time to its
/// deadline, whatever time has passed since.
#[test]
fn seeded_a_run_timed_by_its_looks_clock_oversleeps() {
    let refusal = a_wait_ends_at_its_deadline(Delay::AfterTheClock).unwrap_err();
    assert!(refusal.contains("held up"), "{refusal}");
}

/// An update is the display's: its target and its period are its link's own
/// last two targets, to the nanosecond; the delegate that gave it was called
/// on the frame thread, inside the wait; the wait ended at the update, not at
/// its bound; and the next update's target is later.
fn an_update_is_the_displays(wait: &Waits) -> Result<(), String> {
    let Some((mut rig, _d)) = followed() else {
        return Ok(());
    };
    rig.e.updates(true)?;
    if rig.e.link().0 != 0 {
        return Err("the link's delegate was called outside a wait".into());
    }
    let mut before = 0;
    for turn in 0..3 {
        let armed = rig.wake.arm();
        let (answer, ran, late) = rescued(&rig.wake, || wait(&mut rig.e, &armed, None, SECOND));
        let Ok(Wait::Update {
            target,
            period,
            kind: TargetKind::Display,
            binding,
        }) = answer
        else {
            return Err(format!(
                "turn {turn}: {} after {ran:?}, rescued: {late}",
                named(&answer)
            ));
        };
        let calls = rig.e.core.tap().calls.clone();
        let [.., (earlier, _), (newest, _)] = calls[..] else {
            return Err(format!(
                "turn {turn}: an update after {} calls",
                calls.len()
            ));
        };
        if calls
            .iter()
            .any(|call| call.1 != std::thread::current().id())
        {
            return Err("the link's delegate was called off the frame thread".into());
        }
        let own = feedback::nanos(newest).zip(feedback::nanos(earlier));
        if own != Some((target, target - period)) || period == 0 {
            return Err(format!(
                "turn {turn}: target {target} and period {period}, and the link's own two targets {own:?}"
            ));
        }
        if target <= before {
            return Err(format!("turn {turn}: target {target} after {before}"));
        }
        before = target;
        drop(binding);
    }
    Ok(())
}

#[test]
fn an_update_carries_its_links_own_target_and_the_distance_from_the_one_before() {
    an_update_is_the_displays(&waits).unwrap();
}

/// The wrong source: one whose period is a nominal sixtieth of a second.
#[test]
fn seeded_an_update_with_a_nominal_interval_is_refused() {
    if !pacing_tests::runs_here() {
        return;
    }
    let nominal: &Waits = &|e, wake, deadline, bound| match e.wait(wake, deadline, bound)? {
        Wait::Update {
            target,
            kind,
            binding,
            ..
        } => Ok(Wait::Update {
            target,
            period: 16_666_600,
            kind,
            binding,
        }),
        other => Ok(other),
    };
    let refusal = an_update_is_the_displays(nominal).unwrap_err();
    assert!(refusal.contains("the link's own two targets"), "{refusal}");
}

/// With updates enabled and no source, and on a link that delivers nothing, a
/// wait is a rest at its bound and no sooner; a rest is no loss, so the link
/// set running again gives its update; and a display that updates is never a
/// rest, whatever the bound.
fn no_update_within_the_bound_is_a_rest(wait: &Waits) -> Result<(), String> {
    let bound = Duration::from_millis(200);
    let rests = |rig: &mut Rig, what: &str| {
        let armed = rig.wake.arm();
        let began = Instant::now();
        let (answer, _, late) = rescued(&rig.wake, || {
            wait(&mut rig.e, &armed, None, bound.as_nanos() as u64)
        });
        let ran = began.elapsed();
        match answer {
            Ok(Wait::Rest) if !late && ran >= bound && ran < bound + PROMPT => Ok(()),
            other => Err(format!(
                "{what}: {} after {ran:?}, rescued: {late}",
                named(&other)
            )),
        }
    };
    let mut alone = rig();
    alone.e.updates(true)?;
    rests(&mut alone, "updates enabled and no source")?;
    drop(alone);
    let Some((mut rig, _d)) = followed() else {
        return Ok(());
    };
    rig.e.updates(true)?;
    // The display goes silent behind the executor: its link delivers nothing.
    rig.e.core.link().pause()?;
    rests(&mut rig, "a link that delivers nothing")?;
    rig.e.core.link().resume()?;
    let (.., binding) = update(&mut rig)?;
    drop(binding);
    let armed = rig.wake.arm();
    let healthy = wait(&mut rig.e, &armed, None, 20 * MILLI);
    match healthy {
        Ok(Wait::Update { .. }) => Ok(()),
        other => Err(format!(
            "a display that updates, with a bound of an interval: {}",
            named(&other)
        )),
    }
}

#[test]
fn a_bound_with_no_update_is_a_rest_and_no_loss() {
    no_update_within_the_bound_is_a_rest(&waits).unwrap();
}

/// The wrong wait: one that counts its bound four times over.
#[test]
fn seeded_a_wait_that_runs_past_its_bound_is_refused() {
    let refusal = no_update_within_the_bound_is_a_rest(&|e, wake, deadline, bound| {
        e.wait(wake, deadline, bound * 4)
    })
    .unwrap_err();
    assert!(refusal.contains("no source: Rest after"), "{refusal}");
}

/// A dropped binding releases its update's drawable, and the next wait hands
/// another; while it is held a wait is refused by name, a present made or not.
fn a_dropped_binding_releases_its_update(release: fn(MetalBinding)) -> Result<(), String> {
    let Some((mut rig, mut d)) = followed() else {
        return Ok(());
    };
    rig.e.updates(true)?;
    for presents in [false, true] {
        let (.., binding) = update(&mut rig)?;
        let watch = rig.e.watch_bound().ok_or("no drawable is bound")?;
        if presents {
            let replies = pacing_tests::submit_and_wait(&mut d, &pacing_tests::frame_presenting());
            let skipped = |r: &Reply| matches!(r.body, ReplyBody::PresentSkipped { .. });
            if replies.iter().any(skipped) || rig.e.watch_bound().is_some() {
                return Err(format!("a present took no bound drawable: {replies:?}"));
            }
        }
        let bound = rig.e.wait(&rig.wake.arm(), Some(0), SECOND);
        match &bound {
            Err(why) if why.contains("still bound") && why.contains("fix:") => {}
            other => {
                return Err(format!(
                    "a wait while bound, presented {presents}: {}",
                    named(other)
                ));
            }
        }
        release(binding);
        if !presents && watch.alive() {
            return Err("a dropped binding kept its update's drawable".into());
        }
        if let Err(why) = rig.e.wait(&rig.wake.arm(), Some(0), SECOND) {
            return Err(format!("a wait after the binding was dropped: {why}"));
        }
    }
    Ok(())
}

#[test]
fn a_dropped_binding_releases_its_update_presented_or_not() {
    a_dropped_binding_releases_its_update(drop).unwrap();
}

/// The wrong binding: one whose drop releases nothing.
#[test]
fn seeded_a_binding_that_keeps_its_update_is_refused() {
    if !pacing_tests::runs_here() {
        return;
    }
    let refusal = a_dropped_binding_releases_its_update(std::mem::forget).unwrap_err();
    assert!(refusal.contains("kept its update's drawable"), "{refusal}");
}

/// Disabled, the source wakes nothing and holds no update: its link is paused
/// when `updates` returns, its delegate is not called, and a wait answers the
/// deadline. Enabled, it runs again. `asks` says what a rest is followed by.
fn disabled_updates_show_no_update(asks: bool) -> Result<(), String> {
    let Some((mut rig, _d)) = followed() else {
        return Ok(());
    };
    let quiet = |rig: &mut Rig, what: &str| {
        let calls = rig.e.link().0;
        let armed = rig.wake.arm();
        let deadline = Executor::now() + 150 * MILLI;
        let answer = rig.e.wait(&armed, Some(deadline), 50 * MILLI);
        match (&answer, rig.e.link()) {
            (Ok(Wait::Deadline), (after, true)) if after == calls => Ok(()),
            (other, link) => Err(format!(
                "{what}: {}, the link then {link:?} after {calls} calls",
                named(other)
            )),
        }
    };
    quiet(&mut rig, "a source followed with updates disabled")?;
    rig.e.updates(true)?;
    let (.., binding) = update(&mut rig)?;
    drop(binding);
    rig.e.updates(asks)?;
    if rig.e.core.machine.borrow().pending() {
        return Err("a disabled source holds an update".into());
    }
    quiet(&mut rig, "updates disabled after an update")
}

#[test]
fn disabled_updates_pause_the_link_and_wait_for_the_wake_or_the_deadline() {
    disabled_updates_show_no_update(false).unwrap();
}

#[test]
fn seeded_updates_left_running_when_disabled_are_refused() {
    if !pacing_tests::runs_here() {
        return;
    }
    let refusal = disabled_updates_show_no_update(true).unwrap_err();
    assert!(
        refusal.contains("updates disabled after an update"),
        "{refusal}"
    );
}

/// A fault a link's delegate reports is the error of the frame thread's next
/// `wait` or `updates`, whichever comes first, once; it is reported from any
/// thread without touching the frame thread's own.
#[test]
fn a_delegates_fault_is_read_by_the_next_wait_or_updates_once() {
    let Some((mut rig, _d)) = followed() else {
        return;
    };
    rig.e.updates(true).unwrap();
    let source = rig.e.core.machine.borrow().followed().unwrap();
    for by_updates in [false, true] {
        let interrupt = rig.e.core.interrupt.clone();
        std::thread::spawn(move || interrupt.faulted(source, "seeded: the link strayed".into()))
            .join()
            .unwrap();
        let refused = match by_updates {
            true => rig.e.updates(true).unwrap_err(),
            false => rig
                .e
                .wait(&rig.wake.arm(), None, SECOND)
                .map(drop)
                .unwrap_err(),
        };
        assert!(
            refused.contains("the link strayed") && refused.contains("fix:"),
            "{refused}"
        );
        rig.e.updates(true).unwrap();
        let (.., binding) = update(&mut rig).unwrap();
        drop(binding);
    }
}

/// Raises an Objective-C exception, as a call of the platform's does.
fn raises() {
    objc2_quartz_core::CAMetalLayer::new().setMaximumDrawableCount(1);
}

thread_local! {
    /// The calls of the platform's that raise on this thread, by name.
    static REFUSED: Cell<&'static [&'static str]> = const { Cell::new(&[]) };
}

/// What `ffi::native` runs for `operation` in a test build.
pub(crate) fn raising<T>(operation: &str, run: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let refused = REFUSED.get().contains(&operation);
    move || {
        if refused {
            raises();
        }
        run()
    }
}

/// Runs `call` with the platform refusing each of `operations`.
pub(super) fn refusing<T>(operations: &'static [&'static str], call: impl FnOnce() -> T) -> T {
    REFUSED.set(operations);
    let answer = call();
    REFUSED.set(&[]);
    answer
}

/// Nothing leaves a callback another thread's owner calls: not an exception
/// or a panic of its body, and not one of its report of that failure.
/// `bounded` is the boundary.
type Bounded = fn(&str, &mut dyn FnMut() -> Result<(), String>, &mut dyn FnMut(String));

fn nothing_leaves_a_bounded_callback(bounded: Bounded) -> Result<(), String> {
    type Body = fn() -> Result<(), String>;
    let bodies: [(&str, Body); 3] = [
        ("raises", || {
            raises();
            Ok(())
        }),
        ("panics", || panic!("seeded: the body panics")),
        ("fails", || Err("seeded: the body fails".into())),
    ];
    let reports: [(&str, fn()); 3] = [
        ("returns", || {}),
        ("raises", raises),
        ("panics", || panic!("seeded: the report panics")),
    ];
    for (body_does, body) in bodies {
        for (report_does, report) in reports {
            let mut told = 0;
            let called = std::panic::catch_unwind(AssertUnwindSafe(|| {
                ffi::native("stand for the caller", || {
                    bounded("a seeded callback", &mut || body(), &mut |_| {
                        told += 1;
                        report();
                    })
                })
            }));
            match called {
                Ok(Ok(())) if told == 1 => {}
                Ok(Ok(())) => {
                    return Err(format!("a body that {body_does} was reported {told} times"));
                }
                Ok(Err(_)) => {
                    return Err(format!(
                        "an exception left a callback whose body {body_does} and whose report {report_does}"
                    ));
                }
                Err(_) => {
                    return Err(format!(
                        "a panic left a callback whose body {body_does} and whose report {report_does}"
                    ));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn nothing_leaves_a_callback_not_its_body_and_not_its_report_of_a_failure() {
    nothing_leaves_a_bounded_callback(|what, body, failed| ffi::bounded(what, body, failed))
        .unwrap();
}

/// The wrong boundary: one whose report of a failure is made outside it.
#[test]
fn seeded_a_report_made_outside_the_boundary_is_refused() {
    let seeded: Bounded = |what, body, failed| {
        let whole = std::panic::catch_unwind(AssertUnwindSafe(|| ffi::native(what, body)));
        match whole {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(why)) | Err(why)) => failed(why),
            Err(_) => failed("panicked".into()),
        }
    };
    let refusal = nothing_leaves_a_bounded_callback(seeded).unwrap_err();
    assert!(refusal.contains("left a callback"), "{refusal}");
}

/// The followed link's delegate is such a callback: a body that raises or
/// panics is the source's fault, read by the wait it was called in, and the
/// source runs again in the wait after.
#[test]
fn a_delegate_that_raises_or_panics_is_its_sources_fault() {
    let Some((mut rig, _d)) = followed() else {
        return;
    };
    rig.e.updates(true).unwrap();
    let panics: fn() = || panic!("seeded: the delegate panics");
    for (fail, named_by) in [
        (raises as fn(), "Objective-C exception"),
        (panics, "panicked"),
    ] {
        rig.e.core.tap().fail = Some(fail);
        let armed = rig.wake.arm();
        let (answer, _, late) = rescued(&rig.wake, || rig.e.wait(&armed, None, SECOND));
        let refused = answer.map(drop).unwrap_err();
        assert!(
            !late && refused.contains("display link update") && refused.contains(named_by),
            "{refused}, rescued: {late}"
        );
        rig.e.core.tap().fail = None;
        let (.., binding) = update(&mut rig).unwrap();
        drop(binding);
    }
}

type Expires = fn(&Executor, &MetalDevice, SubmissionId, u64) -> u64;

fn outcome(replies: &[Reply], id: SubmissionId) -> Option<Presentation> {
    replies
        .iter()
        .filter(|r| r.submission == id)
        .find_map(|r| r.body.presentation_outcome())
}

/// One poll at `expires` answers the presentation: of a picture whose handler
/// never runs, two seconds after it was encoded and no later; of one already
/// answered, at once; and of one presented on the link's own drawable.
fn a_poll_at_the_expiry_answers(expires: Expires) -> Result<(), String> {
    let alone = rig();
    let mut d = MetalDevice::new(Capabilities::default())?;
    let polled_at = |d: &mut MetalDevice, at: u64| {
        while Executor::now() < at {
            std::thread::sleep(Duration::from_millis(1));
        }
        d.poll()
    };
    let (never, shown) = (SubmissionId(1), SubmissionId(2));
    let began = Executor::now();
    let ticket = d.feedback.ticket();
    let _unanswered = ticket.callback();
    d.feedback.commit(never, 1, ticket, &mut d.replies);
    let at = expires(&alone.e, &d, never, began);
    if at > Executor::now() + 2 * SECOND {
        return Err(format!(
            "an expiry {} ns after it was asked",
            at - Executor::now()
        ));
    }
    // One instant, whenever it is asked: the time the device itself answers at.
    std::thread::sleep(Duration::from_millis(20));
    let again = expires(&alone.e, &d, never, began);
    if again != at {
        return Err(format!(
            "an expiry that moved {} ns when it was asked again",
            again.abs_diff(at)
        ));
    }
    if outcome(&polled_at(&mut d, at), never) != Some(Presentation::PresentSkipped) {
        return Err("a poll at the expiry had no outcome for an unanswered picture".into());
    }
    let ticket = d.feedback.ticket();
    ticket.callback()(Some(1.5));
    d.feedback.commit(shown, 1, ticket, &mut d.replies);
    if expires(&alone.e, &d, shown, began) > Executor::now() {
        return Err("an answered picture's expiry is still ahead".into());
    }
    drop((alone, d));
    let Some((mut rig, mut d)) = followed() else {
        return Ok(());
    };
    rig.e.updates(true)?;
    let began = Executor::now();
    let (.., binding) = update(&mut rig)?;
    let id = SubmissionId(d.serial + 1);
    let mut replies = pacing_tests::submit_and_wait(&mut d, &pacing_tests::frame_presenting());
    drop(binding);
    let at = expires(&rig.e, &d, id, began);
    replies.extend(polled_at(&mut d, at));
    match outcome(&replies, id) {
        Some(_) => Ok(()),
        None => Err(format!(
            "a poll at the expiry had no outcome for a presented picture: {replies:?}"
        )),
    }
}

#[test]
fn a_presentation_expires_when_a_poll_will_have_answered_it() {
    a_poll_at_the_expiry_answers(|e, d, id, began| e.expires(d, id, began)).unwrap();
}

#[test]
fn seeded_an_expiry_at_the_frames_start_is_refused() {
    let refusal = a_poll_at_the_expiry_answers(|_, _, _, began| began).unwrap_err();
    assert!(refusal.contains("unanswered picture"), "{refusal}");
}

/// The wrong expiry: what is left of the wait read on one clock reading and
/// added to another, with the frame thread descheduled between the two.
#[test]
fn seeded_an_expiry_from_two_clock_readings_is_refused() {
    let seeded: Expires = |e, d, id, began| {
        let at = e.expires(d, id, began);
        let left = at.saturating_sub(Executor::now());
        std::thread::sleep(Duration::from_millis(3));
        if at == began {
            began
        } else {
            Executor::now() + left
        }
    };
    let refusal = a_poll_at_the_expiry_answers(seeded).unwrap_err();
    assert!(refusal.contains("moved"), "{refusal}");
}

#[test]
fn seeded_an_expiry_later_than_the_handlers_wait_is_refused() {
    let seeded: Expires = |e, d, id, began| e.expires(d, id, began) + SECOND;
    let refusal = a_poll_at_the_expiry_answers(seeded).unwrap_err();
    assert!(refusal.contains("ns after it was asked"), "{refusal}");
}

/// A frame that reads one texel back: its reply is ready when its command
/// buffer completes, after the submit has returned.
pub(super) fn reads_back(generation: u32) -> Frame {
    let texture = Handle::new(0, generation);
    Frame {
        commands: vec![
            Command::CreateTexture(
                texture,
                TextureDesc {
                    size: Size {
                        width: 1,
                        height: 1,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::ReadTexture { texture, into: 0 },
        ],
        bytes: vec![],
    }
}

/// A frame that writes one texel: its command buffer completes with no reply.
fn uploads(generation: u32) -> Frame {
    let texture = Handle::new(1, generation);
    Frame {
        commands: vec![
            Command::CreateTexture(
                texture,
                TextureDesc {
                    size: Size {
                        width: 1,
                        height: 1,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::COPY_DST,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::WriteTexture(
                texture,
                Rect {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                },
                ByteRange {
                    offset: 0,
                    length: 4,
                },
                4,
                0,
            ),
        ],
        bytes: vec![9; 4],
    }
}

pub(super) fn has_readback(replies: &[Reply]) -> bool {
    replies
        .iter()
        .any(|r| matches!(r.body, ReplyBody::Readback { .. }))
}

type PollBy = fn(&Executor, &MetalDevice) -> Option<u64>;

/// Either the executor gives a time to poll by, or it says itself when a poll
/// has a reply. With no time, a completed command buffer that read back is
/// the wait's wake, with the wake told that a poll has a reply; one that
/// completed with no reply wakes nothing; a presented handler's answer wakes;
/// and a completion of another generation than the one served wakes nothing.
/// A command buffer submitted before the executor was handed its device has
/// no handler of the executor's, so the executor gives a time, later than the
/// device's last poll, until a poll has taken it.
fn a_reply_is_announced_or_polled_for(poll_by: PollBy) -> Result<(), String> {
    let mut rig = rig();
    let mut d = rig.e.recover(None, 1)?;
    if let Some(at) = poll_by(&rig.e, &d) {
        return Err(format!(
            "a poll time {at} for a device with nothing in flight"
        ));
    }
    let armed = rig.wake.arm();
    d.submit(SubmissionId(1), &reads_back(d.generation()));
    let (answer, ran, late) = rescued(&rig.wake, || rig.e.wait(&armed, None, SECOND));
    if !matches!(answer, Ok(Wait::Wake)) || late || !rig.wake.take_feedback() {
        // A buffer still running is this machine's load, not a lost request.
        let status = d.flight.front().map(|flying| flying.cmd.status());
        return Err(format!(
            "a completed command buffer asked for no poll: {} after {ran:?}, rescued: {late}, its buffer then {status:?}",
            named(&answer)
        ));
    }
    let replies = d.poll();
    if !has_readback(&replies) {
        return Err(format!(
            "the poll it asked for had no readback: {replies:?}"
        ));
    }
    let quiet = |rig: &mut Rig, what: &str| {
        let armed = rig.wake.arm();
        let deadline = Executor::now() + 150 * MILLI;
        let answer = rig.e.wait(&armed, Some(deadline), SECOND);
        match (&answer, rig.wake.take_feedback()) {
            (Ok(Wait::Deadline), false) => Ok(()),
            (other, told) => Err(format!(
                "{what} woke the frame thread: {}, told of a reply: {told}",
                named(other)
            )),
        }
    };
    d.submit(SubmissionId(3), &uploads(d.generation()));
    quiet(&mut rig, "an upload with no reply to give")?;
    // A picture's answer is its submission's generation's, on a device
    // recovered in place as on one opened: before the recovery and after it.
    for turn in 0..2 {
        let armed = rig.wake.arm();
        let ticket = d.feedback.ticket();
        let presented = ticket.callback();
        let generation = d.generation();
        d.feedback
            .commit(SubmissionId(2), generation, ticket, &mut d.replies);
        std::thread::spawn(move || presented(Some(2.5)))
            .join()
            .unwrap();
        let answer = rig.e.wait(&armed, Some(Executor::now() + SECOND), SECOND);
        if !matches!(answer, Ok(Wait::Wake)) || !rig.wake.take_feedback() {
            return Err(format!(
                "a presented handler's answer, of generation {generation}: {}",
                named(&answer)
            ));
        }
        if turn == 0 {
            d = rig.e.recover(Some(d), generation + 1)?;
            d.poll();
        }
    }
    // One answered before its commit is that commit's own reply, and no poll's.
    let ticket = d.feedback.ticket();
    ticket.callback()(Some(2.5));
    quiet(&mut rig, "a picture answered before its commit")?;
    drop(ticket);
    let (interrupt, lost) = (rig.e.core.interrupt.clone(), d.generation() + 7);
    let done = Some(MTLCommandBufferStatus::Completed);
    std::thread::spawn(move || completed(&interrupt, lost, true, done))
        .join()
        .unwrap();
    quiet(&mut rig, "a completion of a generation that is not served")?;
    drop(d);
    // A device the executor is handed with a command buffer already in flight.
    // Before that buffer there is nothing to poll for.
    let mut early = MetalDevice::new(Capabilities::default())?;
    if let Some(at) = poll_by(&rig.e, &early) {
        return Err(format!(
            "a poll time {at} for a device with nothing in flight"
        ));
    }
    let armed = rig.wake.arm();
    early.submit(SubmissionId(1), &reads_back(early.generation()));
    if rig.e.poll_by(&early).is_none() {
        return Err(
            "no poll time for a command buffer of a device the executor was never handed".into(),
        );
    }
    let empty = encode_metal_manifest(&[]).unwrap();
    rig.e.register(&mut early, &empty)?;
    // As the frame loop drives it: it waits to the time it was given, asks
    // again, and polls only where the answer has come due. A poll makes the
    // time later than itself.
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        if Instant::now() > limit {
            return Err("the readback never came".into());
        }
        let Some(given) = poll_by(&rig.e, &early) else {
            let soon = Executor::now() + 300 * MILLI;
            let answer = rig.e.wait(&armed, Some(soon), SECOND);
            if !matches!(answer, Ok(Wait::Wake)) || !rig.wake.take_feedback() {
                return Err(format!(
                    "no poll time and no wake for a command buffer submitted before the executor was handed its device: {}",
                    named(&answer)
                ));
            }
            continue;
        };
        let answer = rig.e.wait(&rig.wake.arm(), Some(given), SECOND);
        if !matches!(answer, Ok(Wait::Deadline)) {
            return Err(format!("a wait to a poll time: {}", named(&answer)));
        }
        let now = Executor::now();
        match poll_by(&rig.e, &early) {
            Some(at) if at <= now => {}
            later => {
                return Err(format!(
                    "a poll time that came due moved with no poll: {given}, then {later:?} at {now}"
                ));
            }
        }
        let replies = early.poll();
        if poll_by(&rig.e, &early).is_some_and(|at| at <= now) {
            return Err(format!("a poll at {now} left the poll time no later"));
        }
        if has_readback(&replies) {
            break;
        }
    }
    match poll_by(&rig.e, &early) {
        None => Ok(()),
        Some(at) => Err(format!(
            "a poll time {at} once the device's flight was taken"
        )),
    }
}

#[test]
fn a_reply_is_announced_to_the_wake_or_given_a_time_to_poll_by() {
    a_reply_is_announced_or_polled_for(|e, d| e.poll_by(d)).unwrap();
}

/// The wrong executor: one that always promises to say so itself.
#[test]
fn seeded_a_promise_to_announce_what_no_handler_announces_is_refused() {
    let refusal = a_reply_is_announced_or_polled_for(|_, _| None).unwrap_err();
    assert!(refusal.contains("no poll time and no wake"), "{refusal}");
}

/// The wrong executor: one whose poll time is a distance from whenever it is
/// asked, so a loop that polls where the time has come due never polls.
#[test]
fn seeded_a_poll_time_that_moves_with_the_clock_is_refused() {
    let refusal = a_reply_is_announced_or_polled_for(|e, d| {
        let at = e.poll_by(d)?;
        Some(at.max(Executor::now() + 4 * MILLI))
    })
    .unwrap_err();
    assert!(refusal.contains("moved with no poll"), "{refusal}");
}

/// A reply whose command buffer completes before the frame thread's first wait
/// is polled for at that wait, which asks its wake for a poll as it learns of
/// it. `plant` is run on the executor before that wait.
fn a_reply_ready_before_the_first_wait_is_told(plant: fn(&mut Executor)) -> Result<(), String> {
    let mut rig = unwaited();
    let mut d = rig.e.recover(None, 1)?;
    d.submit(SubmissionId(1), &reads_back(d.generation()));
    let limit = Instant::now() + Duration::from_secs(5);
    let completed = |d: &MetalDevice| {
        d.flight.front().map(|flying| flying.cmd.status())
            == Some(MTLCommandBufferStatus::Completed)
    };
    while !completed(&d) {
        if Instant::now() > limit {
            return Err("the command buffer did not complete".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // The handler runs on Metal's thread as the buffer completes, or just after.
    std::thread::sleep(Duration::from_millis(20));
    plant(&mut rig.e);
    let first = rig
        .e
        .wait(&rig.wake.arm(), Some(Executor::now() + SECOND), SECOND);
    if !matches!(first, Ok(Wait::Wake)) || !rig.wake.take_feedback() {
        return Err(format!(
            "a reply ready before the first wait was not told to the wake: {}",
            named(&first)
        ));
    }
    match has_readback(&d.poll()) {
        true => Ok(()),
        false => Err("the poll it asked for had no readback".into()),
    }
}

#[test]
fn a_reply_ready_before_the_first_wait_is_told_to_that_waits_wake() {
    a_reply_ready_before_the_first_wait_is_told(|_| {}).unwrap();
}

/// The wrong executor: one that takes its wake as wired, and asks it nothing.
#[test]
fn seeded_a_first_wait_that_asks_no_poll_is_refused() {
    let refusal =
        a_reply_ready_before_the_first_wait_is_told(|e| e.hooks.trusts = true).unwrap_err();
    assert!(refusal.contains("was not told to the wake"), "{refusal}");
}

/// A frame thread's turns as a loop makes them: take an update, present on its
/// drawable or draw nothing, drop the binding, poll, ask a picture's expiry at
/// its commit; then rest, and poll when the executor says a poll has a reply or
/// an expiry is due. Every update comes in turn with a later target, every
/// picture is presented on its own update and answered once, no later than its
/// expiry, and a shown time is on the clock of its target.
#[test]
fn a_frame_threads_turns_take_each_update_and_answer_each_picture_once() {
    const TURNS: usize = 30;
    // A layer in no window gets no drawable back: once its pool of three is
    // presented the link delivers nothing more. Two turns present, and the
    // third drawable serves every update after them, released unused.
    const PICTURES: usize = 2;
    let Some((mut rig, mut d)) = followed() else {
        return;
    };
    rig.e.updates(true).unwrap();
    // Each picture not yet answered: its submission, its target and its expiry.
    let mut owed: Vec<(SubmissionId, u64, u64)> = vec![];
    let (mut turns, mut answered, mut shown) = (0, 0, 0);
    let (mut last, mut furthest) = (0, 0);
    let limit = Instant::now() + Duration::from_secs(20);
    while turns < TURNS || !owed.is_empty() {
        assert!(Instant::now() < limit, "{turns} turns, {owed:?} owed");
        let armed = rig.wake.arm();
        let due = owed.iter().map(|picture| picture.2).min();
        let mut taken = None;
        // A reply announced since the last poll is polled for with no wait.
        let answer = match rig.wake.take_feedback() {
            true => Wait::Deadline,
            false => rig
                .e
                .wait(&armed, due.or(rig.e.poll_by(&d)), SECOND)
                .unwrap(),
        };
        match answer {
            Wait::Update {
                target, binding, ..
            } => {
                assert!(turns < TURNS, "an update while resting");
                assert!(target > last, "turn {turns}: target {target} after {last}");
                last = target;
                if turns < PICTURES {
                    let began = Executor::now();
                    let id = SubmissionId(d.serial + 1);
                    d.submit(id, &pacing_tests::frame_presenting());
                    taken = Some((id, target, began));
                }
                drop(binding);
                turns += 1;
                if turns == TURNS {
                    rig.e.updates(false).unwrap();
                }
            }
            Wait::Wake => assert!(rig.wake.take_feedback(), "a wake nothing posted"),
            Wait::Deadline => {}
            Wait::Rest => panic!(
                "no update inside a second: turn {turns}, link {:?}",
                rig.e.link()
            ),
        }
        let polled = Executor::now();
        for reply in d.poll() {
            match (&reply.body, reply.body.presentation_outcome()) {
                (ReplyBody::PresentSkipped { .. }, _) => {
                    panic!("turn {turns} found no drawable: {reply:?}")
                }
                (ReplyBody::Committed, _) => {
                    let (id, target, began) = taken.expect("a commit of this turn's frame");
                    assert_eq!(reply.submission, id);
                    owed.push((id, target, rig.e.expires(&d, id, began)));
                }
                (_, Some(outcome)) => {
                    let at = owed
                        .iter()
                        .position(|picture| picture.0 == reply.submission)
                        .unwrap_or_else(|| panic!("an answer nothing is owed: {reply:?}"));
                    let (_, target, _) = owed.remove(at);
                    answered += 1;
                    if let Presentation::Presented { at } = outcome {
                        shown += 1;
                        furthest = furthest.max(at.abs_diff(target));
                    }
                }
                (ReplyBody::PipelineReady(_) | ReplyBody::PassTime { .. }, _) => {}
                other => panic!("{other:?}"),
            }
        }
        if let Some(late) = owed.iter().find(|picture| picture.2 <= polled) {
            panic!("a poll at {polled} left {late:?} unanswered past its expiry");
        }
    }
    assert_eq!((turns, answered), (TURNS, PICTURES));
    assert!(
        furthest < SECOND,
        "a shown time {furthest} ns from its target"
    );
    eprintln!(
        "{TURNS} updates taken, {PICTURES} pictures answered: {shown} with a shown time, the furthest {furthest} ns from its target"
    );
}
