// Glyph atlas fragment shaders paired with PAINTER_WGSL's vs_main and 36-byte
// instance vertex layout. origin packs the glyph's atlas texel origin as
// (atlas_x & 0xffff) | ((atlas_y & 0xffff) << 16); left is the quad's pixel X,
// and we also need top (the quad's pixel Y). Wait: we derive pixel offset in
// vs_glyph from the quad corner so vs_glyph matches the exact same 36-byte
// vertex layout (rect: vec4f, origin: u32, color: vec4f) without changing STRIDE.
@group(0) @binding(0) var<uniform> viewport: vec4f;
@group(0) @binding(1) var alpha_atlas: texture_2d<f32>;
@group(0) @binding(2) var color_atlas: texture_2d<f32>;

struct V {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) atlas_origin: vec2u,
    @location(1) @interpolate(flat) rect_origin: vec2i,
    @location(2) @interpolate(flat) color: vec4f,
};

@vertex fn vs_glyph(
    @builtin(vertex_index) i: u32,
    @location(0) rect: vec4f,
    @location(1) origin: u32,
    @location(2) color: vec4f,
) -> V {
    let corners = array<vec2f, 6>(
        vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0),
        vec2f(0.0, 1.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0),
    );
    let pixel = rect.xy + rect.zw * corners[i];
    var v: V;
    v.pos = vec4f(pixel / viewport.xy * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    v.atlas_origin = vec2u(origin & 0xffffu, origin >> 16u);
    v.rect_origin = vec2i(i32(floor(rect.x)), i32(floor(rect.y)));
    v.color = color;
    return v;
}

@fragment fn fs_glyph_alpha(v: V) -> @location(0) vec4f {
    let local = vec2i(floor(v.pos.xy)) - v.rect_origin;
    let coord = vec2i(v.atlas_origin) + local;
    let cov = textureLoad(alpha_atlas, coord, 0).r;
    return v.color * cov;
}

@fragment fn fs_glyph_color(v: V) -> @location(0) vec4f {
    let local = vec2i(floor(v.pos.xy)) - v.rect_origin;
    let coord = vec2i(v.atlas_origin) + local;
    let texel = textureLoad(color_atlas, coord, 0);
    return texel * v.color.a;
}
