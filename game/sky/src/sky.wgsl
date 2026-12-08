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

fn vsky_r2_dither(px: vec2f) -> f32 {
    return fract(0.5 + 0.754877666 * px.x + 0.569840291 * px.y);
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
    var a = 0.50;
    var q = p;
    for (var i = 0; i < 6; i++) {
        v += a * vsky_noise3(q);
        q = vec3f(
            q.x * 1.66 - q.z * 1.24,
            q.y * 2.05 + 7.1,
            q.x * 1.24 + q.z * 1.66,
        ) + vec3f(13.7, 5.3, 19.1);
        a *= 0.50;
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

// Sculpted multi-deck wind-sheared supercell clouds with crisp billowing edges & stratified bands.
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
    // Continuous thick supercell cloud deck (zero thin-layer raymarch stepping ripples!).
    let height_env = smoothstep(0.0, 0.16, h) * smoothstep(1.0, 0.42, h);
    if (height_env <= 1e-4) {
        return 0.0;
    }
    let axis = p0.zw;
    let scale = max(p1.y, 1e-5);
    let drift = axis * (p1.z * time_s * scale);

    let storm_center = vec2f(20.0, -900.0);
    let rel = pos.xz - storm_center;
    let r_storm = length(rel);
    let ang = atan2(rel.y, rel.x);
    let inflow_dir = vec2f(cos(ang + 0.58), sin(ang + 0.58));
    let shear = inflow_dir * (h * 0.52);
    // Diagonal cloud streets converging dramatically toward the horizon & supercell core!
    let streaks = sin(dot(pos.xz * 0.0024, vec2f(0.45, 0.89)) + sin(r_storm * 0.0018) * 1.4) * 0.095;

    let q = vec3f(
        pos.x * scale * 0.96 + drift.x * 0.55 + shear.x,
        pos.y * scale * 2.55,
        pos.z * scale * 0.96 + drift.y * 0.55 + shear.y,
    );
    let fbm = vsky_fbm3(q);
    let puff_detail = vsky_fbm3(q * 2.65 + vec3f(7.4, -h * 1.8, -5.2));
    let meso_boost = exp(-r_storm * 0.00072) * 0.28;

    let front_d = dot(pos.xz - p0.xy, axis);
    let storm_wall = smoothstep(-700.0, 460.0, front_d) * p2.x;
    let right_channels = smoothstep(460.0, 2600.0, front_d);
    let cov = clamp(
        mix(p1.x * 0.58, min(p1.x * 1.08 + 0.08, 0.90), storm_wall)
            - right_channels * 0.18
            + meso_boost
            + streaks,
        0.18,
        0.92,
    );

    // Crisp turbulent cumulus carving (narrower smoothstep + fine billowing detail!).
    let combined = mix(fbm, puff_detail, 0.26);
    let thresh = mix(0.67, 0.37, cov) + h * 0.14;
    let eroded = combined - (1.0 - puff_detail) * 0.16;
    let raw = smoothstep(thresh, thresh + 0.24, eroded);
    if (raw <= 1e-4) {
        return 0.0;
    }
    let thick = mix(0.72, 1.85, storm_wall) * (1.0 + meso_boost * 1.4);
    return raw * height_env * density_scale * thick * 0.0175;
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
    let rd = normalize(far.xyz * near.w - near.xyz * far.w);

    let tick_hz = max(p2.z, 1.0);
    let time_s = (f32(exact_globals.time.x) + f32(exact_globals.time.z) / 256.0) / tick_hz;

    let axis = p0.zw;
    let rd_xz = normalize(vec2f(rd.x, rd.z) + vec2f(1e-5, 0.0));
    let storm_azim = smoothstep(-0.48, 0.62, dot(rd_xz, axis)) * p2.x;
    let sun_xz = normalize(vec2f(sun_dir.x, sun_dir.z) + vec2f(1e-5, 0.0));
    let sun_azim = smoothstep(-0.18, 0.88, dot(rd_xz, sun_xz));

    let elev = clamp(rd.y, 0.0, 1.0);
    let sky_t = pow(elev, 0.44);

    // Rich brooding twilight slate-blue right sky vs warm luminous golden-cream left break!
    let cool_right_zenith = zenith * vec3f(0.48, 0.64, 1.18);
    let cool_right_horizon = mix(horizon * vec3f(0.70, 0.78, 1.02), vec3f(6200.0, 6800.0, 8200.0), 0.58);
    let warm_left_horizon = mix(horizon, glow_rgb * (0.78 + 0.34 * glow_strength), sun_azim * 0.88);
    let warm_left_zenith = mix(zenith * 1.05, glow_rgb * 0.52, sun_azim * 0.48);

    let local_horizon = mix(warm_left_horizon, cool_right_horizon, storm_azim * 0.88);
    let local_zenith = mix(warm_left_zenith, cool_right_zenith, storm_azim * 0.88);
    var sky = mix(local_horizon, local_zenith, sky_t);

    let cos_theta = dot(rd, sun_dir);
    let sun_mie = vsky_hg(cos_theta, 0.70) * 3.2 + vsky_hg(cos_theta, 0.28) * 0.95;
    let low_band = exp(-abs(rd.y - 0.05) * 6.5);
    sky += glow_rgb * (glow_strength * sun_mie * (1.0 - storm_azim * 0.78) * (0.32 + 0.68 * low_band));
    sky += glow_rgb * (glow_strength * sun_azim * low_band * 0.72 * (1.0 - storm_azim * 0.84));
    sky += vec3f(4800.0, 5200.0, 6400.0) * (storm_azim * exp(-abs(rd.y - 0.025) * 14.0) * 0.82);

    if (sun_lux > 0.0 && sun_disc > 0.0 && rd.y > -0.02 && cos_theta > cos(sun_disc * 1.6)) {
        let disc_soft = smoothstep(cos(sun_disc * 1.6), cos(sun_disc * 0.7), cos_theta);
        sky += sun_rgb * (sun_lux / (3.14159265 * max(sun_disc * sun_disc, 1e-5)) * 0.08 * disc_soft);
    }
    if (rd.y < 0.0) {
        sky = mix(local_horizon * 0.82, storm_rgb * 0.35, smoothstep(0.0, -0.10, rd.y));
    }

    if (rd.y > 0.008 && cloud_density > 1e-4) {
        let t0_raw = vsky_shell_hit(max(ro.y, 0.0), rd.y, p2.y);
        let t1_raw = vsky_shell_hit(max(ro.y, 0.0), rd.y, p2.w);
        if (t0_raw > 0.0 && t1_raw > t0_raw) {
            let max_dist = 12500.0;
            let t0 = min(t0_raw, max_dist);
            let t1 = min(t1_raw, min(t0 + 3600.0, max_dist));
            if (t1 > t0 + 1.0) {
                let steps = 96;
                let span = t1 - t0;
                let jitter = vsky_r2_dither(in.position.xy);
                var trans = 1.0;
                var scatter = vec3f(0.0);
                let sun_rad = sun_rgb * (sun_lux * 0.38);
                let phase_fwd = vsky_hg(cos_theta, 0.70);
                let phase_back = vsky_hg(cos_theta, -0.22);
                let phase = mix(0.18 + phase_back * 0.55, phase_fwd * silver * 2.5, 0.62);

                var prev_u = 0.0;
                for (var i = 0; i < steps; i++) {
                    if (trans < 0.012) {
                        break;
                    }
                    let u1 = f32(i + 1) / f32(steps);
                    let w0 = prev_u * (0.55 + 0.45 * prev_u);
                    let w1 = u1 * (0.55 + 0.45 * u1);
                    prev_u = u1;
                    let dt = (w1 - w0) * span;
                    let t = t0 + (w0 + (w1 - w0) * jitter) * span;
                    let pos = ro + rd * t;
                    let dens = vsky_cloud_density(pos, time_s, p0, p1, p2, cloud_density);
                    if (dens > 1e-5) {
                        var tau_sun = 0.0;
                        let sun_step = (p2.w - p2.y) * 0.22;
                        for (var j = 1; j <= 5; j++) {
                            let step_dist = sun_step * f32(j) * f32(j) * 0.15;
                            let sp = pos + sun_dir * step_dist;
                            tau_sun += vsky_cloud_density(sp, time_s, p0, p1, p2, cloud_density) * (sun_step * 0.65);
                        }
                        let beer = exp(-tau_sun * 3.4);
                        let multi_scatter = 0.16 * exp(-tau_sun * 0.50);
                        let powder = mix(0.26, 1.0, 1.0 - exp(-dens * dt * 3.4));
                        let h_frac = clamp((pos.y - p2.y) / max(p2.w - p2.y, 1.0), 0.0, 1.0);

                        let direct_light = sun_rad * ((beer * powder + multi_scatter) * phase);
                        // Warm golden-peach rim catching the sun-facing bottom-left edges of right storm clouds!
                        let warm_rim = glow_rgb * (glow_strength * exp(-tau_sun * 1.9) * (0.32 + 0.68 * (1.0 - storm_azim * 0.55)) * 0.42);
                        let dark_belly = storm_rgb * mix(0.32, 0.88, h_frac);
                        let cool_top = cool_right_zenith * (0.34 * h_frac);
                        let lit = direct_light + warm_rim + dark_belly + cool_top;

                        let seg_trans = exp(-dens * dt);
                        let contrib = (1.0 - seg_trans) * trans;
                        let dist_fade = smoothstep(6200.0, 14000.0, t) * 0.42;
                        scatter += mix(lit, local_horizon, dist_fade) * contrib;
                        trans *= seg_trans;
                    }
                }
                let horizon_fade = smoothstep(0.008, 0.055, rd.y);
                let cloud_alpha = (1.0 - trans) * horizon_fade;
                sky = sky * (1.0 - cloud_alpha) + scatter * horizon_fade;
            }
        }
    }

    return vec4f(min(max(sky, vec3f(0.0)), vec3f(65000.0)), 1.0);
}
