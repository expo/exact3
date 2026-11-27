#[cfg(not(target_arch = "wasm32"))]
use crate::ShaderKey;
use crate::{
    DecodeError,
    wire::{Wire, record, variants},
};
use std::marker::PhantomData;

/// A client allocated slot in one device generation; a retired slot is never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Handle<K> {
    pub index: u32,
    pub generation: u32,
    marker: PhantomData<K>,
}
impl<K> Handle<K> {
    pub const fn new(index: u32, generation: u32) -> Self {
        Self {
            index,
            generation,
            marker: PhantomData,
        }
    }
}
impl<K> Wire for Handle<K> {
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn schema() -> String {
        "{\"record\":[[\"index\",\"u32\"],[\"generation\",\"u32\"]]}".into()
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.index.put(out);
        self.generation.put(out);
    }
    fn get(r: &mut crate::wire::Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self::new(u32::get(r)?, u32::get(r)?))
    }
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn examples_for(_browser: bool) -> Vec<Self> {
        vec![
            Self::new(0, 1),
            Self::new(1, 0),
            Self::new(u32::MAX, 2),
            Self::new(3, u32::MAX),
        ]
    }
}
macro_rules! kinds {
    ($($name:ident = $tag:literal),*) => {
        $(#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)] pub enum $name {})*
        variants!(Kind { $($name = $tag),* });
    };
}
kinds!(
    Buffer = 0,
    Texture = 1,
    TextureView = 2,
    Sampler = 3,
    ShaderModule = 4,
    BindGroupLayout = 5,
    BindGroup = 6,
    PipelineLayout = 7,
    RenderPipeline = 8
);
/// IEEE bits retain NaNs and signed zero exactly in recordings; validation refuses nonfinite coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scalar(pub u32);
impl Scalar {
    pub fn new(value: f32) -> Self {
        Self(value.to_bits())
    }
    pub fn value(self) -> f32 {
        f32::from_bits(self.0)
    }
}
impl Wire for Scalar {
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn schema() -> String {
        u32::schema()
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.0.put(out);
    }
    fn get(r: &mut crate::wire::Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self(u32::get(r)?))
    }
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn examples_for(_browser: bool) -> Vec<Self> {
        vec![Self(0), Self(0x80000000), Self(0x7fc00001), Self::new(1.0)]
    }
}
macro_rules! flags {
    ($name:ident { $($flag:ident = $value:expr),* }) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub struct $name(pub u32);
        impl $name { $(pub const $flag: Self = Self($value);)* pub fn contains(self, other: Self) -> bool { self.0 & other.0 == other.0 } }
        impl std::ops::BitOr for $name { type Output = Self; fn bitor(self, rhs: Self) -> Self { Self(self.0 | rhs.0) } }
        impl Wire for $name {
            #[cfg(any(test, not(target_arch = "wasm32")))]
            fn schema() -> String { u32::schema() }
            fn put(&self, out: &mut Vec<u8>) { self.0.put(out); }
            fn get(r: &mut crate::wire::Reader<'_>) -> Result<Self, DecodeError> {
                Ok(Self(u32::get(r)?))
            }
            #[cfg(any(test, not(target_arch = "wasm32")))] fn examples_for(_browser: bool) -> Vec<Self> { vec![Self(0), $(Self::$flag),*, Self(u32::MAX)] }
        }
    };
}
flags!(BufferUsage { COPY_SRC=1, COPY_DST=2, INDEX=4, VERTEX=8, UNIFORM=16, STORAGE=32, INDIRECT=64 });
flags!(TextureUsage { COPY_SRC=1, COPY_DST=2, TEXTURE_BINDING=4, RENDER_ATTACHMENT=8, TRANSIENT=16 });
flags!(Capabilities { INDIRECT_FIRST_INSTANCE=1, MULTI_DRAW_INDIRECT=2, MULTI_DRAW_INDIRECT_COUNT=4, TRANSIENT_ATTACHMENTS=8, SHADER_F16=16, TEXTURE_COMPRESSION_ASTC=32, TEXTURE_COMPRESSION_BC=64, TEXTURE_COMPRESSION_ETC2=128, TIMESTAMP_QUERIES=256, FRAMEBUFFER_FETCH=512, BASE_INSTANCE=1024, SAMPLE_COUNT_TWO=2048 });
variants!(Capability { IndirectFirstInstance=0, MultiDrawIndirect=1, MultiDrawIndirectCount=2, TransientAttachments=3, ShaderF16=4, TextureCompressionAstc=5, TextureCompressionBc=6, TextureCompressionEtc2=7, TimestampQueries=8, FramebufferFetch=9, BaseInstance=10, SampleCountTwo=11 });
impl Capabilities {
    pub fn has(self, capability: Capability) -> bool {
        self.0 & (1 << capability as u32) != 0
    }
}
variants!(Format { Rgba8Unorm=0, Rgba8UnormSrgb=1, Bgra8Unorm=2, Bgra8UnormSrgb=3, Depth32Float=4, R8Unorm=5, Rgba16Float=6 });
impl Format {
    pub fn bytes_per_pixel(&self) -> u32 {
        match self {
            Self::R8Unorm => 1,
            Self::Rgba16Float => 8,
            _ => 4,
        }
    }
}
variants!(SampleCount { One=1, #[native_only = "wasm32"] Two=2, Four=4 });
variants!(VertexStep { Vertex=0, Instance=1 });
variants!(VertexFormat { Float32=0, Float32x2=1, Float32x3=2, Float32x4=3, Uint32=4, Unorm8x4=5 });
variants!(Topology { PointList=0, LineList=1, LineStrip=2, TriangleList=3, TriangleStrip=4 });
variants!(Cull { None=0, Front=1, Back=2 });
variants!(FrontFace { Ccw=0, Cw=1 });
variants!(IndexFormat { Uint16=0, Uint32=1 });
variants!(Compare { Never=0, Less=1, Equal=2, LessEqual=3, Greater=4, NotEqual=5, GreaterEqual=6, Always=7 });
variants!(StencilOp { Keep=0, Zero=1, Replace=2, Invert=3, IncrementClamp=4, DecrementClamp=5, IncrementWrap=6, DecrementWrap=7 });
variants!(BlendFactor { Zero=0, One=1, Src=2, OneMinusSrc=3, SrcAlpha=4, OneMinusSrcAlpha=5, Dst=6, OneMinusDst=7, DstAlpha=8, OneMinusDstAlpha=9 });
variants!(BlendOp { Add=0, Subtract=1, ReverseSubtract=2, Min=3, Max=4 });
variants!(AddressMode { ClampToEdge=0, Repeat=1, MirrorRepeat=2 });
variants!(Filter { Nearest=0, Linear=1 });
variants!(Stages { Vertex=0, Fragment=1, VertexFragment=2 });
variants!(BindingKind { Uniform=0, StorageRead=1, Texture=2, Sampler=3, DepthTexture=4, ComparisonSampler=5, TextureArray=6 });
variants!(ColorLoad { Load=0, Clear(value: [Scalar;4])=1 });
variants!(DepthLoad { Load=0, Clear(value: Scalar)=1 });
variants!(Store { Store=0, Discard=1 });
record!(Size {
    width: u32,
    height: u32
});
impl Copy for Size {}
record!(ByteRange {
    offset: u32,
    length: u32
});
impl Copy for ByteRange {}
record!(Span {
    start: u32,
    end: u32
});
record!(BufferDesc {
    size: u64,
    usage: BufferUsage
});
// `layers`: zero is a plain texture; `n` an array of `n` layers, every view of it an array view.
record!(TextureDesc {
    size: Size,
    format: Format,
    usage: TextureUsage,
    samples: SampleCount,
    layers: u32
});
record!(SamplerDesc { address:AddressMode, mag:Filter, min:Filter, mipmap:Filter, compare:Option<Compare> });
record!(VertexAttribute {
    format: VertexFormat,
    offset: u64,
    location: u32
});
record!(VertexLayout { stride:u64, step:VertexStep, attributes:Vec<VertexAttribute> });
record!(BlendComponent {
    src: BlendFactor,
    dst: BlendFactor,
    operation: BlendOp
});
record!(BlendState {
    color: BlendComponent,
    alpha: BlendComponent
});
record!(ColorTarget { format:Format, blend:Option<BlendState>, write_mask:u32 });
record!(StencilFace {
    compare: Compare,
    fail: StencilOp,
    depth_fail: StencilOp,
    pass: StencilOp
});
record!(StencilState {
    front: StencilFace,
    back: StencilFace,
    read_mask: u32,
    write_mask: u32
});
impl Default for StencilState {
    fn default() -> Self {
        let face = StencilFace {
            compare: Compare::Always,
            fail: StencilOp::Keep,
            depth_fail: StencilOp::Keep,
            pass: StencilOp::Keep,
        };
        Self {
            front: face.clone(),
            back: face,
            read_mask: 0,
            write_mask: 0,
        }
    }
}
// Reversed depth convention: clear to 0.0, compare GreaterEqual, near values approach 1.0.
record!(DepthState {
    format: Format,
    write: bool,
    compare: Compare,
    stencil: StencilState,
    bias_constant: i32,
    bias_slope: Scalar
});
record!(BindingLayout {
    binding: u32,
    visibility: Stages,
    kind: BindingKind
});
variants!(BindingResource { Buffer(handle:Handle<Buffer>, offset:u64, size:u64)=0, Texture(view:Handle<TextureView>)=1, Sampler(handle:Handle<Sampler>)=2 });
record!(Binding {
    binding: u32,
    resource: BindingResource
});
record!(PipelineDesc { layout:Handle<PipelineLayout>, shader:Handle<ShaderModule>, vertex_entry:ByteRange, fragment_entry:Option<ByteRange>, vertices:Vec<VertexLayout>, targets:Vec<ColorTarget>, depth:Option<DepthState>, topology:Topology, strip_index:Option<IndexFormat>, samples:SampleCount, cull:Cull, front:FrontFace });
record!(ColorAttachment { view:Handle<TextureView>, resolve:Option<Handle<TextureView>>, load:ColorLoad, store:Store });
record!(DepthAttachment { view:Handle<TextureView>, load:DepthLoad, store:Store });
record!(PassDesc { colors:Vec<ColorAttachment>, depth:Option<DepthAttachment>, reads:Vec<Handle<Texture>>, pass:u32 });
record!(Viewport {
    x: Scalar,
    y: Scalar,
    width: Scalar,
    height: Scalar,
    min_depth: Scalar,
    max_depth: Scalar
});
record!(Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32
});
record!(AdapterIdentity {
    backend: u32,
    vendor: u32,
    device: u32
});
record!(CompletedImage { texture:Handle<Texture>, adapter:AdapterIdentity, format:Format, size:Size, generation:u32, producer_completion:u64, consumer_release:u64 });
/// Host-allocated surface identity, independent of device generations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SurfaceId(pub u32);
impl Wire for SurfaceId {
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn schema() -> String {
        u32::schema()
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.0.put(out);
    }
    fn get(r: &mut crate::wire::Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self(u32::get(r)?))
    }
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn examples_for(_browser: bool) -> Vec<Self> {
        u32::examples_for(_browser).into_iter().map(Self).collect()
    }
}
variants!(PresentTarget { Surface {surface:SurfaceId, texture:Handle<Texture>}=0, SharedTexture(texture:Handle<Texture>)=1, CompletedImage(image:CompletedImage)=2 });
pub type ReadbackId = u64;
variants!(Command {
    CreateBuffer(handle:Handle<Buffer>, desc:BufferDesc)=0,
    CreateTexture(handle:Handle<Texture>, desc:TextureDesc)=1,
    CreateTextureView(handle:Handle<TextureView>, texture:Handle<Texture>)=2,
    CreateSampler(handle:Handle<Sampler>, desc:SamplerDesc)=3,
    CreateShaderModule(handle:Handle<ShaderModule>, source:ByteRange, requires:Capabilities)=4,
    CreateBindGroupLayout(handle:Handle<BindGroupLayout>, entries:Vec<BindingLayout>)=5,
    CreateBindGroup(handle:Handle<BindGroup>, layout:Handle<BindGroupLayout>, entries:Vec<Binding>)=6,
    CreatePipelineLayout(handle:Handle<PipelineLayout>, groups:Vec<Handle<BindGroupLayout>>)=7,
    CreateRenderPipeline(handle:Handle<RenderPipeline>, desc:PipelineDesc)=8,
    Destroy(kind:Kind, handle:Handle<()>)=9,
    WriteBuffer {buffer:Handle<Buffer>, offset:u64, bytes:ByteRange}=10,
    WriteTexture(texture:Handle<Texture>, region:Rect, bytes:ByteRange, bytes_per_row:u32, layer:u32)=11,
    BeginRenderPass(desc:PassDesc)=12, SetPipeline(handle:Handle<RenderPipeline>)=13,
    SetBindGroup(index:u32, handle:Handle<BindGroup>)=14,
    SetVertexBuffer(slot:u32, buffer:Handle<Buffer>, offset:u64, size:u64)=15,
    SetIndexBuffer(buffer:Handle<Buffer>, format:IndexFormat, offset:u64, size:u64)=16,
    SetViewport(viewport:Viewport)=17, SetScissor(rect:Rect)=18,
    Draw(vertices:Span, instances:Span)=19,
    DrawIndexed(indices:Span, base_vertex:i32, instances:Span)=20,
    DrawIndirect(buffer:Handle<Buffer>, offset:u64)=21,
    DrawIndexedIndirect(buffer:Handle<Buffer>, offset:u64)=22,
    EndRenderPass=23, ReadTexture {texture:Handle<Texture>, into:ReadbackId}=24,
    Present {target:PresentTarget}=25,
    CreateMipTexture(handle:Handle<Texture>, desc:TextureDesc, levels:u32)=26,
    WriteTextureMip(texture:Handle<Texture>, region:Rect, bytes:ByteRange, bytes_per_row:u32, layer:u32, mip:u32)=27,
    #[native_only = "wasm32"]
    CreateBakedShaderModule(handle:Handle<ShaderModule>, key:ShaderKey, requires:Capabilities)=28
});
record!(Frame { commands:Vec<Command>, bytes:Vec<u8> });
macro_rules! copies { ($($t:ty),*) => { $(impl Copy for $t {})* }; }
copies!(
    Kind,
    Format,
    SampleCount,
    VertexStep,
    VertexFormat,
    Topology,
    Cull,
    FrontFace,
    IndexFormat,
    Compare,
    StencilOp,
    BlendFactor,
    BlendOp,
    AddressMode,
    Filter,
    Stages,
    BindingKind,
    Store,
    Capability
);
