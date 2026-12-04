//! Read the executor's ownership after each scheduler step.
use super::*;

pub(crate) struct Account {
    pub chain: vk::SwapchainKHR,
    pub finished: Vec<vk::Semaphore>,
    pub slots: Vec<(vk::Semaphore, u64)>,
    pub pending: Option<(vk::Semaphore, u32)>,
    pub last: u64,
    pub acquire_fence: bool,
    pub rebuild: bool,
    pub lost: bool,
    pub readable: bool,
    pub rotation: crate::rotation::Rotation,
    pub chain_extent: Size,
    pub awaiting_timings: usize,
}

impl Surface {
    pub(crate) fn account(&self) -> Option<Account> {
        let c = self.chain.as_ref()?;
        Some(Account {
            chain: c.chain.handle(),
            finished: c.images.iter().map(|i| i.finished.raw).collect(),
            slots: c.slots.iter().map(|s| (s.semaphore.raw, s.last)).collect(),
            pending: c.pending.map(|(s, i)| (c.slots[s].semaphore.raw, i)),
            last: c.last,
            acquire_fence: c.slots.iter().any(|s| s.acquired),
            rebuild: self.needs_rebuild(),
            lost: self.status == SurfaceStatus::Lost,
            readable: c.readable,
            rotation: self.chain_rotation().unwrap_or_default(),
            chain_extent: self.chain_extent().unwrap_or(self.size),
            awaiting_timings: self.awaiting_timings(),
        })
    }

    pub(crate) fn forget_credit(&mut self) {
        if let Some(chain) = &mut self.chain
            && let Some((slot, _)) = chain.pending.take()
        {
            chain.slots[slot].last = u64::MAX;
        }
    }
}

impl Surface {
    pub(crate) fn status_flags(&self) -> (bool, bool) {
        (
            self.status == SurfaceStatus::Rebuild,
            self.status == SurfaceStatus::Lost,
        )
    }
}

impl Surface {
    pub(crate) fn handles(&self) -> [Option<vk::SwapchainKHR>; 2] {
        [self.chain.as_ref(), self.retired.as_ref()].map(|c| c.map(|c| c.chain.handle()))
    }
    pub(crate) fn fence_masks(&self) -> [Option<u64>; 2] {
        [self.chain.as_ref(), self.retired.as_ref()].map(|chain| {
            chain.map(|c| {
                c.images.iter().enumerate().fold(0, |bits, (image, state)| {
                    bits | (u64::from(state.fence_pending) << image)
                })
            })
        })
    }
}
