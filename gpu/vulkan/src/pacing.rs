//! Vulkan frame clock executor (`FrameExecutor<VulkanDevice>`, LLP 1187.001 B4).
mod core;
pub(crate) mod machine;

use crate::{Capabilities, SurfacePlatform, VulkanAdapter, VulkanDevice, ffi};
use core::{Binding, ClockSource, Core};
use exact_gpu_device::{
    Device, FrameExecutor, NoticeWake, SubmissionId, SurfaceId, TargetKind, Wait,
};
use machine::select_timeline;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;

/// Interrupt handle signalling the frame thread's wait from any thread (`NoticeWake::with_signal`).
#[derive(Clone)]
pub struct VulkanInterrupt(Arc<ffi::android_clock::WakeInner>);

impl Default for VulkanInterrupt {
    fn default() -> Self {
        Self::new()
    }
}

impl VulkanInterrupt {
    pub fn new() -> Self {
        Self(Arc::new(ffi::android_clock::WakeInner::new()))
    }

    /// Closure passed to [`NoticeWake::with_signal`]. Each signal wakes the frame thread wait.
    pub fn signal(&self) -> impl Fn() + Send + Sync + 'static {
        let weak = Arc::downgrade(&self.0);
        move || {
            if let Some(inner) = weak.upgrade() {
                inner.raise();
            }
        }
    }
}

struct PlatformClock {
    wake: Arc<ffi::android_clock::WakeInner>,
    _claim: ffi::android_clock::WakeClaim,
    #[cfg(target_os = "android")]
    android: Option<ffi::android_clock::android::AndroidClock>,
}

impl PlatformClock {
    fn open(
        wake: Arc<ffi::android_clock::WakeInner>,
        platform: Option<SurfacePlatform>,
    ) -> Result<Self, String> {
        let _claim = wake.claim()?;
        #[cfg(not(target_os = "android"))]
        let _ = platform;
        #[cfg(target_os = "android")]
        let android = match platform {
            Some(SurfacePlatform::Android) => Some(ffi::android_clock::android::AndroidClock::new(
                wake.clone(),
            )?),
            _ => None,
        };
        Ok(Self {
            wake,
            _claim,
            #[cfg(target_os = "android")]
            android,
        })
    }
}

impl ClockSource for PlatformClock {
    fn now_ns(&self) -> u64 {
        ffi::android_clock::monotonic_ns()
    }

    fn wire(&self, wake: &NoticeWake) -> Result<(), String> {
        if self.wake.knows(wake) {
            Ok(())
        } else {
            Err(machine::Refusal::Unwired.to_string())
        }
    }

    fn drain_wake(&self) {
        self.wake.drain();
    }

    fn request_update(&mut self) -> Result<(), String> {
        #[cfg(target_os = "android")]
        if let Some(android) = &mut self.android {
            return android.post_next();
        }
        Ok(())
    }

    fn callback_pending(&self) -> bool {
        #[cfg(target_os = "android")]
        if let Some(android) = &self.android {
            return android.is_pending();
        }
        false
    }

    fn poll_once(
        &mut self,
        until: Option<u64>,
        #[cfg_attr(not(target_os = "android"), allow(unused_variables))]
        deliver: &mut dyn FnMut(u64, u64, u64, Option<u64>, TargetKind),
    ) -> Result<(), String> {
        #[cfg(target_os = "android")]
        if let Some(android) = &mut self.android {
            if let Some(raw) = android.poll_once(until)? {
                let now = self.now_ns();
                let slice = &raw.timelines[..raw.len];
                if let Some((expected, deadline, hint)) = select_timeline(now, slice, raw.preferred)
                {
                    deliver(now, expected, deadline, hint, raw.kind);
                }
            }
            return Ok(());
        }
        let now = self.now_ns();
        let park_for =
            until.map(|target| std::time::Duration::from_nanos(target.saturating_sub(now)));
        match park_for {
            Some(d) if d.is_zero() => {}
            Some(d) => std::thread::park_timeout(d),
            None => std::thread::park(),
        }
        Ok(())
    }
}

/// Binding returned by [`VulkanFrameExecutor::wait`].
#[derive(Debug)]
pub struct VulkanBinding(#[allow(dead_code)] Binding<PlatformClock>);

/// Vulkan frame clock and generation manager implementing [`FrameExecutor`].
pub struct VulkanFrameExecutor {
    requested: Capabilities,
    validation: bool,
    platform: Option<SurfacePlatform>,
    core: Rc<Core<PlatformClock>>,
}

impl VulkanFrameExecutor {
    /// Creates an executor bound to the calling frame thread and its wake signal.
    pub fn new(
        requested: Capabilities,
        platform: Option<SurfacePlatform>,
        interrupt: &VulkanInterrupt,
    ) -> Result<Self, String> {
        Self::configured(requested, false, platform, interrupt)
    }

    /// Creates an executor with optional Vulkan validation layers enabled.
    pub fn configured(
        requested: Capabilities,
        validation: bool,
        platform: Option<SurfacePlatform>,
        interrupt: &VulkanInterrupt,
    ) -> Result<Self, String> {
        let clock = PlatformClock::open(interrupt.0.clone(), platform)?;
        Ok(Self {
            requested,
            validation,
            platform,
            core: Core::new(clock),
        })
    }

    /// Current monotonic clock timestamp in nanoseconds.
    pub fn now() -> u64 {
        ffi::android_clock::monotonic_ns()
    }

    /// Attaches pacing to an attached surface on `d`.
    pub fn follow(&mut self, d: &mut VulkanDevice, surface: SurfaceId) -> Result<(), String> {
        d.surface_live()?;
        let current = d.surfaces.get(&surface.0).ok_or_else(|| {
            "Vulkan surface is not attached; fix: attach the surface before following it"
                .to_string()
        })?;
        if current.is_paced() {
            return Err(
                "Vulkan surface is already followed by a frame executor; fix: detach the surface or recover its device before following it again"
                    .into(),
            );
        }
        let source = self.core.follow(surface.0)?;
        let weak = Rc::downgrade(&self.core);
        if let Some(s) = d.surfaces.get_mut(&surface.0) {
            s.set_pacing(
                source,
                Box::new(move || {
                    if let Some(core) = weak.upgrade() {
                        core.stop_source(source);
                    }
                }),
            );
        }
        let generation = d.generation();
        self.core.machine.borrow_mut().serve(generation);
        self.core.clock.borrow().wake.serve(Some(generation));
        Ok(())
    }

    fn adopt(&self, d: &VulkanDevice) {
        let generation = d.generation();
        self.core.machine.borrow_mut().serve(generation);
        self.core.clock.borrow().wake.serve(Some(generation));
    }

    fn open(&self, generation: u32) -> Result<VulkanDevice, String> {
        let mut device =
            VulkanAdapter::configured(self.validation, true, self.requested, self.platform)?
                .open()?;
        device.table.reset(generation);
        Ok(device)
    }
}

impl FrameExecutor<VulkanDevice> for VulkanFrameExecutor {
    type Binding = VulkanBinding;

    fn wait(
        &mut self,
        wake: &NoticeWake,
        deadline: Option<u64>,
        bound_ns: u64,
    ) -> Result<Wait<VulkanBinding>, String> {
        self.core
            .wait(wake, deadline, bound_ns)
            .map(|wait| match wait {
                Wait::Update {
                    target,
                    period,
                    kind,
                    binding,
                } => Wait::Update {
                    target,
                    period,
                    kind,
                    binding: VulkanBinding(binding),
                },
                Wait::Wake => Wait::Wake,
                Wait::Deadline => Wait::Deadline,
                Wait::Rest => Wait::Rest,
            })
    }

    fn updates(&mut self, enabled: bool) -> Result<(), String> {
        self.core.updates(enabled)
    }

    fn poll_by(&self, d: &VulkanDevice) -> Option<u64> {
        d.next_poll_ns()
    }

    fn expires(&self, d: &VulkanDevice, id: SubmissionId, began: u64) -> u64 {
        d.timing_expiry(id).unwrap_or(began)
    }

    fn visible(&mut self, d: &mut VulkanDevice, shown: bool) -> Result<(), String> {
        let (followed, surface) = self
            .core
            .machine
            .borrow()
            .followed_surface()
            .map_err(|r| r.to_string())?;
        d.surface_live()?;
        if !d.follows_source(followed) {
            return Err(machine::Refusal::Following.to_string());
        }
        d.check_surface_visible(SurfaceId(surface))?;
        self.core.visible(shown)?;
        d.set_surface_visible(SurfaceId(surface), shown)?;
        self.adopt(d);
        Ok(())
    }

    fn rate(&mut self, d: &mut VulkanDevice, hz: NonZeroU32) -> Result<(), String> {
        let (followed, surface) = self
            .core
            .machine
            .borrow()
            .followed_surface()
            .map_err(|r| r.to_string())?;
        d.surface_live()?;
        if !d.follows_source(followed) {
            return Err(machine::Refusal::Following.to_string());
        }
        d.set_surface_frame_rate(SurfaceId(surface), hz)?;
        self.core.rate(hz)?;
        self.adopt(d);
        Ok(())
    }

    fn register(&mut self, d: &mut VulkanDevice, bundle: &[u8]) -> Result<(), String> {
        d.register_manifest(bundle)?;
        self.adopt(d);
        Ok(())
    }

    fn recover(
        &mut self,
        old: Option<VulkanDevice>,
        generation: u32,
    ) -> Result<VulkanDevice, String> {
        let old_gen = old.as_ref().map(|d| d.generation());
        if let Some(followed) = self.core.machine.borrow().followed() {
            let owned_by_old = old.as_ref().is_some_and(|d| d.follows_source(followed));
            if !owned_by_old {
                return Err(machine::Refusal::Following.to_string());
            }
        }
        self.core
            .machine
            .borrow_mut()
            .check_recovery(old_gen, generation)
            .map_err(|r| r.to_string())?;
        self.core.clock.borrow().wake.serve(None);
        let device = match old {
            Some(mut d) => {
                if !d.is_lost() {
                    d.lose_device();
                }
                d.recover_unattached(generation)?
            }
            None => self.open(generation)?,
        };
        if let Some(followed) = self.core.machine.borrow().followed() {
            self.core.stop_source(followed);
        }
        self.adopt(&device);
        Ok(device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vulkan_frame_executor_wait_handles_wake_deadline_and_identity() {
        let interrupt = VulkanInterrupt::new();
        let wake = NoticeWake::with_signal(interrupt.signal());
        wake.bind();
        let mut exec = VulkanFrameExecutor::new(Capabilities::default(), None, &interrupt).unwrap();

        let duplicate = VulkanFrameExecutor::new(Capabilities::default(), None, &interrupt);
        assert!(
            duplicate
                .err()
                .is_some_and(|e| e.contains("already claimed") && e.contains("fix: "))
        );

        let foreign = NoticeWake::with_signal(|| {});
        let err = exec.wait(&foreign, None, 1_000_000).unwrap_err();
        assert!(err.contains("fix: "));

        let armed = wake.arm();
        wake.signal();
        assert!(matches!(
            exec.wait(&armed, None, 10_000_000).unwrap(),
            Wait::Wake
        ));

        exec.updates(false).unwrap();
        let past = VulkanFrameExecutor::now().saturating_sub(1);
        let armed = wake.arm();
        assert!(matches!(
            exec.wait(&armed, Some(past), 10_000_000).unwrap(),
            Wait::Deadline
        ));

        drop(exec);
        let reused = VulkanFrameExecutor::new(Capabilities::default(), None, &interrupt);
        assert!(reused.is_ok());
    }

    #[test]
    #[ignore = "requires a Vulkan loader and headless surface"]
    fn vulkan_frame_executor_recover_rate_visibility_and_poll_schedule() {
        let interrupt = VulkanInterrupt::new();
        let wake = NoticeWake::with_signal(interrupt.signal());
        wake.bind();
        let mut exec = VulkanFrameExecutor::new(
            Capabilities::default(),
            Some(SurfacePlatform::Headless),
            &interrupt,
        )
        .unwrap();
        let mut d = exec.recover(None, 1).unwrap();
        assert_eq!(d.generation(), 1);
        assert_eq!(exec.poll_by(&d), None);

        let id = SurfaceId(0);
        d.attach_headless_surface(
            id,
            exact_gpu_device::Size {
                width: 4,
                height: 4,
            },
            exact_gpu_device::Format::Bgra8Unorm,
        )
        .unwrap();
        exec.follow(&mut d, id).unwrap();
        exec.visible(&mut d, false).unwrap();
        exec.rate(&mut d, NonZeroU32::new(30).unwrap()).unwrap();

        let began = VulkanFrameExecutor::now();
        assert_eq!(exec.expires(&d, SubmissionId(99), began), began);

        let bad = exec.recover(Some(d), 1);
        assert!(bad.is_err());

        let d = exec.recover(None, 2).unwrap();
        assert_eq!(d.generation(), 2);
    }
}
