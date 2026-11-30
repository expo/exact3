//! Two windows share one generation. A transition is one host call with its native answer.
use crate::ffi::Point;
use ash::vk::Result as R;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Ready,
    Recreate,
    SurfaceLost,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Chain {
    pub revision: u32,
    pub used: bool,
    pub acquire_fence: bool,
    pub holding_image: bool,
    pub acquisitions: usize,
    /// One bit for each image of the test chain whose fence still needs collection.
    pub fences: u64,
    /// The test driver enqueued nothing for an unclassified result.
    pub unarmed: Option<u32>,
    /// The chain has presented at least once.
    pub queued: bool,
    /// A queue idle has covered the queued present. The host must still collect its fence.
    pub idle: bool,
}

impl Chain {
    fn rendered(&mut self, queued: bool, held: bool, fence: u64) {
        self.used = true;
        self.acquire_fence = true;
        self.holding_image = held;
        self.fences |= fence;
        if queued {
            self.queued = true;
            self.idle = false;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Surface {
    pub current: Option<Chain>,
    pub retired: Option<Chain>,
    pub status: Status,
    pub resized: bool,
    pub extent_mismatch: bool,
}

impl Surface {
    pub fn chains(self) -> [Option<Chain>; 2] {
        [self.current, self.retired]
    }
    fn fresh() -> Self {
        Self {
            current: Some(Chain::default()),
            retired: None,
            status: Status::Ready,
            resized: false,
            extent_mismatch: false,
        }
    }

    fn replace(&mut self, success: bool) {
        let revision = self
            .current
            .iter()
            .chain(&self.retired)
            .map(|c| c.revision)
            .max()
            .map_or(0, |r| r + 1);
        self.retired = self.current.take().filter(|c| c.used);
        self.current = success.then_some(Chain {
            revision,
            ..Default::default()
        });
        self.status = if success {
            Status::Ready
        } else {
            Status::Recreate
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct State {
    pub fenced: bool,
    pub images: usize,
    pub image_order: [u32; 3],
    pub generation: u32,
    /// The three rendering slots are occupied until the next frame waits for the oldest.
    pub busy: bool,
    pub loss: Option<R>,
    pub dropped: bool,
    pub abandoned: bool,
    pub idle_pending: bool,
    pub windows: [Option<Surface>; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    Attach,
    Frame,
    Present,
    Resize,
    Detach,
    Recover,
    RecoverResized,
    Drop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub call: Call,
    pub window: usize,
    pub deal: Option<(Point, R)>,
    pub first: Option<(Point, usize, R)>,
    pub occurrence: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Invalid,
    Success,
    Skip,
    Fault,
    Refuse,
    Recover,
}

pub(super) const MEMORY: &[R] = &[R::ERROR_OUT_OF_HOST_MEMORY, R::ERROR_OUT_OF_DEVICE_MEMORY];

#[path = "presentation_alphabet.rs"]
mod alphabet;

impl State {
    pub fn start() -> Self {
        Self::with_images(true, 3, [0, 1, 2])
    }

    pub fn with_images(fenced: bool, images: usize, image_order: [u32; 3]) -> Self {
        assert!(images <= u64::BITS as usize && image_order.iter().all(|i| (*i as usize) < images));
        let mut a = Surface::fresh();
        let c = a.current.as_mut().unwrap();
        c.queued = true;
        c.fences = u64::from(fenced) << image_order[0];
        c.acquisitions = 1;
        c.used = true;
        c.acquire_fence = true;
        Self {
            fenced,
            images,
            image_order,
            generation: 1,
            busy: false,
            loss: None,
            abandoned: false,
            idle_pending: false,
            dropped: false,
            windows: [Some(a), Some(Surface::fresh())],
        }
    }

    pub fn check(&self, before: State, event: Event, answer: Answer) -> Result<(), &'static str> {
        if before.loss.is_some()
            && !matches!(
                event.call,
                Call::Recover | Call::RecoverResized | Call::Drop
            )
            && (*self != before || answer != Answer::Recover)
        {
            return Err("lost generation accepted work");
        }
        if before.loss.is_none()
            && !self.dropped
            && !matches!(event.call, Call::Recover | Call::RecoverResized)
            && event
                .deal
                .is_some_and(|(_, r)| matches!(r, R::ERROR_DEVICE_LOST | R::TIMEOUT))
            && self.loss != event.deal.map(|(_, r)| r)
        {
            return Err("missed bound or native loss left the generation live");
        }
        if self.dropped && self.windows.iter().any(Option::is_some) {
            return Err("closed generation still owns windows");
        }
        for chain in self
            .windows
            .iter()
            .flatten()
            .flat_map(|s| s.current.iter().chain(&s.retired))
        {
            if (chain.holding_image || chain.acquire_fence || chain.queued) && !chain.used
                || chain.idle && !chain.queued
            {
                return Err("chain obligation has no acquisition or present");
            }
        }
        Ok(())
    }

    fn idle(&mut self) {
        for s in self.windows.iter_mut().flatten() {
            for chain in s.current.iter_mut().chain(&mut s.retired) {
                chain.idle = chain.queued;
            }
        }
    }

    pub fn image(&self, c: Chain) -> u32 {
        let turn = c.acquisitions - usize::from(c.holding_image);
        self.image_order[turn % self.image_order.len()]
    }

    pub fn unarmed(&self) -> bool {
        self.windows
            .iter()
            .flatten()
            .flat_map(|s| s.chains())
            .flatten()
            .any(|c| c.unarmed.is_some())
    }

    fn recover(&mut self, event: Event, deal: Option<(Point, R)>) -> Answer {
        use Point::*;
        if self.loss.is_none() {
            return Answer::Refuse;
        }
        if self.idle_pending {
            return Answer::Refuse;
        }
        if self.loss != Some(R::ERROR_DEVICE_LOST) && !matches!(deal, Some((Idle, _))) {
            self.idle();
        }
        if event.call == Call::RecoverResized {
            self.windows[event.window].as_mut().unwrap().extent_mismatch = true;
        }
        let rebuilds: Vec<_> = self
            .windows
            .iter()
            .enumerate()
            .filter_map(|(id, s)| s.filter(|s| s.status != Status::SurfaceLost).map(|_| id))
            .collect();
        let mut newly_lost = None;
        match deal {
            _ if self.unarmed() && !matches!(deal, Some((_, R::ERROR_DEVICE_LOST))) => {
                return Answer::Refuse;
            }
            Some((
                point @ (Support | Formats | Modes | Capabilities | CreateChain),
                R::ERROR_SURFACE_LOST_KHR,
            )) => {
                let n = if matches!(point, Formats | Modes) {
                    event.occurrence / 2
                } else {
                    event.occurrence
                };
                newly_lost = Some(rebuilds[n]);
            }
            Some((Idle | WaitAcquire | WaitPresent, r)) if r != R::ERROR_DEVICE_LOST => {
                return Answer::Refuse;
            }
            Some((
                Reopen | Support | Formats | Modes | Capabilities | CreateChain | Images | Binary
                | Fence,
                _,
            )) => {
                self.busy = false;
                for s in self.windows.iter_mut().flatten() {
                    s.current = None;
                    s.retired = None;
                }
                return Answer::Refuse;
            }
            _ => (),
        }
        self.busy = false;
        self.loss = None;
        self.generation += 1;
        for (id, s) in self.windows.iter_mut().enumerate() {
            let Some(s) = s else { continue };
            let status = if s.status == Status::SurfaceLost || newly_lost == Some(id) {
                Status::SurfaceLost
            } else if s.extent_mismatch {
                Status::Recreate
            } else {
                Status::Ready
            };
            s.status = status;
            s.retired = None;
            s.current = (status == Status::Ready).then(Chain::default);
        }
        Answer::Success
    }

    pub fn step(&mut self, mut event: Event) -> Answer {
        use Point::*;
        if let Some((p, occurrence, r)) = event.first.take() {
            // A short value array repeats its enumeration. Memory pressure in a final
            // close repeats closure, against the original deadline.
            if p == Present {
                self.step(Event {
                    deal: Some((p, r)),
                    occurrence,
                    ..event
                });
                self.loss = event.deal.map(|(_, r)| r);
                return Answer::Recover;
            }
            if p == Acquire {
                self.busy = false;
                if event.deal.is_some_and(|(p, _)| p == ResetWsi) {
                    let c = self.windows[event.window].unwrap().current.unwrap();
                    event.occurrence = usize::from(c.acquire_fence && !c.holding_image);
                }
                let answer = self.step(event);
                let s = self.windows[event.window].as_mut().unwrap();
                if s.status == Status::Ready {
                    s.status = Status::Recreate;
                }
                return answer;
            }
        }
        let deal = event.deal.filter(|(_, r)| *r != R::INCOMPLETE);
        let point = deal.map(|(p, _)| p);
        let result = deal.map(|(_, r)| r);
        let call = event.call;
        if call == Call::Drop {
            self.dropped = true;
            self.busy = false;
            self.abandoned = self.idle_pending
                || result == Some(R::TIMEOUT)
                || self.unarmed() && result != Some(R::ERROR_DEVICE_LOST);
            if self.abandoned || result == Some(R::ERROR_DEVICE_LOST) {
                self.loss = result;
            }
            self.windows = [None; 2];
            return Answer::Success;
        }
        if matches!(call, Call::Recover | Call::RecoverResized) {
            return self.recover(event, deal);
        }
        if self.loss.is_some() {
            return Answer::Recover;
        }

        let before = self.windows[event.window];
        if self.busy && (call == Call::Frame || call == Call::Present && before.is_some()) {
            if matches!(point, Some(Wait | Completed)) {
                self.loss = result;
                return Answer::Recover;
            }
            self.busy = false;
        }
        let current = before.and_then(|s| s.current);
        let replace = before.is_some_and(|s| {
            s.status != Status::SurfaceLost
                && (call == Call::Resize || call == Call::Present && s.status == Status::Recreate)
        });
        let prior = if replace {
            Chain::default()
        } else {
            current.unwrap_or_default()
        };
        let bit = 1u64 << self.image(prior);
        let reuse = self.fenced && call == Call::Present && prior.fences & bit != 0;
        let acquire_reset = current.is_some_and(|c| c.acquire_fence && !c.holding_image);
        let image_reset =
            reuse && point == Some(ResetWsi) && event.occurrence == usize::from(acquire_reset);
        let query = matches!(point, Some(Support | Formats | Modes | Capabilities));
        let closing = matches!(point, Some(Idle | WaitAcquire | WaitPresent));
        let closes = before.is_some_and(|s| {
            replace && s.retired.is_some() && !query
                || call == Call::Detach && s.chains().into_iter().flatten().any(|c| c.used)
        });
        if point != Some(Idle) && closes {
            self.idle();
        }

        let window = &mut self.windows[event.window];
        let mut answer = if deal.is_none() {
            Answer::Success
        } else {
            Answer::Refuse
        };
        match call {
            Call::Attach if window.is_some() => return Answer::Refuse,
            Call::Attach if deal.is_none() => *window = Some(Surface::fresh()),
            Call::Attach | Call::Frame => (),
            _ if window.is_none() => return Answer::Refuse,
            Call::Detach if deal.is_none() => *window = None,
            Call::Detach => (),
            Call::Resize | Call::Present => {
                let s = window.as_mut().unwrap();
                if s.status == Status::SurfaceLost {
                    return if call == Call::Present {
                        Answer::Fault
                    } else {
                        Answer::Refuse
                    };
                }
                if call == Call::Present && s.extent_mismatch && replace && deal.is_none() {
                    return Answer::Skip;
                }
                if replace && !query && !closing {
                    if call == Call::Resize {
                        s.resized = !s.resized;
                        s.extent_mismatch = false;
                    }
                    s.replace(!matches!(
                        point,
                        Some(CreateChain | Images | Binary | Fence)
                    ));
                }
                if call == Call::Present {
                    let image_failure = image_reset || reuse && point == Some(WaitPresent);
                    answer = s.present(deal, self.fenced, bit, image_failure);
                }
                match result {
                    Some(R::ERROR_OUT_OF_DATE_KHR | R::SUBOPTIMAL_KHR) => {
                        s.status = Status::Recreate
                    }
                    Some(R::ERROR_SURFACE_LOST_KHR) => s.status = Status::SurfaceLost,
                    _ => (),
                }
            }
            _ => unreachable!(),
        }
        if matches!(result, Some(R::ERROR_DEVICE_LOST | R::TIMEOUT))
            || point == Some(Completed)
            || deal == Some((Present, R::ERROR_UNKNOWN))
        {
            self.loss = result;
            return Answer::Recover;
        }
        answer
    }
}

impl Surface {
    fn present(
        &mut self,
        deal: Option<(Point, R)>,
        fenced: bool,
        bit: u64,
        image_failure: bool,
    ) -> Answer {
        use Point::*;
        let Some(c) = self.current.as_mut() else {
            return Answer::Fault;
        };
        let acquired = image_failure
            || matches!(
                deal,
                None | Some((
                    Present | Completed | AllocateCommand | Begin | End | ResetFence | Submit,
                    _
                )) | Some((Acquire, R::SUBOPTIMAL_KHR))
            );
        if acquired {
            c.acquisitions += usize::from(!c.holding_image);
            c.used = true;
            if !image_failure {
                c.fences &= !bit;
            }
        }
        let fence = if fenced { bit } else { 0 };
        match deal {
            None | Some((Acquire | Present, R::SUBOPTIMAL_KHR) | (Completed, _)) => {
                c.rendered(true, false, fence);
                return Answer::Success;
            }
            Some((Present, r)) => {
                let held = MEMORY.contains(&r);
                let uncertain = matches!(r, R::ERROR_UNKNOWN | R::ERROR_DEVICE_LOST);
                c.unarmed = (fenced && r == R::ERROR_UNKNOWN).then(|| bit.trailing_zeros());
                c.rendered(!held && !uncertain, held, if held { 0 } else { fence });
            }
            Some((AllocateCommand | Begin | End | ResetFence | Submit, _)) => {
                c.rendered(false, true, 0);
                return Answer::Refuse;
            }
            Some((Acquire, _)) => c.acquire_fence = false,
            _ if image_failure => {
                c.acquire_fence = true;
                c.holding_image = true;
            }
            _ => (),
        }
        if matches!(deal, Some((_, R::NOT_READY | R::ERROR_OUT_OF_DATE_KHR))) {
            Answer::Skip
        } else {
            Answer::Fault
        }
    }
}
