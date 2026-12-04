// Projected ground scorch decals overlay pass (LLP 1208.007 §4).
// Draws back-facing unit OBB cubes (Cull::Front) over post.scene, reconstructing world
// position and surface normal from post.depth via textureLoad (no sampler).

struct ScorchPayload {
    v0: vec4f, // center.xyz, radius
    v1: vec4f, // height, tick_hz, ember_seconds, char_strength
    start_lo: u32,
    start_hi: u32,
    seed: u32,
    ember_luminance: f32,
}

@group(1) @binding(0) var<storage, read> decal_payloads: array<ScorchPayload>;
@group(2) @binding(0) var decal_depth: texture_depth_2d;

struct DecalOut {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) payload: u32,
}

fn dec_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn dec_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        dec_det(a.yzw, b.yzw, c.yzw),
        -dec_det(a.xzw, b.xzw, c.xzw),
        dec_det(a.xyw, b.xyw, c.xyw),
        -dec_det(a.xyz, b.xyz, c.xyz),
    );
}

fn dec_world(m: mat4x4f, uv: vec2f, z: f32) -> vec3f {
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let p = dec_cross4(m[0] - ndc.x * m[3], m[1] - ndc.y * m[3], m[2] - z * m[3]);
    let q = select(p, -p, dot(m[3], p) < 0.0);
    return q.xyz / max(abs(q.w), 1e-6) * select(1.0, -1.0, q.w < 0.0);
}

fn dec_hash2(p: vec2f) -> f32 {
    let q = fract(p * vec2f(127.1, 311.7));
    let d = dot(q, q + vec2f(34.5));
    return fract(d * (q.x + q.y));
}

fn dec_noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = dec_hash2(i);
    let b = dec_hash2(i + vec2f(1.0, 0.0));
    let c = dec_hash2(i + vec2f(0.0, 1.0));
    let d = dec_hash2(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn dec_elapsed_sec(start_lo: u32, start_hi: u32, hz: f32) -> f32 {
    let k = exact_globals.time;
    let d_lo = k.x - start_lo;
    let borrow = select(0u, 1u, k.x < start_lo);
    let d_hi = k.y - start_hi - borrow;
    if (d_hi >= 0x80000000u) {
        return 0.0;
    }
    let ticks = f32(d_lo) + f32(d_hi) * 4294967296.0 + f32(k.z) / 256.0;
    return ticks / max(hz, 1.0);
}

@vertex
fn decal_vertex(
    @location(0) pos: vec3f,
    @builtin(instance_index) instance: u32,
) -> DecalOut {
    let record = exact_record(instance);
    let d = decal_payloads[record.payload];
    let extent = vec3f(max(d.v0.w, 0.05) * 2.0, max(d.v1.x, 0.05) * 2.0, max(d.v0.w, 0.05) * 2.0);
    let world = d.v0.xyz + pos * extent;
    var out: DecalOut;
    out.position = exact_clip(world);
    out.payload = record.payload;
    return out;
}

@fragment
fn decal_fragment(in: DecalOut) -> @location(0) vec4f {
    let size = max(exact_globals.viewport, vec2f(1.0));
    let limit = vec2i(size) - vec2i(1);
    let px = clamp(vec2i(in.position.xy), vec2i(0), limit);
    let scene_z = textureLoad(decal_depth, px, 0);
    if (scene_z <= 1e-5) {
        discard;
    }

    let inv_size = vec2f(1.0) / size;
    let m = transpose(exact_globals.view_proj);
    let uv = (vec2f(px) + 0.5) * inv_size;
    let world_pos = dec_world(m, uv, scene_z);

    let d = decal_payloads[in.payload];
    let full = vec3f(max(d.v0.w, 0.05) * 2.0, max(d.v1.x, 0.05) * 2.0, max(d.v0.w, 0.05) * 2.0);
    let local = (world_pos - d.v0.xyz) / full;
    if (abs(local.x) > 0.5 || abs(local.y) > 0.5 || abs(local.z) > 0.5) {
        discard;
    }

    // Reconstruct surface normal from neighboring post.depth samples to fade steep walls.
    let px_l = clamp(px - vec2i(1, 0), vec2i(0), limit);
    let px_r = clamp(px + vec2i(1, 0), vec2i(0), limit);
    let px_u = clamp(px - vec2i(0, 1), vec2i(0), limit);
    let px_d = clamp(px + vec2i(0, 1), vec2i(0), limit);
    let dl = textureLoad(decal_depth, px_l, 0);
    let dr = textureLoad(decal_depth, px_r, 0);
    let du = textureLoad(decal_depth, px_u, 0);
    let dd = textureLoad(decal_depth, px_d, 0);

    let pl = dec_world(m, (vec2f(px_l) + 0.5) * inv_size, dl);
    let pr = dec_world(m, (vec2f(px_r) + 0.5) * inv_size, dr);
    let pu = dec_world(m, (vec2f(px_u) + 0.5) * inv_size, du);
    let pd = dec_world(m, (vec2f(px_d) + 0.5) * inv_size, dd);

    let dx = select(world_pos - pl, pr - world_pos, abs(dr - scene_z) < abs(dl - scene_z));
    let dy = select(world_pos - pu, pd - world_pos, abs(dd - scene_z) < abs(du - scene_z));
    let raw_n = cross(dy, dx);
    let n_len = length(raw_n);
    let normal = select(vec3f(0.0, 1.0, 0.0), raw_n / max(n_len, 1e-6), n_len > 1e-6);

    let slope_fade = smoothstep(0.25, 0.72, abs(normal.y));
    let y_fade = 1.0 - smoothstep(0.25, 0.5, abs(local.y));

    // Ragged radial char silhouette + ray streaks.
    let p2 = local.xz * 2.0;
    let r = length(p2);
    let seed_u = d.seed;
    let seed_f = f32(seed_u & 1023u) * 0.137;
    let seed_off = vec2f(seed_f * 7.3, seed_f * 11.9);
    let ang = atan2(p2.y, p2.x);
    let rays = dec_noise(vec2f(ang * 4.5 + seed_f, r * 3.0 + seed_f));
    let rough = dec_noise(p2 * 4.2 + seed_off);
    let ragged_r = r + (rough * 0.26 + rays * 0.16 - 0.16);

    let soot_mask = 1.0 - smoothstep(0.16, 0.96, ragged_r);
    let core_char = 1.0 - smoothstep(0.04, 0.58, ragged_r);

    // Cooling bright-orange HDR ember cracks decaying over ember_seconds (default 3.0 s).
    let age_s = dec_elapsed_sec(d.start_lo, d.start_hi, d.v1.y);
    let ember_life = max(d.v1.z, 0.01);
    let cool = clamp(1.0 - max(age_s, 0.0) / ember_life, 0.0, 1.0);
    let ember_decay = cool * cool;

    let n_a = dec_noise(p2 * 7.5 + seed_off * 1.9);
    let n_b = dec_noise(p2 * 14.5 - seed_off * 1.1);
    let ridge = pow(max(1.0 - abs(n_a * 2.0 - 1.0), 0.0), 7.0) * (0.55 + 0.45 * n_b);
    let crack_glow = clamp(ridge * 2.4 * core_char * ember_decay, 0.0, 1.0);

    let alpha = clamp(max(soot_mask * d.v1.w, crack_glow * 0.92) * slope_fade * y_fade, 0.0, 0.94);
    if (alpha <= 0.004) {
        discard;
    }

    let char_rgb = vec3f(0.014, 0.012, 0.011);
    let ember_peak = max(d.ember_luminance, 0.0);
    let ember_rgb = vec3f(1.0, 0.2785, 0.0339) * ember_peak;
    let colour = mix(char_rgb, ember_rgb, crack_glow);
    return vec4f(min(colour, vec3f(60000.0)), alpha);
}
