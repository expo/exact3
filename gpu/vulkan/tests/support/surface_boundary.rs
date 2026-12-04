//! Observe native calls and model window-system ownership per swapchain.
use crate::ffi::Point;
use crate::present::Release;
use ash::vk;

#[derive(Debug)]
pub(crate) enum Event {
    Completed(u64),
    Exchange(vk::Semaphore, vk::Semaphore),
    Acquire(vk::SwapchainKHR, u32, vk::Semaphore),
    Submit(u64, Vec<vk::Semaphore>, Vec<vk::Semaphore>),
    /// The physical queue took (or may have taken) the wait, before a scripted reply.
    DriverPresent(vk::SwapchainKHR, vk::Semaphore, Option<vk::Fence>),
    DestroySync(vk::ObjectType, u64),
    Present(
        vk::SwapchainKHR,
        u32,
        vk::Semaphore,
        Result<bool, vk::Result>,
    ),
    /// The new chain, its surface and the old swapchain its creation passed.
    NewChain(vk::SwapchainKHR, vk::SurfaceKHR, Option<vk::SwapchainKHR>),
    Retire(vk::SwapchainKHR),
    AcquireFence(vk::SwapchainKHR, u32, vk::Fence),
    PresentFence(vk::SwapchainKHR, u32, vk::Fence, bool),
    FenceSignalled(vk::Fence),
    PrivateAcquire(vk::SwapchainKHR, vk::Fence),
    FenceWait(vk::Fence),
    /// A wait with a bound returned a timeout.
    FenceExpired,
    QueueIdle(u64),
    TerminalLoss,
    /// The destroyed chain and the release rule its code path applied.
    Release(vk::SwapchainKHR, Option<Release>),
}

/// What the specification says a result of `vkQueuePresentKHR` did with the present's
/// queue operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Queued {
    /// Success and suboptimal are accepted. Out of date, surface lost, full-screen
    /// exclusive mode lost and a full present-timing queue are rejected by the
    /// presentation engine with the queue operations still enqueued: the semaphore wait
    /// executes, and a present fence signals when that present has finished.
    Yes,
    /// Out of host or device memory: nothing was enqueued, and every semaphore and fence
    /// is as it was.
    No,
    /// Device lost: the call could not keep that guarantee, so nothing is said to be
    /// enqueued and nothing is said to signal. An error the call does not list says no more.
    Lost,
}

/// `VK_ERROR_PRESENT_TIMING_QUEUE_FULL_EXT`, which the bindings do not name.
pub(crate) const TIMING_QUEUE_FULL: vk::Result = vk::Result::from_raw(-1_000_208_000);

pub(crate) fn queued(result: &Result<bool, vk::Result>) -> Queued {
    use vk::Result as R;
    match result {
        Ok(_)
        | Err(
            R::ERROR_OUT_OF_DATE_KHR
            | R::ERROR_SURFACE_LOST_KHR
            | R::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT
            | TIMING_QUEUE_FULL,
        ) => Queued::Yes,
        Err(R::ERROR_OUT_OF_HOST_MEMORY | R::ERROR_OUT_OF_DEVICE_MEMORY) => Queued::No,
        Err(_) => Queued::Lost,
    }
}

/// A present fence of the simulated maintenance window system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Simulated {
    Pending {
        after: usize,
        serial: u64,
        misses: u32,
    },
    Signalled,
    /// Its present was not queued, so nothing arms it.
    Unarmed,
    Uncertain,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Profile {
    Immediate,
    Persistent,
    HeldFront,
    Suboptimal,
    UnchangedExtent,
    /// Persistent errors, and a present fence per image as swapchain maintenance gives.
    Fenced,
    /// An Android window, as LLP 1187.001 cites the platform. Each behaviour is one
    /// sentence of that document, except where a line calls it the fixture's choice: that
    /// narrows the double beyond the platform and states no fact of Android. A test can
    /// still deal any result at any call.
    ///
    /// - A current transform, and an extent as the user sees it (`Boundary::turn`). B3:
    ///   "`currentTransform` changes, and `currentExtent` is the window's size as the user
    ///   now sees it."
    /// - Suboptimal from a present alone, and only while the chain's pre-transform is not
    ///   the current transform. B3: "`vkQueuePresentKHR` returns `VK_SUBOPTIMAL_KHR` while
    ///   the two differ; the platform's source returns it from no other call and for no
    ///   other cause."
    /// - No out-of-date result for a changed size: the chain goes on presenting. B3: "A
    ///   changed size alone is never `VK_ERROR_OUT_OF_DATE_KHR`: a chain that does not
    ///   match is 'scaled to the surface's dimensions during presentation'."
    /// - FIFO listed, and MAILBOX beside it where `spare_buffer` is set. B6: "The
    ///   platform's source lists FIFO for every window, MAILBOX where the window has a
    ///   buffer to spare, and never IMMEDIATE." That the list holds no third mode is the
    ///   fixture's choice.
    /// - A minimum image count of the platform layer's (`min_images`), and more images
    ///   returned than were asked for where a test arranges them (`surplus_images`).
    ///   B6: "It is the number of buffers the window's consumer keeps, plus one for FIFO
    ///   on the Android 14 branch and plus two on the main branch, and the layer may make
    ///   more images than were asked for." The double's consumer keeps one buffer, a
    ///   number the document does not give.
    /// - Inherit as the only alpha mode. Open question 9: "The platform's source lists
    ///   only `VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR`."
    /// - `R8G8B8A8_UNORM` listed. B1: "The platform's source advertises
    ///   `VK_FORMAT_R8G8B8A8_UNORM` for every window". That it is the only format listed
    ///   is the fixture's choice: a phone may list others.
    /// - An acquire that answers `VK_TIMEOUT` while `starved` is set. B6: "The platform's
    ///   source honours an acquire's timeout and answers `VK_TIMEOUT`". The fixture's
    ///   choices: the timeout is recorded and not waited out, and a chain made while the
    ///   window is starved is made, or answered as the test deals it. What the platform's
    ///   creation then answers is unread (open question 3).
    /// - The fixture's choice: surface lost from every call once the window has ended
    ///   (`NativeSurface::end`, or the first surface loss dealt). B2 cites less: "The
    ///   platform's source answers a failed dequeue or queue of a window's buffer with
    ///   `VK_ERROR_SURFACE_LOST_KHR`". What a window answers after its end is open
    ///   question 1.
    Android,
}

impl Profile {
    /// The format a test's window and its target have: an Android window lists RGBA8 alone.
    pub fn format(self) -> exact_gpu_device::Format {
        if self == Self::Android {
            exact_gpu_device::Format::Rgba8Unorm
        } else {
            exact_gpu_device::Format::Bgra8Unorm
        }
    }
}

impl Default for Profile {
    fn default() -> Self {
        match std::env::var("EXACT_VULKAN_WSI").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("immediate") => Self::Immediate,
            Ok("persistent") => Self::Persistent,
            Ok("held-front") => Self::HeldFront,
            Ok("suboptimal") => Self::Suboptimal,
            Ok("unchanged-extent") => Self::UnchangedExtent,
            Ok("fenced") => Self::Fenced,
            Ok("android") => Self::Android,
            other => panic!("unknown Vulkan WSI profile {other:?}"),
        }
    }
}

/// What a chain was asked for, and the images it returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Made {
    pub asked: u32,
    pub returned: usize,
    pub alpha: vk::CompositeAlphaFlagsKHR,
    pub mode: vk::PresentModeKHR,
    /// The pre-transform the executor declared, whatever the stand-in driver was then given.
    pub pre_transform: vk::SurfaceTransformFlagsKHR,
    /// The swapchain extent created in natural orientation.
    pub extent: vk::Extent2D,
}

#[derive(Default)]
pub(crate) struct ChainModel {
    status: Option<vk::Result>,
}

impl ChainModel {
    /// Whether an earlier status of this chain answers every later call.
    pub fn persists(&self) -> bool {
        self.status.is_some()
    }

    pub fn answer(
        &mut self,
        profile: Profile,
        result: Result<(), vk::Result>,
    ) -> Result<(), vk::Result> {
        if profile != Profile::Immediate {
            if let Some(status) = self.status {
                return Err(status);
            }
            if let Err(
                e @ (vk::Result::ERROR_OUT_OF_DATE_KHR | vk::Result::ERROR_SURFACE_LOST_KHR),
            ) = result
            {
                self.status = Some(e);
            }
        }
        result
    }
}

#[derive(Default)]
pub(crate) struct Boundary {
    pub profile: Profile,
    pub current_extent: Option<vk::Extent2D>,
    pub bgra_only: bool,
    /// The present modes the window system reports, when a test narrows them.
    pub modes: Option<Vec<vk::PresentModeKHR>>,
    pub invalidated: Option<vk::SwapchainKHR>,
    pub calls: Vec<Point>,
    pub events: Vec<Event>,
    pub armed: Option<(Point, usize, vk::Result)>,
    pub following: Option<(Point, usize, vk::Result)>,
    pub awaiting: Option<(Point, vk::Result)>,
    pub abandoned: bool,
    pub next: Option<std::rc::Rc<std::cell::RefCell<crate::trace::Trace>>>,
    pub received: Vec<(Point, vk::Result)>,
    pub acquire_result: Option<vk::Result>,
    /// Scripted results delivered by the selected native call.
    pub fired: Vec<(Point, vk::Result)>,
    pub strict: bool,
    /// A walk passes native maintenance fences without the simulated signal delays.
    pub native_fences: bool,
    pub idle_return: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
    pub destroyed_device: bool,
    pub native_suboptimal: usize,
    pub native_out_of_date: usize,
    pub simulated: std::collections::BTreeMap<vk::Fence, (vk::SwapchainKHR, Simulated)>,
    /// The bounds the next queued present's fence misses before it signals.
    pub stall: Option<u32>,
    /// How often the profile did what its name says.
    pub shown: usize,
    /// What the executor did that no window system allows.
    pub violations: Vec<String>,
    /// The window's current transform, once a test has turned it. Any profile reports it.
    pub turned: Option<vk::SurfaceTransformFlagsKHR>,
    /// A seeded defect of the double: the capability query goes on reporting the identity
    /// for a turned window, as an executor that never read the transform would see it.
    pub hides_turn: bool,
    /// The turned window supports its current transform and no other, the identity included.
    pub no_identity: bool,
    /// The window system answers a present mode's own capability query before the core
    /// one, as where the executor selects the mode a chain is made for.
    pub mode_query: bool,
    /// A turn the window makes once it has answered this many more capability queries.
    pub turns_after: Option<(usize, vk::SurfaceTransformFlagsKHR)>,
    /// The Android window has a buffer to spare.
    pub spare_buffer: bool,
    /// The Android platform layer's minimum image count, where a test states one.
    pub min_images: Option<u32>,
    /// Images the Android layer makes beyond those a chain asks for, where a test
    /// arranges them.
    pub surplus_images: u32,
    /// The Android window's consumer holds every buffer.
    pub starved: bool,
    /// The timeout of each acquire a starved window answered.
    pub timeouts: Vec<u64>,
    /// Each chain made, in order.
    pub made: Vec<Made>,
    /// When set, `caps.supported_transforms` keeps identity only, refusing the current turn.
    pub unsupported_turn: bool,
    /// Scripted `VK_GOOGLE_display_timing` presence, submitted ids, and past timings per chain.
    pub display_timing: Option<bool>,
    pub submitted_timings: Vec<(vk::SwapchainKHR, u32)>,
    pub past_timings: std::collections::BTreeMap<vk::SwapchainKHR, Vec<crate::timings::PastTiming>>,
}

/// One buffer kept by the window's consumer and one more for FIFO: the Android 14
/// branch's minimum image count for the double's window.
pub(crate) const ANDROID_MIN_IMAGES: u32 = 2;

impl Boundary {
    /// The double a recovered device begins with. The window system is the same one, a
    /// dealt result still to come is still to come, and what was observed begins again.
    /// A turn is the display's and outlives the device, as do an Android window's extent,
    /// its buffers and its image count.
    pub fn successor(&mut self) -> Self {
        let android = self.android();
        Self {
            profile: self.profile,
            strict: self.strict,
            native_fences: self.native_fences,
            armed: self.armed.take(),
            following: self.following.take(),
            turned: self.turned,
            hides_turn: self.hides_turn,
            no_identity: self.no_identity,
            unsupported_turn: self.unsupported_turn,
            mode_query: self.mode_query,
            current_extent: self.current_extent.filter(|_| android),
            spare_buffer: self.spare_buffer,
            min_images: self.min_images,
            surplus_images: self.surplus_images,
            starved: self.starved,
            display_timing: self.display_timing,
            ..Default::default()
        }
    }

    pub fn android(&self) -> bool {
        !self.strict && self.profile == Profile::Android
    }

    pub fn transform(&self) -> vk::SurfaceTransformFlagsKHR {
        self.turned
            .unwrap_or(vk::SurfaceTransformFlagsKHR::IDENTITY)
    }

    /// Turns the window whose extent in the display's natural orientation is `natural`:
    /// the extent it reports is the one the user then sees, its sides swapped at a
    /// quarter turn.
    pub fn turn(&mut self, to: vk::SurfaceTransformFlagsKHR, natural: vk::Extent2D) {
        use vk::SurfaceTransformFlagsKHR as T;
        self.turned = Some(to);
        self.current_extent = Some(if to == T::ROTATE_90 || to == T::ROTATE_270 {
            vk::Extent2D {
                width: natural.height,
                height: natural.width,
            }
        } else {
            natural
        });
    }

    /// What the window reports where the driver reported `caps`, at one capability query.
    pub fn capabilities(
        &mut self,
        mut caps: vk::SurfaceCapabilitiesKHR,
    ) -> vk::SurfaceCapabilitiesKHR {
        if self.strict {
            return caps;
        }
        let now = self.turned;
        if let Some((left, turn)) = self.turns_after.take() {
            if left > 1 {
                self.turns_after = Some((left - 1, turn));
            } else {
                self.turned = Some(turn);
            }
        }
        if let Some(turn) = now.filter(|_| !self.hides_turn) {
            // A current transform is one the surface supports, beside the driver's own
            // unless the test takes those away.
            caps.current_transform = turn;
            if self.unsupported_turn {
                caps.supported_transforms = vk::SurfaceTransformFlagsKHR::IDENTITY;
            } else if self.no_identity {
                caps.supported_transforms = turn;
            } else {
                caps.supported_transforms |= turn;
            }
        }
        if self.android() {
            caps.min_image_count = self.min_images.unwrap_or(ANDROID_MIN_IMAGES);
            caps.supported_composite_alpha = vk::CompositeAlphaFlagsKHR::INHERIT;
        }
        caps
    }

    pub fn listed_modes(&self) -> Option<Vec<vk::PresentModeKHR>> {
        use vk::PresentModeKHR as M;
        self.modes.clone().or_else(|| {
            self.android().then(|| {
                let spare = self.spare_buffer.then_some(M::MAILBOX);
                spare.into_iter().chain([M::FIFO]).collect()
            })
        })
    }

    /// The one format the window lists, where a test or the profile narrows the list.
    pub fn only_format(&self) -> Option<vk::Format> {
        if self.bgra_only {
            Some(vk::Format::B8G8R8A8_UNORM)
        } else {
            self.android().then_some(vk::Format::R8G8B8A8_UNORM)
        }
    }

    /// Whether the window has no buffer for an acquire that waits `timeout`.
    pub fn starved_for(&mut self, timeout: u64) -> bool {
        let starved = self.android() && self.starved;
        if starved {
            self.timeouts.push(timeout);
        }
        starved
    }
}

impl Boundary {
    pub fn simulates_fences(&self) -> bool {
        !self.strict && !self.native_fences && self.profile == Profile::Fenced
    }

    pub fn live_chains(&self, surface: vk::SurfaceKHR) -> usize {
        let mut live = std::collections::BTreeSet::new();
        for event in &self.events {
            match event {
                Event::NewChain(chain, s, _) if *s == surface => {
                    live.insert(*chain);
                }
                Event::Release(chain, _) => {
                    live.remove(chain);
                }
                _ => {}
            }
        }
        live.len()
    }

    /// Records the fence a present passed, for each result the call can return: a queued
    /// present arms it. A simulated signal requires queue idle and, where maintenance
    /// is enabled, the signal of the actual fence passed to the driver.
    pub fn present_fence(
        &mut self,
        chain: vk::SwapchainKHR,
        image: u32,
        fence: vk::Fence,
        native: bool,
        result: &Result<bool, vk::Result>,
    ) {
        let armed = queued(result) == Queued::Yes;
        if armed {
            self.events
                .push(Event::PresentFence(chain, image, fence, native));
        }
        if self.simulates_fences()
            || self.native_fences && *result == Err(vk::Result::ERROR_UNKNOWN)
        {
            let state = if armed {
                self.shown += 1;
                Simulated::Pending {
                    after: self.events.len(),
                    serial: self
                        .events
                        .iter()
                        .rev()
                        .find_map(|e| match e {
                            Event::Submit(n, ..) => Some(*n),
                            _ => None,
                        })
                        .unwrap_or(0),
                    misses: self.stall.take().unwrap_or(0),
                }
            } else if *result == Err(vk::Result::ERROR_UNKNOWN) {
                Simulated::Uncertain
            } else {
                Simulated::Unarmed
            };
            self.simulated.insert(fence, (chain, state));
        }
    }

    pub fn simulated_wait(
        &mut self,
        fence: vk::Fence,
        timeout: u64,
    ) -> Option<Result<(), vk::Result>> {
        let covered = !self.idle_missing(fence);
        let (_, state) = self.simulated.get_mut(&fence)?;
        Some(match state {
            Simulated::Signalled => Ok(()),
            Simulated::Pending { misses, .. } => {
                if *misses == 0 && covered {
                    *state = Simulated::Signalled;
                    Ok(())
                } else {
                    if timeout != 0 && *misses != 0 && *misses != u32::MAX {
                        *misses -= 1;
                    }
                    Err(vk::Result::TIMEOUT)
                }
            }
            Simulated::Uncertain => Err(vk::Result::TIMEOUT),
            Simulated::Unarmed => {
                self.violations
                    .push("waited on a present fence whose present was not queued".into());
                Err(vk::Result::TIMEOUT)
            }
        })
    }

    pub fn needs_idle(&self, fence: vk::Fence) -> bool {
        self.idle_missing(fence)
            && matches!(
                self.simulated.get(&fence),
                Some((_, Simulated::Pending { misses: 0, .. }))
            )
    }

    fn idle_missing(&self, fence: vk::Fence) -> bool {
        matches!(self.simulated.get(&fence), Some((_, Simulated::Pending { after, serial, .. })) if !self.events[*after..].iter().any(|e| matches!(e, Event::QueueIdle(n) if n >= serial)))
    }

    pub fn simulated_reset(&mut self, fence: vk::Fence) {
        if let Some((_, Simulated::Pending { .. })) = self.simulated.remove(&fence) {
            self.violations
                .push("reset a present fence that is still pending".into());
        }
    }
}

impl Boundary {
    fn wait_site(&self) -> Option<Point> {
        let Some(Event::FenceWait(fence)) = self.events.last() else {
            return None;
        };
        if self
            .simulated
            .get(fence)
            .is_some_and(|(_, s)| *s == Simulated::Uncertain)
        {
            return Some(Point::WaitPresent);
        }
        self.events.iter().rev().find_map(|e| match e {
            Event::PrivateAcquire(_, f) if f == fence => Some(Point::WaitFront),
            Event::AcquireFence(_, _, f) if f == fence => Some(Point::WaitAcquire),
            Event::PresentFence(_, _, f, _) if f == fence => Some(Point::WaitPresent),
            _ => None,
        })
    }

    pub fn credited(&self, deal: (Point, vk::Result)) -> Result<bool, String> {
        let fired = self.fired.iter().filter(|&&result| result == deal).count();
        if matches!(deal.0, Point::Acquire | Point::Present)
            && fired
                > self
                    .received
                    .iter()
                    .filter(|&&result| result == deal)
                    .count()
        {
            return Err(format!(
                "credited {:?} {:?} without a matching return",
                deal.0, deal.1
            ));
        }
        Ok(fired != 0)
    }

    pub fn returned(&mut self, point: Point, actual: vk::Result) {
        let delivered = if point == Point::WaitWsi {
            self.awaiting
                .map(|(at, _)| at)
                .filter(|at| Some(*at) == self.wait_site())
                .unwrap_or(point)
        } else {
            point
        };
        if self.awaiting.is_some_and(|(at, _)| at == delivered) {
            if self.awaiting.take() == Some((delivered, actual)) {
                self.fired.push((delivered, actual));
            }
        }
    }

    pub fn call(&mut self, point: Point) -> Option<vk::Result> {
        self.calls.push(point);
        let site = if point == Point::WaitWsi {
            self.wait_site()
        } else {
            None
        };
        let (at, nth, result) = self.armed.as_mut()?;
        if *at != point && Some(*at) != site {
            return None;
        }
        if *nth > 0 {
            *nth -= 1;
            return None;
        }
        assert!(
            !self.strict,
            "a real-path reading refused a boundary double at {point:?}"
        );
        let (point, result) = (*at, *result);
        self.armed = self.following.take();
        self.awaiting = Some((point, result));
        Some(result)
    }
}

impl Boundary {
    /// Reconstructs the binary waits and signals from native calls, independently of the
    /// slot pool. A failed acquire makes no wait. Only reacquisition frees an image signal.
    pub fn check(&self, d: &crate::VulkanDevice) -> Result<(), String> {
        use std::collections::{BTreeMap, BTreeSet};
        let mut acquired = BTreeMap::new();
        let mut waits = BTreeMap::new();
        let mut signals = BTreeMap::new();
        let mut enqueued = BTreeSet::new();
        let mut used = BTreeMap::new();
        let mut consumed = BTreeMap::new();
        let mut completed = 0;
        for event in &self.events {
            match event {
                Event::DriverPresent(..) | Event::DestroySync(..) => (),
                Event::Completed(value) => completed = *value,
                Event::Exchange(old, new) => {
                    let last = waits.get(old).copied().unwrap_or(0);
                    if last > completed || waits.get(new).is_some_and(|v| *v > completed) {
                        return Err("exchanged a busy acquire semaphore".into());
                    }
                    waits.insert(*new, last);
                }
                Event::Acquire(chain, index, sem) => {
                    let key = (*chain, *index);
                    if waits.get(sem).is_some_and(|last| *last > completed)
                        || acquired.insert(*sem, key).is_some()
                    {
                        return Err("acquire semaphore reused before its wait completed".into());
                    }
                    if used.contains_key(&key) && !enqueued.remove(&key) {
                        return Err("image reacquired without a queued present".into());
                    }
                    used.remove(&key);
                }
                Event::Submit(serial, waiting, finished) => {
                    if waiting.len() != finished.len() {
                        return Err("unmatched acquire waits and signals".into());
                    }
                    for (sem, signal) in waiting.iter().zip(finished) {
                        let key = acquired
                            .remove(sem)
                            .ok_or("submit waited on an unacquired image")?;
                        if signals.insert(key, *signal).is_some_and(|s| s != *signal)
                            || used.values().any(|s| s == signal)
                        {
                            return Err(
                                "render-finished semaphore reused before reacquisition".into()
                            );
                        }
                        used.insert(key, *signal);
                        consumed.insert(key, *sem);
                        waits.insert(*sem, *serial);
                    }
                }
                Event::Present(chain, index, signal, result) => {
                    let key = (*chain, *index);
                    let enqueues = queued(result) == Queued::Yes;
                    if used.get(&key) != Some(signal) || (enqueues && !enqueued.insert(key)) {
                        return Err("present did not consume its image's submission signal".into());
                    }
                    if queued(result) == Queued::No {
                        acquired.insert(*signal, key);
                        let prior = consumed[&key];
                        waits.insert(*signal, waits[&prior]);
                        signals.insert(key, prior);
                        used.remove(&key);
                    }
                }
                Event::Retire(_)
                | Event::NewChain(..)
                | Event::AcquireFence(..)
                | Event::PresentFence(..)
                | Event::PrivateAcquire(..)
                | Event::FenceWait(..)
                | Event::FenceSignalled(_)
                | Event::FenceExpired
                | Event::QueueIdle(_)
                | Event::TerminalLoss => {}
                Event::Release(chain, _) => {
                    acquired.retain(|_, (c, _)| c != chain);
                    signals.retain(|(c, _), _| c != chain);
                    used.retain(|(c, _), _| c != chain);
                    enqueued.retain(|(c, _)| c != chain);
                }
            }
        }
        self.check_releases()?;
        for surface in d.surfaces.values() {
            let Some(s) = surface.account() else { continue };
            let pending: Vec<_> = acquired
                .iter()
                .filter_map(|(sem, (c, i))| (*c == s.chain).then_some((*sem, *i)))
                .collect();
            if pending != s.pending.into_iter().collect::<Vec<_>>() {
                return Err("lost acquisition credit".into());
            }
            let distinct: BTreeSet<_> = s
                .finished
                .iter()
                .chain(s.slots.iter().map(|(sem, _)| sem))
                .collect();
            if s.slots.len() != 3 || distinct.len() != 3 + s.finished.len() {
                return Err("aliased or missing semaphore".into());
            }
            for ((_, i), signal) in signals.iter().filter(|((c, _), _)| *c == s.chain) {
                if s.finished.get(*i as usize) != Some(signal) {
                    return Err("image signals another image's semaphore".into());
                }
            }
            // A queue submit returning device loss has unknown execution. The surface
            // retains its acquisition and the possibly submitted serial until teardown.
            let uncertain = d.loss.is_some()
                && s.pending.is_some()
                && d.flight
                    .back()
                    .is_some_and(|f| f.serial == s.last && f._unaccepted_passes.is_some());
            if !uncertain && s.last != s.slots.iter().map(|(_, n)| *n).max().unwrap() {
                return Err("slot lifetime differs from its surface".into());
            }
            for (sem, last) in s.slots {
                // An allocator may reuse a handle after a chain is destroyed.
                if last != 0 && waits.get(&sem) != Some(&last) {
                    return Err("acquire slot retired at the wrong submission".into());
                }
            }
        }
        Ok(())
    }
}

impl Boundary {
    pub fn outstanding_fences(&self) -> std::collections::BTreeMap<vk::Fence, vk::SwapchainKHR> {
        let mut pending = std::collections::BTreeMap::new();
        for event in &self.events {
            match *event {
                Event::PrivateAcquire(c, f)
                | Event::AcquireFence(c, _, f)
                | Event::PresentFence(c, _, f, _) => {
                    pending.insert(f, c);
                }
                Event::FenceSignalled(f) => {
                    pending.remove(&f);
                }
                Event::Release(c, _) => pending.retain(|_, chain| *chain != c),
                _ => {}
            }
        }
        pending
    }

    pub fn check_releases(&self) -> Result<(), String> {
        self.release_account().map(|_| ())
    }

    /// Each destroyed chain with the rule its code path applied, once the native events
    /// are seen to allow that rule (LLP 1187 §9).
    pub fn release_account(&self) -> Result<Vec<(vk::SwapchainKHR, Release)>, String> {
        self.release_rules(self.events.iter())
    }

    pub fn release_rules<'a>(
        &self,
        events: impl Iterator<Item = &'a Event>,
    ) -> Result<Vec<(vk::SwapchainKHR, Release)>, String> {
        use std::collections::{BTreeMap, BTreeSet};
        let mut released = Vec::new();
        // The surface and creation order of each live chain.
        let mut chains = BTreeMap::new();
        // Queued presents whose image no evidence has returned.
        let mut pending = BTreeMap::new();
        // Unsignalled fences: their chain, whether a present armed them, and the queued
        // present their signal is evidence for.
        let mut fences = BTreeMap::new();
        let mut acquisitions = BTreeMap::new();
        let mut render = BTreeMap::new();
        let mut done = 0;
        let held_front = !self.strict && self.profile == Profile::HeldFront;
        let mut front = BTreeMap::new();
        let mut retired = BTreeSet::new();
        let mut lost = false;
        for (order, event) in events.enumerate() {
            match event {
                Event::DriverPresent(..) | Event::DestroySync(..) => (),
                Event::Exchange(..) | Event::FenceWait(..) | Event::FenceExpired => {}
                Event::PrivateAcquire(chain, f) => {
                    fences.insert(*f, (*chain, false, None));
                }
                Event::Retire(chain) => {
                    if !retired.insert(*chain) {
                        return Err("swapchain retired twice".into());
                    }
                }
                Event::NewChain(chain, surface, old) => {
                    if old.is_none() && chains.values().any(|(s, _)| s == surface) {
                        return Err(
                            "created a swapchain beside a live one it does not replace".into()
                        );
                    }
                    chains.insert(*chain, (*surface, order));
                }
                Event::Acquire(chain, _, sem) => {
                    acquisitions.insert(*sem, *chain);
                }
                Event::Submit(serial, waits, _) => {
                    for sem in waits {
                        render.insert(acquisitions[sem], *serial);
                    }
                }
                Event::QueueIdle(serial) => {
                    pending.retain(|_, (_, submit)| *submit > *serial);
                    done = done.max(*serial);
                }
                Event::Completed(serial) => done = done.max(*serial),
                Event::Present(chain, _, signal, status) if queued(status) != Queued::Yes => {
                    if queued(status) == Queued::No {
                        acquisitions.insert(*signal, *chain);
                    }
                }
                Event::Present(chain, image, _, status) => {
                    if status.is_ok() {
                        front.insert(*chain, *image);
                    }
                    pending.insert(
                        (*chain, *image),
                        (order, render.get(chain).copied().unwrap_or(0)),
                    );
                }
                Event::AcquireFence(chain, image, fence)
                | Event::PresentFence(chain, image, fence, _) => {
                    let acquire = matches!(event, Event::AcquireFence(..));
                    if held_front && acquire && front.get(chain) == Some(image) {
                        return Err("reacquired the displayed image".into());
                    }
                    if acquire && retired.contains(chain) {
                        return Err("acquired an image after swapchain retirement".into());
                    }
                    let key = (*chain, *image);
                    fences.insert(
                        *fence,
                        (
                            *chain,
                            !acquire,
                            pending.get(&key).map(|at| {
                                (
                                    key,
                                    *at,
                                    matches!(event, Event::PresentFence(_, _, _, true)),
                                )
                            }),
                        ),
                    );
                }
                Event::FenceSignalled(f) => {
                    if let Some((_, true, Some((key, at, true)))) = fences.remove(f)
                        && pending.get(&key) == Some(&at)
                    {
                        pending.remove(&key);
                    }
                }
                Event::TerminalLoss => lost = true,
                Event::Release(chain, recorded) => {
                    chains.get(chain).ok_or("released unknown swapchain")?;
                    let rule = recorded.ok_or("released a swapchain without a recorded rule")?;
                    let waits = pending.keys().any(|(c, _)| c == chain);
                    let allowed = match rule {
                        // A fence that missed a bound can still signal, so only confirmed
                        // native loss is loss.
                        Release::Loss => lost,
                        Release::Closure | Release::Evidence => !waits,
                    };
                    if !lost && render.get(chain).is_some_and(|last| *last > done) {
                        return Err("released swapchain before rendering completed".into());
                    }
                    if !allowed {
                        return Err(format!(
                            "released a swapchain under {rule:?}, which the native events do not allow"
                        ));
                    }
                    // No rule but loss destroys a fence that can still signal: a queued
                    // present has not finished until its fence was seen signalled.
                    let unsignalled = |present: bool| {
                        fences.values().any(|(c, p, _)| c == chain && *p == present)
                    };
                    if !lost && unsignalled(true) {
                        return Err(
                            "destroyed a present fence before its queued present finished".into(),
                        );
                    }
                    if !lost && unsignalled(false) {
                        return Err("destroyed a chain with a pending native fence".into());
                    }
                    released.push((*chain, rule));
                    fences.retain(|_, (c, ..)| c != chain);
                    front.remove(chain);
                    retired.remove(chain);
                    chains.remove(chain);
                    pending.retain(|(c, _), _| c != chain);
                    render.remove(chain);
                }
            }
        }
        Ok(released)
    }
}

#[test]
fn invalidation_persists_per_chain() {
    for profile in [Profile::Persistent, Profile::HeldFront] {
        for status in [
            vk::Result::ERROR_OUT_OF_DATE_KHR,
            vk::Result::ERROR_SURFACE_LOST_KHR,
        ] {
            let mut chain = ChainModel::default();
            assert_eq!(chain.answer(profile, Err(status)), Err(status));
            assert_eq!(chain.answer(profile, Ok(())), Err(status));
            assert_eq!(chain.answer(profile, Err(vk::Result::TIMEOUT)), Err(status));
            assert!(ChainModel::default().answer(profile, Ok(())).is_ok());
        }
    }
}

#[test]
fn seeded_front_reacquisition_requires_another_present_on_that_chain() {
    use ash::vk::Handle;
    let chain = vk::SwapchainKHR::from_raw(1);
    let other = vk::SwapchainKHR::from_raw(2);
    let signal = vk::Semaphore::null();
    let mut b = Boundary {
        profile: Profile::HeldFront,
        ..Default::default()
    };
    b.events.extend([
        Event::Present(chain, 0, signal, Ok(false)),
        Event::Present(other, 1, signal, Ok(false)),
        Event::AcquireFence(chain, 0, vk::Fence::null()),
    ]);
    assert_eq!(
        b.check_releases().unwrap_err(),
        "reacquired the displayed image"
    );
    b.events[1] = Event::Present(chain, 1, signal, Ok(false));
    b.check_releases().unwrap();
}

#[cfg(test)]
fn handles() -> (
    vk::SwapchainKHR,
    vk::SwapchainKHR,
    vk::SurfaceKHR,
    vk::Fence,
) {
    use ash::vk::Handle;
    (
        vk::SwapchainKHR::from_raw(1),
        vk::SwapchainKHR::from_raw(2),
        vk::SurfaceKHR::from_raw(1),
        vk::Fence::from_raw(1),
    )
}

#[cfg(test)]
fn judged(events: impl IntoIterator<Item = Event>) -> Result<(), String> {
    let mut boundary = Boundary::default();
    boundary.events.extend(events);
    boundary.check_releases()
}

#[test]
fn seeded_closure_release_needs_queue_idle_and_complete_fences() {
    let (c, _, surface, f) = handles();
    let sem = vk::Semaphore::null();
    let closed = |tail: Vec<Event>| {
        let head = [
            Event::NewChain(c, surface, None),
            Event::AcquireFence(c, 0, f),
            Event::Present(c, 0, sem, Ok(false)),
        ];
        judged(
            head.into_iter()
                .chain(tail)
                .chain([Event::Release(c, Some(Release::Closure))]),
        )
    };
    assert!(closed(vec![Event::FenceSignalled(f)]).is_err());
    assert_eq!(
        closed(vec![Event::QueueIdle(1)]).unwrap_err(),
        "destroyed a chain with a pending native fence"
    );
    closed(vec![Event::QueueIdle(1), Event::FenceSignalled(f)]).unwrap();
    let later = Event::Present(c, 1, sem, Ok(false));
    assert!(closed(vec![Event::QueueIdle(1), Event::FenceSignalled(f), later]).is_err());
}

#[test]
fn seeded_evidence_release_needs_nothing_pending() {
    let (c, _, surface, f) = handles();
    let sem = vk::Semaphore::null();
    let evident = |events: Vec<Event>| {
        let new = Event::NewChain(c, surface, None);
        let release = Event::Release(c, Some(Release::Evidence));
        judged(std::iter::once(new).chain(events).chain([release]))
    };
    evident(vec![]).unwrap();
    assert!(evident(vec![Event::Present(c, 0, sem, Ok(false))]).is_err());
    assert!(
        evident(vec![Event::Present(
            c,
            0,
            sem,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR)
        )])
        .is_err()
    );
    // Out of memory says the present was not queued, and a signalled fence returns an image.
    evident(vec![Event::Present(
        c,
        0,
        sem,
        Err(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY),
    )])
    .unwrap();
    let fenced = |signal: Option<Event>| {
        let present = [
            Event::Present(c, 0, sem, Ok(false)),
            Event::PresentFence(c, 0, f, true),
        ];
        evident(present.into_iter().chain(signal).collect())
    };
    fenced(Some(Event::FenceSignalled(f))).unwrap();
    assert!(fenced(None).is_err());
    let unrecorded = judged([Event::NewChain(c, surface, None), Event::Release(c, None)]);
    assert_eq!(
        unrecorded.unwrap_err(),
        "released a swapchain without a recorded rule"
    );
}

#[test]
fn seeded_loss_release_needs_confirmed_native_loss() {
    let (c, _, surface, f) = handles();
    let sem = vk::Semaphore::null();
    let lost = |events: Vec<Event>| {
        let head = [
            Event::NewChain(c, surface, None),
            Event::Present(c, 0, sem, Ok(false)),
        ];
        let release = Event::Release(c, Some(Release::Loss));
        judged(head.into_iter().chain(events).chain([release]))
    };
    assert!(lost(vec![]).is_err());
    lost(vec![Event::TerminalLoss]).unwrap();
    // A fence that missed its bound can still signal, whichever operation armed it.
    assert!(
        lost(vec![
            Event::PresentFence(c, 0, f, true),
            Event::FenceExpired
        ])
        .is_err()
    );
    assert!(lost(vec![Event::AcquireFence(c, 1, f), Event::FenceExpired]).is_err());
    lost(vec![
        Event::PresentFence(c, 0, f, true),
        Event::FenceExpired,
        Event::TerminalLoss,
    ])
    .unwrap();
}

/// For each result of a present that passed a fence: a queued present arms the fence and
/// keeps it and its chain until the signal was seen, whatever rule the release names, and
/// a present that was not queued arms nothing.
#[test]
fn seeded_release_before_a_queued_present_finished_is_refused() {
    use vk::Result as R;
    let (a, b, surface, f) = handles();
    let sem = vk::Semaphore::null();
    let table = [
        (Ok(false), Queued::Yes),
        (Ok(true), Queued::Yes),
        (Err(R::ERROR_OUT_OF_DATE_KHR), Queued::Yes),
        (Err(R::ERROR_SURFACE_LOST_KHR), Queued::Yes),
        (
            Err(R::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT),
            Queued::Yes,
        ),
        (Err(TIMING_QUEUE_FULL), Queued::Yes),
        (Err(R::ERROR_OUT_OF_HOST_MEMORY), Queued::No),
        (Err(R::ERROR_OUT_OF_DEVICE_MEMORY), Queued::No),
        (Err(R::ERROR_DEVICE_LOST), Queued::Lost),
        (Err(R::ERROR_UNKNOWN), Queued::Lost),
    ];
    for (result, says) in table {
        assert_eq!(queued(&result), says, "{result:?}");
        let run = |signalled: bool, rule: Release| {
            let mut boundary = Boundary {
                profile: Profile::Fenced,
                ..Default::default()
            };
            boundary.events.extend([
                Event::NewChain(a, surface, None),
                Event::Present(a, 0, sem, result),
            ]);
            boundary.present_fence(a, 0, f, false, &result);
            if signalled {
                boundary.events.push(Event::QueueIdle(0));
                assert_eq!(boundary.simulated_wait(f, 1), Some(Ok(())));
                boundary.events.push(Event::FenceSignalled(f));
            }
            boundary.events.extend([
                Event::Retire(a),
                Event::NewChain(b, surface, Some(a)),
                Event::Present(b, 0, sem, Ok(false)),
                Event::QueueIdle(0),
                Event::Release(a, Some(rule)),
            ]);
            boundary.check_releases()
        };
        assert_eq!(run(false, Release::Closure).is_err(), says == Queued::Yes);
        assert!(run(false, Release::Loss).is_err());
        if says == Queued::Yes {
            run(true, Release::Closure).unwrap();
        } else {
            // Nothing arms the fence of a present that was not queued, and a wait on it
            // is refused.
            let mut boundary = Boundary {
                profile: Profile::Fenced,
                ..Default::default()
            };
            boundary.present_fence(a, 0, f, false, &result);
            assert!(boundary.events.is_empty());
            assert_eq!(boundary.simulated_wait(f, 1), Some(Err(R::TIMEOUT)));
            assert_eq!(
                boundary.violations.len(),
                usize::from(result != Err(R::ERROR_UNKNOWN))
            );
        }
    }
}

/// A queued present finishes when the submission it waits on is seen complete, and a
/// stalled fence first misses its bounds.
#[test]
fn seeded_simulated_fence_signals_when_its_present_finished() {
    let (a, _, _, f) = handles();
    let timeout = Err(vk::Result::TIMEOUT);
    let mut b = Boundary {
        profile: Profile::Fenced,
        ..Default::default()
    };
    b.events.push(Event::Submit(4, vec![], vec![]));
    b.present_fence(a, 0, f, false, &Ok(false));
    assert_eq!(b.simulated_wait(f, 0), Some(timeout));
    b.simulated_reset(f);
    assert_eq!(
        b.violations,
        ["reset a present fence that is still pending"]
    );
    b.present_fence(a, 0, f, false, &Ok(false));
    b.events.push(Event::Completed(4));
    assert_eq!(b.simulated_wait(f, 1), Some(timeout));
    b.events.push(Event::QueueIdle(3));
    assert_eq!(b.simulated_wait(f, 0), Some(timeout));
    b.events.push(Event::QueueIdle(4));
    assert_eq!(b.simulated_wait(f, 0), Some(Ok(())));
    b.stall = Some(1);
    b.present_fence(a, 0, f, false, &Ok(false));
    assert_eq!(b.simulated_wait(f, 0), Some(timeout));
    assert_eq!(b.simulated_wait(f, 1), Some(timeout));
    assert_eq!(b.simulated_wait(f, 0), Some(timeout));
    b.events.push(Event::QueueIdle(4));
    assert_eq!(b.simulated_wait(f, 0), Some(Ok(())));
    b.stall = Some(u32::MAX);
    b.present_fence(a, 0, f, false, &Ok(false));
    for _ in 0..3 {
        assert_eq!(b.simulated_wait(f, 1), Some(timeout));
    }
    assert_eq!(b.shown, 4);
}

/// A bounded wait for the newest submission completes its rendering and is no idle queue:
/// the present queued after it waits on its own. Closure of a present without a fence
/// needs the queue's idle wait.
#[test]
fn seeded_closure_release_needs_an_idle_queue_after_the_present() {
    use ash::vk::Handle;
    let (c, _, surface, _) = handles();
    let (sem, wait) = (vk::Semaphore::null(), vk::Semaphore::from_raw(7));
    let closed = |waited: Event| {
        judged([
            Event::NewChain(c, surface, None),
            Event::Acquire(c, 0, wait),
            Event::Submit(3, vec![wait], vec![sem]),
            Event::Present(c, 0, sem, Ok(false)),
            waited,
            Event::Release(c, Some(Release::Closure)),
        ])
    };
    assert_eq!(
        closed(Event::Completed(3)).unwrap_err(),
        "released a swapchain under Closure, which the native events do not allow"
    );
    assert!(closed(Event::QueueIdle(2)).is_err());
    assert!(
        judged([
            Event::NewChain(c, surface, None),
            Event::Acquire(c, 0, wait),
            Event::Submit(3, vec![wait], vec![sem]),
            Event::Present(c, 0, sem, Ok(false)),
            Event::Completed(3),
            Event::QueueIdle(2),
            Event::Release(c, Some(Release::Closure)),
        ])
        .is_err()
    );
    closed(Event::QueueIdle(3)).unwrap();
}

#[test]
fn seeded_chain_beside_a_live_retired_chain_is_refused() {
    let (a, b, surface, _) = handles();
    // A failed creation retired the first chain. The next creation passes no old swapchain.
    let retry = |closed: Option<Event>| {
        let head = [
            Event::NewChain(a, surface, None),
            Event::Retire(a),
            Event::QueueIdle(0),
        ];
        judged(
            head.into_iter()
                .chain(closed)
                .chain([Event::NewChain(b, surface, None)]),
        )
    };
    assert_eq!(
        retry(None).unwrap_err(),
        "created a swapchain beside a live one it does not replace"
    );
    retry(Some(Event::Release(a, Some(Release::Closure)))).unwrap();
}

#[test]
fn seeded_acquisition_on_a_retired_chain_is_refused() {
    let mut b = Boundary::default();
    let chain = vk::SwapchainKHR::null();
    b.events.extend([
        Event::Retire(chain),
        Event::AcquireFence(chain, 0, vk::Fence::null()),
    ]);
    assert_eq!(
        b.check_releases().unwrap_err(),
        "acquired an image after swapchain retirement"
    );
}
