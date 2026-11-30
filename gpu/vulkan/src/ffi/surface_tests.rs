//! Core WSI boundary with a compositor that keeps the last displayed image.
use super::*;

pub(super) struct FrontImage {
    pub displayed: Option<u32>,
    saved: Option<(u32, bool)>,
    semaphore: Owned<vk::Semaphore>,
    fence: Owned<vk::Fence>,
}

impl FrontImage {
    pub fn new(cx: &Rc<Context>) -> Result<Self> {
        Ok(Self {
            displayed: None,
            saved: None,
            semaphore: cx.native_binary()?,
            fence: cx.native_fence()?,
        })
    }

    pub fn acquire(
        &mut self,
        chain: &Chain,
        timeout: u64,
        semaphore: &mut Owned<vk::Semaphore>,
        fence: &mut Owned<vk::Fence>,
    ) -> Result<(u32, bool)> {
        let cx = &chain.cx;
        let until = std::time::Instant::now() + std::time::Duration::from_nanos(timeout);
        if let Some(displayed) = self.displayed {
            if self.saved.is_none() {
                let acquired = chain.driver_acquire(timeout, self.semaphore.raw, self.fence.raw)?;
                self.saved = Some(acquired);
                cx.boundary(|b| {
                    b.events
                        .push(Event::PrivateAcquire(chain.raw, self.fence.raw))
                });
            }
            // Establish this acquisition before a second physical acquire can overtake
            // it. Keep the saved pair together if the wait fails.
            cx.wait_wsi_for(self.fence.raw, crate::present::left(until)?)?;
            if let Some((index, status)) = self.saved
                && index != displayed
            {
                // Give the caller the actual acquire fence and semaphore. Its idle pair
                // becomes the spare for the next acquisition.
                cx.boundary(|b| {
                    b.shown += 1;
                    b.events
                        .push(Event::Exchange(semaphore.raw, self.semaphore.raw))
                });
                std::mem::swap(semaphore, &mut self.semaphore);
                std::mem::swap(fence, &mut self.fence);
                self.saved = None;
                return Ok((index, status));
            }
        }
        // The displayed image, if any, is already physically acquired into saved.
        chain.driver_acquire(crate::present::left(until)?, semaphore.raw, fence.raw)
    }
}

impl Chain {
    pub(crate) fn finish_front(&self, until: std::time::Instant) -> Result<()> {
        if let Some(front) = self.front.borrow().as_ref()
            && front.saved.is_some()
        {
            self.cx
                .wait_wsi_for(front.fence.raw, crate::present::left(until)?)?;
        }
        Ok(())
    }
}

/// A native window can have only one live surface on this window system. An alias is
/// another owner allocation of the same native window.
#[derive(Default)]
pub(crate) struct Window(Rc<std::cell::RefCell<std::rc::Weak<NativeSurface>>>);

impl Window {
    pub fn alias(&self) -> Rc<Self> {
        Rc::new(Self(self.0.clone()))
    }

    pub fn in_use(&self) -> bool {
        self.0.borrow().upgrade().is_some()
    }

    pub fn attach(
        self: &Rc<Self>,
        d: &mut crate::VulkanDevice,
        id: SurfaceId,
        size: Size,
    ) -> std::result::Result<(), String> {
        // SAFETY: The owner outlives the fresh headless surface created on the supplied instance.
        unsafe {
            d.attach_native_surface(
                id,
                size,
                Format::Bgra8Unorm,
                self.clone(),
                |entry, instance, window| {
                    if window.0.borrow().upgrade().is_some() {
                        return Err(vk::Result::ERROR_NATIVE_WINDOW_IN_USE_KHR);
                    }
                    ext::headless_surface::Instance::new(entry, instance)
                        .create_headless_surface(&vk::HeadlessSurfaceCreateInfoEXT::default(), None)
                },
            )
        }?;
        *self.0.borrow_mut() = Rc::downgrade(&d.surfaces[&id.0].native);
        Ok(())
    }
}
