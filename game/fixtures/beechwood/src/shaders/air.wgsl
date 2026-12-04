// The air: the sky behind everything; the mist, drawn as slices across the view,
// each lit by the sun only where the cascades say the sun reaches, so the light
// through the gaps in the crowns hangs in the air as shafts; and dust that
// glitters only in the shafts.

const MIST_SLICES: f32 = 128.0;
const MIST_FROM: f32 = 0.35;
const MIST_TO: f32 = 170.0;
// The sun's share of the mist, as a multiple of what hides the far wood.
const MIST_SUNLIT: f32 = 1.4;

struct SkyOut {
    @builtin(position) position: vec4f,
    @location(0) ndc: vec2f,
}

@vertex
fn sky_vertex(@builtin(vertex_index) vid: u32) -> SkyOut {
    let corner = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0))[vid % 3u];
    var out: SkyOut;
    out.position = vec4f(corner, 1e-7, 1.0);
    out.ndc = corner;
    return out;
}

@fragment
fn sky_fragment(in: SkyOut) -> @location(0) vec4f {
    let eye = eye_position();
    let d = normalize(unproject(in.ndc.x, in.ndc.y, 0.5) - eye);
    return vec4f(sky(d), 1.0);
}

struct MistOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) @interpolate(flat) eye: vec3f,
}

@vertex
fn mist_vertex(@builtin(vertex_index) vid: u32) -> MistOut {
    let i = vid / 6u;
    let corner = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u)[vid % 6u];
    let ndc = vec2f(select(-1.0, 1.0, corner == 1u || corner == 2u), select(-1.0, 1.0, corner >= 2u));
    let eye = eye_position();
    let ahead = normalize(unproject(0.0, 0.0, 0.5) - eye);
    let f = (f32(i) + 0.5) / MIST_SLICES;
    let distance_ahead = MIST_FROM * pow(MIST_TO / MIST_FROM, f);
    let clip = exact_clip(eye + ahead * distance_ahead);
    let z = clip.z / clip.w;
    var out: MistOut;
    out.position = vec4f(ndc, z, 1.0);
    out.world = unproject(ndc.x, ndc.y, z);
    out.eye = eye;
    return out;
}

// The mist's density at a point: thick on the ground, thinning with height, in
// slow drifting banks.
fn mist_density(p: vec3f, t: f32) -> f32 {
    let drift = vec3f(t * 0.22, t * 0.02, -t * 0.1);
    let banks = noise3(p * 0.06 + drift * 0.06) * 0.65 + noise3(p * 0.19 - drift * 0.15) * 0.35;
    let thin = exp(-MIST_FALLOFF * max(p.y, -2.0));
    return MIST_DENSITY * thin * (0.1 + 2.6 * banks * banks * banks);
}

@fragment
fn mist_fragment(in: MistOut) -> @location(0) vec4f {
    let to = in.world - in.eye;
    let reach = length(to);
    let dir = to / reach;
    let ratio = pow(MIST_TO / MIST_FROM, 1.0 / MIST_SLICES);
    let span = reach * (ratio - 1.0);
    let t = seconds();
    // Two samples in the slice's span, stratified, from a gradient noise that
    // moves each frame: what one leaves, the next and the neighbours fill in.
    let frame = floor(t * 60.0);
    let px = in.position.xy + vec2f(5.588238, 3.13) * (frame % 64.0);
    let jitter = fract(52.9829189 * fract(dot(px, vec2f(0.06711056, 0.00583715))));
    let c = dot(dir, SUN);
    let phase = 0.7 * hg(c, 0.8) + 0.3 * hg(c, 0.25);
    var gathered = 0.0;
    for (var k = 0; k < 2; k++) {
        let f = fract(jitter + f32(k) * 0.5) - 0.5;
        let p = in.eye + dir * (reach + f * span);
        gathered += mist_density(p, t) * sunlit(p, vec3f(0.0), 1, 0.0, 0.22) * mist_through(p, in.eye);
    }
    let light = PI * SUN_LIGHT * vec3f(1.0, 0.93, 0.82) * phase * MIST_SUNLIT;
    return vec4f(light * gathered * 0.5 * span, 1.0);
}

// ---- dust ----

struct DustOut {
    @builtin(position) position: vec4f,
    @location(0) offset: vec2f,
    @location(1) @interpolate(flat) world: vec3f,
    @location(2) @interpolate(flat) look: vec4f,
}

@vertex
fn dust_vertex(@builtin(vertex_index) vid: u32) -> DustOut {
    let i = vid / 6u;
    let seed = hash_u(i * 2654435761u + 7u);
    let t = seconds();
    let corner = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u)[vid % 6u];
    let offset = vec2f(select(-1.0, 1.0, corner == 1u || corner == 2u), select(-1.0, 1.0, corner >= 2u));
    // A box along the walk; each mote drifts on its own slow loops and the air
    // carries them all.
    let box_lo = vec3f(-7.5, 0.05, -24.0);
    let box_size = vec3f(15.0, 6.5, 32.0);
    var u = vec3f(rnd(seed, 1u), rnd(seed, 2u), rnd(seed, 3u));
    u += vec3f(t * 0.006, t * 0.0035, -t * 0.002) * (0.5 + rnd(seed, 4u));
    u = fract(u);
    var p = box_lo + u * box_size;
    p.x += lane_x(p.z);
    let w = vec3f(rnd(seed, 5u), rnd(seed, 6u), rnd(seed, 7u)) * 6.2831;
    p += vec3f(sin(t * 0.31 + w.x), 0.6 * sin(t * 0.23 + w.y), sin(t * 0.27 + w.z)) * 0.22;
    let clip = exact_clip(p);
    var out: DustOut;
    out.position = vec4f(0.0, 0.0, -1.0, 1.0);
    if (clip.w <= 0.05) {
        return out;
    }
    let eye = eye_position();
    let dist = distance(p, eye);
    let m = exact_globals.view_proj;
    let pixels_per_unit = 0.5 * exact_globals.viewport.y * length(vec3f(m[0].y, m[1].y, m[2].y)) / clip.w;
    let size = mix(0.0012, 0.0035, rnd(seed, 8u));
    let scale = exact_globals.viewport.y / 1080.0;
    let blur = 26.0 * abs(1.0 / dist - 1.0 / 5.5) * scale;
    let radius = max(size * pixels_per_unit, 0.8 * scale) + blur;
    // A flake turning in the light flashes now and then.
    let flash = 0.35 + 0.65 * pow(0.5 + 0.5 * sin(t * mix(2.0, 6.0, rnd(seed, 9u)) + w.x * 3.0), 6.0);
    let energy = (size * pixels_per_unit + 0.6 * scale) * (size * pixels_per_unit + 0.6 * scale) / (radius * radius);
    out.position = clip + vec4f(offset * radius * 2.0 / exact_globals.viewport * clip.w, 0.0, 0.0);
    out.offset = offset;
    out.world = p;
    out.look = vec4f(flash * energy, blur / max(radius, 1e-3), dist, 0.0);
    return out;
}

@fragment
fn dust_fragment(in: DustOut) -> @location(0) vec4f {
    let r2 = dot(in.offset, in.offset);
    if (r2 > 1.0) {
        discard;
    }
    let s = sunlit(in.world, vec3f(0.0), 1, 0.0, 0.0);
    if (s < 0.01) {
        discard;
    }
    let eye = eye_position();
    let dir = normalize(in.world - eye);
    let phase = hg(dot(dir, SUN), 0.55) * 4.0 * PI;
    // Sharp motes are soft points; blurred ones are discs with a brighter rim.
    let soft_point = exp(-r2 * 3.5);
    let disc = smoothstep(1.0, 0.85, sqrt(r2)) * (0.65 + 0.35 * smoothstep(0.5, 0.95, sqrt(r2)));
    let shape = mix(soft_point, disc, in.look.y);
    let light = SUN_LIGHT * vec3f(1.0, 0.9, 0.75) * s * phase * in.look.x * shape * 0.9;
    return vec4f(light * mist_through(in.world, eye), 1.0);
}
