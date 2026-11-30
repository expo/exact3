//! One host call and one result returned at an enabled native phase. A successful
//! enumeration also branches on the driver's request to repeat the value query.
use super::*;
use Point::*;

const WAIT: &[R] = &[
    R::TIMEOUT,
    R::ERROR_DEVICE_LOST,
    R::ERROR_OUT_OF_HOST_MEMORY,
    R::ERROR_OUT_OF_DEVICE_MEMORY,
];
const DEVICE: &[R] = &[
    R::ERROR_DEVICE_LOST,
    R::ERROR_OUT_OF_HOST_MEMORY,
    R::ERROR_OUT_OF_DEVICE_MEMORY,
];
const SURFACE: &[R] = &[R::ERROR_SURFACE_LOST_KHR, R::ERROR_DEVICE_LOST];
const WSI: &[R] = &[
    R::SUBOPTIMAL_KHR,
    R::ERROR_OUT_OF_DATE_KHR,
    R::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT,
];

struct Choices(Vec<Event>);

impl Choices {
    fn add(&mut self, event: Event, point: Point, occurrence: usize, results: &[R]) {
        self.0.extend(results.iter().map(|r| Event {
            deal: Some((point, *r)),
            occurrence,
            ..event
        }));
    }

    fn creation(&mut self, event: Event, state: &State, chain: usize) {
        for p in [Support, Capabilities, CreateChain] {
            self.add(event, p, chain, MEMORY);
            self.add(event, p, chain, SURFACE);
        }
        self.add(
            event,
            CreateChain,
            chain,
            &[
                R::ERROR_NATIVE_WINDOW_IN_USE_KHR,
                R::ERROR_INITIALIZATION_FAILED,
                R::ERROR_COMPRESSION_EXHAUSTED_EXT,
            ],
        );
        // Both the count and the value call can fail. Only a short value array
        // reports INCOMPLETE. All earlier chains succeeded without a retry.
        for p in [Formats, Modes, Images] {
            for nth in 2 * chain..2 * chain + 2 {
                self.add(event, p, nth, MEMORY);
                if p != Images {
                    self.add(event, p, nth, SURFACE);
                }
            }
            self.add(event, p, 2 * chain + 1, &[R::INCOMPLETE]);
        }
        for (p, count) in [
            (Binary, state.images + 3),
            (Fence, if state.fenced { state.images + 3 } else { 3 }),
        ] {
            for nth in count * chain..count * (chain + 1) {
                self.add(event, p, nth, DEVICE);
            }
        }
    }

    fn closure(&mut self, fenced: bool, event: Event, chains: impl Iterator<Item = Chain>) {
        let mut idle = false;
        let mut acquire = 0;
        let mut present = 0;
        for c in chains {
            idle |= c.used || c.queued;
            if c.acquire_fence {
                self.add(event, WaitAcquire, acquire, WAIT);
                acquire += 1;
            }
            let mut fences = if fenced { c.fences } else { 0 };
            while fences != 0 {
                let image = fences.trailing_zeros();
                self.add(event, WaitPresent, present, WAIT);
                present += 1;
                if Some(image) == c.unarmed {
                    break;
                }
                fences &= fences - 1;
            }
            if c.unarmed.is_some() {
                break;
            }
        }
        if idle {
            self.add(event, Idle, 0, WAIT);
        }
    }
}

impl State {
    pub fn events(self) -> Vec<Event> {
        let mut choices = Choices(vec![]);
        if self.dropped {
            return choices.0;
        }
        for (window, surface) in self.windows.into_iter().enumerate() {
            for call in [
                Call::Attach,
                Call::Present,
                Call::Resize,
                Call::Detach,
                Call::Frame,
                Call::Recover,
                Call::Drop,
            ] {
                if window != 0 && matches!(call, Call::Frame | Call::Recover | Call::Drop) {
                    continue;
                }
                let event = Event {
                    call,
                    window,
                    first: None,
                    deal: None,
                    occurrence: 0,
                };
                choices.0.push(event);
                let recover = call == Call::Recover && self.loss.is_some();
                if recover || call == Call::Drop {
                    if self.loss != Some(R::ERROR_DEVICE_LOST) {
                        choices.closure(
                            self.fenced,
                            event,
                            self.windows
                                .iter()
                                .flatten()
                                .flat_map(|s| s.retired.into_iter().chain(s.current)),
                        );
                    }
                    if self.busy
                        && self.loss != Some(R::ERROR_DEVICE_LOST)
                        && !self
                            .windows
                            .iter()
                            .flatten()
                            .flat_map(|s| s.current.iter().chain(&s.retired))
                            .any(|c| c.used)
                    {
                        choices.add(event, Idle, 0, WAIT);
                    }
                    if recover && !self.unarmed() {
                        choices.add(
                            event,
                            Reopen,
                            0,
                            &[
                                R::ERROR_OUT_OF_HOST_MEMORY,
                                R::ERROR_OUT_OF_DEVICE_MEMORY,
                                R::ERROR_INITIALIZATION_FAILED,
                                R::ERROR_DEVICE_LOST,
                                R::ERROR_FEATURE_NOT_PRESENT,
                                R::ERROR_EXTENSION_NOT_PRESENT,
                                R::ERROR_TOO_MANY_OBJECTS,
                            ],
                        );
                        for n in 0..self
                            .windows
                            .iter()
                            .flatten()
                            .filter(|s| s.status != Status::SurfaceLost)
                            .count()
                        {
                            choices.creation(event, &self, n);
                        }
                    }
                    if recover {
                        for (window, s) in self.windows.iter().enumerate() {
                            if s.is_some_and(|s| s.status != Status::SurfaceLost) {
                                choices.0.push(Event {
                                    call: Call::RecoverResized,
                                    window,
                                    ..event
                                });
                            }
                        }
                    }
                    continue;
                }
                if self.loss.is_some() {
                    continue;
                }
                if call == Call::Attach && surface.is_none() {
                    choices.add(event, Headless, 0, MEMORY);
                    choices.creation(event, &self, 0);
                }
                if call == Call::Detach {
                    choices.closure(
                        self.fenced,
                        event,
                        surface
                            .into_iter()
                            .flat_map(|s| s.retired.into_iter().chain(s.current)),
                    );
                }
                let usable = surface.filter(|s| s.status != Status::SurfaceLost);
                let replace = usable.is_some_and(|s| {
                    call == Call::Resize || call == Call::Present && s.status == Status::Recreate
                });
                if replace {
                    choices.closure(self.fenced, event, usable.unwrap().retired.into_iter());
                    choices.creation(event, &self, 0);
                }
                let show = call == Call::Present && usable.is_some();
                if show {
                    let c = if replace {
                        Chain::default()
                    } else {
                        usable.unwrap().current.unwrap()
                    };
                    if !c.holding_image {
                        if c.acquire_fence {
                            choices.add(event, WaitAcquire, 0, WAIT);
                            choices.add(event, ResetWsi, 0, DEVICE);
                        }
                        choices.add(event, Acquire, 0, MEMORY);
                        choices.add(event, Acquire, 0, SURFACE);
                        choices.add(event, Acquire, 0, WSI);
                        choices.add(event, Acquire, 0, &[R::NOT_READY, R::TIMEOUT]);
                    }
                    if self.fenced && c.fences & (1 << self.image(c)) != 0 {
                        choices.add(event, WaitPresent, 0, WAIT);
                        choices.add(
                            event,
                            ResetWsi,
                            usize::from(c.acquire_fence && !c.holding_image),
                            DEVICE,
                        );
                    }
                    choices.add(event, Present, 0, MEMORY);
                    choices.add(event, Present, 0, SURFACE);
                    choices.add(event, Present, 0, WSI);
                    choices.add(
                        event,
                        Present,
                        0,
                        &[
                            super::super::surface_boundary::TIMING_QUEUE_FULL,
                            R::ERROR_UNKNOWN,
                        ],
                    );
                }
                if self.busy && (call == Call::Frame || call == Call::Present && surface.is_some())
                {
                    choices.add(event, Wait, 0, WAIT);
                    if !show && call == Call::Present {
                        choices.add(event, Completed, 0, DEVICE);
                    }
                }
                if call == Call::Frame || show {
                    for p in [AllocateCommand, Begin, End, ResetFence, Submit, Completed] {
                        choices.add(event, p, 0, DEVICE);
                    }
                }
            }
        }
        choices.0
    }
}

impl State {
    /// A second non-default native return costs a second step, just like the
    /// start of a second host call. Include it whenever the first return continues.
    pub fn continuations(self, event: Event) -> Vec<Event> {
        let Some((point, status)) = event.deal else {
            return vec![];
        };
        let query = |p| match p {
            Formats => 1,
            Modes => 2,
            Capabilities => 3,
            CreateChain => 4,
            Images => 5,
            Binary | Fence => 6,
            _ => 0,
        };
        let acquire = point == Acquire && status == R::SUBOPTIMAL_KHR;
        let present =
            point == Present && !matches!(status, R::ERROR_DEVICE_LOST | R::ERROR_UNKNOWN);
        let retry = event.call == Call::Drop && MEMORY.contains(&status);
        if !(acquire || present || retry || status == R::INCOMPLETE) {
            return vec![];
        }
        let before = self.windows[event.window].and_then(|s| s.current);
        self.events()
            .into_iter()
            .filter_map(|mut next| {
                if next.call != event.call || next.window != event.window {
                    return None;
                }
                let (p, _) = next.deal?;
                let continues = if retry {
                    true
                } else if present {
                    p == Completed
                } else if acquire {
                    match p {
                        ResetWsi
                            if before.is_some_and(|c| {
                                self.fenced
                                    && c.fences & (1 << self.image(c)) != 0
                                    && next.occurrence == usize::from(c.acquire_fence)
                            }) =>
                        {
                            next.occurrence = 0;
                            true
                        }
                        WaitPresent | AllocateCommand | Begin | End | ResetFence | Submit
                        | Present | Completed => true,
                        _ => false,
                    }
                } else {
                    query(p) >= query(point)
                };
                next.first = Some((point, event.occurrence, status));
                continues.then_some(next)
            })
            .collect()
    }
}
