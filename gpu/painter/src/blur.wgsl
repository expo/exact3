// Two-pass separable Gaussian blur over a dedicated ping-pong texture.
// Renders fullscreen-clipped quads via triangle-list vertices with no vertex buffers.
// Uniform layout (256-byte aligned slot per blur pass):
//   params0: (dst_x, dst_y, dst_w, dst_h) in destination texture pixel coordinates
//   params1: (inv_dst_w, inv_dst_h, src_offset_x, src_offset_y)
//   params2: (src_max_x, src_max_y, radius_f32, has_tint_f32)
//   tint:    premultiplied rgba tint applied on the vertical pass when has_tint > 0.5
//   weights: 9 x vec4f = 36 floats: weights[0..=32] are taps 0..=32; for fs_blur_v_masked,
//            weights[33] = mask_origin_lo (16-bit), weights[34] = mask_origin_hi (16-bit),
//            weights[35] = tile_w (exact integer values in f32).
struct BlurUniform {
    params0: vec4f,
    params1: vec4f,
    params2: vec4f,
    tint: vec4f,
    weights: array<vec4f, 9>,
};

@group(0) @binding(0) var<uniform> u: BlurUniform;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var orig_tex: texture_2d<f32>;
@group(0) @binding(3) var mask_tex: texture_2d<f32>;

struct V {
    @builtin(position) pos: vec4f,
};

@vertex fn vs_blur(@builtin(vertex_index) i: u32) -> V {
    let corners = array<vec2f, 6>(
        vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0),
        vec2f(0.0, 1.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0),
    );
    let pixel = u.params0.xy + u.params0.zw * corners[i];
    var v: V;
    v.pos = vec4f(pixel * u.params1.xy * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    return v;
}

fn tap_weight(k: i32) -> f32 {
    let v = u.weights[u32(k) >> 2u];
    switch u32(k) & 3u {
        case 0u: { return v.x; }
        case 1u: { return v.y; }
        case 2u: { return v.z; }
        default: { return v.w; }
    }
}

fn sample_clamped(coord: vec2i, max_coord: vec2i) -> vec4f {
    let c = clamp(coord, vec2i(0, 0), max_coord);
    return textureLoad(src_tex, c, 0);
}

@fragment fn fs_blur_h(v: V) -> @location(0) vec4f {
    let dst = vec2i(floor(v.pos.xy));
    let base = dst + vec2i(i32(u.params1.z), i32(u.params1.w));
    let max_coord = vec2i(i32(u.params2.x), i32(u.params2.y));
    let r = i32(u.params2.z);
    var acc = sample_clamped(base, max_coord) * tap_weight(0);
    for (var k = 1; k <= 32; k++) {
        if k > r {
            break;
        }
        let w = tap_weight(k);
        acc += (sample_clamped(base + vec2i(k, 0), max_coord)
              + sample_clamped(base - vec2i(k, 0), max_coord)) * w;
    }
    return acc;
}

fn eval_blur_v(v: V) -> vec4f {
    let dst = vec2i(floor(v.pos.xy));
    let base = dst + vec2i(i32(u.params1.z), i32(u.params1.w));
    let max_coord = vec2i(i32(u.params2.x), i32(u.params2.y));
    let r = i32(u.params2.z);
    var acc = sample_clamped(base, max_coord) * tap_weight(0);
    for (var k = 1; k <= 32; k++) {
        if k > r {
            break;
        }
        let w = tap_weight(k);
        acc += (sample_clamped(base + vec2i(0, k), max_coord)
              + sample_clamped(base - vec2i(0, k), max_coord)) * w;
    }
    if u.params2.w > 0.5 {
        acc = u.tint + acc * (1.0 - u.tint.a);
    }
    return acc;
}

@fragment fn fs_blur_v(v: V) -> @location(0) vec4f {
    return eval_blur_v(v);
}

// Masked vertical pass: reads per-pixel clip coverage from `mask_tex` (the shared
// painter coverage atlas, addressed by a tile-local row-major origin packed in
// `u.weights[8].yzw`) and outputs `mix(unblurred_canvas, blurred, cov)` using
// `orig_tex` (`BLUR_TEX_A`, which still holds the exact unblurred halo).
@fragment fn fs_blur_v_masked(v: V) -> @location(0) vec4f {
    let blurred = eval_blur_v(v);
    let dst = vec2i(floor(v.pos.xy));
    let base = dst + vec2i(i32(u.params1.z), i32(u.params1.w));
    let max_coord = vec2i(i32(u.params2.x), i32(u.params2.y));
    let orig = textureLoad(orig_tex, clamp(base, vec2i(0, 0), max_coord), 0);
    let local = dst - vec2i(i32(u.params0.x), i32(u.params0.y));
    let mask_origin = u32(u.weights[8].y) | (u32(u.weights[8].z) << 16u);
    let tile_w = u32(u.weights[8].w);
    let offset = mask_origin + u32(local.y) * tile_w + u32(local.x);
    let pitch = textureDimensions(mask_tex).x;
    let cov = textureLoad(mask_tex, vec2i(i32(offset % pitch), i32(offset / pitch)), 0).r;
    return mix(orig, blurred, cov);
}
