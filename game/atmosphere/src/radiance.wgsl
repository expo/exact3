struct rc_vertex_out {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) payload: u32,
    @location(1) uv: vec2f,
}

@vertex fn rc_vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) instance: u32) -> rc_vertex_out {
    let p = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return rc_vertex_out(
        vec4f(p[i], 1.0, 1.0),
        exact_record(instance).payload,
        p[i] * vec2f(0.5, -0.5) + 0.5,
    );
}

@group(2) @binding(2) var rc_cascade_in: texture_2d<f32>;

const RC_TAU: f32 = 6.2831853;
const RC_MAX: f32 = 60000.0;

fn rc_param(id: u32, slot: u32) -> f32 {
    return mix(post_payloads[id].before[slot].x, post_payloads[id].now[slot].x, exact_globals.phase);
}

fn rc_read_scene(px: vec2i, flags: vec4u) -> vec3f {
    let limit = vec2i(textureDimensions(post_colour)) - vec2i(1);
    let c = textureLoad(post_colour, clamp(px, vec2i(0), limit), 0).rgb;
    return select(c, post_srgb_to_linear(c), flags.y != 0u);
}

fn rc_output(rgb: vec3f, alpha: f32, flags: vec4u) -> vec4f {
    let clamped = min(max(rgb, vec3f(0.0)), vec3f(RC_MAX));
    let out_rgb = select(clamped, post_linear_to_srgb(clamped), flags.z != 0u);
    return vec4f(out_rgb, alpha);
}

fn rc_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn rc_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        rc_det(a.yzw, b.yzw, c.yzw),
        -rc_det(a.xzw, b.xzw, c.xzw),
        rc_det(a.xyw, b.xyw, c.xyw),
        -rc_det(a.xyz, b.xyz, c.xyz),
    );
}

fn rc_point(m: mat4x4f, nx: f32, ny: f32, nz: f32) -> vec4f {
    let p = rc_cross4(m[0] - nx * m[3], m[1] - ny * m[3], m[2] - nz * m[3]);
    return select(p, -p, dot(m[3], p) < 0.0);
}

fn rc_eye(m: mat4x4f) -> vec4f {
    let e = rc_cross4(m[0], m[1], m[3]);
    return select(e, -e, dot(m[2], e) < 0.0);
}

fn rc_eye_pos(m: mat4x4f, uv: vec2f) -> vec3f {
    let e = rc_eye(m);
    if (e.w > 1e-5) {
        return e.xyz / e.w;
    }
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let q = rc_point(m, ndc.x, ndc.y, 1.0);
    return q.xyz / max(abs(q.w), 1e-6) * select(1.0, -1.0, q.w < 0.0);
}

fn rc_world(m: mat4x4f, uv: vec2f, z: f32) -> vec3f {
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let q = rc_point(m, ndc.x, ndc.y, z);
    return q.xyz / max(abs(q.w), 1e-6) * select(1.0, -1.0, q.w < 0.0);
}

fn rc_depth_uv(uv: vec2f, full_size: vec2f) -> f32 {
    let limit = vec2i(full_size) - vec2i(1);
    let px = clamp(vec2i(uv * full_size), vec2i(0), limit);
    return textureLoad(post_depth, px, 0);
}

// The normal from depth differences across `RC_NORMAL_SPAN` pixels each way.
// Adjacent pixels sit millimetres apart, the same order as the unprojection's
// float error, and their normals scattered enough to break the GI into dashes.
const RC_NORMAL_SPAN: i32 = 6;

fn rc_normal(m: mat4x4f, px: vec2i, center_d: f32, center_pos: vec3f, full_size: vec2f) -> vec3f {
    let limit = vec2i(full_size) - vec2i(1);
    let inv = vec2f(1.0) / max(full_size, vec2f(1.0));
    let px_l = clamp(px - vec2i(RC_NORMAL_SPAN, 0), vec2i(0), limit);
    let px_r = clamp(px + vec2i(RC_NORMAL_SPAN, 0), vec2i(0), limit);
    let px_u = clamp(px - vec2i(0, RC_NORMAL_SPAN), vec2i(0), limit);
    let px_d = clamp(px + vec2i(0, RC_NORMAL_SPAN), vec2i(0), limit);
    let dl = textureLoad(post_depth, px_l, 0);
    let dr = textureLoad(post_depth, px_r, 0);
    let du = textureLoad(post_depth, px_u, 0);
    let dd = textureLoad(post_depth, px_d, 0);

    let pl = rc_world(m, (vec2f(px_l) + 0.5) * inv, dl);
    let pr = rc_world(m, (vec2f(px_r) + 0.5) * inv, dr);
    let pu = rc_world(m, (vec2f(px_u) + 0.5) * inv, du);
    let pd = rc_world(m, (vec2f(px_d) + 0.5) * inv, dd);

    let dx = select(center_pos - pl, pr - center_pos, abs(dr - center_d) < abs(dl - center_d));
    let dy = select(center_pos - pu, pd - center_pos, abs(dd - center_d) < abs(du - center_d));
    let raw_n = cross(dy, dx);
    if (dot(raw_n, raw_n) < 1e-12) {
        return vec3f(0.0, 1.0, 0.0);
    }
    return normalize(raw_n);
}

fn rc_angle_index(dir: vec2i, dirs: i32) -> i32 {
    var idx = 0;
    var d = dirs >> 1;
    for (var level = 0; level < 3; level++) {
        if (d <= 0) {
            break;
        }
        let bx = (dir.x / d) & 1;
        let by = (dir.y / d) & 1;
        idx = idx * 4 + (by * 2 + bx);
        d >>= 1;
    }
    return idx;
}

fn rc_dir_vec(dir: vec2i, dirs: i32) -> vec2f {
    let idx = rc_angle_index(dir, dirs);
    let total = f32(dirs * dirs);
    let angle = (f32(idx) + 0.5) * (RC_TAU / total);
    return vec2f(cos(angle), sin(angle));
}

// The k-th of `rays` directions spread evenly across a direction texel's bin.
fn rc_bin_ray(dir: vec2i, dirs: i32, k: i32, rays: i32) -> vec2f {
    let idx = rc_angle_index(dir, dirs);
    let bin = RC_TAU / f32(dirs * dirs);
    let angle = (f32(idx) + (f32(k) + 0.5) / f32(rays)) * bin;
    return vec2f(cos(angle), sin(angle));
}

fn rc_compress_emit(emit_rgb: vec3f) -> vec3f {
    let peak = max(max(emit_rgb.r, emit_rgb.g), emit_rgb.b);
    if (peak <= 6000.0) {
        return emit_rgb;
    }
    let compressed_peak = 6000.0 + log2(1.0 + (peak - 6000.0)) * 450.0;
    return emit_rgb * (compressed_peak / max(peak, 1e-4));
}

fn rc_trace_interval(
    m: mat4x4f,
    eye_pos: vec3f,
    probe_uv: vec2f,
    probe_pos: vec3f,
    probe_normal: vec3f,
    probe_cam_d: f32,
    dir_px: vec2f,
    t_start: f32,
    t_end: f32,
    steps: i32,
    full_size: vec2f,
    emissive_boost: f32,
    sky_bounce: f32,
    falloff: f32,
    flags: vec4u,
) -> vec4f {
    let limit = vec2i(full_size) - vec2i(1);
    let inv_full = vec2f(1.0) / max(full_size, vec2f(1.0));
    let corridor = max(0.85, probe_cam_d * 0.35);
    let max_range = max(4.0, probe_cam_d * 0.70);

    var rad = vec3f(0.0);
    var vis = 1.0;
    for (var s = 0; s < steps; s++) {
        let frac = (f32(s) + 0.5) / f32(steps);
        let t = mix(t_start, t_end, frac);
        let tap_uv = probe_uv + dir_px * t * inv_full;
        if (tap_uv.x < 0.0 || tap_uv.x > 1.0 || tap_uv.y < 0.0 || tap_uv.y > 1.0) {
            break;
        }
        let tap_px = clamp(vec2i(tap_uv * full_size), vec2i(0), limit);
        let tap_d = textureLoad(post_depth, tap_px, 0);
        if (tap_d <= 1e-5) {
            if (sky_bounce > 1e-4) {
                let sky_col = rc_read_scene(tap_px, flags);
                rad += vis * rc_compress_emit(sky_col) * (sky_bounce * 0.25 / f32(steps));
            }
            continue;
        }

        let tap_pos = rc_world(m, (vec2f(tap_px) + 0.5) * inv_full, tap_d);
        let to_tap = tap_pos - probe_pos;
        let d3 = length(to_tap);
        if (d3 < 0.02 || d3 > max_range) {
            continue;
        }
        let tap_cam_d = distance(tap_pos, eye_pos);
        let dz = tap_cam_d - probe_cam_d;
        if (abs(dz) > corridor) {
            continue;
        }
        // A tap on the probe's own surface (within its tangent plane) neither
        // lights nor blocks it: counted, an obliquely seen wall blocked and lit
        // itself. Light from above the plane arrives at `lambert` incidence, so
        // an emitter seen along a wall lights it far less than one in front.
        let lift = dot(probe_normal, to_tap);
        if (lift < 0.02 + 0.06 * d3) {
            continue;
        }
        let lambert = lift / d3;
        let tap_hdr = rc_read_scene(tap_px, flags);
        let peak = max(max(tap_hdr.r, tap_hdr.g), tap_hdr.b);
        let is_emitter = peak > 0.9;

        if (is_emitter) {
            let atten = 1.0 / (1.0 + pow(d3 * 0.45, falloff));
            let emit = rc_compress_emit(tap_hdr * emissive_boost);
            rad += vis * emit * (atten * lambert);
            vis *= 0.05;
            if (vis < 0.02) {
                break;
            }
        } else {
            let atten = 1.0 / (1.0 + pow(d3 * 0.45, falloff));
            rad += vis * rc_compress_emit(tap_hdr) * (0.45 * atten * lambert);
            vis = 0.0;
            break;
        }
    }
    return vec4f(rad, vis);
}

// A direction texel stands for its whole angular bin, so it averages `rays`
// rays across the bin. With one ray the gaps between neighbouring bins grow to
// many probe spacings by the interval's end, and an emitter reaches the probes
// as displaced copies of its own silhouette.
fn rc_trace_bin(
    m: mat4x4f,
    eye_pos: vec3f,
    probe_uv: vec2f,
    probe_pos: vec3f,
    probe_normal: vec3f,
    probe_cam_d: f32,
    dir: vec2i,
    dirs: i32,
    rays: i32,
    t_start: f32,
    t_end: f32,
    steps: i32,
    full_size: vec2f,
    emissive_boost: f32,
    sky_bounce: f32,
    falloff: f32,
    flags: vec4u,
) -> vec4f {
    var sum = vec4f(0.0);
    for (var k = 0; k < rays; k++) {
        sum += rc_trace_interval(
            m, eye_pos, probe_uv, probe_pos, probe_normal, probe_cam_d,
            rc_bin_ray(dir, dirs, k, rays), t_start, t_end, steps, full_size,
            emissive_boost, sky_bounce, falloff, flags,
        );
    }
    return sum / f32(rays);
}

fn rc_sample_tile(tile_coord: vec2i, dirs: i32, uv: vec2f) -> vec4f {
    let dims = vec2i(textureDimensions(rc_cascade_in));
    let tile_sz = max(dims / dirs, vec2i(1));
    let origin = tile_coord * tile_sz;
    let max_local = tile_sz - vec2i(1);
    let f = clamp(uv, vec2f(0.0), vec2f(1.0)) * vec2f(tile_sz) - vec2f(0.5);
    let base = vec2i(floor(f));
    let frac = clamp(f - vec2f(base), vec2f(0.0), vec2f(1.0));
    let i0 = clamp(base, vec2i(0), max_local);
    let i1 = clamp(base + vec2i(1), vec2i(0), max_local);
    let c00 = textureLoad(rc_cascade_in, origin + i0, 0);
    let c10 = textureLoad(rc_cascade_in, origin + vec2i(i1.x, i0.y), 0);
    let c01 = textureLoad(rc_cascade_in, origin + vec2i(i0.x, i1.y), 0);
    let c11 = textureLoad(rc_cascade_in, origin + i1, 0);
    let top = mix(c00, c10, frac.x);
    let bot = mix(c01, c11, frac.x);
    return mix(top, bot, frac.y);
}

fn rc_effective_radius(id: u32, full_size: vec2f) -> f32 {
    let r = max(rc_param(id, 1u), 16.0);
    return min(r, max(full_size.x, full_size.y) * 0.65);
}

struct rc_probe_hit {
    value: vec4f,
    probe_uv: vec2f,
    dir_coord: vec2i,
    valid: bool,
}

fn rc_trace_cascade(
    id: u32,
    pos_xy: vec2f,
    target_dims: vec2i,
    dirs: i32,
    t_frac_0: f32,
    t_frac_1: f32,
    steps: i32,
    rays: i32,
) -> rc_probe_hit {
    let full_size = vec2f(textureDimensions(post_colour));
    let tile_sz = max(target_dims / dirs, vec2i(1));
    let px = vec2i(pos_xy);
    let dir_coord = px / tile_sz;
    if (dir_coord.x >= dirs || dir_coord.y >= dirs) {
        return rc_probe_hit(vec4f(0.0), vec2f(0.0), dir_coord, false);
    }
    let probe_coord = px - dir_coord * tile_sz;
    let probe_uv = (vec2f(probe_coord) + vec2f(0.5)) / vec2f(tile_sz);
    let probe_d = rc_depth_uv(probe_uv, full_size);
    if (probe_d <= 1e-5) {
        return rc_probe_hit(vec4f(0.0, 0.0, 0.0, 1.0), probe_uv, dir_coord, true);
    }

    let m = transpose(exact_globals.view_proj);
    let eye_pos = rc_eye_pos(m, probe_uv);
    let probe_pos = rc_world(m, probe_uv, probe_d);
    let probe_cam_d = distance(probe_pos, eye_pos);
    let full_px = clamp(vec2i(probe_uv * full_size), vec2i(0), vec2i(full_size) - vec2i(1));
    let probe_n = rc_normal(m, full_px, probe_d, probe_pos, full_size);

    let radius = rc_effective_radius(id, full_size);
    let emissive_boost = max(rc_param(id, 2u), 0.0);
    let sky_bounce = max(rc_param(id, 3u), 0.0);
    let falloff = max(rc_param(id, 4u), 0.2);
    let flags = post_payloads[id].stepped;

    let local = rc_trace_bin(
        m, eye_pos, probe_uv, probe_pos, probe_n, probe_cam_d, dir_coord, dirs, rays,
        radius * t_frac_0, radius * t_frac_1, steps, full_size,
        emissive_boost, sky_bounce, falloff, flags,
    );
    return rc_probe_hit(local, probe_uv, dir_coord, true);
}

fn rc_merge_upper(hit: rc_probe_hit, dirs: i32) -> vec4f {
    if (!hit.valid || hit.value.a <= 0.005) {
        return hit.value;
    }
    let sub0 = rc_sample_tile(hit.dir_coord * 2 + vec2i(0, 0), dirs * 2, hit.probe_uv);
    let sub1 = rc_sample_tile(hit.dir_coord * 2 + vec2i(1, 0), dirs * 2, hit.probe_uv);
    let sub2 = rc_sample_tile(hit.dir_coord * 2 + vec2i(0, 1), dirs * 2, hit.probe_uv);
    let sub3 = rc_sample_tile(hit.dir_coord * 2 + vec2i(1, 1), dirs * 2, hit.probe_uv);
    let upper = 0.25 * (sub0 + sub1 + sub2 + sub3);
    return vec4f(hit.value.rgb + hit.value.a * upper.rgb, hit.value.a * upper.a);
}

@fragment fn rc_cascade_2(v: rc_vertex_out) -> @location(0) vec4f {
    let target_dims = vec2i(textureDimensions(post_colour) >> vec2u(1u));
    return rc_trace_cascade(v.payload, v.position.xy, target_dims, 8, 0.50, 1.00, 6, 2).value;
}

@fragment fn rc_cascade_1(v: rc_vertex_out) -> @location(0) vec4f {
    let target_dims = vec2i(textureDimensions(rc_cascade_in));
    let hit = rc_trace_cascade(v.payload, v.position.xy, target_dims, 4, 0.22, 0.50, 5, 4);
    return rc_merge_upper(hit, 4);
}

@fragment fn rc_cascade_0(v: rc_vertex_out) -> @location(0) vec4f {
    let target_dims = vec2i(textureDimensions(rc_cascade_in));
    let hit = rc_trace_cascade(v.payload, v.position.xy, target_dims, 2, 0.06, 0.22, 4, 8);
    return rc_merge_upper(hit, 2);
}

@fragment fn rc_compose(v: rc_vertex_out) -> @location(0) vec4f {
    let id = v.payload;
    let flags = post_payloads[id].stepped;
    let full_size = vec2f(textureDimensions(post_colour));
    let px = clamp(vec2i(v.position.xy), vec2i(0), vec2i(full_size) - vec2i(1));
    let scene_raw = textureLoad(post_colour, px, 0);
    let scene_rgb = select(scene_raw.rgb, post_srgb_to_linear(scene_raw.rgb), flags.y != 0u);
    let intensity = max(rc_param(id, 0u), 0.0);
    let depth = textureLoad(post_depth, px, 0);
    if (intensity <= 0.001 || depth <= 1e-5) {
        return rc_output(scene_rgb, scene_raw.a, flags);
    }

    let inv_full = vec2f(1.0) / max(full_size, vec2f(1.0));
    let uv = (vec2f(px) + vec2f(0.5)) * inv_full;
    let m = transpose(exact_globals.view_proj);
    let eye_pos = rc_eye_pos(m, uv);
    let pos = rc_world(m, uv, depth);
    let cam_dist = distance(pos, eye_pos);
    let normal = rc_normal(m, px, depth, pos, full_size);

    let cam_r = normalize(select(vec3f(1.0, 0.0, 0.0), m[0].xyz, dot(m[0].xyz, m[0].xyz) > 1e-12));
    let cam_u = normalize(select(vec3f(0.0, 1.0, 0.0), m[1].xyz, dot(m[1].xyz, m[1].xyz) > 1e-12));

    let rc_dims = vec2i(textureDimensions(rc_cascade_in));
    let tile0 = max(rc_dims / 2, vec2i(1));
    let f = uv * vec2f(tile0) - vec2f(0.5);
    let base = vec2i(floor(f));
    let frac = clamp(f - vec2f(base), vec2f(0.0), vec2f(1.0));
    let i0 = clamp(base, vec2i(0), tile0 - vec2i(1));
    let i1 = clamp(base + vec2i(1), vec2i(0), tile0 - vec2i(1));

    let p00 = i0;
    let p10 = vec2i(i1.x, i0.y);
    let p01 = vec2i(i0.x, i1.y);
    let p11 = i1;
    let b00 = (1.0 - frac.x) * (1.0 - frac.y);
    let b10 = frac.x * (1.0 - frac.y);
    let b01 = (1.0 - frac.x) * frac.y;
    let b11 = frac.x * frac.y;

    let sigma = max(0.25, cam_dist * 0.08);
    let inv_2s2 = 1.0 / (2.0 * sigma * sigma);
    let probes = array<vec2i, 4>(p00, p10, p01, p11);
    let bws = array<f32, 4>(b00, b10, b01, b11);
    var weights: array<f32, 4>;
    var w_sum = 0.0;
    for (var k = 0; k < 4; k++) {
        let p_uv = (vec2f(probes[k]) + vec2f(0.5)) / vec2f(tile0);
        let p_d = rc_depth_uv(p_uv, full_size);
        var dw = 0.0;
        if (p_d > 1e-5) {
            let p_world = rc_world(m, p_uv, p_d);
            let dz = abs(distance(p_world, eye_pos) - cam_dist);
            dw = exp(-(dz * dz) * inv_2s2);
        }
        weights[k] = bws[k] * dw;
        w_sum += weights[k];
    }
    if (w_sum < 1e-4) {
        weights = bws;
        w_sum = 1.0;
    }

    let radius = rc_effective_radius(id, full_size);
    let emissive_boost = max(rc_param(id, 2u), 0.0);
    let sky_bounce = max(rc_param(id, 3u), 0.0);
    let falloff = max(rc_param(id, 4u), 0.2);

    var gi = vec3f(0.0);
    var dir_w_sum = 0.0;
    for (var dy = 0; dy < 2; dy++) {
        for (var dx = 0; dx < 2; dx++) {
            let dc = vec2i(dx, dy);
            let origin = dc * tile0;
            let dir_px = rc_dir_vec(dc, 2);
            let near_hit = rc_trace_bin(
                m, eye_pos, uv, pos, normal, cam_dist, dc, 2, 2,
                1.5, max(2.5, radius * 0.06), 4, full_size,
                emissive_boost, sky_bounce, falloff, flags,
            );
            var far_rad = vec3f(0.0);
            for (var k = 0; k < 4; k++) {
                far_rad += textureLoad(rc_cascade_in, origin + probes[k], 0).rgb * weights[k];
            }
            far_rad /= w_sum;
            let rad = near_hit.rgb + near_hit.a * far_rad;
            let world_dir = normalize(cam_r * dir_px.x - cam_u * dir_px.y);
            let cos_w = 0.35 + 0.65 * max(dot(normal, world_dir), 0.0);
            gi += rad * cos_w;
            dir_w_sum += cos_w;
        }
    }
    gi /= max(dir_w_sum, 1e-4);

    let gi_peak = max(max(gi.r, gi.g), gi.b);
    let gi_excess = max(gi_peak - 8000.0, 0.0);
    let compressed = select(
        gi,
        gi * ((8000.0 + log2(1.0 + gi_excess) * 600.0) / max(gi_peak, 1e-4)),
        gi_peak > 8000.0,
    );
    let scene_peak = max(max(scene_rgb.r, scene_rgb.g), scene_rgb.b);
    let comp_peak = max(max(compressed.r, compressed.g), compressed.b);
    let self_atten = 1.0 / (1.0 + max(scene_peak / max(comp_peak, 0.5) - 2.0, 0.0) * 0.35);
    let out_rgb = scene_rgb + compressed * intensity * self_atten;
    return rc_output(out_rgb, scene_raw.a, flags);
}

@fragment fn rc_single(v: rc_vertex_out) -> @location(0) vec4f {
    let id = v.payload;
    let flags = post_payloads[id].stepped;
    let full_size = vec2f(textureDimensions(post_colour));
    let px = clamp(vec2i(v.position.xy), vec2i(0), vec2i(full_size) - vec2i(1));
    let scene_raw = textureLoad(post_colour, px, 0);
    let scene_rgb = select(scene_raw.rgb, post_srgb_to_linear(scene_raw.rgb), flags.y != 0u);
    let intensity = max(rc_param(id, 0u), 0.0);
    let depth = textureLoad(post_depth, px, 0);
    if (intensity <= 0.001 || depth <= 1e-5) {
        return rc_output(scene_rgb, scene_raw.a, flags);
    }

    let inv_full = vec2f(1.0) / max(full_size, vec2f(1.0));
    let uv = (vec2f(px) + vec2f(0.5)) * inv_full;
    let m = transpose(exact_globals.view_proj);
    let eye_pos = rc_eye_pos(m, uv);
    let pos = rc_world(m, uv, depth);
    let cam_dist = distance(pos, eye_pos);
    let normal = rc_normal(m, px, depth, pos, full_size);
    let radius = clamp(rc_param(id, 1u), 1.0, max(full_size.x, full_size.y));
    let emissive_boost = max(rc_param(id, 2u), 0.0);
    let sky_bounce = max(rc_param(id, 3u), 0.0);
    let falloff = max(rc_param(id, 4u), 0.2);

    var gi = vec3f(0.0);
    for (var i = 0; i < 8; i++) {
        let angle = (f32(i) + 0.5) * (RC_TAU / 8.0);
        let dir_px = vec2f(cos(angle), sin(angle));
        gi += rc_trace_interval(
            m, eye_pos, uv, pos, normal, cam_dist, dir_px,
            1.0, radius, 4, full_size,
            emissive_boost, sky_bounce, falloff, flags,
        ).rgb;
    }
    gi *= 0.125;
    let gi_peak = max(max(gi.r, gi.g), gi.b);
    let gi_excess = max(gi_peak - 8000.0, 0.0);
    let compressed = select(
        gi,
        gi * ((8000.0 + log2(1.0 + gi_excess) * 600.0) / max(gi_peak, 1e-4)),
        gi_peak > 8000.0,
    );
    let scene_peak = max(max(scene_rgb.r, scene_rgb.g), scene_rgb.b);
    let comp_peak = max(max(compressed.r, compressed.g), compressed.b);
    let self_atten = 1.0 / (1.0 + max(scene_peak / max(comp_peak, 0.5) - 2.0, 0.0) * 0.35);
    return rc_output(scene_rgb + compressed * intensity * self_atten, scene_raw.a, flags);
}
