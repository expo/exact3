//! One session's wgpu executor, with optional browser canvas presentation.
#![forbid(unsafe_code)]
#[cfg(target_arch = "wasm32")]
mod browser;
mod convert;
mod execute;
mod submit;
mod surfaces;
mod upload;
#[cfg(not(target_arch = "wasm32"))]
mod window;
use exact_gpu_device::*;
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::{Arc, mpsc},
    task::{Context, Poll, Waker},
};
use upload::UploadBelt;
#[cfg(not(target_arch = "wasm32"))]
pub use window::{Presented, WindowColor, WindowSurface, Windows, find_adapter};

#[derive(Clone)]
pub(crate) struct ReplySender {
    tx: mpsc::Sender<Reply>,
    unread: Arc<std::sync::atomic::AtomicUsize>,
}

impl ReplySender {
    pub(crate) fn send(&self, reply: Reply) {
        self.unread
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        if self.tx.send(reply).is_err() {
            self.unread
                .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        }
    }
}

type ErrorFuture = Pin<Box<dyn Future<Output = Option<wgpu::Error>>>>;
#[cfg(not(target_arch = "wasm32"))]
type ShaderOrigin<'a> = dyn Fn(&str) -> Option<(&'static str, usize)> + 'a;
#[derive(Default)]
struct Resources {
    buffers: BTreeMap<u32, wgpu::Buffer>,
    textures: BTreeMap<u32, (wgpu::Texture, TextureDesc)>,
    views: BTreeMap<u32, wgpu::TextureView>,
    samplers: BTreeMap<u32, wgpu::Sampler>,
    shaders: BTreeMap<u32, wgpu::ShaderModule>,
    layouts: BTreeMap<u32, wgpu::BindGroupLayout>,
    groups: BTreeMap<u32, wgpu::BindGroup>,
    pipeline_layouts: BTreeMap<u32, wgpu::PipelineLayout>,
    pipelines: BTreeMap<u32, wgpu::RenderPipeline>,
    compute_pipelines: BTreeMap<u32, wgpu::ComputePipeline>,
}
/// Interim WGSL source and the reflection produced by the shader bake.
#[cfg(not(target_arch = "wasm32"))]
pub struct WgpuShaderSource {
    pub wgsl: String,
    pub reflection: ShaderReflection,
}

/// Executes validated frames; poll uses PollType::Poll and never waits for GPU completion.
/// Requests fail if any requested capability is unavailable. Recovery is explicit.
/// On wasm32, poll drives creation scopes and queued submissions on later browser turns.
pub struct WgpuDevice {
    instance: wgpu::Instance,
    #[cfg(not(target_arch = "wasm32"))]
    physical: wgpu::Adapter,
    raw: wgpu::Device,
    queue: wgpu::Queue,
    adapter: wgpu::AdapterInfo,
    table: ResourceTable,
    #[cfg(not(target_arch = "wasm32"))]
    shader_sources: Option<BTreeMap<ShaderKey, String>>,
    resources: Resources,
    replies: Vec<Reply>,
    tx: ReplySender,
    rx: mpsc::Receiver<Reply>,
    unread: Arc<std::sync::atomic::AtomicUsize>,
    errors: Vec<(SubmissionId, u32, ErrorFuture)>,
    staged: Option<submit::Staged>,
    waiting: VecDeque<(SubmissionId, Frame)>,
    current: SubmissionId,
    uploads: UploadBelt,
    #[cfg(test)]
    defer_scopes: bool,
    #[cfg(test)]
    leak_refused: bool,
    #[cfg(test)]
    wrong_identity: bool,
    #[cfg(test)]
    reuse_generation: bool,
    #[cfg(test)]
    limit_create_by_readback: bool,
    loss_signal: Arc<std::sync::atomic::AtomicBool>,
    surfaces: BTreeMap<SurfaceId, (surfaces::Target, Size)>,
    readbacks: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(debug_assertions)]
    reverse_queue: bool,
    /// Seeded: 1 writes every layer into layer zero; 2 views an array as a plain texture.
    #[cfg(debug_assertions)]
    seed_layers: u8,
    #[cfg(debug_assertions)]
    seed_bias: bool,
    #[cfg(debug_assertions)]
    fail_recovery: bool,
    lost: bool,
    simulated: bool,
    presented: Option<Handle<Texture>>,
    #[cfg(not(target_arch = "wasm32"))]
    windows: BTreeMap<SurfaceId, window::Window>,
    #[cfg(not(target_arch = "wasm32"))]
    window_colors: BTreeMap<SurfaceId, window::WindowColor>,
    #[cfg(not(target_arch = "wasm32"))]
    window_latencies: BTreeMap<SurfaceId, u32>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    test_windows: std::collections::BTreeSet<SurfaceId>,
    #[cfg(debug_assertions)]
    uploaded: u64,
    #[cfg(debug_assertions)]
    pass_submits: u64,
    #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
    parallel_pipeline_batches: u64,
    #[cfg(debug_assertions)]
    seed_unbatched_passes: bool,
    #[cfg(debug_assertions)]
    seed_drop_timestamps: bool,
    #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
    seed_serial_pipelines: bool,
}
impl WgpuDevice {
    /// Requests one headless adapter and exactly the requested capabilities; absence is an error.
    pub async fn new(requested: Capabilities) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        Self::on(instance, None, requested, false).await
    }
    /// Opens the offscreen comparison executor with the experimental wire choices enabled.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn new_native_comparison(requested: Capabilities) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        Self::on(instance, None, requested, true).await
    }
    /// A device on `instance`, whose adapter can present to `compatible` when given.
    async fn on(
        instance: wgpu::Instance,
        compatible: Option<&wgpu::Surface<'static>>,
        requested: Capabilities,
        _native_comparison: bool,
    ) -> Result<Self, String> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: compatible,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("no adapter; fix: install a GPU driver: {e}"))?;
        #[cfg(not(target_arch = "wasm32"))]
        let features = if _native_comparison {
            comparison_features(requested, &adapter)?
        } else {
            convert::features(requested, adapter.features())?
        };
        #[cfg(target_arch = "wasm32")]
        let features = convert::features(requested, adapter.features())?;
        let (raw, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features: features,
                // WebGPU's defaults, lowered only where the adapter grants
                // less: the iOS Simulator's Metal has 15 inter-stage variables.
                required_limits: wgpu::Limits {
                    max_inter_stage_shader_variables: wgpu::Limits::default()
                        .max_inter_stage_shader_variables
                        .min(adapter.limits().max_inter_stage_shader_variables),
                    ..Default::default()
                },
                ..Default::default()
            })
            .await
            .map_err(|e| format!("device request refused; fix: lower requirements: {e}"))?;
        let (raw_tx, rx) = mpsc::channel();
        let unread = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let tx = ReplySender {
            tx: raw_tx,
            unread: unread.clone(),
        };
        let mut out = Self {
            instance,
            #[cfg(not(target_arch = "wasm32"))]
            physical: adapter.clone(),
            raw,
            queue,
            adapter: adapter.get_info(),
            table: ResourceTable::new(1, requested),
            #[cfg(not(target_arch = "wasm32"))]
            shader_sources: _native_comparison.then(BTreeMap::new),
            resources: Resources::default(),
            replies: vec![],
            tx,
            rx,
            unread,
            errors: vec![],
            staged: None,
            waiting: VecDeque::new(),
            current: SubmissionId(0),
            uploads: UploadBelt::new(),
            #[cfg(test)]
            defer_scopes: false,
            #[cfg(test)]
            leak_refused: false,
            #[cfg(test)]
            wrong_identity: false,
            #[cfg(test)]
            reuse_generation: false,
            #[cfg(test)]
            limit_create_by_readback: false,
            loss_signal: Arc::default(),
            surfaces: BTreeMap::new(),
            readbacks: Arc::default(),
            #[cfg(debug_assertions)]
            reverse_queue: false,
            #[cfg(debug_assertions)]
            seed_layers: 0,
            #[cfg(debug_assertions)]
            seed_bias: false,
            #[cfg(debug_assertions)]
            fail_recovery: false,
            lost: false,
            simulated: false,
            presented: None,
            #[cfg(not(target_arch = "wasm32"))]
            windows: BTreeMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            window_colors: BTreeMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            window_latencies: BTreeMap::new(),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            test_windows: std::collections::BTreeSet::new(),
            #[cfg(debug_assertions)]
            uploaded: 0,
            #[cfg(debug_assertions)]
            pass_submits: 0,
            #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
            parallel_pipeline_batches: 0,
            #[cfg(debug_assertions)]
            seed_unbatched_passes: false,
            #[cfg(debug_assertions)]
            seed_drop_timestamps: false,
            #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
            seed_serial_pipelines: false,
        };
        let identity = out.adapter_identity();
        out.table = out.table.with_adapter(identity);
        out.callbacks();
        Ok(out)
    }
    /// Registers source and reflection together for subsequent baked shader commands.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn register_shaders(&mut self, entries: Vec<WgpuShaderSource>) -> Result<(), String> {
        let sources = self
            .shader_sources
            .as_mut()
            .ok_or("baked shader registration requires a native comparison device")?;
        for entry in entries {
            sources.insert(entry.reflection.key, entry.wgsl);
        }
        Ok(())
    }
    fn callbacks(&mut self) {
        let tx = self.tx.clone();
        let generation = self.table.generation;
        let signal = self.loss_signal.clone();
        self.raw.set_device_lost_callback(move |_, _| {
            signal.store(true, std::sync::atomic::Ordering::Relaxed);
            tx.send(Reply {
                submission: SubmissionId(0),
                generation,
                body: ReplyBody::DeviceLost { generation },
            });
        });
        let tx = self.tx.clone();
        self.raw.on_uncaptured_error(Arc::new(move |error| {
            tx.send(Reply {
                submission: SubmissionId(0),
                generation,
                body: ReplyBody::Fault {
                    command_index: None,
                    reason: format!(
                        "device error: {error}; fix: repair shared validation or recover the device"
                    ),
                },
            });
        }));
    }
    fn reply(&mut self, body: ReplyBody) {
        let submission = self.current;
        #[cfg(test)]
        let submission = if self.wrong_identity {
            SubmissionId(0)
        } else {
            submission
        };
        self.replies.push(Reply {
            submission,
            generation: self.generation(),
            body,
        });
    }
    /// Development-only count at the belt's buffer allocation site.
    #[cfg(debug_assertions)]
    pub fn staging_allocations(&self) -> u64 {
        self.uploads.stats.allocations
    }
    /// Development-only count of command encoders submitted for render and compute passes.
    #[cfg(debug_assertions)]
    pub fn pass_submits(&self) -> u64 {
        self.pass_submits
    }
    /// Development-only count of multi-pipeline batches compiled concurrently.
    #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
    pub fn parallel_pipeline_batches(&self) -> u64 {
        self.parallel_pipeline_batches
    }
    /// Development-only count of command encoders created for buffer uploads.
    #[cfg(debug_assertions)]
    pub fn upload_encoders(&self) -> u64 {
        self.uploads.stats.encoders
    }
    /// Development-only count of queue submissions made for buffer uploads.
    #[cfg(debug_assertions)]
    pub fn upload_submissions(&self) -> u64 {
        self.uploads.stats.submissions
    }
    /// Development-only snapshot of retained upload belt capacity: `(chunks, staged_cap, ops_cap)`.
    #[cfg(debug_assertions)]
    pub fn belt_retained(&mut self) -> (usize, usize, usize) {
        self.uploads.retained()
    }
    /// Stable backend tags: Vulkan 1, Metal 2, Direct3D 12 3, browser WebGPU 4.
    pub fn adapter_identity(&self) -> AdapterIdentity {
        AdapterIdentity {
            backend: match self.adapter.backend {
                wgpu::Backend::Vulkan => 1,
                wgpu::Backend::Metal => 2,
                wgpu::Backend::Dx12 => 3,
                wgpu::Backend::BrowserWebGpu => 4,
                _ => 0,
            },
            vendor: self.adapter.vendor,
            device: self.adapter.device,
        }
    }
    pub fn adapter(&self) -> &wgpu::AdapterInfo {
        &self.adapter
    }
    /// The last surface target; a browser canvas also receives its contents without readback.
    pub fn presented(&self) -> Option<Handle<Texture>> {
        self.presented
    }
    /// Development-only count at the actual upload calls; release has no counter.
    #[cfg(debug_assertions)]
    pub fn uploaded_bytes(&self) -> u64 {
        self.uploaded + self.uploads.stats.written
    }
    /// True while replies, staged submissions, validation scopes, upload maps or readbacks need polling.
    pub fn pending(&self) -> bool {
        !self.replies.is_empty()
            || self.staged.is_some()
            || !self.waiting.is_empty()
            || !self.errors.is_empty()
            || self.uploads.pending()
            || self.readbacks.load(std::sync::atomic::Ordering::Acquire) != 0
            || self.unread.load(std::sync::atomic::Ordering::Acquire) != 0
    }
    #[cfg(debug_assertions)]
    pub fn seed_excess_upload(&mut self, enabled: bool) {
        self.uploads.stats.excess = enabled;
    }
    #[cfg(debug_assertions)]
    pub fn seed_unpacked_upload(&mut self, enabled: bool) {
        self.uploads.stats.unpacked = enabled;
    }
    #[cfg(debug_assertions)]
    pub fn seed_keep_upload_belt(&mut self, enabled: bool) {
        self.uploads.stats.keep_all = enabled;
    }
    #[cfg(debug_assertions)]
    pub fn seed_layers(&mut self, seed: u8) {
        self.seed_layers = seed;
    }
    #[cfg(debug_assertions)]
    pub fn seed_depth_bias(&mut self) {
        self.seed_bias = true;
    }
    #[cfg(debug_assertions)]
    pub fn seed_queue_order(&mut self) {
        self.reverse_queue = true;
    }
    #[cfg(debug_assertions)]
    pub fn fail_recovery_once(&mut self) {
        self.fail_recovery = true;
    }
    #[cfg(debug_assertions)]
    pub fn seed_unbatched_passes(&mut self, enabled: bool) {
        self.seed_unbatched_passes = enabled;
    }
    #[cfg(debug_assertions)]
    pub fn seed_drop_timestamps(&mut self, enabled: bool) {
        self.seed_drop_timestamps = enabled;
    }
    #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
    pub fn seed_serial_pipelines(&mut self, enabled: bool) {
        self.seed_serial_pipelines = enabled;
    }
    /// Ends the generation without destroying the physical device, for host recovery checks.
    pub fn simulate_loss(&mut self) {
        if !self.lost {
            self.lost = true;
            self.simulated = true;
            self.resources = Resources::default();
            self.presented = None;
            self.errors.clear();
            self.cancel_pending();
            self.replies.push(Reply {
                submission: SubmissionId(0),
                generation: self.generation(),
                body: ReplyBody::DeviceLost {
                    generation: self.generation(),
                },
            });
        }
    }
    /// Recovers a simulated loss; a physical loss requires recover_device instead.
    pub fn recover(&mut self) -> Result<(), String> {
        if !self.lost || !self.simulated {
            return Err("illegal recovery; fix: simulate loss first, or use recover_device for physical loss".into());
        }
        self.next_generation()?;
        self.callbacks();
        Ok(())
    }
    /// Replaces a physically lost device and preserves the increasing generation.
    pub async fn recover_device(&mut self) -> Result<(), String> {
        if !self.lost {
            return Err("device is not lost; fix: recover only after DeviceLost".into());
        }
        let generation = self
            .generation()
            .checked_add(1)
            .ok_or("generation exhausted; fix: create a session")?;
        #[cfg(not(target_arch = "wasm32"))]
        let compatible = self.a_window();
        #[cfg(target_arch = "wasm32")]
        let compatible = None;
        #[cfg(not(target_arch = "wasm32"))]
        let native_comparison = self.shader_sources.is_some();
        #[cfg(target_arch = "wasm32")]
        let native_comparison = false;
        let mut next = Self::on(
            self.instance.clone(),
            compatible,
            self.capabilities(),
            native_comparison,
        )
        .await?;
        #[cfg(debug_assertions)]
        if std::mem::take(&mut self.fail_recovery) {
            return Err("forced recovery failure; fix: retry recovery on this session".into());
        }
        #[cfg(target_arch = "wasm32")]
        for (target, size) in self.surfaces.values() {
            next.configure(target, *size).await?;
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.hand_windows(&mut next)?;
        next.surfaces = std::mem::take(&mut self.surfaces);
        for surface in next.surfaces.keys() {
            next.table.attach(*surface);
        }
        next.table.generation = generation;
        #[cfg(not(target_arch = "wasm32"))]
        {
            next.shader_sources = std::mem::take(&mut self.shader_sources);
        }
        next.callbacks();
        *self = next;
        Ok(())
    }
    fn next_generation(&mut self) -> Result<(), String> {
        let generation = self
            .generation()
            .checked_add(1)
            .ok_or("generation exhausted; fix: create a session")?;
        #[cfg(test)]
        let generation = if self.reuse_generation {
            generation - 1
        } else {
            generation
        };
        self.table = ResourceTable::new(generation, self.capabilities())
            .with_adapter(self.adapter_identity());
        for surface in self.surfaces.keys() {
            self.table.attach(*surface);
        }
        self.resources = Resources::default();
        self.uploads = UploadBelt::new();
        self.loss_signal = Arc::default();
        self.lost = false;
        self.simulated = false;
        self.presented = None;
        Ok(())
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn comparison_features(
    requested: Capabilities,
    adapter: &wgpu::Adapter,
) -> Result<wgpu::Features, String> {
    let extra = Capabilities::BASE_INSTANCE | Capabilities::SAMPLE_COUNT_TWO;
    let mut features = convert::features(Capabilities(requested.0 & !extra.0), adapter.features())?;
    if requested.has(Capability::SampleCountTwo) {
        let rgba = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba8Unorm);
        let depth = adapter.get_texture_format_features(wgpu::TextureFormat::Depth32Float);
        if !adapter
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
            || !rgba
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
            || !rgba.flags.sample_count_supported(2)
            || !depth.flags.sample_count_supported(2)
        {
            return Err(
                "unavailable capability SampleCountTwo; fix: request one or four samples".into(),
            );
        }
        features |= wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
    }
    Ok(features)
}
impl Device for WgpuDevice {
    fn compiles_source(&self) -> bool {
        true
    }
    fn capabilities(&self) -> Capabilities {
        self.table.capabilities
    }
    fn generation(&self) -> u32 {
        self.table.generation
    }
    fn submit(&mut self, submission: SubmissionId, frame: &Frame) {
        if cfg!(target_arch = "wasm32")
            && self.loss_signal.load(std::sync::atomic::Ordering::Relaxed)
        {
            self.current = submission;
            self.reply(ReplyBody::Refused(Refusal {
                command_index: 0,
                reason: "device lost; fix: recover and rebuild resources".into(),
            }));
            return;
        }
        self.start(
            submission,
            frame,
            #[cfg(not(target_arch = "wasm32"))]
            &|_| None,
        );
    }
    fn poll(&mut self) -> Vec<Reply> {
        if let Err(e) = self.raw.poll(wgpu::PollType::Poll) {
            self.reply(ReplyBody::Fault {
                command_index: None,
                reason: format!("device poll: {e}; fix: recover the device"),
            });
        }
        self.uploads.reclaim();
        for reply in self.rx.try_iter().collect::<Vec<_>>() {
            self.unread
                .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            if reply.generation != self.generation() || self.lost {
                continue;
            }
            if matches!(reply.body, ReplyBody::DeviceLost { .. }) {
                self.lost = true;
                self.resources = Resources::default();
                self.presented = None;
                self.cancel_pending();
            }
            self.replies.push(reply);
        }
        self.advance();
        let generation = self.generation();
        let mut cx = Context::from_waker(Waker::noop());
        self.errors.retain_mut(|(submission,index,future)| match future.as_mut().poll(&mut cx) {
            Poll::Pending=>true,
            Poll::Ready(error)=>{
                if let Some(e)=error { self.replies.push(Reply {submission:*submission,generation,body:ReplyBody::Fault {command_index:Some(*index),reason:format!("wgpu execution: {e}; fix: extend shared validation for this command")}}); }
                false
            }
        });
        std::mem::take(&mut self.replies)
    }
}
#[cfg(test)]
mod checks;
