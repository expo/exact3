@group(2) @binding(2) var vortex_half: texture_2d<f32>;

struct VortexVertex {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) payload: u32,
    @location(1) uv: vec2f,
}

@vertex
fn vortex_vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) instance: u32) -> VortexVertex {
    let p = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    var out: VortexVertex;
    let ndc = p[i];
    out.position = vec4f(ndc, 1.0, 1.0);
    out.payload = exact_record(instance).payload;
    out.uv = vec2f(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    return out;
}

fn vortex_params(payload: u32) -> array<vec4f, 8> {
    let raw = post_payloads[payload];
    var values: array<vec4f, 8>;
    for (var i = 0u; i < 8u; i++) {
        let step = (raw.stepped.x & (1u << i)) != 0u;
        values[i] = select(
            mix(raw.before[i], raw.now[i], exact_globals.phase),
            raw.before[i],
            step && exact_globals.phase < 1.0,
        );
    }
    return values;
}

fn vortex_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn vortex_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        vortex_det(a.yzw, b.yzw, c.yzw),
        -vortex_det(a.xzw, b.xzw, c.xzw),
        vortex_det(a.xyw, b.xyw, c.xyw),
        -vortex_det(a.xyz, b.xyz, c.xyz),
    );
}

fn vortex_point(m: mat4x4f, ndc: vec2f, z: f32) -> vec4f {
    let p = vortex_cross4(m[0] - ndc.x * m[3], m[1] - ndc.y * m[3], m[2] - z * m[3]);
    return select(p, -p, dot(m[3], p) < 0.0);
}

fn vortex_hash3(p: vec3f) -> f32 {
    var q = fract(p * vec3f(0.1031, 0.1030, 0.0973));
    q += vec3f(dot(q, q.yxz + vec3f(33.33)));
    return fract((q.x + q.y) * q.z);
}

fn vortex_noise3(p: vec3f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec3f(3.0) - 2.0 * f);
    let n000 = vortex_hash3(i + vec3f(0.0, 0.0, 0.0));
    let n100 = vortex_hash3(i + vec3f(1.0, 0.0, 0.0));
    let n010 = vortex_hash3(i + vec3f(0.0, 1.0, 0.0));
    let n110 = vortex_hash3(i + vec3f(1.0, 1.0, 0.0));
    let n001 = vortex_hash3(i + vec3f(0.0, 0.0, 1.0));
    let n101 = vortex_hash3(i + vec3f(1.0, 0.0, 1.0));
    let n011 = vortex_hash3(i + vec3f(0.0, 1.0, 1.0));
    let n111 = vortex_hash3(i + vec3f(1.0, 1.0, 1.0));
    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    return mix(mix(nx00, nx10, u.y), mix(nx01, nx11, u.y), u.z);
}

fn vortex_fbm3(p: vec3f) -> f32 {
    var v = 0.0;
    var a = 0.54;
    var q = p;
    for (var i = 0; i < 4; i++) {
        v += a * vortex_noise3(q);
        q = vec3f(
            q.x * 1.68 - q.z * 1.18,
            q.y * 2.04 + 5.7,
            q.x * 1.18 + q.z * 1.68,
        ) + vec3f(11.3, 7.9, 17.4);
        a *= 0.48;
    }
    return v;
}

fn vortex_hg(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (12.5663706 * pow(max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4), 1.5));
}

fn vortex_bound_hit(ro: vec3f, rd: vec3f, origin: vec3f, radius: f32, y_min: f32, y_max: f32) -> vec2f {
    let oc = ro.xz - origin.xz;
    let a = dot(rd.xz, rd.xz);
    var t_near = 0.0;
    var t_far = 1e6;
    if (a > 1e-8) {
        let b = dot(oc, rd.xz);
        let c = dot(oc, oc) - radius * radius;
        let disc = b * b - a * c;
        if (disc < 0.0) {
            return vec2f(1.0, -1.0);
        }
        let root = sqrt(disc);
        t_near = max(t_near, (-b - root) / a);
        t_far = min(t_far, (-b + root) / a);
    } else if (dot(oc, oc) > radius * radius) {
        return vec2f(1.0, -1.0);
    }
    if (abs(rd.y) > 1e-6) {
        let ty0 = (y_min - ro.y) / rd.y;
        let ty1 = (y_max - ro.y) / rd.y;
        t_near = max(t_near, min(ty0, ty1));
        t_far = min(t_far, max(ty0, ty1));
    } else if (ro.y < y_min || ro.y > y_max) {
        return vec2f(1.0, -1.0);
    }
    return vec2f(t_near, t_far);
}

fn vortex_spine_xz(y_norm: f32, sway_amp: f32, time_s: f32) -> vec2f {
    let bend = sin(y_norm * 3.14159265 * 1.15 + 0.35) * sway_amp * (0.35 + 0.65 * y_norm);
    let wobble_x = sin(y_norm * 4.5 - time_s * 0.42) * sway_amp * 0.28 * y_norm;
    let wobble_z = cos(y_norm * 3.8 - time_s * 0.36) * sway_amp * 0.24 * y_norm;
    return vec2f(-bend * 0.55 + wobble_x, wobble_z);
}

// Evaluates `(total_density, dust_fraction, cloud_fraction)` at world point `pos`.
fn vortex_sample(pos: vec3f, p: array<vec4f, 8>, time_s: f32) -> vec3f {
    let origin = p[0].xyz;
    let base_r = max(p[0].w, 1.0);
    let top_r = max(p[1].x, base_r);
    let height = max(p[1].y, 10.0);
    let twist = p[1].z;
    let sway_amp = p[1].w;
    let base_density = max(p[2].w, 0.0);
    let dust_r = max(p[4].w, 1.0);
    let dust_h = max(p[5].w, 1.0);
    let wall_h = p[6].x;
    let wall_r = max(p[6].y, top_r);

    let y = pos.y - origin.y;
    if (y < -2.0 || y > height * 1.48) {
        return vec3f(0.0);
    }
    let y_norm = clamp(y / height, 0.0, 1.35);
    let spine = vortex_spine_xz(min(y_norm, 1.0), sway_amp, time_s);
    let rel = pos.xz - (origin.xz + spine);
    let dist = length(rel);
    let ang = atan2(rel.y, rel.x);

    // Helical spinning coordinates for striated tornado condensation ribs.
    let spin = time_s * 0.85;
    let helix_ang = ang + y_norm * twist - spin;
    let swirl_p = vec3f(
        cos(helix_ang) * (dist * 0.055),
        y * 0.042 - time_s * 0.22,
        sin(helix_ang) * (dist * 0.055),
    );
    let billow_n = vortex_fbm3(swirl_p + vec3f(0.0, y_norm * 2.4, 0.0));
    let rib_n = 0.5 + 0.5 * sin(helix_ang * 3.0 + billow_n * 5.2 + y_norm * 9.0);

    // Trumpet-flared supercell funnel radius profile.
    let flare = pow(clamp(y_norm, 0.0, 1.0), 1.55);
    let upper_flare = pow(max(y_norm - 0.58, 0.0) / 0.42, 2.2) * (wall_r * 0.45);
    let funnel_r = mix(base_r, top_r, flare) + upper_flare + (billow_n - 0.48) * mix(10.0, 26.0, flare);
    let funnel_edge = 1.0 - smoothstep(funnel_r * 0.52, funnel_r * 1.18, dist);
    let funnel_v_env = smoothstep(-2.0, 5.0, y) * smoothstep(height * 1.36, height * 0.92, y);
    let funnel_d = funnel_edge * funnel_v_env * (0.62 + 0.58 * billow_n) * (0.78 + 0.34 * rib_n);

    // Overhead supercell mesocyclone wall-cloud collar joining sky cloud deck.
    let wall_rel = pos.xz - (origin.xz + vortex_spine_xz(1.0, sway_amp, time_s));
    let wall_dist = length(wall_rel);
    let wall_n = vortex_fbm3(vec3f(wall_rel.x * 0.014 - time_s * 0.04, y * 0.025, wall_rel.y * 0.014 + time_s * 0.03));
    let wall_r_eff = wall_r * (0.72 + 0.48 * wall_n);
    let wall_rad_env = 1.0 - smoothstep(wall_r_eff * 0.35, wall_r_eff, wall_dist);
    let wall_v_env = smoothstep(wall_h - 32.0, wall_h + 26.0, y) * smoothstep(height * 1.46, wall_h + 52.0, y);
    let wall_d = wall_rad_env * wall_v_env * (0.45 + 0.85 * wall_n) * 0.68;

    // Billowing ground debris & dust skirt around the touchdown base.
    let dust_rel = pos.xz - origin.xz;
    let dust_dist = length(dust_rel);
    let dust_ang = atan2(dust_rel.y, dust_rel.x) - time_s * 0.65;
    let dust_n = vortex_fbm3(vec3f(cos(dust_ang) * dust_dist * 0.048, y * 0.075 - time_s * 0.25, sin(dust_ang) * dust_dist * 0.048));
    let dust_r_eff = dust_r * (0.75 + 0.45 * dust_n) * (1.0 - clamp(y / dust_h, 0.0, 1.0) * 0.45);
    let dust_rad_env = 1.0 - smoothstep(dust_r_eff * 0.32, dust_r_eff, dust_dist);
    let dust_v_env = smoothstep(-1.5, 3.5, y) * smoothstep(dust_h * 1.25, dust_h * 0.18, y);
    let dust_d = dust_rad_env * dust_v_env * (0.42 + 0.88 * dust_n) * 0.72;

    let total = (funnel_d + wall_d + dust_d) * base_density;
    if (total <= 1e-6) {
        return vec3f(0.0);
    }
    let inv_sum = 1.0 / max(funnel_d + wall_d + dust_d, 1e-5);
    return vec3f(total, dust_d * inv_sum, wall_d * inv_sum);
}

fn vortex_march(ro: vec3f, rd: vec3f, scene_dist: f32, px_f: vec2f, p: array<vec4f, 8>) -> vec4f {
    if (p[7].w <= 0.5 || p[2].w <= 0.0) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let origin = p[0].xyz;
    let top_r = p[1].x;
    let height = p[1].y;
    let sway_amp = p[1].w;
    let dust_r = p[4].w;
    let wall_r = p[6].y;
    let bound_r = max(max(top_r + sway_amp + 55.0, dust_r * 1.35), wall_r * 1.15);

    let hit = vortex_bound_hit(ro, rd, origin, bound_r, origin.y - 2.0, origin.y + height * 1.48);
    if (hit.y <= hit.x || hit.x >= scene_dist) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let t_start = max(hit.x, 0.1);
    let t_end = min(hit.y, scene_dist);
    if (t_end <= t_start + 0.05) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }

    let sun_raw = p[2].xyz;
    let sun_dir = normalize(sun_raw + vec3f(0.0, select(0.0, 1.0, dot(sun_raw, sun_raw) < 1e-8), 0.0));
    let sun_rgb = max(p[3].xyz, vec3f(0.0));
    let silver = max(p[3].w, 0.0);
    let core_rgb = max(p[4].xyz, vec3f(0.0));
    let dust_rgb = max(p[5].xyz, vec3f(0.0));
    let haze_density = max(p[6].z, 0.0);
    let tick_hz = max(p[6].w, 1.0);
    let haze_rgb = max(p[7].xyz, vec3f(0.0));
    let time_s = (f32(exact_globals.time.x) + f32(exact_globals.time.z) / 256.0) / tick_hz;

    let steps = 36;
    let dt = (t_end - t_start) / f32(steps);
    let jitter = fract(52.9829189 * fract(dot(px_f, vec2f(0.06711056, 0.00583715))));
    let cos_theta = dot(rd, sun_dir);
    let hg = mix(0.28 + vortex_hg(cos_theta, -0.25) * 0.7, vortex_hg(cos_theta, 0.68) * silver * 1.9, 0.55);

    var trans = 1.0;
    var scatter = vec3f(0.0);
    let sun_step = max(p[0].w * 0.75, 10.0);

    for (var i = 0; i < steps; i++) {
        if (trans < 0.015) {
            break;
        }
        let t = t_start + (f32(i) + jitter) * dt;
        let pos = ro + rd * t;
        let smp = vortex_sample(pos, p, time_s);
        let dens = smp.x;
        if (dens > 1e-5) {
            let dust_w = smp.y;
            let wall_w = smp.z;

            // 3-step self-shadow optical depth march toward the low golden sun.
            var tau_sun = 0.0;
            for (var j = 1; j <= 3; j++) {
                let sp = pos + sun_dir * (sun_step * f32(j) * 0.72);
                tau_sun += vortex_sample(sp, p, time_s).x * (sun_step * 0.72);
            }
            let sun_trans = exp(-tau_sun * 1.55);
            let multi = 0.24 * exp(-tau_sun * 0.30);
            let powder = mix(0.38, 1.0, 1.0 - exp(-dens * dt * 2.2));

            // Base albedo tint: dark charcoal funnel core vs warmer sunlit dust skirt.
            let y_frac = clamp((pos.y - origin.y) / max(height, 1.0), 0.0, 1.0);
            let ambient_col = mix(
                mix(core_rgb * (0.78 + 0.35 * y_frac), dust_rgb * 0.78, dust_w),
                core_rgb * 1.15,
                wall_w * 0.5,
            );
            let lit_direct = sun_rgb * ((sun_trans * powder + multi) * hg * mix(1.0, 1.35, dust_w));
            // Subtle warm ground bounce into the lower funnel & dust skirt.
            let ground_bounce = dust_rgb * ((1.0 - y_frac) * 0.24);
            var col = ambient_col + lit_direct + ground_bounce;

            // In-volume aerial perspective so distant tornado blacks sit inside the prairie haze.
            if (haze_density > 1e-6) {
                let fog_t = clamp(1.0 - exp(-haze_density * t * exp(-max(pos.y, 0.0) * 0.008)), 0.0, 0.62);
                col = mix(col, haze_rgb, fog_t);
            }

            let seg_trans = exp(-dens * dt);
            scatter += col * ((1.0 - seg_trans) * trans);
            trans *= seg_trans;
        }
    }

    return vec4f(min(max(scatter, vec3f(0.0)), vec3f(65000.0)), clamp(trans, 0.0, 1.0));
}

@fragment
fn vortex_raymarch(in: VortexVertex) -> @location(0) vec4f {
    let p = vortex_params(in.payload);
    if (p[7].w <= 0.5 || p[2].w <= 0.0) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    // Use interpolated vertex UV (never exact_globals.viewport, which holds full-res pixels!).
    let uv = clamp(in.uv, vec2f(0.0), vec2f(1.0));
    let full_dim = vec2i(textureDimensions(post_depth));
    let limit = max(full_dim - vec2i(1), vec2i(0));
    let base_px = clamp(vec2i(uv * vec2f(full_dim)), vec2i(0), limit);

    // Take MIN of 2x2 reversed-Z depth taps (farthest background) so sky pixels adjacent
    // to thin poles, power lines, and branches keep full vortex radiance with zero halos.
    let d00 = textureLoad(post_depth, base_px, 0);
    let d10 = textureLoad(post_depth, min(base_px + vec2i(1, 0), limit), 0);
    let d01 = textureLoad(post_depth, min(base_px + vec2i(0, 1), limit), 0);
    let d11 = textureLoad(post_depth, min(base_px + vec2i(1, 1), limit), 0);
    let d_far = min(min(d00, d10), min(d01, d11));

    let m = transpose(exact_globals.view_proj);
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = vortex_point(m, ndc, 1.0);
    let far = vortex_point(m, ndc, 0.0);
    let ro = near.xyz / max(abs(near.w), 1e-6) * select(1.0, -1.0, near.w < 0.0);
    let rd = normalize(far.xyz * near.w - near.xyz * far.w);

    var scene_dist = 1e6;
    if (d_far > 1e-5) {
        let hit = vortex_point(m, ndc, d_far);
        let wp = hit.xyz / max(abs(hit.w), 1e-6) * select(1.0, -1.0, hit.w < 0.0);
        scene_dist = length(wp - ro);
    }

    return vortex_march(ro, rd, scene_dist, floor(in.position.xy), p);
}

@fragment
fn vortex_composite(in: VortexVertex) -> @location(0) vec4f {
    let raw = post_payloads[in.payload];
    let p = vortex_params(in.payload);
    let full_dim = vec2i(textureDimensions(post_colour));
    let limit = max(full_dim - vec2i(1), vec2i(0));
    let px = clamp(vec2i(in.position.xy), vec2i(0), limit);
    let sampled = textureLoad(post_colour, px, 0);
    let lin = select(sampled.rgb, post_srgb_to_linear(sampled.rgb), raw.stepped.y != 0u);

    if (p[7].w <= 0.5 || p[2].w <= 0.0) {
        return vec4f(select(lin, post_linear_to_srgb(lin), raw.stepped.z != 0u), sampled.a);
    }

    let depth = textureLoad(post_depth, px, 0);
    let uv = clamp(in.uv, vec2f(0.0), vec2f(1.0));
    let m = transpose(exact_globals.view_proj);
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = vortex_point(m, ndc, 1.0);
    let far = vortex_point(m, ndc, 0.0);
    let ro = near.xyz / max(abs(near.w), 1e-6) * select(1.0, -1.0, near.w < 0.0);
    let rd = normalize(far.xyz * near.w - near.xyz * far.w);

    let origin = p[0].xyz;
    let bound_r = max(max(p[1].x + p[1].w + 55.0, p[4].w * 1.35), p[6].y * 1.15);
    let bhit = vortex_bound_hit(ro, rd, origin, bound_r, origin.y - 2.0, origin.y + p[1].y * 1.48);

    // Exact full-res foreground occluder mask: any opaque pixel in front of the vortex
    // bounding cylinder receives zero vortex radiance and T = 1.0 (zero edge bleed!).
    var occluded = false;
    if (depth > 1e-5) {
        let hit = vortex_point(m, ndc, depth);
        let wp = hit.xyz / max(abs(hit.w), 1e-6) * select(1.0, -1.0, hit.w < 0.0);
        let scene_dist = length(wp - ro);
        if (bhit.y <= bhit.x || scene_dist <= bhit.x) {
            occluded = true;
        }
    }

    var vol = vec4f(0.0, 0.0, 0.0, 1.0);
    if (!occluded && bhit.y > bhit.x) {
        // Depth-aware 2x2 bilinear textureLoad upsample (filtered: false, Vulkan-safe).
        let half_dim = vec2i(textureDimensions(vortex_half));
        let half_max = max(half_dim - vec2i(1), vec2i(0));
        let fcoord = uv * vec2f(half_dim) - vec2f(0.5);
        let i0 = clamp(vec2i(floor(fcoord)), vec2i(0), half_max);
        let i1 = min(i0 + vec2i(1), half_max);
        let frac = clamp(fcoord - floor(fcoord), vec2f(0.0), vec2f(1.0));

        let c00 = textureLoad(vortex_half, i0, 0);
        let c10 = textureLoad(vortex_half, vec2i(i1.x, i0.y), 0);
        let c01 = textureLoad(vortex_half, vec2i(i0.x, i1.y), 0);
        let c11 = textureLoad(vortex_half, i1, 0);

        let w00 = (1.0 - frac.x) * (1.0 - frac.y);
        let w10 = frac.x * (1.0 - frac.y);
        let w01 = (1.0 - frac.x) * frac.y;
        let w11 = frac.x * frac.y;
        vol = c00 * w00 + c10 * w10 + c01 * w01 + c11 * w11;
    }

    let out_rgb = lin * clamp(vol.a, 0.0, 1.0) + vol.rgb;
    return vec4f(select(out_rgb, post_linear_to_srgb(out_rgb), raw.stepped.z != 0u), sampled.a);
}

@fragment
fn vortex_single(in: VortexVertex) -> @location(0) vec4f {
    let raw = post_payloads[in.payload];
    let p = vortex_params(in.payload);
    let full_dim = vec2i(textureDimensions(post_colour));
    let limit = max(full_dim - vec2i(1), vec2i(0));
    let px = clamp(vec2i(in.position.xy), vec2i(0), limit);
    let sampled = textureLoad(post_colour, px, 0);
    let lin = select(sampled.rgb, post_srgb_to_linear(sampled.rgb), raw.stepped.y != 0u);

    let uv = clamp(in.uv, vec2f(0.0), vec2f(1.0));
    let depth = textureLoad(post_depth, px, 0);
    let m = transpose(exact_globals.view_proj);
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = vortex_point(m, ndc, 1.0);
    let far = vortex_point(m, ndc, 0.0);
    let ro = near.xyz / max(abs(near.w), 1e-6) * select(1.0, -1.0, near.w < 0.0);
    let rd = normalize(far.xyz * near.w - near.xyz * far.w);
    var scene_dist = 1e6;
    if (depth > 1e-5) {
        let hit = vortex_point(m, ndc, depth);
        let wp = hit.xyz / max(abs(hit.w), 1e-6) * select(1.0, -1.0, hit.w < 0.0);
        scene_dist = length(wp - ro);
    }
    let vol = vortex_march(ro, rd, scene_dist, floor(in.position.xy), p);
    let out_rgb = lin * clamp(vol.a, 0.0, 1.0) + vol.rgb;
    return vec4f(select(out_rgb, post_linear_to_srgb(out_rgb), raw.stepped.z != 0u), sampled.a);
}
