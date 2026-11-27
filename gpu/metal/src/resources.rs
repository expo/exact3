use super::*;
use objc2_foundation::NSString;

pub(super) type Map = BTreeMap<(u32, u32), Object>;
pub(super) struct Resources<'a> {
    pub live: &'a Map,
    pub staged: &'a Map,
}
pub(super) enum Object {
    Buffer(Obj<dyn MTLBuffer>),
    Texture(TextureData),
    View(Obj<dyn MTLTexture>),
    Shader(ShaderKey),
    Group(BTreeMap<u32, Bound>),
    Pipeline(Box<Pipeline>),
    Sampler(Obj<dyn MTLSamplerState>),
}
pub(super) struct TextureData {
    pub raw: Obj<dyn MTLTexture>,
    pub desc: TextureDesc,
    pub levels: u32,
}
pub(super) enum Bound {
    Buffer(Obj<dyn MTLBuffer>, usize, u64),
    Texture(Obj<dyn MTLTexture>),
    Sampler(Obj<dyn MTLSamplerState>),
}
pub(super) struct Pipeline {
    pub state: Obj<dyn MTLRenderPipelineState>,
    pub depth: Option<Obj<dyn MTLDepthStencilState>>,
    pub desc: PipelineDesc,
    pub stages: Vec<MetalStageSlots>,
    pub minimums: validate::BindingSizes,
}
#[derive(Default)]
pub(super) struct StagedResources {
    pub objects: Map,
    pub archive: Vec<archive::Entry>,
}
struct PreparedPipeline {
    archive_key: Option<archive::PipelineKey>,
    descriptor: Retained<MTLRenderPipelineDescriptor>,
    depth: Option<Obj<dyn MTLDepthStencilState>>,
    desc: PipelineDesc,
    stages: Vec<MetalStageSlots>,
    minimums: validate::BindingSizes,
}
type PipelineBatch = Vec<(u32, u32, Result<PreparedPipeline, String>)>;
const PIPELINE_BATCH: usize = 8;

impl StagedResources {
    fn insert_pipeline(
        &mut self,
        id: u32,
        prepared: PreparedPipeline,
        state: Obj<dyn MTLRenderPipelineState>,
    ) {
        if let Some(key) = prepared.archive_key {
            self.archive.push((key, prepared.descriptor));
        }
        self.objects.insert(
            (Kind::RenderPipeline as u32, id),
            Object::Pipeline(Box::new(Pipeline {
                state,
                depth: prepared.depth,
                desc: prepared.desc,
                stages: prepared.stages,
                minimums: prepared.minimums,
            })),
        );
    }
}
macro_rules! access {
    ($name:ident,$kind:ident,$variant:ident,$t:ty) => {
        pub fn $name(&self, index: u32) -> &$t {
            let key = (Kind::$kind as u32, index);
            let Object::$variant(value) = self.staged.get(&key).unwrap_or_else(|| &self.live[&key])
            else {
                unreachable!("validated resource kind")
            };
            value
        }
    };
}
impl Resources<'_> {
    access!(buffer, Buffer, Buffer, Obj<dyn MTLBuffer>);
    access!(texture, Texture, Texture, TextureData);
    access!(view, TextureView, View, Obj<dyn MTLTexture>);
    access!(sampler, Sampler, Sampler, Obj<dyn MTLSamplerState>);
    access!(shader, ShaderModule, Shader, ShaderKey);
    access!(group,BindGroup,Group,BTreeMap<u32,Bound>);
    access!(pipeline, RenderPipeline, Pipeline, Pipeline);
}
impl MetalDevice {
    pub(super) fn stage(
        &mut self,
        frame: &Frame,
        mut minimums: BTreeMap<u32, validate::BindingSizes>,
    ) -> Result<StagedResources, Refusal> {
        let mut staged = StagedResources::default();
        let mut pending = PipelineBatch::new();
        for (index, cmd) in frame.commands.iter().enumerate() {
            let Some((kind, id)) = create_key(cmd) else {
                continue;
            };
            if !pending.is_empty() && !matches!(kind, Kind::RenderPipeline | Kind::ShaderModule) {
                self.finish_pipelines(&mut pending, &mut staged)?;
            }
            let fail = |reason: String| Refusal {
                command_index: index as u32,
                reason,
            };
            #[cfg(debug_assertions)]
            if self.fail_allocation.is_some() && !pending.is_empty() {
                self.finish_pipelines(&mut pending, &mut staged)?;
            }
            #[cfg(debug_assertions)]
            if matches!(
                kind,
                Kind::Texture | Kind::Buffer | Kind::Sampler | Kind::RenderPipeline
            ) && let Some(n) = &mut self.fail_allocation
            {
                *n -= 1;
                if *n == 0 {
                    self.fail_allocation = None;
                    #[cfg(all(test, target_os = "macos"))]
                    if self.seed == tests::Seed::KeepStagedBuffer {
                        self.resources.extend(staged.objects);
                    }
                    return Err(fail("injected allocation failure".into()));
                }
            }
            let r = Resources {
                live: &self.resources,
                staged: &staged.objects,
            };
            let object = match cmd {
                Command::CreateBuffer(_, d) => {
                    self.count.allocations(1);
                    let buffer = self
                        .raw
                        .newBufferWithLength_options(
                            d.size as usize,
                            MTLResourceOptions::StorageModeShared,
                        )
                        .ok_or_else(|| {
                            fail("Metal buffer allocation failed; fix: reduce size".into())
                        })?;
                    #[cfg(debug_assertions)]
                    if self.fail_allocation.is_some() {
                        self.staged_probe = Some(objc2::rc::Weak::from_retained(&buffer));
                    }
                    #[cfg(all(test, target_os = "macos", debug_assertions))]
                    let skip_zero = {
                        tests::poison_new_buffer(&buffer);
                        self.seed == tests::Seed::SkipBufferZero
                    };
                    #[cfg(not(all(test, target_os = "macos", debug_assertions)))]
                    let skip_zero = false;
                    if !skip_zero {
                        ffi::zero(&buffer);
                    }
                    Object::Buffer(buffer)
                }
                Command::CreateTexture(_, d) | Command::CreateMipTexture(_, d, _) => {
                    let levels = if let Command::CreateMipTexture(_, _, n) = cmd {
                        *n
                    } else {
                        1
                    };
                    self.count.allocations(1);
                    let raw = ffi::texture(&self.raw, d, levels).ok_or_else(|| {
                        fail("Metal texture allocation failed; fix: reduce dimensions".into())
                    })?;
                    Object::Texture(TextureData {
                        raw,
                        desc: d.clone(),
                        levels,
                    })
                }
                Command::CreateTextureView(_, t) => Object::View(r.texture(t.index).raw.clone()),
                Command::CreateSampler(_, d) => {
                    self.count.allocations(1);
                    Object::Sampler(
                        sampler(&self.raw, d)
                            .ok_or_else(|| fail("Metal sampler allocation failed".into()))?,
                    )
                }
                Command::CreateBakedShaderModule(_, key, _) => Object::Shader(*key),
                Command::CreateBindGroup(_, _, entries) => Object::Group(
                    entries
                        .iter()
                        .map(|b| {
                            let resource = match b.resource {
                                BindingResource::Buffer(h, off, size) => {
                                    Bound::Buffer(r.buffer(h.index).clone(), off as usize, size)
                                }
                                BindingResource::Texture(h) => {
                                    Bound::Texture(r.view(h.index).clone())
                                }
                                BindingResource::Sampler(h) => {
                                    Bound::Sampler(r.sampler(h.index).clone())
                                }
                            };
                            (b.binding, resource)
                        })
                        .collect(),
                ),
                Command::CreateRenderPipeline(_, d) => {
                    let key = (
                        *r.shader(d.shader.index),
                        vertex_layouts_digest(&d.vertices),
                    );
                    let prepared = self
                        .shaders
                        .get(&key)
                        .ok_or_else(|| {
                            format!("missing Metal variant {key:?}; fix: bake this vertex layout")
                        })
                        .and_then(|(variant, library)| {
                            prepare_pipeline(
                                &self.raw,
                                frame,
                                d,
                                variant,
                                library,
                                minimums.remove(&id).unwrap_or_default(),
                                &mut self.count,
                            )
                            .map(|mut prepared| {
                                if matches!(self.archive, Some(archive::Archive::Collect(_))) {
                                    prepared.archive_key = Some(archive::PipelineKey::new(
                                        variant,
                                        &prepared.stages,
                                        d,
                                    ));
                                }
                                prepared
                            })
                        });
                    let failed = prepared.is_err();
                    pending.push((index as u32, id, prepared));
                    if failed || pending.len() == PIPELINE_BATCH {
                        self.finish_pipelines(&mut pending, &mut staged)?;
                    }
                    continue;
                }
                _ => continue,
            };
            staged.objects.insert((kind as u32, id), object);
        }
        if !pending.is_empty() {
            self.finish_pipelines(&mut pending, &mut staged)?;
        }
        Ok(staged)
    }

    fn finish_pipelines(
        &mut self,
        pending: &mut PipelineBatch,
        staged: &mut StagedResources,
    ) -> Result<(), Refusal> {
        let archive = self.archive.as_ref();
        let parallel = pending.len() > 1 && !matches!(archive, Some(archive::Archive::Loaded(..)));
        let mut waiting = Vec::new();
        let mut failure = None;
        for (command_index, id, prepared) in pending.drain(..) {
            let prepared = match prepared {
                Ok(p) => p,
                Err(reason) => {
                    failure = Some(Refusal {
                        command_index,
                        reason,
                    });
                    break;
                }
            };
            self.count.pipelines_created(1);
            if parallel {
                let result = ffi::start_pipeline(&self.raw, &prepared.descriptor);
                waiting.push((command_index, id, prepared, result));
            } else {
                let state =
                    archive::pipeline(archive, &self.raw, &prepared.descriptor).map_err(|e| {
                        Refusal {
                            command_index,
                            reason: e.to_string(),
                        }
                    })?;
                staged.insert_pipeline(id, prepared, state);
            }
        }
        // Even on refusal, finish all issued requests and report the earliest command.
        for (command_index, id, prepared, result) in waiting {
            match result
                .recv()
                .unwrap_or_else(|_| Err("Metal pipeline completion abandoned".into()))
            {
                Ok(state) => staged.insert_pipeline(id, prepared, state),
                Err(reason)
                    if failure
                        .as_ref()
                        .is_none_or(|e| command_index < e.command_index) =>
                {
                    failure = Some(Refusal {
                        command_index,
                        reason,
                    });
                }
                Err(_) => {}
            }
        }
        failure.map_or(Ok(()), Err)
    }
}
fn sampler(
    device: &ProtocolObject<dyn MTLDevice>,
    d: &SamplerDesc,
) -> Option<Obj<dyn MTLSamplerState>> {
    let s = MTLSamplerDescriptor::new();
    let address = match d.address {
        AddressMode::ClampToEdge => MTLSamplerAddressMode::ClampToEdge,
        AddressMode::Repeat => MTLSamplerAddressMode::Repeat,
        AddressMode::MirrorRepeat => MTLSamplerAddressMode::MirrorRepeat,
    };
    let filter = |f| match f {
        Filter::Nearest => MTLSamplerMinMagFilter::Nearest,
        Filter::Linear => MTLSamplerMinMagFilter::Linear,
    };
    s.setSAddressMode(address);
    s.setTAddressMode(address);
    s.setRAddressMode(address);
    s.setMinFilter(filter(d.min));
    s.setMagFilter(filter(d.mag));
    s.setMipFilter(match d.mipmap {
        Filter::Linear => MTLSamplerMipFilter::Linear,
        Filter::Nearest => MTLSamplerMipFilter::Nearest,
    });
    s.setCompareFunction(compare(d.compare.unwrap_or(Compare::Never)));
    device.newSamplerStateWithDescriptor(&s)
}

fn prepare_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    frame: &Frame,
    d: &PipelineDesc,
    variant: &BakedMetalVariant,
    library: &ProtocolObject<dyn MTLLibrary>,
    minimums: validate::BindingSizes,
    count: &mut MetalCounters,
) -> Result<PreparedPipeline, String> {
    let desc = MTLRenderPipelineDescriptor::new();
    let mut stages = Vec::new();
    for (stage, range) in [
        (Stages::Vertex, Some(d.vertex_entry)),
        (Stages::Fragment, d.fragment_entry),
    ] {
        let Some(range) = range else { continue };
        let name = arena(frame, range)?;
        let slots = variant
            .stages
            .iter()
            .find(|s| s.stage == stage && s.entry_wgsl.as_bytes() == name)
            .ok_or("missing Metal stage map")?;
        if stage == Stages::Vertex && slots.vertex_buffer_slots.len() != d.vertices.len() {
            return Err(
                "Metal vertex slot map differs from the baked layout; fix: rebake the variant"
                    .into(),
            );
        }
        let function = library
            .newFunctionWithName(&NSString::from_str(&slots.entry_msl))
            .ok_or("missing function in Metal library")?;
        if stage == Stages::Vertex {
            desc.setVertexFunction(Some(&function));
        } else {
            desc.setFragmentFunction(Some(&function));
        }
        stages.push(slots.clone());
    }
    desc.setRasterSampleCount(samples(d.samples));
    for (i, t) in d.targets.iter().enumerate() {
        let color = ffi::pipeline_color(&desc, i);
        color.setPixelFormat(pixel_format(t.format));
        // Metal numbers the four channel bits from alpha to red.
        color.setWriteMask(MTLColorWriteMask(
            (t.write_mask.reverse_bits() >> 28) as usize,
        ));
        if let Some(b) = &t.blend {
            color.setBlendingEnabled(true);
            color.setSourceRGBBlendFactor(factor(b.color.src));
            color.setDestinationRGBBlendFactor(factor(b.color.dst));
            color.setRgbBlendOperation(blend_op(b.color.operation));
            color.setSourceAlphaBlendFactor(factor(b.alpha.src));
            color.setDestinationAlphaBlendFactor(factor(b.alpha.dst));
            color.setAlphaBlendOperation(blend_op(b.alpha.operation));
        }
    }
    if let Some(state) = &d.depth {
        desc.setDepthAttachmentPixelFormat(pixel_format(state.format));
    }
    let depth = if let Some(state) = d
        .depth
        .as_ref()
        .filter(|s| s.write || s.compare != Compare::Always)
    {
        let ds = MTLDepthStencilDescriptor::new();
        ds.setDepthCompareFunction(compare(state.compare));
        ds.setDepthWriteEnabled(state.write);
        count.allocations(1);
        Some(
            device
                .newDepthStencilStateWithDescriptor(&ds)
                .ok_or("Metal depth state allocation failed")?,
        )
    } else {
        None
    };
    Ok(PreparedPipeline {
        archive_key: None,
        descriptor: desc,
        depth,
        desc: d.clone(),
        stages,
        minimums,
    })
}
pub(super) fn samples(s: SampleCount) -> usize {
    match s {
        SampleCount::One => 1,
        SampleCount::Two => 2,
        SampleCount::Four => 4,
    }
}
macro_rules! convert{
    ($name:ident,$src:ident,$dst:ident, $($from:ident => $to:ident),+) =>{
        pub(super) fn $name(v:$src)->$dst {match v {$($src::$from=>$dst::$to),+}}
    }
}
convert!(pixel_format,Format,MTLPixelFormat,Rgba8Unorm=>RGBA8Unorm,Rgba8UnormSrgb=>RGBA8Unorm_sRGB,Bgra8Unorm=>BGRA8Unorm,Bgra8UnormSrgb=>BGRA8Unorm_sRGB,Depth32Float=>Depth32Float,R8Unorm=>R8Unorm,Rgba16Float=>RGBA16Float);
convert!(compare,Compare,MTLCompareFunction,Never=>Never,Less=>Less,Equal=>Equal,LessEqual=>LessEqual,Greater=>Greater,NotEqual=>NotEqual,GreaterEqual=>GreaterEqual,Always=>Always);
convert!(factor,BlendFactor,MTLBlendFactor,Zero=>Zero,One=>One,Src=>SourceColor,OneMinusSrc=>OneMinusSourceColor,SrcAlpha=>SourceAlpha,OneMinusSrcAlpha=>OneMinusSourceAlpha,Dst=>DestinationColor,OneMinusDst=>OneMinusDestinationColor,DstAlpha=>DestinationAlpha,OneMinusDstAlpha=>OneMinusDestinationAlpha);
convert!(blend_op,BlendOp,MTLBlendOperation,Add=>Add,Subtract=>Subtract,ReverseSubtract=>ReverseSubtract,Min=>Min,Max=>Max);
convert!(primitive,Topology,MTLPrimitiveType,PointList=>Point,LineList=>Line,LineStrip=>LineStrip,TriangleList=>Triangle,TriangleStrip=>TriangleStrip);
