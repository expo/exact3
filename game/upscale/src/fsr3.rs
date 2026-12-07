//! Multi-pass FSR 3-style portable WGSL compute upscaler over
//! `exact-gpu-device` (`MotionBackend::ExactPortable`, LLP 1183.028, LLP 1187.002).
//!
//! Three compute passes run in linear HDR (`Rgba16Float`) before tonemapping:
//! 1. `fsr3_prepare` (`render_size`): reverse-Z 5-tap cross closest-depth dilation,
//!    motion-vector dilation, depth-reprojection disocclusion detection, and
//!    reactive mask propagation.
//! 2. `fsr3_accumulate` (`display_size`): polynomial Lanczos2 sub-pixel
//!    upsampling in Karis-compressed HDR space, anti-ringing 12-load Catmull-Rom
//!    history resampling, YCoCg ray-AABB variance clipping, and adaptive sample
//!    weight accumulation (`max_samples = 8 * ratio^2`).
//! 3. `fsr3_rcas` (`display_size`): Robust Contrast Adaptive Sharpening with
//!    contrast-limited negative lobes (`0.1875` max) and noise suppression.

use crate::config::{UpscaleError, MAX_DIMENSION};
use crate::motion::{MotionBackend, UpscaleDispatch, UpscalerBackend};
use exact_gpu_device::{
    BindGroup, BindGroupLayout, Binding, BindingKind, BindingLayout, BindingResource, Buffer,
    BufferDesc, BufferUsage, Capabilities, Command, ComputePassDesc, ComputePipeline,
    ComputePipelineDesc, Handle, Kind, PipelineLayout, ShaderModule, Stages, TextureView,
};

pub const FSR3_PREPARE_ENTRY: &str = "fsr3_prepare_main";
pub const FSR3_ACCUMULATE_ENTRY: &str = "fsr3_accumulate_main";
pub const FSR3_RCAS_ENTRY: &str = "fsr3_rcas_main";
pub const FSR3_WORKGROUP_SIZE: [u32; 2] = [8, 8];

/// Pass 1: reverse-Z closest-depth dilation, motion dilation, depth disocclusion,
/// and reactivity preparation at `render_size`.
pub const FSR3_PREPARE_SHADER: &str = r#"
struct Fsr3Params {
    render_size: vec2<u32>,
    display_size: vec2<u32>,
    jitter_px: vec2<f32>,
    pre_exposure: f32,
    sharpness: f32,
    max_samples: f32,
    alpha_min: f32,
    gamma: f32,
    reset: u32,
};

@group(0) @binding(0) var<uniform> params: Fsr3Params;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var motion_tex: texture_2d<f32>;
@group(0) @binding(3) var reactive_tex: texture_2d<f32>;
@group(0) @binding(4) var prev_depth_tex: texture_2d<f32>;
@group(0) @binding(5) var dilated_mv_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var dilated_depth_out: texture_storage_2d<r32float, write>;

@compute @workgroup_size(8, 8, 1)
fn fsr3_prepare_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.render_size.x || gid.y >= params.render_size.y) {
        return;
    }
    let rsize = vec2<i32>(params.render_size);
    let center = vec2<i32>(gid.xy);

    let center_depth = textureLoad(depth_tex, center, 0);

    // Reverse-Z 5-tap cross closest-depth search (largest depth = nearest surface):
    // 44% fewer depth loads than 3x3 and avoids diagonal smearing across thin geometry.
    var best_depth = center_depth;
    var best_coord = center;
    let cross_off = array<vec2<i32>, 4>(
        vec2<i32>(-1, 0),
        vec2<i32>(1, 0),
        vec2<i32>(0, -1),
        vec2<i32>(0, 1),
    );
    for (var i: i32 = 0; i < 4; i = i + 1) {
        let p = clamp(center + cross_off[i], vec2<i32>(0), rsize - vec2<i32>(1));
        let d = textureLoad(depth_tex, p, 0);
        if (d > best_depth) {
            best_depth = d;
            best_coord = p;
        }
    }

    let center_mv = textureLoad(motion_tex, center, 0).xy;
    let dilated_mv = textureLoad(motion_tex, best_coord, 0).xy;
    // Dilate MV across strong foreground silhouettes so sub-pixel moving edges stay
    // crisp without smearing foreground MVs onto slightly deeper layers.
    let use_dilated = (center_depth <= 0.0001 && best_depth > 0.0005)
        || (best_depth > center_depth * 1.30 && best_depth - center_depth > 0.002);
    let mv = select(center_mv, dilated_mv, use_dilated);
    let ref_depth = select(center_depth, best_depth, use_dilated);
    let reactive_in = clamp(textureLoad(reactive_tex, select(center, best_coord, use_dilated), 0).x, 0.0, 1.0);

    // Depth-based disocclusion detection against previous frame's undilated depth
    // over a 5-tap cross (tolerates +/-1 px inter-frame jitter with 44% fewer loads).
    var disocclusion = 0.0;
    let curr_uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(params.render_size);
    let prev_uv = curr_uv + mv;
    let mv_valid = (mv.x == mv.x) && (mv.y == mv.y)
        && prev_uv.x >= 0.0 && prev_uv.x <= 1.0
        && prev_uv.y >= 0.0 && prev_uv.y <= 1.0;
    if (params.reset == 0u && mv_valid) {
        let prev_px = clamp(
            vec2<i32>(floor(prev_uv * vec2<f32>(params.render_size))),
            vec2<i32>(0),
            rsize - vec2<i32>(1),
        );
        let pd0 = textureLoad(prev_depth_tex, prev_px, 0).x;
        var prev_min = pd0;
        var prev_max = pd0;
        for (var i: i32 = 0; i < 4; i = i + 1) {
            let q = clamp(prev_px + cross_off[i], vec2<i32>(0), rsize - vec2<i32>(1));
            let pd = textureLoad(prev_depth_tex, q, 0).x;
            prev_min = min(prev_min, pd);
            prev_max = max(prev_max, pd);
        }
        let gap = max(max(prev_min - ref_depth, ref_depth - prev_max), 0.0);
        let depth_thresh = max(ref_depth * 0.14, 0.0015);
        disocclusion = smoothstep(depth_thresh, depth_thresh * 3.0, gap);
    } else if (params.reset != 0u || !mv_valid) {
        disocclusion = 1.0;
    }

    let auto_reactive = clamp(max(reactive_in, disocclusion * 0.90), 0.0, 1.0);
    let silhouette = select(0.0, 1.0, use_dilated);

    textureStore(dilated_mv_out, center, vec4<f32>(mv.x, mv.y, silhouette, auto_reactive));
    // Store undilated center_depth so next frame's disocclusion test stays sharp.
    textureStore(dilated_depth_out, center, vec4<f32>(center_depth, 0.0, 0.0, 0.0));
}
"#;

/// Pass 2: polynomial Lanczos2 upsampling + Catmull-Rom anti-ringing history
/// + YCoCg ray-AABB clipping + adaptive weight accumulation at `display_size`.
pub const FSR3_ACCUMULATE_SHADER: &str = r#"
struct Fsr3Params {
    render_size: vec2<u32>,
    display_size: vec2<u32>,
    jitter_px: vec2<f32>,
    pre_exposure: f32,
    sharpness: f32,
    max_samples: f32,
    alpha_min: f32,
    gamma: f32,
    reset: u32,
};

@group(0) @binding(0) var<uniform> params: Fsr3Params;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var dilated_mv_tex: texture_2d<f32>;
@group(0) @binding(3) var history_in: texture_2d<f32>;
@group(0) @binding(4) var history_out: texture_storage_2d<rgba16float, write>;

fn sanitize_hdr(c: vec3<f32>) -> vec3<f32> {
    let finite = vec3<f32>(
        select(0.0, c.x, c.x == c.x && abs(c.x) < 1e20),
        select(0.0, c.y, c.y == c.y && abs(c.y) < 1e20),
        select(0.0, c.z, c.z == c.z && abs(c.z) < 1e20),
    );
    return clamp(finite, vec3<f32>(0.0), vec3<f32>(60000.0));
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn karis_compress(c: vec3<f32>, pre_exp: f32) -> vec3<f32> {
    let e = max(c * pre_exp, vec3<f32>(0.0));
    return e / (1.0 + luma(e));
}

fn karis_invert(c: vec3<f32>, pre_exp: f32) -> vec3<f32> {
    let denom = max(1.0 - luma(c), 1e-4);
    return (c / denom) / max(pre_exp, 1e-6);
}

fn rgb_to_ycocg(c: vec3<f32>) -> vec3<f32> {
    let y  =  0.25 * c.r + 0.5 * c.g + 0.25 * c.b;
    let co =  0.5  * c.r             - 0.5  * c.b;
    let cg = -0.25 * c.r + 0.5 * c.g - 0.25 * c.b;
    return vec3<f32>(y, co, cg);
}

fn ycocg_to_rgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

// Polynomial Lanczos2 approximation over x^2 in [0, 4].
fn lanczos2_approx(x2_in: f32) -> f32 {
    let x2 = min(x2_in, 4.0);
    let a = (2.0 / 5.0) * x2 - 1.0;
    let b = (1.0 / 4.0) * x2 - 1.0;
    return ((25.0 / 16.0) * a * a - (25.0 / 16.0 - 1.0)) * (b * b);
}

// Clip history toward the AABB center along the ray onto the YCoCg AABB.
fn clip_aabb(aabb_min: vec3<f32>, aabb_max: vec3<f32>, hist: vec3<f32>) -> vec3<f32> {
    let lo = min(aabb_min, aabb_max);
    let hi = max(aabb_min, aabb_max);
    let mid = 0.5 * (lo + hi);
    let d = hist - mid;
    let extent = max(0.5 * (hi - lo), vec3<f32>(1e-5));
    let rel = d / extent;
    let max_unit = max(abs(rel.x), max(abs(rel.y), abs(rel.z)));
    if (max_unit > 1.0) {
        return clamp(mid + d / max_unit, lo, hi);
    }
    return clamp(hist, lo, hi);
}

fn load_history(coord: vec2<i32>, dsize: vec2<i32>) -> vec4<f32> {
    let p = clamp(coord, vec2<i32>(0), dsize - vec2<i32>(1));
    let raw = textureLoad(history_in, p, 0);
    let c = karis_compress(sanitize_hdr(raw.rgb), params.pre_exposure);
    let w = select(1.0, clamp(raw.a, 0.0, params.max_samples), raw.a == raw.a);
    return vec4<f32>(c, w);
}

fn cr_weights(f: f32) -> vec4<f32> {
    let f2 = f * f;
    let f3 = f2 * f;
    return vec4<f32>(
        -0.5 * f + f2 - 0.5 * f3,
        1.0 - 2.5 * f2 + 1.5 * f3,
        0.5 * f + 2.0 * f2 - 1.5 * f3,
        -0.5 * f2 + 0.5 * f3,
    );
}

// 12-load Catmull-Rom bicubic history resampling (4x4 minus the 4 tiny corners,
// renormalized, with tight anti-ringing clamp against the 2x2 neighborhood): zero phase shift,
// crisp detail across moving frames.
fn sample_history_sharp(uv: vec2<f32>, dsize: vec2<i32>) -> vec4<f32> {
    let fsize = vec2<f32>(dsize);
    let pos = uv * fsize - vec2<f32>(0.5);
    let base = vec2<i32>(floor(pos));
    let f = fract(pos);

    let h00 = load_history(base + vec2<i32>(0, 0), dsize);
    let h10 = load_history(base + vec2<i32>(1, 0), dsize);
    let h01 = load_history(base + vec2<i32>(0, 1), dsize);
    let h11 = load_history(base + vec2<i32>(1, 1), dsize);
    let bil_a = mix(mix(h00.a, h10.a, f.x), mix(h01.a, h11.a, f.x), f.y);
    let h_min = min(min(h00.rgb, h10.rgb), min(h01.rgb, h11.rgb));
    let h_max = max(max(h00.rgb, h10.rgb), max(h01.rgb, h11.rgb));
    let h_span = max(h_max.r - h_min.r, max(h_max.g - h_min.g, h_max.b - h_min.b));

    // Adaptive fast-path: skip the 8 outer Catmull-Rom loads on integer-aligned pixels
    // and low-contrast regions (cuts history bandwidth with negligible visual difference).
    if (f.x * (1.0 - f.x) + f.y * (1.0 - f.y) < 0.002 || h_span < 0.015) {
        let bil_rgb = mix(mix(h00.rgb, h10.rgb, f.x), mix(h01.rgb, h11.rgb, f.x), f.y);
        return vec4<f32>(bil_rgb, bil_a);
    }

    let wx = cr_weights(f.x);
    let wy = cr_weights(f.y);

    let hm10 = load_history(base + vec2<i32>(-1, 0), dsize).rgb;
    let h20  = load_history(base + vec2<i32>(2, 0), dsize).rgb;
    let hm11 = load_history(base + vec2<i32>(-1, 1), dsize).rgb;
    let h21  = load_history(base + vec2<i32>(2, 1), dsize).rgb;
    let h0m1 = load_history(base + vec2<i32>(0, -1), dsize).rgb;
    let h1m1 = load_history(base + vec2<i32>(1, -1), dsize).rgb;
    let h02  = load_history(base + vec2<i32>(0, 2), dsize).rgb;
    let h12  = load_history(base + vec2<i32>(1, 2), dsize).rgb;

    let row_m1 = h0m1 * wx.y + h1m1 * wx.z;
    let row_0  = hm10 * wx.x + h00.rgb * wx.y + h10.rgb * wx.z + h20 * wx.w;
    let row_1  = hm11 * wx.x + h01.rgb * wx.y + h11.rgb * wx.z + h21 * wx.w;
    let row_2  = h02  * wx.y + h12  * wx.z;

    let sum_rgb = row_m1 * wy.x + row_0 * wy.y + row_1 * wy.z + row_2 * wy.w;
    let sum_w = 1.0 - (wx.x + wx.w) * (wy.x + wy.w);
    let cr_rgb = sum_rgb / max(sum_w, 1e-4);

    // Strict 2x2 anti-ringing clamp prevents negative-lobe overshoot from compounding
    // across temporal accumulation frames.
    return vec4<f32>(clamp(cr_rgb, h_min, h_max), bil_a);
}

@compute @workgroup_size(8, 8, 1)
fn fsr3_accumulate_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.display_size.x || gid.y >= params.display_size.y) {
        return;
    }
    let rsize = vec2<i32>(params.render_size);
    let dsize = vec2<i32>(params.display_size);
    let display_uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(params.display_size);
    let render_pos = display_uv * vec2<f32>(params.render_size) + params.jitter_px;
    let center = clamp(vec2<i32>(floor(render_pos)), vec2<i32>(0), rsize - vec2<i32>(1));

    var lanczos_accum = vec3<f32>(0.0);
    var lanczos_wsum = 0.0;
    var center_comp = vec3<f32>(0.0);
    var min_d2 = 1e20;
    var rgb_min = vec3<f32>(1e20);
    var rgb_max = vec3<f32>(-1e20);
    var m1 = vec3<f32>(0.0);
    var m2 = vec3<f32>(0.0);
    var n_min = vec3<f32>(1e20);
    var n_max = vec3<f32>(-1e20);

    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            let q = center + vec2<i32>(dx, dy);
            let p = clamp(q, vec2<i32>(0), rsize - vec2<i32>(1));
            let c_hdr = sanitize_hdr(textureLoad(color_tex, p, 0).rgb);
            let c_comp = karis_compress(c_hdr, params.pre_exposure);
            if (dx == 0 && dy == 0) {
                center_comp = c_comp;
            }
            let delta = (vec2<f32>(q) + vec2<f32>(0.5)) - render_pos;
            let d2 = dot(delta, delta);
            min_d2 = min(min_d2, d2);
            let w = lanczos2_approx(d2);
            lanczos_accum += c_comp * w;
            lanczos_wsum += w;
            rgb_min = min(rgb_min, c_comp);
            rgb_max = max(rgb_max, c_comp);

            let ycocg = rgb_to_ycocg(c_comp);
            m1 += ycocg;
            m2 += ycocg * ycocg;
            n_min = min(n_min, ycocg);
            n_max = max(n_max, ycocg);
        }
    }

    let current_comp = select(
        center_comp,
        clamp(lanczos_accum / max(lanczos_wsum, 1e-4), rgb_min, rgb_max),
        lanczos_wsum > 1e-4,
    );
    let prep = textureLoad(dilated_mv_tex, center, 0);
    let mv = prep.xy;
    let reactive = clamp(prep.w, 0.0, 1.0);

    let prev_uv = display_uv + mv;
    let mv_invalid = (mv.x != mv.x) || (mv.y != mv.y);
    let out_of_bounds = mv_invalid
        || prev_uv.x < 0.0 || prev_uv.x > 1.0
        || prev_uv.y < 0.0 || prev_uv.y > 1.0;

    var final_comp = current_comp;
    var new_weight = 1.0;

    if (params.reset == 0u && !out_of_bounds) {
        let hist = sample_history_sharp(prev_uv, dsize);
        let mean = m1 / 9.0;
        let variance = max(m2 / 9.0 - mean * mean, vec3<f32>(0.0));
        let stddev = sqrt(variance);
        let eff_gamma = mix(params.gamma + 0.35, 1.0, reactive);
        let box_min = max(n_min, mean - eff_gamma * stddev);
        let box_max = min(n_max, mean + eff_gamma * stddev);
        let clipped_ycocg = clip_aabb(box_min, box_max, rgb_to_ycocg(hist.rgb));
        let clipped_hist = max(ycocg_to_rgb(clipped_ycocg), vec3<f32>(0.0));

        // Sub-pixel hit proximity weighting preserves full temporal super-resolution
        // during camera motion while resetting cleanly on disocclusions.
        let hit_w = clamp(exp(-2.8 * min_d2), 0.15, 1.0);
        let retained_w = hist.a * (1.0 - reactive * 0.90);
        new_weight = min(retained_w + hit_w, params.max_samples);
        let min_alpha = params.alpha_min * hit_w;
        let alpha_base = clamp(hit_w / max(new_weight, 1e-3), min_alpha, 1.0);
        let alpha = max(alpha_base, reactive);
        final_comp = mix(clipped_hist, current_comp, alpha);
    }

    let final_hdr = sanitize_hdr(karis_invert(final_comp, params.pre_exposure));
    textureStore(history_out, vec2<i32>(gid.xy), vec4<f32>(final_hdr, new_weight));
}
"#;

/// Pass 3: RCAS (Robust Contrast Adaptive Sharpening) at `display_size`.
pub const FSR3_RCAS_SHADER: &str = r#"
struct Fsr3Params {
    render_size: vec2<u32>,
    display_size: vec2<u32>,
    jitter_px: vec2<f32>,
    pre_exposure: f32,
    sharpness: f32,
    max_samples: f32,
    alpha_min: f32,
    gamma: f32,
    reset: u32,
};

@group(0) @binding(0) var<uniform> params: Fsr3Params;
@group(0) @binding(1) var accum_tex: texture_2d<f32>;
@group(0) @binding(2) var output_tex: texture_storage_2d<rgba16float, write>;

fn sanitize_hdr(c: vec3<f32>) -> vec3<f32> {
    let finite = vec3<f32>(
        select(0.0, c.x, c.x == c.x && abs(c.x) < 1e20),
        select(0.0, c.y, c.y == c.y && abs(c.y) < 1e20),
        select(0.0, c.z, c.z == c.z && abs(c.z) < 1e20),
    );
    return clamp(finite, vec3<f32>(0.0), vec3<f32>(60000.0));
}

fn peak_compress(c: vec3<f32>, pre_exp: f32) -> vec3<f32> {
    let e = max(c * pre_exp, vec3<f32>(0.0));
    let m = max(e.r, max(e.g, e.b));
    return e / (1.0 + m);
}

fn peak_invert(c: vec3<f32>, pre_exp: f32) -> vec3<f32> {
    let m = max(c.r, max(c.g, c.b));
    let denom = max(1.0 - m, 1e-4);
    return (c / denom) / max(pre_exp, 1e-6);
}

fn load_comp(coord: vec2<i32>, dsize: vec2<i32>) -> vec3<f32> {
    let p = clamp(coord, vec2<i32>(0), dsize - vec2<i32>(1));
    return peak_compress(sanitize_hdr(textureLoad(accum_tex, p, 0).rgb), params.pre_exposure);
}

@compute @workgroup_size(8, 8, 1)
fn fsr3_rcas_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.display_size.x || gid.y >= params.display_size.y) {
        return;
    }
    let dsize = vec2<i32>(params.display_size);
    let p = vec2<i32>(gid.xy);
    let e_raw = sanitize_hdr(textureLoad(accum_tex, p, 0).rgb);

    if (params.sharpness <= 0.001) {
        textureStore(output_tex, p, vec4<f32>(e_raw, 1.0));
        return;
    }

    let b = load_comp(p + vec2<i32>(0, -1), dsize);
    let d = load_comp(p + vec2<i32>(-1, 0), dsize);
    let e = peak_compress(e_raw, params.pre_exposure);
    let f = load_comp(p + vec2<i32>(1, 0), dsize);
    let h = load_comp(p + vec2<i32>(0, 1), dsize);

    let b_l = b.g * 0.5 + (b.r + b.b) * 0.25;
    let d_l = d.g * 0.5 + (d.r + d.b) * 0.25;
    let e_l = e.g * 0.5 + (e.r + e.b) * 0.25;
    let f_l = f.g * 0.5 + (f.r + f.b) * 0.25;
    let h_l = h.g * 0.5 + (h.r + h.b) * 0.25;

    // Noise detection: suppress sharpening where local impulse exceeds neighborhood range.
    let mn4_l = min(min(b_l, d_l), min(f_l, h_l));
    let mx4_l = max(max(b_l, d_l), max(f_l, h_l));
    var nz = 0.25 * (b_l + d_l + f_l + h_l) - e_l;
    nz = clamp(abs(nz) / max(max(mx4_l, e_l) - min(mn4_l, e_l), 1e-5), 0.0, 1.0);
    let noise_damp = 1.0 - 0.5 * nz;

    // Per-channel contrast-adaptive lobe bounds to guarantee zero ringing.
    let mn4 = min(min(b, d), min(f, h));
    let mx4 = max(max(b, d), max(f, h));
    let hit_min = min(mn4, e) / max(4.0 * mx4, vec3<f32>(1e-5));
    let hit_max = (vec3<f32>(1.0) - max(mx4, e)) / max(4.0 * (vec3<f32>(1.0) - mn4), vec3<f32>(1e-5));
    let lobe_rgb = min(hit_min, hit_max);
    let lobe_mag = clamp(min(lobe_rgb.r, min(lobe_rgb.g, lobe_rgb.b)), 0.0, 0.1875)
        * clamp(params.sharpness, 0.0, 1.0)
        * noise_damp;
    let w = -lobe_mag;

    let sharpened = clamp((w * (b + d + f + h) + e) / max(4.0 * w + 1.0, 1e-4), vec3<f32>(0.0), vec3<f32>(0.9999));
    let out_hdr = sanitize_hdr(peak_invert(sharpened, params.pre_exposure));
    textureStore(output_tex, p, vec4<f32>(out_hdr, 1.0));
}
"#;

/// Uniform parameter block shared by all three [`Fsr3Pass`] stages (48 bytes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fsr3Params {
    pub render_size: [u32; 2],
    pub display_size: [u32; 2],
    pub jitter_px: [f32; 2],
    pub pre_exposure: f32,
    pub sharpness: f32,
    pub max_samples: f32,
    pub alpha_min: f32,
    pub gamma: f32,
    pub reset: bool,
}

impl Fsr3Params {
    pub const BYTE_SIZE: u64 = 48;

    pub fn new(
        render_size: [u32; 2],
        display_size: [u32; 2],
        jitter_px: [f32; 2],
        pre_exposure: f32,
        sharpness: f32,
        reset: bool,
    ) -> Self {
        let rx = display_size[0].max(1) as f32 / render_size[0].max(1) as f32;
        let ry = display_size[1].max(1) as f32 / render_size[1].max(1) as f32;
        let ratio = rx.max(ry);
        let max_samples = (8.0 * ratio * ratio).clamp(8.0, 64.0);
        Self {
            render_size,
            display_size,
            jitter_px,
            pre_exposure,
            sharpness: if sharpness.is_finite() {
                sharpness.clamp(0.0, 1.0)
            } else {
                sharpness
            },
            max_samples,
            alpha_min: 0.05,
            gamma: 1.35,
            reset,
        }
    }

    pub fn validate(&self) -> Result<(), UpscaleError> {
        let [rw, rh] = self.render_size;
        let [dw, dh] = self.display_size;
        if rw == 0 || rh == 0 {
            return Err(UpscaleError::ZeroDimension(self.render_size));
        }
        if dw == 0 || dh == 0 {
            return Err(UpscaleError::ZeroDimension(self.display_size));
        }
        if rw > MAX_DIMENSION || rh > MAX_DIMENSION {
            return Err(UpscaleError::DimensionExceedsMax {
                size: self.render_size,
                max: MAX_DIMENSION,
            });
        }
        if dw > MAX_DIMENSION || dh > MAX_DIMENSION {
            return Err(UpscaleError::DimensionExceedsMax {
                size: self.display_size,
                max: MAX_DIMENSION,
            });
        }
        if rw > dw || rh > dh {
            return Err(UpscaleError::RenderExceedsDisplay {
                render: self.render_size,
                display: self.display_size,
            });
        }
        if !self.jitter_px[0].is_finite()
            || !self.jitter_px[1].is_finite()
            || !self.sharpness.is_finite()
            || !self.max_samples.is_finite()
            || self.max_samples <= 0.0
        {
            return Err(UpscaleError::NonFiniteInput);
        }
        if !self.alpha_min.is_finite() || self.alpha_min <= 0.0 || self.alpha_min > 1.0 {
            return Err(UpscaleError::InvalidHistoryAlpha {
                min: self.alpha_min,
                max: 1.0,
            });
        }
        if !self.pre_exposure.is_finite() || self.pre_exposure <= 0.0 {
            return Err(UpscaleError::InvalidPreExposure(self.pre_exposure));
        }
        if !self.gamma.is_finite() || self.gamma <= 0.0 {
            return Err(UpscaleError::InvalidGamma(self.gamma));
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> [u8; 48] {
        let mut out = [0u8; 48];
        out[0..4].copy_from_slice(&self.render_size[0].to_le_bytes());
        out[4..8].copy_from_slice(&self.render_size[1].to_le_bytes());
        out[8..12].copy_from_slice(&self.display_size[0].to_le_bytes());
        out[12..16].copy_from_slice(&self.display_size[1].to_le_bytes());
        out[16..20].copy_from_slice(&self.jitter_px[0].to_le_bytes());
        out[20..24].copy_from_slice(&self.jitter_px[1].to_le_bytes());
        out[24..28].copy_from_slice(&self.pre_exposure.to_le_bytes());
        out[28..32].copy_from_slice(&self.sharpness.to_le_bytes());
        out[32..36].copy_from_slice(&self.max_samples.to_le_bytes());
        out[36..40].copy_from_slice(&self.alpha_min.to_le_bytes());
        out[40..44].copy_from_slice(&self.gamma.to_le_bytes());
        out[44..48].copy_from_slice(&u32::from(self.reset).to_le_bytes());
        out
    }
}

/// Device pipeline handles required to initialize [`Fsr3Pass`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fsr3PipelineHandles {
    pub prepare_shader: Handle<ShaderModule>,
    pub prepare_bgl: Handle<BindGroupLayout>,
    pub prepare_pl: Handle<PipelineLayout>,
    pub prepare_pipeline: Handle<ComputePipeline>,
    pub accumulate_shader: Handle<ShaderModule>,
    pub accumulate_bgl: Handle<BindGroupLayout>,
    pub accumulate_pl: Handle<PipelineLayout>,
    pub accumulate_pipeline: Handle<ComputePipeline>,
    pub rcas_shader: Handle<ShaderModule>,
    pub rcas_bgl: Handle<BindGroupLayout>,
    pub rcas_pl: Handle<PipelineLayout>,
    pub rcas_pipeline: Handle<ComputePipeline>,
    pub params_buffer: Handle<Buffer>,
}

/// Per-frame transient/ping-pong texture views for [`Fsr3Pass`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fsr3FrameBindings {
    pub prepare_bg: Handle<BindGroup>,
    pub accumulate_bg: Handle<BindGroup>,
    pub rcas_bg: Handle<BindGroup>,
    pub color: Handle<TextureView>,
    pub depth: Handle<TextureView>,
    pub motion: Handle<TextureView>,
    pub reactive: Handle<TextureView>,
    pub prev_depth: Handle<TextureView>,
    pub dilated_mv: Handle<TextureView>,
    pub dilated_depth: Handle<TextureView>,
    pub history_in: Handle<TextureView>,
    pub history_out: Handle<TextureView>,
    pub sharpened_out: Handle<TextureView>,
}

/// Portable WGSL compute FSR 3-style encoder over `exact-gpu-device`.
#[derive(Clone, Copy, Debug)]
pub struct Fsr3Pass {
    handles: Fsr3PipelineHandles,
    prepare_bg: Handle<BindGroup>,
    accumulate_bg: Handle<BindGroup>,
    rcas_bg: Handle<BindGroup>,
    prev_depth: Handle<TextureView>,
    dilated_mv: Handle<TextureView>,
    dilated_depth: Handle<TextureView>,
    history_accum: Handle<TextureView>,
    sharpness: f32,
}

impl Fsr3Pass {
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        handles: Fsr3PipelineHandles,
        prepare_bg: Handle<BindGroup>,
        accumulate_bg: Handle<BindGroup>,
        rcas_bg: Handle<BindGroup>,
        prev_depth: Handle<TextureView>,
        dilated_mv: Handle<TextureView>,
        dilated_depth: Handle<TextureView>,
        history_accum: Handle<TextureView>,
    ) -> Self {
        Self {
            handles,
            prepare_bg,
            accumulate_bg,
            rcas_bg,
            prev_depth,
            dilated_mv,
            dilated_depth,
            history_accum,
            sharpness: 0.50,
        }
    }

    pub const fn with_sharpness(mut self, sharpness: f32) -> Self {
        self.sharpness = sharpness;
        self
    }

    /// Updates internal ping-pong views (`prev_depth`, `dilated_depth`, `history_accum`)
    /// before calling [`UpscalerBackend::encode`] or [`UpscalerBackend::encode_frame`].
    pub fn set_internal_views(
        &mut self,
        prev_depth: Handle<TextureView>,
        dilated_depth: Handle<TextureView>,
        history_accum: Handle<TextureView>,
    ) {
        self.prev_depth = prev_depth;
        self.dilated_depth = dilated_depth;
        self.history_accum = history_accum;
    }

    /// Updates fresh per-frame `BindGroup` handles before calling [`UpscalerBackend::encode`]
    /// or [`UpscalerBackend::encode_frame`]. Each dispatch destroys its transient bind groups,
    /// so callers must supply unused handles on subsequent frames.
    pub fn set_frame_bind_groups(
        &mut self,
        prepare_bg: Handle<BindGroup>,
        accumulate_bg: Handle<BindGroup>,
        rcas_bg: Handle<BindGroup>,
    ) {
        self.prepare_bg = prepare_bg;
        self.accumulate_bg = accumulate_bg;
        self.rcas_bg = rcas_bg;
    }

    /// Validates and uploads uniform parameters to `params_buffer`.
    /// Call before [`UpscalerBackend::encode`] when not using [`UpscalerBackend::encode_frame`].
    pub fn write_params(
        &self,
        params: &Fsr3Params,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        params.validate()?;
        let param_range = push_bytes(bytes, &params.to_bytes());
        commands.push(Command::WriteBuffer {
            buffer: self.handles.params_buffer,
            offset: 0,
            bytes: param_range,
        });
        Ok(())
    }

    /// Emits shader modules, layouts, pipelines, and uniform buffer commands for all 3 passes.
    pub fn emit_setup(
        handles: Fsr3PipelineHandles,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) {
        let prep_src = push_bytes(bytes, FSR3_PREPARE_SHADER.as_bytes());
        let prep_entry = push_bytes(bytes, FSR3_PREPARE_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            handles.prepare_shader,
            prep_src,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            handles.prepare_bgl,
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Compute,
                    kind: BindingKind::Uniform,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Compute,
                    kind: BindingKind::DepthTexture,
                },
                BindingLayout {
                    binding: 2,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 3,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 4,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 5,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageTextureWriteRgba16Float,
                },
                BindingLayout {
                    binding: 6,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageTextureWriteR32Float,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(
            handles.prepare_pl,
            vec![handles.prepare_bgl],
        ));
        commands.push(Command::CreateComputePipeline(
            handles.prepare_pipeline,
            ComputePipelineDesc {
                layout: handles.prepare_pl,
                shader: handles.prepare_shader,
                entry: prep_entry,
            },
        ));

        let acc_src = push_bytes(bytes, FSR3_ACCUMULATE_SHADER.as_bytes());
        let acc_entry = push_bytes(bytes, FSR3_ACCUMULATE_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            handles.accumulate_shader,
            acc_src,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            handles.accumulate_bgl,
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Compute,
                    kind: BindingKind::Uniform,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 2,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 3,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 4,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageTextureWriteRgba16Float,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(
            handles.accumulate_pl,
            vec![handles.accumulate_bgl],
        ));
        commands.push(Command::CreateComputePipeline(
            handles.accumulate_pipeline,
            ComputePipelineDesc {
                layout: handles.accumulate_pl,
                shader: handles.accumulate_shader,
                entry: acc_entry,
            },
        ));

        let rcas_src = push_bytes(bytes, FSR3_RCAS_SHADER.as_bytes());
        let rcas_entry = push_bytes(bytes, FSR3_RCAS_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            handles.rcas_shader,
            rcas_src,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            handles.rcas_bgl,
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Compute,
                    kind: BindingKind::Uniform,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 2,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageTextureWriteRgba16Float,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(
            handles.rcas_pl,
            vec![handles.rcas_bgl],
        ));
        commands.push(Command::CreateComputePipeline(
            handles.rcas_pipeline,
            ComputePipelineDesc {
                layout: handles.rcas_pl,
                shader: handles.rcas_shader,
                entry: rcas_entry,
            },
        ));

        commands.push(Command::CreateBuffer(
            handles.params_buffer,
            BufferDesc {
                size: Fsr3Params::BYTE_SIZE,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
    }

    /// Creates persistent bind groups (`prepare_bg`, `accumulate_bg`, `rcas_bg`)
    /// for [`Self::emit_dispatch_bound`].
    ///
    /// Recreate (and destroy the old handles) only when texture views change
    /// (e.g. on resize); for ping-pong history buffers, allocate two persistent
    /// sets (even/odd parity) once per resize for zero per-frame handle churn.
    pub fn emit_create_bind_groups(
        &self,
        bindings: &Fsr3FrameBindings,
        commands: &mut Vec<Command>,
    ) {
        let ubuf = || BindingResource::Buffer(self.handles.params_buffer, 0, Fsr3Params::BYTE_SIZE);
        commands.push(Command::CreateBindGroup(
            bindings.prepare_bg,
            self.handles.prepare_bgl,
            vec![
                Binding {
                    binding: 0,
                    resource: ubuf(),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(bindings.depth),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Texture(bindings.motion),
                },
                Binding {
                    binding: 3,
                    resource: BindingResource::Texture(bindings.reactive),
                },
                Binding {
                    binding: 4,
                    resource: BindingResource::Texture(bindings.prev_depth),
                },
                Binding {
                    binding: 5,
                    resource: BindingResource::Texture(bindings.dilated_mv),
                },
                Binding {
                    binding: 6,
                    resource: BindingResource::Texture(bindings.dilated_depth),
                },
            ],
        ));
        commands.push(Command::CreateBindGroup(
            bindings.accumulate_bg,
            self.handles.accumulate_bgl,
            vec![
                Binding {
                    binding: 0,
                    resource: ubuf(),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(bindings.color),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Texture(bindings.dilated_mv),
                },
                Binding {
                    binding: 3,
                    resource: BindingResource::Texture(bindings.history_in),
                },
                Binding {
                    binding: 4,
                    resource: BindingResource::Texture(bindings.history_out),
                },
            ],
        ));
        commands.push(Command::CreateBindGroup(
            bindings.rcas_bg,
            self.handles.rcas_bgl,
            vec![
                Binding {
                    binding: 0,
                    resource: ubuf(),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(bindings.history_out),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Texture(bindings.sharpened_out),
                },
            ],
        ));
    }

    /// Emits uniform upload and all three compute passes (`prepare -> accumulate -> rcas`)
    /// using persistent bind groups previously created via [`Self::emit_create_bind_groups`].
    pub fn emit_dispatch_bound(
        &self,
        params: &Fsr3Params,
        bindings: &Fsr3FrameBindings,
        base_pass_id: u32,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        self.write_params(params, commands, bytes)?;
        self.emit_passes_bound(
            params.render_size,
            params.display_size,
            bindings,
            base_pass_id,
            commands,
        );
        Ok(())
    }

    /// Emits uniform upload, transient bind group creation, all three compute
    /// passes (`prepare -> accumulate -> rcas`), and bind group destruction.
    ///
    /// **Handle retirement**: `prepare_bg`, `accumulate_bg`, and `rcas_bg` are
    /// destroyed and permanently retired after this call (never reuse or
    /// modulo-wrap them). For steady-state rendering with zero per-frame handle
    /// churn, prefer [`Self::emit_create_bind_groups`] + [`Self::emit_dispatch_bound`].
    pub fn emit_dispatch(
        &self,
        params: &Fsr3Params,
        bindings: &Fsr3FrameBindings,
        base_pass_id: u32,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        self.write_params(params, commands, bytes)?;
        self.emit_passes(
            params.render_size,
            params.display_size,
            bindings,
            base_pass_id,
            commands,
        );
        Ok(())
    }

    fn dispatch_parts(&self, dispatch: &UpscaleDispatch) -> (Fsr3Params, Fsr3FrameBindings) {
        (
            Fsr3Params::new(
                dispatch.render_size,
                dispatch.display_size,
                dispatch.jitter_px,
                dispatch.pre_exposure,
                self.sharpness,
                dispatch.reset,
            ),
            Fsr3FrameBindings {
                prepare_bg: self.prepare_bg,
                accumulate_bg: self.accumulate_bg,
                rcas_bg: self.rcas_bg,
                color: dispatch.color,
                depth: dispatch.depth,
                motion: dispatch.motion,
                reactive: dispatch.reactive,
                prev_depth: self.prev_depth,
                dilated_mv: self.dilated_mv,
                dilated_depth: self.dilated_depth,
                history_in: dispatch.history_in,
                history_out: self.history_accum,
                sharpened_out: dispatch.output,
            },
        )
    }

    fn emit_passes_bound(
        &self,
        render_size: [u32; 2],
        display_size: [u32; 2],
        bindings: &Fsr3FrameBindings,
        base_pass_id: u32,
        commands: &mut Vec<Command>,
    ) {
        // 1. Prepare inputs (render_size).
        commands.push(Command::BeginComputePass(ComputePassDesc {
            reads: vec![
                bindings.depth,
                bindings.motion,
                bindings.reactive,
                bindings.prev_depth,
            ],
            writes: vec![bindings.dilated_mv, bindings.dilated_depth],
            pass: base_pass_id,
        }));
        commands.push(Command::SetComputePipeline(self.handles.prepare_pipeline));
        commands.push(Command::SetComputeBindGroup(0, bindings.prepare_bg));
        commands.push(Command::DispatchWorkgroups(
            render_size[0].div_ceil(FSR3_WORKGROUP_SIZE[0]),
            render_size[1].div_ceil(FSR3_WORKGROUP_SIZE[1]),
            1,
        ));
        commands.push(Command::EndComputePass);

        // 2. Accumulate (display_size).
        commands.push(Command::BeginComputePass(ComputePassDesc {
            reads: vec![bindings.color, bindings.dilated_mv, bindings.history_in],
            writes: vec![bindings.history_out],
            pass: base_pass_id.wrapping_add(1),
        }));
        commands.push(Command::SetComputePipeline(
            self.handles.accumulate_pipeline,
        ));
        commands.push(Command::SetComputeBindGroup(0, bindings.accumulate_bg));
        commands.push(Command::DispatchWorkgroups(
            display_size[0].div_ceil(FSR3_WORKGROUP_SIZE[0]),
            display_size[1].div_ceil(FSR3_WORKGROUP_SIZE[1]),
            1,
        ));
        commands.push(Command::EndComputePass);

        // 3. RCAS sharpening (display_size).
        commands.push(Command::BeginComputePass(ComputePassDesc {
            reads: vec![bindings.history_out],
            writes: vec![bindings.sharpened_out],
            pass: base_pass_id.wrapping_add(2),
        }));
        commands.push(Command::SetComputePipeline(self.handles.rcas_pipeline));
        commands.push(Command::SetComputeBindGroup(0, bindings.rcas_bg));
        commands.push(Command::DispatchWorkgroups(
            display_size[0].div_ceil(FSR3_WORKGROUP_SIZE[0]),
            display_size[1].div_ceil(FSR3_WORKGROUP_SIZE[1]),
            1,
        ));
        commands.push(Command::EndComputePass);
    }

    fn emit_passes(
        &self,
        render_size: [u32; 2],
        display_size: [u32; 2],
        bindings: &Fsr3FrameBindings,
        base_pass_id: u32,
        commands: &mut Vec<Command>,
    ) {
        self.emit_create_bind_groups(bindings, commands);
        self.emit_passes_bound(render_size, display_size, bindings, base_pass_id, commands);
        for bg in [
            bindings.prepare_bg,
            bindings.accumulate_bg,
            bindings.rcas_bg,
        ] {
            commands.push(Command::Destroy(
                Kind::BindGroup,
                Handle::new(bg.index, bg.generation),
            ));
        }
    }
}

impl UpscalerBackend for Fsr3Pass {
    /// Returns [`MotionBackend::ExactPortable`] because the portable WGSL passes
    /// consume canonical UV-space motion vectors (`prev_uv - curr_uv`), matching
    /// [`crate::CameraMotionPass`] and [`crate::TaauPass`].
    fn kind(&self) -> MotionBackend {
        MotionBackend::ExactPortable
    }

    /// Encodes all three compute passes for a frame whose uniform buffer has been
    /// uploaded via [`Self::write_params`] and whose transient bind groups and
    /// ping-pong views have been set via [`Self::set_frame_bind_groups`] and
    /// [`Self::set_internal_views`].
    fn encode(
        &mut self,
        dispatch: &UpscaleDispatch,
        commands: &mut Vec<Command>,
    ) -> Result<(), UpscaleError> {
        let (params, bindings) = self.dispatch_parts(dispatch);
        params.validate()?;
        self.emit_passes(
            params.render_size,
            params.display_size,
            &bindings,
            dispatch.pass_id,
            commands,
        );
        Ok(())
    }

    fn encode_frame(
        &mut self,
        dispatch: &UpscaleDispatch,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        let (params, bindings) = self.dispatch_parts(dispatch);
        self.emit_dispatch(&params, &bindings, dispatch.pass_id, commands, bytes)
    }
}

fn push_bytes(arena: &mut Vec<u8>, data: &[u8]) -> exact_gpu_device::ByteRange {
    let offset = arena.len() as u32;
    arena.extend_from_slice(data);
    exact_gpu_device::ByteRange {
        offset,
        length: data.len() as u32,
    }
}
