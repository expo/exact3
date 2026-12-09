//! The core's shader text. Every producer's shader is this text followed by its own.

/// Group 0, and the functions a producer's vertex stage draws with.
#[cfg(not(exact_baked_shaders))]
const PRELUDE: [&str; 4] = [
    r#"struct ExactGlobals {
    // The pass's camera: world to clip space.
    view_proj: mat4x4f,
    // The size of the pass's target, in pixels.
    viewport: vec2f,
    phase: f32,
    instance_base: u32,
    // The matrix each texture the pass reads was drawn through, in the order the
    // pass names them.
    reads: array<mat4x4f, "#,
    r#">,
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

const exact_min_square = "#,
    r#"u;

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
    if (abs(squared - 1.0) <= bitcast<f32>("#,
    exact_game_math::shader_text!(
        r#"u)) {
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
"#,
        exact_game_math::mix::pose::TEXT
    ),
];

/// A shader the renderer assembles: a producer's name, and the whole text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shader {
    pub name: &'static str,
    pub text: String,
}

#[cfg(not(exact_baked_shaders))]
impl Shader {
    #[doc(hidden)]
    pub fn assemble(name: &'static str, text: &str) -> Shader {
        let mut source = String::from(PRELUDE[0]);
        source.push_str(&exact_game_core::data::decimal(crate::MAX_READS as u64));
        source.push_str(PRELUDE[1]);
        let min = exact_game_math::Quat::MIN_UNIT_SQUARED.to_bits();
        source.push_str(&exact_game_core::data::decimal(u64::from(min)));
        source.push_str(PRELUDE[2]);
        let band = exact_game_math::Quat::UNIT_BAND.to_bits();
        source.push_str(&exact_game_core::data::decimal(u64::from(band)));
        source.push_str(PRELUDE[3]);
        source.push('\n');
        source.push_str(text);
        Shader { name, text: source }
    }

    /// Assembles a shader with the optional `exact_globals.time` field spliced
    /// into `ExactGlobals`, matching `Registrar::displayed_tick`.
    #[doc(hidden)]
    pub fn assemble_with_time(name: &'static str, text: &str) -> Shader {
        let mut shader = Self::assemble(name, text);
        crate::time::splice_time(&mut shader.text);
        shader
    }

    /// The line of a producer's own text that a line of the whole text is, from
    /// one; zero for a line of the core's. A diagnostic names the producer's line.
    pub fn line(&self, whole: usize) -> usize {
        let newlines = PRELUDE
            .iter()
            .flat_map(|part| part.bytes())
            .filter(|b| *b == b'\n')
            .count();
        whole.saturating_sub(newlines + 1)
    }
}
