//! A deterministic WSI boundary. Acquisitions cycle through the available images.
//! A native fence wait collects its image independently of queue idle.
use super::*;
pub(super) use crate::native_result::{Error, Point};
use ash::vk::Handle as NativeHandle;
use std::cell::{Cell, RefCell};
use vk::Result as R;

#[cfg(target_os = "android")]
pub mod android_clock {
    pub mod android {
        pub struct AndroidWindow;
        impl AndroidWindow {
            pub fn set_frame_rate(&self, _: std::num::NonZeroU32) -> Result<(), String> {
                Ok(())
            }
        }
    }
}

pub struct Owned<T: NativeHandle + Copy> {
    pub raw: T,
    cx: Rc<Context>,
}

impl<T: NativeHandle + Copy> Drop for Owned<T> {
    fn drop(&mut self) {
        let l = self.cx.ledger.borrow();
        let raw = self.raw.as_raw();
        let busy = l
            .presents
            .iter()
            .any(|(f, p)| !p.signalled && (f.as_raw() == raw || p.semaphore.as_raw() == raw));
        assert!(
            self.cx.native_loss.get() || !busy,
            "destroyed synchronization before native completion"
        );
    }
}

struct QueuedPresent {
    chain: u64,
    image: u32,
    semaphore: vk::Semaphore,
    serial: u64,
    signalled: bool,
}

#[derive(Default)]
pub struct Ledger {
    pub chains: BTreeMap<u64, u64>,
    presents: BTreeMap<vk::Fence, QueuedPresent>,
    acquired: std::collections::BTreeSet<(u64, u32)>,
    pub next_image: Option<u32>,
    pub occurrence: usize,
    serial: u64,
    uncertain: std::collections::BTreeSet<vk::Fence>,
    idle: u64,
    last_present: BTreeMap<u64, u64>,
    retired: std::collections::BTreeSet<u64>,
    pub armed: Option<(Point, R)>,
    pub returned: Option<(Point, R)>,
    pub clock_ns: u64,
    pub display_timing: bool,
    pub past_timings: BTreeMap<u64, Vec<crate::timings::PastTiming>>,
    pub submitted_timings: Vec<(u64, u32)>,
}

impl Ledger {
    pub fn handles(&self, surface: u64) -> [Option<vk::SwapchainKHR>; 2] {
        let mut slots = [None; 2];
        for (&chain, _) in self.chains.iter().filter(|(_, window)| **window == surface) {
            let retired = usize::from(self.retired.contains(&chain));
            assert!(
                slots[retired]
                    .replace(vk::SwapchainKHR::from_raw(chain))
                    .is_none()
            );
        }
        slots
    }

    pub fn fence_masks(&self, surface: u64) -> [Option<u64>; 2] {
        self.handles(surface).map(|handle| {
            handle.map(|c| {
                self.presents
                    .values()
                    .filter(|p| p.chain == c.as_raw())
                    .fold(0, |bits, p| bits | (1 << p.image))
            })
        })
    }

    pub fn covered(&self, chain: vk::SwapchainKHR) -> bool {
        self.last_present
            .get(&chain.as_raw())
            .is_some_and(|n| *n <= self.idle)
    }

    pub fn unfinished_images(&self) -> std::collections::BTreeSet<(u64, u32)> {
        self.presents
            .values()
            .filter(|p| !p.signalled)
            .map(|p| (self.chains[&p.chain], p.image))
            .collect()
    }
}

pub struct Context {
    pub handles: Rc<Cell<u64>>,
    pub native_loss: Cell<bool>,
    pub ledger: RefCell<Ledger>,
    pub trace: RefCell<trace::Trace>,
}
impl Context {
    pub fn new(handles: Rc<Cell<u64>>) -> Rc<Self> {
        Rc::new(Self {
            handles,
            native_loss: Cell::new(false),
            ledger: Default::default(),
            trace: Default::default(),
        })
    }
    pub fn call(&self, point: Point) -> Result<(), R> {
        let mut l = self.ledger.borrow_mut();
        if let Some((p, r)) = l.armed
            && p == point
        {
            if l.occurrence > 0 {
                l.occurrence -= 1;
                return Ok(());
            }
            l.armed = None;
            l.returned = Some((p, r));
            return Err(r);
        }
        Ok(())
    }
    fn handle<T: NativeHandle>(&self) -> T {
        let n = self.handles.get() + 1;
        self.handles.set(n);
        T::from_raw(n)
    }
    pub fn platform(&self) -> Option<SurfacePlatform> {
        Some(SurfacePlatform::Headless)
    }
    pub fn headless(self: &Rc<Self>) -> Result<Rc<NativeSurface>, Error> {
        self.call(Point::Headless)?;
        Ok(Rc::new(NativeSurface {
            id: self.handle::<vk::SurfaceKHR>().as_raw(),
            lost: Cell::new(false),
            extent: Cell::new(None),
            turned: Cell::new(None),
            hidden: Cell::new(false),
            unsupported_turn: Cell::new(false),
        }))
    }
    pub fn binary(self: &Rc<Self>) -> Result<Owned<vk::Semaphore>, Error> {
        self.call(Point::Binary)?;
        Ok(Owned {
            raw: self.handle(),
            cx: self.clone(),
        })
    }
    pub fn fence(self: &Rc<Self>) -> Result<Owned<vk::Fence>, Error> {
        self.call(Point::Fence)?;
        Ok(Owned {
            raw: self.handle(),
            cx: self.clone(),
        })
    }
    pub fn view(
        self: &Rc<Self>,
        _: &vk::ImageViewCreateInfo<'_>,
    ) -> Result<Owned<vk::ImageView>, Error> {
        Ok(Owned {
            raw: self.handle(),
            cx: self.clone(),
        })
    }
    pub fn framebuffer(
        self: &Rc<Self>,
        _: &vk::FramebufferCreateInfo<'_>,
    ) -> Result<Owned<vk::Framebuffer>, Error> {
        Ok(Owned {
            raw: self.handle(),
            cx: self.clone(),
        })
    }
    pub fn present_fences(&self) -> bool {
        true
    }
    pub fn reports_display_timing(&self) -> bool {
        self.ledger.borrow().display_timing
    }
    pub fn clock_ns(&self) -> u64 {
        self.ledger.borrow().clock_ns
    }
    pub fn observe(&self, e: R) {
        if e == R::ERROR_DEVICE_LOST {
            self.native_loss.set(true)
        }
    }
    pub fn idle_until(&self, until: Instant) -> Result<(), R> {
        self.call(Point::Idle)?;
        present::left(until)?;
        let mut l = self.ledger.borrow_mut();
        l.idle = l.serial;
        Ok(())
    }
    pub fn wait_wsi_for(&self, fence: vk::Fence, timeout: u64) -> Result<(), R> {
        assert!(timeout <= present::BOUND.as_nanos() as u64);
        let unknown = self.ledger.borrow().uncertain.contains(&fence);
        self.call(
            if unknown || self.ledger.borrow().presents.contains_key(&fence) {
                Point::WaitPresent
            } else {
                Point::WaitAcquire
            },
        )?;
        if unknown {
            return Err(R::TIMEOUT);
        }
        if let Some(present) = self.ledger.borrow_mut().presents.get_mut(&fence) {
            present.signalled = true;
        }
        Ok(())
    }
    pub fn wait_wsi(&self, fence: vk::Fence) -> Result<(), R> {
        self.wait_wsi_for(fence, present::BOUND.as_nanos() as u64)
    }
    pub fn reset_wsi(&self, fence: vk::Fence) -> Result<(), R> {
        self.call(Point::ResetWsi)?;
        if let Some(present) = self.ledger.borrow_mut().presents.remove(&fence) {
            assert!(present.signalled, "reset a pending present fence");
        }
        Ok(())
    }
    pub fn finish_idle_wait(&self, _: Instant) -> Result<(), R> {
        Ok(())
    }
    #[cfg(feature = "surface-tests")]
    pub fn received<T>(&self, _: Point, _: &Result<T, R>, _: bool) {}
}

pub struct NativeSurface {
    pub id: u64,
    lost: Cell<bool>,
    pub extent: Cell<Option<Size>>,
    /// The window's current transform, once a test has turned it.
    pub turned: Cell<Option<vk::SurfaceTransformFlagsKHR>>,
    /// A seeded defect: the capability query goes on reporting the identity.
    pub hidden: Cell<bool>,
    /// Simulates a transform omitted from `supportedTransforms`.
    pub unsupported_turn: Cell<bool>,
}
pub struct Configuration {
    rotation: crate::rotation::Rotation,
    chain_size: Size,
    pre_transform: vk::SurfaceTransformFlagsKHR,
}
impl Configuration {
    pub fn format(&self) -> Format {
        Format::Bgra8Unorm
    }
    pub fn readable(&self) -> bool {
        false
    }
    pub fn rotation(&self) -> crate::rotation::Rotation {
        self.rotation
    }
    pub fn chain_size(&self) -> Size {
        self.chain_size
    }
}
impl NativeSurface {
    fn call(&self, cx: &Context, point: Point) -> Result<(), R> {
        if self.lost.get() {
            return Err(R::ERROR_SURFACE_LOST_KHR);
        }
        let result = cx.call(point);
        if result == Err(R::ERROR_SURFACE_LOST_KHR) {
            self.lost.set(true);
        }
        result
    }

    pub fn configuration(
        &self,
        cx: &Context,
        size: Size,
        _: Format,
        _: bool,
    ) -> Result<Configuration, Error> {
        use vk::SurfaceTransformFlagsKHR as T;
        if self.lost.get() {
            return Err(R::ERROR_SURFACE_LOST_KHR.into());
        }
        let pre_transform = match self.turned.get().filter(|_| !self.hidden.get()) {
            Some(turn) => {
                if !self.unsupported_turn.get()
                    && matches!(
                        turn,
                        T::IDENTITY | T::INHERIT | T::ROTATE_90 | T::ROTATE_180 | T::ROTATE_270
                    )
                {
                    turn
                } else {
                    return Err(Error::Transform(turn));
                }
            }
            None => T::IDENTITY,
        };
        let rotation = crate::rotation::Rotation::from_transform(pre_transform)
            .ok_or(Error::Transform(pre_transform))?;
        if self.extent.get().is_some_and(|extent| extent != size) {
            return Err(Error::Extent(size));
        }
        for point in [
            Point::Support,
            Point::Formats,
            Point::Modes,
            Point::Capabilities,
        ] {
            self.call(cx, point)?;
        }
        Ok(Configuration {
            rotation,
            chain_size: rotation.chain_size(size),
            pre_transform,
        })
    }
    pub fn chain(
        self: &Rc<Self>,
        cx: &Rc<Context>,
        config: &Configuration,
        old: Option<&Chain>,
    ) -> Result<(Chain, Vec<vk::Image>), R> {
        if let Some(old) = old {
            cx.ledger.borrow_mut().retired.insert(old.id.as_raw());
        }
        self.call(cx, Point::CreateChain)?;
        cx.call(Point::Images)?;
        let id: vk::SwapchainKHR = cx.handle();
        cx.ledger.borrow_mut().chains.insert(id.as_raw(), self.id);
        Ok((
            Chain {
                id,
                cx: cx.clone(),
                next_image: Cell::new(0),
                pre_transform: config.pre_transform,
                surface: self.clone(),
            },
            vec![cx.handle(), cx.handle(), cx.handle()],
        ))
    }
}

pub struct Chain {
    surface: Rc<NativeSurface>,
    next_image: Cell<u32>,
    pub pre_transform: vk::SurfaceTransformFlagsKHR,
    id: vk::SwapchainKHR,
    cx: Rc<Context>,
}
impl Chain {
    pub fn acquire(
        &self,
        _: &mut Owned<vk::Semaphore>,
        _: &mut Owned<vk::Fence>,
    ) -> Result<(u32, bool), R> {
        let suboptimal = match self.surface.call(&self.cx, Point::Acquire) {
            Err(R::SUBOPTIMAL_KHR) => true,
            r => {
                r?;
                false
            }
        };
        let index = self
            .cx
            .ledger
            .borrow_mut()
            .next_image
            .take()
            .unwrap_or(self.next_image.get());
        self.next_image.set((index + 1) % 3);
        assert!(index < 3);
        assert!(
            self.cx
                .ledger
                .borrow_mut()
                .acquired
                .insert((self.id.as_raw(), index))
        );
        Ok((index, suboptimal))
    }
    pub fn present(
        &self,
        index: u32,
        sem: vk::Semaphore,
        fence: Option<vk::Fence>,
        present_id: Option<u32>,
    ) -> Result<bool, R> {
        let result = self.surface.call(&self.cx, Point::Present);
        let mut l = self.cx.ledger.borrow_mut();
        let enqueued = matches!(
            result,
            Ok(())
                | Err(R::SUBOPTIMAL_KHR
                    | R::ERROR_OUT_OF_DATE_KHR
                    | R::ERROR_SURFACE_LOST_KHR
                    | R::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT
                    | surface_boundary::TIMING_QUEUE_FULL)
        );
        if !enqueued
            && !matches!(
                result,
                Err(R::ERROR_OUT_OF_HOST_MEMORY
                    | R::ERROR_OUT_OF_DEVICE_MEMORY
                    | R::ERROR_DEVICE_LOST)
            )
            && let Some(fence) = fence
        {
            l.uncertain.insert(fence);
        }
        if enqueued {
            assert!(l.acquired.remove(&(self.id.as_raw(), index)));
            l.serial += 1;
            let serial = l.serial;
            l.last_present.insert(self.id.as_raw(), serial);
            assert!(
                l.presents
                    .values()
                    .all(|p| p.semaphore != sem || p.signalled)
            );
            assert!(
                l.presents
                    .insert(
                        fence.unwrap(),
                        QueuedPresent {
                            chain: self.id.as_raw(),
                            image: index,
                            semaphore: sem,
                            serial,
                            signalled: false,
                        }
                    )
                    .is_none(),
                "rearmed a fence without reset"
            );
            if let Some(pid) = present_id
                && result.is_ok()
            {
                let chain = self.id.as_raw();
                l.submitted_timings.push((chain, pid));
            }
        }
        match result {
            Err(R::SUBOPTIMAL_KHR) => Ok(true),
            r => {
                let current = self
                    .surface
                    .turned
                    .get()
                    .unwrap_or(vk::SurfaceTransformFlagsKHR::IDENTITY);
                r.map(|()| self.pre_transform != current)
            }
        }
    }
    pub fn past_timings(&self) -> Result<Vec<crate::timings::PastTiming>, R> {
        self.surface.call(&self.cx, Point::Completed)?;
        Ok(self
            .cx
            .ledger
            .borrow_mut()
            .past_timings
            .remove(&self.id.as_raw())
            .unwrap_or_default())
    }
    pub fn destroy(self, rule: present::Release) {
        let mut l = self.cx.ledger.borrow_mut();
        let id = self.id.as_raw();
        if rule == present::Release::Loss {
            assert!(self.cx.native_loss.get())
        } else {
            assert!(
                l.presents.values().all(|p| p.chain != id || p.signalled),
                "destroyed before native completion"
            );
        }
        l.last_present.remove(&id);
        l.retired.remove(&id);
        assert!(l.chains.remove(&id).is_some());
        l.acquired.retain(|(chain, _)| *chain != id);
        l.presents.retain(|_, p| p.chain != id);
    }
    pub fn handle(&self) -> vk::SwapchainKHR {
        self.id
    }
    pub fn raw_id(&self) -> u64 {
        self.id.as_raw()
    }
    #[cfg(feature = "surface-tests")]
    pub fn finish_front(&self, _: Instant) -> Result<(), R> {
        Ok(())
    }
}

#[test]
fn idle_alone_cannot_release_a_chain_with_a_given_fence() {
    let cx = Context::new(Default::default());
    let surface = cx.headless().unwrap();
    let config = Configuration {
        rotation: crate::rotation::Rotation::Identity,
        chain_size: Size {
            width: 3,
            height: 2,
        },
        pre_transform: vk::SurfaceTransformFlagsKHR::IDENTITY,
    };
    let (chain, _) = surface.chain(&cx, &config, None).unwrap();
    let mut acquire = cx.binary().unwrap();
    let mut acquired = cx.fence().unwrap();
    let ready = cx.binary().unwrap();
    let finished = cx.fence().unwrap();
    let (image, _) = chain.acquire(&mut acquire, &mut acquired).unwrap();
    chain
        .present(image, ready.raw, Some(finished.raw), None)
        .unwrap();
    cx.idle_until(Instant::now() + present::BOUND).unwrap();
    let premature = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        chain.destroy(present::Release::Closure)
    }));
    cx.wait_wsi(finished.raw).unwrap();
    assert!(premature.is_err(), "a given fence was never waited");
}
