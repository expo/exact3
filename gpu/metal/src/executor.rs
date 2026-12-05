//! [`FrameExecutor`] implementation for [`MetalDevice`] (LLP 1187.000 A2, LLP 1210.006 D2).
//!
//! Drives the frame thread's single monotonic clock, enforces one live update binding at a time,
//! forwards visibility/rate/manifest registration to `MetalDevice`, and recovers lost generations.
use super::*;
use exact_gpu_device::pacing::{FrameExecutor, NoticeWake, TargetKind, Wait};
use std::num::NonZeroU32;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

/// Fallback presentation expiry bound (2 seconds per LLP 1187.001 B5).
const PRESENT_EXPIRY_NS: u64 = 2_000_000_000;
/// Polling cadence while GPU submissions or readbacks remain pending on the device.
const POLL_INTERVAL_NS: u64 = 2_000_000;
/// Default display interval when pacing without an active `CAMetalDisplayLink` (60 Hz).
const DEFAULT_PERIOD_NS: u64 = 16_666_667;

/// Token holding one display update for a frame; dropping releases it so the next `wait` is admitted.
#[derive(Debug)]
pub struct MetalUpdateBinding {
    held: Arc<AtomicBool>,
}

impl Drop for MetalUpdateBinding {
    fn drop(&mut self) {
        self.held.store(false, Ordering::SeqCst);
    }
}

/// Frame-thread executor implementing [`exact_gpu_device::pacing::FrameExecutor`] over [`MetalDevice`].
pub struct MetalFrameExecutor {
    origin: Instant,
    surface: SurfaceId,
    host_layer: Option<HostLayer>,
    requested: Capabilities,
    updates_enabled: bool,
    period_ns: u64,
    min_period_ns: u64,
    last_activity_ns: u64,
    binding_held: Arc<AtomicBool>,
    pending_fault: Option<String>,
}

impl MetalFrameExecutor {
    /// Creates a Metal frame executor pacing `surface` with optional [`HostLayer`] recovery.
    pub fn new(surface: SurfaceId, requested: Capabilities) -> Self {
        Self {
            origin: Instant::now(),
            surface,
            host_layer: None,
            requested,
            updates_enabled: false,
            period_ns: DEFAULT_PERIOD_NS,
            min_period_ns: 0,
            last_activity_ns: 0,
            binding_held: Arc::new(AtomicBool::new(false)),
            pending_fault: None,
        }
    }

    /// Associates a UIKit/AppKit [`HostLayer`] so device recovery reopens `MetalDevice::for_host`.
    pub fn with_host_layer(mut self, host_layer: HostLayer) -> Self {
        self.host_layer = Some(host_layer);
        self
    }

    /// Overrides the baseline display period in nanoseconds (clamped to >= 1 ns).
    pub fn with_period_ns(mut self, period_ns: u64) -> Self {
        self.period_ns = period_ns.max(1);
        self
    }

    /// Current monotonic timestamp in nanoseconds in this executor's time domain.
    pub fn now_ns(&self) -> u64 {
        self.origin
            .elapsed()
            .as_nanos()
            .try_into()
            .unwrap_or(u64::MAX)
    }

    /// Surface id managed by this executor.
    pub fn surface(&self) -> SurfaceId {
        self.surface
    }

    fn take_fault(&mut self) -> Result<(), String> {
        if let Some(err) = self.pending_fault.take() {
            return Err(err);
        }
        Ok(())
    }
}

impl FrameExecutor<MetalDevice> for MetalFrameExecutor {
    type Binding = MetalUpdateBinding;

    fn wait(
        &mut self,
        wake: &NoticeWake,
        deadline: Option<u64>,
        bound_ns: u64,
    ) -> Result<Wait<Self::Binding>, String> {
        self.take_fault()?;
        if self.binding_held.load(Ordering::SeqCst) {
            return Err(
                "previous Metal update binding is still held; fix: drop the binding before calling wait"
                    .into(),
            );
        }

        let start = self.now_ns();
        let period = self.period_ns.max(self.min_period_ns).max(1);
        let silence_origin = self.last_activity_ns.max(start);
        let next_update = self.updates_enabled.then(|| start.saturating_add(period));
        let rest_at = self
            .updates_enabled
            .then(|| silence_origin.saturating_add(bound_ns));

        loop {
            if wake.interrupted() {
                return Ok(Wait::Wake);
            }
            let now = self.now_ns();
            if deadline.is_some_and(|d| d <= now) {
                return Ok(Wait::Deadline);
            }
            if let Some(target) = next_update {
                if rest_at.is_some_and(|r| r < target && r <= now) {
                    return Ok(Wait::Rest);
                }
                if target <= now {
                    if rest_at.is_some_and(|r| r < target) {
                        return Ok(Wait::Rest);
                    }
                    self.last_activity_ns = now;
                    self.binding_held.store(true, Ordering::SeqCst);
                    return Ok(Wait::Update {
                        target,
                        period,
                        kind: TargetKind::Display,
                        binding: MetalUpdateBinding {
                            held: self.binding_held.clone(),
                        },
                    });
                }
            }

            let due = [deadline, next_update, rest_at].into_iter().flatten().min();
            match due {
                Some(d) => {
                    let rem = d.saturating_sub(now);
                    if rem > 0 {
                        thread::park_timeout(Duration::from_nanos(rem));
                    }
                }
                None => thread::park(),
            }
        }
    }

    fn updates(&mut self, enabled: bool) -> Result<(), String> {
        self.take_fault()?;
        if enabled && !self.updates_enabled {
            self.last_activity_ns = self.now_ns();
        }
        self.updates_enabled = enabled;
        Ok(())
    }

    fn poll_by(&self, d: &MetalDevice) -> Option<u64> {
        (!d.flight.is_empty() || !d.replies.is_empty() || d.feedback.has_pending())
            .then(|| self.now_ns().saturating_add(POLL_INTERVAL_NS))
    }

    fn expires(&self, _d: &MetalDevice, _id: SubmissionId, began: u64) -> u64 {
        began.saturating_add(PRESENT_EXPIRY_NS)
    }

    fn visible(&mut self, d: &mut MetalDevice, shown: bool) -> Result<(), String> {
        d.set_surface_visible(self.surface, shown)
    }

    fn rate(&mut self, d: &mut MetalDevice, hz: NonZeroU32) -> Result<(), String> {
        self.min_period_ns = 1_000_000_000u64.div_ceil(u64::from(hz.get()));
        if matches!(d.metal_pacing(self.surface), Some(Pacing::DisplayLink)) {
            d.set_metal_frame_rate(self.surface, Some(hz.get() as f32))?;
        }
        Ok(())
    }

    fn register(&mut self, d: &mut MetalDevice, bundle: &[u8]) -> Result<(), String> {
        let variants = decode_metal_manifest(bundle)?;
        d.register_shaders(variants)
    }

    fn recover(
        &mut self,
        old: Option<MetalDevice>,
        generation: u32,
    ) -> Result<MetalDevice, String> {
        match old {
            Some(mut dev) => {
                if !dev.is_lost() && dev.generation() == generation {
                    dev.detach_surface(self.surface);
                    return Ok(dev);
                }
                if !dev.is_lost() {
                    dev.lose_device();
                }
                let expected = dev.generation().checked_add(1);
                if expected != Some(generation) {
                    return Err(format!(
                        "Metal recovery requested generation {generation}, but device advances from {} to {:?}; fix: request generation {}",
                        dev.generation(),
                        expected,
                        dev.generation().saturating_add(1)
                    ));
                }
                dev.recover_device()?;
                Ok(dev)
            }
            None => {
                let mut dev = match &self.host_layer {
                    Some(host) => MetalDevice::for_host(host, self.requested)?,
                    None => MetalDevice::new(self.requested)?,
                };
                if dev.generation() != generation {
                    dev.table.reset(generation);
                }
                Ok(dev)
            }
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_env = "sim")))]
mod tests {
    use super::*;

    #[test]
    fn frame_executor_enforces_wake_deadline_update_binding_and_recovery() {
        let mut exec = MetalFrameExecutor::new(SurfaceId(1), Capabilities::default())
            .with_period_ns(2_000_000);
        let wake = NoticeWake::default();
        wake.bind();

        // Pre-signalled wake wins immediately before parking.
        let armed = wake.arm();
        wake.signal();
        assert!(matches!(
            exec.wait(&armed, None, 100_000_000).unwrap(),
            Wait::Wake
        ));

        // Past deadline returns Deadline immediately when updates are disabled.
        let armed = wake.arm();
        assert!(matches!(
            exec.wait(&armed, Some(0), 100_000_000).unwrap(),
            Wait::Deadline
        ));

        // Enabling updates delivers an Update with a live binding; holding it refuses the next wait.
        exec.updates(true).unwrap();
        let armed = wake.arm();
        let binding = match exec.wait(&armed, None, 100_000_000).unwrap() {
            Wait::Update {
                period,
                kind,
                binding,
                ..
            } => {
                assert_eq!(period, 2_000_000);
                assert_eq!(kind, TargetKind::Display);
                binding
            }
            other => panic!("expected Wait::Update, got {other:?}"),
        };
        let armed = wake.arm();
        assert!(exec.wait(&armed, None, 100_000_000).is_err());
        drop(binding);

        // Rest bound shorter than display period answers Wait::Rest cleanly.
        let armed = wake.arm();
        assert!(matches!(
            exec.wait(&armed, None, 100_000).unwrap(),
            Wait::Rest
        ));

        // Device recovery advances generation cleanly.
        let dev = MetalDevice::new(Capabilities::default()).unwrap();
        let next_gen = dev.generation() + 1;
        let recovered = exec.recover(Some(dev), next_gen).unwrap();
        assert_eq!(recovered.generation(), next_gen);
        assert_eq!(
            exec.expires(&recovered, SubmissionId(1), 100),
            100 + PRESENT_EXPIRY_NS
        );
    }
}
