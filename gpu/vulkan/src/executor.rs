//! [`FrameExecutor`] implementation for [`VulkanDevice`] (LLP 1187.001 B4, LLP 1210.006 D2).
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
/// Polling cadence while Vulkan submissions remain in flight.
const POLL_INTERVAL_NS: u64 = 2_000_000;
/// Default display interval when pacing without an external choreographer (60 Hz).
const DEFAULT_PERIOD_NS: u64 = 16_666_667;

/// Token holding one display update for a frame; dropping releases it before the next `wait`.
#[derive(Debug)]
pub struct VulkanUpdateBinding {
    held: Arc<AtomicBool>,
}

impl Drop for VulkanUpdateBinding {
    fn drop(&mut self) {
        self.held.store(false, Ordering::SeqCst);
    }
}

/// Frame-thread executor implementing [`exact_gpu_device::pacing::FrameExecutor`] over [`VulkanDevice`].
pub struct VulkanFrameExecutor {
    origin: Instant,
    surface: SurfaceId,
    requested: Capabilities,
    updates_enabled: bool,
    visible: bool,
    period_ns: u64,
    min_period_ns: u64,
    last_activity_ns: u64,
    binding_held: Arc<AtomicBool>,
}

impl VulkanFrameExecutor {
    /// Creates a Vulkan frame executor pacing `surface` on a single monotonic clock.
    pub fn new(surface: SurfaceId, requested: Capabilities) -> Self {
        Self {
            origin: Instant::now(),
            surface,
            requested,
            updates_enabled: false,
            visible: true,
            period_ns: DEFAULT_PERIOD_NS,
            min_period_ns: 0,
            last_activity_ns: 0,
            binding_held: Arc::new(AtomicBool::new(false)),
        }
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

    /// Whether the managed surface is currently marked visible.
    pub fn is_visible(&self) -> bool {
        self.visible
    }
}

impl FrameExecutor<VulkanDevice> for VulkanFrameExecutor {
    type Binding = VulkanUpdateBinding;

    fn wait(
        &mut self,
        wake: &NoticeWake,
        deadline: Option<u64>,
        bound_ns: u64,
    ) -> Result<Wait<Self::Binding>, String> {
        if self.binding_held.load(Ordering::SeqCst) {
            return Err(
                "previous Vulkan update binding is still held; fix: drop the binding before calling wait"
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
                        binding: VulkanUpdateBinding {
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
        if enabled && !self.updates_enabled {
            self.last_activity_ns = self.now_ns();
        }
        self.updates_enabled = enabled;
        Ok(())
    }

    fn poll_by(&self, d: &VulkanDevice) -> Option<u64> {
        (!d.flight.is_empty() || !d.replies.is_empty())
            .then(|| self.now_ns().saturating_add(POLL_INTERVAL_NS))
    }

    fn expires(&self, _d: &VulkanDevice, _id: SubmissionId, began: u64) -> u64 {
        began.saturating_add(PRESENT_EXPIRY_NS)
    }

    fn visible(&mut self, _d: &mut VulkanDevice, shown: bool) -> Result<(), String> {
        self.visible = shown;
        Ok(())
    }

    fn rate(&mut self, _d: &mut VulkanDevice, hz: NonZeroU32) -> Result<(), String> {
        self.min_period_ns = 1_000_000_000u64.div_ceil(u64::from(hz.get()));
        Ok(())
    }

    fn register(&mut self, d: &mut VulkanDevice, bundle: &[u8]) -> Result<(), String> {
        d.register_manifest(bundle)
    }

    fn recover(
        &mut self,
        old: Option<VulkanDevice>,
        generation: u32,
    ) -> Result<VulkanDevice, String> {
        match old {
            Some(mut dev) => {
                if !dev.is_lost() && dev.generation() == generation {
                    let _ = dev.detach_surface(self.surface);
                    return Ok(dev);
                }
                if !dev.is_lost() {
                    dev.lose_device();
                }
                let expected = dev.generation().checked_add(1);
                if expected != Some(generation) {
                    return Err(format!(
                        "Vulkan recovery requested generation {generation}, but device advances from {} to {:?}; fix: request generation {}",
                        dev.generation(),
                        expected,
                        dev.generation().saturating_add(1)
                    ));
                }
                dev.recover_device()?;
                Ok(dev)
            }
            None => {
                let mut dev = VulkanDevice::new(self.requested)?;
                if dev.generation() != generation {
                    dev.table.reset(generation);
                }
                Ok(dev)
            }
        }
    }
}
