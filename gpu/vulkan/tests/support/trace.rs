//! The barriers and copy regions the executor recorded, and seeded removals through the same
//! encoder path, for the generated check.
// The generated and corpus checks, built with the `corpus` feature, are what use the records
// and seeds; the library's own tests use the fault points and completion double alone.
#![cfg_attr(not(feature = "corpus"), allow(dead_code))]
use crate::hazards::{Access, Layout, Scope, Stage};
use ash::vk;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Seed {
    #[default]
    None,
    /// Drops every image layout transition after initialization.
    Transition,
    /// Drops visibility between a transfer clear and a later upload in the same layout.
    ImageVisibility,
    /// Drops buffer barriers whose destination is a shader read.
    BufferVisibility,
    /// Drops the transfer-to-host barrier before readback completion.
    HostRead,
    /// Leaves discarded contents in place.
    KeepDiscarded,
    /// Copies each buffer write as one region.
    LongCopy,
    /// Makes and releases a sampler at each pass.
    ObjectPerPass,
    /// Submits a second, empty command buffer for each frame with work.
    ExtraSubmit,
    /// Reuses what held completion still guards.
    IgnoreHold,
    /// Keeps one idle staging chunk per size in use instead of three.
    OneIdleChunk,
    /// Gives two views of one texture one identity, as a driver may give them one handle.
    AliasedViews,
    /// Drops the barrier a recycled staging chunk records before its first copy.
    ChunkUnprepared,
    /// Stages a batch of pipelines though one of them failed.
    DropPipelineFailure,
    /// Keeps what a draw checked across another pipeline, group, or vertex slice.
    StalePipeline,
    StaleGroup,
    StaleVertices,
    #[cfg(feature = "surface-tests")]
    RetainTexture,
    #[cfg(feature = "surface-tests")]
    RetainView,
    #[cfg(feature = "surface-tests")]
    RetainBinding,
    #[cfg(feature = "surface-tests")]
    MissingPresentTransition,
    #[cfg(feature = "surface-tests")]
    ForgetCredit,
    #[cfg(feature = "surface-tests")]
    ForgetSurface,
    #[cfg(feature = "surface-tests")]
    WrongFault,
    #[cfg(feature = "surface-tests")]
    RetryFailedInspection,
    #[cfg(feature = "surface-tests")]
    RefuseExecuted,
}

/// How many observations (completion reads and timed waits) each submission reads as
/// unfinished before the driver's own answer is consulted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Delay {
    #[default]
    None,
    Fixed(u32),
    /// Zero to three observations per submission, drawn from the seed and the serial.
    Seeded(u64),
}

impl Delay {
    /// `EXACT_VULKAN_LATE` = `1`, `2`, `3` or `seed:<n>` delays every device a test opens.
    fn from_env() -> Self {
        let Some(text) = std::env::var("EXACT_VULKAN_LATE")
            .ok()
            .filter(|t| !t.is_empty())
        else {
            return Self::None;
        };
        match text.strip_prefix("seed:") {
            Some(seed) => Self::Seeded(seed.parse().expect("EXACT_VULKAN_LATE=seed:<u64>")),
            None => Self::Fixed(text.parse().expect("EXACT_VULKAN_LATE=<observations>")),
        }
    }

    fn draw(self, serial: u64) -> u32 {
        match self {
            Self::None => 0,
            Self::Fixed(n) => n,
            Self::Seeded(seed) => {
                let mut z = (seed ^ serial.wrapping_mul(0x9e37_79b9_7f4a_7c15))
                    .wrapping_add(0x9e37_79b9_7f4a_7c15);
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                ((z ^ (z >> 31)) % 4) as u32
            }
        }
    }
}

/// Completion observed late, as a GPU reports it: a submission reads as unfinished for its
/// first observations, never before an older one finishes, and never again once finished.
/// A wait without a timeout blocks until the submission finished, so it finishes it, as does
/// a wait that returned.
#[derive(Default)]
pub(super) struct Late {
    pub delay: Delay,
    remaining: BTreeMap<u64, u32>,
    finished: u64,
    /// Observations that read a submission as unfinished.
    pub withheld: u64,
}

impl Late {
    /// Whether this delay withholds any observation.
    pub fn delays(&self) -> bool {
        !matches!(self.delay, Delay::None | Delay::Fixed(0))
    }

    fn pending(&mut self, serial: u64, timeout: Option<u64>) -> bool {
        if serial <= self.finished {
            return false;
        }
        let older = self.remaining.range(..serial).any(|(_, &n)| n > 0);
        let delay = self.delay;
        let left = self
            .remaining
            .entry(serial)
            .or_insert_with(|| delay.draw(serial));
        if timeout.is_some_and(|t| t >= crate::present::BOUND.as_nanos() as u64)
            || (!older && *left == 0)
        {
            self.finish(serial);
            return false;
        }
        *left = left.saturating_sub(1);
        self.withheld += 1;
        true
    }

    /// A wait that returned finished the submission and every older one.
    fn finish(&mut self, serial: u64) {
        self.finished = self.finished.max(serial);
        self.remaining = self.remaining.split_off(&(self.finished + 1));
    }
}

/// Holds the test that is dealt a loss, a failure or a refusal in place of the driver's own
/// answer to `injected-tests`, the list of the tests `android-reading` runs on no phone: a
/// phone runs only tests that drive its real driver unmodified. A test the list does not name
/// fails here, on any host, before it is dealt anything. The harness names each test's thread
/// for it. An executable built with `surface-tests` is not one a phone runs, and nothing in it
/// is held.
#[cfg(test)]
pub(super) fn injected() {
    if cfg!(feature = "surface-tests") {
        return;
    }
    let thread = std::thread::current();
    let test = thread.name().unwrap_or_default();
    assert!(
        include_str!("../../injected-tests")
            .lines()
            .any(|name| name == test),
        "{test} is dealt a loss, a failure or a refusal in place of the driver's answer and is not named in gpu/vulkan/injected-tests, the tests no phone runs; fix: add its name there"
    );
}

/// Where a probe has a batch's native pipeline calls run, in place of the executor's own
/// choice: the first on the calling thread and each other on a kept thread.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Threads {
    /// The most compile threads at once, each call on one; none makes every pipeline on the
    /// calling thread, one after another.
    pub most: Option<usize>,
    /// The threads are made once and each makes every pipeline that falls to it in turn. The
    /// batch is then a frame's whole run of pipelines, so its threads are kept for the run.
    pub kept: bool,
    /// The first call of each run of `most` is made on the calling thread and each other
    /// on a thread made for it, which is ended with its call.
    pub here: bool,
}

#[cfg(test)]
impl Threads {
    /// Makes `count` pipelines with `make` and returns them in order. `spawned` is told of
    /// each thread before it is made. Each kept thread first runs `warm`, where there is
    /// one, and none begins its pipelines until all have: beside the pipelines is the time
    /// from here until then, which is nothing where no thread warms.
    pub fn run<T: Send>(
        self,
        count: usize,
        mut spawned: impl FnMut(),
        warm: Option<&(dyn Fn() + Sync)>,
        make: &(impl Fn(usize) -> T + Sync),
    ) -> (Vec<T>, std::time::Duration) {
        let mut warming = std::time::Duration::ZERO;
        let Some(most) = self.most else {
            return ((0..count).map(make).collect(), warming);
        };
        let mut thread = || {
            spawned();
            std::thread::Builder::new().name("exact-gpu-pipeline".into())
        };
        let warmed = &std::sync::Barrier::new(most.min(count) + 1);
        let made = std::thread::scope(|scope| {
            if self.kept {
                let began = warm.map(|_| std::time::Instant::now());
                let lanes: Vec<_> = (0..most.min(count))
                    .map(|lane| {
                        let turns = move || {
                            if let Some(warm) = warm {
                                warm();
                                warmed.wait();
                            }
                            (lane..count).step_by(most).map(make).collect::<Vec<T>>()
                        };
                        thread().spawn_scoped(scope, turns).unwrap()
                    })
                    .collect();
                if let Some(began) = began {
                    warmed.wait();
                    warming = began.elapsed();
                }
                let mut lanes: Vec<std::vec::IntoIter<T>> = lanes
                    .into_iter()
                    .map(|lane| lane.join().unwrap().into_iter())
                    .collect();
                return (0..count)
                    .map(|i| lanes[i % most].next().unwrap())
                    .collect();
            }
            let mut made = Vec::new();
            for wave in (0..count).collect::<Vec<_>>().chunks(most) {
                let (here, wave) = wave.split_at(usize::from(self.here));
                let threads: Vec<_> = wave
                    .iter()
                    .map(|&i| thread().spawn_scoped(scope, move || make(i)).unwrap())
                    .collect();
                made.extend(here.iter().map(|&i| make(i)));
                made.extend(threads.into_iter().map(|thread| thread.join().unwrap()));
            }
            made
        });
        (made, warming)
    }
}

pub(super) struct Trace {
    pub seed: Seed,
    #[cfg(any(test, feature = "surface-tests"))]
    pub clock_ns: Option<u64>,
    #[cfg(feature = "surface-tests")]
    pub read_surface: bool,
    #[cfg(all(test, feature = "surface-tests"))]
    pub boundary: Option<crate::surface_boundary::Boundary>,
    /// Calls at a point fail with a result, the given number of times.
    pub faults: Vec<(crate::ffi::Point, vk::Result, u32)>,
    /// What pipeline creations are dealt, counted from one over the device's life.
    pub pipelines: Vec<(u64, crate::ffi::Dealt)>,
    pub pipelines_asked: u64,
    /// Compilation threads that cannot start, counted from one over the device's life.
    pub failed_spawns: Vec<u64>,
    pub spawns_asked: u64,
    /// Device losses the executor took from a native result.
    pub losses_observed: u64,
    /// Pipelines are created with no pipeline cache.
    pub no_cache: bool,
    /// Where a probe has the native pipeline calls run; unset, where the executor has them.
    #[cfg(test)]
    pub threads: Option<Threads>,
    /// The time a probe's kept threads took to start and warm, inside its submissions.
    #[cfg(test)]
    pub warming: std::time::Duration,
    /// Shader modules a probe made afresh for a pipeline, and set layouts it made unqueried.
    #[cfg(all(test, feature = "corpus"))]
    pub fresh_modules: u64,
    #[cfg(all(test, feature = "corpus"))]
    pub unqueried_layouts: u64,
    /// A test double of the signalled value: serials above it read as pending, and each wait
    /// for one times out, until the given number of waits has passed.
    pub held: Option<(u64, u32)>,
    /// Completed submissions are not reaped while set.
    pub hold: bool,
    pub late: Late,
    /// Vulkan objects, memory blocks and command buffers made and released.
    pub created: u64,
    pub destroyed: u64,
    pub buffers: Vec<(Scope, Scope)>,
    pub images: Vec<(Layout, Layout, Scope, Scope)>,
    pub buffer_copy_bytes: Vec<u64>,
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            seed: Seed::None,
            #[cfg(any(test, feature = "surface-tests"))]
            clock_ns: None,
            #[cfg(feature = "surface-tests")]
            read_surface: false,
            #[cfg(all(test, feature = "surface-tests"))]
            boundary: None,
            faults: vec![],
            pipelines: vec![],
            pipelines_asked: 0,
            failed_spawns: vec![],
            spawns_asked: 0,
            losses_observed: 0,
            no_cache: false,
            #[cfg(test)]
            threads: None,
            #[cfg(test)]
            warming: std::time::Duration::ZERO,
            #[cfg(all(test, feature = "corpus"))]
            fresh_modules: 0,
            #[cfg(all(test, feature = "corpus"))]
            unqueried_layouts: 0,
            held: None,
            hold: false,
            late: Late {
                delay: Delay::from_env(),
                ..Default::default()
            },
            created: 0,
            destroyed: 0,
            buffers: vec![],
            images: vec![],
            buffer_copy_bytes: vec![],
        }
    }
}

impl Trace {
    /// Takes the barrier and copy records and keeps the rest.
    pub fn take(&mut self) -> Self {
        Self {
            seed: self.seed,
            buffers: std::mem::take(&mut self.buffers),
            images: std::mem::take(&mut self.images),
            buffer_copy_bytes: std::mem::take(&mut self.buffer_copy_bytes),
            ..Default::default()
        }
    }

    pub fn hold_completion(&self) -> bool {
        self.hold && self.seed != Seed::IgnoreHold
    }

    pub fn count(&mut self, created: bool) {
        if created {
            self.created += 1;
        } else {
            self.destroyed += 1;
        }
    }

    /// What the next pipeline creation is dealt.
    pub fn pipeline(&mut self) -> Option<crate::ffi::Dealt> {
        self.pipelines_asked += 1;
        let asked = self.pipelines_asked;
        self.pipelines.iter().find(|f| f.0 == asked).map(|f| f.1)
    }

    /// Whether the next compilation thread cannot start.
    pub fn spawn(&mut self) -> bool {
        self.spawns_asked += 1;
        self.failed_spawns.contains(&self.spawns_asked)
    }

    pub fn fire(&mut self, point: crate::ffi::Point) -> Option<vk::Result> {
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(result) = self.boundary.as_mut().and_then(|b| b.call(point)) {
            return Some(result);
        }
        let i = self.faults.iter().position(|f| f.0 == point)?;
        let result = self.faults[i].1;
        self.faults[i].2 -= 1;
        if self.faults[i].2 == 0 {
            let _ = self.faults.remove(i);
        }
        Some(result)
    }

    /// Whether an observation of `serial` (a read, or a wait with its timeout) withholds it.
    pub fn pending(&mut self, serial: u64, timeout: Option<u64>) -> bool {
        let Some((value, waits)) = &mut self.held else {
            return self.late.pending(serial, timeout);
        };
        if serial <= *value {
            return self.late.pending(serial, timeout);
        }
        if timeout.is_some() {
            if *waits == 0 {
                self.held = None;
                self.late.finish(serial);
                return false;
            }
            *waits -= 1;
        }
        true
    }

    /// Seeds and records a first-generation call's barriers, as lowered, by the same rules as
    /// a second-generation call's.
    pub fn lowered(
        &mut self,
        src: vk::Flags,
        dst: vk::Flags,
        buffers: &mut Vec<vk::BufferMemoryBarrier<'static>>,
        images: &mut Vec<vk::ImageMemoryBarrier<'static>>,
    ) {
        let stage = |s: vk::Flags| Stage::from_raw(u64::from(s));
        let access = |a: vk::AccessFlags| Access::from_raw(u64::from(a.as_raw()));
        let b2: Vec<_> = buffers
            .iter()
            .map(|b| {
                vk::BufferMemoryBarrier2::default()
                    .src_stage_mask(stage(src))
                    .dst_stage_mask(stage(dst))
                    .src_access_mask(access(b.src_access_mask))
                    .dst_access_mask(access(b.dst_access_mask))
            })
            .collect();
        let i2: Vec<_> = images
            .iter()
            .map(|b| {
                vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(stage(src))
                    .dst_stage_mask(stage(dst))
                    .src_access_mask(access(b.src_access_mask))
                    .dst_access_mask(access(b.dst_access_mask))
                    .old_layout(b.old_layout)
                    .new_layout(b.new_layout)
            })
            .collect();
        let (kept_buffers, kept_images) = self.barriers(&b2, &i2);
        let keep = |all: &[vk::BufferMemoryBarrier2<'_>], b: &vk::BufferMemoryBarrier2<'_>| {
            all.iter().any(|k| {
                k.src_access_mask == b.src_access_mask && k.dst_access_mask == b.dst_access_mask
            })
        };
        let mut i = 0;
        buffers.retain(|_| {
            i += 1;
            keep(&kept_buffers, &b2[i - 1])
        });
        let mut i = 0;
        images.retain(|_| {
            i += 1;
            let b = &i2[i - 1];
            kept_images.iter().any(|k| {
                (
                    k.old_layout,
                    k.new_layout,
                    k.src_access_mask,
                    k.dst_access_mask,
                ) == (
                    b.old_layout,
                    b.new_layout,
                    b.src_access_mask,
                    b.dst_access_mask,
                )
            })
        });
    }

    pub fn barriers<'a>(
        &mut self,
        buffers: &[vk::BufferMemoryBarrier2<'a>],
        images: &[vk::ImageMemoryBarrier2<'a>],
    ) -> (
        Vec<vk::BufferMemoryBarrier2<'a>>,
        Vec<vk::ImageMemoryBarrier2<'a>>,
    ) {
        let shader = Stage::VERTEX_SHADER | Stage::FRAGMENT_SHADER;
        let buffers: Vec<_> = buffers
            .iter()
            .filter(|b| match self.seed {
                Seed::HostRead => !b.dst_access_mask.contains(Access::HOST_READ),
                Seed::BufferVisibility => !b.dst_stage_mask.intersects(shader),
                Seed::ChunkUnprepared => {
                    let both = Access::TRANSFER_READ | Access::TRANSFER_WRITE;
                    (b.src_stage_mask, b.dst_stage_mask)
                        != (Stage::ALL_TRANSFER, Stage::ALL_TRANSFER)
                        || (b.src_access_mask, b.dst_access_mask) != (both, both)
                }
                _ => true,
            })
            .copied()
            .collect();
        let images: Vec<_> = images
            .iter()
            .filter(|b| match self.seed {
                #[cfg(feature = "surface-tests")]
                Seed::MissingPresentTransition => b.new_layout != Layout::PRESENT_SRC_KHR,
                Seed::Transition => {
                    b.old_layout == b.new_layout || b.old_layout == Layout::UNDEFINED
                }
                Seed::ImageVisibility => {
                    b.old_layout != b.new_layout
                        || !b.src_access_mask.contains(Access::TRANSFER_WRITE)
                        || !b.dst_access_mask.contains(Access::TRANSFER_WRITE)
                }
                _ => true,
            })
            .copied()
            .collect();
        let scope = |stage, access| Scope(stage, access);
        self.buffers.extend(buffers.iter().map(|b| {
            (
                scope(b.src_stage_mask, b.src_access_mask),
                scope(b.dst_stage_mask, b.dst_access_mask),
            )
        }));
        self.images.extend(images.iter().map(|b| {
            (
                b.old_layout,
                b.new_layout,
                scope(b.src_stage_mask, b.src_access_mask),
                scope(b.dst_stage_mask, b.dst_access_mask),
            )
        }));
        (buffers, images)
    }
}
