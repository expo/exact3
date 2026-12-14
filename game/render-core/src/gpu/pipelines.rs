//! Producer resource creation (`make`), render pipeline description, alternate
//! pipeline variants, and lazy pipeline materialization.

use super::*;
use crate::producer::{variant_index, Blend, Pipeline, Registered, Role};
use crate::records::bytes_of;

impl Gpu {
    /// Makes what a producer registered and never grows: its shader, textures,
    /// samplers, geometry buffers, layouts and pipelines; on a native host, by
    /// the shader's key where one is installed.
    #[inline(never)]
    pub(super) fn make<const MULTI: bool>(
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
        let mut textures = Vec::with_capacity(registered.textures.len() + registered.arrays.len());
        for image in &registered.textures {
            let (texture, view) = (image.make)(self, w, image);
            bind_fragment(&mut entries, image.binding, BindingKind::Texture);
            textures.push((image.binding, texture, view));
        }
        if let Some(hooks) = registered.layers {
            (hooks.make)(self, w, registered, &mut entries, &mut textures);
        }
        let mut samplers = Vec::with_capacity(registered.samplers.len());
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
            let kind = match desc.compare {
                Some(_) => BindingKind::ComparisonSampler,
                None => BindingKind::Sampler,
            };
            bind_fragment(&mut entries, binding, kind);
            samplers.push((binding, sampler));
        }
        if let Some(pixel) = pixel {
            pixel.make_uniform(self, w, i, &mut entries);
        }
        let mut geometry = Vec::with_capacity(registered.geometry.len());
        for registered in &mut registered.geometry {
            let mut buffer = |mirror: &mut Mirror, usage, which: usize| {
                mirror.replay(registered.arrival.as_ref().map(|a| &a[which]));
                let size = mirror.byte_len();
                (self.buffer(w, size, usage), size)
            };
            let vertices = buffer(&mut registered.vertices, BufferUsage::VERTEX, 0);
            let indices = registered.indices.as_mut().map(|m| {
                let (handle, _) = buffer(m, BufferUsage::INDEX, 1);
                let elements = u64::from(registered.elements);
                match m.stride() {
                    2 => (handle, IndexFormat::Uint16, elements * 2),
                    _ => (handle, IndexFormat::Uint32, elements * 4),
                }
            });
            geometry.push((vertices, indices));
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
                    let kind = match kind {
                        Sampled::Color => BindingKind::Texture,
                        Sampled::Depth => BindingKind::DepthTexture,
                    };
                    bind_fragment(&mut sample_entries, binding, kind);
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
                        bind_fragment(&mut sample_entries, binding, BindingKind::Sampler);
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
            || (!Self::NO_POST && self.has_lit_post && !pipeline.linear)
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

    pub(super) fn variant(&self, producer: usize) -> Option<&PipelineVariants> {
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
        use BlendFactor::{One, OneMinusSrcAlpha, SrcAlpha, Zero};
        let add = |src, dst| BlendComponent {
            src,
            dst,
            operation: BlendOp::Add,
        };
        let blend = match pipeline.blend {
            Blend::Alpha if !self.fault(RenderFault::BlendIgnored) => Some(BlendState {
                color: add(SrcAlpha, OneMinusSrcAlpha),
                alpha: add(One, OneMinusSrcAlpha),
            }),
            Blend::Add if !self.fault(RenderFault::BlendIgnored) => {
                let src = if self.fault(RenderFault::AddAlphaChanges) {
                    One
                } else {
                    Zero
                };
                Some(BlendState {
                    color: add(SrcAlpha, One),
                    alpha: add(src, One),
                })
            }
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
            cull: pipeline.cull_mode(),
            front: FrontFace::Ccw,
        }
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
        let Some(pending) = pending else {
            return;
        };
        self.lazy_left -= 1;
        self.write_pipeline(w, i, p as usize, slot, pending);
    }

    fn write_pipeline(
        &self,
        w: &mut Writer,
        i: usize,
        p: usize,
        slot: &Slot,
        (layout, shader, color_only): PendingPipeline,
    ) {
        let pipeline = &slot.registered.pipelines[p];
        let samples = self.pipeline_samples(&slot.registered, pipeline);
        let desc = self.describe(w, pipeline, layout, shader, color_only, samples);
        let handle = self.made[i].pipelines[p].handle;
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
}

impl crate::Renderer {
    /// Describes pending default pipelines for one producer after its resources
    /// have been made. The preferred vertex entry comes first. These commands
    /// are hints only. Never submit them as a frame or publish their handles.
    pub fn pipeline_hints(&self, producer: &str, first: &str) -> Frame {
        let mut w = Writer::default();
        for (i, row) in self.gpu.lazy.iter().enumerate() {
            let slot = &self.slots[i];
            if slot.registered.name != producer {
                continue;
            }
            for priority in [true, false] {
                for (p, pending) in row.iter().enumerate() {
                    if let Some(pending) = pending {
                        if (slot.registered.pipelines[p].vertex == first) == priority {
                            self.gpu.write_pipeline(&mut w, i, p, slot, *pending);
                        }
                    }
                }
            }
        }
        Frame {
            commands: w.commands,
            bytes: w.bytes,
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
