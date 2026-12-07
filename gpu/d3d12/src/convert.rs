//! Interface values to Direct3D 12 values.
use exact_gpu_device::*;
use windows::Win32::Graphics::{Direct3D::*, Direct3D12::*, Dxgi::Common::*};

/// The resource format. A sampled depth texture is typeless, so that it can have both a
/// depth view and a shader view.
pub(crate) fn resource_format(desc: &TextureDesc) -> DXGI_FORMAT {
    match desc.format {
        Format::Depth32Float if desc.usage.contains(TextureUsage::TEXTURE_BINDING) => {
            DXGI_FORMAT_R32_TYPELESS
        }
        format => view_format(format),
    }
}

/// The format of a render target view, and of a shader view except for depth.
pub(crate) fn view_format(format: Format) -> DXGI_FORMAT {
    match format {
        Format::Rgba8Unorm => DXGI_FORMAT_R8G8B8A8_UNORM,
        Format::Rgba8UnormSrgb => DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        Format::Bgra8Unorm => DXGI_FORMAT_B8G8R8A8_UNORM,
        Format::Bgra8UnormSrgb => DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
        Format::Depth32Float => DXGI_FORMAT_D32_FLOAT,
        Format::R8Unorm => DXGI_FORMAT_R8_UNORM,
        Format::Rgba16Float => DXGI_FORMAT_R16G16B16A16_FLOAT,
        Format::Rg16Float => DXGI_FORMAT_R16G16_FLOAT,
        Format::R32Uint => DXGI_FORMAT_R32_UINT,
        Format::R32Float => DXGI_FORMAT_R32_FLOAT,
        Format::Bc7RgbaUnorm => DXGI_FORMAT_BC7_UNORM,
        Format::Bc7RgbaUnormSrgb => DXGI_FORMAT_BC7_UNORM_SRGB,
        Format::Astc4x4Unorm
        | Format::Astc4x4UnormSrgb
        | Format::Astc8x8Unorm
        | Format::Astc8x8UnormSrgb => DXGI_FORMAT_UNKNOWN,
    }
}

pub(crate) fn shader_format(format: Format) -> DXGI_FORMAT {
    match format {
        Format::Depth32Float => DXGI_FORMAT_R32_FLOAT,
        format => view_format(format),
    }
}

pub(crate) fn samples(samples: SampleCount) -> u32 {
    match samples {
        SampleCount::One => 1,
        SampleCount::Two => 2,
        SampleCount::Four => 4,
    }
}

pub(crate) fn vertex_format(format: VertexFormat) -> DXGI_FORMAT {
    match format {
        VertexFormat::Float32 => DXGI_FORMAT_R32_FLOAT,
        VertexFormat::Float32x2 => DXGI_FORMAT_R32G32_FLOAT,
        VertexFormat::Float32x3 => DXGI_FORMAT_R32G32B32_FLOAT,
        VertexFormat::Float32x4 => DXGI_FORMAT_R32G32B32A32_FLOAT,
        VertexFormat::Uint32 => DXGI_FORMAT_R32_UINT,
        VertexFormat::Unorm8x4 => DXGI_FORMAT_R8G8B8A8_UNORM,
    }
}

pub(crate) fn topology(
    topology: Topology,
) -> (D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D_PRIMITIVE_TOPOLOGY) {
    match topology {
        Topology::PointList => (
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT,
            D3D_PRIMITIVE_TOPOLOGY_POINTLIST,
        ),
        Topology::LineList => (
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE,
            D3D_PRIMITIVE_TOPOLOGY_LINELIST,
        ),
        Topology::LineStrip => (
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE,
            D3D_PRIMITIVE_TOPOLOGY_LINESTRIP,
        ),
        Topology::TriangleList => (
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
        ),
        Topology::TriangleStrip => (
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
        ),
    }
}

pub(crate) fn compare(compare: Compare) -> D3D12_COMPARISON_FUNC {
    match compare {
        Compare::Never => D3D12_COMPARISON_FUNC_NEVER,
        Compare::Less => D3D12_COMPARISON_FUNC_LESS,
        Compare::Equal => D3D12_COMPARISON_FUNC_EQUAL,
        Compare::LessEqual => D3D12_COMPARISON_FUNC_LESS_EQUAL,
        Compare::Greater => D3D12_COMPARISON_FUNC_GREATER,
        Compare::NotEqual => D3D12_COMPARISON_FUNC_NOT_EQUAL,
        Compare::GreaterEqual => D3D12_COMPARISON_FUNC_GREATER_EQUAL,
        Compare::Always => D3D12_COMPARISON_FUNC_ALWAYS,
    }
}

/// A blend factor; in an alpha slot the colour factors read alpha, as the API requires.
fn factor(factor: BlendFactor, alpha: bool) -> D3D12_BLEND {
    match (factor, alpha) {
        (BlendFactor::Zero, _) => D3D12_BLEND_ZERO,
        (BlendFactor::One, _) => D3D12_BLEND_ONE,
        (BlendFactor::Src, false) => D3D12_BLEND_SRC_COLOR,
        (BlendFactor::OneMinusSrc, false) => D3D12_BLEND_INV_SRC_COLOR,
        (BlendFactor::Src | BlendFactor::SrcAlpha, _) => D3D12_BLEND_SRC_ALPHA,
        (BlendFactor::OneMinusSrc | BlendFactor::OneMinusSrcAlpha, _) => D3D12_BLEND_INV_SRC_ALPHA,
        (BlendFactor::Dst, false) => D3D12_BLEND_DEST_COLOR,
        (BlendFactor::OneMinusDst, false) => D3D12_BLEND_INV_DEST_COLOR,
        (BlendFactor::Dst | BlendFactor::DstAlpha, _) => D3D12_BLEND_DEST_ALPHA,
        (BlendFactor::OneMinusDst | BlendFactor::OneMinusDstAlpha, _) => D3D12_BLEND_INV_DEST_ALPHA,
        (BlendFactor::Constant, _) => D3D12_BLEND_BLEND_FACTOR,
        (BlendFactor::OneMinusConstant, _) => D3D12_BLEND_INV_BLEND_FACTOR,
    }
}

fn operation(op: BlendOp) -> D3D12_BLEND_OP {
    match op {
        BlendOp::Add => D3D12_BLEND_OP_ADD,
        BlendOp::Subtract => D3D12_BLEND_OP_SUBTRACT,
        BlendOp::ReverseSubtract => D3D12_BLEND_OP_REV_SUBTRACT,
        BlendOp::Min => D3D12_BLEND_OP_MIN,
        BlendOp::Max => D3D12_BLEND_OP_MAX,
    }
}

pub(crate) fn blend(targets: &[ColorTarget]) -> D3D12_BLEND_DESC {
    let mut desc = D3D12_BLEND_DESC {
        AlphaToCoverageEnable: false.into(),
        IndependentBlendEnable: true.into(),
        ..Default::default()
    };
    for (out, target) in desc.RenderTarget.iter_mut().zip(targets) {
        *out = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: target.blend.is_some().into(),
            LogicOpEnable: false.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: (target.write_mask & 0xf) as u8,
        };
        if let Some(b) = &target.blend {
            out.SrcBlend = factor(b.color.src, false);
            out.DestBlend = factor(b.color.dst, false);
            out.BlendOp = operation(b.color.operation);
            out.SrcBlendAlpha = factor(b.alpha.src, true);
            out.DestBlendAlpha = factor(b.alpha.dst, true);
            out.BlendOpAlpha = operation(b.alpha.operation);
        }
    }
    desc
}

pub(crate) fn rasterizer(desc: &PipelineDesc) -> D3D12_RASTERIZER_DESC {
    let (bias, slope) = desc
        .depth
        .as_ref()
        .map_or((0, 0.), |d| (d.bias_constant, d.bias_slope.value()));
    D3D12_RASTERIZER_DESC {
        FillMode: D3D12_FILL_MODE_SOLID,
        CullMode: match desc.cull {
            Cull::None => D3D12_CULL_MODE_NONE,
            Cull::Front => D3D12_CULL_MODE_FRONT,
            Cull::Back => D3D12_CULL_MODE_BACK,
        },
        FrontCounterClockwise: (desc.front == FrontFace::Ccw).into(),
        DepthBias: bias,
        DepthBiasClamp: 0.,
        SlopeScaledDepthBias: slope,
        DepthClipEnable: true.into(),
        ..Default::default()
    }
}

pub(crate) fn depth(desc: &Option<DepthState>) -> D3D12_DEPTH_STENCIL_DESC {
    let face = D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: D3D12_STENCIL_OP_KEEP,
        StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
    };
    let mut out = D3D12_DEPTH_STENCIL_DESC {
        DepthEnable: false.into(),
        DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
        DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        StencilEnable: false.into(),
        StencilReadMask: 0xff,
        StencilWriteMask: 0xff,
        FrontFace: face,
        BackFace: face,
    };
    if let Some(d) = desc {
        out.DepthEnable = true.into();
        out.DepthWriteMask = if d.write {
            D3D12_DEPTH_WRITE_MASK_ALL
        } else {
            D3D12_DEPTH_WRITE_MASK_ZERO
        };
        out.DepthFunc = compare(d.compare);
    }
    out
}

fn address(mode: AddressMode) -> D3D12_TEXTURE_ADDRESS_MODE {
    match mode {
        AddressMode::ClampToEdge => D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressMode::Repeat => D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressMode::MirrorRepeat => D3D12_TEXTURE_ADDRESS_MODE_MIRROR,
    }
}

/// `D3D12_ENCODE_BASIC_FILTER`: minification, magnification and mip filters, and comparison
/// reduction.
pub(crate) fn sampler(desc: &SamplerDesc, anisotropy: u8) -> D3D12_SAMPLER_DESC {
    let f = |filter: Filter| match filter {
        Filter::Nearest => 0,
        Filter::Linear => 1,
    };
    let reduction = i32::from(desc.compare.is_some());
    let filter = if anisotropy > 1 {
        0x55 | (reduction << 7)
    } else {
        (f(desc.min) << 4) | (f(desc.mag) << 2) | f(desc.mipmap) | (reduction << 7)
    };
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(filter),
        AddressU: address(desc.address),
        AddressV: address(desc.address),
        AddressW: address(desc.address),
        MipLODBias: 0.,
        MaxAnisotropy: u32::from(anisotropy),
        ComparisonFunc: desc.compare.map_or(D3D12_COMPARISON_FUNC_NEVER, compare),
        BorderColor: [0.; 4],
        MinLOD: 0.,
        MaxLOD: 32.,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_filter_encodes_isotropic_anisotropic_and_comparison_anisotropic() {
        let linear = SamplerDesc {
            address: AddressMode::Repeat,
            mag: Filter::Linear,
            min: Filter::Linear,
            mipmap: Filter::Linear,
            compare: None,
        };
        let iso = sampler(&linear, 1);
        assert_eq!(iso.Filter.0, 0x15);
        assert_eq!(iso.MaxAnisotropy, 1);

        let aniso = sampler(&linear, 8);
        assert_eq!(aniso.Filter.0, 0x55);
        assert_eq!(aniso.MaxAnisotropy, 8);

        let cmp_aniso = sampler(
            &SamplerDesc {
                compare: Some(Compare::GreaterEqual),
                ..linear
            },
            16,
        );
        assert_eq!(cmp_aniso.Filter.0, 0xD5);
        assert_eq!(cmp_aniso.MaxAnisotropy, 16);
    }
}
