//! The device resources of one generation, and the commands that make, grow and
//! fill them. Nothing here calls a GPU library: every effect is a command appended
//! to a frame.

#[path = "buffers.rs"]
pub(crate) mod buffers;
mod msaa;
mod named;
#[path = "zero_base.rs"]
mod zero_base;

pub(crate) use msaa::Msaa;

pub(crate) use crate::frame::{extent, whole, Writer};
use crate::layers::{self, LayerWrite};
use crate::mirror::{self, Mirror};
use crate::pixel::PixelHook;
use crate::poses::{self, Poses};
use crate::producer::{variant_index, Blend, Pipeline, Registered, Role, Sampled};
use crate::records::{self, bytes_of};
use crate::renderer::{RenderFault, Slot};
use crate::{INPUT_GROUP, PRODUCER_GROUP};
use exact_game_core::data::{KeyMap, OrderedMap, PackKey};
use exact_gpu_device::*;
use std::any::Any;
#[cfg(debug_assertions)]
use std::cell::Cell;

/// The renderer allocates every handle it makes from this index (`1 << 20`) up,
/// in each kind.
///
/// Hosts should keep fixed/long-lived handles (such as render targets and
/// static bind groups) below `HANDLE_BASE`, and if a host ever allocates
/// monotonically growing per-frame handles (remembering that
/// `exact_gpu_device::Command::Destroy` permanently retires indices and never
/// allows modulo wraparound), allocate either from a disjoint high range
/// (e.g. `0x4000_0000..`) or—better—keep persistent bind groups alive across
/// frames and only recreate them on resize.
pub const HANDLE_BASE: u32 = 1 << 20;

/// The default format of a view's single-sample render target. A host can
/// select another encoded format with [`crate::Renderer::set_target_format`].
pub const TARGET_FORMAT: Format = Format::Rgba8Unorm;

/// The format of a target that carries linear light from one pass to the next
/// ([`crate::PassTarget::Linear`]): renderable, blendable and filterable on every
/// WebGPU device, and keeping values above one and below an 8-bit level.
pub const LINEAR_FORMAT: Format = Format::Rgba16Float;

/// How many textures of earlier passes one pass may read.
pub const MAX_READS: usize = 4;

/// The bytes of a pass's uniforms: its camera's matrix, its target's size, the
/// phase, the first slot of the pose buffer's second range, and the matrix each
/// texture it reads was drawn through.
pub(crate) const GLOBALS_BYTES: u64 = 80 + 64 * MAX_READS as u64;

/// What the core's group and every producer share.
struct Base {
    layout: Handle<BindGroupLayout>,
    globals: Handle<Buffer>,
    /// The two generations of poses, and the slots each holds of the two ranges.
    pose: Option<[Handle<Buffer>; 2]>,
    capacity: (u32, u32),
}

#[derive(Clone, Copy)]
struct MadePipeline {
    handle: Handle<RenderPipeline>,
    inputs: Option<Handle<BindGroupLayout>>,
}

/// One producer's resources.
struct Made {
    layout: Handle<BindGroupLayout>,
    pipelines: Vec<MadePipeline>,
    textures: Vec<(u32, Handle<Texture>, Handle<TextureView>)>,
    arrays: Vec<Handle<Texture>>,
    samplers: Vec<(u32, Handle<Sampler>)>,
    input_sampler: Option<Handle<Sampler>>,
    /// Each geometry's vertex buffer, and its index buffer when it has one, with
    /// their sizes in bytes.
    geometry: Vec<(Sized, Option<Sized>)>,
    /// Records, the draw order and payloads: each buffer, and its capacity in
    /// elements.
    buffers: [Option<(Handle<Buffer>, u32)>; 3],
    /// The core's group with each generation as the tick now, and the producer's.
    groups: Option<([Handle<BindGroup>; 2], Handle<BindGroup>)>,
    inputs: Option<Box<KeyMap<u32, KeyMap<u32, Inputs>>>>,
    extra: Option<Box<buffers::Buffers>>,
}

type Inputs = (Handle<BindGroup>, Vec<Handle<TextureView>>);
/// A lazy pipeline's layout, shader and whether it omits depth, until a frame
/// draws a batch on it.
type PendingPipeline = (Handle<PipelineLayout>, Handle<ShaderModule>, bool);

/// A buffer, and its size in bytes.
type Sized = (Handle<Buffer>, u64);

/// What a frame presents to: a surface keeps its place across the textures it is
/// given; a texture presented without one is known by its index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TargetKey {
    Surface(u32),
    Texture(u32),
}
#[rustfmt::skip] impl PackKey for TargetKey { #[inline(always)] fn pack(self) -> u64 { match self { Self::Surface(i) => i as u64, Self::Texture(i) => (1 << 32) | i as u64 } } #[inline(always)] fn unpack(r: u64) -> Self { if r >> 32 == 0 { Self::Surface(r as u32) } else { Self::Texture(r as u32) } } }

struct Target {
    texture: Handle<Texture>,
    view: Handle<TextureView>,
    pixels: [u32; 2],
}

/// A texture a schedule named and the renderer made.
struct Named {
    texture: Handle<Texture>,
    view: Handle<TextureView>,
    size: [u32; 2],
    format: Format,
    attachment: Option<(Handle<Texture>, Handle<TextureView>)>,
}

type Attachment = (Handle<Texture>, Handle<TextureView>);

struct Attachments {
    /// Counts for view targets and named colour targets, respectively.
    users: [usize; 2],
    depth: Option<Attachment>,
}

/// Alternate pipeline tables by sample count and whether the pass omits depth.
struct PipelineVariants {
    shader: Handle<ShaderModule>,
    plain: Handle<PipelineLayout>,
    tables: [Option<Vec<MadePipeline>>; 4],
}

type VariantSlots = Vec<Option<Box<PipelineVariants>>>;
#[derive(Default)]
struct NamedTargets {
    views: KeyMap<u32, OrderedMap<&'static str, Named>>,
    release: Option<fn(&mut Gpu, &mut Writer, u32)>,
}

pub(crate) struct Gpu {
    /// The pixel clear's key, where the session installed keys.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) pixel_key: Option<exact_gpu_device::ShaderKey>,
    pub(crate) globals_bytes: u64,
    pub(crate) target_format: Format,
    generation: u32,
    /// The newest generation the renderer has held, which a rebuild to an
    /// earlier one keeps.
    newest: u32,
    /// Layer writes asked for and not yet written whole, in the order asked.
    pub writes: Vec<LayerWrite>,
    pub external: bool,
    /// Writes rows of layers into a frame, once a producer's array is made.
    pub layer_write: Option<fn(&mut crate::Renderer, &mut Writer)>,
    /// The bytes a frame writes into layers, at most.
    pub bound: u32,
    /// Bytes frames of this generation wrote into layers, in development builds.
    #[cfg(debug_assertions)]
    pub layer_bytes: u64,
    next: u32,
    /// The seeded faults a pipeline is made with.
    pub faults: u128,
    base: Option<Base>,
    made: Vec<Made>,
    /// Bounded by targets in the renderer's declared pass schedule.
    targets: KeyMap<TargetKey, Target>,
    /// Bounded by pixel sizes among the renderer's attached targets.
    attachments: KeyMap<[u32; 2], Attachments>,
    #[cfg(debug_assertions)]
    pub(crate) attachment_size_visits: u64,
    /// Bounded by the named pass targets declared in the renderer's pass schedule.
    named: Option<Box<NamedTargets>>,
    /// Alternate pipelines supply their drop glue only where a pass uses them.
    variants: Option<Box<dyn Any + Send>>,
    /// Each producer's lazy pipelines no frame has drawn, by pipeline index, and
    /// how many wait: bounded by the lazy pipelines producers registered.
    lazy: Vec<Vec<Option<PendingPipeline>>>,
    lazy_left: usize,
    pub(crate) eager_pipelines: bool,
    #[cfg(debug_assertions)]
    lazy_visits: u64,
    pub(crate) transient: bool,
    pub(crate) has_lit_post: bool,
    msaa: Option<Box<Msaa>>,
    pub(crate) zero_base: zero_base::ZeroBase,
    #[cfg(debug_assertions)]
    named_made: u64,
    #[cfg(debug_assertions)]
    named_released: u64,
    #[cfg(debug_assertions)]
    named_visited: Cell<u64>,
    #[cfg(debug_assertions)]
    pub(crate) sampling_lookup_comparisons: Cell<u64>,
    #[cfg(debug_assertions)]
    pub(crate) sampling_bind_comparisons: Cell<u64>,
}

fn storage(binding: u32, visibility: Stages) -> BindingLayout {
    BindingLayout {
        binding,
        visibility,
        kind: BindingKind::StorageRead,
    }
}

impl Gpu {
    /// The resources of `generation` after this one's device was lost: in its
    /// target format, and keeping the newest generation either held.
    pub(crate) fn after(&self, generation: u32, transient: bool) -> Gpu {
        let mut gpu = Gpu::new(generation, transient, self.target_format);
        gpu.newest = self.newest.max(generation);
        gpu.eager_pipelines = self.eager_pipelines;
        gpu.zero_base.enabled = self.zero_base.enabled;
        gpu
    }

    pub fn new(generation: u32, transient: bool, target_format: Format) -> Gpu {
        Gpu {
            #[cfg(not(target_arch = "wasm32"))]
            pixel_key: None,
            globals_bytes: GLOBALS_BYTES,
            target_format,
            generation,
            newest: generation,
            writes: Vec::new(),
            external: false,
            layer_write: None,
            bound: layers::LAYER_BYTES,
            #[cfg(debug_assertions)]
            layer_bytes: 0,
            next: HANDLE_BASE,
            faults: 0,
            base: None,
            made: Vec::new(),
            targets: KeyMap::new(),
            attachments: KeyMap::new(),
            #[cfg(debug_assertions)]
            attachment_size_visits: 0,
            named: None,
            variants: None,
            lazy: Vec::new(),
            lazy_left: 0,
            eager_pipelines: false,
            #[cfg(debug_assertions)]
            lazy_visits: 0,
            transient,
            has_lit_post: false,
            msaa: None,
            zero_base: zero_base::ZeroBase::new(cfg!(target_abi = "sim")),
            #[cfg(debug_assertions)]
            named_made: 0,
            #[cfg(debug_assertions)]
            named_released: 0,
            #[cfg(debug_assertions)]
            named_visited: Cell::new(0),
            #[cfg(debug_assertions)]
            sampling_lookup_comparisons: Cell::new(0),
            #[cfg(debug_assertions)]
            sampling_bind_comparisons: Cell::new(0),
        }
    }

    pub(crate) fn fault(&self, fault: RenderFault) -> bool {
        cfg!(debug_assertions) && self.faults & (1 << fault as u32) != 0
    }

    /// The texture made for a producer's array.
    pub(crate) fn array(&self, slot: u32, array: u32) -> Handle<Texture> {
        self.made[slot as usize].arrays[array as usize]
    }

    pub(crate) fn handle<K>(&mut self) -> Handle<K> {
        let handle = Handle::new(self.next, self.generation);
        self.next += 1;
        handle
    }

    #[inline(never)]
    pub(crate) fn buffer(
        &mut self,
        w: &mut Writer,
        size: u64,
        usage: BufferUsage,
    ) -> Handle<Buffer> {
        let handle = self.handle();
        let usage = usage | BufferUsage::COPY_DST;
        w.push(Command::CreateBuffer(handle, BufferDesc { size, usage }));
        handle
    }

    #[inline(never)]
    fn make_texture(
        &mut self,
        w: &mut Writer,
        size: [u32; 2],
        format: Format,
        usage: TextureUsage,
    ) -> (Handle<Texture>, Handle<TextureView>) {
        self.make_texture_sampled(w, size, format, usage, SampleCount::One)
    }

    #[inline(never)]
    fn make_texture_sampled(
        &mut self,
        w: &mut Writer,
        size: [u32; 2],
        format: Format,
        usage: TextureUsage,
        samples: SampleCount,
    ) -> (Handle<Texture>, Handle<TextureView>) {
        let (texture, view) = (self.handle(), self.handle());
        let desc = TextureDesc {
            size: extent(size),
            format,
            usage,
            samples,
            layers: 0,
        };
        w.push(Command::CreateTexture(texture, desc));
        w.push(Command::CreateTextureView(view, texture));
        (texture, view)
    }

    /// The first slot of the pose buffer's second range.
    pub fn instance_base(&self) -> u32 {
        self.base.as_ref().map_or(0, |base| base.capacity.0)
    }

    /// Makes what does not exist yet and what a table outgrew, then writes every
    /// run a sync marked.
    #[inline(never)]
    pub fn prepare<const MULTI: bool>(
        &mut self,
        w: &mut Writer,
        poses: &mut Poses,
        slots: &mut [Slot],
        mut pixel: Option<&mut dyn PixelHook>,
    ) {
        self.external = false;
        if self.base.is_none() {
            let layout = self.handle();
            let entries = vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::VertexFragment,
                    kind: BindingKind::Uniform,
                },
                storage(1, Stages::Vertex),
                storage(2, Stages::Vertex),
                storage(3, Stages::Vertex),
                storage(4, Stages::Vertex),
            ];
            w.push(Command::CreateBindGroupLayout(layout, entries));
            let globals = self.buffer(w, self.globals_bytes, BufferUsage::UNIFORM);
            self.base = Some(Base {
                layout,
                globals,
                pose: None,
                capacity: (0, 0),
            });
        }
        // A record of an entity that has no pose yet reads the identity.
        let mut max_entities = 0;
        for slot in slots.iter() {
            max_entities = max_entities.max(slot.store.entities());
        }
        poses.cover(max_entities);
        let (entities, instances) = poses.lens();
        let base = self.base.as_ref().expect("made above");
        let (layout, globals, old) = (base.layout, base.globals, base.pose);
        // A buffer grows and never shrinks.
        let want = (
            mirror::capacity(entities).max(base.capacity.0),
            mirror::capacity(instances).max(base.capacity.1),
        );
        let regrown = old.is_none() || base.capacity != want;
        if regrown {
            if let Some(old) = old {
                w.destroy(Kind::Buffer, old[0]);
                w.destroy(Kind::Buffer, old[1]);
            }
            let size = (want.0 + want.1) as u64 * poses::POSE_BYTES as u64;
            let pose = [
                self.buffer(w, size, BufferUsage::STORAGE),
                self.buffer(w, size, BufferUsage::STORAGE),
            ];
            let base = self.base.as_mut().expect("made above");
            (base.pose, base.capacity) = (Some(pose), want);
            for generation in 0..2 {
                for mirror in poses.mirrors(generation) {
                    mirror.mark_all();
                }
            }
        }
        let pose = self
            .base
            .as_ref()
            .and_then(|base| base.pose)
            .expect("made above");
        let pose_bytes = (want.0 + want.1) as u64 * poses::POSE_BYTES as u64;
        for (i, slot) in slots.iter_mut().enumerate() {
            if self.made.len() == i {
                let made = self.make::<MULTI>(w, layout, slot, pixel.as_deref_mut());
                self.made.push(made);
            }
            let store = &mut slot.store;
            let wants = [store.high(), store.ordered(), store.payloads.high()];
            let mirrors = [
                &mut store.records,
                &mut store.order,
                &mut store.payloads.mirror,
            ];
            let strides = [
                mirrors[0].stride() as u64,
                mirrors[1].stride() as u64,
                mirrors[2].stride() as u64,
            ];
            debug_assert_eq!(strides[0], records::RECORD_BYTES as u64);
            let mut grown = false;
            for (b, mirror) in mirrors.into_iter().enumerate() {
                let have = self.made[i].buffers[b];
                let want = mirror::capacity(wants[b]).max(have.map_or(0, |have| have.1));
                if have.is_none_or(|have| have.1 != want) {
                    if let Some((old, _)) = have {
                        w.destroy(Kind::Buffer, old);
                    }
                    let buffer = self.buffer(w, strides[b] * want as u64, BufferUsage::STORAGE);
                    self.made[i].buffers[b] = Some((buffer, want));
                    if !self.fault(RenderFault::RetainedMirrorTails) {
                        mirror.truncate(wants[b]);
                    }
                    mirror.mark_all();
                    grown = true;
                }
                let (buffer, _) = self.made[i].buffers[b].expect("made above");
                if self.fault(RenderFault::FrameWhole) {
                    mirror.mark_all();
                }
                if b == 2 && have.is_some() && self.fault(RenderFault::PayloadNotUploaded) {
                    mirror.take();
                }
                w.upload(buffer, 0, mirror);
            }
            if grown || regrown {
                let b0 = self.made[i].buffers[0].expect("made above");
                let b1 = self.made[i].buffers[1].expect("made above");
                let b2 = self.made[i].buffers[2].expect("made above");
                let sizes = [
                    strides[0] * b0.1 as u64,
                    strides[1] * b1.1 as u64,
                    strides[2] * b2.1 as u64,
                ];
                if let Some((core, own)) = self.made[i].groups.take() {
                    w.destroy(Kind::BindGroup, core[0]);
                    w.destroy(Kind::BindGroup, core[1]);
                    if self.made[i].extra.is_none() {
                        w.destroy(Kind::BindGroup, own);
                    }
                }
                let own = if self.made[i].extra.is_none() {
                    self.group(w, i, b2.0, sizes[2], pixel.as_deref(), &[])
                } else {
                    Handle::new(0, 0)
                };
                // Group `g` reads generation `g` as the tick now.
                let mut core = [Handle::new(0, 0); 2];
                for (now, slot_group) in core.iter_mut().enumerate() {
                    let group = self.handle();
                    let entries = vec![
                        whole(0, globals, self.globals_bytes),
                        whole(1, pose[now ^ 1], pose_bytes),
                        whole(2, pose[now], pose_bytes),
                        whole(3, b0.0, sizes[0]),
                        whole(4, b1.0, sizes[1]),
                    ];
                    w.push(Command::CreateBindGroup(group, layout, entries));
                    *slot_group = group;
                }
                self.made[i].groups = Some((core, own));
            }
            for (geometry, (vertices, indices)) in slot
                .registered
                .geometry
                .iter_mut()
                .zip(&self.made[i].geometry)
            {
                w.upload(vertices.0, 0, &mut geometry.vertices);
                if let (Some(mirror), Some(buffer)) = (&mut geometry.indices, indices) {
                    w.upload(buffer.0, 0, mirror);
                }
            }
        }
        for (generation, buffer) in pose.into_iter().enumerate() {
            let [entities, instances] = poses.mirrors(generation);
            if self.fault(RenderFault::PoseUploadPerRow) {
                for (start, end) in entities.take() {
                    for row in start..end {
                        w.write(
                            buffer,
                            row as u64 * poses::POSE_BYTES as u64,
                            entities.bytes(row, row + 1),
                        );
                    }
                }
            } else {
                w.upload(buffer, 0, entities);
            }
            w.upload(buffer, want.0, instances);
        }
    }

    /// Makes a producer's group: its payload buffer, then what it declared.
    #[inline(never)]
    fn group(
        &mut self,
        w: &mut Writer,
        i: usize,
        payloads: Handle<Buffer>,
        bytes: u64,
        pixel: Option<&dyn PixelHook>,
        extra: &[Binding],
    ) -> Handle<BindGroup> {
        let group = self.handle();
        let made = &self.made[i];
        let mut entries = vec![whole(0, payloads, bytes)];
        entries.extend_from_slice(extra);
        for &(binding, _, view) in &made.textures {
            entries.push(Binding {
                binding,
                resource: BindingResource::Texture(view),
            });
        }
        for &(binding, sampler) in &made.samplers {
            entries.push(Binding {
                binding,
                resource: BindingResource::Sampler(sampler),
            });
        }
        if let Some(pixel) = pixel {
            pixel.bind_uniform(i, &mut entries);
        }
        w.push(Command::CreateBindGroup(group, made.layout, entries));
        group
    }

    /// Whether preparation has made the first device resources.
    pub(crate) fn made_any(&self) -> bool {
        self.base.is_some()
    }

    /// Creates a shader module: by its key where the session installed keys, its
    /// executor compiling no source, and from its text where it did not. A page's
    /// device compiles source, its wire has no keyed command, and it calls none.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn module(
        &mut self,
        w: &mut Writer,
        shader: Handle<ShaderModule>,
        text: &str,
        key: Option<exact_gpu_device::ShaderKey>,
    ) {
        let requires = Capabilities::default();
        if let Some(key) = key.filter(|_| !self.fault(RenderFault::TextForKeys)) {
            return w.push(Command::CreateBakedShaderModule(shader, key, requires));
        }
        let source = w.arena(text.as_bytes());
        w.push(Command::CreateShaderModule(shader, source, requires));
    }

    fn shader(
        &mut self,
        w: &mut Writer,
        text: &str,
        #[cfg(not(target_arch = "wasm32"))] key: Option<exact_gpu_device::ShaderKey>,
    ) -> Handle<ShaderModule> {
        let shader = self.handle();
        #[cfg(not(target_arch = "wasm32"))]
        self.module(w, shader, text, key);
        #[cfg(target_arch = "wasm32")]
        {
            let source = w.arena(text.as_bytes());
            w.push(Command::CreateShaderModule(
                shader,
                source,
                Capabilities::default(),
            ));
        }
        shader
    }

    /// Makes what a producer registered and never grows: its shader, textures,
    /// samplers, geometry buffers, layouts and pipelines; on a native host, by
    /// the shader's key where one is installed.
    #[inline(never)]
    fn make<const MULTI: bool>(
        &mut self,
        w: &mut Writer,
        core: Handle<BindGroupLayout>,
        slot: &mut Slot,
        pixel: Option<&mut dyn PixelHook>,
    ) -> Made {
        let registered = &mut slot.registered;
        let i = registered.owner as usize;
        let steps = if MULTI {
            slot.producer.step_pipelines()
        } else {
            None
        };
        let shader = self.shader(
            w,
            &slot.shader.text,
            #[cfg(not(target_arch = "wasm32"))]
            slot.key,
        );
        let mut entries = vec![storage(0, Stages::VertexFragment)];
        let mut textures = Vec::new();
        for (binding, size, rgba) in &registered.textures {
            let (texture, view) = self.make_texture(
                w,
                *size,
                Format::Rgba8Unorm,
                TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
            );
            let region = Rect {
                x: 0,
                y: 0,
                width: size[0],
                height: size[1],
            };
            let bytes = w.arena(rgba);
            w.written += rgba.len() as u64;
            w.push(Command::WriteTexture(
                texture,
                region,
                bytes,
                size[0] * 4,
                0,
            ));
            entries.push(BindingLayout {
                binding: *binding,
                visibility: Stages::Fragment,
                kind: BindingKind::Texture,
            });
            textures.push((*binding, texture, view));
        }
        let arrays = match registered.layers {
            Some(hooks) => (hooks.make)(self, w, registered, &mut entries, &mut textures),
            None => Vec::new(),
        };
        let mut samplers = Vec::new();
        for (binding, desc, anisotropy) in &registered.samplers {
            let binding = *binding;
            let sampler = self.handle();
            if *anisotropy > 1 {
                w.push(Command::CreateAnisotropicSampler(
                    sampler,
                    desc.clone(),
                    *anisotropy,
                ));
            } else {
                w.push(Command::CreateSampler(sampler, desc.clone()));
            }
            entries.push(BindingLayout {
                binding,
                visibility: Stages::Fragment,
                kind: match desc.compare {
                    Some(_) => BindingKind::ComparisonSampler,
                    None => BindingKind::Sampler,
                },
            });
            samplers.push((binding, sampler));
        }
        if let Some(pixel) = pixel {
            pixel.make_uniform(self, w, i, &mut entries);
        }
        let mut geometry = Vec::new();
        for registered in &mut registered.geometry {
            // A buffer made again is written whole.
            if let Some(arrival) = &registered.arrival {
                arrival.replay(&mut registered.vertices, registered.indices.as_mut());
            } else {
                registered.vertices.mark_all();
                if let Some(indices) = &mut registered.indices {
                    indices.mark_all();
                }
            }
            let mut buffer = |mirror: &mut Mirror, usage| {
                let size = mirror.len() as u64 * mirror.stride() as u64;
                (self.buffer(w, size, usage), size)
            };
            let vertices = buffer(&mut registered.vertices, BufferUsage::VERTEX);
            let indices = registered.indices.as_mut();
            geometry.push((vertices, indices.map(|i| buffer(i, BufferUsage::INDEX))));
        }
        let extra = registered
            .buffers
            .as_ref()
            .map(|d| (d.layout)(d, &mut entries));
        let (layout, plain) = (self.handle(), self.handle());
        w.push(Command::CreateBindGroupLayout(layout, entries));
        w.push(Command::CreatePipelineLayout(plain, vec![core, layout]));
        let mut pipelines = Vec::new();
        let mut input_sampler = None;
        for (id, pipeline) in registered.pipelines.iter().enumerate() {
            let step = if MULTI {
                crate::StepPipelines::get(steps, id as u32)
            } else {
                crate::StepPipeline::default()
            };
            let mut groups = (plain, None);
            if !pipeline.samples.is_empty() {
                let (inputs, sampling) = (self.handle(), self.handle());
                let mut sample_entries = Vec::with_capacity(pipeline.samples.len());
                for &(binding, _, kind) in &pipeline.samples {
                    sample_entries.push(BindingLayout {
                        binding,
                        visibility: Stages::Fragment,
                        kind: match kind {
                            Sampled::Color => BindingKind::Texture,
                            Sampled::Depth => BindingKind::DepthTexture,
                        },
                    });
                }
                if MULTI {
                    if let Some(binding) = step.filter_binding {
                        input_sampler.get_or_insert_with(|| {
                            let sampler = self.handle();
                            w.push(Command::CreateSampler(
                                sampler,
                                SamplerDesc {
                                    address: AddressMode::ClampToEdge,
                                    mag: Filter::Linear,
                                    min: Filter::Linear,
                                    mipmap: Filter::Nearest,
                                    compare: None,
                                },
                            ));
                            sampler
                        });
                        sample_entries.push(BindingLayout {
                            binding,
                            visibility: Stages::Fragment,
                            kind: BindingKind::Sampler,
                        });
                    }
                }
                w.push(Command::CreateBindGroupLayout(inputs, sample_entries));
                w.push(Command::CreatePipelineLayout(
                    sampling,
                    vec![core, layout, inputs],
                ));
                groups = (sampling, Some(inputs));
            }
            let handle = self.handle();
            if pipeline.lazy && !self.eager_pipelines {
                let producer = self.made.len();
                if self.lazy.len() <= producer {
                    self.lazy.resize_with(producer + 1, Vec::new);
                }
                let row = &mut self.lazy[producer];
                row.resize(id + 1, None);
                row[id] = Some((groups.0, shader, step.color_only));
                self.lazy_left += 1;
            } else {
                let samples = self.pipeline_samples(registered, pipeline);
                let desc = self.describe(w, pipeline, groups.0, shader, step.color_only, samples);
                w.push(Command::CreateRenderPipeline(handle, desc));
            }
            pipelines.push(MadePipeline {
                handle,
                inputs: groups.1,
            });
        }
        Made {
            layout,
            pipelines,
            textures,
            arrays,
            samplers,
            input_sampler,
            geometry,
            buffers: [None; 3],
            groups: None,
            inputs: None,
            extra,
        }
    }

    fn pipeline_samples(&self, registered: &Registered, pipeline: &Pipeline) -> SampleCount {
        if pipeline.role == Role::DepthOnly
            || registered.name == "post"
            || (self.has_lit_post && !pipeline.linear)
        {
            SampleCount::One
        } else {
            self.samples()
        }
    }

    /// Makes a compatible alternate only when a pass actually draws with it.
    pub fn prepare_variant<const MULTI: bool>(
        &mut self,
        w: &mut Writer,
        i: usize,
        p: u32,
        slot: &Slot,
        selection: (SampleCount, bool),
    ) {
        let (samples, without_depth) = selection;
        let pipeline = &slot.registered.pipelines[p as usize];
        if !without_depth && samples == self.pipeline_samples(&slot.registered, pipeline) {
            self.ensure_pipeline(w, i, p, slot);
            return;
        }
        let selection = variant_index(selection);
        let pipe = self.made[i].pipelines[p as usize];
        if self
            .variant(i)
            .and_then(|variants| variants.tables[selection].as_ref())
            .is_some_and(|table| table[p as usize].handle != pipe.handle)
        {
            return;
        }
        let core = self.base.as_ref().expect("prepared").layout;
        let own = self.made[i].layout;
        if self.variant(i).is_none() {
            let shader = self.shader(
                w,
                &slot.shader.text,
                #[cfg(not(target_arch = "wasm32"))]
                slot.key,
            );
            let plain = self.handle();
            w.push(Command::CreatePipelineLayout(plain, vec![core, own]));
            let slots = self
                .variants
                .get_or_insert_with(|| {
                    let mut slots = VariantSlots::new();
                    slots.resize_with(self.made.len(), || None);
                    Box::new(slots)
                })
                .downcast_mut::<VariantSlots>()
                .expect("variant slots");
            slots[i] = Some(Box::new(PipelineVariants {
                shader,
                plain,
                tables: Default::default(),
            }));
        }
        let variants = self.variant(i).expect("made above");
        let (shader, plain) = (variants.shader, variants.plain);
        let layout = match pipe.inputs {
            Some(inputs) => {
                let layout = self.handle();
                w.push(Command::CreatePipelineLayout(
                    layout,
                    vec![core, own, inputs],
                ));
                layout
            }
            None => plain,
        };
        let color_only = without_depth
            || (MULTI && crate::StepPipelines::get(slot.producer.step_pipelines(), p).color_only);
        let desc = self.describe(w, pipeline, layout, shader, color_only, samples);
        let handle = self.handle();
        w.push(Command::CreateRenderPipeline(handle, desc));
        let pipelines = &self.made[i].pipelines;
        let state = self.variants.as_mut().expect("made above");
        let slots = state.downcast_mut::<VariantSlots>().expect("variant slots");
        let table = slots[i].as_mut().expect("made above").tables[selection]
            .get_or_insert_with(|| pipelines.clone());
        table[p as usize].handle = handle;
    }

    fn variant(&self, producer: usize) -> Option<&PipelineVariants> {
        let state = self.variants.as_ref()?;
        let slots = state.downcast_ref::<VariantSlots>().expect("variant slots");
        slots[producer].as_deref()
    }

    /// The device's description of a producer's pipeline.
    #[inline(never)]
    fn describe(
        &self,
        w: &mut Writer,
        pipeline: &Pipeline,
        layout: Handle<PipelineLayout>,
        shader: Handle<ShaderModule>,
        color_only: bool,
        samples: SampleCount,
    ) -> PipelineDesc {
        let over = BlendComponent {
            src: BlendFactor::SrcAlpha,
            dst: BlendFactor::OneMinusSrcAlpha,
            operation: BlendOp::Add,
        };
        let alpha = BlendComponent {
            src: BlendFactor::One,
            ..over.clone()
        };
        let blend = match pipeline.blend {
            Blend::Alpha if !self.fault(RenderFault::BlendIgnored) => {
                Some(BlendState { color: over, alpha })
            }
            Blend::Add if !self.fault(RenderFault::BlendIgnored) => Some(BlendState {
                color: BlendComponent {
                    src: BlendFactor::SrcAlpha,
                    dst: BlendFactor::One,
                    operation: BlendOp::Add,
                },
                alpha: BlendComponent {
                    src: if self.fault(RenderFault::AddAlphaChanges) {
                        BlendFactor::One
                    } else {
                        BlendFactor::Zero
                    },
                    dst: BlendFactor::One,
                    operation: BlendOp::Add,
                },
            }),
            _ => None,
        };
        let targets = match pipeline.role {
            Role::Color => vec![ColorTarget {
                format: match pipeline.linear {
                    true => LINEAR_FORMAT,
                    false => self.target_format,
                },
                blend,
                write_mask: 15,
            }],
            Role::DepthOnly => Vec::new(),
        };
        // Depth is reversed: a nearer fragment has the greater depth, and a later
        // record wins a tie, so records of one depth draw in their order.
        let depth = DepthState {
            format: Format::Depth32Float,
            write: pipeline.writes_depth(self.fault(RenderFault::DepthOnlyDry)),
            compare: match self.fault(RenderFault::DepthUntested) {
                true => Compare::Always,
                false => Compare::GreaterEqual,
            },
            stencil: StencilState::default(),
            bias_constant: pipeline.bias.0,
            bias_slope: Scalar::new(f32::from_bits(pipeline.bias.1)),
        };
        let (mut attributes, mut offset) = (Vec::new(), 0);
        for (location, format) in pipeline.layout.iter().enumerate() {
            attributes.push(VertexAttribute {
                format: *format,
                offset,
                location: location as u32,
            });
            offset += bytes_of(*format);
        }
        let vertices = if pipeline.procedural {
            Vec::new()
        } else {
            vec![VertexLayout {
                stride: offset,
                step: VertexStep::Vertex,
                attributes,
            }]
        };
        PipelineDesc {
            layout,
            shader,
            vertex_entry: w.arena(pipeline.vertex.as_bytes()),
            fragment_entry: pipeline
                .fragment
                .as_ref()
                .map(|entry| w.arena(entry.as_bytes())),
            vertices,
            targets,
            depth: (!color_only).then_some(depth),
            topology: Topology::TriangleList,
            strip_index: None,
            samples,
            cull: if pipeline.cull_back {
                Cull::Back
            } else {
                Cull::None
            },
            front: FrontFace::Ccw,
        }
    }

    /// Writes a pass's uniforms.
    pub fn globals(&mut self, w: &mut Writer, bytes: &[u8]) {
        let globals = self.base.as_ref().expect("prepared").globals;
        w.write(globals, 0, bytes);
    }

    /// The view a frame for `target` draws colour into, made when the target is
    /// new or its texture is another.
    #[inline(never)]
    pub fn target(
        &mut self,
        w: &mut Writer,
        target: &PresentTarget,
        pixels: [u32; 2],
    ) -> Handle<TextureView> {
        let (key, texture) = Gpu::key(target);
        let known = self.targets.get(key);
        if let Some(target) = known.filter(|t| t.texture == texture && t.pixels == pixels) {
            return target.view;
        }
        let old = self.targets.remove(key);
        if let Some(old) = &old {
            w.destroy(Kind::TextureView, old.view);
        }
        let view = self.handle();
        w.push(Command::CreateTextureView(view, texture));
        let target = Target {
            texture,
            view,
            pixels,
        };
        self.targets.set(key, target);
        if old.as_ref().is_none_or(|old| old.pixels != pixels) {
            self.add_size(pixels, false);
            if let Some(old) = old {
                self.release_size(w, old.pixels, None);
            }
        }
        view
    }

    /// Destroys what was made for a target: its view, and the depth texture of
    /// its size when nothing else is that size. Gives the target's size.
    pub fn retire(&mut self, w: &mut Writer, target: &PresentTarget) -> Option<[u32; 2]> {
        if self.fault(RenderFault::RetireKeeps) {
            return None;
        }
        let old = self.targets.remove(Gpu::key(target).0)?;
        w.destroy(Kind::TextureView, old.view);
        self.release_size(w, old.pixels, None);
        Some(old.pixels)
    }

    fn add_size(&mut self, size: [u32; 2], named: bool) {
        #[cfg(debug_assertions)]
        {
            self.attachment_size_visits += 1;
        }
        let at = usize::from(named);
        if let Some(row) = self.attachments.get_mut(size) {
            row.users[at] += 1;
        } else {
            let mut users = [0; 2];
            users[at] = 1;
            self.attachments
                .set(size, Attachments { users, depth: None });
        }
    }

    /// Releases a target of `size`: a presentation target's, or a named target
    /// of the view `named` gives.
    fn release_size(&mut self, w: &mut Writer, size: [u32; 2], named: Option<u32>) {
        #[cfg(debug_assertions)]
        {
            self.attachment_size_visits += 1;
        }
        let shared = self.fault(RenderFault::SharedDepth);
        let row = self
            .attachments
            .get_mut(size)
            .expect("a retained attachment size");
        row.users[usize::from(named.is_some())] -= 1;
        let unused = row.users == [0; 2];
        let release_depth = row.users[0] == 0 && (!shared || unused);
        if let Some((texture, view)) = row.depth.filter(|_| release_depth) {
            row.depth = None;
            w.destroy(Kind::TextureView, view);
            w.destroy(Kind::Texture, texture);
        }
        if unused {
            self.attachments.erase(size);
        }
        if let Some(retired) = self.msaa.as_deref().map(|msaa| msaa.ops.retired) {
            retired(self, w, size, named);
        }
    }

    /// The depth view colour of a size is drawn against, made when there is none.
    #[inline(never)]
    pub fn depth(&mut self, w: &mut Writer, pixels: [u32; 2]) -> Handle<TextureView> {
        if let Some((_, view)) = self.attachments.get(pixels).and_then(|size| size.depth) {
            return view;
        }
        let (texture, view) = self.make_texture(
            w,
            pixels,
            Format::Depth32Float,
            TextureUsage::RENDER_ATTACHMENT,
        );
        self.attachments
            .get_mut(pixels)
            .expect("a retained attachment size")
            .depth = Some((texture, view));
        view
    }

    /// The textures a producer's own group holds, which a pass it draws in
    /// declares it reads.
    pub fn reads(&self, i: usize) -> impl Iterator<Item = Handle<Texture>> + '_ {
        self.made[i].textures.iter().map(|(_, texture, _)| *texture)
    }

    /// Creates a lazy pipeline on the device before its first drawn batch: one
    /// lookup by producer and pipeline, and none once no lazy pipeline waits.
    pub fn ensure_pipeline(&mut self, w: &mut Writer, i: usize, p: u32, slot: &Slot) {
        let pipeline = &slot.registered.pipelines[p as usize];
        if !pipeline.lazy || self.lazy_left == 0 {
            return;
        }
        let pending = if self.fault(RenderFault::LazyPipelineScan) {
            self.scan_lazy(i, p)
        } else {
            #[cfg(debug_assertions)]
            {
                self.lazy_visits += 1;
            }
            let row = self.lazy.get_mut(i);
            row.and_then(|row| row.get_mut(p as usize)?.take())
        };
        let Some((layout, shader, color_only)) = pending else {
            return;
        };
        self.lazy_left -= 1;
        let samples = self.pipeline_samples(&slot.registered, pipeline);
        let desc = self.describe(w, pipeline, layout, shader, color_only, samples);
        let handle = self.made[i].pipelines[p as usize].handle;
        w.push(Command::CreateRenderPipeline(handle, desc));
    }

    /// The seeded lookup: every waiting pipeline, in order, until the one drawn.
    fn scan_lazy(&mut self, i: usize, p: u32) -> Option<PendingPipeline> {
        for (producer, row) in self.lazy.iter_mut().enumerate() {
            for (index, pending) in row.iter_mut().enumerate() {
                if pending.is_none() {
                    continue;
                }
                #[cfg(debug_assertions)]
                {
                    self.lazy_visits += 1;
                }
                if (producer, index) == (i, p as usize) {
                    return pending.take();
                }
            }
        }
        None
    }

    /// What writes one producer's draws of one pass, with generation `now` as the
    /// tick now.
    pub fn emit<'a>(
        &'a self,
        w: &'a mut Writer,
        view: u32,
        i: usize,
        now: usize,
        variant: Option<usize>,
    ) -> Emit<'a> {
        let made = &self.made[i];
        let pipelines = variant
            .and_then(|table| self.variant(i)?.tables[table].as_deref())
            .unwrap_or(&made.pipelines);
        Emit {
            w,
            made,
            pipelines,
            producer: i,
            zero_base: &self.zero_base,
            view,
            now,
            #[cfg(debug_assertions)]
            sampling_bind_comparisons: &self.sampling_bind_comparisons,
            bound: (false, None, None),
            bound_zero: false,
        }
    }
}

#[cfg(debug_assertions)]
impl crate::Renderer {
    /// Pending lazy pipelines examined to find the one a batch draws on, in
    /// development builds.
    #[doc(hidden)]
    pub fn lazy_pipeline_visits(&self) -> u64 {
        self.gpu.lazy_visits
    }
}

#[cfg(test)]
pub(crate) fn pipeline_sizes() -> (usize, usize) {
    (size_of::<MadePipeline>(), size_of::<Made>())
}

/// One producer's draws of one pass, as device commands. It sets a pipeline, a
/// group or a geometry's buffers when the batch before did not.
pub(crate) struct Emit<'a> {
    w: &'a mut Writer,
    made: &'a Made,
    producer: usize,
    zero_base: &'a zero_base::ZeroBase,
    now: usize,
    view: u32,
    pipelines: &'a [MadePipeline],
    #[cfg(debug_assertions)]
    sampling_bind_comparisons: &'a Cell<u64>,
    /// Whether the groups are set, and the pipeline and the geometry that are.
    bound: (bool, Option<u32>, Option<u32>),
    bound_zero: bool,
}

impl Emit<'_> {
    /// Draws `range` of a geometry (a first element, a count and a base vertex)
    /// through a pipeline, once for each span of instances. The batch was checked.
    #[inline(never)]
    pub fn batch<const FIXED: bool>(
        &mut self,
        pipeline: u32,
        geometry: u32,
        indexed: bool,
        (first, count, base): (u32, u32, i32),
        spans: &[(u32, u32)],
    ) {
        if spans.is_empty() {
            return;
        }
        let (core, mut own) = self.made.groups.expect("prepared");
        if let Some(extra) = &self.made.extra {
            own = (extra.pick)(extra, self.view);
        }
        if !self.bound.0 {
            self.w.push(Command::SetBindGroup(0, core[self.now]));
            self.w.push(Command::SetBindGroup(PRODUCER_GROUP, own));
        }
        if self.bound.1 != Some(pipeline) {
            let pipe = &self.pipelines[pipeline as usize];
            self.w.push(Command::SetPipeline(pipe.handle));
            if !FIXED && pipe.inputs.is_some() {
                let (inputs, _) = self
                    .made
                    .input(
                        self.view,
                        pipeline,
                        #[cfg(debug_assertions)]
                        self.sampling_bind_comparisons,
                    )
                    .expect("prepared sampling inputs");
                self.w.push(Command::SetBindGroup(INPUT_GROUP, *inputs));
            }
        }
        if geometry != u32::MAX && self.bound.2 != Some(geometry) {
            let ((vertices, size), indices) = self.made.geometry[geometry as usize];
            self.w.push(Command::SetVertexBuffer(0, vertices, 0, size));
            if let Some((indices, size)) = indices {
                let format = IndexFormat::Uint32;
                self.w
                    .push(Command::SetIndexBuffer(indices, format, 0, size));
            }
        }
        self.bound = (
            true,
            Some(pipeline),
            if geometry == u32::MAX {
                self.bound.2
            } else {
                Some(geometry)
            },
        );
        for &(span_start, span_end) in spans {
            let instances = if span_start > 0 {
                if let Some(group) = self.zero_base.find(self.producer, span_start, span_end) {
                    self.w.push(Command::SetBindGroup(0, group));
                    self.bound_zero = true;
                    Span {
                        start: 0,
                        end: span_end - span_start,
                    }
                } else {
                    Span {
                        start: span_start,
                        end: span_end,
                    }
                }
            } else {
                if self.bound_zero {
                    self.w.push(Command::SetBindGroup(0, core[self.now]));
                    self.bound_zero = false;
                }
                Span {
                    start: span_start,
                    end: span_end,
                }
            };
            let (start, end) = (first, first + count);
            self.w.commands.push(match indexed {
                true => Command::DrawIndexed(Span { start, end }, base, instances),
                false => {
                    let from = |vertex: u32| (vertex as i64 + base as i64) as u32;
                    let (start, end) = (from(start), from(end));
                    Command::Draw(Span { start, end }, instances)
                }
            });
        }
    }
}

impl crate::Renderer {
    /// After a lost device: rebuilds in `generation`, as
    /// [`crate::Renderer::rebuild`] does, and fixes `format` as the new
    /// generation's target format, before anything in it is made: a host's new
    /// surface may take another format. The format changes only with the
    /// generation. Refused before anything changes: a format
    /// [`crate::Renderer::set_target_format`] refuses, and a generation no
    /// later than the newest the renderer has held, even after a rebuild to an
    /// earlier one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn rebuild_for(&mut self, generation: u32, format: Format) -> Result<(), String> {
        if !matches!(format, Format::Rgba8Unorm | Format::Bgra8Unorm) {
            return Err(format!(
                "unsupported game target format {format:?}; fix: use Rgba8Unorm or Bgra8Unorm"
            ));
        }
        if generation <= self.gpu.newest && !self.fault(RenderFault::RetargetInPlace) {
            return Err(format!(
                "generation {generation} is no later than {}; fix: rebuild_for a new generation",
                self.gpu.newest
            ));
        }
        self.rebuild(generation);
        self.gpu.target_format = format;
        self.target_format_fixed = true;
        Ok(())
    }
}
