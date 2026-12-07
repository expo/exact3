#[cfg(target_os = "android")]
use crate::android::NativeWindow;
use crate::boundary::handlers::{LaunchStatus, Surface};
use crate::crossing::{Diagnostic, MainSide};
use crate::LaunchClock;
use crate::{FrameHandle, Lifecycle, MainHandle};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{mpsc, Arc, Weak};
use std::thread;
use std::time::Duration;

#[cfg(all(test, target_os = "linux"))]
type NativeWindow = tests::TestWindow;

#[cfg_attr(target_os = "android", link(name = "android"))]
extern "C" {
    fn AThermal_acquireManager() -> *mut c_void;
    fn AThermal_releaseManager(manager: *mut c_void);
    fn AThermal_getCurrentThermalStatus(manager: *mut c_void) -> i32;
    fn AThermal_registerThermalStatusListener(
        manager: *mut c_void,
        callback: Callback,
        data: *mut c_void,
    ) -> i32;
    fn AThermal_unregisterThermalStatusListener(
        manager: *mut c_void,
        callback: Callback,
        data: *mut c_void,
    ) -> i32;
}

type Callback = unsafe extern "C" fn(*mut c_void, i32);
type Context = (Weak<MainSide<NativeWindow>>, LaunchClock);

pub(crate) struct Thermal {
    _stop: mpsc::Sender<()>,
}

struct StartSignal {
    ready: Option<mpsc::Sender<()>>,
    frame: thread::Thread,
}

impl Drop for StartSignal {
    fn drop(&mut self) {
        drop(self.ready.take());
        self.frame.unpark();
    }
}

pub(super) fn start_frame(
    mut frame: FrameHandle<NativeWindow>,
    run: impl FnOnce(&mut FrameHandle<NativeWindow>) -> Result<(), String> + Send + 'static,
    report: LaunchStatus,
) -> Result<
    (
        impl FnOnce() -> Result<(), String> + Send + 'static,
        thread::ThreadId,
    ),
    String,
> {
    let (ready, start) = mpsc::channel();
    let owner = thread::Builder::new()
        .spawn(move || {
            let parked = thread::current();
            frame.register_wake(Arc::new(move || parked.unpark()));
            loop {
                match start.try_recv() {
                    Ok(()) => {
                        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            run(&mut frame)
                        }));
                        match outcome {
                            Ok(Ok(())) => {}
                            Ok(Err(reason)) => report(Err(reason)),
                            Err(payload) => {
                                let why = payload
                                    .downcast_ref::<&str>()
                                    .map(|s| (*s).to_string())
                                    .or_else(|| payload.downcast_ref::<String>().cloned())
                                    .unwrap_or_else(|| "non-string panic".into());
                                report(Err(format!(
                                    "world frame thread panicked: {why}; fix: reopen or reset the world"
                                )));
                            }
                        }
                        return;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return,
                    Err(mpsc::TryRecvError::Empty) if frame.cancel_startup_or_release_ended() => {
                        return;
                    }
                    Err(mpsc::TryRecvError::Empty) => thread::park(),
                }
            }
        })
        .map_err(|error| format!("Start the Android frame thread: {error}"))?;
    let frame = owner.thread().clone();
    let id = frame.id();
    let mut signal = StartSignal {
        ready: Some(ready),
        frame,
    };
    Ok((
        move || {
            signal.ready.take().unwrap().send(()).map_err(|_| {
                "The Android frame thread ended before startup. Reopen the Activity.".into()
            })
        },
        id,
    ))
}

struct Registration {
    manager: NonNull<c_void>,
    context: *mut Context,
}

impl Registration {
    fn start(context: Context, manager: *mut c_void) -> Result<Self, String> {
        let manager = NonNull::new(manager).ok_or("Acquire the Android thermal service.")?;
        let context = Box::into_raw(Box::new(context));
        let code = unsafe {
            AThermal_registerThermalStatusListener(manager.as_ptr(), notice, context.cast())
        };
        if code != 0 {
            unsafe {
                AThermal_releaseManager(manager.as_ptr());
                drop(Box::from_raw(context));
            }
            return Err(format!("Register the Android thermal listener: {code}"));
        }
        Ok(Self { manager, context })
    }

    fn initial(&self) -> Result<(), String> {
        self.initial_with(|(_, published)| published.is_some())
    }

    /// `supplied` decides from the listener's reading whether a failed query
    /// may start with it.
    fn initial_with(&self, supplied: impl Fn((u64, Option<i32>)) -> bool) -> Result<(), String> {
        let (main, clock) = unsafe { &*self.context };
        let Some(main) = main.upgrade().map(MainHandle) else {
            return Ok(());
        };
        for _ in 0..4 {
            if main.is_closed() {
                return Ok(());
            }
            let (revision, _) = main.thermal_reading();
            let status = unsafe { AThermal_getCurrentThermalStatus(self.manager.as_ptr()) };
            if status < 0 {
                match main.thermal_reading() {
                    (changed, _) if changed != revision => continue,
                    // A status the listener supplied and the crossing
                    // published is the initial reading.
                    reading if supplied(reading) => return Ok(()),
                    _ => return Err(format!("Read the initial Android thermal status: {status}")),
                }
            }
            let (wall, input) = clock.stamps();
            match main.initial_thermal(revision, status, wall, input) {
                Some(true) => return Ok(()),
                Some(false) => {
                    return Err(
                        "Publish the initial Android thermal status. Reopen the Activity.".into(),
                    )
                }
                None => {}
            }
        }
        Err("The initial Android thermal status kept changing. Reopen the Activity.".into())
    }

    fn main(&self) -> Option<MainHandle<NativeWindow>> {
        let (main, _) = unsafe { &*self.context };
        main.upgrade().map(MainHandle)
    }

    fn unregister(&self) -> Result<(), i32> {
        let code = unsafe {
            AThermal_unregisterThermalStatusListener(
                self.manager.as_ptr(),
                notice,
                self.context.cast(),
            )
        };
        match code {
            // EINVAL confirms this callback and data are already absent.
            0 | libc::EINVAL => Ok(()),
            code => Err(code),
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let backoff_cap = Duration::from_secs(1);
        let mut delay = Duration::from_millis(10);
        let mut first = true;
        loop {
            match self.unregister() {
                Ok(()) => {
                    unsafe {
                        drop(Box::from_raw(self.context));
                        AThermal_releaseManager(self.manager.as_ptr());
                    }
                    return;
                }
                Err(result) if first => {
                    let (main, _) = unsafe { &*self.context };
                    if let Some(main) = main.upgrade() {
                        MainHandle(main).diagnostic(Diagnostic::ThermalUnregister(result));
                    }
                    first = false;
                }
                Err(_) => {}
            }
            thread::sleep(delay);
            delay = (2 * delay).min(backoff_cap);
        }
    }
}

unsafe extern "C" fn notice(data: *mut c_void, status: i32) {
    let (main, clock) = unsafe { &*data.cast::<Context>() };
    if let Some(main) = main.upgrade() {
        let (wall, input) = clock.stamps();
        MainHandle(main).background_lifecycle(Lifecycle::Thermal(status), wall, input);
    }
}

impl Thermal {
    pub(crate) fn open<F>(
        main: MainHandle<NativeWindow>,
        clock: LaunchClock,
        report: LaunchStatus,
        prepare: impl FnOnce(LaunchStatus) -> Result<F, String>,
    ) -> Option<(Surface<NativeWindow>, Self)>
    where
        F: FnOnce() -> Result<(), String> + Send + 'static,
    {
        Self::open_with(main, clock, report, prepare, Self::start)
    }

    fn open_with<F>(
        main: MainHandle<NativeWindow>,
        clock: LaunchClock,
        report: LaunchStatus,
        prepare: impl FnOnce(LaunchStatus) -> Result<F, String>,
        launch: impl FnOnce(Context, F, LaunchStatus) -> Result<Self, String>,
    ) -> Option<(Surface<NativeWindow>, Self)> {
        let context = (Arc::downgrade(&main.0), clock);
        let close = context.clone();
        let mut thermal = None;
        let surface = Surface::open(
            main,
            || clock.stamps(),
            report,
            |report| {
                let failed: LaunchStatus = Arc::new(move |status| {
                    let (main, clock) = &close;
                    if status.is_err() {
                        if let Some(main) = main.upgrade() {
                            let (wall, input) = clock.stamps();
                            MainHandle(main).background_lifecycle(Lifecycle::Destroy, wall, input);
                        }
                    }
                    report(status);
                });
                let start = prepare(failed.clone())?;
                thermal = Some(launch(context, start, failed)?);
                Ok(())
            },
        )?;
        Some((surface, thermal.unwrap()))
    }

    fn start(
        context: Context,
        start: impl FnOnce() -> Result<(), String> + Send + 'static,
        report: LaunchStatus,
    ) -> Result<Self, String> {
        Self::spawn(
            move || Registration::start(context, unsafe { AThermal_acquireManager() }),
            start,
            report,
        )
    }

    fn spawn(
        register: impl FnOnce() -> Result<Registration, String> + Send + 'static,
        start: impl FnOnce() -> Result<(), String> + Send + 'static,
        report: LaunchStatus,
    ) -> Result<Self, String> {
        Self::spawn_with(register, start, report, || {})
    }

    fn spawn_with(
        register: impl FnOnce() -> Result<Registration, String> + Send + 'static,
        start: impl FnOnce() -> Result<(), String> + Send + 'static,
        report: LaunchStatus,
        before_start_claim: impl FnOnce() + Send + 'static,
    ) -> Result<Self, String> {
        let (stop, closed) = mpsc::channel();
        thread::Builder::new()
            .spawn(move || {
                let registration = match register() {
                    Ok(registration) => registration,
                    Err(reason) => {
                        drop(start);
                        if closed.try_recv() == Err(mpsc::TryRecvError::Empty) {
                            report(Err(reason));
                        }
                        return;
                    }
                };
                let stopped = || closed.try_recv() != Err(mpsc::TryRecvError::Empty);
                if stopped() || !registration.main().is_some_and(|main| !main.is_closed()) {
                    drop(start);
                    return;
                }
                let initial = registration.initial();
                if stopped()
                    || !registration.main().is_some_and(|main| {
                        if initial.is_ok() {
                            main.claim_product_start(before_start_claim)
                        } else {
                            !main.is_closed()
                        }
                    })
                {
                    drop(start);
                    return;
                }
                match initial.and_then(|()| start()) {
                    Ok(()) => {
                        let _ = closed.recv();
                    }
                    Err(reason) => report(Err(reason)),
                }
            })
            .map_err(|error| format!("Start the Android thermal worker: {error}"))?;
        Ok(Self { _stop: stop })
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "thermal/tests.rs"]
pub(crate) mod tests;
