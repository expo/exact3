//! Pipeline creation from several threads, and the pipeline cache's bytes.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize};

/// Creates pipelines from any thread. A device takes concurrent pipeline creation, and so
/// does a pipeline cache made without the externally-synchronized flag. It holds a copy of
/// the device's entry points and no ownership of the device: every thread and every job
/// that holds one is ended before the device is destroyed.
pub(crate) struct Compiler {
    raw: ash::Device,
    cache: vk::PipelineCache,
    /// A warming call reported the device lost, on whichever thread made it.
    lost: AtomicBool,
    /// What a test deals warming calls in place of the driver's answer, by their number from
    /// one, after the count of those begun; and the count of those that have returned.
    #[cfg(test)]
    warming: std::sync::Mutex<(u64, Vec<(u64, vk::Result)>)>,
    #[cfg(test)]
    warmed: AtomicU64,
    /// A probe makes the frame's pipelines with no pipeline cache.
    #[cfg(test)]
    no_cache: AtomicBool,
    /// Pipelines the driver has made and nothing has destroyed, counted on every thread: a
    /// frame's, and the warming ones apart, which a kept thread makes at any time.
    #[cfg(test)]
    live: [AtomicI64; 2],
    #[cfg(test)]
    first: AtomicBool,
    #[cfg(test)]
    nanos: AtomicU64,
    #[cfg(test)]
    calls: Calls,
}

/// One native pipeline call, as a probe prints it.
#[cfg(test)]
#[cfg_attr(not(feature = "corpus"), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Call {
    pub thread: std::thread::ThreadId,
    pub nanos: u64,
    /// The processor the thread was on as the call began and as it returned, where the
    /// system says.
    pub cpus: Option<(usize, usize)>,
    /// The native calls in flight as this one began, itself among them.
    pub beside: usize,
    /// A probe's warming call, which made none of the frame's pipelines.
    pub warm: bool,
}

/// A device's native pipeline calls, in the order they returned, counted on every thread.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Calls {
    flying: AtomicUsize,
    /// A call that has begun waits for this many in flight, at most this many milliseconds,
    /// before it is made: a test's hold, which shows how many a setting lets meet.
    pub meet: (AtomicUsize, AtomicU64),
    pub made: std::sync::Mutex<Vec<Call>>,
}

/// The processor the calling thread is on.
#[cfg(test)]
pub(crate) fn cpu() -> Option<usize> {
    #[cfg(any(target_os = "android", target_os = "linux"))]
    return Some(rustix::thread::sched_getcpu());
    #[cfg(not(any(target_os = "android", target_os = "linux")))]
    None
}

#[cfg(test)]
impl Calls {
    /// Counts a call in flight, and says how many are and where its thread is.
    fn begin(&self) -> (usize, Option<usize>) {
        let beside = self.flying.fetch_add(1, Ordering::AcqRel) + 1;
        let meet = self.meet.0.load(Ordering::Relaxed);
        // A reading holds nothing, and reads no clock here.
        if meet > 0 {
            let wait = std::time::Duration::from_millis(self.meet.1.load(Ordering::Relaxed));
            let until = std::time::Instant::now() + wait;
            while self.flying.load(Ordering::Acquire) < meet && std::time::Instant::now() < until {
                std::thread::yield_now();
            }
        }
        (beside, cpu())
    }

    fn end(&self, (beside, from): (usize, Option<usize>), nanos: u64, warm: bool) {
        let call = Call {
            thread: std::thread::current().id(),
            nanos,
            cpus: from.zip(cpu()),
            beside,
            warm,
        };
        self.flying.fetch_sub(1, Ordering::AcqRel);
        self.made.lock().unwrap().push(call);
    }
}

/// The order a test holds two compilations of one batch to, whatever threads they run on.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Turn {
    #[default]
    Free,
    /// Returns, and only then lets the second return.
    First,
    /// Returns only after the first has.
    Second,
}

/// Says a compilation dealt the first turn has returned, when it is dropped.
#[cfg(test)]
pub(crate) struct Returned<'a>(Option<&'a AtomicBool>);

#[cfg(test)]
impl Drop for Returned<'_> {
    fn drop(&mut self) {
        if let Some(first) = self.0 {
            first.store(true, Ordering::Release);
        }
    }
}

/// A pipeline as the thread that created it returns it. It is destroyed with this value
/// unless the device's thread takes it, so a batch that fails and a thread that panics leave
/// no pipeline behind.
pub(crate) struct Made {
    /// Null once the device's thread has taken the pipeline.
    raw: vk::Pipeline,
    by: Arc<Compiler>,
    #[cfg(test)]
    warm: bool,
}

impl Drop for Made {
    fn drop(&mut self) {
        if self.raw == vk::Pipeline::null() {
            return;
        }
        self.raw.destroy(&self.by.raw);
        #[cfg(test)]
        self.by.live[usize::from(self.warm)].fetch_sub(1, Ordering::AcqRel);
    }
}

/// What one pipeline's creation is dealt in place of the driver's own answer. Outside a test
/// that is nothing.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Dealt {
    /// The native call's result.
    pub fault: Option<vk::Result>,
    /// The thread that compiles the pipeline panics.
    #[cfg(test)]
    pub panics: bool,
    /// What the driver's feedback reads as: the whole pipeline's flags, and each stage's.
    #[cfg(test)]
    pub feedback: Option<(
        vk::PipelineCreationFeedbackFlags,
        vk::PipelineCreationFeedbackFlags,
    )>,
    /// When the compilation returns beside another of its batch.
    #[cfg(test)]
    pub turn: Turn,
}

impl Compiler {
    /// A frame's pipelines and warming pipelines the driver has made and nothing has
    /// destroyed, which a test reads after the device is gone.
    #[cfg(all(test, feature = "corpus"))]
    pub fn live(&self) -> [i64; 2] {
        [0, 1].map(|kind| self.live[kind].load(Ordering::Acquire))
    }

    pub(super) fn new(raw: ash::Device, cache: vk::PipelineCache) -> Self {
        Self {
            raw,
            cache,
            lost: Default::default(),
            #[cfg(test)]
            warming: Default::default(),
            #[cfg(test)]
            warmed: Default::default(),
            #[cfg(test)]
            no_cache: Default::default(),
            #[cfg(test)]
            live: Default::default(),
            #[cfg(test)]
            first: Default::default(),
            #[cfg(test)]
            nanos: Default::default(),
            #[cfg(test)]
            calls: Default::default(),
        }
    }

    /// One of a frame's pipelines, made against the device's pipeline cache.
    pub fn create(self: &Arc<Self>, info: vk::GraphicsPipelineCreateInfo<'_>) -> Result<Made> {
        #[cfg(test)]
        if self.no_cache.load(Ordering::Relaxed) {
            return self.call(info, vk::PipelineCache::null(), false);
        }
        self.call(info, self.cache, false)
    }

    /// A warming pipeline, which is none of a frame's: it is made with no pipeline cache, so
    /// the device's cache holds nothing of it, and a test counts it apart from the frame's.
    /// A call that reports the device lost is recorded for the device's thread, whichever
    /// thread made it; any other failure is the caller's to pass over.
    pub fn warm(self: &Arc<Self>, info: vk::GraphicsPipelineCreateInfo<'_>) -> Result<Made> {
        #[cfg(test)]
        let dealt = {
            let mut warming = self.warming.lock().unwrap();
            warming.0 += 1;
            let nth = warming.0;
            warming
                .1
                .iter()
                .find(|deal| deal.0 == nth)
                .map(|deal| deal.1)
        };
        #[cfg(not(test))]
        let dealt = None;
        let made = match dealt {
            Some(result) => Err(result),
            None => self.call(info, vk::PipelineCache::null(), true),
        };
        if matches!(made, Err(vk::Result::ERROR_DEVICE_LOST)) {
            self.lost.store(true, Ordering::Release);
        }
        #[cfg(test)]
        self.warmed.fetch_add(1, Ordering::AcqRel);
        made
    }

    fn call(
        self: &Arc<Self>,
        info: vk::GraphicsPipelineCreateInfo<'_>,
        cache: vk::PipelineCache,
        _warm: bool,
    ) -> Result<Made> {
        #[cfg(test)]
        let began = self.calls.begin();
        #[cfg(test)]
        let started = std::time::Instant::now();
        // SAFETY: Checked pipeline layout, formats and shader entries belong to this device,
        // which outlives every holder of this compiler.
        let raw = unsafe {
            match self.raw.create_graphics_pipelines(cache, &[info], None) {
                Ok(p) => Ok(p[0]),
                Err((partial, error)) => {
                    for p in partial {
                        self.raw.destroy_pipeline(p, None);
                    }
                    Err(error)
                }
            }
        };
        #[cfg(test)]
        let nanos = started.elapsed().as_nanos() as u64;
        #[cfg(test)]
        self.nanos
            .fetch_add(if _warm { 0 } else { nanos }, Ordering::Relaxed);
        #[cfg(test)]
        self.calls.end(began, nanos, _warm);
        let raw = raw?;
        #[cfg(test)]
        self.live[usize::from(_warm)].fetch_add(1, Ordering::AcqRel);
        Ok(Made {
            raw,
            by: self.clone(),
            #[cfg(test)]
            warm: _warm,
        })
    }

    /// Holds a compilation to its dealt turn: the second waits here until the first returns.
    #[cfg(test)]
    pub fn turn(&self, turn: Turn) -> Returned<'_> {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while turn == Turn::Second && !self.first.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < until, "no first compilation");
            std::thread::yield_now();
        }
        Returned((turn == Turn::First).then_some(&self.first))
    }
}

impl Context {
    /// The device's compiler, for a batch that begins: each batch deals its own turns.
    pub fn compiler(&self) -> Arc<Compiler> {
        #[cfg(test)]
        {
            let no_cache = self.trace.borrow().no_cache;
            self.compiler.no_cache.store(no_cache, Ordering::Relaxed);
            self.compiler.first.store(false, Ordering::Release);
        }
        self.compiler.clone()
    }

    /// What the next pipeline's creation is dealt, in command order on the calling thread.
    pub fn deal_pipeline(&self) -> Dealt {
        #[cfg(test)]
        {
            let dealt = self.trace.borrow_mut().pipeline();
            if let Some(dealt) = dealt {
                if dealt.fault.is_some() || dealt.panics {
                    crate::trace::injected();
                }
                return dealt;
            }
        }
        Dealt {
            fault: self.inject(Point::Pipeline).err(),
            #[cfg(test)]
            panics: false,
            #[cfg(test)]
            feedback: None,
            #[cfg(test)]
            turn: Turn::Free,
        }
    }

    /// Whether a warming call, on this thread or a kept one, reported the device lost.
    pub fn warming_lost(&self) -> bool {
        self.compiler.lost.load(Ordering::Acquire)
    }

    /// Deals the device's `nth` warming call, from one, a result in place of the driver's.
    #[cfg(all(test, feature = "corpus"))]
    pub fn deal_warming(&self, nth: u64, result: vk::Result) {
        crate::trace::injected();
        self.compiler.warming.lock().unwrap().1.push((nth, result));
    }

    /// Warming calls that have returned, made or dealt.
    #[cfg(all(test, feature = "corpus"))]
    pub fn warming_calls(&self) -> u64 {
        self.compiler.warmed.load(Ordering::Acquire)
    }

    /// A scripted refusal to start the next compilation thread, as an exhausted host refuses.
    pub fn spawn_fault(&self) -> std::io::Result<()> {
        #[cfg(test)]
        if self.trace.borrow_mut().spawn() {
            crate::trace::injected();
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }

    /// Takes a made pipeline for the device, on its thread.
    pub fn own_pipeline(self: &Rc<Self>, mut made: Made) -> Owned<vk::Pipeline> {
        let raw = std::mem::replace(&mut made.raw, vk::Pipeline::null());
        Owned::new(raw, self)
    }

    /// Creates an executor-owned pre-rotation pipeline cleanly on the device thread.
    pub fn create_rotate_pipeline(
        self: &Rc<Self>,
        info: &vk::GraphicsPipelineCreateInfo<'_>,
    ) -> Result<Owned<vk::Pipeline>> {
        self.inject(Point::Pipeline)?;
        // SAFETY: Shader stages, layout, render pass/rendering format belong to this live device.
        let raw = unsafe {
            match self
                .raw
                .create_graphics_pipelines(self.cache, std::slice::from_ref(info), None)
            {
                Ok(p) => Ok(p[0]),
                Err((partial, error)) => {
                    for p in partial {
                        self.raw.destroy_pipeline(p, None);
                    }
                    Err(error)
                }
            }
        }?;
        #[cfg(test)]
        self.compiler.live[0].fetch_add(1, Ordering::AcqRel);
        Ok(Owned::new(raw, self))
    }

    /// A pipeline the device owned is destroyed.
    #[cfg(test)]
    pub(super) fn released_pipeline(&self) {
        self.compiler.live[0].fetch_sub(1, Ordering::AcqRel);
    }

    /// Pipelines the driver has made on this device and nothing has destroyed.
    #[cfg(all(test, feature = "corpus"))]
    pub fn live_pipelines(&self) -> i64 {
        self.compiler.live[0].load(Ordering::Acquire)
    }

    /// The time this device's pipeline-creating native calls have taken, over every thread.
    #[cfg(all(test, feature = "corpus"))]
    pub fn pipeline_call_ms(&self) -> f64 {
        self.compiler.nanos.load(Ordering::Relaxed) as f64 / 1e6
    }

    /// Each native pipeline call this device has made, in the order they returned.
    #[cfg(all(test, feature = "corpus"))]
    pub fn pipeline_calls(&self) -> Vec<Call> {
        self.compiler.calls.made.lock().unwrap().clone()
    }

    /// Holds each native pipeline call that has begun until `count` are in flight, for at
    /// most `wait`.
    #[cfg(all(test, feature = "corpus"))]
    pub fn meet_pipeline_calls(&self, count: usize, wait: std::time::Duration) {
        let meet = &self.compiler.calls.meet;
        meet.0.store(count, Ordering::Relaxed);
        meet.1.store(wait.as_millis() as u64, Ordering::Relaxed);
    }

    /// The cache's bytes, which begin with the driver's header; or, where they are more than
    /// `limit`, only their count: the driver is asked for the count first, and nothing is
    /// allocated for a cache past the limit.
    pub fn cache_data(&self, limit: usize) -> Result<std::result::Result<Vec<u8>, usize>> {
        let read = self.raw.fp_v1_0().get_pipeline_cache_data;
        let mut size = 0;
        // SAFETY: The cache lives as long as this device, and reading it takes no lock of ours.
        // No pipeline is being created, so the driver fills the count it gave, in a buffer of
        // that capacity.
        unsafe {
            read(
                self.raw.handle(),
                self.cache,
                &mut size,
                std::ptr::null_mut(),
            )
            .result()?;
            if size > limit {
                return Ok(Err(size));
            }
            let mut bytes = Vec::<u8>::with_capacity(size);
            read(
                self.raw.handle(),
                self.cache,
                &mut size,
                bytes.as_mut_ptr().cast(),
            )
            .result()?;
            bytes.set_len(size);
            Ok(Ok(bytes))
        }
    }
}
