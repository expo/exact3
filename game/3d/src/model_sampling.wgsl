// Four addressed texel centres preserve bilinear seams on either axis.
fn model_level(t: texture_2d_array<f32>, uv: vec2f, address: u32, layer: i32, level: f32) -> vec4f {
    let size = f32(textureDimensions(t, i32(level)).x);
    let pixel = uv * size - 0.5;
    let base = floor(pixel) + 0.5;
    let f = fract(pixel);
    let a = textureSampleLevel(t, model_clamp, model_uv(base / size, address, size), layer, level);
    let b = textureSampleLevel(t, model_clamp, model_uv((base + vec2f(1.0, 0.0)) / size, address, size), layer, level);
    let c = textureSampleLevel(t, model_clamp, model_uv((base + vec2f(0.0, 1.0)) / size, address, size), layer, level);
    let d = textureSampleLevel(t, model_clamp, model_uv((base + 1.0) / size, address, size), layer, level);
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

fn model_sample(t: texture_2d_array<f32>, uv: vec2f, address: u32, layer: i32, dx: vec2f, dy: vec2f) -> vec4f {
    if (address == 0u) { return textureSampleGrad(t, model_clamp, uv, layer, dx, dy); }
    if (address == 5u) { return textureSampleGrad(t, model_repeat, uv, layer, dx, dy); }
    let size = f32(textureDimensions(t).x);
    let footprint = max(dot(dx * size, dx * size), dot(dy * size, dy * size));
    let top = f32(textureNumLevels(t) - 1u);
    let lod = clamp(0.5 * log2(max(footprint, 1.0)), 0.0, top);
    let low = floor(lod);
    return mix(model_level(t, uv, address, layer, low), model_level(t, uv, address, layer, min(low + 1.0, top)), fract(lod));
}

@group(1) @binding(8) var model_repeat: sampler;
@group(1) @binding(9) var model_clamp: sampler;
@group(1) @binding(2) var model_pic_0: texture_2d_array<f32>;
@group(1) @binding(3) var model_pic_1: texture_2d_array<f32>;
@group(1) @binding(4) var model_pic_2: texture_2d_array<f32>;
@group(1) @binding(5) var model_pic_3: texture_2d_array<f32>;
@group(1) @binding(6) var model_pic_4: texture_2d_array<f32>;
@group(1) @binding(7) var model_pic_5: texture_2d_array<f32>;

fn model_texel(uv: vec2f, slot: f32, dx: vec2f, dy: vec2f) -> vec4f {
    let word = u32(slot);
    let pool = word >> 12u;
    if (pool == 1u) { return model_sample(model_pic_0, uv, word & 15u, i32((word >> 4u) & 255u), dx, dy); }
    if (pool == 2u) { return model_sample(model_pic_1, uv, word & 15u, i32((word >> 4u) & 255u), dx, dy); }
    if (pool == 3u) { return model_sample(model_pic_2, uv, word & 15u, i32((word >> 4u) & 255u), dx, dy); }
    if (pool == 4u) { return model_sample(model_pic_3, uv, word & 15u, i32((word >> 4u) & 255u), dx, dy); }
    if (pool == 5u) { return model_sample(model_pic_4, uv, word & 15u, i32((word >> 4u) & 255u), dx, dy); }
    if (pool == 6u) { return model_sample(model_pic_5, uv, word & 15u, i32((word >> 4u) & 255u), dx, dy); }
    return vec4f(1.0);
}
