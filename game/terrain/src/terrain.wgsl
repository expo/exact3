struct TerrainPayload {
    v: array<vec4f, 16>,
}

@group(1) @binding(0) var<storage, read> terrain_payloads: array<TerrainPayload>;

struct TerrainOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) @interpolate(flat) payload: u32,
}

@vertex
fn terrain_vs(
    @location(0) pos: vec3f,
    @location(1) normal: vec3f,
    @builtin(instance_index) instance: u32,
) -> TerrainOut {
    var out: TerrainOut;
    let rec = exact_record(instance);
    out.world = pos;
    out.normal = normal;
    out.position = exact_clip(pos);
    out.payload = rec.payload;
    return out;
}

@vertex
fn terrain_depth_vs(@location(0) pos: vec3f, @location(1) normal: vec3f) -> @builtin(position) vec4f {
    let _n = normal;
    return exact_clip(pos);
}

fn terr_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn terr_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        terr_det(a.yzw, b.yzw, c.yzw),
        -terr_det(a.xzw, b.xzw, c.xzw),
        terr_det(a.xyw, b.xyw, c.xyw),
        -terr_det(a.xyz, b.xyz, c.xyz),
    );
}

fn terr_eye() -> vec3f {
    let m = transpose(exact_globals.view_proj);
    let p = terr_cross4(m[0], m[1], m[2]);
    let q = select(p, -p, dot(m[3], p) < 0.0);
    return q.xyz / max(abs(q.w), 1e-6) * select(1.0, -1.0, q.w < 0.0);
}

fn terr_hash(p: vec2f) -> f32 {
    let q = fract(p * vec2f(127.1, 311.7));
    let d = dot(q, q + vec2f(34.5));
    return fract(d * (q.x + q.y));
}

fn terr_noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec2f(3.0) - 2.0 * f);
    let a = terr_hash(i);
    let b = terr_hash(i + vec2f(1.0, 0.0));
    let c = terr_hash(i + vec2f(0.0, 1.0));
    let d = terr_hash(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn terr_fbm(p: vec2f) -> f32 {
    var v = 0.0;
    var a = 0.52;
    var q = p;
    let rot = mat2x2f(vec2f(0.8, 0.6), vec2f(-0.6, 0.8));
    for (var i = 0; i < 4; i++) {
        v += a * terr_noise(q);
        q = rot * q * 2.06 + vec2f(11.7, 5.9);
        a *= 0.48;
    }
    return v;
}

fn terr_shade(in: TerrainOut, shadow_sunlit: f32) -> vec4f {
    let d = terrain_payloads[in.payload].v;
    let toward_sun = d[0].xyz;
    let sun_lux = d[0].w;
    let sun_rgb = d[1].rgb;
    let fill_dir = d[2].xyz;
    let fill_lux = d[2].w;
    let fill_rgb = d[3].rgb;
    let zenith = d[4].rgb;
    let ambient_gain = d[4].w;
    let horizon = d[5].rgb;
    let ground_env = d[6].rgb;
    let cs0 = d[7];
    let cs1 = d[8];
    let cs2 = d[9];
    let r0 = d[10];
    let r1 = d[11];
    let road_col = d[12].rgb;
    let rut_col = d[13].rgb;
    let soil_col = d[14].rgb;
    let verge_col = d[15].rgb;

    let xz = in.world.xz;
    let fp = max(length(fwidth(xz)), 1e-4);
    let micro_fade = 1.0 - smoothstep(0.06, 1.15, fp);
    let mid_fade = 1.0 - smoothstep(0.35, 3.8, fp);

    // Road corridor masks.
    let cx = exact_road_center_x(xz.y, r1);
    let dx = abs(xz.x - cx);
    let half_w = r0.x;
    let verge_w = r0.y;
    let rut_off = r0.z;
    let rut_w = max(r0.w, 0.05);

    let macro_n = terr_fbm(xz * 0.16);
    let edge_jitter = (macro_n - 0.5) * 0.58;
    let road_mask = 1.0 - smoothstep(half_w - 0.45, half_w + 0.35, dx + edge_jitter);
    let verge_mask = (1.0 - smoothstep(half_w + 0.1, half_w + verge_w + 0.8, dx + edge_jitter * 1.4)) * (1.0 - road_mask * 0.85);

    // Twin wheel tracks + dry dusty center strip + longitudinal ruts.
    let rut_dist = abs(dx - rut_off);
    let rut_mask = exp(-(rut_dist * rut_dist) / (rut_w * rut_w * 1.15)) * road_mask;
    let center_strip = (1.0 - smoothstep(0.0, rut_off * 0.72, dx)) * road_mask;
    let streak = terr_noise(vec2f(xz.x * 2.8, xz.y * 0.22));
    let gravel = terr_fbm(xz * 7.2) * micro_fade + 0.5 * (1.0 - micro_fade);
    let pebbles = terr_noise(xz * 26.0) * micro_fade + 0.5 * (1.0 - micro_fade);
    let rut_grooves = terr_noise(vec2f(xz.x * 11.0, xz.y * 0.35)) * micro_fade + 0.5 * (1.0 - micro_fade);

    // Roadbed albedo: warm dusty sienna clay, rich compacted wheel tracks, crisp pebbles & center grass strip.
    var road_albedo = mix(road_col * (0.76 + 0.44 * macro_n), rut_col * (0.74 + 0.42 * streak * rut_grooves), rut_mask * 0.86);
    road_albedo = mix(road_albedo, verge_col * 0.75, center_strip * smoothstep(0.40, 0.74, macro_n) * 0.68);
    road_albedo *= 0.74 + 0.52 * gravel;
    road_albedo = mix(road_albedo, road_col * 1.56, smoothstep(0.72, 0.91, pebbles) * micro_fade * 0.58);

    // Prairie soil / stubble & roadside grass verge.
    let field_mottle = terr_fbm(xz * 0.09 + vec2f(7.1, -3.4)) * mid_fade + 0.5 * (1.0 - mid_fade);
    let straw_tex = terr_noise(xz * 4.5) * micro_fade + 0.5 * (1.0 - micro_fade);
    var prairie_albedo = soil_col * (0.72 + 0.52 * field_mottle) * (0.88 + 0.24 * straw_tex);
    prairie_albedo = mix(prairie_albedo, verge_col * (0.78 + 0.38 * macro_n), verge_mask * 0.78);

    let albedo = mix(prairie_albedo, road_albedo, road_mask);
    let rough = clamp(mix(0.92, mix(0.86, 0.68, rut_mask), road_mask) - (pebbles - 0.5) * 0.08 * micro_fade, 0.45, 0.98);

    // Pixel-footprint-filtered procedural micro-normal perturbation.
    let eps = 0.08;
    let h0 = terr_noise(xz * 5.2) + 0.4 * terr_noise(xz * 13.0);
    let hx = terr_noise((xz + vec2f(eps, 0.0)) * 5.2) + 0.4 * terr_noise((xz + vec2f(eps, 0.0)) * 13.0);
    let hz = terr_noise((xz + vec2f(0.0, eps)) * 5.2) + 0.4 * terr_noise((xz + vec2f(0.0, eps)) * 13.0);
    let bump_amp = mix(0.14, 0.26, road_mask) * micro_fade;
    let n = normalize(in.normal + vec3f((h0 - hx) * bump_amp, 0.0, (h0 - hz) * bump_amp));

    let eye = terr_eye();
    let v = normalize(eye - in.world);
    let tick_hz = max(cs2.z, 1.0);
    let time_s = (f32(exact_globals.time.x) + f32(exact_globals.time.z) / 256.0) / tick_hz;
    let cloud_t = exact_cloud_transmittance(in.world, toward_sun, time_s, cs0, cs1, cs2);
    let sun_vis = shadow_sunlit * cloud_t;

    // Physical GGX + Lambert direct lighting matching Solids (cd/m²).
    let pi = 3.14159265;
    let ndl = max(dot(n, toward_sun), 0.0);
    let ndv = max(dot(n, v), 0.001);
    let h_vec = normalize(toward_sun + v);
    let ndh = max(dot(n, h_vec), 0.0);
    let vdh = max(dot(v, h_vec), 0.0);
    let a = rough * rough;
    let a2 = a * a;
    let denom = ndh * ndh * (a2 - 1.0) + 1.0;
    let d_ggx = a2 / (pi * denom * denom + 1e-6);
    let k = (rough + 1.0) * (rough + 1.0) * 0.125;
    let g_v = ndv / (ndv * (1.0 - k) + k);
    let g_l = ndl / (ndl * (1.0 - k) + k);
    let f = 0.04 + 0.96 * pow(1.0 - vdh, 5.0);
    let spec = (d_ggx * g_v * g_l * f) / max(4.0 * ndv * ndl, 1e-4);
    let diff = (1.0 - f) * albedo / pi;

    var c = (diff + vec3f(spec)) * (sun_rgb * sun_lux * ndl * sun_vis);
    let fndl = max(dot(n, fill_dir), 0.0);
    c += (albedo / pi) * (fill_rgb * fill_lux * fndl);

    // Hemisphere ambient sky/ground bounce matching Solids.
    let sky_hemi = mix(horizon, zenith, clamp(n.y * 0.5 + 0.5, 0.0, 1.0));
    let hemi = mix(ground_env, sky_hemi, clamp(n.y * 0.5 + 0.5, 0.0, 1.0));
    c += albedo * hemi * ambient_gain * mix(0.68, 1.0, cloud_t);

    return vec4f(min(max(c, vec3f(0.0)), vec3f(65000.0)), 1.0);
}

@fragment
fn terrain_fs(in: TerrainOut) -> @location(0) vec4f {
    return terr_shade(in, 1.0);
}

@fragment
fn terrain_fs_sun(in: TerrainOut) -> @location(0) vec4f {
    let toward_sun = terrain_payloads[in.payload].v[0].xyz;
    let sunlit = exact_shadow_sunlit(in.world, normalize(in.normal), toward_sun);
    return terr_shade(in, sunlit);
}
