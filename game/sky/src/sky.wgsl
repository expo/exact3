struct VSkyPayload {
    v: array<vec4f, 16>,
}

@group(1) @binding(0) var<storage, read> vsky_payloads: array<VSkyPayload>;

struct VSkyOut {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) payload: u32,
}

@vertex
fn vsky_vertex(@location(0) at: vec2f, @builtin(instance_index) instance: u32) -> VSkyOut {
    var out: VSkyOut;
    out.position = vec4f(at, 0.0, 1.0);
    out.payload = exact_record(instance).payload;
    return out;
}

fn vsky_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn vsky_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        vsky_det(a.yzw, b.yzw, c.yzw),
        -vsky_det(a.xzw, b.xzw, c.xzw),
        vsky_det(a.xyw, b.xyw, c.xyw),
        -vsky_det(a.xyz, b.xyz, c.xyz),
    );
}

fn vsky_point(m: mat4x4f, ndc: vec2f, z: f32) -> vec4f {
    let p = vsky_cross4(m[0] - ndc.x * m[3], m[1] - ndc.y * m[3], m[2] - z * m[3]);
    return select(p, -p, dot(m[3], p) < 0.0);
}

fn vsky_hash3(p: vec3f) -> f32 {
    var q = fract(p * vec3f(0.1031, 0.1030, 0.0973));
    q += vec3f(dot(q, q.yxz + vec3f(33.33)));
    return fract((q.x + q.y) * q.z);
}

fn vsky_noise3(p: vec3f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec3f(3.0) - 2.0 * f);
    let n000 = vsky_hash3(i + vec3f(0.0, 0.0, 0.0));
    let n100 = vsky_hash3(i + vec3f(1.0, 0.0, 0.0));
    let n010 = vsky_hash3(i + vec3f(0.0, 1.0, 0.0));
    let n110 = vsky_hash3(i + vec3f(1.0, 1.0, 0.0));
    let n001 = vsky_hash3(i + vec3f(0.0, 0.0, 1.0));
    let n101 = vsky_hash3(i + vec3f(1.0, 0.0, 1.0));
    let n011 = vsky_hash3(i + vec3f(0.0, 1.0, 1.0));
    let n111 = vsky_hash3(i + vec3f(1.0, 1.0, 1.0));
    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    return mix(mix(nx00, nx10, u.y), mix(nx01, nx11, u.y), u.z);
}

fn vsky_fbm3(p: vec3f) -> f32 {
    var v = 0.0;
    var a = 0.52;
    var q = p;
    for (var i = 0; i < 4; i++) {
        v += a * vsky_noise3(q);
        q = vec3f(
            q.x * 1.62 - q.z * 1.24,
            q.y * 2.02 + 7.1,
            q.x * 1.24 + q.z * 1.62,
        ) + vec3f(13.7, 5.3, 19.1);
        a *= 0.48;
    }
    return v;
}

fn vsky_hg(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (12.5663706 * pow(max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4), 1.5));
}

fn vsky_shell_hit(ro_y: f32, rd_y: f32, shell_h: f32) -> f32 {
    let r_earth = 6371000.0;
    let r0 = r_earth + ro_y;
    let rs = r_earth + shell_h;
    let b = r0 * rd_y;
    let c = r0 * r0 - rs * rs;
    let disc = b * b - c;
    if (disc < 0.0) {
        return -1.0;
    }
    let root = sqrt(disc);
    let t1 = -b + root;
    let t0 = -b - root;
    return select(t1, t0, t0 > 0.0);
}

fn vsky_cloud_density(
    pos: vec3f,
    time_s: f32,
    p0: vec4f,
    p1: vec4f,
    p2: vec4f,
    density_scale: f32,
) -> f32 {
    let base_m = p2.y;
    let top_m = p2.w;
    let h = clamp((pos.y - base_m) / max(top_m - base_m, 1.0), 0.0, 1.0);
    // Rounded flat-bottomed cumulus / supercell anvil profile.
    let height_env = smoothstep(0.0, 0.16, h) * smoothstep(1.0, 0.58, h);
    if (height_env <= 1e-4) {
        return 0.0;
    }
    let axis = p0.zw;
    let scale = max(p1.y, 1e-5);
    let drift = axis * (p1.z * time_s * scale);
    // Low-frequency coverage aligned with exact_cloud_transmittance (P11).
    let macro_n = exact_cloud_fbm(pos.xz * scale + drift);
    let front_d = dot(pos.xz - p0.xy, axis);
    let storm_side = smoothstep(-450.0, 750.0, front_d + (macro_n - 0.5) * 420.0) * p2.x;
    let base_cov = clamp(mix(p1.x * 0.58, min(p1.x * 1.25 + 0.25, 0.98), storm_side), 0.05, 0.98);

    // 3D billowing cumulus + Worley-like cellular puff erosion.
    let q = vec3f(pos.x * scale * 0.55 + drift.x * 0.55, pos.y * scale * 1.15, pos.z * scale * 0.55 + drift.y * 0.55);
    let fbm = vsky_fbm3(q);
    let billow = 1.0 - abs(vsky_noise3(q * 2.15 + vec3f(4.2, -time_s * 0.02, 8.7)) * 2.0 - 1.0);
    let shape = mix(fbm, billow * 0.85 + 0.15, 0.35);
    let eroded = shape - (1.0 - base_cov) * (0.72 + 0.28 * h);
    let detail = vsky_noise3(q * 4.4 - vec3f(drift.x * 2.0, h * 2.0, drift.y * 2.0));
    let raw = max(eroded - (1.0 - detail) * 0.16 * (1.0 - storm_side * 0.35), 0.0);
    let storm_thick = mix(0.85, 2.15, storm_side);
    return raw * height_env * density_scale * storm_thick * 0.024;
}

@fragment
fn vsky_fragment(in: VSkyOut) -> @location(0) vec4f {
    let d = vsky_payloads[in.payload].v;
    let sun_dir = d[0].xyz;
    let sun_lux = d[0].w;
    let sun_rgb = d[1].rgb;
    let sun_disc = d[1].w;
    let zenith = d[2].rgb;
    let horizon = d[3].rgb;
    let storm_rgb = d[4].rgb;
    let cloud_density = d[4].w;
    let glow_rgb = d[5].rgb;
    let glow_strength = d[5].w;
    let p0 = d[6];
    let p1 = d[7];
    let p2 = d[8];
    let silver = d[9].x;

    let size = max(exact_globals.viewport, vec2f(1.0));
    let ndc = vec2f(in.position.x / size.x * 2.0 - 1.0, 1.0 - in.position.y / size.y * 2.0);
    let m = transpose(exact_globals.view_proj);
    let near = vsky_point(m, ndc, 1.0);
    let far = vsky_point(m, ndc, 0.0);
    let ro = near.xyz / max(abs(near.w), 1e-6) * select(1.0, -1.0, near.w < 0.0);
    let raw_dir = far.xyz * near.w - near.xyz * far.w;
    let rd = normalize(raw_dir);

    let tick_hz = max(p2.z, 1.0);
    let time_s = (f32(exact_globals.time.x) + f32(exact_globals.time.z) / 256.0) / tick_hz;

    // Physical asymmetric storm-vs-sunlit sky dome gradient.
    let axis = p0.zw;
    let rd_xz = normalize(vec2f(rd.x, rd.z) + vec2f(1e-5, 0.0));
    let storm_azim = smoothstep(-0.65, 0.75, dot(rd_xz, axis)) * p2.x;
    let sun_azim = smoothstep(-0.25, 0.92, dot(rd_xz, normalize(vec2f(sun_dir.x, sun_dir.z) + vec2f(1e-5, 0.0))));

    let elev = clamp(rd.y, 0.0, 1.0);
    let sky_t = pow(elev, 0.55);
    let clear_horizon = mix(horizon, glow_rgb * (0.55 + 0.45 * glow_strength), sun_azim * 0.72);
    let storm_horizon = mix(horizon * 0.52, storm_rgb * 1.45, 0.65);
    let local_horizon = mix(clear_horizon, storm_horizon, storm_azim * 0.75);
    let local_zenith = mix(zenith, storm_rgb * 0.75, storm_azim * 0.65);
    var sky = mix(local_horizon, local_zenith, sky_t);

    // Warm golden solar Mie halo & horizon atmospheric break.
    let cos_theta = dot(rd, sun_dir);
    let sun_mie = vsky_hg(cos_theta, 0.74) * 2.8 + vsky_hg(cos_theta, 0.35) * 0.85;
    let low_band = exp(-abs(rd.y - 0.06) * 7.5);
    sky += glow_rgb * (glow_strength * sun_mie * (1.0 - storm_azim * 0.68) * (0.28 + 0.72 * low_band));
    sky += glow_rgb * (glow_strength * sun_azim * low_band * 0.48 * (1.0 - storm_azim * 0.75));

    // Sun disc if visible above horizon.
    if (sun_lux > 0.0 && sun_disc > 0.0 && rd.y > -0.02 && cos_theta > cos(sun_disc * 1.6)) {
        let disc_soft = smoothstep(cos(sun_disc * 1.6), cos(sun_disc * 0.7), cos_theta);
        sky += sun_rgb * (sun_lux / (3.14159265 * max(sun_disc * sun_disc, 1e-5)) * 0.08 * disc_soft);
    }

    // Below horizon ground reflection fallback.
    if (rd.y < 0.0) {
        let below = smoothstep(0.0, -0.12, rd.y);
        sky = mix(local_horizon * 0.85, storm_rgb * 0.35, below);
    }

    // Curved Earth-shell 3D volumetric supercell cloud march.
    if (rd.y > 0.004 && cloud_density > 1e-4) {
        let t0_raw = vsky_shell_hit(max(ro.y, 0.0), rd.y, p2.y);
        let t1_raw = vsky_shell_hit(max(ro.y, 0.0), rd.y, p2.w);
        if (t0_raw > 0.0 && t1_raw > t0_raw) {
            let max_dist = 18000.0;
            let t0 = min(t0_raw, max_dist);
            let t1 = min(t1_raw, max_dist);
            if (t1 > t0 + 1.0) {
                let steps = 22;
                let dt = (t1 - t0) / f32(steps);
                let jitter = fract(52.9829189 * fract(dot(floor(in.position.xy), vec2f(0.06711056, 0.00583715))));
                var trans = 1.0;
                var scatter = vec3f(0.0);
                let sun_rad = sun_rgb * (sun_lux * 0.24);
                let phase_fwd = vsky_hg(cos_theta, 0.72);
                let phase_back = vsky_hg(cos_theta, -0.22);
                let phase = mix(0.28 + phase_back * 0.8, phase_fwd * silver * 2.2, 0.58);

                for (var i = 0; i < steps; i++) {
                    if (trans < 0.02) {
                        break;
                    }
                    let t = t0 + (f32(i) + jitter) * dt;
                    let pos = ro + rd * t;
                    let dens = vsky_cloud_density(pos, time_s, p0, p1, p2, cloud_density);
                    if (dens > 1e-5) {
                        // 4-step light march toward the sun for golden silver-lining & deep storm cores.
                        var tau_sun = 0.0;
                        let sun_step = (p2.w - p2.y) * 0.22;
                        for (var j = 1; j <= 4; j++) {
                            let sp = pos + sun_dir * (sun_step * f32(j) * f32(j) * 0.22);
                            tau_sun += vsky_cloud_density(sp, time_s, p0, p1, p2, cloud_density) * (sun_step * 0.55);
                        }
                        let beer = exp(-tau_sun * 1.45);
                        let multi_scatter = 0.32 * exp(-tau_sun * 0.26);
                        let powder = mix(0.45, 1.0, 1.0 - exp(-dens * dt * 2.4));
                        let h_frac = clamp((pos.y - p2.y) / max(p2.w - p2.y, 1.0), 0.0, 1.0);
                        let direct_light = sun_rad * ((beer * powder + multi_scatter) * phase);
                        let under_glow = glow_rgb * (glow_strength * (1.0 - h_frac) * (1.0 - storm_azim * 0.72) * 0.32);
                        let amb_cloud = mix(storm_rgb * 0.72, local_horizon * 0.88, h_frac * 0.55 + (1.0 - storm_azim) * 0.35);
                        let lit = direct_light + amb_cloud + under_glow;

                        let seg_trans = exp(-dens * dt);
                        let contrib = (1.0 - seg_trans) * trans;
                        // Distance aerial blend so far horizon clouds dissolve smoothly into golden/storm haze.
                        let dist_fade = smoothstep(2500.0, 17500.0, t);
                        scatter += mix(lit, local_horizon, dist_fade * 0.78) * contrib;
                        trans *= seg_trans;
                    }
                }
                // Soften horizon cloud cutoff smoothly into horizon sky.
                let horizon_fade = smoothstep(0.004, 0.065, rd.y);
                let final_cloud_alpha = (1.0 - trans) * horizon_fade;
                sky = sky * (1.0 - final_cloud_alpha) + scatter * horizon_fade;
            }
        }
    }

    return vec4f(min(max(sky, vec3f(0.0)), vec3f(65000.0)), 1.0);
}
