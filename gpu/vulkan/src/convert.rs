use ash::vk;
use exact_gpu_device::*;

macro_rules! convert {
    ($name:ident, $wire:ident, $native:ident, $($from:ident => $to:ident),+ $(,)?) => {
        pub(super) fn $name(value: $wire) -> vk::$native {
            match value { $($wire::$from => vk::$native::$to),+ }
        }
    };
}
convert!(format, Format, Format,
    Rgba8Unorm => R8G8B8A8_UNORM, Rgba8UnormSrgb => R8G8B8A8_SRGB,
    Bgra8Unorm => B8G8R8A8_UNORM, Bgra8UnormSrgb => B8G8R8A8_SRGB,
    Depth32Float => D32_SFLOAT, R8Unorm => R8_UNORM, Rgba16Float => R16G16B16A16_SFLOAT,
    Rg16Float => R16G16_SFLOAT, R32Uint => R32_UINT, R32Float => R32_SFLOAT,
    Astc4x4Unorm => ASTC_4X4_UNORM_BLOCK, Astc4x4UnormSrgb => ASTC_4X4_SRGB_BLOCK,
    Astc8x8Unorm => ASTC_8X8_UNORM_BLOCK, Astc8x8UnormSrgb => ASTC_8X8_SRGB_BLOCK,
    Bc7RgbaUnorm => BC7_UNORM_BLOCK, Bc7RgbaUnormSrgb => BC7_SRGB_BLOCK);
convert!(samples, SampleCount, SampleCountFlags, One => TYPE_1, Two => TYPE_2, Four => TYPE_4);
convert!(vertex, VertexFormat, Format,
    Float32 => R32_SFLOAT, Float32x2 => R32G32_SFLOAT, Float32x3 => R32G32B32_SFLOAT,
    Float32x4 => R32G32B32A32_SFLOAT, Uint32 => R32_UINT, Unorm8x4 => R8G8B8A8_UNORM);
convert!(step, VertexStep, VertexInputRate, Vertex => VERTEX, Instance => INSTANCE);
convert!(topology, Topology, PrimitiveTopology,
    PointList => POINT_LIST, LineList => LINE_LIST, LineStrip => LINE_STRIP,
    TriangleList => TRIANGLE_LIST, TriangleStrip => TRIANGLE_STRIP);
convert!(cull, Cull, CullModeFlags, None => NONE, Front => FRONT, Back => BACK);
convert!(front, FrontFace, FrontFace, Ccw => COUNTER_CLOCKWISE, Cw => CLOCKWISE);
convert!(index, IndexFormat, IndexType, Uint16 => UINT16, Uint32 => UINT32);
convert!(compare, Compare, CompareOp,
    Never => NEVER, Less => LESS, Equal => EQUAL, LessEqual => LESS_OR_EQUAL,
    Greater => GREATER, NotEqual => NOT_EQUAL, GreaterEqual => GREATER_OR_EQUAL, Always => ALWAYS);
convert!(factor, BlendFactor, BlendFactor,
    Zero => ZERO, One => ONE, Src => SRC_COLOR, OneMinusSrc => ONE_MINUS_SRC_COLOR,
    SrcAlpha => SRC_ALPHA, OneMinusSrcAlpha => ONE_MINUS_SRC_ALPHA,
    Dst => DST_COLOR, OneMinusDst => ONE_MINUS_DST_COLOR,
    DstAlpha => DST_ALPHA, OneMinusDstAlpha => ONE_MINUS_DST_ALPHA,
    Constant => CONSTANT_COLOR, OneMinusConstant => ONE_MINUS_CONSTANT_COLOR);
convert!(operation, BlendOp, BlendOp,
    Add => ADD, Subtract => SUBTRACT, ReverseSubtract => REVERSE_SUBTRACT, Min => MIN, Max => MAX);
convert!(address, AddressMode, SamplerAddressMode,
    ClampToEdge => CLAMP_TO_EDGE, Repeat => REPEAT, MirrorRepeat => MIRRORED_REPEAT);
convert!(filter, Filter, Filter, Nearest => NEAREST, Linear => LINEAR);
convert!(mipmap, Filter, SamplerMipmapMode, Nearest => NEAREST, Linear => LINEAR);
pub(super) fn stages(value: Stages) -> vk::ShaderStageFlags {
    match value {
        Stages::Vertex => vk::ShaderStageFlags::VERTEX,
        Stages::Fragment => vk::ShaderStageFlags::FRAGMENT,
        Stages::VertexFragment => vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
        Stages::Compute => vk::ShaderStageFlags::COMPUTE,
    }
}
convert!(binding, BindingKind, DescriptorType,
    Uniform => UNIFORM_BUFFER, StorageRead => STORAGE_BUFFER, StorageReadWrite => STORAGE_BUFFER,
    Texture => SAMPLED_IMAGE, DepthTexture => SAMPLED_IMAGE, TextureArray => SAMPLED_IMAGE,
    TextureUnfilterable => SAMPLED_IMAGE, TextureUint => SAMPLED_IMAGE,
    StorageTextureWriteRgba16Float => STORAGE_IMAGE,
    StorageTextureWriteR32Float => STORAGE_IMAGE,
    StorageTextureWriteRgba8Unorm => STORAGE_IMAGE,
    Sampler => SAMPLER, ComparisonSampler => SAMPLER);
convert!(store, Store, AttachmentStoreOp, Store => STORE, Discard => DONT_CARE);

pub(super) fn texture_usage(d: &TextureDesc, presentation: bool) -> vk::ImageUsageFlags {
    let mut flags = vk::ImageUsageFlags::TRANSFER_DST;
    if matches!(d.format, Format::Bgra8Unorm | Format::Rgba8Unorm) && d.samples == SampleCount::One
    {
        if presentation && d.usage.contains(TextureUsage::RENDER_ATTACHMENT) {
            flags |= vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::SAMPLED;
        } else if d.usage.contains(TextureUsage::COPY_SRC) {
            flags |= vk::ImageUsageFlags::SAMPLED;
        }
    }
    for (ex, vk) in [
        (TextureUsage::COPY_SRC, vk::ImageUsageFlags::TRANSFER_SRC),
        (TextureUsage::TEXTURE_BINDING, vk::ImageUsageFlags::SAMPLED),
        (
            TextureUsage::RENDER_ATTACHMENT,
            if d.format == Format::Depth32Float {
                vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT
            } else {
                vk::ImageUsageFlags::COLOR_ATTACHMENT
            },
        ),
    ] {
        if d.usage.contains(ex) {
            flags |= vk;
        }
    }
    flags
}

pub(super) fn buffer_usage(d: &BufferDesc) -> vk::BufferUsageFlags {
    let mut flags = vk::BufferUsageFlags::TRANSFER_DST;
    for (ex, vk) in [
        (BufferUsage::COPY_SRC, vk::BufferUsageFlags::TRANSFER_SRC),
        (BufferUsage::INDEX, vk::BufferUsageFlags::INDEX_BUFFER),
        (BufferUsage::VERTEX, vk::BufferUsageFlags::VERTEX_BUFFER),
        (BufferUsage::UNIFORM, vk::BufferUsageFlags::UNIFORM_BUFFER),
        (BufferUsage::STORAGE, vk::BufferUsageFlags::STORAGE_BUFFER),
        (BufferUsage::INDIRECT, vk::BufferUsageFlags::INDIRECT_BUFFER),
    ] {
        if d.usage.contains(ex) {
            flags |= vk;
        }
    }
    flags
}
