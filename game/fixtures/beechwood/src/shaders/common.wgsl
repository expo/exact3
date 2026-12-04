// What every part of the wood shares: the light, the mist, the wind, the sun's
// cascades, and noise. Light is in linear scene units: a white surface square to
// the sun shows SUN_LIGHT.

const PI: f32 = 3.14159265;
// Toward the sun (`path::SUN`).
const SUN: vec3f = vec3f(0.2797, 0.2250, -0.9334);
const SUN_LIGHT: vec3f = vec3f(11.0, 7.9, 4.9);
const SKY_ZENITH: vec3f = vec3f(0.32, 0.46, 0.70);
const SKY_HORIZON: vec3f = vec3f(1.15, 0.98, 0.80);
// What the open sky gives a surface that faces it, and the warm light thrown up
// by the litter.
const SKY_LIGHT: vec3f = vec3f(0.38, 0.45, 0.58);
const BOUNCE: vec3f = vec3f(0.28, 0.17, 0.08);
// Mist lit by the sky alone, which hides what is far; the sun's share is drawn
// by the slices.
const MIST_COLOUR: vec3f = vec3f(0.3, 0.34, 0.4);
const MIST_DENSITY: f32 = 0.014;
const MIST_FALLOFF: f32 = 0.085;
const NEAR: f32 = 0.06;
const SHADOW_SIZE: f32 = 4096.0;

struct GroveItem {
    a: vec4f,
    b: vec4u,
}
@group(1) @binding(0) var<storage, read> grove_items: array<GroveItem>;
@group(1) @binding(1) var grove_compare: sampler_comparison;
@group(2) @binding(0) var grove_sun0: texture_depth_2d;
@group(2) @binding(1) var grove_sun1: texture_depth_2d;

fn seconds() -> f32 {
    let t = exact_globals.time;
    return (f32(t.x) + f32(t.z) / 256.0) / 60.0;
}

// ---- the camera, from the pass's matrix ----

fn det3(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(det3(a.yzw, b.yzw, c.yzw), -det3(a.xzw, b.xzw, c.xzw),
        det3(a.xyw, b.xyw, c.xyw), -det3(a.xyz, b.xyz, c.xyz));
}

fn eye_position() -> vec3f {
    let m = transpose(exact_globals.view_proj);
    var e = cross4(m[0], m[1], m[3]);
    e = select(e, -e, dot(m[2], e) < 0.0);
    return e.xyz / e.w;
}

// The world point that lands at normalized x, y and depth z.
fn unproject(x: f32, y: f32, z: f32) -> vec3f {
    let m = transpose(exact_globals.view_proj);
    var q = cross4(m[0] - x * m[3], m[1] - y * m[3], m[2] - z * m[3]);
    q = select(q, -q, dot(m[3], q) < 0.0);
    return q.xyz / q.w;
}

// ---- numbers ----

fn hash_u(x: u32) -> u32 {
    var h = x * 747796405u + 2891336453u;
    h = ((h >> ((h >> 28u) + 4u)) ^ h) * 277803737u;
    return (h >> 22u) ^ h;
}

fn rnd(seed: u32, k: u32) -> f32 {
    return f32(hash_u(seed ^ (k * 0x9E3779B9u + 0x7f4a7c15u)) >> 8u) / 16777216.0;
}

fn hash3(p: vec3f) -> f32 {
    var q = fract(p * 0.1031);
    q += dot(q, q.zyx + 31.32);
    return fract((q.x + q.y) * q.z);
}

fn hash2(p: vec2f) -> f32 {
    var q = fract(vec3f(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

fn noise2(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash2(i);
    let b = hash2(i + vec2f(1.0, 0.0));
    let c = hash2(i + vec2f(0.0, 1.0));
    let d = hash2(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn noise3(p: vec3f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let n000 = hash3(i);
    let n100 = hash3(i + vec3f(1.0, 0.0, 0.0));
    let n010 = hash3(i + vec3f(0.0, 1.0, 0.0));
    let n110 = hash3(i + vec3f(1.0, 1.0, 0.0));
    let n001 = hash3(i + vec3f(0.0, 0.0, 1.0));
    let n101 = hash3(i + vec3f(1.0, 0.0, 1.0));
    let n011 = hash3(i + vec3f(0.0, 1.0, 1.0));
    let n111 = hash3(i + vec3f(1.0, 1.0, 1.0));
    return mix(mix(mix(n000, n100, u.x), mix(n010, n110, u.x), u.y),
        mix(mix(n001, n101, u.x), mix(n011, n111, u.x), u.y), u.z);
}

// Octaves fade out as they shrink under the pixel (`footprint`, in the noise's
// own units), so detail never shimmers: the mean takes its place.
fn fbm2(p: vec2f, octaves: i32, footprint: f32) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var q = p;
    var scale = 1.0;
    for (var i = 0; i < octaves; i++) {
        let fade = 1.0 - smoothstep(0.25, 0.7, footprint * scale);
        sum += amp * mix(0.5, noise2(q), fade);
        q = q * 2.03 + vec2f(17.1, 9.7);
        scale *= 2.03;
        amp *= 0.5;
    }
    return sum / (1.0 - amp * 2.0 + 1e-6) * 1.0;
}

fn fbm3(p: vec3f, octaves: i32) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var q = p;
    var total = 0.0;
    for (var i = 0; i < octaves; i++) {
        sum += amp * noise3(q);
        total += amp;
        q = q * 2.07 + vec3f(5.3, 11.1, 2.9);
        amp *= 0.5;
    }
    return sum / total;
}

fn oct_decode(word: u32) -> vec3f {
    let e = vec2f(f32(word & 0xffffu), f32(word >> 16u)) / 65535.0 * 2.0 - 1.0;
    var n = vec3f(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
    let t = max(-n.z, 0.0);
    n.x += select(t, -t, n.x >= 0.0);
    n.y += select(t, -t, n.y >= 0.0);
    return normalize(n);
}

fn byte_of(word: u32, k: u32) -> f32 {
    return f32((word >> (8u * k)) & 255u) / 255.0;
}

// ---- wind ----

// How far a point that bends by `flex` moves at time `t`: a slow sway, gusts
// that roll across the wood, and a quick tremble at the tips.
// How hard a gust blows at `t`, from the tick it began (none at zero): it rises
// in half a second and dies away over the next five.
fn gust_of(began: u32, t: f32) -> f32 {
    if (began == 0u) {
        return 0.0;
    }
    let since = t - f32(began) / 60.0;
    return smoothstep(0.0, 0.5, since) * (1.0 - smoothstep(1.5, 7.0, since));
}

// Which way a gust blows, along the ground.
const GUST_WAY: vec3f = vec3f(0.915, 0.0, -0.402);

fn wind(p: vec3f, flex: f32, t: f32, phase: f32, g: f32) -> vec3f {
    let gust_wave = sin(dot(p.xz, vec2f(0.05, -0.035)) - t * 0.75 + 0.6 * sin(t * 0.21));
    let gust = 0.35 + 0.65 * smoothstep(-0.2, 1.0, gust_wave);
    let sway = vec3f(
        sin(t * 0.83 + phase + p.x * 0.07) + 0.4 * sin(t * 1.7 + phase * 2.1),
        0.0,
        0.6 * sin(t * 0.71 + phase * 1.3 + p.z * 0.05),
    );
    let tremble = vec3f(sin(t * 6.1 + phase * 7.0), sin(t * 7.3 + phase * 5.0) * 0.6, sin(t * 5.3 + phase * 3.0));
    let f2 = flex * flex;
    let shove = GUST_WAY * (0.6 + 0.4 * sin(t * 2.3 + phase * 1.7));
    return sway * (0.05 + 0.1 * gust) * f2 * (1.0 + 2.5 * g)
        + tremble * 0.012 * gust * f2 * flex * (1.0 + 5.0 * g)
        + shove * 0.3 * g * f2;
}

// ---- the sun's cascades ----

fn cascade_compare(i: u32, uv: vec2f, z: f32) -> f32 {
    if (i == 0u) {
        return textureSampleCompareLevel(grove_sun0, grove_compare, uv, z);
    }
    return textureSampleCompareLevel(grove_sun1, grove_compare, uv, z);
}

// The share of the sun that reaches `world`: read from the finest cascade that
// holds it, `taps` across a disc `soft` texels wide; `far` past both.
fn sunlit(world: vec3f, n: vec3f, taps: i32, soft: f32, far: f32) -> f32 {
    for (var i = 0u; i < 2u; i++) {
        let m = exact_globals.reads[i];
        let texel = 2.0 / (length(vec3f(m[0].x, m[1].x, m[2].x)) * SHADOW_SIZE);
        let cosine = clamp(dot(n, SUN), 0.0, 1.0);
        let lean = 1.0 + 1.5 * sqrt(1.0 - cosine * cosine);
        let clip = m * vec4f(world + n * texel * lean + SUN * texel * 1.5, 1.0);
        let uv = clip.xy * vec2f(0.5, -0.5) + 0.5;
        let margin = 3.0 / SHADOW_SIZE;
        if (all(uv >= vec2f(margin)) && all(uv <= vec2f(1.0 - margin)) && clip.z >= 0.0 && clip.z <= 1.0) {
            if (taps <= 1) {
                return cascade_compare(i, uv, clip.z);
            }
            var sum = 0.0;
            let r = soft / SHADOW_SIZE;
            for (var k = 0; k < taps; k++) {
                let a = f32(k) * 2.39996 + 0.5;
                let d = sqrt((f32(k) + 0.5) / f32(taps)) * r;
                sum += cascade_compare(i, uv + vec2f(cos(a), sin(a)) * d, clip.z);
            }
            return sum / f32(taps);
        }
    }
    return far;
}

// ---- light ----

fn hg(c: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (4.0 * PI * pow(max(1.0 + g2 - 2.0 * g * c, 1e-4), 1.5));
}

// The sky seen along `d`: blue above, gold at the horizon, and the sun's glow.
fn sky(d: vec3f) -> vec3f {
    let up = clamp(d.y, -0.2, 1.0);
    var c = mix(SKY_HORIZON, SKY_ZENITH, pow(max(up, 0.0), 0.55));
    let c_sun = max(dot(d, SUN), 0.0);
    c += vec3f(1.0, 0.72, 0.42) * (pow(c_sun, 6.0) * 1.6 + pow(c_sun, 64.0) * 5.0);
    c += vec3f(1.0, 0.86, 0.66) * smoothstep(0.99955, 0.99975, c_sun) * 220.0;
    return c;
}

// The sky and the litter's light on a surface facing `n`, open to the sky by `open`.
fn ambient(n: vec3f, open: f32) -> vec3f {
    let up = 0.5 + 0.5 * n.y;
    let toward_sun = 0.5 + 0.5 * dot(n, normalize(vec3f(SUN.x, 0.0, SUN.z)));
    let skylit = SKY_LIGHT * (0.45 + 0.55 * up) * (0.85 + 0.3 * toward_sun);
    return skylit * open + BOUNCE * (1.0 - up) * (0.5 + 0.5 * open);
}

// How much of a surface at `world` still shows through the sky-lit mist.
fn mist_through(world: vec3f, eye: vec3f) -> f32 {
    let far = distance(world, eye);
    let k = clamp(MIST_FALLOFF * (world.y - eye.y), -60.0, 60.0);
    var spread = 1.0;
    if (abs(k) > 1e-4) {
        spread = (1.0 - exp(-k)) / k;
    }
    let optical = MIST_DENSITY * exp(-MIST_FALLOFF * eye.y) * far * spread;
    return exp(-optical);
}

fn misted(c: vec3f, world: vec3f, eye: vec3f) -> vec3f {
    let t = mist_through(world, eye);
    return c * t + MIST_COLOUR * (1.0 - t);
}

// A glossy lobe's peak, for leaves and wet litter.
fn glint(n: vec3f, v: vec3f, rough: f32) -> f32 {
    let h = normalize(v + SUN);
    let nh = max(dot(n, h), 0.0);
    let a2 = rough * rough * rough * rough;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    let fresnel = 0.04 + 0.96 * pow(1.0 - max(dot(v, h), 0.0), 5.0);
    return a2 / (PI * d * d) * fresnel * 0.25;
}

// How many of a pixel's four samples a fragment covers, spread by a number of
// its own so layers of leaves do not cover the same samples.
fn coverage_mask(cover: f32, pixel: vec2f, seed: u32) -> u32 {
    let dither = hash2(pixel + vec2f(f32(seed & 1023u) * 0.37, f32((seed >> 10u) & 1023u) * 0.71));
    let n = u32(clamp(floor(cover * 4.0 + dither), 0.0, 4.0));
    let bits = (1u << n) - 1u;
    let r = seed & 3u;
    return ((bits << r) | (bits >> (4u - r))) & 15u;
}

// Only so other producers' records can be drawn by a counted batch's fallback.
@vertex
fn dummy_vertex(@location(0) x: f32) -> @builtin(position) vec4f {
    return vec4f(0.0, 0.0, 0.0, 1.0);
}

@fragment
fn dummy_fragment() -> @location(0) vec4f {
    return vec4f(0.0);
}
