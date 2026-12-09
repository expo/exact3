//! Swapchain image acquisition, presentation, and display-timing queries.
use super::super::*;
use super::*;
#[cfg(all(test, feature = "surface-tests"))]
use crate::surface_boundary::Event;
#[cfg(any(target_os = "android", feature = "frame-pacing", test))]
use std::num::NonZeroU32;
#[cfg(all(test, feature = "surface-tests"))]
use vk::Handle;

impl Chain {
    #[cfg(all(test, feature = "surface-tests"))]
    pub(super) fn profile(&self) -> crate::surface_boundary::Profile {
        use crate::surface_boundary::Profile;
        self.cx
            .trace
            .borrow()
            .boundary
            .as_ref()
            .filter(|b| !b.strict)
            .map_or(Profile::Immediate, |b| b.profile)
    }

    fn status(&self, point: Point) -> Result<()> {
        let result = self.cx.inject(point);
        #[cfg(all(test, feature = "surface-tests"))]
        let result = {
            use crate::surface_boundary::Profile;
            let profile = self.profile();
            let ended = profile == Profile::Android && self._surface.lost.get();
            let result = if ended {
                Err(vk::Result::ERROR_SURFACE_LOST_KHR)
            } else {
                result
            };
            let mut result = self.model.borrow_mut().answer(profile, result);
            let mut shown = profile == Profile::Persistent && self.model.borrow().persists();
            if profile == Profile::Android
                && point == Point::Present
                && result.is_ok()
                && self.cx.boundary(|b| b.transform()) != Some(self.pre_transform)
            {
                result = Err(vk::Result::SUBOPTIMAL_KHR);
                shown = true;
            }
            if point == Point::Acquire && result.is_ok() {
                if profile == Profile::Suboptimal {
                    result = Err(vk::Result::SUBOPTIMAL_KHR);
                    shown = true;
                } else if profile == Profile::UnchangedExtent {
                    let mut trace = self.cx.trace.borrow_mut();
                    let b = trace.boundary.as_mut().unwrap();
                    if b.invalidated == Some(self.raw) {
                        b.invalidated = None;
                        shown = true;
                        result = self
                            .model
                            .borrow_mut()
                            .answer(profile, Err(vk::Result::ERROR_OUT_OF_DATE_KHR));
                    }
                }
            }
            if result == Err(vk::Result::ERROR_SURFACE_LOST_KHR) {
                self._surface.lost.set(true);
            }
            if shown {
                self.cx.boundary(|b| b.shown += 1);
            }
            result
        };
        result
    }

    #[cfg(all(test, feature = "surface-tests"))]
    pub fn handle(&self) -> vk::SwapchainKHR {
        self.raw
    }

    /// Destroys the swapchain under the release rule its owner applied.
    pub fn destroy(self, _rule: crate::present::Release) {
        #[cfg(all(test, feature = "surface-tests"))]
        self.rule.set(Some(_rule));
    }

    pub fn acquire(
        &self,
        semaphore: &mut Owned<vk::Semaphore>,
        fence: &mut Owned<vk::Fence>,
    ) -> Result<(u32, bool)> {
        #[cfg(all(test, feature = "surface-tests"))]
        let cx = &self.cx;
        let suboptimal = match self.status(Point::Acquire) {
            Err(vk::Result::SUBOPTIMAL_KHR) => true,
            result => {
                result?;
                false
            }
        };
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(error) = cx.boundary(|b| b.acquire_result.take()).flatten() {
            return Err(error);
        }
        let timeout = crate::present::BOUND.as_nanos() as u64;
        #[cfg(all(test, feature = "surface-tests"))]
        if cx.boundary(|b| b.starved_for(timeout)) == Some(true) {
            return Err(vk::Result::TIMEOUT);
        }
        let result = self.next_image(timeout, semaphore, fence);
        #[cfg(all(test, feature = "surface-tests"))]
        cx.boundary(|b| match result {
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => b.native_out_of_date += 1,
            Ok((index, status)) => {
                b.native_suboptimal += status as usize;
                b.events
                    .push(Event::Acquire(self.raw, index, semaphore.raw));
                b.events
                    .push(Event::AcquireFence(self.raw, index, fence.raw));
            }
            Err(_) => {}
        });
        let (index, status) = result?;
        Ok((index, self.answered(status || suboptimal)))
    }

    /// Notes for the surface a suboptimal answer to a chain that left its turn to the
    /// presentation engine: the next chain there would be the same and answered the same.
    fn answered(&self, suboptimal: bool) -> bool {
        if suboptimal && self.turned.is_some() {
            self._surface.suboptimal.set(self.turned);
        }
        suboptimal
    }

    pub fn present<M: crate::Mode>(
        &self,
        index: u32,
        finished: vk::Semaphore,
        fence: Option<vk::Fence>,
        #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
        presentation_stamp: Option<(NonZeroU32, bool)>,
    ) -> Result<bool> {
        #[cfg(all(test, feature = "surface-tests"))]
        let cx = &self.cx;
        let scripted = self.status(Point::Present);
        let given = fence.filter(|_| self.cx.wsi().present_fences);
        // A dealt rejection runs the native present only when its queue operations
        // are known to be enqueued. An unclassified answer exercises no enqueue.
        let unqueued = !matches!(
            scripted,
            Ok(())
                | Err(vk::Result::SUBOPTIMAL_KHR
                    | vk::Result::ERROR_OUT_OF_DATE_KHR
                    | vk::Result::ERROR_SURFACE_LOST_KHR
                    | vk::Result::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT)
        ) && scripted != Err(vk::Result::from_raw(-1_000_208_000));
        let native = if unqueued {
            scripted.map(|_| false)
        } else {
            self.queue_present::<M>(
                index,
                finished,
                given,
                #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
                presentation_stamp,
            )
        };
        let result = native.and_then(|suboptimal| match scripted {
            Ok(()) => Ok(self.answered(suboptimal)),
            Err(vk::Result::SUBOPTIMAL_KHR) => Ok(self.answered(true)),
            Err(error) => Err(error),
        });
        #[cfg(all(test, feature = "surface-tests"))]
        if result.is_ok()
            && let Some(front) = self.front.borrow_mut().as_mut()
        {
            front.displayed = Some(index);
        }
        #[cfg(all(test, feature = "surface-tests"))]
        cx.boundary(|b| {
            if !unqueued
                && !matches!(
                    native,
                    Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY
                        | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)
                )
            {
                b.events
                    .push(Event::DriverPresent(self.raw, finished, given));
            }
            b.native_suboptimal += usize::from(native == Ok(true));
            b.native_out_of_date += usize::from(native == Err(vk::Result::ERROR_OUT_OF_DATE_KHR));
            b.events
                .push(Event::Present(self.raw, index, finished, result));
            if let Some(fence) = fence {
                b.present_fence(
                    self.raw,
                    index,
                    fence,
                    given.is_some() && !unqueued,
                    &result,
                );
            }
        });
        result
    }

    fn queue_present<M: crate::Mode>(
        &self,
        index: u32,
        finished: vk::Semaphore,
        fence: Option<vk::Fence>,
        #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
        presentation_stamp: Option<(NonZeroU32, bool)>,
    ) -> Result<bool> {
        let cx = &self.cx;
        let mut info = vk::PresentInfoKHR::default()
            .wait_semaphores(std::slice::from_ref(&finished))
            .swapchains(std::slice::from_ref(&self.raw))
            .image_indices(std::slice::from_ref(&index));
        let mut fenced = vk::SwapchainPresentFenceInfoEXT::default().fences(fence.as_slice());
        if fence.is_some() {
            info = info.push_next(&mut fenced);
        }

        #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
        let (stamp, mut times);
        #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
        if M::PACED
            && let Some((id, native_timing)) = presentation_stamp
        {
            stamp = [vk::PresentTimeGOOGLE::default()
                .present_id(id.get())
                .desired_present_time(0)];
            times = vk::PresentTimesInfoGOOGLE::default().times(&stamp);
            #[cfg(all(test, feature = "surface-tests"))]
            let native_info = info;
            let include_times = native_timing;
            #[cfg(all(test, feature = "surface-tests"))]
            let include_times = cx
                .boundary(|b| b.timing.as_ref().map(|t| !t.omit_times))
                .flatten()
                .unwrap_or(include_times);
            if include_times {
                info = info.push_next(&mut times);
            }
            #[cfg(all(test, feature = "surface-tests"))]
            {
                cx.boundary(|b| {
                    if let Some(timing) = &mut b.timing
                        && let Some(stamp) = present_time(&info)
                    {
                        timing.tag(self.raw, stamp);
                    }
                });
                // A driver without this extension receives only the nodes it supports.
                if !native_timing {
                    info = native_info;
                }
            }
        }
        native!(cx, Present);
        // SAFETY: The image is acquired in PRESENT_SRC. The queue signalled each binary wait after rendering.
        unsafe { cx.wsi().chain.queue_present(cx.queue, &info) }
    }

    #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
    pub fn past_timing(
        &self,
        output: &mut [vk::PastPresentationTimingGOOGLE; crate::timing::MAX_TIMING_INFOS],
        timing: Option<&ash::google::display_timing::Device>,
    ) -> Result<usize> {
        let mut query = |call: vk::PFN_vkGetPastPresentationTimingGOOGLE, device, _extra_query| {
            let invoke = |records: &mut [vk::PastPresentationTimingGOOGLE]| {
                let mut count = records.len() as u32;
                // SAFETY: The selected function accepts this device and chain.
                // The count gives the capacity of the writable output.
                let result = unsafe { call(device, self.raw, &mut count, records.as_mut_ptr()) };
                match result {
                    vk::Result::SUCCESS | vk::Result::INCOMPLETE => Ok(count as usize),
                    error => Err(error),
                }
            };
            let result = invoke(output);
            #[cfg(all(test, feature = "surface-tests"))]
            if _extra_query {
                let mut duplicate =
                    [vk::PastPresentationTimingGOOGLE::default(); crate::timing::MAX_TIMING_INFOS];
                invoke(&mut duplicate).unwrap();
            }
            result
        };
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(result) = self
            .cx
            .boundary(|b| {
                b.timing.as_mut().map(|timing| {
                    let extra = std::mem::take(&mut timing.extra_query);
                    // Only the test function interprets this handle. It can access
                    // the script for the duration of this synchronous call.
                    let device =
                        vk::Device::from_raw(std::ptr::from_mut(timing).expose_provenance() as u64);
                    query(scripted_past_timing, device, extra)
                })
            })
            .flatten()
        {
            return result;
        }
        let timing = timing.expect("display timing enabled");
        query(
            timing.fp().get_past_presentation_timing_google,
            timing.device(),
            false,
        )
    }

    fn next_image(
        &self,
        timeout: u64,
        semaphore: &mut Owned<vk::Semaphore>,
        fence: &mut Owned<vk::Fence>,
    ) -> Result<(u32, bool)> {
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(front) = self.front.borrow_mut().as_mut() {
            return front.acquire(self, timeout, semaphore, fence);
        }
        self.driver_acquire(timeout, semaphore.raw, fence.raw)
    }

    pub(super) fn driver_acquire(
        &self,
        timeout: u64,
        semaphore: vk::Semaphore,
        fence: vk::Fence,
    ) -> Result<(u32, bool)> {
        native!(self.cx, Acquire);
        // SAFETY: Only a current, non-retired swapchain is acquired. Its acquire semaphore and fence are idle and unsignalled.
        unsafe {
            self.cx
                .wsi()
                .chain
                .acquire_next_image(self.raw, timeout, semaphore, fence)
        }
    }
}

#[cfg(all(test, feature = "surface-tests"))]
unsafe extern "system" fn scripted_past_timing(
    device: vk::Device,
    chain: vk::SwapchainKHR,
    count: *mut u32,
    records: *mut vk::PastPresentationTimingGOOGLE,
) -> vk::Result {
    // SAFETY: The caller lends a script in the test handle and provides two
    // writable outputs. The on-entry count gives the records' capacity.
    unsafe {
        let timing = &mut *std::ptr::with_exposed_provenance_mut::<
            crate::surface_boundary::TimingScript,
        >(device.as_raw() as usize);
        let count = &mut *count;
        let records = std::slice::from_raw_parts_mut(records, *count as usize);
        *count = timing.read(chain, count, records) as u32;
    }
    vk::Result::SUCCESS
}

#[cfg(all(test, feature = "surface-tests"))]
fn present_time(info: &vk::PresentInfoKHR<'_>) -> Option<vk::PresentTimeGOOGLE> {
    let mut next = info.p_next.cast::<vk::BaseInStructure<'_>>();
    // SAFETY: ash built this chain from live nodes with matching structure types.
    // The timing node borrows its stamp array until the present call returns.
    unsafe {
        while let Some(node) = next.as_ref() {
            if node.s_type == vk::StructureType::PRESENT_TIMES_INFO_GOOGLE {
                let timing = &*next.cast::<vk::PresentTimesInfoGOOGLE<'_>>();
                assert_eq!(timing.swapchain_count, info.swapchain_count);
                assert_eq!(timing.swapchain_count, 1);
                return Some(*timing.p_times);
            }
            next = node.p_next;
        }
    }
    None
}
