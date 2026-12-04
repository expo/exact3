//! Presentation paced by `CAMetalDisplayLink` on a pacing thread the executor
//! owns, for a layer no frame executor follows (LLP 1187 D4.2, D7).
use super::*;

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Why a layer without the link's class presents through `nextDrawable`.
pub(super) const LINK_ABSENT: &str = "CAMetalDisplayLink requires macOS 14, iOS 17 or tvOS 17";

/// Whether this system has `CAMetalDisplayLink`, by the platform's weak import of the class.
pub(super) fn link_class_available() -> bool {
    ffi::display_link_class_available()
}

/// Consecutive updates that no frame takes before the link pauses.
pub(super) const IDLE_UPDATES: u32 = 4;

/// One display-link update, as handed to the frame that presents its drawable.
/// Times are host seconds on `CACurrentMediaTime`'s clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayUpdate {
    pub serial: u64,
    pub arrived: f64,
    pub target: f64,
    pub target_presentation: f64,
    pub drawable_id: usize,
}

pub(super) const INSTRUMENT_FRAMES: usize = 600;

/// One presented handler's record: the submission that presented the drawable,
/// and the drawable's id and presented time, or why they could not be read.
#[derive(Clone, Debug, PartialEq)]
pub struct Presented {
    pub submission: SubmissionId,
    pub shown: Result<(usize, f64), String>,
}

/// How a layer's presentation is paced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pacing {
    DisplayLink,
    /// The layer's `nextDrawable`, with the reason the link is not used.
    NextDrawable(&'static str),
    /// A stopped link that has not yet let go of the layer, which acquires no
    /// drawable meanwhile; then `NextDrawable` with this reason.
    Stopping(&'static str),
    /// A link that could not be detached: the layer acquires no drawable
    /// until the host replaces it.
    Undetached,
    /// A frame executor follows the surface: its wait takes the link's
    /// updates, and no call here paces it.
    FrameExecutor,
}

pub(super) struct Pending {
    pub drawable: ffi::SendDrawable,
    pub update: DisplayUpdate,
}

impl Pending {
    pub(super) fn matches(&self, [w, h]: [u32; 2]) -> Result<bool, String> {
        ffi::native("read the pending drawable extent", || {
            ffi::drawable_texture(&self.drawable.0)
                .is_some_and(|t| (t.width(), t.height()) == (w as usize, h as usize))
        })
    }
}

pub(super) use ffi::Claim;

#[derive(Default)]
pub(super) struct Slot {
    pub pending: Option<Pending>,
    /// The frame returned this update because its extent is still ahead of layout.
    awaiting_resize: bool,
    pub idle: u32,
    pub paused: bool,
    pub delivered: u64,
    pub fault: Option<String>,
    /// Callbacks begun, including retired ones.
    begun: u64,
    /// Raised by each resize: a callback begun before it is retired.
    generation: u64,
    stopping: bool,
    /// The pacing thread's report that the link let go of the layer, or why not.
    detached: Option<Result<(), String>>,
    /// The claim of a surface dropped before its link let go, which the pacing
    /// thread releases once it has.
    orphan: Option<Claim>,
}

#[derive(Default)]
pub(super) struct Shared {
    #[cfg(debug_assertions)]
    pub(super) link_created_on: std::sync::OnceLock<std::thread::ThreadId>,
    slot: Mutex<Slot>,
    arrived: Condvar,
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    pub seed: pacing_tests::PacingSeed,
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    pub hold: pacing_tests::Hold,
}

impl Shared {
    pub fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    /// On the pacing thread, first in each callback: its generation.
    pub fn begin_update(&self) -> u64 {
        let mut slot = self.slot();
        slot.begun += 1;
        slot.generation
    }
    pub fn updated(&self) -> bool {
        self.slot().begun > 0
    }
    /// On the pacing thread: an update of the current generation replaces the
    /// one no frame took. Whatever it replaces or retires is released after
    /// the slot is unlocked. Returns whether the link should pause.
    pub fn deliver(
        &self,
        drawable: ffi::SendDrawable,
        mut update: DisplayUpdate,
        generation: u64,
    ) -> bool {
        let mut slot = self.slot();
        let fresh = Pending { drawable, update };
        let mut released = Vec::with_capacity(2);
        let mut pause = false;
        if slot.stopping || slot.generation != generation {
            released.push(fresh);
        } else {
            slot.awaiting_resize = false;
            slot.delivered += 1;
            update.serial = slot.delivered;
            slot.idle = if slot.pending.is_some() {
                slot.idle + 1
            } else {
                0
            };
            released.extend(slot.pending.replace(Pending { update, ..fresh }));
            pause = slot.idle >= IDLE_UPDATES;
            if pause {
                released.extend(slot.pending.take());
                slot.paused = true;
            }
        }
        drop(slot);
        self.arrived.notify_all();
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        if self.seed == pacing_tests::PacingSeed::HoldMissed {
            std::mem::forget(released);
            return pause;
        }
        drop(released);
        pause
    }
    pub fn fault(&self, reason: String) {
        self.slot().fault.get_or_insert(reason);
        self.arrived.notify_all();
    }
    /// Only return the update if no newer callback has replaced it, even if
    /// the link has since discarded that callback's drawable to go idle.
    pub fn put_back(&self, pending: Pending, awaiting_resize: bool) {
        let mut slot = self.slot();
        if !slot.stopping && !slot.paused && slot.delivered == pending.update.serial {
            slot.awaiting_resize = awaiting_resize;
            slot.pending = Some(pending);
        }
    }
    /// Retire callbacks already begun. Main may have resized a hosted layer
    /// before the pending callback arrived, so inspect its texture off the lock.
    pub fn retire(&self, hosted_extent: Option<[u32; 2]>) -> Result<(), String> {
        let pending = {
            let mut slot = self.slot();
            slot.generation += 1;
            slot.pending.take()
        };
        if let (Some(pending), Some(pixels)) = (pending, hosted_extent)
            && pending.matches(pixels)?
        {
            self.put_back(pending, false);
        }
        Ok(())
    }
    /// On the pacing thread, last: records whether the link let go, and
    /// returns the claim of a surface already dropped, to release.
    pub fn detached(&self, result: Result<(), String>) -> Option<Claim> {
        let mut slot = self.slot();
        let orphan = slot.orphan.take().filter(|_| result.is_ok());
        slot.detached = Some(result);
        drop(slot);
        self.arrived.notify_all();
        orphan
    }
}

pub(super) struct Pacer {
    pub shared: Arc<Shared>,
    pub link: ffi::LinkThread,
    /// Whether the link let go of the layer, once the thread is joined.
    outcome: Option<Result<(), String>>,
}

impl Pacer {
    fn start(layer: &ffi::Layer, rate: Option<f32>, shared: Shared) -> Result<Self, String> {
        let shared = Arc::new(shared);
        let link = ffi::LinkThread::start(layer.clone(), shared.clone(), rate)?;
        Ok(Self {
            shared,
            link,
            outcome: None,
        })
    }
    /// Waits for the next update no frame has taken, resuming a paused link.
    fn next(&self, timeout: Duration) -> Result<Option<Pending>, String> {
        let deadline = Instant::now() + timeout;
        let mut slot = self.shared.slot();
        slot.idle = 0;
        if std::mem::take(&mut slot.paused) {
            self.link.resume()?;
        }
        loop {
            if let Some(reason) = &slot.fault {
                return Err(reason.clone());
            }
            if !slot.awaiting_resize
                && let Some(pending) = slot.pending.take()
            {
                return Ok(Some(pending));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            slot = self
                .shared
                .arrived
                .wait_timeout(slot, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }
    /// Retires the pending drawable and asks the pacing thread to invalidate its link.
    pub fn stop(&self) {
        let mut slot = self.shared.slot();
        slot.stopping = true;
        let pending = slot.pending.take();
        drop(slot);
        drop(pending);
        self.link.stop();
    }
    /// Whether the link has let go of the layer, once known; the thread is then joined.
    pub fn detached(&mut self) -> Option<Result<(), String>> {
        if self.outcome.is_none() {
            let report = self.shared.slot().detached.clone();
            self.outcome = match report {
                Some(result) => Some(self.link.join().and(result)),
                None if self.link.finished() => Some(self.link.join().and(Err(
                    "the Metal pacing thread ended without detaching its link".into(),
                ))),
                None => None,
            };
        }
        self.outcome.clone()
    }
    /// Waits at most `bound` for [`Pacer::detached`].
    pub fn wait_detached(&mut self, bound: Duration) -> Option<Result<(), String>> {
        let deadline = Instant::now() + bound;
        loop {
            if let Some(result) = self.detached() {
                return Some(result);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let slot = self.shared.slot();
            if slot.detached.is_none() {
                let wait = left.min(Duration::from_millis(5));
                drop(self.shared.arrived.wait_timeout(slot, wait));
            }
        }
    }
    /// Hands `claim` to the pacing thread if its link has not let go yet;
    /// otherwise returns it with the outcome.
    pub fn orphan(&self, claim: Claim) -> Option<(Claim, bool)> {
        let mut slot = self.shared.slot();
        match &slot.detached {
            Some(result) => Some((claim, result.is_ok())),
            None => {
                slot.orphan = Some(claim);
                None
            }
        }
    }
    #[cfg(debug_assertions)]
    fn probe(&self) -> PacingProbe {
        PacingProbe {
            shared: Arc::downgrade(&self.shared),
            link: self.link.probe(),
            pacing_thread: self.link.thread_id(),
        }
    }
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
    pub fn seed(&self) -> pacing_tests::PacingSeed {
        self.shared.seed
    }
}

/// How a surface's drawables are chosen.
pub(super) enum Paced {
    /// The layer's `nextDrawable`, with the reason.
    Off(&'static str),
    Link(Pacer),
    /// A stopped link, with the reason the layer will present through `nextDrawable`.
    Stopping(Pacer, &'static str),
    /// A link that could not be detached, and why.
    Undetached(String),
    /// A frame executor follows the surface, with its link in the frame
    /// thread's own run loop (LLP 1187 D7). One path paces a surface.
    Frames(frames::Followed),
}

impl Paced {
    pub fn pacing(&self) -> Pacing {
        match self {
            Paced::Off(reason) => Pacing::NextDrawable(reason),
            Paced::Link(_) => Pacing::DisplayLink,
            Paced::Stopping(pacer, reason) => match &pacer.shared.slot().detached {
                Some(Ok(())) => Pacing::NextDrawable(reason),
                Some(Err(_)) => Pacing::Undetached,
                None => Pacing::Stopping(reason),
            },
            Paced::Undetached(_) => Pacing::Undetached,
            Paced::Frames(_) => Pacing::FrameExecutor,
        }
    }
    /// Whether no link holds the layer, so its `nextDrawable` may be called.
    pub fn layer_free(&self) -> bool {
        match self {
            Paced::Off(_) => true,
            Paced::Stopping(pacer, _) => matches!(pacer.shared.slot().detached, Some(Ok(()))),
            Paced::Link(_) | Paced::Undetached(_) | Paced::Frames(_) => false,
        }
    }
    pub fn pacer(&self) -> Option<&Pacer> {
        match self {
            Paced::Link(pacer) | Paced::Stopping(pacer, _) => Some(pacer),
            _ => None,
        }
    }
    /// Refuses a call that paces or acquires for a surface a frame executor
    /// follows, before it touches anything.
    pub fn unfollowed(&self, surface: SurfaceId) -> Result<(), String> {
        match self {
            Paced::Frames(followed) => followed.older(surface),
            _ => Ok(()),
        }
    }
}

impl MetalDevice {
    /// Paces the attached layer by `CAMetalDisplayLink` where the system has it,
    /// at `rate` frames a second or the display's own. Elsewhere the layer's
    /// `nextDrawable` stays, with its timeout enabled, and the reason is returned.
    pub fn pace_metal_layer(
        &mut self,
        surface: SurfaceId,
        rate: Option<f32>,
    ) -> Result<Pacing, String> {
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        let seed = self.pacing_seed;
        let s = self
            .layers
            .get_mut(&surface)
            .ok_or("Metal layer is not attached")?;
        s.pacing.unfollowed(surface)?;
        s.stop_link("CAMetalDisplayLink was replaced")?;
        match &s.pacing {
            Paced::Stopping(..) => {
                return Err(
                    "the layer's display link has not let go of it; fix: retry after the link stops"
                        .into(),
                );
            }
            Paced::Undetached(reason) => {
                return Err(format!(
                    "the layer's display link could not be detached ({reason}); fix: replace the layer"
                ));
            }
            _ => {}
        }
        let available = link_class_available();
        #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
        let available = available && seed != pacing_tests::PacingSeed::LinkAbsent;
        if !available {
            s.fall_back(LINK_ABSENT)?;
            s.source = surface::NextDrawable::NextFromLayer;
            return Ok(Pacing::NextDrawable(LINK_ABSENT));
        }
        let shared = Shared {
            #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
            seed,
            ..Default::default()
        };
        match Pacer::start(&s.layer, rate, shared) {
            Ok(pacer) => {
                s.pacing = Paced::Link(pacer);
                s.source = surface::NextDrawable::DisplayLink(None);
                Ok(Pacing::DisplayLink)
            }
            Err(reason) if reason.contains("replace the layer") => {
                s.pacing = Paced::Undetached(reason.clone());
                s.source = surface::NextDrawable::DisplayLink(None);
                Err(reason)
            }
            Err(reason) => {
                s.fall_back("CAMetalDisplayLink did not start")?;
                s.source = surface::NextDrawable::NextFromLayer;
                Err(reason)
            }
        }
    }
    pub fn metal_pacing(&self, surface: SurfaceId) -> Option<Pacing> {
        Some(self.layers.get(&surface)?.pacing.pacing())
    }
    /// Retargets a paced layer's link to `rate` frames a second, or the
    /// display's own, and returns whether the link accepted it.
    pub fn set_metal_frame_rate(
        &mut self,
        surface: SurfaceId,
        rate: Option<f32>,
    ) -> Result<(), String> {
        self.pacer(surface)?.link.retarget(rate)
    }
    pub(super) fn pacer(&self, surface: SurfaceId) -> Result<&Pacer, String> {
        match &self
            .layers
            .get(&surface)
            .ok_or("Metal layer is not attached")?
            .pacing
        {
            Paced::Link(pacer) => Ok(pacer),
            other => {
                other.unfollowed(surface)?;
                Err("Metal layer is not paced; fix: call pace_metal_layer".into())
            }
        }
    }
    /// Waits on the GPU thread for the paced layer's next update and hands its
    /// drawable to the next frame that presents the surface. The drawable an
    /// earlier update handed and no frame presented is released first. A hosted
    /// frame that skipped an update for its size can take that same update
    /// after applying its matching resize. A link that delivers nothing within
    /// `timeout` (a layer on no display, occluded or suspended) is stopped.
    /// The next frame presents nothing, and once the link has let go the layer
    /// returns to `nextDrawable` with its timeout enabled.
    pub fn next_display_update(
        &mut self,
        surface: SurfaceId,
        timeout: Duration,
    ) -> Result<Option<DisplayUpdate>, String> {
        self.pacer(surface)?;
        let s = self.layers.get_mut(&surface).expect("paced surface");
        s.check_size()?;
        s.source = surface::NextDrawable::DisplayLink(None);
        if !s.visible() {
            return Ok(None);
        }
        let Paced::Link(pacer) = &s.pacing else {
            unreachable!("checked above")
        };
        match pacer.next(timeout) {
            Ok(Some(pending)) => {
                let update = pending.update;
                s.source = surface::NextDrawable::Paced(pending);
                Ok(Some(update))
            }
            Ok(None) => {
                s.stop_link("CAMetalDisplayLink delivered no update in time")?;
                Ok(None)
            }
            Err(reason) => {
                s.stop_link("CAMetalDisplayLink faulted")
                    .map_err(|stop| format!("{reason}; {stop}"))?;
                Err(reason)
            }
        }
    }
    /// Updates the paced link has delivered, and whether it is paused.
    pub fn display_link_updates(&self, surface: SurfaceId) -> Result<(u64, bool), String> {
        let slot = self.pacer(surface)?.shared.slot();
        Ok((slot.delivered, slot.paused))
    }
    /// Keeps the most recent 600 drawable ids and times for the pacing instrument.
    pub fn record_presentations(&mut self, surface: SurfaceId) -> Result<(), String> {
        self.layers
            .get_mut(&surface)
            .ok_or("Metal layer is not attached")?
            .presentations
            .get_or_insert_with(|| {
                Arc::new(Mutex::new(VecDeque::with_capacity(INSTRUMENT_FRAMES)))
            });
        Ok(())
    }
    pub fn presentations(&self, surface: SurfaceId) -> Vec<Presented> {
        self.layers
            .get(&surface)
            .and_then(|s| s.presentations.as_ref())
            .map(|p| {
                p.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
    /// The paced layer's pacing state and link, observed without retaining them.
    #[cfg(debug_assertions)]
    pub fn pacing_probe(&self, surface: SurfaceId) -> Result<PacingProbe, String> {
        self.layers
            .get(&surface)
            .ok_or("Metal layer is not attached")?
            .pacing
            .pacer()
            .map(Pacer::probe)
            .ok_or_else(|| "Metal layer is not paced; fix: call pace_metal_layer".into())
    }
}

/// Weak references to what a pacer owns; both are gone once it has stopped.
#[cfg(debug_assertions)]
pub struct PacingProbe {
    pacing_thread: Option<std::thread::ThreadId>,
    shared: std::sync::Weak<Shared>,
    link: objc2::rc::Weak<objc2_quartz_core::CAMetalDisplayLink>,
}

#[cfg(debug_assertions)]
impl PacingProbe {
    /// Whether the pacing thread itself initialized the display link.
    pub fn created_on_pacing_thread(&self) -> bool {
        self.shared.upgrade().is_some_and(|s| {
            s.link_created_on
                .get()
                .is_some_and(|id| Some(*id) == self.pacing_thread)
        })
    }

    /// How many of the pacing state, its pending drawable and the link are alive.
    pub fn alive(&self) -> usize {
        let shared = self.shared.upgrade();
        let pending = shared.as_ref().is_some_and(|s| s.slot().pending.is_some());
        usize::from(shared.is_some())
            + usize::from(pending)
            + usize::from(self.link.load().is_some())
    }
}
