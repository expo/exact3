//! The device resources of one generation, and the commands that make, grow and
//! fill them. Nothing here calls a GPU library: every effect is a command appended
//! to a frame.

#[path = "buffers.rs"]
pub(crate) mod buffers;

use crate::layers::{LayerWrite, LAYER_BYTES};
use crate::mirror::{capacity, Mirror};
use crate::pixel::PixelHook;
use crate::poses::{Poses, POSE_BYTES};
use crate::producer::{Blend, Pipeline, Registered, Role, Sampled};
use crate::records::{bytes_of, RECORD_BYTES};
use crate::renderer::{RenderFault, Slot};
use crate::{INPUT_GROUP, PRODUCER_GROUP};
use exact_game_core::data::{KeyMap, PackKey};
use exact_gpu_device::*;

/// The renderer allocates every handle it makes from this index up, in each kind.
/// A host keeps the handles it makes itself (its targets) below it.
pub const HANDLE_BASE: u32 = 1 << 20;

/// The format of a target: a host makes each view's target a single-sample texture
/// of this format and the view's size in pixels, usable as a render attachment.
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

/// A frame being written.
#[derive(Default)]
pub(crate) struct Writer {
    pub commands: Vec<Command>,
    pub bytes: Vec<u8>,
    /// Bytes written to buffers and textures.
    pub written: u64,
}

impl Writer {
    #[inline(never)]
    pub fn push(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub(crate) fn arena(&mut self, data: &[u8]) -> ByteRange {
        let offset = u32::try_from(self.bytes.len()).expect("a frame's bytes fit 4 GiB");
        self.bytes.extend_from_slice(data);
        let length = data.len() as u32;
        ByteRange { offset, length }
    }

    /// Writes bytes into a buffer at a byte offset.
    #[inline]
    pub fn write(&mut self, buffer: Handle<Buffer>, offset: u64, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let bytes = self.arena(data);
        self.written += data.len() as u64;
        self.commands.push(Command::WriteBuffer {
            buffer,
            offset,
            bytes,
        });
    }

    /// Writes the runs of a mirror that were marked, where the mirror's first
    /// element is the buffer's element `base`.
    fn upload(&mut self, buffer: Handle<Buffer>, base: u32, mirror: &mut Mirror) {
        let stride = mirror.stride() as u64;
        for (start, end) in mirror.take() {
            let offset = (base + start) as u64 * stride;
            self.write(buffer, offset, mirror.bytes(start, end));
        }
    }

    fn destroy<K>(&mut self, kind: Kind, handle: Handle<K>) {
        let handle = Handle::new(handle.index, handle.generation);
        self.push(Command::Destroy(kind, handle));
    }
}

/// What the core's group and every producer share.
struct Base {
    layout: Handle<BindGroupLayout>,
    globals: Handle<Buffer>,
    /// The two generations of poses, and the slots each holds of the two ranges.
    pose: Option<[Handle<Buffer>; 2]>,
    capacity: (u32, u32),
}

/// One producer's resources.
struct Made {
    layout: Handle<BindGroupLayout>,
    /// Each pipeline, the layout of its input group when it samples a pass, and
    /// deferred creation arguments until its first drawn batch when lazy.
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
    inputs: Vec<((u32, u32), Inputs)>,
    extra: Option<Box<buffers::Buffers>>,
}

type Inputs = (Handle<BindGroup>, Vec<Handle<TextureView>>);
type PendingPipeline = (Handle<PipelineLayout>, Handle<ShaderModule>, bool);
type MadePipeline = (
    Handle<RenderPipeline>,
    Option<Handle<BindGroupLayout>>,
    Option<PendingPipeline>,
);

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
    depth: bool,
    format: Format,
    attachment: Option<(Handle<Texture>, Handle<TextureView>)>,
}

type MsaaTarget = (([u32; 2], Format), (Handle<Texture>, Handle<TextureView>));

pub(crate) struct Gpu {
    /// The pixel clear's key, where the session installed keys.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) pixel_key: Option<exact_gpu_device::ShaderKey>,
    pub(crate) globals_bytes: u64,
    generation: u32,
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
    depths: KeyMap<[u32; 2], (Handle<Texture>, Handle<TextureView>)>,
    /// Bounded by the named pass targets declared in the renderer's pass schedule.
    named: Vec<((u32, &'static str), Named)>,
    pub(crate) samples: SampleCount,
    pub(crate) transient: bool,
    pub(crate) has_lit_post: bool,
    /// Multisample attachments keyed by `(size, format)`.
    msaa: Vec<MsaaTarget>,
    #[cfg(debug_assertions)]
    named_made: u64,
    #[cfg(debug_assertions)]
    named_released: u64,
    #[cfg(debug_assertions)]
    named_visited: u64,
}

fn storage(binding: u32, visibility: Stages) -> BindingLayout {
    BindingLayout {
        binding,
        visibility,
        kind: BindingKind::StorageRead,
    }
}

pub(crate) fn whole(binding: u32, buffer: Handle<Buffer>, bytes: u64) -> Binding {
    Binding {
        binding,
        resource: BindingResource::Buffer(buffer, 0, bytes),
    }
}

pub(crate) fn extent([width, height]: [u32; 2]) -> Size {
    Size { width, height }
}

impl Gpu {
    pub fn new(generation: u32, transient: bool) -> Gpu {
        Gpu {
            #[cfg(not(target_arch = "wasm32"))]
            pixel_key: None,
            globals_bytes: GLOBALS_BYTES,
            generation,
            writes: Vec::new(),
            external: false,
            layer_write: None,
            bound: LAYER_BYTES,
            #[cfg(debug_assertions)]
            layer_bytes: 0,
            next: HANDLE_BASE,
            faults: 0,
            base: None,
            made: Vec::new(),
            targets: KeyMap::new(),
            depths: KeyMap::new(),
            named: Vec::new(),
            samples: SampleCount::One,
            transient,
            has_lit_post: false,
            msaa: Vec::new(),
            #[cfg(debug_assertions)]
            named_made: 0,
            #[cfg(debug_assertions)]
            named_released: 0,
            #[cfg(debug_assertions)]
            named_visited: 0,
        }
    }

    pub(crate) fn is_prepared(&self) -> bool {
        !self.made.is_empty()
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

    /// The multisample attachment of a size and format, made when absent.
    #[inline(never)]
    pub fn msaa_attachment(
        &mut self,
        w: &mut Writer,
        size: [u32; 2],
        format: Format,
    ) -> Handle<TextureView> {
        let key = (size, format);
        if let Some((_, (_, view))) = self.msaa.iter().find(|(k, _)| *k == key) {
            return *view;
        }
        let usage = if self.transient {
            TextureUsage::RENDER_ATTACHMENT | TextureUsage::TRANSIENT
        } else {
            TextureUsage::RENDER_ATTACHMENT
        };
        let (texture, view) = self.make_texture_sampled(w, size, format, usage, self.samples);
        self.msaa.push((key, (texture, view)));
        view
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
            capacity(entities).max(base.capacity.0),
            capacity(instances).max(base.capacity.1),
        );
        let regrown = old.is_none() || base.capacity != want;
        if regrown {
            if let Some(old) = old {
                w.destroy(Kind::Buffer, old[0]);
                w.destroy(Kind::Buffer, old[1]);
            }
            let size = (want.0 + want.1) as u64 * POSE_BYTES as u64;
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
        let pose_bytes = (want.0 + want.1) as u64 * POSE_BYTES as u64;
        for (i, slot) in slots.iter_mut().enumerate() {
            if self.made.len() == i {
                let made = self.make::<MULTI>(
                    w,
                    layout,
                    i,
                    &mut slot.registered,
                    if MULTI {
                        slot.producer.step_pipelines()
                    } else {
                        None
                    },
                    &slot.shader.text,
                    #[cfg(not(target_arch = "wasm32"))]
                    slot.key,
                    pixel.as_deref_mut(),
                );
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
            debug_assert_eq!(strides[0], RECORD_BYTES as u64);
            let mut grown = false;
            for (b, mirror) in mirrors.into_iter().enumerate() {
                let have = self.made[i].buffers[b];
                let want = capacity(wants[b]).max(have.map_or(0, |have| have.1));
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
                            row as u64 * POSE_BYTES as u64,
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

    /// Whether a frame has made a producer's module.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn made_any(&self) -> bool {
        !self.made.is_empty()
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

    /// Makes what a producer registered and never grows: its shader, textures,
    /// samplers, geometry buffers, layouts and pipelines; on a native host, by
    /// the shader's key where one is installed.
    #[cfg_attr(not(target_arch = "wasm32"), allow(clippy::too_many_arguments))]
    #[inline(never)]
    fn make<const MULTI: bool>(
        &mut self,
        w: &mut Writer,
        core: Handle<BindGroupLayout>,
        i: usize,
        registered: &mut Registered,
        steps: Option<&crate::StepPipelines>,
        text: &str,
        #[cfg(not(target_arch = "wasm32"))] key: Option<exact_gpu_device::ShaderKey>,
        pixel: Option<&mut dyn PixelHook>,
    ) -> Made {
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
        for (binding, desc) in &registered.samplers {
            let binding = *binding;
            let sampler = self.handle();
            w.push(Command::CreateSampler(sampler, desc.clone()));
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
            let pending = if pipeline.lazy {
                Some((groups.0, shader, step.color_only))
            } else {
                self.push_pipeline::<MULTI>(
                    w,
                    handle,
                    pipeline,
                    (groups.0, shader, step.color_only),
                    registered.name == "post",
                );
                None
            };
            pipelines.push((handle, groups.1, pending));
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
            inputs: Vec::new(),
            extra,
        }
    }

    /// The device's description of a producer's pipeline.
    #[inline(never)]
    fn describe<const MULTI: bool>(
        &self,
        w: &mut Writer,
        pipeline: &Pipeline,
        layout: Handle<PipelineLayout>,
        shader: Handle<ShaderModule>,
        color_only: bool,
        is_post: bool,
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
                    false => TARGET_FORMAT,
                },
                blend,
                write_mask: 15,
            }],
            Role::DepthOnly => Vec::new(),
        };
        let dry = pipeline.role == Role::DepthOnly && self.fault(RenderFault::DepthOnlyDry);
        // Depth is reversed: a nearer fragment has the greater depth, and a later
        // record wins a tie, so records of one depth draw in their order.
        let depth = DepthState {
            format: Format::Depth32Float,
            write: pipeline.depth_write && !dry,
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
        let samples = if self.samples == SampleCount::One
            || pipeline.role == Role::DepthOnly
            || is_post
            || (self.has_lit_post && !pipeline.linear)
        {
            SampleCount::One
        } else {
            self.samples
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
            depth: (!(MULTI && color_only)).then_some(depth),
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

    /// What a target is known by, and its texture.
    pub fn key(target: &PresentTarget) -> (TargetKey, Handle<Texture>) {
        match target {
            PresentTarget::Surface { surface, texture } => {
                (TargetKey::Surface(surface.0), *texture)
            }
            PresentTarget::SharedTexture(texture) => (TargetKey::Texture(texture.index), *texture),
            PresentTarget::CompletedImage(image) => {
                (TargetKey::Texture(image.texture.index), image.texture)
            }
        }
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
        if let Some(old) = self.targets.remove(key) {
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
        self.sweep(w);
        view
    }

    /// Destroys what was made for a target: its view, and the depth texture of
    /// its size when nothing else is that size.
    pub fn retire(&mut self, w: &mut Writer, target: &PresentTarget) {
        if self.fault(RenderFault::RetireKeeps) {
            return;
        }
        if let Some(old) = self.targets.remove(Gpu::key(target).0) {
            w.destroy(Kind::TextureView, old.view);
        }
        self.sweep(w);
    }

    /// Destroys view depth textures whose size no view target uses.
    #[inline(never)]
    fn sweep(&mut self, w: &mut Writer) {
        let shared = self.fault(RenderFault::SharedDepth);
        let (targets, named) = (&self.targets, &self.named);
        self.depths.retain(|size, (texture, view)| {
            let target = targets.values().any(|target| target.pixels == size);
            let named = shared
                && named
                    .iter()
                    .any(|(_, named)| !named.depth && named.size == size);
            if !target && !named {
                w.destroy(Kind::TextureView, *view);
                w.destroy(Kind::Texture, *texture);
            }
            target || named
        });
        if !self.msaa.is_empty() {
            self.msaa.retain(|&((size, _), (texture, view))| {
                let keep = targets.values().any(|target| target.pixels == size)
                    || named
                        .iter()
                        .any(|(_, named)| !named.depth && named.size == size);
                if !keep {
                    w.destroy(Kind::TextureView, view);
                    w.destroy(Kind::Texture, texture);
                }
                keep
            });
        }
    }

    /// The depth view colour of a size is drawn against, made when there is none.
    #[inline(never)]
    pub fn depth(&mut self, w: &mut Writer, pixels: [u32; 2]) -> Handle<TextureView> {
        if let Some((_, view)) = self.depths.get(pixels) {
            return *view;
        }
        let (texture, view) = self.make_texture(
            w,
            pixels,
            Format::Depth32Float,
            TextureUsage::RENDER_ATTACHMENT,
        );
        self.depths.set(pixels, (texture, view));
        view
    }

    /// The view of the texture a schedule names, made when there is none of that
    /// name, size and format. A group that held the one before goes with it.
    #[inline(never)]
    pub fn named<const MULTI: bool>(
        &mut self,
        w: &mut Writer,
        view_id: u32,
        name: &'static str,
        size: [u32; 2],
        format: Format,
        color_only: bool,
    ) -> (Handle<TextureView>, Handle<TextureView>) {
        let shared = self.fault(RenderFault::SharedDepth);
        let depth = format == Format::Depth32Float;
        if let Some((_, n)) = self.named.iter().find(|(key, named)| {
            *key == (view_id, name)
                && named.size == size
                && named.format == format
                && (!MULTI || depth || named.attachment.is_none() == color_only)
        }) {
            return (n.view, n.attachment.map_or(n.view, |p| p.1));
        }
        if let Some(pos) = self
            .named
            .iter()
            .position(|(key, _)| *key == (view_id, name))
        {
            let (_, old) = self.named.swap_remove(pos);
            self.retire_named(w, old, false);
        }
        let (texture, view) = self.make_texture(
            w,
            size,
            format,
            TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
        );
        let attachment = if depth || MULTI && color_only {
            None
        } else if shared {
            let view = self.depth(w, size);
            Some((
                self.depths.get(size).expect("the shared depth exists").0,
                view,
            ))
        } else {
            Some(self.make_texture(
                w,
                size,
                Format::Depth32Float,
                TextureUsage::RENDER_ATTACHMENT,
            ))
        };
        let named = Named {
            texture,
            view,
            size,
            depth,
            format,
            attachment,
        };
        self.named.push(((view_id, name), named));
        #[cfg(debug_assertions)]
        {
            self.named_made += 1;
        }
        self.sweep(w);
        (view, attachment.map_or(view, |pair| pair.1))
    }

    /// The texture a schedule named, if a pass has drawn into one of that name.
    pub fn texture(&self, view: u32, name: &str) -> Option<Handle<Texture>> {
        self.named
            .iter()
            .find(|(key, _)| key.0 == view && key.1 == name)
            .map(|(_, n)| n.texture)
    }

    /// Makes the input group of a producer's pipeline, when it has none or a
    /// texture it held was made again.
    ///
    /// # Panics
    /// When a texture it samples is not of the kind the pipeline declared.
    #[inline(never)]
    pub fn inputs<const MULTI: bool>(
        &mut self,
        w: &mut Writer,
        view: u32,
        i: usize,
        p: u32,
        slot: &Slot,
    ) {
        let pipeline = &slot.registered.pipelines[p as usize];
        let name = slot.registered.name;
        let resolve = |texture: &'static str, kind: Sampled| {
            self.named
                .iter()
                .find(|(key, _)| key.0 == view && key.1 == texture)
                .map(|(_, n)| n)
                .filter(|named| named.depth == (kind == Sampled::Depth))
                .map(|named| named.view)
                .unwrap_or_else(|| {
                    crate::refusal::gpu_missing_sample(
                        name,
                        texture,
                        crate::refusal::sampled_name(kind),
                    )
                })
        };
        if self.fault(RenderFault::PostInputsAllocateBeforeCompare) {
            let seeded: Vec<_> = pipeline
                .samples
                .iter()
                .map(|&(_, texture, kind)| resolve(texture, kind))
                .collect();
            std::hint::black_box(seeded);
        }
        let key = (view, p);
        let at = self.made[i]
            .inputs
            .iter()
            .position(|(held, _)| *held == key);
        if at.is_some_and(|at| {
            let held = &self.made[i].inputs[at].1 .1;
            held.len() == pipeline.samples.len()
                && pipeline
                    .samples
                    .iter()
                    .zip(held)
                    .all(|(&(_, texture, kind), held)| resolve(texture, kind) == *held)
        }) {
            return;
        }
        let views: Vec<_> = pipeline
            .samples
            .iter()
            .map(|&(_, texture, kind)| resolve(texture, kind))
            .collect();
        if let Some(at) = at {
            let (_, (old, _)) = self.made[i].inputs.swap_remove(at);
            w.destroy(Kind::BindGroup, old);
        }
        let group = self.handle();
        let layout = self.made[i].pipelines[p as usize]
            .1
            .expect("a sampling pipeline");
        let mut entries = Vec::with_capacity(views.len());
        for (&(binding, _, _), &view) in pipeline.samples.iter().zip(&views) {
            entries.push(Binding {
                binding,
                resource: BindingResource::Texture(view),
            });
        }
        if MULTI {
            if let Some(binding) =
                crate::StepPipelines::get(slot.producer.step_pipelines(), p).filter_binding
            {
                entries.push(Binding {
                    binding,
                    resource: BindingResource::Sampler(
                        self.made[i]
                            .input_sampler
                            .expect("registered input sampler"),
                    ),
                });
            }
        }
        w.push(Command::CreateBindGroup(group, layout, entries));
        self.made[i].inputs.push((key, (group, views)));
    }

    pub fn release_named(&mut self, w: &mut Writer, view: u32) {
        let mut at = 0;
        while at < self.named.len() {
            #[cfg(debug_assertions)]
            {
                self.named_visited += 1;
            }
            if self.named[at].0 .0 != view {
                at += 1;
                continue;
            }
            let (_, old) = self.named.swap_remove(at);
            self.retire_named(w, old, true);
        }
        self.sweep(w);
    }

    #[cfg(debug_assertions)]
    pub fn named_counts(&self) -> (u64, u64, u64) {
        (self.named_made, self.named_released, self.named_visited)
    }

    fn retire_named(&mut self, w: &mut Writer, old: Named, view_removed: bool) {
        #[cfg(debug_assertions)]
        {
            self.named_released += 1;
        }
        for made in &mut self.made {
            made.inputs.retain(|(_, (group, views))| {
                let held = views.contains(&old.view)
                    || (view_removed
                        && old
                            .attachment
                            .is_some_and(|(_, depth)| views.contains(&depth)));
                if held {
                    w.destroy(Kind::BindGroup, *group);
                }
                !held
            });
        }
        w.destroy(Kind::TextureView, old.view);
        w.destroy(Kind::Texture, old.texture);
        if let Some((texture, depth)) = old.attachment {
            if view_removed || !self.fault(RenderFault::SharedDepth) {
                w.destroy(Kind::TextureView, depth);
                w.destroy(Kind::Texture, texture);
            }
        }
    }

    /// The textures a producer's own group holds, which a pass it draws in
    /// declares it reads.
    pub fn reads(&self, i: usize) -> impl Iterator<Item = Handle<Texture>> + '_ {
        self.made[i].textures.iter().map(|(_, texture, _)| *texture)
    }

    fn push_pipeline<const MULTI: bool>(
        &self,
        w: &mut Writer,
        handle: Handle<RenderPipeline>,
        pipeline: &Pipeline,
        (layout, shader, color_only): PendingPipeline,
        is_post: bool,
    ) {
        let desc = self.describe::<MULTI>(w, pipeline, layout, shader, color_only, is_post);
        w.push(Command::CreateRenderPipeline(handle, desc));
    }

    /// Creates a lazy pipeline on the device before its first drawn batch.
    pub fn ensure_pipeline<const MULTI: bool>(
        &mut self,
        w: &mut Writer,
        i: usize,
        pipeline: u32,
        registered: &Registered,
    ) {
        let Some(pending) = self.made[i].pipelines[pipeline as usize].2.take() else {
            return;
        };
        let handle = self.made[i].pipelines[pipeline as usize].0;
        self.push_pipeline::<MULTI>(
            w,
            handle,
            &registered.pipelines[pipeline as usize],
            pending,
            registered.name == "post",
        );
    }

    /// What writes one producer's draws of one pass, with generation `now` as the
    /// tick now.
    pub fn emit<'a>(&'a self, w: &'a mut Writer, view: u32, i: usize, now: usize) -> Emit<'a> {
        Emit {
            w,
            made: &self.made[i],
            view,
            now,
            bound: (false, None, None),
        }
    }
}

/// One producer's draws of one pass, as device commands. It sets a pipeline, a
/// group or a geometry's buffers when the batch before did not.
pub(crate) struct Emit<'a> {
    w: &'a mut Writer,
    made: &'a Made,
    now: usize,
    view: u32,
    /// Whether the groups are set, and the pipeline and the geometry that are.
    bound: (bool, Option<u32>, Option<u32>),
}

impl Emit<'_> {
    /// Draws `range` of a geometry (a first element, a count and a base vertex)
    /// through a pipeline, once for each span of instances. The batch was checked.
    #[inline(never)]
    pub fn batch(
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
            let (handle, _, _) = self.made.pipelines[pipeline as usize];
            self.w.push(Command::SetPipeline(handle));
            if let Some((_, (inputs, _))) = self
                .made
                .inputs
                .iter()
                .find(|(key, _)| *key == (self.view, pipeline))
            {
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
        for &(start, end) in spans {
            let instances = Span { start, end };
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
