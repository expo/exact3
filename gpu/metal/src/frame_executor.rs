//! `FrameExecutor<MetalDevice>` over `CAMetalDisplayLink` / `CADisplayLink` / forecast fallback
//! (LLP 1187.000 §5 M3, M4, A2).
use super::*;
use std::{
    num::NonZeroU32,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

const DEFAULT_PERIOD_NS: u64 = 16_666_667;
/// How often work in flight that announces nothing is polled.
pub(super) const POLL_CADENCE_NS: u64 = 4_000_000;
const PRESENTATION_EXPIRY_NS: u64 = 2_050_000_000;
/// How long recovery waits for a lost generation's link to let go of its layer:
/// past the pacing thread's 250 ms grace for a first update and the invalidation.
const DETACH_WAIT: Duration = Duration::from_secs(1);

/// A behaviour of the executor broken on purpose, which its checks refuse.
#[cfg(all(test, debug_assertions))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ExecutorSeed {
    #[default]
    None,
    /// Recover without waiting for the lost generation's link to let go.
    SkipDetachWait,
    /// Keep the last display target across disabled updates.
    KeepLastTarget,
    /// Keep the lost generation's rate cap through recovery.
    KeepRateAcrossRecovery,
    /// Forget a link whose invalidation failed when the executor unbinds it.
    DropFailedDetach,
    /// Start a fresh forecast interval at every wait.
    FreshForecastEachWait,
}

/// Holds one display update for the frame that took it.
///
/// Dropping it releases any unused drawable back to Core Animation and clears the
/// one-outstanding-binding guard.
pub struct MetalFrameBinding {
    pending: Option<Arc<Mutex<Option<pacing::Pending>>>>,
    live: Arc<AtomicBool>,
}

impl std::fmt::Debug for MetalFrameBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetalFrameBinding")
            .field("live", &self.live.load(Ordering::Relaxed))
            .finish()
    }
}

impl Drop for MetalFrameBinding {
    fn drop(&mut self) {
        if let Some(slot) = &self.pending {
            let unused = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            drop(unused);
        }
        self.live.store(false, Ordering::Release);
    }
}

struct PacedSource {
    shared: Arc<pacing::Shared>,
    control: Arc<ffi::LinkControl>,
    executor_pending: Arc<Mutex<Option<pacing::Pending>>>,
}

/// Drives [`MetalDevice`] on the session's frame thread through [`FrameExecutor`].
///
/// Begins with updates disabled and no update source. Once bound to an attached
/// surface via [`Self::attach_and_pace`] or [`Self::bind_surface`]:
/// - Disabled updates pause the display link so resting or hidden surfaces wake nothing
///   and acquire no drawables.
/// - Silence past `bound_ns` returns [`Wait::Rest`] while keeping the display link alive
///   (never stopping it to fall back to `nextDrawable`).
/// - On hosts without `CAMetalDisplayLink` or `CADisplayLink`, falls back cleanly to a
///   monotonic forecast clock (`TargetKind::Forecast`).
pub struct MetalFrameExecutor {
    surface: SurfaceId,
    updates_enabled: bool,
    requested_rate: Option<f32>,
    latency: Option<f32>,
    min_period_ns: u64,
    last_target_ns: Option<u64>,
    /// The forecast's next target with no link: kept across deadline and
    /// notice wakes, and moved on only when an update is handed out.
    forecast_target: Option<u64>,
    source: Option<PacedSource>,
    /// Sources unbound before their link let go of the layer. Recovery waits
    /// for each, so a replacement attaches only to a free layer.
    retiring: Vec<Arc<pacing::Shared>>,
    latched_error: Option<String>,
    binding_live: Arc<AtomicBool>,
    host: Option<HostLayer>,
    requested_capabilities: Capabilities,
    #[cfg(exact_world_snapshot)]
    snapshot_sink: Option<Arc<surface::SnapshotSink>>,
    #[cfg(all(test, debug_assertions))]
    seed: ExecutorSeed,
}

impl MetalFrameExecutor {
    pub fn new(surface: SurfaceId) -> Self {
        Self {
            surface,
            updates_enabled: false,
            requested_rate: None,
            latency: None,
            min_period_ns: 0,
            last_target_ns: None,
            forecast_target: None,
            source: None,
            retiring: Vec::new(),
            latched_error: None,
            binding_live: Arc::new(AtomicBool::new(false)),
            host: None,
            requested_capabilities: Capabilities::default(),
            #[cfg(exact_world_snapshot)]
            snapshot_sink: None,
            #[cfg(all(test, debug_assertions))]
            seed: ExecutorSeed::None,
        }
    }

    /// Attaches a session-owned snapshot mailbox so offscreen background probes pace via forecast
    /// without waiting on a hidden window's `CAMetalDisplayLink` (`LLP 1258.000` D3).
    #[cfg(exact_world_snapshot)]
    pub fn with_snapshot_sink(mut self, sink: Arc<surface::SnapshotSink>) -> Self {
        self.snapshot_sink = Some(sink);
        self
    }

    /// Configures `CAMetalDisplayLink.preferredFrameLatency` (`1.0..=2.0`) when pacing starts.
    pub fn with_latency(mut self, latency: f32) -> Result<Self, String> {
        self.latency = Some(pacing::validate_latency(latency)?);
        Ok(self)
    }

    /// Supplies the host layer and capabilities used if `recover(None, generation)` must open
    /// a replacement device from scratch.
    pub fn with_host(mut self, host: HostLayer, capabilities: Capabilities) -> Self {
        self.host = Some(host);
        self.requested_capabilities = capabilities;
        self
    }

    /// Configures the capabilities requested if `recover(None, generation)` must open a
    /// replacement device without a host layer (LLP 1221.000 D4.2).
    pub fn with_capabilities(mut self, capabilities: Capabilities) -> Self {
        self.requested_capabilities = capabilities;
        self
    }

    pub fn surface(&self) -> SurfaceId {
        self.surface
    }

    pub fn set_surface(&mut self, surface: SurfaceId) {
        self.surface = surface;
    }

    /// Starts display-link pacing on `surface` (using configured latency and rate) and binds
    /// this executor to its pacing source. While updates are disabled the link is scheduled
    /// paused, so it delivers nothing before the executor enables them.
    pub fn attach_and_pace(
        &mut self,
        device: &mut MetalDevice,
        surface: SurfaceId,
    ) -> Result<Pacing, String> {
        self.surface = surface;
        self.unbind();
        let pacing = device.pace_metal_layer_inner(
            surface,
            self.requested_rate,
            self.latency,
            !self.updates_enabled,
        )?;
        self.bind_surface(device, surface)?;
        Ok(pacing)
    }

    /// Binds this executor to an already-attached (and optionally already-paced) surface.
    pub fn bind_surface(&mut self, device: &MetalDevice, surface: SurfaceId) -> Result<(), String> {
        self.surface = surface;
        self.last_target_ns = None;
        self.forecast_target = None;
        let s = device
            .layers
            .get(&surface)
            .ok_or("Metal layer is not attached")?;
        if let pacing::Paced::Link(pacer) = &s.pacing {
            let source = PacedSource {
                shared: pacer.shared.clone(),
                control: pacer.control(),
                executor_pending: s.executor_slot(),
            };
            if !self.updates_enabled {
                pause_source(&source)?;
            }
            self.source = Some(source);
        } else {
            self.source = None;
        }
        Ok(())
    }

    /// Detaches this executor from any bound pacing source. A link that has
    /// not let go of its layer, or reported that it could not, is kept until
    /// recovery has read it; only one that let go is forgotten.
    pub fn unbind(&mut self) {
        #[cfg(all(test, debug_assertions))]
        let forgets_failed = self.seed == ExecutorSeed::DropFailedDetach;
        #[cfg(not(all(test, debug_assertions)))]
        let forgets_failed = false;
        let done = |shared: &pacing::Shared| match shared.await_detached(Duration::ZERO) {
            Some(Ok(())) => true,
            Some(Err(_)) => forgets_failed,
            None => false,
        };
        self.retiring.retain(|shared| !done(shared));
        if let Some(source) = self.source.take()
            && !done(&source.shared)
        {
            self.retiring.push(source.shared);
        }
        self.last_target_ns = None;
        self.forecast_target = None;
    }

    /// Waits until every unbound link has let go of its layer, and refuses one
    /// that could not or did not in time; those stay for a retry.
    fn await_retired(&mut self) -> Result<(), String> {
        #[cfg(all(test, debug_assertions))]
        if self.seed == ExecutorSeed::SkipDetachWait {
            self.retiring.clear();
        }
        while let Some(shared) = self.retiring.first() {
            match shared.await_detached(DETACH_WAIT) {
                Some(Ok(())) => {
                    self.retiring.remove(0);
                }
                Some(Err(why)) => {
                    return Err(format!(
                        "the lost generation's display link could not let go of its layer ({why}); fix: replace the layer"
                    ));
                }
                None => {
                    return Err(
                        "the lost generation's display link did not let go of its layer in time; fix: retry recovery, or replace the layer"
                            .into(),
                    );
                }
            }
        }
        Ok(())
    }

    fn take_error(&mut self) -> Result<(), String> {
        if let Some(err) = self.latched_error.take() {
            return Err(err);
        }
        if let Some(source) = &self.source
            && let Some(err) = source.shared.slot().fault.take()
        {
            return Err(err);
        }
        Ok(())
    }

    fn forecast_period_ns(&self) -> u64 {
        DEFAULT_PERIOD_NS.max(self.min_period_ns).max(1)
    }

    fn update_period_ns(&mut self, target_ns: u64) -> u64 {
        let fallback = self.forecast_period_ns();
        let period = self
            .last_target_ns
            .and_then(|prev| target_ns.checked_sub(prev))
            .filter(|&delta| (1_000_000..=250_000_000).contains(&delta))
            .unwrap_or(fallback)
            .max(1);
        self.last_target_ns = Some(target_ns);
        period
    }
}

/// Retires callbacks already begun and the update no frame took, then pauses
/// the link. A link whose thread has ended is already paused.
fn pause_source(source: &PacedSource) -> Result<(), String> {
    drop(source.shared.pause());
    source.control.pause()
}

/// Drops an update held from before the pause, then runs the link again.
fn resume_source(source: &PacedSource, now_ns: u64) -> Result<(), String> {
    drop(source.shared.resume(now_ns));
    source.control.resume()
}

fn secs_to_ns(seconds: f64) -> Option<u64> {
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    Duration::try_from_secs_f64(seconds)
        .ok()
        .and_then(|d| u64::try_from(d.as_nanos()).ok())
}

impl FrameExecutor<MetalDevice> for MetalFrameExecutor {
    type Binding = MetalFrameBinding;

    fn wait(
        &mut self,
        wake: &NoticeWake,
        deadline: Option<u64>,
        bound_ns: u64,
    ) -> Result<Wait<Self::Binding>, String> {
        if self.binding_live.load(Ordering::Acquire) {
            return Err(
                "previous display update binding is still held; fix: drop the binding before waiting again"
                    .into(),
            );
        }
        self.take_error()?;
        if wake.interrupted() {
            return Ok(Wait::Wake);
        }
        let call_ns = ffi::host_time_ns();
        if deadline.is_some_and(|d| d <= call_ns) {
            return Ok(Wait::Deadline);
        }
        if !self.updates_enabled {
            loop {
                if wake.interrupted() {
                    return Ok(Wait::Wake);
                }
                let now = ffi::host_time_ns();
                if deadline.is_some_and(|d| d <= now) {
                    return Ok(Wait::Deadline);
                }
                match deadline {
                    Some(d) => thread::park_timeout(Duration::from_nanos(d.saturating_sub(now))),
                    None => thread::park(),
                }
            }
        }
        if let Some(source) = &self.source {
            #[cfg(exact_world_snapshot)]
            if self
                .snapshot_sink
                .as_ref()
                .is_some_and(|s| s.is_offscreen_probe())
            {
                // Offscreen `--exact-background` probe mode uses forecast pacing cleanly
                // without waiting on a window server display link (`LLP 1258.000` D3).
                let period = self.forecast_period_ns();
                let update_at = *self
                    .forecast_target
                    .get_or_insert_with(|| call_ns.saturating_add(period));
                let rest_at = call_ns.saturating_add(bound_ns);
                loop {
                    if wake.interrupted() {
                        return Ok(Wait::Wake);
                    }
                    let now = ffi::host_time_ns();
                    if deadline.is_some_and(|d| d <= now) {
                        return Ok(Wait::Deadline);
                    }
                    if update_at <= now {
                        let next = update_at.saturating_add(period);
                        self.forecast_target = Some(if next > now {
                            next
                        } else {
                            now.saturating_add(period)
                        });
                        self.binding_live.store(true, Ordering::Release);
                        return Ok(Wait::Update {
                            target: update_at,
                            period,
                            kind: TargetKind::Forecast,
                            binding: MetalFrameBinding {
                                pending: None,
                                live: self.binding_live.clone(),
                            },
                        });
                    }
                    if now >= rest_at {
                        return Ok(Wait::Rest);
                    }
                    let due = deadline
                        .into_iter()
                        .chain([update_at, rest_at])
                        .min()
                        .unwrap();
                    thread::park_timeout(Duration::from_nanos(due.saturating_sub(now)));
                }
            }
            let frame_thread = wake.frame_thread();
            let need_resume = {
                let mut slot = source.shared.slot();
                let replace_thread = slot
                    .frame_thread
                    .as_ref()
                    .is_none_or(|t| t.id() != frame_thread.id());
                if replace_thread {
                    slot.frame_thread = Some(frame_thread);
                }
                slot.idle = 0;
                slot.paused
            };
            if need_resume {
                resume_source(source, call_ns)?;
            }
            loop {
                if wake.interrupted() {
                    return Ok(Wait::Wake);
                }
                let now = ffi::host_time_ns();
                if deadline.is_some_and(|d| d <= now) {
                    return Ok(Wait::Deadline);
                }
                let (fault, pending, rest_at, need_resume) = {
                    let mut slot = source.shared.slot();
                    if let Some(reason) = slot.fault.take() {
                        (Some(reason), None, u64::MAX, false)
                    } else if slot.paused {
                        // The pacing thread auto-paused after `IDLE_UPDATES` missed callbacks
                        // while updates remain enabled (`LLP 1258.000` D2); resume instead of
                        // mistaking self-pause silence for `Wait::Rest`.
                        (None, None, u64::MAX, true)
                    } else {
                        let silence_from =
                            call_ns.max(slot.last_update_ns).max(slot.last_resumed_ns);
                        let rest_at = silence_from.saturating_add(bound_ns);
                        let pending = if !slot.awaiting_resize {
                            slot.pending.take()
                        } else {
                            None
                        };
                        (None, pending, rest_at, false)
                    }
                };
                if let Some(reason) = fault {
                    return Err(reason);
                }
                if need_resume {
                    resume_source(source, now)?;
                    continue;
                }
                if let Some(pending) = pending {
                    let target = secs_to_ns(pending.update.target_presentation)
                        .or_else(|| secs_to_ns(pending.update.target))
                        .unwrap_or_else(|| now.saturating_add(self.forecast_period_ns()));
                    let executor_pending = source.executor_pending.clone();
                    let replaced = executor_pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .replace(pending);
                    drop(replaced);
                    let period = self.update_period_ns(target);
                    self.binding_live.store(true, Ordering::Release);
                    return Ok(Wait::Update {
                        target,
                        period,
                        kind: TargetKind::Display,
                        binding: MetalFrameBinding {
                            pending: Some(executor_pending),
                            live: self.binding_live.clone(),
                        },
                    });
                }
                if now >= rest_at {
                    return Ok(Wait::Rest);
                }
                let due = deadline.into_iter().chain(Some(rest_at)).min().unwrap();
                thread::park_timeout(Duration::from_nanos(due.saturating_sub(now)));
            }
        }
        // Forecast fallback when no display link source is bound. A deadline or
        // a notice ends the wait but keeps the target, so a poll cadence shorter
        // than the period cannot put the update off for ever.
        let period = self.forecast_period_ns();
        #[cfg(all(test, debug_assertions))]
        if self.seed == ExecutorSeed::FreshForecastEachWait {
            self.forecast_target = None;
        }
        let update_at = *self
            .forecast_target
            .get_or_insert_with(|| call_ns.saturating_add(period));
        let rest_at = call_ns.saturating_add(bound_ns);
        loop {
            if wake.interrupted() {
                return Ok(Wait::Wake);
            }
            let now = ffi::host_time_ns();
            if deadline.is_some_and(|d| d <= now) {
                return Ok(Wait::Deadline);
            }
            if update_at <= now {
                // The next target keeps the cadence, unless this one came a
                // period or more late; then it is a period from now.
                let next = update_at.saturating_add(period);
                self.forecast_target = Some(if next > now {
                    next
                } else {
                    now.saturating_add(period)
                });
                self.binding_live.store(true, Ordering::Release);
                return Ok(Wait::Update {
                    target: update_at,
                    period,
                    kind: TargetKind::Forecast,
                    binding: MetalFrameBinding {
                        pending: None,
                        live: self.binding_live.clone(),
                    },
                });
            }
            if now >= rest_at {
                return Ok(Wait::Rest);
            }
            let due = deadline
                .into_iter()
                .chain([update_at, rest_at])
                .min()
                .unwrap();
            thread::park_timeout(Duration::from_nanos(due.saturating_sub(now)));
        }
    }

    fn updates(&mut self, enabled: bool) -> Result<(), String> {
        self.take_error()?;
        if self.updates_enabled == enabled {
            return Ok(());
        }
        if let Some(source) = &self.source {
            if enabled {
                resume_source(source, ffi::host_time_ns())?;
            } else {
                pause_source(source)?;
            }
        }
        #[cfg(all(test, debug_assertions))]
        let enabled_forgets = enabled || self.seed == ExecutorSeed::KeepLastTarget;
        #[cfg(not(all(test, debug_assertions)))]
        let enabled_forgets = enabled;
        if !enabled_forgets {
            // A rest is no display period: the next update measures from itself.
            self.last_target_ns = None;
        }
        if !enabled {
            self.forecast_target = None;
        }
        self.updates_enabled = enabled;
        Ok(())
    }

    fn poll_by(&self, d: &MetalDevice) -> Option<u64> {
        d.poll_deadline()
    }

    fn expires(&self, d: &MetalDevice, id: SubmissionId, began: u64) -> u64 {
        if d.has_pending_presentation(id) {
            ffi::host_time_ns()
                .max(began)
                .saturating_add(PRESENTATION_EXPIRY_NS)
        } else {
            began
        }
    }

    fn visible(&mut self, d: &mut MetalDevice, shown: bool) -> Result<(), String> {
        d.set_surface_visible(self.surface, shown)
    }

    fn rate(
        &mut self,
        d: &mut MetalDevice,
        surface: SurfaceId,
        hz: NonZeroU32,
    ) -> Result<(), String> {
        let rate = hz.get() as f32;
        self.requested_rate = Some(rate);
        self.min_period_ns = 1_000_000_000u64.div_ceil(u64::from(hz.get()));
        if matches!(d.metal_pacing(surface), Some(Pacing::DisplayLink)) {
            d.set_metal_frame_rate(surface, Some(rate))?;
        }
        Ok(())
    }

    fn register(&mut self, d: &mut MetalDevice, bundle: &[u8]) -> Result<(), String> {
        let variants = exact_gpu_manifest::decode_metal_manifest(bundle)?;
        d.register_shaders(variants)
    }

    fn end_generation(&mut self, device: &mut MetalDevice) -> Vec<Reply> {
        device.poll()
    }

    fn close_retained_generation(&mut self) -> Vec<Reply> {
        Vec::new()
    }

    fn recover(
        &mut self,
        old: Option<MetalDevice>,
        generation: u32,
    ) -> Result<MetalDevice, String> {
        self.unbind();
        #[cfg(all(test, debug_assertions))]
        let keeps_rate = self.seed == ExecutorSeed::KeepRateAcrossRecovery;
        #[cfg(not(all(test, debug_assertions)))]
        let keeps_rate = false;
        if !keeps_rate {
            // The lost generation's rate cap is not the new surface's: the frame
            // thread states its cap again after recovery.
            self.requested_rate = None;
            self.min_period_ns = 0;
        }
        if let Some(mut d) = old {
            // Loss drops the generation's surfaces, which stops their links.
            if !d.is_lost() {
                d.lose_device();
            }
            if d.generation().checked_add(1) != Some(generation) {
                return Err(format!(
                    "cannot recover Metal device from generation {} to {generation}; fix: open a replacement device at generation {generation}",
                    d.generation()
                ));
            }
            self.await_retired()?;
            d.recover_device()?;
            return Ok(d);
        }
        self.await_retired()?;
        let mut replacement = if let Some(host) = &self.host {
            MetalDevice::for_host(host, self.requested_capabilities)?
        } else {
            MetalDevice::new(self.requested_capabilities)?
        };
        replacement.set_initial_generation(generation);
        Ok(replacement)
    }
}

#[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
mod tests {
    use super::*;
    use crate::pacing_tests::{PacingSeed, SURFACE, attached, frame_presenting, submit_and_wait};
    use objc2_foundation::{NSError, NSString};
    use objc2_quartz_core::CAMetalLayer;
    use std::time::Instant;

    fn update(target: f64) -> pacing::DisplayUpdate {
        pacing::DisplayUpdate {
            serial: 0,
            arrived: target,
            target,
            target_presentation: target,
            drawable_id: 0,
        }
    }

    /// Delivers one update into a source the executor paused, with this thread
    /// as the parked frame thread. Answers whether the link was told to pause,
    /// whether the update was stored, and whether this thread was woken.
    fn deliver_while_paused(seed: PacingSeed) -> (bool, bool, bool) {
        let shared = pacing::Shared::seeded(seed);
        shared.slot().frame_thread = Some(thread::current());
        drop(shared.pause());
        let generation = shared.begin_update();
        // Consume any wake already owed to this thread.
        thread::park_timeout(Duration::ZERO);
        let pause = shared.deliver(None, update(1.0), generation);
        let stored = shared.slot().pending.is_some();
        let begun = Instant::now();
        thread::park_timeout(Duration::from_millis(80));
        (pause, stored, begun.elapsed() < Duration::from_millis(40))
    }

    #[test]
    fn an_update_delivered_while_paused_is_dropped_and_wakes_no_frame() {
        assert_eq!(
            deliver_while_paused(PacingSeed::None),
            (true, false, false),
            "(link paused, update stored, frame woken)"
        );
    }

    #[test]
    fn seeded_update_stored_while_paused_is_refused() {
        let (_, stored, woken) = deliver_while_paused(PacingSeed::DeliverWhilePaused);
        assert!(
            stored && woken,
            "the seed must store the update and wake the frame"
        );
    }

    /// A callback begun before a pause delivers after the resume: it belongs to
    /// the disabled interval and is retired, so no stale update is taken.
    #[test]
    fn a_callback_begun_before_a_pause_is_retired_after_the_resume() {
        let shared = pacing::Shared::default();
        let before = shared.begin_update();
        drop(shared.pause());
        drop(shared.resume(1));
        assert!(!shared.deliver(None, update(1.0), before));
        assert!(shared.slot().pending.is_none());
        let after = shared.begin_update();
        assert!(!shared.deliver(None, update(2.0), after));
        assert!(shared.slot().pending.is_some());
        // A pause takes the update no frame took, and a resume drops one held from before.
        assert!(shared.pause().is_some());
        assert!(
            shared.deliver(None, update(3.0), after),
            "paused: the link pauses"
        );
        assert!(shared.slot().pending.is_none());
        let resumed = shared.begin_update();
        assert!(shared.deliver(None, update(4.0), resumed));
        assert!(shared.slot().pending.is_none(), "dropped while paused");
        drop(shared.resume(2));
        assert!(!shared.deliver(None, update(5.0), shared.begin_update()));
        assert!(shared.resume(3).is_some(), "a resume returns what was held");
    }

    /// A callback that begins after the executor paused the source, before the
    /// link heard of the pause, delivers after the resume. Answers whether its
    /// update was stored for the first resumed frame.
    fn callback_begun_while_paused(seed: PacingSeed) -> bool {
        let shared = pacing::Shared::seeded(seed);
        drop(shared.pause());
        let during = shared.begin_update();
        drop(shared.resume(1));
        shared.deliver(None, update(1.0), during);
        shared.slot().pending.is_some()
    }

    #[test]
    fn a_callback_begun_while_paused_is_retired_at_the_resume() {
        assert!(!callback_begun_while_paused(PacingSeed::None));
    }

    #[test]
    fn seeded_resume_that_keeps_the_generation_is_refused() {
        assert!(callback_begun_while_paused(
            PacingSeed::ResumeKeepsGeneration
        ));
    }

    /// A link whose invalidation already failed when recovery unbinds it still
    /// claims its layer. Answers the recovered device's generation, or why
    /// recovery refused.
    fn recover_after_failed_invalidation(seed: ExecutorSeed) -> Result<u32, String> {
        let mut d = attached(PacingSeed::InvalidateThrows);
        let mut exec = MetalFrameExecutor::new(SURFACE);
        exec.seed = seed;
        assert_eq!(exec.attach_and_pace(&mut d, SURFACE)?, Pacing::DisplayLink);
        let shared = exec.source.as_ref().unwrap().shared.clone();
        d.lose_device();
        let detached = shared.await_detached(DETACH_WAIT);
        assert!(matches!(detached, Some(Err(_))), "{detached:?}");
        exec.recover(Some(d), 2).map(|next| next.generation())
    }

    #[test]
    fn recovery_refuses_while_a_failed_invalidation_holds_the_layer() {
        if !pacing::link_class_available() {
            return;
        }
        let why = recover_after_failed_invalidation(ExecutorSeed::None).unwrap_err();
        assert!(why.contains("could not let go of its layer"), "{why}");
    }

    #[test]
    fn seeded_recovery_that_forgets_a_failed_invalidation_is_refused() {
        if !pacing::link_class_available() {
            return;
        }
        assert_eq!(
            recover_after_failed_invalidation(ExecutorSeed::DropFailedDetach),
            Ok(2)
        );
    }

    /// With no display link, poll deadlines a cadence apart end wait after
    /// wait. Answers the forecast update's target less the first wait's start,
    /// and whether it is the target the first wait set; or none within 60 waits.
    fn forecast_through_poll_deadlines(seed: ExecutorSeed) -> Option<(u64, bool)> {
        let mut exec = MetalFrameExecutor::new(SURFACE);
        exec.seed = seed;
        exec.updates(true).unwrap();
        let wake = NoticeWake::default();
        wake.bind();
        let start = ffi::host_time_ns();
        let mut first = None;
        for _ in 0..60 {
            let deadline = ffi::host_time_ns().saturating_add(POLL_CADENCE_NS);
            let waited = exec.wait(&wake.arm(), Some(deadline), u64::MAX).unwrap();
            if let Wait::Update {
                target, binding, ..
            } = waited
            {
                drop(binding);
                return Some((target - start, first.is_none_or(|set| set == target)));
            }
            assert!(matches!(waited, Wait::Deadline), "{waited:?}");
            first = first.or(exec.forecast_target);
        }
        None
    }

    #[test]
    fn poll_deadlines_do_not_put_off_the_forecast_update() {
        let (after, kept) = forecast_through_poll_deadlines(ExecutorSeed::None)
            .expect("the forecast update came between poll deadlines");
        assert!(kept, "the target moved before it was handed out");
        assert!(
            (DEFAULT_PERIOD_NS..2 * DEFAULT_PERIOD_NS).contains(&after),
            "the update came {after} ns after the first wait"
        );
    }

    #[test]
    fn seeded_forecast_restarted_at_every_wait_is_refused() {
        assert_eq!(
            forecast_through_poll_deadlines(ExecutorSeed::FreshForecastEachWait),
            None
        );
    }

    /// At 1 Hz, a forecast target set on an earlier wait does not cause a
    /// subsequent wait with a 5 ms silence bound and no deadline to park for a
    /// full second: it returns `Wait::Rest` at the bound while keeping its
    /// forecast target intact.
    #[test]
    fn forecast_wait_honors_shorter_silence_bound_and_keeps_target() {
        let mut device = MetalDevice::new(Capabilities::default()).unwrap();
        let mut exec = MetalFrameExecutor::new(SURFACE);
        exec.rate(&mut device, SURFACE, NonZeroU32::new(1).unwrap())
            .unwrap();
        exec.updates(true).unwrap();
        let wake = NoticeWake::default();
        wake.bind();

        let short_deadline = ffi::host_time_ns().saturating_add(5_000_000);
        let first = exec
            .wait(&wake.arm(), Some(short_deadline), 2_000_000_000)
            .unwrap();
        assert!(matches!(first, Wait::Deadline), "{first:?}");
        let kept_target = exec.forecast_target.expect("forecast target kept");

        let started = Instant::now();
        let second = exec.wait(&wake.arm(), None, 5_000_000).unwrap();
        let elapsed = started.elapsed();
        assert!(matches!(second, Wait::Rest), "{second:?}");
        assert!(
            elapsed < Duration::from_millis(250),
            "forecast wait exceeded 5 ms silence bound: parked for {elapsed:?}"
        );
        assert_eq!(
            exec.forecast_target,
            Some(kept_target),
            "silence-bound rest must keep the forecast target across wakes"
        );
    }

    fn upload(index: u32) -> Frame {
        let buffer = Handle::new(index, 1);
        Frame {
            commands: vec![
                Command::CreateBuffer(
                    buffer,
                    BufferDesc {
                        size: 256,
                        usage: BufferUsage::COPY_DST,
                    },
                ),
                Command::WriteBuffer {
                    buffer,
                    offset: 0,
                    bytes: ByteRange {
                        offset: 0,
                        length: 256,
                    },
                },
            ],
            bytes: vec![7; 256],
        }
    }

    /// What a device keeps of the poll deadline: after a submission and after
    /// a poll by a client that never reads it, and once an executor reads it
    /// with work pending.
    fn poll_deadlines_kept(seed: crate::tests::Seed) -> [Option<u64>; 3] {
        let mut d = MetalDevice::new(Capabilities::default()).unwrap();
        d.seed = seed;
        d.submit(SubmissionId(1), &upload(1));
        let submitted = d.next_poll.get();
        drop(d.poll());
        let polled = d.next_poll.get();
        d.submit(SubmissionId(2), &upload(2));
        let read = MetalFrameExecutor::new(SURFACE).poll_by(&d);
        [submitted, polled, read]
    }

    #[test]
    fn a_direct_client_keeps_no_poll_deadline() {
        let [submitted, polled, read] = poll_deadlines_kept(crate::tests::Seed::None);
        assert_eq!((submitted, polled), (None, None));
        assert!(read.is_some(), "an executor's reading makes the deadline");
    }

    #[test]
    fn seeded_poll_deadline_made_at_every_submission_is_refused() {
        let [submitted, ..] = poll_deadlines_kept(crate::tests::Seed::EagerPollDeadline);
        assert!(submitted.is_some());
    }

    fn config() -> MetalSurfaceConfig {
        MetalSurfaceConfig {
            width: 32,
            height: 32,
            format: Format::Bgra8Unorm,
            allows_next_drawable_timeout: true,
        }
    }

    /// A paced layer whose link never delivered (updates stay disabled, so it is
    /// scheduled paused) loses its device to a background refusal; recovery then
    /// reattaches the very same layer at once and paces it again. Answers the
    /// reattachment's refusal, if any.
    fn recover_and_reattach(seed: ExecutorSeed) -> Result<(), String> {
        let layer = CAMetalLayer::new();
        let mut d = MetalDevice::new(Capabilities::default())?;
        d.attach_metal_layer(SURFACE, layer.clone(), config())?;
        let mut exec = MetalFrameExecutor::new(SURFACE);
        exec.seed = seed;
        assert_eq!(exec.attach_and_pace(&mut d, SURFACE)?, Pacing::DisplayLink);
        assert_eq!(d.display_link_updates(SURFACE)?, (0, true));
        d.submit(SubmissionId(1), &frame_presenting());
        d.fail_next_background_command_buffer();
        let replies = d.poll();
        assert!(
            replies.iter().any(|r| matches!(
                &r.body,
                ReplyBody::Fault { reason, .. } if reason.contains("notPermitted")
            )),
            "{replies:?}"
        );
        assert!(d.is_lost());
        let mut next = exec.recover(Some(d), 2)?;
        next.attach_metal_layer(SURFACE, layer, config())?;
        assert_eq!(
            exec.attach_and_pace(&mut next, SURFACE)?,
            Pacing::DisplayLink
        );
        exec.updates(true)?;
        let mut frame = frame_presenting();
        for command in &mut frame.commands {
            match command {
                Command::CreateTexture(texture, _)
                | Command::Present {
                    target: PresentTarget::Surface { texture, .. },
                } => texture.generation = 2,
                Command::Destroy(_, handle) => handle.generation = 2,
                _ => {}
            }
        }
        let replies = submit_and_wait(&mut next, &frame);
        assert!(
            replies
                .iter()
                .any(|r| r.generation == 2 && r.body == ReplyBody::Committed),
            "{replies:?}"
        );
        Ok(())
    }

    #[test]
    fn recovery_waits_for_the_lost_link_and_reattaches_the_same_layer() {
        if !pacing::link_class_available() {
            return;
        }
        recover_and_reattach(ExecutorSeed::None).unwrap();
    }

    #[test]
    fn seeded_recovery_that_does_not_wait_for_the_lost_link_is_refused() {
        if !pacing::link_class_available() {
            return;
        }
        let refused = recover_and_reattach(ExecutorSeed::SkipDetachWait).unwrap_err();
        assert!(refused.contains("attached"), "{refused}");
    }

    /// After a loss stops the link and its thread ends, disabling updates (as the
    /// mount does at a loss) is no error: an ended link is already paused.
    #[test]
    fn disabling_updates_on_a_link_whose_thread_ended_is_no_error() {
        if !pacing::link_class_available() {
            return;
        }
        let mut d = attached(PacingSeed::None);
        let mut exec = MetalFrameExecutor::new(SURFACE);
        exec.attach_and_pace(&mut d, SURFACE).unwrap();
        exec.updates(true).unwrap();
        let shared = exec.source.as_ref().unwrap().shared.clone();
        d.lose_device();
        assert_eq!(shared.await_detached(DETACH_WAIT), Some(Ok(())));
        let control = exec.source.as_ref().unwrap().control.clone();
        let deadline = Instant::now() + Duration::from_secs(2);
        while control.resume().is_ok() {
            assert!(Instant::now() < deadline, "the pacing thread did not end");
            thread::sleep(Duration::from_millis(5));
        }
        exec.updates(false).unwrap();
    }

    #[test]
    fn the_classifier_reads_only_metal_not_permitted() {
        let classify = ffi::command_buffer_error;
        assert_eq!(
            not_permitted_mismatches(&|e| classify(e)),
            Vec::<&str>::new()
        );
    }

    /// The cases the classifier is held to; each name is one it got wrong.
    fn not_permitted_mismatches(
        classify: &dyn Fn(Option<&NSError>) -> ffi::CommandBufferFailure,
    ) -> Vec<&'static str> {
        let metal = ffi::command_buffer_domain();
        let foreign = NSString::from_str("org.exact.elsewhere");
        let not_permitted = MTLCommandBufferError::NotPermitted.0 as isize;
        let internal = MTLCommandBufferError::Internal.0 as isize;
        let cases: [(&str, Option<Retained<NSError>>, bool); 4] = [
            ("background refusal", Some(ffi::background_refusal()), true),
            (
                "other Metal code",
                Some(ffi::completion_error(metal, internal)),
                false,
            ),
            (
                "foreign domain",
                Some(ffi::completion_error(&foreign, not_permitted)),
                false,
            ),
            ("no error", None, false),
        ];
        cases
            .into_iter()
            .filter(|(_, error, background)| {
                matches!(
                    classify(error.as_deref()),
                    ffi::CommandBufferFailure::BackgroundNotPermitted(_)
                ) != *background
            })
            .map(|(name, ..)| name)
            .collect()
    }

    #[test]
    fn seeded_classifiers_reading_the_code_or_the_domain_alone_are_refused() {
        let code_only = |e: Option<&NSError>| match e {
            Some(e) if e.code() as usize == MTLCommandBufferError::NotPermitted.0 => {
                ffi::CommandBufferFailure::BackgroundNotPermitted(String::new())
            }
            _ => ffi::CommandBufferFailure::Other(String::new()),
        };
        assert_eq!(not_permitted_mismatches(&code_only), ["foreign domain"]);
        let metal = ffi::command_buffer_domain();
        let domain_only = |e: Option<&NSError>| match e {
            Some(e) if e.domain().isEqualToString(metal) => {
                ffi::CommandBufferFailure::BackgroundNotPermitted(String::new())
            }
            _ => ffi::CommandBufferFailure::Other(String::new()),
        };
        assert_eq!(not_permitted_mismatches(&domain_only), ["other Metal code"]);
    }

    /// A rest between updates is not a display period: the first update after
    /// updates are enabled again reads the forecast period.
    fn period_after_rest(seed: ExecutorSeed) -> u64 {
        let mut exec = MetalFrameExecutor::new(SURFACE);
        exec.seed = seed;
        exec.updates(true).unwrap();
        exec.update_period_ns(1_000_000_000);
        exec.updates(false).unwrap();
        exec.updates(true).unwrap();
        exec.update_period_ns(1_200_000_000)
    }

    #[test]
    fn disabling_updates_forgets_the_last_target() {
        assert_eq!(period_after_rest(ExecutorSeed::None), DEFAULT_PERIOD_NS);
        assert_eq!(
            period_after_rest(ExecutorSeed::KeepLastTarget),
            200_000_000,
            "the seed reports the rest as the period"
        );
    }

    /// A rate cap the lost generation stated is gone after recovery.
    fn cap_after_recovery(seed: ExecutorSeed) -> (Option<f32>, u64) {
        let mut d = MetalDevice::new(Capabilities::default()).unwrap();
        let mut exec = MetalFrameExecutor::new(SURFACE);
        exec.seed = seed;
        exec.rate(&mut d, SURFACE, NonZeroU32::new(30).unwrap())
            .unwrap();
        assert_eq!(exec.forecast_period_ns(), 33_333_334);
        let next = exec.recover(Some(d), 2).unwrap();
        assert_eq!(next.generation(), 2);
        (exec.requested_rate, exec.forecast_period_ns())
    }

    #[test]
    fn recovery_forgets_the_lost_generations_rate_cap() {
        assert_eq!(
            cap_after_recovery(ExecutorSeed::None),
            (None, DEFAULT_PERIOD_NS)
        );
        assert_eq!(
            cap_after_recovery(ExecutorSeed::KeepRateAcrossRecovery),
            (Some(30.0), 33_333_334)
        );
    }

    #[test]
    fn wait_resumes_in_loop_auto_paused_source_instead_of_resting() {
        let mut d = attached(PacingSeed::None);
        if !pacing::link_class_available() {
            return;
        }
        let mut exec = MetalFrameExecutor::new(SURFACE);
        assert_eq!(
            exec.attach_and_pace(&mut d, SURFACE).unwrap(),
            Pacing::DisplayLink
        );
        exec.updates(true).unwrap();
        let source = exec.source.as_ref().unwrap();
        // Simulate IDLE_UPDATES auto-pause happening concurrently while updates remain enabled:
        // the executor must resume the source inside its wait loop instead of misclassifying
        // self-pause silence as `Wait::Rest` (`LLP 1258.000` D2).
        {
            let mut slot = source.shared.slot();
            slot.paused = true;
            slot.last_resumed_ns = 0;
            slot.last_update_ns = 0;
        }
        let shared = source.shared.clone();
        let feeder = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_millis(200);
            while Instant::now() < deadline {
                if !shared.slot().paused {
                    let generation = shared.begin_update();
                    let _ = shared.deliver(None, update(1.0), generation);
                    return true;
                }
                thread::sleep(Duration::from_millis(2));
            }
            false
        });
        let wake = NoticeWake::default();
        wake.bind();
        let res = exec
            .wait(&wake.arm(), None, 250_000_000)
            .expect("wait succeeds");
        let resumed = feeder.join().unwrap();
        assert!(resumed, "wait must resume an auto-paused source");
        assert!(
            matches!(res, Wait::Update { .. }),
            "expected Wait::Update after in-loop resume, got {res:?}"
        );
    }

    /// A surface presented directly makes no executor slot; one an executor
    /// binds has it.
    #[test]
    fn only_an_executor_binding_makes_the_surface_slot() {
        assert!(!slot_after_direct_use(PacingSeed::None));
        let mut d = attached(PacingSeed::LinkAbsent);
        let mut exec = MetalFrameExecutor::new(SURFACE);
        assert_eq!(
            exec.attach_and_pace(&mut d, SURFACE).unwrap(),
            Pacing::NextDrawable(pacing::LINK_ABSENT)
        );
        assert!(d.layers[&SURFACE].executor_pending.get().is_none());
        if pacing::link_class_available() {
            let mut paced = attached(PacingSeed::None);
            exec.attach_and_pace(&mut paced, SURFACE).unwrap();
            assert!(paced.layers[&SURFACE].executor_pending.get().is_some());
        }
    }

    /// Whether a layer presented through directly, with no executor, has the slot.
    fn slot_after_direct_use(seed: PacingSeed) -> bool {
        let mut d = attached(seed);
        submit_and_wait(&mut d, &frame_presenting());
        d.layers[&SURFACE].executor_pending.get().is_some()
    }

    /// The seed makes the slot at attach, as every surface once did.
    #[test]
    fn seeded_slot_made_at_attach_is_refused() {
        assert!(slot_after_direct_use(PacingSeed::EagerSlot));
    }
}
