//! Executor-neutral, bounded image work with observable cancellation and publication decisions
//! (LLP 1198 D1; migrated from exact2 `9c0431fd5:vendor/ibex/crates/ibex2/src/stdlib/fs_image.rs`).

use exact_fs::{admit, AppDirectories, FsError, RESULT_LIMIT};
use exact_grants::{GrantSet, Operation};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};

pub const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
pub const TRIAL_BUDGET: Duration = Duration::from_secs(20);
pub const MAX_ERROR_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompressedImage {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub report: Option<String>,
    pub extension: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImageFile {
    pub width: u32,
    pub height: u32,
    pub size: u64,
    pub path: Option<String>,
    pub report: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageFormat {
    #[default]
    Jpeg,
    Png,
}

#[derive(Debug, Clone, Default)]
pub struct ImageRequest {
    pub max_dimension: u32,
    pub max_bytes: Option<u64>,
    pub format: ImageFormat,
    pub options: Option<Arc<str>>,
    pub transform: bool,
}

impl ImageRequest {
    pub fn call(&self) -> &'static str {
        if self.transform {
            "transformImage"
        } else {
            "compressImage"
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CodecLimits {
    pub max_pixels: u64,
    pub max_scratch_bytes: u64,
}

pub trait ImageCodec: Send + Sync {
    fn limits(&self) -> CodecLimits;
    fn encode(
        &self,
        source: &[u8],
        request: ImageRequest,
        control: &WorkControl,
    ) -> Result<CompressedImage, FsError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkLimits {
    pub workers: usize,
    pub completions: usize,
    pub max_job_bytes: u64,
    pub max_output_bytes: u64,
    pub max_dimension: u32,
}

impl Default for WorkLimits {
    fn default() -> Self {
        Self {
            workers: 4,
            completions: 16,
            max_job_bytes: 256 << 20,
            max_output_bytes: 64 << 20,
            max_dimension: 16_384,
        }
    }
}

#[derive(Clone)]
pub struct ImageService {
    pub(crate) codec: Arc<dyn ImageCodec>,
    pub(crate) limits: WorkLimits,
    codec_limits: CodecLimits,
}

impl ImageService {
    pub fn new(codec: Arc<dyn ImageCodec>, limits: WorkLimits) -> Result<Self, FsError> {
        let codec_limits = codec.limits();
        if limits.workers == 0
            || limits.completions == 0
            || limits.max_dimension == 0
            || limits.max_output_bytes == 0
            || codec_limits.max_pixels == 0
            || codec_limits.max_scratch_bytes == 0
            || MAX_SOURCE_BYTES
                .checked_add(codec_limits.max_scratch_bytes)
                .and_then(|n| n.checked_add(limits.max_output_bytes))
                .is_none_or(|n| n > limits.max_job_bytes)
        {
            return Err(FsError::InvalidArgument("invalid image work limits".into()));
        }
        Ok(Self {
            codec,
            limits,
            codec_limits,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WorkId {
    pub generation: u64,
    pub sequence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkState {
    Queued,
    Running,
    CommitStarted,
    Settled,
    Abandoned,
}

pub type WorkOutcome = Result<ImageFile, FsError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelResult {
    Abandoned,
    CommitStarted,
    Settled(WorkOutcome),
}

struct Record {
    state: WorkState,
    outcome: Option<WorkOutcome>,
}

struct Work {
    id: WorkId,
    record: Mutex<Record>,
    registry: Weak<Registry>,
}

#[derive(Clone)]
pub struct WorkHandle(Arc<Work>);

impl WorkHandle {
    pub fn id(&self) -> WorkId {
        self.0.id
    }

    pub fn state(&self) -> WorkState {
        self.0
            .record
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .state
    }

    pub fn cancel(&self) -> CancelResult {
        let mut record = self.0.record.lock().unwrap_or_else(|e| e.into_inner());
        match record.state {
            WorkState::Queued | WorkState::Running => {
                record.state = WorkState::Abandoned;
                record.outcome = Some(Err(failed("abandoned")));
                CancelResult::Abandoned
            }
            WorkState::Abandoned => CancelResult::Abandoned,
            WorkState::CommitStarted => CancelResult::CommitStarted,
            WorkState::Settled => {
                CancelResult::Settled(record.outcome.clone().expect("settled outcome"))
            }
        }
    }

    pub fn take_outcome(&self) -> Option<WorkOutcome> {
        let outcome = self
            .0
            .record
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .outcome
            .clone();
        if outcome.is_some() {
            self.discard();
        }
        outcome
    }

    pub fn discard(&self) {
        if let Some(registry) = self.0.registry.upgrade() {
            let mut state = registry.state.lock().unwrap_or_else(|e| e.into_inner());
            let (charged, retired) = match state.work.get_mut(&self.id().sequence) {
                Some(entry) => {
                    let charged = entry.completion;
                    entry.completion = false;
                    (charged, !entry.worker)
                }
                None => (false, false),
            };
            if charged {
                state.completions -= 1;
            }
            let removed = if retired {
                state.work.remove(&self.id().sequence)
            } else {
                None
            };
            drop(state);
            drop(removed);
        }
    }

    fn start(&self) -> bool {
        let mut record = self.0.record.lock().unwrap_or_else(|e| e.into_inner());
        if record.state != WorkState::Queued {
            return false;
        }
        record.state = WorkState::Running;
        true
    }

    fn reserve_commit(&self, deadline: Instant) -> bool {
        let mut record = self.0.record.lock().unwrap_or_else(|e| e.into_inner());
        if record.state != WorkState::Running {
            return false;
        }
        if Instant::now() >= deadline {
            record.state = WorkState::Abandoned;
            record.outcome = Some(Err(failed("timeout: deadline expired before publication")));
            return false;
        }
        record.state = WorkState::CommitStarted;
        true
    }

    fn settle(&self, outcome: WorkOutcome) -> WorkOutcome {
        let mut record = self.0.record.lock().unwrap_or_else(|e| e.into_inner());
        if record.state == WorkState::Abandoned {
            return record.outcome.clone().expect("abandoned outcome");
        }
        record.state = WorkState::Settled;
        record.outcome = Some(outcome.clone());
        outcome
    }

    fn take_snapshot(&self) -> WorkOutcome {
        self.0
            .record
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .outcome
            .clone()
            .unwrap_or_else(|| Err(failed("work did not start")))
    }
}

struct Registry {
    generation: u64,
    limits: WorkLimits,
    state: Mutex<RegistryState>,
}

struct RegistryState {
    next: u64,
    workers: usize,
    closed: bool,
    completions: usize,
    work: HashMap<u64, Entry>,
}

struct Entry {
    handle: WorkHandle,
    completion: bool,
    worker: bool,
}

static GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct ImageWork(Arc<Registry>);

impl ImageWork {
    pub fn new(limits: WorkLimits) -> Self {
        Self(Arc::new(Registry {
            generation: GENERATION
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .expect("image owner identity exhausted"),
            limits,
            state: Mutex::new(RegistryState {
                next: 1,
                workers: 0,
                completions: 0,
                closed: false,
                work: HashMap::new(),
            }),
        }))
    }

    pub fn outstanding_workers(&self) -> usize {
        self.0
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .workers
    }

    pub fn pending_completions(&self) -> usize {
        self.0
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .completions
    }

    pub fn handles(&self) -> Vec<WorkHandle> {
        self.0
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .work
            .values()
            .map(|entry| entry.handle.clone())
            .collect()
    }

    pub fn close(&self) {
        let handles = {
            let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            state.completions = 0;
            std::mem::take(&mut state.work)
        };
        for (_, entry) in handles {
            entry.handle.cancel();
        }
    }

    fn admit(&self) -> Result<(WorkHandle, Worker), FsError> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed
            || state.workers >= self.0.limits.workers
            || state.completions >= self.0.limits.completions
        {
            return Err(failed("work capacity unavailable"));
        }
        let sequence = state.next;
        state.next = state
            .next
            .checked_add(1)
            .ok_or_else(|| failed("work identity exhausted"))?;
        let handle = WorkHandle(Arc::new(Work {
            id: WorkId {
                generation: self.0.generation,
                sequence,
            },
            record: Mutex::new(Record {
                state: WorkState::Queued,
                outcome: None,
            }),
            registry: Arc::downgrade(&self.0),
        }));
        state.workers += 1;
        state.completions += 1;
        state.work.insert(
            sequence,
            Entry {
                handle: handle.clone(),
                completion: true,
                worker: true,
            },
        );
        Ok((handle, Worker(self.0.clone(), sequence)))
    }
}

struct Worker(Arc<Registry>, u64);

impl Drop for Worker {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.workers -= 1;
        let discarded = state.work.get_mut(&self.1).is_some_and(|entry| {
            entry.worker = false;
            !entry.completion
        });
        let removed = if discarded {
            state.work.remove(&self.1)
        } else {
            None
        };
        drop(state);
        drop(removed);
    }
}

pub struct WorkControl {
    handle: WorkHandle,
    deadline: Instant,
    limits: CodecLimits,
    call: &'static str,
}

impl WorkControl {
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    pub fn limits(&self) -> CodecLimits {
        self.limits
    }

    pub fn canceled(&self) -> bool {
        self.handle.state() == WorkState::Abandoned
    }

    pub fn check(&self) -> Result<(), FsError> {
        if self.canceled() {
            Err(failed_as(self.call, "work abandoned"))
        } else if Instant::now() >= self.deadline {
            Err(failed_as(self.call, "timeout: the trial deadline expired"))
        } else {
            Ok(())
        }
    }
}

pub struct ImageJob {
    handle: WorkHandle,
    service: ImageService,
    directories: Arc<AppDirectories>,
    grants: Arc<GrantSet>,
    from: String,
    to: String,
    request: ImageRequest,
    worker: Option<Worker>,
}

fn failed(detail: &str) -> FsError {
    failed_as("compressImage", detail)
}

fn failed_as(call: &str, detail: &str) -> FsError {
    FsError::failed(format!("{call}: {detail}"))
}

fn source_error(error: FsError, control: &WorkControl, call: &str) -> FsError {
    if error
        .message()
        .and_then(|text| text.strip_prefix("filesystem: "))
        == Some(RESULT_LIMIT)
    {
        failed_as(call, "too-large: the source is over 64 MiB")
    } else if !control.canceled() && Instant::now() >= control.deadline {
        failed_as(call, "timeout: the source read ran past the trial deadline")
    } else {
        error
    }
}

fn bounded_error(error: FsError) -> FsError {
    fn bound(mut text: String) -> String {
        let mut end = MAX_ERROR_BYTES.min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.shrink_to_fit();
        text
    }
    match error {
        FsError::Denied { capability } => FsError::Denied { capability },
        FsError::NotFound(t) => FsError::NotFound(bound(t)),
        FsError::IsDirectory(t) => FsError::IsDirectory(bound(t)),
        FsError::PermissionDenied(t) => FsError::PermissionDenied(bound(t)),
        FsError::Locked(t) => FsError::Locked(bound(t)),
        FsError::OutsideRoot(t) => FsError::OutsideRoot(bound(t)),
        FsError::Unavailable(t) => FsError::Unavailable(bound(t)),
        FsError::InvalidArgument(t) => FsError::InvalidArgument(bound(t)),
        FsError::Io(t) => FsError::Io(bound(t)),
    }
}

impl ImageJob {
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        work: &ImageWork,
        service: Option<&ImageService>,
        directories: Option<Arc<AppDirectories>>,
        grants: Arc<GrantSet>,
        from: &str,
        to: &str,
        mut request: ImageRequest,
    ) -> Result<Self, FsError> {
        let call = request.call();
        let failed = |detail: &str| failed_as(call, detail);
        if from.len() > 32_768 || to.len() > 32_768 {
            return Err(failed("image path exceeds its bound"));
        }
        admit(&grants, &Operation::FsRead { path: from.into() })?;
        admit(&grants, &Operation::FsWrite { path: to.into() })?;
        let service = service.ok_or_else(|| failed("unsupported: no image codec"))?;
        if work.0.limits != service.limits {
            return Err(failed("work registry and codec service limits differ"));
        }
        if request.transform {
            request.max_dimension = service.limits.max_dimension;
            request.max_bytes = Some(service.limits.max_output_bytes);
        }
        if !from.starts_with("app:/") || !to.starts_with("app:/") {
            return Err(failed("requires bounded app:/ paths"));
        }
        if request.max_dimension == 0
            || request.max_dimension > service.limits.max_dimension
            || request
                .max_bytes
                .is_some_and(|n| n == 0 || n > service.limits.max_output_bytes)
            || u64::from(request.max_dimension)
                .checked_mul(u64::from(request.max_dimension))
                .is_none()
        {
            return Err(failed("invalid image dimensions or byte bound"));
        }
        let directories =
            directories.ok_or_else(|| failed("app directories are not configured"))?;
        let (handle, worker) = work.admit()?;
        Ok(Self {
            handle,
            worker: Some(worker),
            service: service.clone(),
            directories,
            grants,
            from: from.into(),
            to: to.into(),
            request,
        })
    }

    pub fn handle(&self) -> WorkHandle {
        self.handle.clone()
    }

    pub fn execute(self) -> WorkOutcome {
        self.execute_with_commit_observer(|_| {})
    }

    pub fn execute_with_commit_observer(self, observer: impl FnOnce(WorkId)) -> WorkOutcome {
        if !self.handle.start() {
            return self.handle.take_snapshot();
        }
        let outcome =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.perform(observer)))
                .unwrap_or_else(|_| Err(failed("image provider or commit observer panicked")));
        self.handle.settle(outcome)
    }

    fn perform(&self, observer: impl FnOnce(WorkId)) -> WorkOutcome {
        let call = self.request.call();
        let failed = |detail: &str| failed_as(call, detail);
        let control = WorkControl {
            handle: self.handle.clone(),
            deadline: Instant::now() + TRIAL_BUDGET,
            limits: self.service.codec_limits,
            call,
        };
        control.check()?;
        let mut target = self.directories.prepare_atomic(&self.grants, &self.to)?;
        let source = self
            .directories
            .read_bounded(&self.grants, &self.from, MAX_SOURCE_BYTES, &|| {
                control.check().is_err()
            })
            .map_err(|error| source_error(error, &control, call))?;
        control.check()?;
        let image = self
            .service
            .codec
            .encode(&source, self.request.clone(), &control)
            .map_err(bounded_error)?;
        drop(source);
        let pixels = u64::from(image.width)
            .checked_mul(u64::from(image.height))
            .ok_or_else(|| failed("invalid codec dimensions"))?;
        if image.width == 0
            || image.height == 0
            || image.width > self.request.max_dimension
            || image.height > self.request.max_dimension
            || pixels > self.service.codec_limits.max_pixels
            || image.bytes.len() as u64
                > self
                    .request
                    .max_bytes
                    .unwrap_or(self.service.limits.max_output_bytes)
        {
            return Err(failed("codec exceeded its output contract"));
        }
        let mut path = self.to.clone();
        if self.request.transform {
            let leaf = path.rsplit('/').next().unwrap_or_default();
            if let (false, Some(extension)) = (leaf.contains('.'), image.extension) {
                path = format!("{path}.{extension}");
                admit(&self.grants, &Operation::FsWrite { path: path.clone() })?;
                target = target.extended(extension);
            }
        }
        if !self.handle.reserve_commit(control.deadline) {
            return Err(failed("abandoned before publication"));
        }
        observer(self.handle.id());
        target.write(&image.bytes)?;
        Ok(ImageFile {
            width: image.width,
            height: image.height,
            size: image.bytes.len() as u64,
            path: self.request.transform.then_some(path),
            report: image.report,
        })
    }
}

impl Drop for ImageJob {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.handle.cancel();
        }
    }
}

#[cfg(all(test, unix))]
#[path = "work_tests.rs"]
mod tests;
