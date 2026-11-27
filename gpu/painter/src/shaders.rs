use exact_gpu_device::*;
pub const PAINTER_WGSL: &str = r#"
@group(0) @binding(0) var<uniform> viewport: vec4f;
@group(0) @binding(1) var atlas: texture_2d<f32>;
struct V {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) origin: u32,
    @location(1) @interpolate(flat) left: u32,
    @location(2) @interpolate(flat) color: vec4f,
};
@vertex fn vs_main(@builtin(vertex_index) i:u32, @location(0) rect:vec4f,
                   @location(1) origin:u32, @location(2) color:vec4f) -> V {
    let corners=array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(0,1),
                               vec2f(0,1),vec2f(1,0),vec2f(1,1));
    let pixel=rect.xy+rect.zw*corners[i];
    var v:V;
    v.pos=vec4f(pixel/viewport.xy*vec2f(2,-2)+vec2f(-1,1),0,1);
    v.origin=origin;
    v.left=u32(rect.x);
    v.color=color;
    return v;
}
@fragment fn fs_main(v:V) -> @location(0) vec4f {
    if v.origin==0xffffffffu { return v.color; }
    let offset=v.origin+(u32(v.pos.x)-v.left);
    let pitch=textureDimensions(atlas).x;
    return v.color*textureLoad(atlas,vec2i(i32(offset%pitch),i32(offset/pitch)),0).r;
}
"#;
pub(crate) const STRIDE: u32 = 36;
pub fn vertex_layout() -> VertexLayout {
    VertexLayout {
        stride: u64::from(STRIDE),
        step: VertexStep::Instance,
        attributes: [
            (0, VertexFormat::Float32x4),
            (16, VertexFormat::Uint32),
            (20, VertexFormat::Float32x4),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (offset, format))| VertexAttribute {
            format,
            offset,
            location: i as u32,
        })
        .collect(),
    }
}
