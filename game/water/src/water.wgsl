// Stylized physical ocean water shader (LLP 1208.006):
// 4-wave Gerstner displacement band-limited to each vertex's spacing, per-pixel
// Gerstner + detail-spectrum normals band-limited to each pixel's footprint (the
// slope variance a pixel cannot resolve widens the sun lobe instead of aliasing),
// manual bilinear screen-space refraction with foreground depth guard,
// Beer-Lambert depth absorption, dual-layer Voronoi caustics, animated
// shoreline/crest foam, Schlick Fresnel reflections, backlit crest glow,
// and GGX sun glitter in linear HDR cd/m^2.

const WATER_PI: f32 = 3.14159265;
const WATER_TAU: f32 = 6.2831855;
const WATER_MAX_RADIANCE: f32 = 60000.0;

struct WaterPayload {
    v: array<vec4f, 14>,
}

@group(1) @binding(0) var<storage, read> water_payloads: array<WaterPayload>;
@group(2) @binding(0) var water_opaque_color: texture_2d<f32>;
@group(2) @binding(1) var water_opaque_depth: texture_depth_2d;

struct WaterOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) rest_xz: vec2f,
    @location(2) local_xz: vec2f,
    @location(3) foam_crest: f32,
    @location(4) crest_height: f32,
    @location(5) @interpolate(flat) payload: u32,
}

// How much of a wave of `wavelength` a sampling interval of `spacing` carries:
// all of it below a quarter wavelength, none from half a wavelength (Nyquist).
fn water_band(spacing: f32, wavelength: f32) -> f32 {
    return 1.0 - smoothstep(0.25, 0.5, spacing / max(wavelength, 1e-3));
}

fn water_time_s(tick_hz: f32) -> f32 {
    let k = exact_globals.time;
    let ticks = f32(k.x) + f32(k.y) * 4294967296.0 + f32(k.z) / 256.0;
    return ticks / max(tick_hz, 1.0);
}

@vertex
fn water_vertex(@location(0) grid: vec3f, @builtin(instance_index) instance: u32) -> WaterOut {
    let local_xz = grid.xy;
    let spacing = grid.z;
    let record = exact_record(instance);
    let pose = exact_pose(record.pose);
    let p = water_payloads[record.payload].v;

    let rest_world = exact_world(pose, vec3f(local_xz.x, 0.0, local_xz.y));
    let x0 = rest_world.x;
    let z0 = rest_world.z;

    let base_height = p[0].x;
    let sea_state = clamp(p[0].y, 0.0, 2.5);
    let tick_hz = max(p[0].z, 1.0);
    let time_s = water_time_s(tick_hz);

    // Keep exact Gerstner displacement within 110 m and gently damp far horizon mesh vertices.
    let radial_dist = length(local_xz);
    let wave_atten = 1.0 - 0.72 * smoothstep(110.0, 290.0, radial_dist);

    var dx = 0.0;
    var dy = 0.0;
    var dz = 0.0;
    var jxx = 1.0;
    var jxz = 0.0;
    var jzz = 1.0;
    var d_yx = 0.0;
    var d_yz = 0.0;

    for (var i = 0u; i < 4u; i++) {
        let w = p[8u + i];
        let steepness = max(p[12u][i], 0.0);
        let speed = p[13u][i];

        let amp = max(w.z, 0.0) * sea_state * wave_atten * water_band(spacing, w.w);
        let k = WATER_TAU / max(w.w, 0.05);
        let h = min(steepness / k, amp);
        let omega = k * speed;
        let theta = k * (w.x * x0 + w.y * z0) - omega * time_s;
        let s = sin(theta);
        let c = cos(theta);

        dx += h * w.x * c;
        dz += h * w.y * c;
        dy += amp * s;

        let kh_s = k * h * s;
        jxx -= kh_s * w.x * w.x;
        jzz -= kh_s * w.y * w.y;
        jxz -= kh_s * w.x * w.y;

        let ka_c = k * amp * c;
        d_yx += ka_c * w.x;
        d_yz += ka_c * w.y;
    }

    let jacobian = jxx * jzz - jxz * jxz;
    let world = vec3f(x0 + dx, base_height + dy, z0 + dz);

    var out: WaterOut;
    out.position = exact_clip(world);
    out.world = world;
    out.rest_xz = vec2f(x0, z0);
    out.local_xz = local_xz;
    out.foam_crest = clamp((0.62 - jacobian) * 2.4, 0.0, 1.0) * smoothstep(0.05, 0.35, dy);
    out.crest_height = max(dy, 0.0);
    out.payload = record.payload;
    return out;
}

fn water_det3(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn water_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        water_det3(a.yzw, b.yzw, c.yzw),
        -water_det3(a.xzw, b.xzw, c.xzw),
        water_det3(a.xyw, b.xyw, c.xyw),
        -water_det3(a.xyz, b.xyz, c.xyz),
    );
}

fn water_eye() -> vec4f {
    let m = transpose(exact_globals.view_proj);
    let e = water_cross4(m[0], m[1], m[3]);
    return select(e, -e, dot(m[2], e) < 0.0);
}

fn water_world_from_depth(m: mat4x4f, uv: vec2f, z: f32) -> vec3f {
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let p = water_cross4(m[0] - ndc.x * m[3], m[1] - ndc.y * m[3], m[2] - z * m[3]);
    let q = select(p, -p, dot(m[3], p) < 0.0);
    return q.xyz / max(abs(q.w), 1e-6) * select(1.0, -1.0, q.w < 0.0);
}

fn water_origin(e: vec4f, world: vec3f) -> vec3f {
    if (e.w > 0.0) {
        return e.xyz / e.w;
    }
    let clip = exact_globals.view_proj * vec4f(world, 1.0);
    let m = transpose(exact_globals.view_proj);
    let uv = vec2f(clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5);
    return water_world_from_depth(m, uv, 0.5);
}

// 4-tap manual bilinear textureLoad on opaque_color (safe alongside Depth32Float without Filter::Linear).
fn water_sample_color(uv: vec2f, size: vec2f) -> vec3f {
    let limit = vec2i(size) - vec2i(1);
    let coord = clamp(uv, vec2f(0.0), vec2f(1.0)) * size - vec2f(0.5);
    let base = vec2i(floor(coord));
    let f = clamp(coord - vec2f(base), vec2f(0.0), vec2f(1.0));
    let p00 = clamp(base, vec2i(0), limit);
    let p10 = clamp(base + vec2i(1, 0), vec2i(0), limit);
    let p01 = clamp(base + vec2i(0, 1), vec2i(0), limit);
    let p11 = clamp(base + vec2i(1, 1), vec2i(0), limit);
    let c00 = textureLoad(water_opaque_color, p00, 0).rgb;
    let c10 = textureLoad(water_opaque_color, p10, 0).rgb;
    let c01 = textureLoad(water_opaque_color, p01, 0).rgb;
    let c11 = textureLoad(water_opaque_color, p11, 0).rgb;
    return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
}

fn water_hash2(cell: vec2i) -> vec2f {
    let u = bitcast<vec2u>(cell);
    var x = u.x * 1664525u + u.y * 1013904223u + 0x9e3779b9u;
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    var y = u.y * 2246822519u + u.x * 3266489917u + 0x85ebca6bu;
    y ^= y >> 16u;
    y *= 0xc2b2ae35u;
    y ^= y >> 15u;
    return vec2f(f32(x & 0x00ffffffu), f32(y & 0x00ffffffu)) / 16777216.0;
}

fn water_voronoi(p: vec2f) -> f32 {
    let cell = vec2i(floor(p));
    let frac = fract(p);
    var min_d2 = 8.0;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let off = vec2i(i, j);
            let jitter = water_hash2(cell + off);
            let diff = vec2f(f32(i), f32(j)) + jitter - frac;
            min_d2 = min(min_d2, dot(diff, diff));
        }
    }
    return sqrt(min_d2);
}

fn water_caustics(proj_xz: vec2f, t: f32) -> f32 {
    let c1 = water_voronoi(proj_xz * 0.72 + vec2f(t * 0.23, t * 0.17));
    let c2 = water_voronoi(proj_xz * 0.96 - vec2f(t * 0.19, -t * 0.26));
    let web = min(c1, c2) * 0.65 + (c1 + c2) * 0.25;
    return pow(clamp(web * 1.45, 0.0, 1.0), 3.4);
}

fn water_foam_noise(xz: vec2f, t: f32) -> f32 {
    let v1 = water_voronoi(xz * 1.85 + vec2f(t * 0.28, -t * 0.16));
    let v2 = water_voronoi(xz * 3.70 - vec2f(t * 0.21, t * 0.34));
    return clamp((v1 * 0.65 + v2 * 0.35) * 1.25, 0.0, 1.0);
}

struct WaterNormal {
    n: vec3f,
    // Slope variance the pixel averages away: the waves its footprint left out.
    variance: f32,
}

const WATER_DETAIL: u32 = 16u;

// The surface normal at rest position `xz`: the four Gerstner waves (their full
// Jacobian, as the vertex stage displaces them) and a detail spectrum of sixteen
// waves that only bend the normal. The detail waves spread up to ±75° about the
// first wave's direction, shorten by an irrational ratio from 6.5 m to 0.23 m and
// move by deep-water dispersion, so no two share a period and they never line up
// into a lattice. Each wave fades by the pixel's footprint; what it loses is
// returned as variance.
fn water_surface_normal(p: array<vec4f, 14>, xz: vec2f, footprint: f32, sea_state: f32, wave_atten: f32, t: f32) -> WaterNormal {
    var jxx = 1.0;
    var jxz = 0.0;
    var jzz = 1.0;
    var d_yx = 0.0;
    var d_yz = 0.0;
    var variance = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let w = p[8u + i];
        let steepness = max(p[12u][i], 0.0);
        let speed = p[13u][i];
        let band = water_band(footprint, w.w);
        let amp_full = max(w.z, 0.0) * sea_state * wave_atten;
        let amp = amp_full * band;
        let k = WATER_TAU / max(w.w, 0.05);
        let h = min(steepness / k, amp);
        let theta = k * (w.x * xz.x + w.y * xz.y) - k * speed * t;
        let s = sin(theta);
        let c = cos(theta);
        let kh_s = k * h * s;
        jxx -= kh_s * w.x * w.x;
        jzz -= kh_s * w.y * w.y;
        jxz -= kh_s * w.x * w.y;
        d_yx += k * amp * c * w.x;
        d_yz += k * amp * c * w.y;
        let lost = k * amp_full * (1.0 - band);
        variance += 0.5 * lost * lost;
    }
    let tx = vec3f(jxx, d_yx, jxz);
    let tz = vec3f(jxz, d_yz, jzz);
    let g = normalize(cross(tz, tx));
    var slope = vec2f(-g.x, -g.z) / max(g.y, 0.05);

    let wind = normalize(p[8u].xy + vec2f(1e-4, 0.0));
    let across = vec2f(-wind.y, wind.x);
    let steep = 0.075 * clamp(sea_state, 0.25, 2.0);
    var wavelength = 6.5;
    for (var j = 0u; j < WATER_DETAIL; j++) {
        let fj = f32(j);
        // Golden-angle spread folded into ±75°, phase from the same sequence.
        let spread = (fract(fj * 0.618034 + 0.31) * 2.0 - 1.0) * 1.31;
        let dir = wind * cos(spread) + across * sin(spread);
        let k = WATER_TAU / wavelength;
        let omega = sqrt(9.81 * k);
        let phase = fract(fj * 0.754878 + 0.17) * WATER_TAU;
        let band = water_band(footprint, wavelength);
        let theta = k * dot(dir, xz) - omega * t + phase;
        slope += dir * (steep * band * cos(theta));
        let lost = steep * (1.0 - band);
        variance += 0.5 * lost * lost;
        wavelength *= 0.8;
    }
    var out: WaterNormal;
    out.n = normalize(vec3f(-slope.x, 1.0, -slope.y));
    out.variance = variance;
    return out;
}

@fragment
fn water_fragment(in: WaterOut) -> @location(0) vec4f {
    let p = water_payloads[in.payload].v;
    let sea_state = clamp(p[0].y, 0.0, 2.5);
    let tick_hz = max(p[0].z, 1.0);
    let absorb = max(p[0].w, 0.05);
    let shallow_col = p[1].rgb;
    let foam_depth = max(p[1].w, 0.0);
    let deep_col = p[2].rgb;
    let caustics_strength = max(p[2].w, 0.0);
    let foam_col = p[3].rgb;
    let sun_dir = normalize(p[4].xyz);
    let sun_col = p[5].rgb;
    let sky_zenith = p[6].rgb;
    let sky_horizon = p[7].rgb;

    let t = water_time_s(tick_hz);
    let e = water_eye();
    let eye_pos = water_origin(e, in.world);
    let to_eye = eye_pos - in.world;
    let cam_dist = length(to_eye);
    let v = to_eye / max(cam_dist, 1e-4);

    // The pixel's footprint on the rest plane: its longer axis, so a grazing
    // pixel never keeps a wave it smears along the view.
    let footprint = max(length(dpdx(in.rest_xz)), length(dpdy(in.rest_xz)));
    let wave_atten = 1.0 - 0.72 * smoothstep(110.0, 290.0, length(in.local_xz));
    let surface = water_surface_normal(p, in.rest_xz, footprint, sea_state, wave_atten, t);
    let n = surface.n;

    let size = max(exact_globals.viewport, vec2f(1.0));
    let limit = vec2i(size) - vec2i(1);
    let uv = in.position.xy / size;
    let px = clamp(vec2i(in.position.xy), vec2i(0), limit);
    let raw_bed_depth = textureLoad(water_opaque_depth, px, 0);
    let water_z = in.position.z;
    let has_shore_bed = raw_bed_depth > 1e-5;

    // Screen-space refraction with foreground depth guard so above-water piers/crates never bleed.
    let refract_scale = 0.036 / (1.0 + cam_dist * 0.075);
    let refr_uv_cand = clamp(uv + n.xz * refract_scale, vec2f(0.001), vec2f(0.999));
    let refr_px = clamp(vec2i(refr_uv_cand * size), vec2i(0), limit);
    let refr_depth = textureLoad(water_opaque_depth, refr_px, 0);
    let refr_blocked = refr_depth > water_z || (has_shore_bed && refr_depth <= 1e-5);
    let sample_uv = select(refr_uv_cand, uv, refr_blocked);
    let bed_depth = select(refr_depth, raw_bed_depth, refr_blocked);
    let has_bed = bed_depth > 1e-5;

    let m_depth = transpose(exact_globals.reads[1]);
    var d_ray = 100.0;
    var d_vert_refr = 100.0;
    var bed_world = vec3f(in.world.x, in.world.y - 100.0, in.world.z);
    if (has_bed) {
        bed_world = water_world_from_depth(m_depth, sample_uv, bed_depth);
        d_ray = max(distance(bed_world, in.world), 0.0);
        d_vert_refr = max(in.world.y - bed_world.y, 0.0);
    }

    var d_vert_shore = 100.0;
    if (has_shore_bed) {
        let shore_world = water_world_from_depth(m_depth, uv, raw_bed_depth);
        d_vert_shore = max(in.world.y - shore_world.y, 0.0);
    }

    // Underwater refraction + sun-projected Voronoi caustics.
    var bed_lit = vec3f(0.0);
    if (has_bed) {
        let refr_col = water_sample_color(sample_uv, size);
        let caustic_fade = smoothstep(0.01, 0.14, d_vert_refr)
            * exp(-d_vert_refr * 0.42)
            * exp(-cam_dist * 0.018);
        let proj_xz = bed_world.xz - bed_world.y * (sun_dir.xz / max(sun_dir.y, 0.25));
        let caustics = water_caustics(proj_xz, t) * caustics_strength * caustic_fade;
        bed_lit = refr_col * (1.0 + caustics * 0.85) + sun_col * (caustics * 0.032);
    }

    // Channel-aware Beer-Lambert depth absorption and scattered water body.
    let sigma = vec3f(1.65, 0.68, 0.42) / absorb;
    let transmittance = select(vec3f(0.0), exp(-d_ray * sigma), has_bed);
    let depth_t = select(1.0, 1.0 - exp(-d_ray / absorb), has_bed);
    let scatter_albedo = mix(shallow_col, deep_col, depth_t);
    let sky_amb = (sky_zenith * 0.35 + sky_horizon * 0.65) * 0.55;
    let nl = max(dot(n, sun_dir), 0.0);
    let sun_diff = sun_col * (nl * 0.20 + 0.06) / WATER_PI;
    let water_body = scatter_albedo * (sky_amb + sun_diff);

    // Backlit subsurface wave-crest turquoise glow.
    let back_v = pow(max(dot(v, normalize(-sun_dir + n * 0.45)), 0.0), 3.0);
    let sss = shallow_col * sun_col * (0.045 * in.crest_height * (0.25 + 0.75 * back_v));
    let under = bed_lit * transmittance + water_body * (vec3f(1.0) - transmittance) + sss;

    // Schlick Fresnel sky reflection (F0 = 0.02 for water).
    let nv = max(dot(n, v), 0.001);
    let fresnel = clamp(0.02 + 0.98 * pow(1.0 - nv, 5.0), 0.02, 0.96);
    let refl = reflect(-v, n);
    let sky_refl = mix(sky_horizon, sky_zenith, sqrt(clamp(max(refl.y, 0.0), 0.0, 1.0)));
    var col = mix(under, sky_refl, fresnel);

    // 2-lobe GGX sun specular glitter in linear HDR cd/m^2.
    if (nl > 0.0) {
        let h = normalize(sun_dir + v);
        let nh = max(dot(n, h), 0.0);
        let vh = max(dot(v, h), 0.0);
        let a2_glint = min(0.002025 + 2.0 * surface.variance, 1.0);
        let a2_sheen = min(0.0256 + 2.0 * surface.variance, 1.0);
        let d_glint = a2_glint / (WATER_PI * pow(nh * nh * (a2_glint - 1.0) + 1.0, 2.0));
        let d_sheen = a2_sheen / (WATER_PI * pow(nh * nh * (a2_sheen - 1.0) + 1.0, 2.0));
        let vis = 0.5 / (nl * sqrt(nv * nv * (1.0 - a2_glint) + a2_glint)
            + nv * sqrt(nl * nl * (1.0 - a2_glint) + a2_glint));
        let f_spec = 0.02 + 0.98 * pow(1.0 - vh, 5.0);
        col += (d_glint * 0.85 + d_sheen * 0.15) * vis * f_spec * sun_col * nl;
    }

    // Animated cellular shoreline & wave-crest foam.
    let foam_tex = water_foam_noise(in.world.xz, t);
    var shore_foam = 0.0;
    if (has_shore_bed && foam_depth > 0.001) {
        let shore_u = clamp(1.0 - d_vert_shore / foam_depth, 0.0, 1.0);
        let pulse = 0.5 + 0.5 * sin(shore_u * 12.0 - t * 2.8 + foam_tex * 3.0);
        let contact_band = 1.0 - smoothstep(0.01, 0.14, d_vert_shore);
        let lacy_band = smoothstep(0.32, 0.85, shore_u * (0.62 + 0.55 * foam_tex) * (0.75 + 0.25 * pulse));
        shore_foam = clamp(max(contact_band * 0.95, lacy_band * 0.88), 0.0, 1.0);
    }
    let crest_foam = clamp(in.foam_crest * smoothstep(0.28, 0.78, foam_tex + 0.22 * in.foam_crest), 0.0, 0.92);
    let foam = clamp(max(shore_foam, crest_foam), 0.0, 1.0);
    let foam_lit = foam_col * (sun_col * (0.32 + 0.68 * nl) / WATER_PI + sky_amb * 0.95);
    col = mix(col, foam_lit, foam);

    // Smooth blend into horizon near outer grid boundary so ocean edge never cuts off.
    let edge_t = smoothstep(180.0, 295.0, length(in.local_xz));
    col = mix(col, sky_horizon, edge_t);

    return vec4f(min(col, vec3f(WATER_MAX_RADIANCE)), 1.0);
}
