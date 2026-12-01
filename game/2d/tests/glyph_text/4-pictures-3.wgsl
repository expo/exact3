struct ExactGlobals {
    // The pass's camera: world to clip space.
    view_proj: mat4x4f,
    // The size of the pass's target, in pixels.
    viewport: vec2f,
    phase: f32,
    instance_base: u32,
    // The matrix each texture the pass reads was drawn through, in the order the
    // pass names them.
    reads: array<mat4x4f, 4>,
}
struct ExactRecord {
    pose: u32,
    payload: u32,
    word0: u32,
    word1: u32,
    clip: u32,
}
struct ExactPose {
    translation: vec3f,
    rotation: vec4f,
    scale: vec3f,
}
@group(0) @binding(0) var<uniform> exact_globals: ExactGlobals;
@group(0) @binding(1) var<storage, read> exact_pose_before: array<f32>;
@group(0) @binding(2) var<storage, read> exact_pose_now: array<f32>;
@group(0) @binding(3) var<storage, read> exact_records: array<ExactRecord>;
@group(0) @binding(4) var<storage, read> exact_order: array<u32>;

// The record an instance draws: instances are in draw order.
fn exact_record(instance: u32) -> ExactRecord {
    return exact_records[exact_order[instance]];
}

const exact_min_square = 8388608u;

// A component's square in units of the least subnormal, capped at the first
// normal. Split the significand in halves to round its 48-bit square once.
fn exact_square_units(bits: u32) -> u32 {
    let e = (bits >> 23u) & 255u;
    if (e >= 64u) { return exact_min_square; }
    if (e < 52u) { return 0u; }
    let a = ((bits >> 12u) & 2047u) + 2048u;
    let b = bits & 4095u;
    let cross_term = 2u * a * b;
    let low = b*b + ((cross_term & 4095u) << 12u);
    let high = a*a + (cross_term >> 12u) + (low >> 24u);
    let shift = 127u - 2u*e;
    let whole = high >> shift;
    let half = 1u << (shift - 1u);
    let rest = high & (2u*half - 1u);
    return whole + u32(rest > half || (rest == half && ((low & 0xffffffu) | (whole & 1u)) != 0u));
}

fn exact_unit(q: vec4f) -> vec4f {
    let squared = dot(q, q);
    if (abs(squared - 1.0) <= bitcast<f32>(925353388u)) {
        return q;
    }
    var direction = q;
    if (squared < 0x1p-96f) {
        direction = q * 0x1p63f;
    }
    if (squared < 4.0 * bitcast<f32>(exact_min_square)) {
        let b = bitcast<vec4u>(q);
        let units = exact_square_units(b.x) + exact_square_units(b.y)
                  + exact_square_units(b.z) + exact_square_units(b.w);
        if (units < exact_min_square) { return vec4f(0.0, 0.0, 0.0, 1.0); }
    }
    if (bitcast<u32>(squared) < 0x7f800000u) {
        return normalize(direction);
    }
    return vec4f(0.0, 0.0, 0.0, 1.0);
}

// A slot's pose at the frame's phase between the last two ticks: translation and
// scale by the number mix, rotation along the shorter arc.
fn exact_pose(slot: u32) -> ExactPose {
    var index = slot;
    if (slot >= 0x80000000u) {
        index = exact_globals.instance_base + (slot & 0x7fffffffu);
    }
    let i = index * 10u;
    let phase = exact_globals.phase;
    let t0 = vec3f(exact_pose_before[i], exact_pose_before[i + 1u], exact_pose_before[i + 2u]);
    let t1 = vec3f(exact_pose_now[i], exact_pose_now[i + 1u], exact_pose_now[i + 2u]);
    let r0 = exact_unit(vec4f(exact_pose_before[i + 3u], exact_pose_before[i + 4u],
        exact_pose_before[i + 5u], exact_pose_before[i + 6u]));
    var r1 = exact_unit(vec4f(exact_pose_now[i + 3u], exact_pose_now[i + 4u],
        exact_pose_now[i + 5u], exact_pose_now[i + 6u]));
    if (dot(r0, r1) < 0.0) {
        r1 = -r1;
    }
    let s0 = vec3f(exact_pose_before[i + 7u], exact_pose_before[i + 8u], exact_pose_before[i + 9u]);
    let s1 = vec3f(exact_pose_now[i + 7u], exact_pose_now[i + 8u], exact_pose_now[i + 9u]);
    var pose: ExactPose;
    pose.translation = exact_pose_mixes(t0, t1, phase);
    pose.rotation = normalize(r0 + (r1 - r0) * phase);
    pose.scale = exact_pose_mixes(s0, s1, phase);
    return pose;
}

fn exact_pose_mixes(a: vec3f, b: vec3f, t: f32) -> vec3f {
    return vec3f(exact_pose_mix(a.x, b.x, t), exact_pose_mix(a.y, b.y, t), exact_pose_mix(a.z, b.z, t));
}

// A point of a pose's space, in the world.
fn exact_world(pose: ExactPose, local: vec3f) -> vec3f {
    let v = local * pose.scale;
    let u = pose.rotation.xyz;
    return v + 2.0 * cross(u, cross(u, v) + pose.rotation.w * v) + pose.translation;
}

// A point of the world, in clip space. Depth is reversed: 1 nearest.
fn exact_clip(world: vec3f) -> vec4f {
    return exact_globals.view_proj * vec4f(world, 1.0);
}
fn exact_pose_mix (a : f32, b : f32, t : f32) -> f32
{
    let low = (a <= - 1.0e38f) | (b <= - 1.0e38f); let far = low |
    (a >= 1.0e38f) | (b >= 1.0e38f); let s = select(1.0f, 0.5f, far);
    let mixed = (a * s + (b * s - a * s) * t) * select(1.0f, 2.0f, far);
    return select(select(mixed, b, t == 1.0f), a, t == 0.0f);
}

struct Payload2d {
    a: vec4f,
    b: vec4f,
    c: vec2f,
    aux: u32,
    extra: u32,
}
@group(1) @binding(0) var<storage, read> payloads_2d: array<Payload2d>;
@group(1) @binding(1) var sprite_atlas: texture_2d<f32>;
@group(1) @binding(2) var sprite_sampler: sampler;
@group(1) @binding(4) var text_atlas: texture_2d<f32>;


@group(1) @binding(10) var glyph_kept_1: texture_2d_array<f32>;
@group(1) @binding(11) var glyph_kept_2: texture_2d_array<f32>;
@group(1) @binding(12) var glyph_kept_3: texture_2d_array<f32>;
@group(1) @binding(13) var glyph_kept_4: texture_2d_array<f32>;
struct VertexOut {
    @builtin(position) position: vec4f,
    @location(0) uv_or_local: vec2f,
    @location(1) colour: vec4f,
    @location(2) @interpolate(flat) payload_index: u32,
    @location(3) @interpolate(flat) meta_word: u32,
    @location(4) @interpolate(flat) glyph_kept: u32,
}

fn depth_2d(p: vec4f, word: u32) -> vec4f {
    let z = p.z * (1.0 + f32(clamp(bitcast<i32>(word) >> 16u, -127, 127)) * 0x1p-22f);
    return vec4f(p.xy, select(z, min(z, p.w), p.z <= p.w), p.w);
}

@vertex
fn sprite_vertex(@location(0) corner: vec2f, @builtin(instance_index) instance: u32) -> VertexOut {
    let record = exact_record(instance);
    let p = payloads_2d[record.payload];
    let pose = exact_pose(record.pose);
    let kind = record.word1 & 0xfu;
    var out: VertexOut;
    if (kind <= 1u || kind >= 11u || kind == 9u || kind == 10u) {
        let local = (vec2f(corner.x + 0.5, corner.y + 0.5) - p.a.zw) * p.a.xy + p.c;
        out.position = exact_clip(exact_world(pose, vec3f(local, 0.0)));
        out.uv_or_local = mix(p.b.xy, p.b.zw, vec2f(corner.x + 0.5, 0.5 - corner.y));
    } 
    let left = round(p.b.x * 475.0) - (475.0 + 1.0);
    if (kind == 9u && left >= 0.0) {
        let i = min(u32(left) / 8192u, 3u);
        var sizes = array<vec2f, 4>(vec2f(999.0, 1000.0), vec2f(1000.0, 999.0), vec2f(8192.0, 1.0), vec2f(1.0, 8192.0), );
        let kept = round(out.uv_or_local * vec2f(475.0, 7.0)) - vec2f(475.0 + 1.0 + f32(i * 8192u), 0.0);
        out.glyph_kept = i + 1u;
        out.uv_or_local = kept / sizes[i];
    }
    out.position = depth_2d(out.position, record.word1);
    out.colour = unpack4x8unorm(record.word0);
    out.payload_index = record.payload;
    out.meta_word = record.word1;
    if ((kind == 0u || kind == 11u || kind == 12u || kind == 13u) && p.b.x == p.b.z) {
        out.colour = vec4f(1.0, 0.0, 1.0, out.colour.a);
        out.meta_word = (record.word1 & ~15u) | 13u;
        if (p.b.w == 0.0) { out.position = vec4f(2.0, 2.0, 2.0, 1.0); }
    }
    return out;
}


@fragment
fn sprite_fragment(in: VertexOut) -> @location(0) vec4f {
    let kind = in.meta_word & 0xfu;
    let blend = (in.meta_word >> 4u) & 0x3u;
    
    if (kind == 13u) { return in.colour; }
    if (kind == 0u) {
        let s = textureSampleLevel(sprite_atlas, sprite_sampler, in.uv_or_local, 0.0) * in.colour;
        return select(s, vec4f(s.rgb, 1.0), blend == 0u);
    }
    if (kind == 9u) {
        var s = textureSampleLevel(text_atlas, sprite_sampler, in.uv_or_local, 0.0);
        if (in.glyph_kept == 1u) { s = textureSampleLevel(glyph_kept_1, sprite_sampler, in.uv_or_local, 0, 0.0); }
        if (in.glyph_kept == 2u) { s = textureSampleLevel(glyph_kept_2, sprite_sampler, in.uv_or_local, 0, 0.0); }
        if (in.glyph_kept == 3u) { s = textureSampleLevel(glyph_kept_3, sprite_sampler, in.uv_or_local, 0, 0.0); }
        if (in.glyph_kept == 4u) { s = textureSampleLevel(glyph_kept_4, sprite_sampler, in.uv_or_local, 0, 0.0); }
        s = s * in.colour;
        return select(s, vec4f(s.rgb, 1.0), blend == 0u);
    }
    if (kind == 10u) { discard; }


return vec4f(0.0);
}
