//! The display link's delegate, and the pacing thread and its run loop for a
//! layer no frame executor follows (LLP 1187 D4.2, D7).
use super::native;
use crate::pacing::{DisplayUpdate, Shared};
use crate::*;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, runtime::NSObject};
use objc2_core_foundation::{CFRetained, CFRunLoop, kCFRunLoopDefaultMode};
use objc2_foundation::{NSDefaultRunLoopMode, NSObjectProtocol, NSRunLoop, NSString};
use objc2_quartz_core::{
    CACurrentMediaTime, CAFrameRateRange, CAMetalDisplayLink, CAMetalDisplayLinkDelegate,
    CAMetalDisplayLinkUpdate, CAMetalDrawable, CAMetalLayer,
};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// A drawable handed from the pacing thread to the GPU thread.
pub(crate) struct SendDrawable(pub Obj<dyn CAMetalDrawable>);
// SAFETY: Metal drawables may be presented from any thread. Exactly one thread
// holds this reference at a time: the slot's mutex orders the handoff.
unsafe impl Send for SendDrawable {}

/// The pacing thread's run loop, which the GPU thread only stops and wakes.
struct SendRunLoop(CFRetained<CFRunLoop>);
// SAFETY: A block may be scheduled on a run loop and the loop woken from another thread.
unsafe impl Send for SendRunLoop {}

/// A weak reference to the link, which the GPU thread only loads.
#[cfg(debug_assertions)]
struct SendWeakLink(objc2::rc::Weak<CAMetalDisplayLink>);
#[cfg(debug_assertions)]
// SAFETY: loading a weak reference is atomic in the Objective-C runtime.
unsafe impl Send for SendWeakLink {}

/// What the GPU thread asks of the link. The pacing thread takes each job
/// from its channel after its run loop is stopped, so only it touches the link.
enum Job {
    Resume,
    Rate(Option<f32>, mpsc::SyncSender<Result<(), String>>),
    Stop,
}

/// What a link's delegate hands each update to, on the thread whose run loop
/// the link was added to.
pub(crate) type Updates = Box<dyn Fn(&CAMetalDisplayLink, &CAMetalDisplayLinkUpdate)>;

define_class!(
    // SAFETY: NSObject subclass with no Drop of its own; its one method has the
    // protocol's SDK signature. Only the run loop its link was added to calls it.
    #[unsafe(super = NSObject)]
    #[ivars = Updates]
    pub(super) struct LinkDelegate;

    unsafe impl NSObjectProtocol for LinkDelegate {}

    unsafe impl CAMetalDisplayLinkDelegate for LinkDelegate {
        #[unsafe(method(metalDisplayLink:needsUpdate:))]
        fn needs_update(&self, link: &CAMetalDisplayLink, update: &CAMetalDisplayLinkUpdate) {
            (self.ivars())(link, update)
        }
    }
);

/// An update of a link on a pacing thread, which goes to its slot.
fn slot_update(shared: &Shared, link: &CAMetalDisplayLink, update: &CAMetalDisplayLinkUpdate) {
    // A callback that began before a resize is retired by it.
    let generation = shared.begin_update();
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    if shared.seed.throws_outside_the_update() {
        CAMetalLayer::new().setMaximumDrawableCount(1);
    }
    let delivered = std::panic::catch_unwind(AssertUnwindSafe(|| {
        native("display link update", || {
            #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
            if shared.seed == crate::pacing_tests::PacingSeed::ThrowInUpdate {
                CAMetalLayer::new().setMaximumDrawableCount(1);
            }
            let drawable = update.drawable();
            let timing = DisplayUpdate {
                serial: 0,
                arrived: CACurrentMediaTime(),
                target: update.targetTimestamp(),
                target_presentation: update.targetPresentationTimestamp(),
                drawable_id: drawable.drawableID(),
            };
            #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
            shared.hold.wait(shared.seed, timing.drawable_id);
            if shared.deliver(SendDrawable(drawable), timing, generation) {
                link.setPaused(true);
            }
        })
    }));
    match delivered {
        Ok(Ok(())) => {}
        Ok(Err(reason)) => shared.fault(reason),
        Err(_) => shared.fault("Metal display link update panicked".into()),
    }
    if shared.slot().fault.is_some() {
        // A faulted link delivers nothing more; the GPU thread stops it.
        let _ = native("pause faulted display link", || link.setPaused(true));
    }
}

pub(super) fn frame_rate(rate: Option<f32>) -> CAFrameRateRange {
    let rate = rate.unwrap_or(0.0);
    CAFrameRateRange {
        minimum: rate,
        maximum: rate,
        preferred: rate,
    }
}

/// What the pacing thread reports once its link is scheduled.
struct Started {
    run_loop: SendRunLoop,
    #[cfg(debug_assertions)]
    link: SendWeakLink,
}

/// The pacing thread, seen from the GPU thread. Dropping it lets the thread
/// end itself; [`LinkThread::stop`] asks it to.
pub(crate) struct LinkThread {
    run_loop: CFRetained<CFRunLoop>,
    jobs: mpsc::Sender<Job>,
    thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(debug_assertions)]
    link: objc2::rc::Weak<CAMetalDisplayLink>,
}

/// Runs the pacing thread's run loop once, inside its exception boundary.
fn run_once(shared: &Shared, seconds: f64) {
    // SAFETY: the default mode is the process-lifetime constant.
    let mode = unsafe { kCFRunLoopDefaultMode };
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    if shared.seed == crate::pacing_tests::PacingSeed::ThrowUnbounded {
        CFRunLoop::run_in_mode(mode, seconds, true);
        return;
    }
    if native("run pacing thread", || {
        CFRunLoop::run_in_mode(mode, seconds, true)
    })
    .is_err()
    {
        shared.fault("Metal pacing run loop raised an exception".into());
    }
}

/// Makes a link for `layer` on the calling thread, whose updates go to
/// `updates`, and adds it to that thread's own run loop: in `mode`, or with
/// none in its default mode. `prepare` sees the link before it is scheduled.
/// An error says whether the link may hold the layer, its own end refused.
pub(super) fn schedule(
    layer: &CAMetalLayer,
    updates: Updates,
    rate: Option<f32>,
    mode: Option<&NSString>,
    prepare: impl FnOnce(&CAMetalDisplayLink),
) -> Result<(Retained<CAMetalDisplayLink>, Retained<LinkDelegate>), (String, bool)> {
    let link = native("create display link", || {
        CAMetalDisplayLink::initWithMetalLayer(CAMetalDisplayLink::alloc(), layer)
    })
    .map_err(|reason| (reason, false))?;
    let scheduled = native("schedule display link", || {
        let delegate = LinkDelegate::alloc().set_ivars(updates);
        // SAFETY: NSObject's initializer for the allocated subclass.
        let delegate: Retained<LinkDelegate> = unsafe { msg_send![super(delegate), init] };
        link.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        link.setPreferredFrameRateRange(frame_rate(rate));
        prepare(&link);
        // SAFETY: the run loop is the calling thread's own, and the mode is a
        // live string or the process-lifetime default.
        unsafe {
            link.addToRunLoop_forMode(
                &NSRunLoop::currentRunLoop(),
                mode.unwrap_or(NSDefaultRunLoopMode),
            )
        };
        delegate
    });
    match scheduled {
        Ok(delegate) => Ok((link, delegate)),
        Err(reason) => Err(
            match native("invalidate display link", || link.invalidate()) {
                Ok(()) => (reason, false),
                Err(end) => (format!("{reason}; {end}; fix: replace the layer"), true),
            },
        ),
    }
}

/// Makes the link on the pacing thread, configures and schedules it there.
fn schedule_paced(
    layer: &CAMetalLayer,
    shared: &Arc<Shared>,
    rate: Option<f32>,
) -> Result<(Retained<CAMetalDisplayLink>, Retained<LinkDelegate>), String> {
    #[cfg(debug_assertions)]
    let _ = shared.link_created_on.set(std::thread::current().id());
    let slot = shared.clone();
    let updates: Updates = Box::new(move |link, update| slot_update(&slot, link, update));
    schedule(layer, updates, rate, None, |_link| {
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        if shared.seed == crate::pacing_tests::PacingSeed::ThrowOnStart {
            CAMetalLayer::new().setMaximumDrawableCount(1);
        }
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        if shared.seed == crate::pacing_tests::PacingSeed::HoldBetweenRuns {
            _link.setPaused(true);
        }
    })
    .map_err(|(reason, _)| reason)
}

/// The pacing thread: it makes the link, runs it until asked to stop, then
/// gives its first update a bounded chance to arrive, invalidates the link and ends.
fn pacing_thread(
    layer: super::Layer,
    shared: Arc<Shared>,
    rate: Option<f32>,
    jobs: mpsc::Receiver<Job>,
    started: mpsc::SyncSender<Result<Started, String>>,
) {
    let made = native("pacing thread run loop", CFRunLoop::current)
        .and_then(|r| r.ok_or_else(|| "no run loop for the pacing thread".to_string()))
        .and_then(|run_loop| Ok((run_loop, schedule_paced(layer.native(), &shared, rate)?)));
    let (link, delegate) = match made {
        Ok((run_loop, (link, delegate))) => {
            let report = Started {
                run_loop: SendRunLoop(run_loop),
                #[cfg(debug_assertions)]
                link: SendWeakLink(objc2::rc::Weak::from_retained(&link)),
            };
            let _ = started.send(Ok(report));
            (link, delegate)
        }
        Err(reason) => {
            let _ = started.send(Err(reason));
            return;
        }
    };
    'run: loop {
        while let Ok(job) = jobs.try_recv() {
            match job {
                Job::Resume => {
                    if let Err(reason) = native("resume display link", || {
                        #[cfg(all(
                            test,
                            any(target_os = "macos", target_env = "sim"),
                            debug_assertions
                        ))]
                        if shared.seed == crate::pacing_tests::PacingSeed::ResumeRefused {
                            CAMetalLayer::new().setMaximumDrawableCount(1);
                        }
                        link.setPaused(false)
                    }) {
                        shared.fault(reason);
                    }
                }
                Job::Rate(rate, reply) => {
                    let _ = reply.send(native("set display link frame rate", || {
                        #[cfg(all(
                            test,
                            any(target_os = "macos", target_env = "sim"),
                            debug_assertions
                        ))]
                        if shared.seed == crate::pacing_tests::PacingSeed::RateRejected {
                            CAMetalLayer::new().setMaximumDrawableCount(1);
                        }
                        link.setPreferredFrameRateRange(frame_rate(rate))
                    }));
                }
                Job::Stop => break 'run,
            }
        }
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        shared.hold.between_runs(shared.seed);
        run_once(&shared, 60.0);
    }
    // A first update lets Core Animation finish starting the link before invalidation.
    // An offscreen layer may never deliver one.
    let deadline = Instant::now() + Duration::from_millis(250);
    while !shared.updated() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        run_once(&shared, left.as_secs_f64());
    }
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    if shared.seed == crate::pacing_tests::PacingSeed::JoinFails {
        panic!("seeded pacing thread panic before the link detaches");
    }
    let invalidated = native("invalidate display link", || {
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        if shared.seed == crate::pacing_tests::PacingSeed::InvalidateThrows {
            CAMetalLayer::new().setMaximumDrawableCount(1);
        }
        link.invalidate()
    });
    drop((link, delegate));
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    if shared.seed == crate::pacing_tests::PacingSeed::Unjoined {
        std::thread::sleep(Duration::from_millis(50));
    }
    if let Some(claim) = shared.detached(invalidated) {
        // The surface is gone: the layer is free for another attachment.
        let _ = native("release layer", || {
            super::release_layer(layer.native(), &claim)
        });
    }
}

impl LinkThread {
    pub fn start(
        layer: super::Layer,
        shared: Arc<Shared>,
        rate: Option<f32>,
    ) -> Result<Self, String> {
        let (started, receive) = mpsc::sync_channel(1);
        let (jobs, take) = mpsc::channel();

        let thread = std::thread::Builder::new()
            .name("exact-gpu-pacing".into())
            .spawn(move || pacing_thread(layer, shared, rate, take, started))
            .map_err(|e| format!("start the Metal pacing thread: {e}"))?;
        let report = receive.recv();
        let Ok(Ok(report)) = report else {
            let _ = thread.join();
            return Err(match report {
                Ok(Err(reason)) => reason,
                _ => "Metal pacing thread exited before scheduling".into(),
            });
        };
        Ok(Self {
            run_loop: report.run_loop.0,
            jobs,
            thread: Some(thread),
            #[cfg(debug_assertions)]
            link: report.link.0,
        })
    }
    /// Queues `job` and stops the thread's run loop so that it takes it; a
    /// stop issued between two runs ends the next at once.
    fn send(&self, job: Job) -> Result<(), String> {
        self.jobs
            .send(job)
            .map_err(|_| "Metal pacing thread has ended".to_string())?;
        // A queued block also runs if the job arrived between runs, when there was no run to stop.
        let stop = block2::RcBlock::new(|| {
            if let Some(current) = CFRunLoop::current() {
                current.stop();
            }
        });
        // SAFETY: The default mode is permanent and the run loop copies the capture-free block.
        unsafe {
            self.run_loop
                .perform_block(kCFRunLoopDefaultMode.map(AsRef::as_ref), Some(&stop))
        };
        self.run_loop.wake_up();
        Ok(())
    }
    /// Resumes a paused link; a refusal reaches the waiting frame as a fault.
    pub fn resume(&self) -> Result<(), String> {
        self.send(Job::Resume)
    }
    /// Retargets the link and returns whether it accepted the rate.
    pub fn retarget(&self, rate: Option<f32>) -> Result<(), String> {
        let (reply, answer) = mpsc::sync_channel(1);
        self.send(Job::Rate(rate, reply))?;
        answer
            .recv_timeout(Duration::from_secs(1))
            .map_err(|_| "Metal pacing thread did not set the frame rate".to_string())?
    }
    /// Asks the thread to invalidate the link and end, even without an update.
    pub fn stop(&self) {
        let _ = self.send(Job::Stop);
    }
    pub fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
    /// Joins a thread that has ended or is ending.
    pub fn join(&mut self) -> Result<(), String> {
        match self.thread.take().map(|t| t.join()) {
            Some(Err(_)) => {
                Err("join the Metal pacing thread: it panicked; fix: replace the layer".into())
            }
            _ => Ok(()),
        }
    }
    #[cfg(debug_assertions)]
    pub fn thread_id(&self) -> Option<std::thread::ThreadId> {
        self.thread.as_ref().map(|handle| handle.thread().id())
    }
    #[cfg(debug_assertions)]
    pub fn probe(&self) -> objc2::rc::Weak<CAMetalDisplayLink> {
        self.link.clone()
    }
}

impl Drop for LinkThread {
    /// The thread ends itself once its link has detached.
    fn drop(&mut self) {
        self.stop();
    }
}
