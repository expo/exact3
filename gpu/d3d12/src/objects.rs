//! Native objects behind handles, and the staging of a frame's creations before any of them
//! is published (LLP 1187 D2: commit is all or nothing).
use crate::{
    D3d12Device, convert, ffi,
    states::{self, Catalog, Res, State},
};
use exact_gpu_device::*;
use exact_gpu_manifest::{
    dxil::{BakedDxilShader, SPECIAL_CONSTANTS_SPACE},
    vertex_layouts_digest,
};
use std::{cell::RefCell, collections::BTreeMap, ffi::CStr, rc::Rc};
use windows::Win32::Graphics::{Direct3D::D3D_PRIMITIVE_TOPOLOGY, Direct3D12::*, Dxgi::Common::*};

pub(crate) struct Texture {
    pub resource: ffi::Resource,
    pub desc: TextureDesc,
    pub levels: u32,
    pub native: D3D12_RESOURCE_DESC,
}

/// A view holds its texture's handle index and description, not the texture: a command that
/// names the view needs the texture live, which shared validation holds, and a submission
/// that used it keeps the texture through its retirement.
pub(crate) struct View {
    /// The texture's handle index, which keys its tracked states and reaches the texture.
    pub index: u32,
    pub desc: TextureDesc,
    pub target: Option<u32>,
    slots: Rc<RefCell<Slots>>,
}

impl Drop for View {
    fn drop(&mut self) {
        if let Some(slot) = self.target {
            let mut slots = self.slots.borrow_mut();
            let heap = if self.desc.format == Format::Depth32Float {
                &mut slots.dsv
            } else {
                &mut slots.rtv
            };
            heap.release(slot, 1);
        }
    }
}

/// A bind group's descriptors: a contiguous run in each shader-visible heap, in the order of
/// its layout's root signature tables, and the objects they name.
pub(crate) struct Group {
    pub views: Option<(u32, u32)>,
    pub samplers: Option<(u32, u32)>,
    /// What the descriptors read, each in the state its binding reads it in. The group holds
    /// none of them: a draw that reads it needs them live, which shared validation holds, and
    /// a submission that read it holds them through their retirement.
    pub reads: Vec<(Res, State)>,
    #[cfg(test)]
    seeded: Vec<Object>,
    slots: Rc<RefCell<Slots>>,
}

impl Drop for Group {
    fn drop(&mut self) {
        let mut slots = self.slots.borrow_mut();
        if let Some((start, n)) = self.views {
            slots.views.release(start, n);
        }
        if let Some((start, n)) = self.samplers {
            slots.samplers.release(start, n);
        }
    }
}

/// A root signature and, for each group slot, its view table and sampler table parameters.
pub(crate) struct Layout {
    pub root: ID3D12RootSignature,
    pub tables: Vec<(Option<u32>, Option<u32>)>,
}

pub(crate) struct Pipeline {
    pub state: ID3D12PipelineState,
    /// Each reflected buffer binding's least size, checked at every draw.
    pub minimums: crate::preflight::Minimums,
    pub layout: Rc<Layout>,
    pub topology: D3D_PRIMITIVE_TOPOLOGY,
    pub strides: Vec<u32>,
}

#[derive(Clone)]
pub(crate) enum Object {
    Buffer(Rc<ffi::Resource>),
    Texture(Rc<Texture>),
    View(Rc<View>),
    /// A sampler's description, and whether it compares.
    Sampler(D3D12_SAMPLER_DESC, bool),
    Shader(Rc<BakedDxilShader>),
    GroupLayout(Rc<Vec<BindingLayout>>),
    Group(Rc<Group>),
    Layout(Rc<Layout>),
    Pipeline(Rc<Pipeline>),
}

pub(crate) type Objects = BTreeMap<(u32, u32), Object>;

/// First-fit runs of free slots in one heap.
pub(crate) struct Runs(Vec<(u32, u32)>);

impl Runs {
    fn new(capacity: u32) -> Self {
        Self(vec![(0, capacity)])
    }
    fn take(&mut self, n: u32) -> Option<u32> {
        let i = self.0.iter().position(|&(_, len)| len >= n)?;
        let (start, len) = self.0[i];
        if len == n {
            self.0.remove(i);
        } else {
            self.0[i] = (start + n, len - n);
        }
        Some(start)
    }
    /// Whether every slot of `start..start + n` is free.
    #[cfg(test)]
    pub fn free(&self, start: u32, n: u32) -> bool {
        self.0
            .iter()
            .any(|&(s, len)| s <= start && start + n <= s + len)
    }

    fn release(&mut self, start: u32, n: u32) {
        let i = self.0.partition_point(|&(s, _)| s < start);
        self.0.insert(i, (start, n));
        if i + 1 < self.0.len() && self.0[i].0 + self.0[i].1 == self.0[i + 1].0 {
            self.0[i].1 += self.0.remove(i + 1).1;
        }
        if i > 0 && self.0[i - 1].0 + self.0[i - 1].1 == self.0[i].0 {
            self.0[i - 1].1 += self.0.remove(i).1;
        }
    }
}

pub(crate) struct Slots {
    pub views: Runs,
    pub samplers: Runs,
    pub rtv: Runs,
    pub dsv: Runs,
}

impl Slots {
    pub fn new(cx: &ffi::Context) -> Self {
        Self {
            views: Runs::new(cx.views.capacity),
            samplers: Runs::new(cx.samplers.capacity),
            rtv: Runs::new(cx.rtv.capacity),
            dsv: Runs::new(cx.dsv.capacity),
        }
    }
}

type Staged<T> = Result<T, (u32, &'static str, ffi::Error)>;

fn exhausted() -> ffi::Error {
    ffi::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY)
}

fn invalid() -> ffi::Error {
    ffi::Error::from(windows::Win32::Foundation::E_INVALIDARG)
}

/// The object a handle names, staged in this frame or live.
pub(crate) fn find<'a>(
    staged: &'a Objects,
    live: &'a Objects,
    kind: Kind,
    index: u32,
) -> &'a Object {
    let key = (kind as u32, index);
    staged
        .get(&key)
        .or_else(|| live.get(&key))
        .expect("validated handle")
}

/// The objects a frame names, staged in it or live, and the surfaces it acquired, as the
/// state tracker reads them.
pub(crate) struct Named<'a> {
    pub staged: &'a Objects,
    pub live: &'a Objects,
    pub acquired: &'a std::collections::BTreeSet<u32>,
}

impl Catalog for Named<'_> {
    fn subresources(&self, texture: u32) -> (u32, u32) {
        match find(self.staged, self.live, Kind::Texture, texture) {
            Object::Texture(t) => (t.levels, t.desc.layers.max(1)),
            _ => unreachable!("validated texture"),
        }
    }
    fn view(&self, view: u32) -> u32 {
        match find(self.staged, self.live, Kind::TextureView, view) {
            Object::View(v) => v.index,
            _ => unreachable!("validated view"),
        }
    }
    fn group(&self, group: u32) -> Vec<(Res, State)> {
        match find(self.staged, self.live, Kind::BindGroup, group) {
            Object::Group(g) => g.reads.clone(),
            _ => unreachable!("validated group"),
        }
    }
    fn presents(&self, surface: u32) -> bool {
        self.acquired.contains(&surface)
    }
    fn pipeline(&self, pipeline: u32) -> (u32, u32) {
        match find(self.staged, self.live, Kind::RenderPipeline, pipeline) {
            Object::Pipeline(p) => (p.layout.tables.len() as u32, p.strides.len() as u32),
            _ => unreachable!("validated pipeline"),
        }
    }
}

/// Creates the frame's new objects in command order. On a failure the staged objects drop
/// and nothing is published.
pub(crate) fn stage(device: &mut D3d12Device, frame: &Frame) -> Staged<Objects> {
    let mut staged = Objects::new();
    for (i, c) in frame.commands.iter().enumerate() {
        let i = i as u32;
        let Some((kind, index)) = create_key(c) else {
            continue;
        };
        let object = create(device, &staged, frame, c, i)?;
        staged.insert((kind as u32, index), object);
    }
    Ok(staged)
}

fn create(
    device: &mut D3d12Device,
    staged: &Objects,
    frame: &Frame,
    c: &Command,
    i: u32,
) -> Staged<Object> {
    let cx = device.cx.as_deref().expect(crate::OPEN);
    let live = &device.objects;
    use Command::*;
    Ok(match c {
        CreateBuffer(_, d) => {
            #[cfg(test)]
            if device.seed == crate::tests::Seed::FailSecondAllocation
                && staged.values().any(|o| matches!(o, Object::Buffer(_)))
            {
                return Err((i, "buffer", exhausted()));
            }
            // Preflight bounds the size to 2 GiB, so the rounding cannot overflow.
            let size = d
                .size
                .checked_next_multiple_of(256)
                .ok_or((i, "buffer size", invalid()))?;
            let buffer = cx
                .buffer(size, ffi::Memory::Device)
                .map_err(|e| (i, "buffer", e))?;
            device.counters.resources(1);
            Object::Buffer(Rc::new(buffer))
        }
        CreateTexture(_, d) | CreateMipTexture(_, d, _) => {
            let levels = match c {
                CreateMipTexture(_, _, levels) => *levels,
                _ => 1,
            };
            let attachment = d.usage.contains(TextureUsage::RENDER_ATTACHMENT);
            let depth = d.format == Format::Depth32Float;
            let native = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Alignment: 0,
                Width: d.size.width.into(),
                Height: d.size.height,
                // Preflight bounds layers to 2,048 and shared validation levels to the chain.
                DepthOrArraySize: u16::try_from(d.layers.max(1))
                    .map_err(|_| (i, "texture layers", invalid()))?,
                MipLevels: u16::try_from(levels).map_err(|_| (i, "texture levels", invalid()))?,
                Format: convert::resource_format(d),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: convert::samples(d.samples),
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: match (attachment, depth) {
                    (true, true) => D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                    (true, false) => D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    _ => D3D12_RESOURCE_FLAG_NONE,
                },
            };
            let resource = cx
                .texture(&native, D3D12_RESOURCE_STATE_COMMON)
                .map_err(|e| (i, "texture", e))?;
            device.counters.resources(1);
            Object::Texture(Rc::new(Texture {
                resource,
                desc: d.clone(),
                levels,
                native,
            }))
        }
        CreateTextureView(_, t) => {
            let Object::Texture(texture) = find(staged, live, Kind::Texture, t.index) else {
                unreachable!("validated texture")
            };
            let desc = &texture.desc;
            let target = if desc.usage.contains(TextureUsage::RENDER_ATTACHMENT) {
                let depth = desc.format == Format::Depth32Float;
                let mut slots = device.slots.borrow_mut();
                let heap = if depth {
                    &mut slots.dsv
                } else {
                    &mut slots.rtv
                };
                let slot = heap.take(1).ok_or((i, "render target slot", exhausted()))?;
                drop(slots);
                let samples = convert::samples(desc.samples);
                if depth {
                    cx.depth_target(&texture.resource, samples, slot);
                } else {
                    cx.render_target(
                        &texture.resource,
                        convert::view_format(desc.format),
                        samples,
                        slot,
                    );
                }
                Some(slot)
            } else {
                None
            };
            Object::View(Rc::new(View {
                desc: texture.desc.clone(),
                index: t.index,
                target,
                slots: device.slots.clone(),
            }))
        }
        CreateSampler(_, d) => Object::Sampler(convert::sampler(d, 1), d.compare.is_some()),
        CreateAnisotropicSampler(_, d, anisotropy) => {
            Object::Sampler(convert::sampler(d, *anisotropy), d.compare.is_some())
        }
        CreateBakedShaderModule(_, key, _) => Object::Shader(device.shaders[key].clone()),
        CreateShaderModule(..) => unreachable!("refused by preflight"),
        CreateBindGroupLayout(_, entries) => {
            let mut entries = entries.clone();
            entries.sort_by_key(|e| e.binding);
            Object::GroupLayout(Rc::new(entries))
        }
        CreateBindGroup(_, layout, entries) => {
            let Object::GroupLayout(layout) =
                find(staged, live, Kind::BindGroupLayout, layout.index)
            else {
                unreachable!("validated layout")
            };
            let layout = layout.clone();
            group(device, staged, &layout, entries, i)?
        }
        CreatePipelineLayout(_, groups) => {
            let mut parameters = vec![D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: SPECIAL_CONSTANTS_SPACE,
                        Num32BitValues: 3,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_VERTEX,
            }];
            // Ranges are kept apart per table so their addresses stay fixed while the
            // parameters that point at them are built.
            let mut ranges: Vec<Vec<D3D12_DESCRIPTOR_RANGE>> = Vec::new();
            let mut tables = Vec::new();
            for (space, g) in groups.iter().enumerate() {
                let Object::GroupLayout(entries) =
                    find(staged, live, Kind::BindGroupLayout, g.index)
                else {
                    unreachable!("validated layout")
                };
                let range = |kind, binding: u32, offset: u32| D3D12_DESCRIPTOR_RANGE {
                    RangeType: kind,
                    NumDescriptors: 1,
                    BaseShaderRegister: binding,
                    RegisterSpace: space as u32,
                    OffsetInDescriptorsFromTableStart: offset,
                };
                let (views, samplers) = split(entries);
                let mut table = (None, None);
                if !views.is_empty() {
                    table.0 = Some(ranges.len());
                    ranges.push(
                        views
                            .iter()
                            .enumerate()
                            .map(|(n, e)| {
                                let kind = if e.kind == BindingKind::Uniform {
                                    D3D12_DESCRIPTOR_RANGE_TYPE_CBV
                                } else {
                                    D3D12_DESCRIPTOR_RANGE_TYPE_SRV
                                };
                                range(kind, e.binding, n as u32)
                            })
                            .collect(),
                    );
                }
                if !samplers.is_empty() {
                    table.1 = Some(ranges.len());
                    ranges.push(
                        samplers
                            .iter()
                            .enumerate()
                            .map(|(n, e)| {
                                range(D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, e.binding, n as u32)
                            })
                            .collect(),
                    );
                }
                tables.push(table);
            }
            let mut params = Vec::new();
            for table in &mut tables {
                for slot in [&mut table.0, &mut table.1] {
                    if let Some(at) = *slot {
                        let list = &ranges[at];
                        params.push(D3D12_ROOT_PARAMETER {
                            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                            Anonymous: D3D12_ROOT_PARAMETER_0 {
                                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                                    NumDescriptorRanges: list.len() as u32,
                                    pDescriptorRanges: list.as_ptr(),
                                },
                            },
                            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                        });
                        *slot = Some(parameters.len() + params.len() - 1);
                    }
                }
            }
            parameters.extend(params);
            let root = cx.root_signature(&parameters).map_err(|_| {
                (
                    i,
                    "root signature",
                    ffi::Error::from(windows::Win32::Foundation::E_INVALIDARG),
                )
            })?;
            device.counters.root_signatures(1);
            Object::Layout(Rc::new(Layout {
                root,
                tables: tables
                    .into_iter()
                    .map(|(v, s)| (v.map(|p| p as u32), s.map(|p| p as u32)))
                    .collect(),
            }))
        }
        CreateRenderPipeline(_, desc) => {
            let pipeline = pipeline(device, staged, frame, desc).map_err(|e| (i, "pipeline", e))?;
            device.counters.pipelines(1);
            Object::Pipeline(Rc::new(pipeline))
        }
        _ => unreachable!("creation commands only"),
    })
}

/// A layout's entries in table order: views (uniforms, storage and textures), then samplers,
/// each by binding.
pub(crate) fn split(entries: &[BindingLayout]) -> (Vec<&BindingLayout>, Vec<&BindingLayout>) {
    entries.iter().partition(|e| {
        !matches!(
            e.kind,
            BindingKind::Sampler | BindingKind::ComparisonSampler
        )
    })
}

fn group(
    device: &D3d12Device,
    staged: &Objects,
    layout: &[BindingLayout],
    entries: &[Binding],
    i: u32,
) -> Staged<Object> {
    let cx = device.cx.as_deref().expect(crate::OPEN);
    let live = &device.objects;
    let (views, samplers) = split(layout);
    let mut slots = device.slots.borrow_mut();
    let take = |runs: &mut Runs, n: usize| -> Staged<Option<(u32, u32)>> {
        if n == 0 {
            return Ok(None);
        }
        let start = runs
            .take(n as u32)
            .ok_or((i, "descriptor slots", exhausted()))?;
        Ok(Some((start, n as u32)))
    };
    let view_run = take(&mut slots.views, views.len())?;
    let sampler_run = match take(&mut slots.samplers, samplers.len()) {
        Ok(run) => run,
        Err(e) => {
            if let Some((start, n)) = view_run {
                slots.views.release(start, n);
            }
            return Err(e);
        }
    };
    drop(slots);
    let mut out = Group {
        views: view_run,
        samplers: sampler_run,
        reads: vec![],
        #[cfg(test)]
        seeded: vec![],
        slots: device.slots.clone(),
    };
    let resource = |binding: u32| {
        &entries
            .iter()
            .find(|e| e.binding == binding)
            .expect("validated binding")
            .resource
    };
    for (n, entry) in views.iter().enumerate() {
        let slot = view_run.expect("views present").0 + n as u32;
        match (resource(entry.binding), entry.kind) {
            (&BindingResource::Buffer(h, offset, size), kind) => {
                let Object::Buffer(buffer) = find(staged, live, Kind::Buffer, h.index) else {
                    unreachable!("validated buffer")
                };
                // Buffers are at most 2 GiB (preflight), so each view length fits 32 bits.
                let length = |n: u64| u32::try_from(n).map_err(|_| (i, "view length", invalid()));
                if kind == BindingKind::Uniform {
                    let size = (size.next_multiple_of(256)).min(buffer.size - offset);
                    cx.constants(buffer, offset, length(size)?, slot);
                } else {
                    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_TYPELESS,
                        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Buffer: D3D12_BUFFER_SRV {
                                FirstElement: offset / 4,
                                // The view ends at the binding's last whole word: a
                                // partial word past it reads zero, as a load outside the
                                // binding does.
                                NumElements: length(size / 4)?,
                                StructureByteStride: 0,
                                Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                            },
                        },
                    };
                    cx.shader_resource(buffer, &desc, slot);
                }
                out.reads.push((
                    Res::Buffer(h.index),
                    states::binding(kind, entry.visibility),
                ));
                #[cfg(test)]
                if device.seed == crate::tests::Seed::GroupsHoldWhatTheyName {
                    out.seeded.push(Object::Buffer(buffer.clone()));
                }
            }
            (&BindingResource::Texture(v), kind) => {
                let Object::View(view) = find(staged, live, Kind::TextureView, v.index) else {
                    unreachable!("validated view")
                };
                let Object::Texture(texture) = find(staged, live, Kind::Texture, view.index) else {
                    unreachable!("validated texture")
                };
                let array = kind == BindingKind::TextureArray;
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: convert::shader_format(texture.desc.format),
                    ViewDimension: if array {
                        D3D12_SRV_DIMENSION_TEXTURE2DARRAY
                    } else {
                        D3D12_SRV_DIMENSION_TEXTURE2D
                    },
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: if array {
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                                MostDetailedMip: 0,
                                MipLevels: texture.levels,
                                FirstArraySlice: 0,
                                ArraySize: texture.desc.layers.max(1),
                                PlaneSlice: 0,
                                ResourceMinLODClamp: 0.,
                            },
                        }
                    } else {
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_SRV {
                                MostDetailedMip: 0,
                                MipLevels: texture.levels,
                                PlaneSlice: 0,
                                ResourceMinLODClamp: 0.,
                            },
                        }
                    },
                };
                cx.shader_resource(&texture.resource, &desc, slot);
                out.reads.push((
                    Res::Texture(view.index),
                    states::binding(kind, entry.visibility),
                ));
                #[cfg(test)]
                match device.seed {
                    crate::tests::Seed::GroupsHoldWhatTheyName => {
                        out.seeded.push(Object::Texture(texture.clone()))
                    }
                    crate::tests::Seed::GroupsHoldViews => {
                        out.seeded.push(Object::View(view.clone()))
                    }
                    _ => {}
                }
            }
            _ => unreachable!("validated binding kind"),
        }
    }
    for (n, entry) in samplers.iter().enumerate() {
        let slot = sampler_run.expect("samplers present").0 + n as u32;
        let &BindingResource::Sampler(h) = resource(entry.binding) else {
            unreachable!("validated sampler")
        };
        let Object::Sampler(desc, _) = find(staged, live, Kind::Sampler, h.index) else {
            unreachable!("validated sampler")
        };
        cx.sampler(desc, slot);
    }
    Ok(Object::Group(Rc::new(out)))
}

const LOC: &CStr = c"LOC";

fn native_targets(targets: usize, _device: &D3d12Device) -> u32 {
    #[cfg(test)]
    if _device.seed == crate::tests::Seed::DropNativeTarget {
        return targets.saturating_sub(1) as u32;
    }
    targets as u32
}

fn pipeline(
    device: &D3d12Device,
    staged: &Objects,
    frame: &Frame,
    desc: &PipelineDesc,
) -> ffi::Result<Pipeline> {
    let live = &device.objects;
    let Object::Shader(shader) = find(staged, live, Kind::ShaderModule, desc.shader.index) else {
        unreachable!("validated shader")
    };
    let Object::Layout(layout) = find(staged, live, Kind::PipelineLayout, desc.layout.index) else {
        unreachable!("validated layout")
    };
    let digest = vertex_layouts_digest(&desc.vertices);
    debug_assert!(
        shader.vertex_layouts.contains(&digest),
        "preflight admits the layouts"
    );
    let position = |name: &[u8], stage: Stages| {
        shader
            .reflection
            .entries
            .iter()
            .position(|e| e.stage == stage && e.name.as_bytes() == name)
            .expect("preflight resolves each entry")
    };
    let name = |range: ByteRange| arena(frame, range).expect("validated entry name");
    let vertex_at = position(name(desc.vertex_entry), Stages::Vertex);
    let vertex = &shader.containers[vertex_at];
    let fragment = desc
        .fragment_entry
        .map(|e| position(name(e), Stages::Fragment));
    // A fragment output at a location no target takes is written and discarded.
    let untaken = fragment.is_some_and(|f| {
        shader.interfaces[f]
            .outputs
            .iter()
            .any(|o| o.location as usize >= desc.targets.len())
    });
    let entries: Vec<_> = std::iter::once(vertex_at).chain(fragment).collect();
    let fragment = fragment.map(|f| &shader.containers[f]);
    let mut elements = Vec::new();
    for (slot, layout) in desc.vertices.iter().enumerate() {
        for a in &layout.attributes {
            elements.push(D3D12_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::PCSTR(LOC.as_ptr().cast()),
                SemanticIndex: a.location,
                Format: convert::vertex_format(a.format),
                InputSlot: slot as u32,
                AlignedByteOffset: a.offset as u32,
                InputSlotClass: if layout.step == VertexStep::Instance {
                    D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA
                } else {
                    D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA
                },
                InstanceDataStepRate: u32::from(layout.step == VertexStep::Instance),
            });
        }
    }
    let (kind, topology) = convert::topology(desc.topology);
    let count = native_targets(desc.targets.len(), device);
    let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
    for (out, target) in formats.iter_mut().zip(&desc.targets[..count as usize]) {
        *out = convert::view_format(target.format);
    }
    let code = |bytes: &Vec<u8>| D3D12_SHADER_BYTECODE {
        pShaderBytecode: bytes.as_ptr().cast(),
        BytecodeLength: bytes.len(),
    };
    let native = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        VS: code(vertex),
        PS: fragment.map(code).unwrap_or_default(),
        BlendState: convert::blend(&desc.targets),
        SampleMask: u32::MAX,
        RasterizerState: convert::rasterizer(desc),
        DepthStencilState: convert::depth(&desc.depth),
        InputLayout: D3D12_INPUT_LAYOUT_DESC {
            pInputElementDescs: elements.as_ptr(),
            NumElements: elements.len() as u32,
        },
        IBStripCutValue: match desc.strip_index {
            Some(IndexFormat::Uint16) => D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_0xFFFF,
            Some(IndexFormat::Uint32) => D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_0xFFFFFFFF,
            None => D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED,
        },
        PrimitiveTopologyType: kind,
        NumRenderTargets: count,
        RTVFormats: formats,
        DSVFormat: if desc.depth.is_some() {
            DXGI_FORMAT_D32_FLOAT
        } else {
            DXGI_FORMAT_UNKNOWN
        },
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: convert::samples(desc.samples),
            Quality: 0,
        },
        ..Default::default()
    };
    // The bytecode, the elements and the semantic name outlive the call.
    let state = device.cx().pipeline(&layout.root, native, untaken)?;
    Ok(Pipeline {
        state,
        minimums: crate::preflight::minimums(shader, &entries),
        layout: layout.clone(),
        topology,
        strides: desc.vertices.iter().map(|v| v.stride as u32).collect(),
    })
}
