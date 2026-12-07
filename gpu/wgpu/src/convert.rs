use exact_gpu_device as d;
macro_rules! convert {
    ($name:ident,$from:ident,$to:ident,{$($a:ident=>$b:ident),*}) => {
        pub(crate) fn $name(v:d::$from) -> wgpu::$to { match v {$(d::$from::$a=>wgpu::$to::$b),*} }
    };
}
pub(crate) fn format(v: d::Format) -> wgpu::TextureFormat {
    match v {
        d::Format::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        d::Format::Rgba8UnormSrgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        d::Format::Bgra8Unorm => wgpu::TextureFormat::Bgra8Unorm,
        d::Format::Bgra8UnormSrgb => wgpu::TextureFormat::Bgra8UnormSrgb,
        d::Format::Depth32Float => wgpu::TextureFormat::Depth32Float,
        d::Format::R8Unorm => wgpu::TextureFormat::R8Unorm,
        d::Format::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
        d::Format::Rg16Float => wgpu::TextureFormat::Rg16Float,
        d::Format::R32Uint => wgpu::TextureFormat::R32Uint,
        d::Format::R32Float => wgpu::TextureFormat::R32Float,
        d::Format::Astc4x4Unorm => wgpu::TextureFormat::Astc {
            block: wgpu::AstcBlock::B4x4,
            channel: wgpu::AstcChannel::Unorm,
        },
        d::Format::Astc4x4UnormSrgb => wgpu::TextureFormat::Astc {
            block: wgpu::AstcBlock::B4x4,
            channel: wgpu::AstcChannel::UnormSrgb,
        },
        d::Format::Astc8x8Unorm => wgpu::TextureFormat::Astc {
            block: wgpu::AstcBlock::B8x8,
            channel: wgpu::AstcChannel::Unorm,
        },
        d::Format::Astc8x8UnormSrgb => wgpu::TextureFormat::Astc {
            block: wgpu::AstcBlock::B8x8,
            channel: wgpu::AstcChannel::UnormSrgb,
        },
        d::Format::Bc7RgbaUnorm => wgpu::TextureFormat::Bc7RgbaUnorm,
        d::Format::Bc7RgbaUnormSrgb => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
    }
}
convert!(compare,Compare,CompareFunction,{Never=>Never,Less=>Less,Equal=>Equal,LessEqual=>LessEqual,Greater=>Greater,NotEqual=>NotEqual,GreaterEqual=>GreaterEqual,Always=>Always});
convert!(topology,Topology,PrimitiveTopology,{PointList=>PointList,LineList=>LineList,LineStrip=>LineStrip,TriangleList=>TriangleList,TriangleStrip=>TriangleStrip});
convert!(vertex,VertexFormat,VertexFormat,{Float32=>Float32,Float32x2=>Float32x2,Float32x3=>Float32x3,Float32x4=>Float32x4,Uint32=>Uint32,Unorm8x4=>Unorm8x4});
convert!(step,VertexStep,VertexStepMode,{Vertex=>Vertex,Instance=>Instance});
convert!(front,FrontFace,FrontFace,{Ccw=>Ccw,Cw=>Cw});
convert!(index,IndexFormat,IndexFormat,{Uint16=>Uint16,Uint32=>Uint32});
convert!(filter,Filter,FilterMode,{Nearest=>Nearest,Linear=>Linear});
convert!(mipmap,Filter,MipmapFilterMode,{Nearest=>Nearest,Linear=>Linear});
convert!(address,AddressMode,AddressMode,{ClampToEdge=>ClampToEdge,Repeat=>Repeat,MirrorRepeat=>MirrorRepeat});
convert!(store,Store,StoreOp,{Store=>Store,Discard=>Discard});
convert!(factor,BlendFactor,BlendFactor,{Zero=>Zero,One=>One,Src=>Src,OneMinusSrc=>OneMinusSrc,SrcAlpha=>SrcAlpha,OneMinusSrcAlpha=>OneMinusSrcAlpha,Dst=>Dst,OneMinusDst=>OneMinusDst,DstAlpha=>DstAlpha,OneMinusDstAlpha=>OneMinusDstAlpha,Constant=>Constant,OneMinusConstant=>OneMinusConstant});
convert!(blend_op,BlendOp,BlendOperation,{Add=>Add,Subtract=>Subtract,ReverseSubtract=>ReverseSubtract,Min=>Min,Max=>Max});
convert!(stencil_op,StencilOp,StencilOperation,{Keep=>Keep,Zero=>Zero,Replace=>Replace,Invert=>Invert,IncrementClamp=>IncrementClamp,DecrementClamp=>DecrementClamp,IncrementWrap=>IncrementWrap,DecrementWrap=>DecrementWrap});
pub(crate) fn stencil(f: &d::StencilFace) -> wgpu::StencilFaceState {
    wgpu::StencilFaceState {
        compare: compare(f.compare),
        fail_op: stencil_op(f.fail),
        depth_fail_op: stencil_op(f.depth_fail),
        pass_op: stencil_op(f.pass),
    }
}
pub(crate) fn blend(b: &d::BlendComponent) -> wgpu::BlendComponent {
    wgpu::BlendComponent {
        src_factor: factor(b.src),
        dst_factor: factor(b.dst),
        operation: blend_op(b.operation),
    }
}
pub(crate) fn buffer_usage(u: d::BufferUsage) -> wgpu::BufferUsages {
    let mut out = wgpu::BufferUsages::empty();
    for (a, b) in [
        (d::BufferUsage::COPY_SRC, wgpu::BufferUsages::COPY_SRC),
        (d::BufferUsage::COPY_DST, wgpu::BufferUsages::COPY_DST),
        (d::BufferUsage::VERTEX, wgpu::BufferUsages::VERTEX),
        (d::BufferUsage::INDEX, wgpu::BufferUsages::INDEX),
        (d::BufferUsage::UNIFORM, wgpu::BufferUsages::UNIFORM),
        (d::BufferUsage::STORAGE, wgpu::BufferUsages::STORAGE),
        (d::BufferUsage::INDIRECT, wgpu::BufferUsages::INDIRECT),
    ] {
        if u.contains(a) {
            out |= b;
        }
    }
    out
}
pub(crate) fn texture_usage(u: d::TextureUsage) -> wgpu::TextureUsages {
    let mut out = wgpu::TextureUsages::empty();
    for (a, b) in [
        (d::TextureUsage::COPY_SRC, wgpu::TextureUsages::COPY_SRC),
        (d::TextureUsage::COPY_DST, wgpu::TextureUsages::COPY_DST),
        (
            d::TextureUsage::TEXTURE_BINDING,
            wgpu::TextureUsages::TEXTURE_BINDING,
        ),
        (
            d::TextureUsage::RENDER_ATTACHMENT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        ),
        (
            d::TextureUsage::TRANSIENT,
            wgpu::TextureUsages::TRANSIENT_ATTACHMENT,
        ),
        (
            d::TextureUsage::STORAGE_BINDING,
            wgpu::TextureUsages::STORAGE_BINDING,
        ),
    ] {
        if u.contains(a) {
            out |= b;
        }
    }
    out
}
pub(crate) fn binding(b: &d::BindingLayout) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: b.binding,
        visibility: match b.visibility {
            d::Stages::Vertex => wgpu::ShaderStages::VERTEX,
            d::Stages::Fragment => wgpu::ShaderStages::FRAGMENT,
            d::Stages::VertexFragment => wgpu::ShaderStages::VERTEX_FRAGMENT,
            d::Stages::Compute => wgpu::ShaderStages::COMPUTE,
        },
        ty: match b.kind {
            d::BindingKind::Uniform
            | d::BindingKind::StorageRead
            | d::BindingKind::StorageReadWrite => wgpu::BindingType::Buffer {
                ty: match b.kind {
                    d::BindingKind::Uniform => wgpu::BufferBindingType::Uniform,
                    d::BindingKind::StorageRead => {
                        wgpu::BufferBindingType::Storage { read_only: true }
                    }
                    _ => wgpu::BufferBindingType::Storage { read_only: false },
                },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            d::BindingKind::Texture
            | d::BindingKind::DepthTexture
            | d::BindingKind::TextureArray
            | d::BindingKind::TextureUnfilterable
            | d::BindingKind::TextureUint => wgpu::BindingType::Texture {
                sample_type: match b.kind {
                    d::BindingKind::DepthTexture => wgpu::TextureSampleType::Depth,
                    d::BindingKind::TextureUnfilterable => {
                        wgpu::TextureSampleType::Float { filterable: false }
                    }
                    d::BindingKind::TextureUint => wgpu::TextureSampleType::Uint,
                    _ => wgpu::TextureSampleType::Float { filterable: true },
                },
                view_dimension: if b.kind == d::BindingKind::TextureArray {
                    wgpu::TextureViewDimension::D2Array
                } else {
                    wgpu::TextureViewDimension::D2
                },
                multisampled: false,
            },
            d::BindingKind::StorageTextureWriteRgba16Float
            | d::BindingKind::StorageTextureWriteR32Float
            | d::BindingKind::StorageTextureWriteRgba8Unorm => wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: match b.kind {
                    d::BindingKind::StorageTextureWriteRgba16Float => {
                        wgpu::TextureFormat::Rgba16Float
                    }
                    d::BindingKind::StorageTextureWriteR32Float => wgpu::TextureFormat::R32Float,
                    _ => wgpu::TextureFormat::Rgba8Unorm,
                },
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            d::BindingKind::Sampler => {
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)
            }
            d::BindingKind::ComparisonSampler => {
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison)
            }
        },
        count: None,
    }
}
pub(crate) fn features(
    c: d::Capabilities,
    available: wgpu::Features,
) -> Result<wgpu::Features, String> {
    features_inner(
        c,
        available,
        #[cfg(test)]
        false,
    )
}
pub(crate) fn features_inner(
    c: d::Capabilities,
    available: wgpu::Features,
    #[cfg(test)] allow_unavailable: bool,
) -> Result<wgpu::Features, String> {
    #[cfg(test)]
    if allow_unavailable {
        return Ok(wgpu::Features::empty());
    }
    for cap in [
        d::Capability::MultiDrawIndirect,
        d::Capability::TransientAttachments,
    ] {
        if c.has(cap) {
            return Err(format!(
                "unavailable capability {cap:?}; fix: omit this capability until the executor implements it"
            ));
        }
    }
    if c.0 & !511 != 0 {
        return Err("unknown capability; fix: request listed capabilities".into());
    }
    let mut out = wgpu::Features::empty();
    for (cap, feature) in [
        (
            d::Capability::IndirectFirstInstance,
            wgpu::Features::INDIRECT_FIRST_INSTANCE,
        ),
        (
            d::Capability::MultiDrawIndirectCount,
            wgpu::Features::MULTI_DRAW_INDIRECT_COUNT,
        ),
        (d::Capability::ShaderF16, wgpu::Features::SHADER_F16),
        (
            d::Capability::TextureCompressionAstc,
            wgpu::Features::TEXTURE_COMPRESSION_ASTC,
        ),
        (
            d::Capability::TextureCompressionBc,
            wgpu::Features::TEXTURE_COMPRESSION_BC,
        ),
        (
            d::Capability::TextureCompressionEtc2,
            wgpu::Features::TEXTURE_COMPRESSION_ETC2,
        ),
        (
            d::Capability::TimestampQueries,
            wgpu::Features::TIMESTAMP_QUERY,
        ),
    ] {
        if c.has(cap) {
            if !available.contains(feature) {
                return Err(format!(
                    "unavailable capability {cap:?}; fix: request only adapter-supported capabilities"
                ));
            }
            out |= feature;
        }
    }
    Ok(out)
}

pub(crate) fn samples(s: d::SampleCount) -> u32 {
    match s {
        d::SampleCount::One => 1,
        #[cfg(not(target_arch = "wasm32"))]
        d::SampleCount::Two => 2,
        d::SampleCount::Four => 4,
    }
}
