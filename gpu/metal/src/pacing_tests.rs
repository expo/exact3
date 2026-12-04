//! Display-link pacing on a layer in no window, with seeds (LLP 1187 D4.2, D7).
use super::*;
use objc2_quartz_core::CAMetalLayer;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PacingSeed {
    #[default]
    None,
    /// Keep the drawable of an update no frame took.
    HoldMissed,
    /// Raise an Objective-C exception inside the update.
    ThrowInUpdate,
    /// Let the pacing thread run on after the link is dropped.
    Unjoined,
    /// Run as on a system without CAMetalDisplayLink.
    LinkAbsent,
    /// Raise an Objective-C exception while the link is scheduled.
    ThrowOnStart,
    /// Raise an Objective-C exception in the update outside its own boundary.
    ThrowOutsideUpdate,
    /// The same, with the pacing run loop's boundary removed too.
    ThrowUnbounded,
    /// Raise an Objective-C exception from the link's `invalidate`.
    InvalidateThrows,
    /// Panic on the pacing thread before it detaches the link, so the join fails.
    JoinFails,
    /// Raise an Objective-C exception from the link's resume.
    ResumeRefused,
    /// Raise an Objective-C exception from the link's frame-rate setter.
    RateRejected,
    /// Hold the first update's callback, after it has its drawable, until the test opens it.
    HoldUpdate,
    /// Start the link paused, and hold the pacing thread between its first
    /// two runs of the loop until the test opens it.
    HoldBetweenRuns,
}

/// Where the seed `HoldUpdate` holds a callback: the held update's drawable,
/// and whether the test has let it go. A watched drawable is looked at by
/// each callback, which records whether it was still alive.
#[derive(Default)]
pub(super) struct Hold {
    /// The held drawable, and whether the test opened the hold.
    state: std::sync::Mutex<(Option<usize>, bool)>,
    changed: std::sync::Condvar,
    watch: std::sync::Mutex<(Option<ffi::WatchDrawable>, Option<bool>)>,
}

impl Hold {
    /// On the pacing thread: under the seed, the first callback waits here.
    pub(super) fn wait(&self, seed: PacingSeed, drawable: usize) {
        let mut watch = self.watch.lock().unwrap();
        if let Some(watched) = &watch.0 {
            let alive = watched.alive();
            watch.1.get_or_insert(alive);
        }
        drop(watch);
        if seed != PacingSeed::HoldUpdate {
            return;
        }
        let mut state = self.state.lock().unwrap();
        if state.0.is_some() {
            return;
        }
        state.0 = Some(drawable);
        self.changed.notify_all();
        while !state.1 {
            state = self.changed.wait(state).unwrap();
        }
    }
    /// On the pacing thread, between runs of its loop: under the seed, the
    /// first time waits here.
    pub(super) fn between_runs(&self, seed: PacingSeed) {
        if seed == PacingSeed::HoldBetweenRuns {
            let mut state = self.state.lock().unwrap();
            if state.0.is_none() {
                state.0 = Some(0);
                self.changed.notify_all();
                while !state.1 {
                    state = self.changed.wait(state).unwrap();
                }
            }
        }
    }
    /// The drawable of the callback the seed holds, waited for at most
    /// `within`; none when no callback came.
    pub(super) fn held(&self, within: Duration) -> Option<usize> {
        let limit = Instant::now().checked_add(within);
        let mut state = self.state.lock().unwrap();
        while state.0.is_none() {
            let left = match limit {
                Some(limit) => limit.saturating_duration_since(Instant::now()),
                None => Duration::MAX,
            };
            if left.is_zero() {
                return None;
            }
            state = self.changed.wait_timeout(state, left).unwrap().0;
        }
        state.0
    }
    pub(super) fn open(&self) {
        self.state.lock().unwrap().1 = true;
        self.changed.notify_all();
    }
}

/// How long a check waits for a link's first callback.
pub(super) const FIRST_UPDATE: Duration = Duration::from_secs(5);

/// The drawable of the first callback the seed holds. A link that delivers
/// none within five seconds is a failure where the process is in a window
/// server session; in no session it is none, with the reason printed, and
/// the check that asked does not run. A session that cannot be read is a
/// failure.
pub(super) fn first_update(shared: &pacing::Shared) -> Result<Option<usize>, String> {
    judged(shared.hold.held(FIRST_UPDATE), session()?)
}

fn judged(held: Option<usize>, session: bool) -> Result<Option<usize>, String> {
    match (held, session) {
        (Some(drawable), _) => Ok(Some(drawable)),
        (None, true) => Err(format!(
            "the display link delivered no update in {FIRST_UPDATE:?} in a window server session; fix: run where a display link runs"
        )),
        (None, false) => {
            eprintln!("NOT RUN here: {NO_SESSION}");
            Ok(None)
        }
    }
}

const NO_SESSION: &str = "no window server session, and the display link delivers no update";

/// Whether this process is in a window server session: in the Simulator
/// always, on a Mac as its session says.
fn session() -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    return Session::now().map(|session| session.present);
    #[cfg(not(target_os = "macos"))]
    Ok(true)
}

/// Why a check on a real display link does not run here, or none where it
/// does: the link's class is absent, or the process is in no window server
/// session, where a link delivers no update. A session that cannot be read is
/// a failure, not an absence.
fn unqualified(class: bool, session: Result<bool, String>) -> Result<Option<&'static str>, String> {
    match (class, session) {
        (false, _) => Ok(Some(pacing::LINK_ABSENT)),
        (true, Ok(true)) => Ok(None),
        (true, Ok(false)) => Ok(Some(NO_SESSION)),
        (true, Err(why)) => Err(format!(
            "the window server session could not be read ({why}); fix: run the check from a login session"
        )),
    }
}

/// Whether a check on a real display link runs here, with the reason printed
/// where it does not. Every such check asks first, a seeded wrong form as the
/// right one, so a place that does not qualify is a stated skip in both.
pub(super) fn runs_here() -> bool {
    match unqualified(pacing::link_class_available(), session()).unwrap() {
        None => true,
        Some(why) => {
            eprintln!("NOT RUN here: {why}");
            false
        }
    }
}

type Qualifies = fn(bool, Result<bool, String>) -> Result<Option<&'static str>, String>;

/// A place qualifies with the class and a session, is a stated skip without
/// either, and fails where its session cannot be read.
fn a_place_is_qualified_skipped_or_failed(judge: Qualifies) -> Result<(), String> {
    let stated =
        |skip: Result<Option<&str>, String>| matches!(skip, Ok(Some(why)) if !why.is_empty());
    if judge(true, Ok(true)) != Ok(None) {
        return Err("a place with the class and a session does not qualify".into());
    }
    if !stated(judge(false, Ok(true))) || !stated(judge(true, Ok(false))) {
        return Err("a place without the class or a session is no stated skip".into());
    }
    match judge(true, Err("seeded".into())) {
        Err(why) if why.contains("could not be read") && why.contains("fix:") => Ok(()),
        other => Err(format!("a session that could not be read is {other:?}")),
    }
}

#[test]
fn a_place_with_no_display_link_is_a_stated_skip() {
    a_place_is_qualified_skipped_or_failed(unqualified).unwrap();
}

/// The wrong judge: one that takes a session it could not read for none.
#[test]
fn seeded_an_unread_session_taken_as_absent_is_refused() {
    let seeded: Qualifies = |class, session| unqualified(class, Ok(session.unwrap_or(false)));
    let refusal = a_place_is_qualified_skipped_or_failed(seeded).unwrap_err();
    assert!(
        refusal.contains("could not be read is Ok(Some("),
        "{refusal}"
    );
}

/// A check that needs a link's first callback ends where none is delivered:
/// its wait has a deadline, and what it found is a failure in a session and
/// no run outside one.
#[test]
fn a_check_ends_where_the_link_delivers_no_update() {
    let shared = pacing::Shared::default();
    let began = Instant::now();
    assert_eq!(shared.hold.held(Duration::from_millis(40)), None);
    assert!(
        began.elapsed() < Duration::from_secs(1),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(judged(Some(7), true), Ok(Some(7)));
    assert_eq!(judged(None, false), Ok(None));
    let refused = judged(None, true).unwrap_err();
    assert!(
        refused.contains("no update") && refused.contains("fix:"),
        "{refused}"
    );
}

/// The wrong wait: one with no deadline, which a link that delivers nothing
/// leaves waiting until the test stands in for the callback.
#[test]
fn seeded_a_wait_for_the_first_update_with_no_deadline_does_not_end() {
    let shared = std::sync::Arc::new(pacing::Shared::default());
    let (waits, ended) = (shared.clone(), std::sync::mpsc::channel());
    let waiter = std::thread::spawn(move || {
        let _ = ended.0.send(waits.hold.held(Duration::MAX));
    });
    assert!(
        ended.1.recv_timeout(Duration::from_millis(300)).is_err(),
        "a wait with no deadline ended with no callback"
    );
    shared.hold.state.lock().unwrap().0 = Some(7);
    shared.hold.changed.notify_all();
    assert_eq!(ended.1.recv_timeout(Duration::from_secs(5)), Ok(Some(7)));
    waiter.join().unwrap();
}

impl PacingSeed {
    pub(super) fn throws_outside_the_update(self) -> bool {
        matches!(self, Self::ThrowOutsideUpdate | Self::ThrowUnbounded)
    }
}

pub(super) const SURFACE: SurfaceId = SurfaceId(5);

pub(super) fn attached(seed: PacingSeed) -> MetalDevice {
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    d.pacing_seed = seed;
    let config = MetalSurfaceConfig {
        width: 32,
        height: 32,
        format: Format::Bgra8Unorm,
        allows_next_drawable_timeout: true,
    };
    d.attach_metal_layer(SURFACE, CAMetalLayer::new(), config)
        .unwrap();
    d
}

/// A device pacing the layer by the link, or, on a system without the link's
/// class (or the seed standing for one), `None` once the layer is shown to
/// present through `nextDrawable` instead.
pub(super) fn paced(seed: PacingSeed) -> Option<MetalDevice> {
    let mut d = attached(seed);
    let pacing = d.pace_metal_layer(SURFACE, Some(60.0)).unwrap();
    if pacing::link_class_available() && seed != PacingSeed::LinkAbsent {
        assert_eq!(pacing, Pacing::DisplayLink);
        return Some(d);
    }
    assert_eq!(pacing, Pacing::NextDrawable(pacing::LINK_ABSENT));
    presents_through_next_drawable(&mut d);
    None
}

/// The pacing checks hold where the class is absent: they assert the fallback.
#[test]
fn the_pacing_checks_assert_the_fallback_where_the_class_is_absent() {
    assert!(paced(PacingSeed::LinkAbsent).is_none());
}

/// A frame that creates a texture of the layer's extent, presents it and
/// destroys it; each call's texture has an index of its own.
pub(super) fn frame_presenting() -> Frame {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);
    let index = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let texture = Handle::new(index, 1);
    Frame {
        commands: vec![
            Command::CreateTexture(
                texture,
                TextureDesc {
                    size: Size {
                        width: 32,
                        height: 32,
                    },
                    samples: SampleCount::One,
                    usage: TextureUsage::RENDER_ATTACHMENT,
                    format: Format::Bgra8Unorm,
                    layers: 0,
                },
            ),
            Command::Present {
                target: PresentTarget::Surface {
                    surface: SURFACE,
                    texture,
                },
            },
            Command::Destroy(Kind::Texture, Handle::new(index, 1)),
        ],
        bytes: vec![],
    }
}

/// Submits `frame` and polls until it commits or faults.
pub(super) fn submit_and_wait(d: &mut MetalDevice, frame: &Frame) -> Vec<Reply> {
    let id = SubmissionId(d.serial + 1);
    d.submit(id, frame);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut replies = vec![];
    while !replies.iter().any(|r: &Reply| {
        r.submission == id && matches!(r.body, ReplyBody::Committed | ReplyBody::Fault { .. })
    }) {
        assert!(Instant::now() < deadline, "{replies:?}");
        replies.extend(d.poll());
    }
    replies
}

/// With no frame taking them, the link delivers until it pauses, and every
/// drawable it delivered is released: none is held across a missed frame.
fn missed_updates_release_their_drawables(seed: PacingSeed) -> Result<(), String> {
    let Some(d) = paced(seed) else {
        return Ok(());
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let (delivered, paused) = d.display_link_updates(SURFACE)?;
        if paused {
            if delivered != u64::from(pacing::IDLE_UPDATES) + 1 {
                return Err(format!("paused after {delivered} updates"));
            }
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("{delivered} updates and the link never paused"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // A paused link delivers nothing more.
    std::thread::sleep(Duration::from_millis(100));
    let (after, _) = d.display_link_updates(SURFACE)?;
    if after != u64::from(pacing::IDLE_UPDATES) + 1 {
        return Err(format!("{after} updates while paused"));
    }
    Ok(())
}

#[test]
fn missed_updates_release_drawables_and_the_idle_link_pauses() {
    missed_updates_release_their_drawables(PacingSeed::None).unwrap();
}

/// The seed fails only where the link paces.
fn link_paces() -> bool {
    pacing::link_class_available()
}

#[test]
fn seeded_drawable_held_across_missed_updates_is_refused() {
    if !link_paces() {
        return;
    }
    let refused = missed_updates_release_their_drawables(PacingSeed::HoldMissed).unwrap_err();
    assert!(refused.contains("never paused"), "{refused}");
}

#[test]
fn taking_an_update_resumes_a_paused_link() {
    let Some(mut d) = paced(PacingSeed::None) else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while !d.display_link_updates(SURFACE).unwrap().1 {
        assert!(Instant::now() < deadline, "link never paused");
        std::thread::sleep(Duration::from_millis(5));
    }
    let update = d
        .next_display_update(SURFACE, Duration::from_secs(1))
        .unwrap()
        .expect("a resumed link delivers");
    assert_eq!(update.serial, u64::from(pacing::IDLE_UPDATES) + 2);
    assert!(update.target_presentation >= update.target);
}

/// Stopping joins the pacing thread: nothing it owned outlives the detach.
fn stop_releases_everything(seed: PacingSeed) -> usize {
    let Some(mut d) = paced(seed) else {
        return 0;
    };
    d.next_display_update(SURFACE, Duration::from_secs(1))
        .unwrap()
        .expect("an update");
    let probe = d.pacing_probe(SURFACE).unwrap();
    d.detach_surface(SURFACE);
    probe.alive()
}

#[test]
fn stopping_joins_the_pacing_thread() {
    for _ in 0..20 {
        assert_eq!(stop_releases_everything(PacingSeed::None), 0);
    }
}

#[test]
fn seeded_unjoined_pacing_thread_is_refused() {
    assert!(!link_paces() || stop_releases_everything(PacingSeed::Unjoined) > 0);
}

#[test]
fn an_exception_in_the_update_is_a_fault_and_stops_the_link() {
    let Some(mut d) = paced(PacingSeed::ThrowInUpdate) else {
        return;
    };
    let probe = d.pacing_probe(SURFACE).unwrap();
    let fault = d
        .next_display_update(SURFACE, Duration::from_secs(1))
        .unwrap_err();
    assert!(fault.contains("Objective-C exception"), "{fault}");
    assert_eq!(
        d.metal_pacing(SURFACE),
        Some(Pacing::NextDrawable("CAMetalDisplayLink faulted"))
    );
    assert_eq!(probe.alive(), 0);
}

/// Where the class is absent the layer keeps `nextDrawable`, and a frame presents through it.
#[test]
fn without_the_link_class_the_layer_presents_through_next_drawable() {
    let mut d = attached(PacingSeed::LinkAbsent);
    let pacing = d.pace_metal_layer(SURFACE, None).unwrap();
    assert_eq!(pacing, Pacing::NextDrawable(pacing::LINK_ABSENT));
    assert_eq!(d.metal_pacing(SURFACE), Some(pacing));
    assert!(d.next_display_update(SURFACE, Duration::ZERO).is_err());
    presents_through_next_drawable(&mut d);
}

pub(super) fn presents_through_next_drawable(d: &mut MetalDevice) {
    d.reset_counters();
    let replies = submit_and_wait(d, &frame_presenting());
    assert!(
        !replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. })),
        "{replies:?}"
    );
    assert_eq!(d.counters().presents, 1);
}

/// An exception that leaves the update is caught by the pacing run loop's boundary.
#[test]
fn an_exception_leaving_the_update_is_caught_by_the_run_loop_boundary() {
    let Some(mut d) = paced(PacingSeed::ThrowOutsideUpdate) else {
        return;
    };
    let probe = d.pacing_probe(SURFACE).unwrap();
    let fault = d
        .next_display_update(SURFACE, Duration::from_secs(1))
        .unwrap_err();
    assert!(fault.contains("run loop raised an exception"), "{fault}");
    // The system frames the exception unwound keep what they retained: at
    // most the pacing state, which the delegate they retain holds. The
    // update's own boundary is the one that leaves nothing behind.
    let alive = probe.alive();
    eprintln!("left alive after an exception escaped the update: {alive}");
    assert!(
        alive <= 1,
        "{alive} pacing objects outlived the escaped exception"
    );
}

/// With neither boundary, the exception reaches Rust and the process aborts;
/// the check runs that seed in a child process of this test.
#[cfg(target_os = "macos")]
#[test]
fn seeded_exception_outside_the_boundary_aborts_the_process() {
    const NAME: &str = "pacing_tests::seeded_exception_outside_the_boundary_aborts_the_process";
    if std::env::var_os("EXACT_PACING_SEED_CHILD").is_some() {
        let Some(mut d) = paced(PacingSeed::ThrowUnbounded) else {
            panic!("no link to throw from: foreign exception not raised");
        };
        let _ = d.next_display_update(SURFACE, Duration::from_secs(1));
        return;
    }
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env("EXACT_PACING_SEED_CHILD", "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&child.stderr);
    assert!(
        !child.status.success(),
        "the seeded child survived: {stderr}"
    );
    assert!(stderr.contains("foreign exception"), "{stderr}");
}

/// A link that fails to start leaves the layer on `nextDrawable`, presenting.
#[test]
fn a_link_that_fails_to_start_leaves_the_layer_on_next_drawable() {
    if !pacing::link_class_available() {
        return;
    }
    let mut d = attached(PacingSeed::ThrowOnStart);
    let refused = d.pace_metal_layer(SURFACE, None).unwrap_err();
    assert!(refused.contains("Objective-C exception"), "{refused}");
    assert_eq!(
        d.metal_pacing(SURFACE),
        Some(Pacing::NextDrawable("CAMetalDisplayLink did not start"))
    );
    presents_through_next_drawable(&mut d);
}

/// A callback that began before a resize away and back publishes nothing,
/// though its drawable has the layer's extent again.
#[test]
fn a_callback_begun_before_a_resize_away_and_back_is_retired() {
    let Some(mut d) = paced(PacingSeed::HoldUpdate) else {
        return;
    };
    let shared = d.pacer(SURFACE).unwrap().shared.clone();
    let Some(held) = first_update(&shared).unwrap() else {
        return;
    };
    d.resize_metal_layer(SURFACE, 16, 16).unwrap();
    d.resize_metal_layer(SURFACE, 32, 32).unwrap();
    shared.hold.open();
    let update = d
        .next_display_update(SURFACE, Duration::from_secs(1))
        .unwrap()
        .expect("an update after the resize");
    assert_ne!(
        update.drawable_id, held,
        "the held callback's drawable was handed on"
    );
}

/// An update handed to a frame the host abandons is released before the next
/// wait begins, not when it ends.
#[test]
fn an_abandoned_handoff_is_released_before_the_next_wait() {
    let Some(mut d) = paced(PacingSeed::None) else {
        return;
    };
    d.next_display_update(SURFACE, Duration::from_secs(1))
        .unwrap()
        .expect("an update");
    let handed = match &d.layers[&SURFACE].source {
        surface::NextDrawable::Paced(pending) => ffi::WatchDrawable::new(&pending.drawable.0),
        _ => panic!("no drawable handed"),
    };
    let shared = d.pacer(SURFACE).unwrap().shared.clone();
    *shared.hold.watch.lock().unwrap() = (Some(handed), None);
    // The next update's callback, which runs while the GPU thread waits,
    // looks at whether the abandoned drawable is still alive.
    d.next_display_update(SURFACE, Duration::from_secs(1))
        .unwrap()
        .expect("an update");
    let alive = shared.hold.watch.lock().unwrap().1;
    assert_eq!(
        alive,
        Some(false),
        "the abandoned handoff was held across the wait"
    );
}

/// The weak import finds the class exactly where the system has it, so no
/// check above passes by taking the fallback on a system with the link. The
/// version lookup that judges it runs on the Mac only.
#[cfg(target_os = "macos")]
#[test]
fn the_weak_import_finds_the_class_where_the_system_has_it() {
    assert_eq!(
        pacing::link_class_available(),
        objc2::available!(macos = 14.0)
    );
}

/// A job sent while the pacing thread is between runs of its loop is taken
/// at once, though no source of the run loop fires: here the link is paused,
/// so a lost stop would leave the loop asleep for a minute.
#[test]
fn a_job_sent_between_runs_of_the_pacing_loop_is_taken_at_once() {
    let Some(mut d) = paced(PacingSeed::HoldBetweenRuns) else {
        return;
    };
    let shared = d.pacer(SURFACE).unwrap().shared.clone();
    assert!(shared.hold.held(FIRST_UPDATE).is_some());
    d.pacer(SURFACE).unwrap().link.resume().unwrap();
    shared.hold.open();
    let begun = Instant::now();
    let update = d
        .next_display_update(SURFACE, Duration::from_secs(2))
        .unwrap();
    assert!(
        update.is_some(),
        "the resume was not taken within {:?}",
        begun.elapsed()
    );
}

/// A device dropped while its link has not let go leaves the layer claimed:
/// another device's attach is refused, naming the retry, and a retry takes the
/// layer once the link has let go. A check that attaches one layer to a
/// device after another retries so.
#[test]
fn a_layer_is_attached_again_once_its_dropped_devices_link_lets_go() {
    if !pacing::link_class_available() {
        return;
    }
    let layer = CAMetalLayer::new();
    let config = MetalSurfaceConfig {
        width: 32,
        height: 32,
        format: Format::Bgra8Unorm,
        allows_next_drawable_timeout: true,
    };
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    d.pacing_seed = PacingSeed::HoldUpdate;
    d.attach_metal_layer(SURFACE, layer.clone(), config)
        .unwrap();
    d.pace_metal_layer(SURFACE, Some(60.0)).unwrap();
    // The link's first update is held in its callback, so its stop cannot finish.
    let shared = d.pacer(SURFACE).unwrap().shared.clone();
    if first_update(&shared).unwrap().is_none() {
        return;
    }
    drop(d);
    let mut next = MetalDevice::new(Capabilities::default()).unwrap();
    let refused = next
        .attach_metal_layer(SURFACE, layer.clone(), config)
        .unwrap_err();
    assert!(
        refused.contains("has not let go") && refused.contains("retry after the link stops"),
        "{refused}"
    );
    shared.hold.open();
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        match next.attach_metal_layer(SURFACE, layer.clone(), config) {
            Err(held) if held.contains("has not let go") && Instant::now() < limit => {
                std::thread::sleep(Duration::from_millis(2));
            }
            attached => break attached.unwrap(),
        }
    }
    presents_through_next_drawable(&mut next);
}
