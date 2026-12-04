//! The frame thread's pacing interface (LLP 1187.000 A2, LLP 1187.001 B4).
//!
//! The executor owns the frame clock: the display's update source, the schedule of
//! its device's replies, and each device generation. The thread that owns a device,
//! the frame thread, drives any executor through [`FrameExecutor`] and waits nowhere
//! else. Every time here is nanoseconds on the executor's monotonic clock, the one
//! its update targets and its presented times are read on; a deadline is absolute.
use crate::{Device, SubmissionId};
use std::{
    num::NonZeroU32,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
    thread,
};

/// One executor's frame clock. Every call is made on the frame thread. An executor
/// begins with updates disabled and no update source.
pub trait FrameExecutor<D: Device> {
    /// What holds one display update for the frame that took it: where an update
    /// carries the image it is presented on, that image. Dropping it releases the
    /// update whether or not a present used it. The frame thread drops it after the
    /// frame's `submit`, or at once when it draws no frame; a present of the update
    /// is made while it is held. One binding is outstanding at a time: the frame
    /// thread drops it before its next `wait`, and an executor whose binding holds
    /// an image refuses a `wait` made while one is held, whether or not a present
    /// used the image.
    type Binding;

    /// Parks the frame thread until the first of four things, and answers which.
    ///
    /// - [`Wait::Wake`]: `wake` was signalled since it was armed. One signalled
    ///   before the park is answered without parking, and one signalled at any
    ///   instant after ends the park: none is lost between the check and the park.
    ///   The executor reads `wake` and never clears it.
    /// - [`Wait::Deadline`]: the clock reached `deadline`. One already past is
    ///   answered at once.
    /// - [`Wait::Update`]: updates are enabled and the display's next update came.
    ///   The frame that takes it is owed to the display at its `target`.
    /// - [`Wait::Rest`]: updates are enabled and the display was silent for
    ///   `bound_ns` (a surface that is covered, or on no display). Silence runs
    ///   from the latest of three instants: the call, the display's last update,
    ///   handed to the frame thread or not, and where the executor last set its
    ///   source running. So a display that updates is never a rest, and neither
    ///   is a pause the executor made itself. A rest is no loss: the source
    ///   stays, and the frame thread disables updates until it has work.
    ///
    /// Where several hold on entry the answer is the first in that order. With
    /// updates disabled only a wake or the deadline ends the wait, and with no
    /// deadline only a wake. `wake` is bound to the calling thread
    /// ([`NoticeWake::bind`]). An error is the update source's fault, or its
    /// refusal of what the frame thread did with the update before, with the fix.
    /// Either is the error of the frame thread's next `wait` or
    /// [`Self::updates`], whichever it calls first, and of no call after that
    /// one: a thread that stops asking and never waits again has still read it.
    fn wait(
        &mut self,
        wake: &NoticeWake,
        deadline: Option<u64>,
        bound_ns: u64,
    ) -> Result<Wait<Self::Binding>, String>;

    /// Starts or stops the display's updates. Disabled, the source wakes nothing
    /// and holds no update, so a rest, a hide and an interrupt cost no wake, and
    /// `wait` answers only a wake or the deadline. Enabled, the source runs again
    /// and `wait` may answer an update or a rest. Setting the state it has is no
    /// error. The state outlives a device generation and a surface. An error is
    /// one `wait` would have given (see there), and leaves the state as it was.
    fn updates(&mut self, enabled: bool) -> Result<(), String>;

    /// When the frame thread must next poll `d` for replies no signal announces:
    /// the next time an executor that learns of completions only by polling will
    /// test for them, a fault of an upload with no picture included. After a poll
    /// that drained what was ready the time is later than that poll. `None`
    /// promises that the executor calls [`NoticeWake::replies_ready`] itself
    /// whenever a poll would return a reply, from whichever thread learns of it;
    /// the one reply it may leave unannounced is the outcome [`Self::expires`]
    /// schedules.
    fn poll_by(&self, d: &D) -> Option<u64>;

    /// The time by which polling will have answered the presentation of `id`:
    /// a poll of `d` at or after it returns that submission's outcome (presented,
    /// skipped or not reported) unless an earlier poll did. It is asked once, when
    /// `d` acknowledges a submission that presents, whose frame took its update at
    /// `began`. An executor whose presented time comes by a callback answers a
    /// fallback outcome once the callback has not come within its wait, two
    /// seconds on the executors built (LLP 1187.001 B5). One that has already
    /// queued the outcome answers `began`.
    fn expires(&self, d: &D, id: SubmissionId, began: u64) -> u64;

    /// Says whether the frame thread's surface on `d` can be seen. Unseen, a
    /// present acquires nothing and is answered skipped. Called with a live device
    /// whose surface is attached.
    fn visible(&mut self, d: &mut D, shown: bool) -> Result<(), String>;

    /// Asks for at most `hz` updates a second. It is a request, which the display
    /// honours as it can: the executor passes it to the display where the
    /// platform takes one, and may hand out fewer updates than the display gives.
    /// No spacing is promised, and the frame thread assumes none: each update's
    /// `period` says what the display does, whatever was asked. The request is
    /// of the surface attached when it is made: the frame thread asks again once
    /// it has attached another, and after every `recover`.
    fn rate(&mut self, d: &mut D, hz: NonZeroU32) -> Result<(), String>;

    /// Registers one baked shader bundle with `d` for its generation: the bytes
    /// the bake wrote for this executor. Called for each of a world's bundles
    /// before a generation's first frame, so again after every `recover`;
    /// registering a bundle twice is no error.
    fn register(&mut self, d: &mut D, bundle: &[u8]) -> Result<(), String>;

    /// Ends the generation of `old` and returns the device of `generation`, with
    /// no surface attached: `old` recovered in place, or a replacement opened at
    /// that generation, which `None` (a device the frame thread already dropped)
    /// always asks for. The device returned answers `generation`; an executor that
    /// cannot give it refuses, naming both generations and the fix. The frame
    /// thread refuses a device that answers another: its refusal says to open the
    /// replacement at the generation requested, and gives neither number. A call
    /// that returns a device has ended the old generation's update source, which
    /// then holds nothing of the surface it paced, so the frame thread attaches
    /// its surface at once and registers its bundles again. An executor that
    /// cannot end that source refuses, by name and with the fix, and returns no
    /// device.
    fn recover(&mut self, old: Option<D>, generation: u32) -> Result<D, String>;
}

/// What ended a [`FrameExecutor::wait`].
#[derive(Debug)]
pub enum Wait<B> {
    Update {
        /// When the display will show a frame presented on this update.
        target: u64,
        /// The display's interval at this update, the distance from the update
        /// before it. Never zero.
        period: u64,
        kind: TargetKind,
        binding: B,
    },
    Wake,
    Deadline,
    Rest,
}

/// Where an update's target comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    /// The display: the platform's own presentation time for the update.
    Display,
    /// The executor's clock, where no display source exists. A shown time is
    /// never measured against it.
    Forecast,
}

#[derive(Default)]
struct Signal {
    thread: OnceLock<thread::Thread>,
    interrupt_wait: Option<Box<dyn Fn() + Send + Sync>>,
    epoch: AtomicU64,
    feedback: AtomicBool,
}
impl Signal {
    fn signal(&self) {
        self.epoch.fetch_add(1, SeqCst);
        if let Some(interrupt) = &self.interrupt_wait {
            interrupt();
        }
        if let Some(t) = self.thread.get() {
            t.unpark();
        }
    }
}

/// The frame thread's wake. Any thread signals it; a signal counts, runs the
/// executor's interrupt where one was given, and unparks the frame thread, in that
/// order. An armed copy answers whether a signal came since it was armed, so a
/// wait that checks [`Self::interrupted`] and then parks the frame thread loses
/// none: a signal after the check leaves the park's token set. An executor that
/// waits on another primitive is given its interrupt by [`Self::with_signal`].
#[derive(Clone, Default)]
pub struct NoticeWake {
    shared: Arc<Signal>,
    observed: u64,
}
/// Copies of one wake are equal, however each is armed.
impl PartialEq for NoticeWake {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }
}
impl NoticeWake {
    /// Whether a signal came since this copy was armed.
    pub fn interrupted(&self) -> bool {
        self.shared.epoch.load(SeqCst) != self.observed
    }
    /// The bound frame thread, which a pacing callback may unpark. Panics before
    /// [`Self::bind`].
    pub fn frame_thread(&self) -> thread::Thread {
        self.shared.thread.get().expect("mounted thread").clone()
    }
    /// Says, from any thread, that a poll of the device would return a reply, and
    /// wakes the frame thread to make it.
    pub fn replies_ready(&self) {
        self.shared.feedback.store(true, SeqCst);
        self.shared.signal();
    }

    /// A wake whose every signal also calls `interrupt`, for an executor whose
    /// wait is no park of the frame thread (a looper, a run loop). The interrupt
    /// returns at once and latches: one made before the wait begins ends it.
    pub fn with_signal(interrupt: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            shared: Arc::new(Signal {
                interrupt_wait: Some(Box::new(interrupt)),
                ..Signal::default()
            }),
            observed: 0,
        }
    }
    /// Binds the calling thread as the frame thread, once, before its first wait.
    pub fn bind(&self) {
        self.shared
            .thread
            .set(thread::current())
            .expect("new frame thread");
    }
    /// A copy armed now: the frame thread arms one, then checks its pending work,
    /// then waits with it.
    pub fn arm(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            observed: self.shared.epoch.load(SeqCst),
        }
    }
    /// Takes the request [`Self::replies_ready`] made, on the frame thread.
    pub fn take_feedback(&self) -> bool {
        self.shared.feedback.swap(false, SeqCst)
    }
    /// Wakes the frame thread after posting it work.
    pub fn signal(&self) {
        self.shared.signal();
    }
}
