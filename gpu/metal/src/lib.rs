//! Metal executor for baked device frames (LLP 1187).
#![cfg(target_vendor = "apple")]
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
mod archive;
mod ffi;
#[cfg(all(test, target_os = "macos"))]
#[path = "../tests/support/poll_fault.rs"]
mod poll_fault;
mod render;
mod resources;
mod surface;
#[cfg(all(test, target_os = "macos", debug_assertions))]
mod tests;
mod transfer;
mod validate;
use exact_gpu_device::*;
use exact_gpu_manifest::*;
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_metal::*;
use resources::*;
use std::{
    collections::{BTreeMap, VecDeque},
    panic::AssertUnwindSafe,
};
pub use surface::{MetalSurface, MetalSurfaceConfig};
use transfer::Transfers;

type Obj<T> = Retained<ProtocolObject<T>>;
type Encoder = ProtocolObject<dyn MTLRenderCommandEncoder>;
type Libraries = BTreeMap<(ShaderKey, [u8; 32]), (BakedMetalVariant, Obj<dyn MTLLibrary>)>;
const SOURCE_SHADER_REFUSAL: &str =
    "WGSL shader refused on native executor; fix: run exact-gpu-bake";

macro_rules! counters {
    ($($field:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct MetalCounters {
            $(#[cfg(debug_assertions)] pub $field: u64,)+
        }
        impl MetalCounters {
            #[cfg(debug_assertions)]
            fn since(self, before: Self) -> Self {
                Self { $($field: self.$field - before.$field,)+ }
            }
            $(fn $field(&mut self, _increment:u64) {
                #[cfg(debug_assertions)]
                { self.$field += _increment; }
            })+
        }
    };
}
counters!(
    command_buffers_created,
    command_buffers_committed,
    encoders_opened,
    draws,
    bind_group_lookups,
    pipeline_sets,
    resource_binds,
    size_uploads,
    allocations,
    staging_allocations,
    upload_bytes_logical,
    pipelines_created,
    presents,
    presents_skipped,
    present_scan_commands,
    events_signaled,
    objects_retired,
);
/// Counts from the last submit. Retirement during a later poll stays in the device totals.
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetalFrameRecord {
    pub calls: MetalCounters,
    pub encoders_before_first_drawable: Option<u64>,
}
struct InFlight {
    serial: u64,
    submission: SubmissionId,
    cmd: Obj<dyn MTLCommandBuffer>,
    transfers: Transfers,
}
pub struct MetalDevice {
    raw: Obj<dyn MTLDevice>,
    adapter: AdapterIdentity,
    queue: Obj<dyn MTLCommandQueue>,
    event: Obj<dyn MTLSharedEvent>,
    zeros: Obj<dyn MTLBuffer>,
    table: ResourceTable,
    resources: Map,
    shaders: Libraries,
    archive: Option<archive::Archive>,
    layers: BTreeMap<SurfaceId, MetalSurface>,
    serial: u64,
    flight: VecDeque<InFlight>,
    retired: VecDeque<(u64, Object)>,
    belt: transfer::Belt,
    lost: bool,
    failed_encoding: Option<ffi::FailedEncoding>,
    replies: Vec<Reply>,
    count: MetalCounters,
    max_buffer: u64,
    max_dimension: u32,
    #[cfg(debug_assertions)]
    frame_record: MetalFrameRecord,
    #[cfg(debug_assertions)]
    hold: Option<u64>,
    #[cfg(debug_assertions)]
    fail_allocation: Option<usize>,
    #[cfg(debug_assertions)]
    staged_probe: Option<objc2::rc::Weak<ProtocolObject<dyn MTLBuffer>>>,
    #[cfg(all(test, target_os = "macos", debug_assertions))]
    seed: tests::Seed,
    // Encoding and release belong to the session's GPU thread.
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl MetalDevice {
    pub fn new(requested: Capabilities) -> Result<Self, String> {
        ffi::native("create device", || {
            if !objc2::available!(macos = 14.0, ios = 17.0, tvos = 17.0, visionos = 1.0, ..) {
                return Err("Metal executor requires GPU family and shared event support".into());
            }
            let raw = MTLCreateSystemDefaultDevice().ok_or("no default Metal device")?;
            if !raw.supportsTextureSampleCount(4) {
                return Err("Metal device lacks baseline four-sample textures".into());
            }
            let apple = raw.supportsFamily(MTLGPUFamily::Apple1);
            let base =
                raw.supportsFamily(MTLGPUFamily::Apple3) || raw.supportsFamily(MTLGPUFamily::Mac2);
            let mut supported = Capabilities::default();
            for (caps, available) in [
                (
                    Capabilities::BASE_INSTANCE | Capabilities::INDIRECT_FIRST_INSTANCE,
                    base,
                ),
                (
                    Capabilities::TRANSIENT_ATTACHMENTS,
                    apple && !cfg!(target_env = "sim"),
                ),
                (
                    Capabilities::SAMPLE_COUNT_TWO,
                    raw.supportsTextureSampleCount(2),
                ),
                (
                    Capabilities::SHADER_F16,
                    apple || raw.supportsFamily(MTLGPUFamily::Mac2),
                ),
            ] {
                if available {
                    supported = supported | caps;
                }
            }
            if !supported.contains(requested) {
                return Err(format!(
                    "unavailable Metal capabilities {:#x}; fix: lower requirements",
                    requested.0 & !supported.0
                ));
            }
            let queue = raw
                .newCommandQueue()
                .ok_or("Metal command queue unavailable")?;
            let event = raw
                .newSharedEvent()
                .ok_or("Metal shared event unavailable")?;
            let zeros = transfer::shared(&raw, 256 << 10)?;
            ffi::zero(&zeros)?;
            let max_buffer = raw.maxBufferLength() as u64;
            let max_dimension = if base { 16384 } else { 8192 };
            let adapter = identity(&raw);
            let table = ResourceTable::new(1, requested).with_adapter(adapter.clone());
            Ok(Self {
                raw,
                adapter,
                queue,
                event,
                zeros,
                table,
                max_buffer,
                max_dimension,
                resources: Map::new(),
                shaders: Libraries::new(),
                archive: None,
                layers: BTreeMap::new(),
                serial: 0,
                flight: VecDeque::new(),
                retired: VecDeque::new(),
                belt: Default::default(),
                lost: false,
                failed_encoding: None,
                replies: vec![],
                count: MetalCounters::default(),
                #[cfg(debug_assertions)]
                frame_record: Default::default(),
                #[cfg(debug_assertions)]
                hold: None,
                #[cfg(debug_assertions)]
                fail_allocation: None,
                #[cfg(debug_assertions)]
                staged_probe: None,
                #[cfg(all(test, target_os = "macos", debug_assertions))]
                seed: tests::Seed::None,
                _thread: Default::default(),
            })
        })?
    }
    fn shader_reflection(&self, key: ShaderKey) -> Option<&ShaderReflection> {
        self.shaders
            .range((key, [0; 32])..=(key, [255; 32]))
            .next()
            .map(|(_, (variant, _))| &variant.reflection)
    }
    pub fn register_shaders(&mut self, variants: Vec<BakedMetalVariant>) -> Result<(), String> {
        let registered = ffi::native("register shaders", || -> Result<_, String> {
            let mut reflections = BTreeMap::new();
            for v in &variants {
                v.verify(target(), BUFFER_LIMIT, TEXTURE_LIMIT, SAMPLER_LIMIT)?;
                if v.stages.iter().any(|s| s.sizes_buffer_fields.len() > 1024) {
                    return Err("Metal stage sizes exceed inline bytes limit".into());
                }
                let previous = reflections
                    .entry(v.key)
                    .or_insert_with(|| self.shader_reflection(v.key).unwrap_or(&v.reflection));
                if **previous != v.reflection {
                    return Err("conflicting Metal shader reflection; fix: bake all layouts for the key from the same shader".into());
                }
            }
            let mut registered = Vec::with_capacity(variants.len());
            for v in variants {
                let data = dispatch2::DispatchData::from_bytes(&v.metallib);
                let library = self
                    .raw
                    .newLibraryWithData_error(&data)
                    .map_err(|e| ffi::error_text(Some(&e)))?;
                registered.push((v, library));
            }
            Ok(registered)
        })??;
        for (v, l) in registered {
            let seal = v.manifest_sha256;
            let previous = self
                .shaders
                .insert((v.key, v.vertex_layouts_hash), (v, l))
                .map(|(previous, _)| previous.manifest_sha256);
            if previous != Some(seal)
                && let Some(archive) = &mut self.archive
            {
                archive.registration_changed(previous);
            }
        }
        Ok(())
    }
    pub fn attach_surface(&mut self, surface: SurfaceId) {
        self.table.attach(surface);
    }
    pub fn detach_surface(&mut self, surface: SurfaceId) {
        self.layers.remove(&surface);
        self.table.detach(surface);
    }
    /// The two identity words preserve Metal's complete 64-bit registry ID.
    pub fn adapter_identity(&self) -> AdapterIdentity {
        self.adapter.clone()
    }
    pub fn current_allocated_size(&self) -> Result<u64, String> {
        ffi::native("read allocated bytes", || {
            self.raw.currentAllocatedSize() as u64
        })
    }
    #[cfg(debug_assertions)]
    pub fn counters(&self) -> MetalCounters {
        self.count
    }
    pub fn texture_storage_mode_is_memoryless(
        &self,
        handle: Handle<Texture>,
    ) -> Result<Option<bool>, String> {
        if handle.generation != self.generation() {
            return Ok(None);
        }
        let Some(Object::Texture(t)) = self.resources.get(&(Kind::Texture as u32, handle.index))
        else {
            return Ok(None);
        };
        ffi::native("read texture storage mode", || {
            Some(t.raw.storageMode() == MTLStorageMode::Memoryless)
        })
    }
    #[cfg(debug_assertions)]
    pub fn frame_record(&self) -> MetalFrameRecord {
        self.frame_record
    }
    #[cfg(debug_assertions)]
    pub fn reset_counters(&mut self) {
        self.count = MetalCounters::default();
        self.frame_record = MetalFrameRecord::default();
    }
    #[cfg(debug_assertions)]
    pub fn hold_completion_at(&mut self, value: Option<u64>) {
        self.hold = value;
    }
    #[cfg(debug_assertions)]
    pub fn fail_nth_allocation(&mut self, n: usize) {
        assert!(n > 0);
        self.fail_allocation = Some(n);
    }
    /// Observes the staged buffer from an injected allocation failure without retaining it.
    #[cfg(debug_assertions)]
    pub fn failed_buffer_released(&self) -> bool {
        self.staged_probe
            .as_ref()
            .is_some_and(|weak| weak.load().is_none())
    }
    fn reply(&mut self, submission: SubmissionId, body: ReplyBody) {
        self.replies.push(Reply {
            submission,
            generation: self.generation(),
            body,
        });
    }
    pub fn lose_device(&mut self) {
        if self.lost {
            return;
        }
        self.lost = true;
        for surface in std::mem::take(&mut self.layers).into_keys() {
            self.table.detach(surface);
        }
        self.resources.clear();
        self.flight.clear();
        self.retired.clear();
        self.belt = Default::default();
        self.table.reset(self.generation());
        self.reply(
            SubmissionId(0),
            ReplyBody::DeviceLost {
                generation: self.generation(),
            },
        );
    }
    pub fn recover_device(&mut self) -> Result<(), String> {
        ffi::native("recover device", || {
            if !self.lost {
                return Err("device is live; fix: recover after loss".into());
            }
            if let Some(encoding) = &mut self.failed_encoding {
                encoding.close()?;
            }
            let generation = self
                .generation()
                .checked_add(1)
                .ok_or("generation exhausted")?;
            let mut next = Self::new(self.capabilities())?;
            next.register_shaders(self.shaders.values().map(|(v, _)| v.clone()).collect())?;
            self.table.reset(generation);
            let identity = next.adapter_identity();
            next.table = std::mem::replace(&mut self.table, next.table).with_adapter(identity);
            next.replies = std::mem::take(&mut self.replies);
            *self = next;
            Ok(())
        })?
    }
    fn check(
        &self,
        frame: &Frame,
    ) -> Result<(ResourceChanges, BTreeMap<u32, validate::BindingSizes>), Refusal> {
        if let Err(error) = self.preflight(frame) {
            // Source shader refusals take precedence over other native diagnostics.
            return Err(frame
                .commands
                .iter()
                .position(|c| matches!(c, Command::CreateShaderModule(..)))
                .map_or(error, |index| Refusal {
                    command_index: index as u32,
                    reason: SOURCE_SHADER_REFUSAL.into(),
                }));
        }
        if self.lost {
            return Err(Refusal {
                command_index: 0,
                reason: "device lost; fix: recover and rebuild resources".into(),
            });
        }
        let mut checks =
            validate::Checks::new(frame, &self.resources, |key| self.shader_reflection(key));
        let changes = validate_native(frame, &self.table, |command, view| {
            checks.command(command, view)
        })?;
        Ok((changes, checks.minimums))
    }
    fn preflight(&self, frame: &Frame) -> Result<(), Refusal> {
        let mut presented = std::collections::BTreeSet::new();
        let mut textures = BTreeMap::new();
        let capabilities = self.capabilities();
        for (i, c) in frame.commands.iter().enumerate() {
            if capabilities.contains(Capabilities::TRANSIENT_ATTACHMENTS) {
                let texture = match c {
                    Command::CreateTexture(_, d) => Some((d, 1)),
                    Command::CreateMipTexture(_, d, levels) => Some((d, *levels)),
                    _ => None,
                };
                if let Some((desc, levels)) = texture {
                    validate::texture_descriptor(desc, levels).map_err(|reason| Refusal {
                        command_index: i as u32,
                        reason,
                    })?;
                }
            }
            let reason = match c {
                Command::CreateShaderModule(..) => SOURCE_SHADER_REFUSAL,
                Command::DrawIndexedIndirect(..) => {
                    "indexed indirect draw is ungranted on Metal; fix: use DrawIndexed or non-indexed DrawIndirect"
                }
                Command::Draw(_, s) | Command::DrawIndexed(_, _, s)
                    if s.start > 0 && !capabilities.contains(Capabilities::BASE_INSTANCE) =>
                {
                    "ungranted BaseInstance; fix: use first instance zero"
                }
                Command::CreateBindGroup(_, _, entries)
                    if entries.iter().any(|entry| {
                        matches!(entry.resource, BindingResource::Buffer(_, offset, _) if offset % 256 != 0)
                    }) =>
                {
                    "Metal buffer binding offset alignment; fix: align offset to 256 bytes"
                }
                Command::CreateBuffer(_, d) if d.size > self.max_buffer => {
                    "Metal buffer limit exceeded; fix: reduce size"
                }
                Command::CreateTexture(_, d) | Command::CreateMipTexture(_, d, _)
                    if d.size.width.max(d.size.height) > self.max_dimension || d.layers > 2048 =>
                {
                    "Metal texture limit exceeded; fix: reduce dimensions or layers"
                }
                Command::CreateTexture(h, d) | Command::CreateMipTexture(h, d, _)
                    if !self.layers.is_empty() =>
                {
                    textures.insert(h.index, d);
                    continue;
                }
                Command::Present {
                    target: PresentTarget::Surface { surface, texture },
                } => {
                    if !presented.insert(surface) {
                        "surface presented twice; fix: present once per frame"
                    } else if let Err(reason) =
                        self.check_present_texture(*surface, *texture, &textures)
                    {
                        reason
                    } else {
                        continue;
                    }
                }
                Command::CreateRenderPipeline(_, d) if d.targets.len() > 8 => {
                    "Metal pipeline target limit exceeded; fix: use at most eight targets"
                }
                Command::BeginRenderPass(p)
                    if p.colors.len() > 8 || (p.colors.is_empty() && p.depth.is_none()) =>
                {
                    "Metal pass attachment count; fix: attach depth or up to eight colors"
                }
                _ => continue,
            };
            return Err(Refusal {
                command_index: i as u32,
                reason: reason.into(),
            });
        }
        Ok(())
    }
    fn run(
        &mut self,
        id: SubmissionId,
        frame: &Frame,
        (changes, minimums): (ResourceChanges, BTreeMap<u32, validate::BindingSizes>),
        cleanup: &ffi::Cleanup,
        inspection: &mut Option<SubmissionId>,
    ) -> Result<(), Refusal> {
        let StagedResources {
            objects: staged,
            archive: descriptors,
        } = self.stage(frame, minimums)?;
        let work = frame.commands.iter().any(|c| match c {
            Command::CreateTexture(_, d) | Command::CreateMipTexture(_, d, _) => {
                !d.usage.contains(TextureUsage::TRANSIENT)
            }
            Command::WriteBuffer { bytes, .. } => bytes.length > 0,
            Command::WriteTexture(..)
            | Command::WriteTextureMip(..)
            | Command::BeginRenderPass(_)
            | Command::ReadTexture { .. }
            | Command::Present { .. } => true,
            _ => false,
        });
        if work {
            let fail = |reason: String| Refusal {
                command_index: 0,
                reason,
            };
            if self.flight.len() >= 3 {
                let oldest = &self.flight[0];
                *inspection = Some(oldest.submission);
                let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
                let spin_until = std::time::Instant::now() + std::time::Duration::from_micros(100);
                // A short fence probe avoids the scheduler hop on a nearly finished frame.
                let mut observed = false;
                for _ in 0..4096 {
                    if self.event.signaledValue() >= oldest.serial {
                        observed = true;
                        break;
                    }
                    if std::time::Instant::now() >= spin_until {
                        break;
                    }
                    std::hint::spin_loop();
                }
                while !observed
                    && !self
                        .event
                        .waitUntilSignaledValue_timeoutMS(oldest.serial, 20)
                {
                    if oldest.cmd.status() == MTLCommandBufferStatus::Error {
                        break;
                    }
                    if std::time::Instant::now() >= limit {
                        self.reply(
                            oldest.submission,
                            ReplyBody::Fault {
                                command_index: None,
                                reason: "Metal completion timed out; fix: recover the device"
                                    .into(),
                            },
                        );
                        self.lose_device();
                        break;
                    }
                }
            }
            self.reap(inspection).map_err(fail)?;
            if self.lost {
                return Err(fail("device lost; fix: recover and rebuild".into()));
            }
            if self.flight.len() >= 3 {
                return Err(fail(
                    "completion held at in-flight limit; fix: advance completion".into(),
                ));
            }
            let serial = self
                .serial
                .checked_add(1)
                .ok_or_else(|| fail("completion serial exhausted".into()))?;
            let cmd = self
                .queue
                .commandBuffer()
                .ok_or_else(|| fail("Metal command buffer allocation failed".into()))?;
            self.count.command_buffers_created(1);
            let mut transfers = Transfers::default();
            transfers
                .encode(
                    self,
                    &staged,
                    &ffi::EncoderScope { cmd: &cmd, cleanup },
                    frame,
                )
                .map_err(fail)?;
            cmd.encodeSignalEvent_value(ProtocolObject::from_ref(&*self.event), serial);
            self.count.events_signaled(1);
            cmd.commit();
            self.count.command_buffers_committed(1);
            for (id, snapshot) in transfers.snapshots.drain(..) {
                self.layers.get_mut(&id).expect("attached surface").snapshot = Some(snapshot);
            }
            for surface in transfers.acquired.drain(..) {
                self.layers
                    .get_mut(&surface)
                    .expect("attached surface")
                    .submitted();
            }
            for surface in transfers.skipped.drain(..) {
                self.reply(id, ReplyBody::PresentSkipped { surface });
                self.count.presents_skipped(1);
            }
            self.serial = serial;
            self.belt.submitted(&mut transfers);
            self.flight.push_back(InFlight {
                serial,
                submission: id,
                cmd,
                transfers,
            });
        }
        #[cfg(all(test, target_os = "macos", debug_assertions))]
        if self.seed == tests::Seed::ExtraBuffer {
            tests::extra_buffer(self);
        }
        self.resources.extend(staged);
        if let Some(archive::Archive::Collect(archive)) = &mut self.archive {
            archive.extend(descriptors);
        }
        for c in &frame.commands {
            if let Command::CreateRenderPipeline(h, _) = c {
                self.reply(id, ReplyBody::PipelineReady(*h));
            }
        }
        for c in &frame.commands {
            match c {
                Command::Destroy(k, h) => {
                    if let Some(obj) = self.resources.remove(&(*k as u32, h.index)) {
                        self.retired.push_back((self.serial, obj));
                    }
                }
                Command::BeginRenderPass(p) => self.reply(
                    id,
                    ReplyBody::PassTime {
                        pass: p.pass,
                        nanos: None,
                    },
                ),
                _ => {}
            }
        }
        self.table.commit(changes);
        self.reply(id, ReplyBody::Committed);
        Ok(())
    }
    fn submit_outcome(
        &mut self,
        id: SubmissionId,
        failed: Option<ffi::FailedEncoding>,
        outcome: Result<(), Refusal>,
    ) {
        if let Some(encoder) = failed {
            self.failed_encoding = Some(encoder);
            self.reply(
                id,
                ReplyBody::Fault {
                    command_index: None,
                    reason: "Metal encoder could not close; fix: recover the device".into(),
                },
            );
            self.lose_device();
        } else if let Err(r) = outcome {
            self.reply(id, ReplyBody::Refused(r));
        }
    }
    fn reap(&mut self, inspection: &mut Option<SubmissionId>) -> Result<(), String> {
        *inspection = None;
        if self.flight.is_empty() && self.retired.is_empty() {
            return Ok(());
        }
        *inspection = Some(
            self.flight
                .front()
                .map_or(SubmissionId(0), |f| f.submission),
        );
        let completed = self.event.signaledValue();
        #[cfg(debug_assertions)]
        let completed = {
            #[cfg(all(test, target_os = "macos"))]
            let hold = if self.seed == tests::Seed::ReuseBeforeCompletion {
                None
            } else {
                self.hold
            };
            #[cfg(not(all(test, target_os = "macos")))]
            let hold = self.hold;
            completed.min(hold.unwrap_or(u64::MAX))
        };
        while let Some(f) = self.flight.front() {
            let id = f.submission;
            *inspection = Some(id);
            if f.cmd.status() == MTLCommandBufferStatus::Error {
                let reason = ffi::native("describe command buffer failure", || {
                    ffi::error_text(f.cmd.error().as_deref())
                })
                .unwrap_or_else(|reason| reason);
                self.fault(id, format!("Metal command buffer failed: {reason}"));
                self.lose_device();
                break;
            }
            if f.serial > completed {
                break;
            }
            let reads = f
                .transfers
                .reads
                .iter()
                .map(|read| read.finish())
                .collect::<Result<Vec<_>, _>>()?;
            for read in reads {
                self.reply(id, read);
            }
            self.belt
                .recycle(self.flight.pop_front().unwrap().transfers.chunks);
        }
        *inspection = None;
        while self.retired.front().is_some_and(|(s, _)| *s <= completed) {
            self.retired.pop_front();
            self.count.objects_retired(1);
        }
        Ok(())
    }
    fn fault(&mut self, id: SubmissionId, reason: String) {
        self.reply(
            id,
            ReplyBody::Fault {
                command_index: None,
                reason,
            },
        );
    }
}
impl Device for MetalDevice {
    fn capabilities(&self) -> Capabilities {
        self.table.capabilities
    }
    fn generation(&self) -> u32 {
        self.table.generation
    }
    fn submit(&mut self, id: SubmissionId, frame: &Frame) {
        #[cfg(debug_assertions)]
        let before = self.count;
        #[cfg(debug_assertions)]
        {
            self.frame_record = MetalFrameRecord::default();
        }
        let cleanup = ffi::Cleanup::default();
        let mut inspection = None;
        let outcome = self.check(frame).and_then(|changes| {
            ffi::native("submit", || {
                self.run(id, frame, changes, &cleanup, &mut inspection)
            })
            .map_err(|reason| Refusal {
                command_index: 0,
                reason,
            })?
        });
        if let (Some(inspected), Err(refusal)) = (inspection, &outcome) {
            self.fault(inspected, refusal.reason.clone());
        }
        self.submit_outcome(id, cleanup.into_inner(), outcome);
        #[cfg(debug_assertions)]
        {
            self.frame_record.calls = self.count.since(before);
        }
    }
    fn poll(&mut self) -> Vec<Reply> {
        let mut inspection = None;
        if let Err(reason) = ffi::native("poll", || self.reap(&mut inspection)).and_then(|r| r) {
            self.fault(inspection.unwrap_or(SubmissionId(0)), reason);
        }
        std::mem::take(&mut self.replies)
    }
}
fn identity(device: &ProtocolObject<dyn MTLDevice>) -> AdapterIdentity {
    let id = device.registryID();
    AdapterIdentity {
        backend: 2,
        vendor: (id >> 32) as u32,
        device: id as u32,
    }
}
fn target() -> MetalTarget {
    if cfg!(target_env = "macabi") {
        return MetalTarget::MacOs;
    }
    match (std::env::consts::OS, cfg!(target_env = "sim")) {
        ("macos", _) => MetalTarget::MacOs,
        ("ios", false) => MetalTarget::Ios,
        ("ios", true) => MetalTarget::IosSimulator,
        ("tvos", false) => MetalTarget::Tvos,
        ("tvos", true) => MetalTarget::TvosSimulator,
        ("visionos", false) => MetalTarget::VisionOs,
        ("visionos", true) => MetalTarget::VisionOsSimulator,
        _ => unreachable!("supported Apple target"),
    }
}
