use super::*;
use crate::{FrameHandle, ShellCrossing};
use std::collections::VecDeque;
use std::sync::Arc;
use std::thread::ThreadId;

#[derive(Default)]
pub(crate) struct TestWindow(Option<mpsc::Sender<ThreadId>>);

impl Drop for TestWindow {
    fn drop(&mut self) {
        if let Some(released) = self.0.take() {
            released.send(thread::current().id()).unwrap();
        }
    }
}

const WAIT: Duration = Duration::from_secs(2);
type Gate = (mpsc::Sender<()>, mpsc::Receiver<()>);
type Attempts = Vec<(ThreadId, i32)>;

struct Manager {
    listener: Option<(Callback, *mut c_void)>,
    remove_codes: VecDeque<i32>,
    register_code: i32,
    initial_status: i32,
    status_after_initial_read: Option<i32>,
    notice_during_registration: Option<i32>,
    notices_during_initial_reads: VecDeque<i32>,
    removes_on_error: bool,
    report_inline: bool,
    attempts: Attempts,
    release: Option<mpsc::Sender<Attempts>>,
    register_gate: Option<Gate>,
    retry_gate: Option<Gate>,
}

// The double is moved to the worker before a listener is installed.
unsafe impl Send for Manager {}

impl Default for Manager {
    fn default() -> Self {
        Self {
            listener: None,
            remove_codes: VecDeque::new(),
            register_code: 0,
            initial_status: 3,
            status_after_initial_read: None,
            notice_during_registration: None,
            notices_during_initial_reads: VecDeque::new(),
            removes_on_error: false,
            report_inline: false,
            attempts: Vec::new(),
            release: None,
            register_gate: None,
            retry_gate: None,
        }
    }
}

fn acquire(manager: Manager) -> *mut c_void {
    Box::into_raw(Box::new(manager)).cast()
}

#[no_mangle]
extern "C" fn AThermal_acquireManager() -> *mut c_void {
    acquire(Manager::default())
}

#[no_mangle]
unsafe extern "C" fn AThermal_releaseManager(manager: *mut c_void) {
    let manager = unsafe { Box::from_raw(manager.cast::<Manager>()) };
    assert!(manager.listener.is_none(), "released a registered manager");
    if let Some(release) = manager.release {
        release.send(manager.attempts).unwrap();
    }
}

#[no_mangle]
unsafe extern "C" fn AThermal_getCurrentThermalStatus(manager: *mut c_void) -> i32 {
    let manager = unsafe { &mut *manager.cast::<Manager>() };
    let reading = manager.initial_status;
    if let Some(status) = manager.notices_during_initial_reads.pop_front() {
        let (callback, data) = manager.listener.unwrap();
        unsafe { callback(data, status) };
    }
    if let Some(status) = manager.status_after_initial_read.take() {
        manager.initial_status = status;
    }
    reading
}

fn hold(gate: Option<Gate>) {
    if let Some((entered, resume)) = gate {
        entered.send(()).unwrap();
        resume.recv_timeout(WAIT).unwrap();
    }
}

#[no_mangle]
unsafe extern "C" fn AThermal_registerThermalStatusListener(
    manager: *mut c_void,
    callback: Callback,
    data: *mut c_void,
) -> i32 {
    let manager = unsafe { &mut *manager.cast::<Manager>() };
    hold(manager.register_gate.take());
    if manager.register_code == 0 {
        manager.listener = Some((callback, data));
        if let Some(status) = manager.notice_during_registration {
            unsafe { callback(data, status) };
        }
    }
    manager.register_code
}

#[no_mangle]
unsafe extern "C" fn AThermal_unregisterThermalStatusListener(
    manager: *mut c_void,
    callback: Callback,
    data: *mut c_void,
) -> i32 {
    let manager = unsafe { &mut *manager.cast::<Manager>() };
    let code = if let Some((registered, context)) = manager.listener {
        assert!(std::ptr::fn_addr_eq(callback, registered));
        assert_eq!(data, context);
        manager.remove_codes.pop_front().unwrap_or(0)
    } else {
        libc::EINVAL
    };
    manager.attempts.push((thread::current().id(), code));
    if matches!(code, 0 | libc::EINVAL) {
        hold(manager.retry_gate.take());
        manager.listener = None;
    } else {
        if manager.removes_on_error {
            manager.listener = None;
        }
        if manager.report_inline {
            eprintln!("Unregister the Android thermal listener: {code}");
        }
    }
    code
}

fn context(main: &MainHandle<TestWindow>) -> Context {
    (Arc::downgrade(&main.0), LaunchClock::for_activity())
}

fn mount_with(
    register: impl FnOnce(Context) -> Result<Registration, String> + Send + 'static,
    main: &MainHandle<TestWindow>,
) -> Thermal {
    let ctx = context(main);
    let (started, ready) = mpsc::channel();
    let thermal = Thermal::spawn(
        move || register(ctx),
        move || {
            started.send(()).unwrap();
            Ok(())
        },
        Arc::new(|result| panic!("{result:?}")),
    )
    .unwrap();
    ready.recv_timeout(WAIT).unwrap();
    thermal
}

pub(crate) const STATUSES: [i32; 10] = [3, 0, 1, 2, 3, 4, 5, 6, 73, -1];

pub(crate) fn raw_statuses(encode: impl Fn(i32) -> i32) -> Vec<Lifecycle> {
    let (main, mut frame) = ShellCrossing::new().split();
    let registration = Registration::start(context(&main), AThermal_acquireManager()).unwrap();
    registration.initial().unwrap();
    let manager = unsafe { &*registration.manager.as_ptr().cast::<Manager>() };
    let (notice, data) = manager.listener.unwrap();
    for &status in &STATUSES[1..] {
        unsafe { notice(data, encode(status)) };
    }
    drop(registration);
    frame
        .drain()
        .lifecycle
        .into_iter()
        .map(|record| {
            assert!(record.at_ns > 0);
            record.edge
        })
        .collect()
}

pub(crate) fn failed_removal(
    report_inline: bool,
) -> (MainHandle<TestWindow>, FrameHandle<TestWindow>) {
    let (main, frame) = ShellCrossing::new().split();
    let (release, released) = mpsc::channel();
    let manager = Manager {
        remove_codes: [libc::EPIPE].into(),
        report_inline,
        release: Some(release),
        ..Manager::default()
    };
    if report_inline {
        let registration = Registration::start(context(&main), acquire(manager)).unwrap();
        main.lifecycle(Lifecycle::Destroy, 800, 8);
        println!("unregistering the thermal listener");
        assert_eq!(registration.unregister(), Err(libc::EPIPE));
        unreachable!("the inline diagnostic should block the Activity");
    }
    let thermal = mount_with(move |ctx| Registration::start(ctx, acquire(manager)), &main);
    main.lifecycle(Lifecycle::Destroy, 800, 8);
    println!("unregistering the thermal listener");
    drop(thermal);
    println!("thermal teardown returned");
    released.recv_timeout(WAIT).unwrap();
    (main, frame)
}

fn retry_releases_context(
    failures: usize,
    confirmed: i32,
    retain_extra_context: bool,
) -> Result<(), &'static str> {
    let (main, _frame) = ShellCrossing::new().split();
    let (send, received) = mpsc::channel();
    let (entered, retrying) = mpsc::channel();
    let (resume, waiting) = mpsc::channel();
    let manager = Manager {
        remove_codes: vec![libc::EPIPE; failures].into(),
        removes_on_error: confirmed == libc::EINVAL,
        release: Some(send),
        retry_gate: Some((entered, waiting)),
        ..Manager::default()
    };
    let thermal = mount_with(move |ctx| Registration::start(ctx, acquire(manager)), &main);
    let activity = thread::current().id();
    assert_eq!(Arc::weak_count(&main.0), 1);
    let _retained = retain_extra_context.then(|| Arc::downgrade(&main.0));
    drop(thermal);
    retrying.recv_timeout(WAIT).unwrap();
    assert_eq!(
        Arc::weak_count(&main.0),
        1 + usize::from(retain_extra_context)
    );
    resume.send(()).unwrap();
    let attempts = received.recv_timeout(WAIT).unwrap();
    assert_eq!(attempts.len(), failures + 1);
    for &(thread, code) in &attempts[..failures] {
        assert_ne!(thread, activity);
        assert_eq!(thread, attempts[0].0);
        assert_eq!(code, libc::EPIPE);
    }
    assert_eq!(attempts[failures], (attempts[0].0, confirmed));
    if Arc::weak_count(&main.0) != 0 {
        return Err("unregistration did not free the callback context");
    }
    Ok(())
}

#[test]
fn transient_unregister_failure_retries_off_main_and_releases_the_context() {
    retry_releases_context(1, 0, false).unwrap();
}

#[test]
fn thermal_unregister_recovers_on_the_sixth_attempt() {
    retry_releases_context(5, 0, false).unwrap();
}

#[test]
fn retry_that_confirms_the_listener_is_already_absent_releases_the_context() {
    retry_releases_context(1, libc::EINVAL, false).unwrap();
}

#[test]
fn seeded_retained_thermal_context_fails_after_confirmed_unregister() {
    assert_eq!(
        retry_releases_context(1, 0, true),
        Err("unregistration did not free the callback context")
    );
}

fn teardown_while_platform_is_removing(inline: bool) -> Result<(), &'static str> {
    let (main, mut frame) = ShellCrossing::new().split();
    let (released, release) = mpsc::channel();
    let (entered, removal) = mpsc::channel();
    let (resume, waiting) = mpsc::channel();
    let (returned, activity) = mpsc::channel();
    let manager = Manager {
        release: Some(released),
        retry_gate: Some((entered, waiting)),
        ..Manager::default()
    };
    thread::scope(|scope| {
        scope.spawn(move || {
            if inline {
                let registration = Registration::start(context(&main), acquire(manager)).unwrap();
                assert!(main.lifecycle(Lifecycle::Destroy, 800, 8));
                drop(registration);
            } else {
                let thermal =
                    mount_with(move |ctx| Registration::start(ctx, acquire(manager)), &main);
                assert!(main.lifecycle(Lifecycle::Destroy, 800, 8));
                drop(thermal);
            }
            returned.send(()).unwrap();
        });
        removal.recv_timeout(WAIT).unwrap();
        let returned_while_held = activity.recv_timeout(Duration::from_millis(250)).is_ok();
        resume.send(()).unwrap();
        assert_eq!(release.recv_timeout(WAIT).unwrap().len(), 1);
        assert!(frame
            .drain()
            .lifecycle
            .iter()
            .any(|edge| edge.edge == Lifecycle::Destroy));
        returned_while_held
            .then_some(())
            .ok_or("Activity teardown waited for thermal removal")
    })
}

#[test]
fn destroy_returns_while_the_first_successful_thermal_removal_is_held() {
    teardown_while_platform_is_removing(false).unwrap();
}

#[test]
fn seeded_inline_first_thermal_removal_blocks_destroy() {
    assert_eq!(
        teardown_while_platform_is_removing(true),
        Err("Activity teardown waited for thermal removal")
    );
}

fn opening_during_registration(inline: bool) -> Result<(), &'static str> {
    let (main, mut frame) = ShellCrossing::new().split();
    let (entered, held) = mpsc::channel();
    let (resume, waiting) = mpsc::channel();
    let (opened, activity) = mpsc::channel();
    let (mounted, mount) = mpsc::channel();
    let (released, release) = mpsc::channel();
    let manager = Manager {
        register_gate: Some((entered, waiting)),
        release: Some(released),
        ..Manager::default()
    };
    thread::scope(|scope| {
        scope.spawn(move || {
            let opened_surface = Thermal::open_with(
                main,
                LaunchClock::for_activity(),
                Arc::new(|status| panic!("{status:?}")),
                |_| {
                    Ok(move || {
                        mounted.send(thread::current().id()).unwrap();
                        Ok(())
                    })
                },
                |ctx, start, report| {
                    let register = move || Registration::start(ctx, acquire(manager));
                    if inline {
                        let registration = register()?;
                        registration.initial()?;
                        start()?;
                        drop(registration);
                        return Ok(Thermal {
                            _stop: mpsc::channel().0,
                        });
                    }
                    Thermal::spawn(register, start, report)
                },
            );
            opened
                .send((opened_surface, thread::current().id()))
                .unwrap();
        });
        held.recv_timeout(WAIT).unwrap();
        let early = activity.recv_timeout(Duration::from_millis(250));
        assert!(mount.try_recv().is_err());
        assert!(frame.drain().lifecycle.is_empty());
        resume.send(()).unwrap();
        let returned_while_held = early.is_ok();
        let (surface, activity_thread) = match early {
            Ok(open) => open,
            Err(_) => activity.recv_timeout(WAIT).unwrap(),
        };
        assert!(surface.is_some());
        let worker = mount.recv_timeout(WAIT).unwrap();
        let batch = frame.drain();
        assert_eq!(batch.lifecycle.len(), 1);
        assert_eq!(batch.lifecycle[0].edge, Lifecycle::Thermal(3));
        drop(surface);
        assert_eq!(release.recv_timeout(WAIT).unwrap(), [(worker, 0)]);
        if !returned_while_held {
            return Err("nativeOpen waited for thermal registration");
        }
        assert_ne!(worker, activity_thread);
        Ok(())
    })
}

#[test]
fn native_open_returns_while_platform_thermal_registration_is_held() {
    opening_during_registration(false).unwrap();
}

#[test]
fn seeded_inline_thermal_registration_blocks_native_open() {
    assert_eq!(
        opening_during_registration(true),
        Err("nativeOpen waited for thermal registration")
    );
}

#[test]
fn platform_initial_status_reaches_the_frame_thread_and_setup_failures_are_reported() {
    let (main, frame) = ShellCrossing::new().split();
    let (started, ready) = mpsc::channel();
    let mut frame_thread = None;
    let mounted = Thermal::open(
        main,
        LaunchClock::for_activity(),
        Arc::new(|result| panic!("{result:?}")),
        |report| {
            let (start, id) = super::start_frame(
                frame,
                move |frame| {
                    started
                        .send((thread::current().id(), frame.drain().lifecycle))
                        .unwrap();
                    Ok(())
                },
                report,
            )?;
            frame_thread = Some(id);
            Ok(start)
        },
    )
    .unwrap();
    let (on_thread, batch) = ready.recv_timeout(WAIT).unwrap();
    assert_eq!(frame_thread, Some(on_thread));
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].edge, Lifecycle::Thermal(3));
    drop(mounted);

    for manager in [
        Manager {
            register_code: libc::EPIPE,
            ..Manager::default()
        },
        Manager {
            initial_status: -libc::EPIPE,
            ..Manager::default()
        },
    ] {
        let (main, mut frame) = ShellCrossing::new().split();
        let stage = if manager.register_code != 0 {
            "Register"
        } else {
            "Read"
        };
        let (failure, failed) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let manager = Manager {
            release: Some(release),
            ..manager
        };
        let ctx = context(&main);
        let _thermal = Thermal::spawn(
            move || Registration::start(ctx, acquire(manager)),
            || panic!("a failed thermal setup started the product"),
            Arc::new(move |result| failure.send((thread::current().id(), result)).unwrap()),
        )
        .unwrap();
        let (worker, reason) = failed.recv_timeout(WAIT).unwrap();
        assert_ne!(worker, thread::current().id());
        assert!(reason.unwrap_err().starts_with(stage));
        released.recv_timeout(WAIT).unwrap();
        assert!(frame.drain().lifecycle.is_empty());
    }
}

#[test]
fn asynchronous_launch_refusal_closes_the_crossing_before_reporting() {
    let (main, mut frame) = ShellCrossing::new().split();
    let callback_main = MainHandle(main.0.clone());
    let activity = thread::current().id();
    let (failure, failed) = mpsc::channel();
    let _mounted = Thermal::open(
        main,
        LaunchClock::for_activity(),
        Arc::new(move |status| {
            let accepted = callback_main.lifecycle(Lifecycle::Start, 800, 8);
            failure
                .send((thread::current().id(), accepted, status))
                .unwrap();
        }),
        |_| Ok(|| Err("Choose a supported game.".into())),
    )
    .unwrap();
    let (worker, accepted, status) = failed.recv_timeout(WAIT).unwrap();
    assert_ne!(worker, activity);
    assert!(!accepted);
    assert_eq!(status, Err("Choose a supported game.".into()));
    assert_eq!(
        frame
            .drain()
            .lifecycle
            .into_iter()
            .map(|edge| edge.edge)
            .collect::<Vec<_>>(),
        [Lifecycle::Thermal(3), Lifecycle::Destroy]
    );
}

fn closed_during_registration(
    null_surface: bool,
    bypass_cancellation: bool,
) -> Result<(), &'static str> {
    let (main, mut frame) = ShellCrossing::new().split();
    let (entered, held) = mpsc::channel();
    let (resume, waiting) = mpsc::channel();
    let (registered, release) = mpsc::channel();
    let (start, started) = mpsc::channel();
    let manager = Manager {
        register_gate: Some((entered, waiting)),
        release: Some(registered),
        ..Manager::default()
    };
    let (failure, failed) = mpsc::channel();
    let (mut surface, thermal) = Thermal::open_with(
        main,
        LaunchClock::for_activity(),
        Arc::new(move |status| failure.send(status).unwrap()),
        |_| {
            Ok(move || {
                start.send(()).unwrap();
                Ok(())
            })
        },
        |ctx, start, report| {
            let unguarded = start.clone();
            Thermal::spawn(
                move || {
                    let registration = Registration::start(ctx, acquire(manager))?;
                    if bypass_cancellation {
                        unguarded()?;
                    }
                    Ok(registration)
                },
                start,
                report,
            )
        },
    )
    .unwrap();
    held.recv_timeout(WAIT).unwrap();
    let thermal = if null_surface {
        surface.created(1, None, (800, 8));
        assert_eq!(
            failed.try_recv(),
            Ok(Err("Restore the Android display surface.".into()))
        );
        Some(thermal)
    } else {
        assert!(surface.main.lifecycle(Lifecycle::Destroy, 800, 8));
        drop(thermal);
        None
    };
    resume.send(()).unwrap();
    let startup = started.recv_timeout(WAIT);
    if startup == Ok(()) {
        drop(thermal);
        release.recv_timeout(WAIT).unwrap();
        return Err("terminal closure did not cancel product startup");
    }
    assert_eq!(startup, Err(mpsc::RecvTimeoutError::Disconnected));
    let attempts = release.recv_timeout(WAIT).unwrap();
    drop(thermal);
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].1, 0);
    assert_eq!(started.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    let batch = frame.drain();
    assert_eq!(batch.lifecycle.len(), 1);
    assert_eq!(batch.lifecycle[0].edge, Lifecycle::Destroy);
    assert!(failed.try_recv().is_err());
    Ok(())
}

#[test]
fn destroy_during_registration_releases_without_starting_the_product() {
    closed_during_registration(false, false).unwrap();
}

#[test]
fn null_surface_during_registration_cancels_startup_with_the_handle_still_live() {
    closed_during_registration(true, false).unwrap();
}

#[test]
fn seeded_unguarded_start_runs_after_terminal_surface_failure() {
    assert_eq!(
        closed_during_registration(true, true),
        Err("terminal closure did not cancel product startup")
    );
}

fn release_while_thermal_removal_is_held(
    before_claim: bool,
    null_surface: bool,
    release_on_thermal: bool,
) -> Result<(), &'static str> {
    let (main, frame) = ShellCrossing::with_bound(Duration::from_millis(200)).split();
    let (entered, waiting) = mpsc::channel();
    let (resume, held) = mpsc::channel();
    let mut gate = Some((entered, held));
    let (removing, removal_held) = mpsc::channel();
    let (finish, held_until_finish) = mpsc::channel();
    let (released, release) = mpsc::channel();
    let (start, started) = mpsc::channel();
    let (released_window, window_release) = mpsc::channel();
    let mut owner = None;
    let manager = Manager {
        register_gate: (!before_claim).then(|| gate.take().unwrap()),
        retry_gate: Some((removing, held_until_finish)),
        remove_codes: [libc::EAGAIN, 0].into(),
        release: Some(released),
        ..Manager::default()
    };
    let (failure, failed) = mpsc::channel();
    let (mut surface, thermal) = Thermal::open_with(
        main,
        LaunchClock::for_activity(),
        Arc::new(move |status| failure.send(status).unwrap()),
        |report| {
            let (start_frame, id): (Box<dyn FnOnce() -> Result<(), String> + Send>, _) =
                if release_on_thermal {
                    let parked = thread::spawn(|| {});
                    let id = parked.thread().id();
                    parked.join().unwrap();
                    (
                        Box::new(move || {
                            drop(frame);
                            start.send(()).unwrap();
                            Ok(())
                        }),
                        id,
                    )
                } else {
                    let (start_frame, id) = super::start_frame(
                        frame,
                        move |_| {
                            start.send(()).unwrap();
                            Ok(())
                        },
                        report,
                    )?;
                    (Box::new(start_frame), id)
                };
            owner = Some(id);
            Ok(start_frame)
        },
        |ctx, start, report| {
            Thermal::spawn_with(
                move || Registration::start(ctx, acquire(manager)),
                start,
                report,
                move || hold(gate),
            )
        },
    )
    .unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    surface.created(1, Some(TestWindow(Some(released_window))), (700, 7));
    if null_surface {
        surface.created(2, None, (800, 8));
        assert_eq!(
            failed.try_recv(),
            Ok(Err("Restore the Android display surface.".into()))
        );
    } else {
        assert!(surface.main.lifecycle(Lifecycle::Destroy, 800, 8));
    }
    // Leave registration (or the startup claim) held until a cancellation
    // has had a chance to release the staged window independently.
    let before_resume = window_release.recv_timeout(Duration::from_millis(500));
    resume.send(()).unwrap();
    let reached_unregister = removal_held.recv_timeout(Duration::from_millis(500));
    let startup = started.try_recv();
    let outcome = surface.destroyed(1, 900);
    assert!(release.try_recv().is_err());
    finish.send(()).unwrap();
    drop(thermal);
    let attempts = release.recv_timeout(WAIT).unwrap();
    assert_eq!(
        attempts.iter().map(|(_, code)| *code).collect::<Vec<_>>(),
        [libc::EAGAIN, 0]
    );
    assert_ne!(startup, Ok(()), "terminal closure lost to product startup");
    reached_unregister.unwrap();
    assert_eq!(
        outcome,
        Some(crate::WaitOutcome::Completed),
        "thermal unregister held the window past its deadline"
    );
    assert_eq!(startup, Err(mpsc::TryRecvError::Disconnected));
    assert!(failed.try_recv().is_err());
    let released_on = before_resume
        .or_else(|_| window_release.recv_timeout(WAIT))
        .unwrap();
    if Some(released_on) != owner {
        return Err("the staged window was released off the frame thread");
    }
    assert_eq!(before_resume, Ok(released_on));
    Ok(())
}

#[test]
fn destroy_during_registration_releases_the_window_before_retrying_unregister() {
    release_while_thermal_removal_is_held(false, false, false).unwrap();
}

#[test]
fn seeded_thermal_worker_ownership_releases_the_window_on_the_wrong_thread() {
    assert_eq!(
        release_while_thermal_removal_is_held(false, false, true),
        Err("the staged window was released off the frame thread")
    );
}

#[test]
fn terminal_close_at_the_startup_claim_releases_the_window_before_retrying_unregister() {
    for null_surface in [false, true] {
        release_while_thermal_removal_is_held(true, null_surface, false).unwrap();
    }
}

#[test]
fn terminal_close_after_a_startup_claim_reaches_the_starting_product() {
    let (main, mut frame) = ShellCrossing::new().split();
    let (entered, waiting) = mpsc::channel();
    let (resume, held) = mpsc::channel();
    let (delivered, received) = mpsc::channel();
    let (surface, _thermal) = Thermal::open(
        main,
        LaunchClock::for_activity(),
        Arc::new(|result| panic!("{result:?}")),
        |_| {
            Ok(move || {
                hold(Some((entered, held)));
                delivered.send(frame.drain().lifecycle).unwrap();
                Ok(())
            })
        },
    )
    .unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    assert!(surface.main.lifecycle(Lifecycle::Destroy, 800, 8));
    resume.send(()).unwrap();
    let records = received.recv_timeout(WAIT).unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].edge, Lifecycle::Thermal(3));
    assert_eq!(
        (records[1].edge, records[1].at_ns),
        (Lifecycle::Destroy, 800)
    );
}

fn mounted_thermal_reading(repost_initial: bool) -> Result<(), Vec<Lifecycle>> {
    let (main, mut frame) = ShellCrossing::new().split();
    let (started, ready) = mpsc::channel();
    let manager = Manager {
        initial_status: 0,
        notices_during_initial_reads: [3].into(),
        status_after_initial_read: Some(3),
        ..Manager::default()
    };
    let ctx = context(&main);
    let _thermal = Thermal::spawn(
        move || Registration::start(ctx, acquire(manager)),
        move || {
            if repost_initial {
                main.background_lifecycle(Lifecycle::Thermal(0), 800, 8);
            }
            started.send(()).unwrap();
            Ok(())
        },
        Arc::new(|result| panic!("{result:?}")),
    )
    .unwrap();
    ready.recv_timeout(WAIT).unwrap();
    let observed: Vec<_> = frame
        .drain()
        .lifecycle
        .into_iter()
        .map(|edge| edge.edge)
        .collect();
    (observed == [Lifecycle::Thermal(3)])
        .then_some(())
        .ok_or(observed)
}

#[test]
fn listener_before_the_initial_read_does_not_replace_the_newer_reading() {
    let (main, mut frame) = ShellCrossing::new().split();
    let registration = Registration::start(
        context(&main),
        acquire(Manager {
            notice_during_registration: Some(0),
            initial_status: 3,
            ..Manager::default()
        }),
    )
    .unwrap();
    registration.initial().unwrap();
    assert_eq!(
        frame
            .drain()
            .lifecycle
            .into_iter()
            .map(|edge| edge.edge)
            .collect::<Vec<_>>(),
        [Lifecycle::Thermal(0), Lifecycle::Thermal(3)]
    );
}

#[test]
fn callback_between_thermal_read_and_publication_wins_before_startup() {
    mounted_thermal_reading(false).unwrap();
}

#[test]
fn seeded_publishing_the_older_thermal_reading_after_the_callback_is_refused() {
    assert_eq!(
        mounted_thermal_reading(true),
        Err(vec![Lifecycle::Thermal(3), Lifecycle::Thermal(0)])
    );
}

#[test]
fn callback_before_a_newer_query_does_not_hide_the_new_reading() {
    let (main, mut frame) = ShellCrossing::new().split();
    let registration = Registration::start(
        context(&main),
        acquire(Manager {
            notices_during_initial_reads: [1].into(),
            ..Manager::default()
        }),
    )
    .unwrap();
    registration.initial().unwrap();
    assert_eq!(
        frame
            .drain()
            .lifecycle
            .into_iter()
            .map(|edge| edge.edge)
            .collect::<Vec<_>>(),
        [Lifecycle::Thermal(1), Lifecycle::Thermal(3)]
    );
}

#[test]
fn an_initial_thermal_error_is_retried_after_a_listener_update() {
    let (main, mut frame) = ShellCrossing::new().split();
    let registration = Registration::start(
        context(&main),
        acquire(Manager {
            initial_status: -1,
            notices_during_initial_reads: [3].into(),
            status_after_initial_read: Some(4),
            ..Manager::default()
        }),
    )
    .unwrap();
    registration.initial().unwrap();
    assert_eq!(
        frame
            .drain()
            .lifecycle
            .into_iter()
            .map(|record| record.edge)
            .collect::<Vec<_>>(),
        [Lifecycle::Thermal(3), Lifecycle::Thermal(4)]
    );
}

fn initial_reading(manager: Manager) -> (Result<(), String>, Vec<Lifecycle>) {
    let (main, mut frame) = ShellCrossing::new().split();
    let registration = Registration::start(context(&main), acquire(manager)).unwrap();
    let initial = registration.initial();
    let edges = frame
        .drain()
        .lifecycle
        .into_iter()
        .map(|record| record.edge);
    (initial, edges.collect())
}

#[test]
fn a_status_published_during_registration_counts_as_the_initial_reading() {
    let reading = initial_reading(Manager {
        notice_during_registration: Some(3),
        initial_status: -1,
        ..Manager::default()
    });
    assert_eq!(reading, (Ok(()), vec![Lifecycle::Thermal(3)]));
}

#[test]
fn a_status_published_during_a_failed_query_counts_after_the_retry_fails() {
    let reading = initial_reading(Manager {
        initial_status: -1,
        notices_during_initial_reads: [3].into(),
        ..Manager::default()
    });
    assert_eq!(reading, (Ok(()), vec![Lifecycle::Thermal(3)]));
}

#[test]
fn seeded_an_initial_thermal_error_with_no_listener_status_refuses_startup() {
    let reading = initial_reading(Manager {
        initial_status: -1,
        ..Manager::default()
    });
    assert_eq!(
        reading,
        (
            Err("Read the initial Android thermal status: -1".into()),
            vec![]
        )
    );
}

#[test]
fn continuously_changing_thermal_status_refuses_startup_after_four_queries() {
    let (main, mut frame) = ShellCrossing::new().split();
    let registration = Registration::start(
        context(&main),
        acquire(Manager {
            notices_during_initial_reads: [0, 1, 2, 4, 5].into(),
            ..Manager::default()
        }),
    )
    .unwrap();
    assert_eq!(
        registration.initial(),
        Err("The initial Android thermal status kept changing. Reopen the Activity.".into())
    );
    assert_eq!(
        frame
            .drain()
            .lifecycle
            .into_iter()
            .map(|record| record.edge)
            .collect::<Vec<_>>(),
        [0, 1, 2, 4].map(Lifecycle::Thermal)
    );
}

#[test]
fn holder_destroy_completes_while_registration_is_held() {
    let (main, frame) = ShellCrossing::with_bound(Duration::from_millis(250)).split();
    let (entered, held) = mpsc::channel();
    let (resume, waiting) = mpsc::channel();
    let (released, dropped) = mpsc::channel();
    let (observed, running) = mpsc::channel();
    let (start, owner) = start_frame(
        frame,
        move |frame| {
            let batch = frame.drain();
            let window = batch.window.unwrap();
            observed
                .send((
                    window.opened_at_ns(),
                    batch.facts.unwrap().1,
                    batch.lifecycle,
                    batch.inputs,
                ))
                .unwrap();
            Ok(())
        },
        Arc::new(|result| panic!("{result:?}")),
    )
    .unwrap();
    let ctx = context(&main);
    let thermal = Thermal::spawn(
        move || {
            Registration::start(
                ctx,
                acquire(Manager {
                    register_gate: Some((entered, waiting)),
                    ..Manager::default()
                }),
            )
        },
        start,
        Arc::new(|result| panic!("{result:?}")),
    )
    .unwrap();
    held.recv_timeout(WAIT).unwrap();
    let mut surface = Surface::open(main, || (1, 1), Arc::new(|_| panic!()), |_| Ok(())).unwrap();
    surface.created(1, Some(TestWindow(Some(released.clone()))), (10, 1));
    let outcome = surface.destroyed(1, 20);
    let first_drop = dropped.try_recv();
    surface.insets([[0; 4]; 4], 1.0, 30).unwrap();
    surface.created(2, Some(TestWindow(Some(released.clone()))), (40, 4));
    surface.created(3, Some(TestWindow(Some(released))), (50, 5));
    surface.changed(3, 100, 100, 1.0, 55).unwrap();
    assert!(surface.main.lifecycle(Lifecycle::Start, 60, 6));
    assert!(surface.main.lifecycle(Lifecycle::Resume, 70, 7));
    assert!(surface.main.lifecycle(Lifecycle::WindowFocus(true), 80, 8));
    let superseded_drop = dropped.recv_timeout(Duration::from_millis(250));
    assert!(matches!(running.try_recv(), Err(mpsc::TryRecvError::Empty)));
    resume.send(()).unwrap();
    let (window, facts, lifecycle, inputs) = running.recv_timeout(WAIT).unwrap();
    assert_eq!(window, 50);
    assert_eq!(facts.derive().unwrap().pixels, [100, 100]);
    assert_eq!(
        lifecycle
            .into_iter()
            .map(|stamp| stamp.edge)
            .collect::<Vec<_>>(),
        [
            Lifecycle::Start,
            Lifecycle::Resume,
            Lifecycle::WindowFocus(true),
            Lifecycle::Thermal(3)
        ]
    );
    assert_eq!(
        inputs,
        [crate::Input::Focus {
            focused: true,
            at_ns: 8,
            wall_ns: 80
        }]
    );
    assert_eq!(outcome, Some(crate::WaitOutcome::Completed));
    assert_eq!(first_drop, Ok(owner));
    assert_eq!(superseded_drop, Ok(owner));
    assert_eq!(dropped.recv_timeout(WAIT).unwrap(), owner);
    drop(thermal);
}

/// The listener publishes 0, the lifecycle queue fills, the listener's 4 is
/// refused during the query, and the query fails. `initial` runs the startup
/// check against `Registration`.
fn stale_listener_reading(
    initial: impl FnOnce(&Registration) -> Result<(), String>,
) -> (Result<(), String>, Vec<Lifecycle>) {
    let (main, mut frame) = ShellCrossing::new().split();
    let registration = Registration::start(
        context(&main),
        acquire(Manager {
            notice_during_registration: Some(0),
            initial_status: -1,
            notices_during_initial_reads: [4].into(),
            ..Manager::default()
        }),
    )
    .unwrap();
    let mut filled = 1;
    while main.background_lifecycle(Lifecycle::TrimMemory(filled), 10, 10) {
        filled += 1;
    }
    assert_eq!(filled as usize, crate::LIFECYCLE_CAPACITY - 1);
    let initial = initial(&registration);
    let thermal = frame
        .drain()
        .lifecycle
        .into_iter()
        .map(|record| record.edge)
        .filter(|edge| matches!(edge, Lifecycle::Thermal(_)));
    (initial, thermal.collect())
}

#[test]
fn a_refused_listener_status_leaves_no_initial_reading() {
    let reading = stale_listener_reading(Registration::initial);
    assert_eq!(
        reading,
        (
            Err("Read the initial Android thermal status: -1".into()),
            vec![Lifecycle::Thermal(0)]
        )
    );
}

#[test]
fn seeded_any_earlier_listener_status_starts_with_the_stale_reading() {
    let reading = stale_listener_reading(|registration| {
        registration.initial_with(|(revision, _)| revision != 0)
    });
    assert_eq!(reading, (Ok(()), vec![Lifecycle::Thermal(0)]));
}

#[test]
fn frame_thread_panic_reports_terminal_refusal_instead_of_silent_death() {
    let (_main, frame) = ShellCrossing::new().split();
    let (tx, rx) = std::sync::mpsc::channel();
    let report: LaunchStatus = std::sync::Arc::new(move |status| {
        let _ = tx.send(status);
    });
    let (start, _id) = start_frame(
        frame,
        |_frame| -> Result<(), String> { panic!("seeded android frame panic") },
        report,
    )
    .unwrap();
    start().unwrap();
    let status = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("panic must report terminal status instead of silent thread death");
    let why = status.expect_err("panic must report Err");
    assert!(
        why.contains("seeded android frame panic"),
        "unexpected panic status: {why}"
    );
}
