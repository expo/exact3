//! The frame thread's own run loop as its wait (LLP 1187 D7): a display link and
//! one wake source, in a run-loop mode that holds nothing else.
use super::link::{LinkDelegate, Updates, frame_rate, schedule};
use super::native;
use crate::*;
use exact_gpu_device::NoticeWake;
use objc2_core_foundation::{
    CFRetained, CFRunLoop, CFRunLoopRunResult, CFRunLoopSource, CFRunLoopSourceContext, CFString,
};
use objc2_foundation::NSString;
use objc2_quartz_core::CAMetalDisplayLink;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};

/// The mode's name. A run loop finds a mode by its name, so the two strings
/// made from it, Foundation's and Core Foundation's, name one mode.
const MODE: &str = "exact.gpu.frames";

/// The frame thread's run loop and the wake source in it.
struct Registered {
    run_loop: CFRetained<CFRunLoop>,
    source: CFRetained<CFRunLoopSource>,
    mode: CFRetained<CFString>,
    thread: std::thread::ThreadId,
}
// SAFETY: another thread only signals the source and wakes the run loop, which
// Core Foundation allows from any thread, and releases its retains, which is
// atomic. The frame thread alone runs the loop, reads the mode and removes
// the source.
unsafe impl Send for Registered {}
// SAFETY: as above; the retained objects are never mutated through this value.
unsafe impl Sync for Registered {}

/// What ends a frame thread's wait from any thread. It is made before the
/// frame thread exists and registered there once. Another thread tells the
/// wake here of a reply, and leaves a fault for the frame thread's next look:
/// nothing of the frame thread's is touched from elsewhere.
#[derive(Default)]
pub(crate) struct Interrupt {
    registered: OnceLock<Registered>,
    /// Raised on the frame thread itself since it last asked.
    own: AtomicBool,
    /// The frame thread's wake: the first a wait was given that raises this.
    wake: OnceLock<NoticeWake>,
    /// One more than the device generation served; zero for none.
    served: AtomicU64,
    /// The first fault a followed link's delegate reported: its source's id
    /// and the reason.
    fault: Mutex<Option<(u32, String)>>,
}

/// The wake source's callback. The source only ends a run; what was signalled
/// is the wake's to say.
extern "C-unwind" fn performed(_: *mut std::ffi::c_void) {}

impl Interrupt {
    /// On the frame thread, once: makes the wake source and adds it to that
    /// thread's run loop in the frames' mode, which holds one.
    pub fn register(&self) -> Result<(), String> {
        let made = native("make the frame thread's wake source", || {
            let run_loop = CFRunLoop::current()?;
            let mut context = CFRunLoopSourceContext {
                version: 0,
                info: std::ptr::null_mut(),
                retain: None,
                release: None,
                copyDescription: None,
                equal: None,
                hash: None,
                schedule: None,
                cancel: None,
                perform: Some(performed),
            };
            // SAFETY: the context is a live version-zero record, which Core
            // Foundation copies; it carries no pointer, and its one callback
            // reads nothing.
            let source = unsafe { CFRunLoopSource::new(None, 0, &mut context) }?;
            let mode = CFString::from_static_str(MODE);
            // Sources with one context are equal: this is any executor's.
            let held = run_loop.contains_source(Some(&source), Some(&mode));
            Some((!held).then(|| Registered {
                run_loop,
                source,
                mode,
                thread: std::thread::current().id(),
            }))
        })?
        .ok_or(
            "the frame thread has no run loop; fix: make the executor on a thread that has one",
        )?
        .ok_or(
            "this thread's run loop already wakes a frame thread's executor, and it holds one; fix: drop that executor first, or make this one on another thread",
        )?;
        self.registered.set(made).map_err(|_| {
            "this interrupt already wakes a frame thread; fix: make one interrupt for each executor"
        })?;
        native("add the frame thread's wake source", || {
            let added = self.registered.get();
            added.map_or((), |r| {
                r.run_loop.add_source(Some(&r.source), Some(&r.mode))
            })
        })
    }

    /// On the frame thread, as its executor ends: the source leaves the run loop.
    pub fn retire(&self) {
        if let Some(registered) = self.registered.get() {
            let _ = native("remove the frame thread's wake source", || {
                registered
                    .run_loop
                    .remove_source(Some(&registered.source), Some(&registered.mode));
                registered.source.invalidate();
            });
        }
    }

    /// Ends the run in progress, or the next: a signalled source stays
    /// signalled until a run handles it.
    fn signal(&self) {
        if let Some(registered) = self.registered.get() {
            registered.source.signal();
            registered.run_loop.wake_up();
        }
    }

    /// From any thread: a wake made with this interrupt was signalled.
    pub fn raise(&self) {
        if self
            .registered
            .get()
            .is_some_and(|registered| registered.thread == std::thread::current().id())
        {
            self.own.store(true, SeqCst);
        }
        self.signal();
    }

    /// On the frame thread: whether `wake` is the one known, the first whose
    /// signal raises this. That signal asks a poll of what completed before.
    pub fn knows(&self, wake: &NoticeWake) -> bool {
        if let Some(known) = self.wake.get() {
            return known == wake;
        }
        self.own.store(false, SeqCst);
        wake.replies_ready();
        self.own.swap(false, SeqCst) && self.wake.set(wake.clone()).is_ok()
    }

    /// On the frame thread: the device generation served from here, or none.
    pub fn serve(&self, generation: Option<u32>) {
        self.served
            .store(generation.map_or(0, |g| u64::from(g) + 1), SeqCst);
    }

    /// The wake to tell of a reply of `generation`, where it is the one served
    /// as this looks.
    pub fn told(&self, generation: u32) -> Option<&NoticeWake> {
        let served = self.served.load(SeqCst) == u64::from(generation) + 1;
        self.wake.get().filter(|_| served)
    }

    /// From a thread of Metal's: a poll of the device of `generation` has a
    /// reply. The look comes before the telling: a reply admitted can be told
    /// after a recovery, and ask its generation for a poll that finds nothing.
    pub fn replied(&self, generation: u32) {
        if let Some(wake) = self.told(generation) {
            wake.replies_ready();
        }
    }

    /// From the thread a link's delegate was called on: the link of `source` faulted.
    pub fn faulted(&self, source: u32, why: String) {
        self.fault
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_or_insert((source, why));
        self.signal();
    }

    pub fn take_fault(&self) -> Option<(u32, String)> {
        self.fault
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    /// On the frame thread: runs its run loop in the frames' mode until a
    /// source there is handled or `seconds` have passed. The followed link's
    /// delegate is called inside this call and nowhere else.
    pub fn run(&self, seconds: f64) -> Result<(), String> {
        let registered = self
            .registered
            .get()
            .filter(|registered| registered.thread == std::thread::current().id())
            .ok_or("the frame thread's wake source is another thread's; fix: wait on the thread that made the executor")?;
        let ended = native("run the frame thread's run loop", || {
            CFRunLoop::run_in_mode(Some(&registered.mode), seconds, true)
        })?;
        match ended {
            CFRunLoopRunResult::Finished => Err(
                "the frame thread's run loop holds no wake source; fix: make another executor"
                    .into(),
            ),
            _ => Ok(()),
        }
    }
}

/// Ends the run of the calling thread's run loop that a link's delegate was
/// called in.
pub(crate) fn end_run() {
    if let Some(current) = CFRunLoop::current() {
        current.stop();
    }
}

/// A display link on the frame thread's own run loop. Every call is made on
/// that thread, so each has happened when it returns.
pub(crate) struct FrameLink {
    link: Retained<CAMetalDisplayLink>,
    _delegate: Retained<LinkDelegate>,
}

impl FrameLink {
    /// Makes a link for `layer` on the calling thread and adds it to that
    /// thread's run loop in the frames' mode. `updates` is called there,
    /// inside [`Interrupt::run`]. An error is as [`schedule`]'s.
    pub fn start(
        layer: &super::Layer,
        updates: Updates,
        paused: bool,
    ) -> Result<Self, (String, bool)> {
        let mode = NSString::from_str(MODE);
        let prepare = |link: &CAMetalDisplayLink| link.setPaused(paused);
        let (link, delegate) = schedule(layer.native(), updates, None, Some(&mode), prepare)?;
        Ok(Self {
            link,
            _delegate: delegate,
        })
    }

    pub fn pause(&self) -> Result<(), String> {
        native("pause display link", || self.link.setPaused(true))
    }

    pub fn resume(&self) -> Result<(), String> {
        native("resume display link", || self.link.setPaused(false))
    }

    pub fn rate(&self, hz: f32) -> Result<(), String> {
        native("set display link frame rate", || {
            self.link.setPreferredFrameRateRange(frame_rate(Some(hz)))
        })
    }

    /// Invalidates the link: it leaves the run loop and its layer, and its
    /// delegate is called no more.
    pub fn end(&self) -> Result<(), String> {
        native("invalidate display link", || self.link.invalidate())
    }
}
