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

// Parameter slots are read in place through `post_value(payload, stepped, slot)`
// so tiled GPU compilers keep no local aggregate array in scratch memory.

fn vortex_px_jitter(px: vec2f) -> f32 {
    return fract(0.5 + 0.754877666 * px.x + 0.569840291 * px.y);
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
    var a = 0.52;
    var q = p;
    for (var i = 0; i < 5; i++) {
        v += a * vortex_noise3(q);
        q = vec3f(
            q.x * 1.66 - q.z * 1.22,
            q.y * 2.05 + 5.7,
            q.x * 1.22 + q.z * 1.66,
        ) + vec3f(11.3, 7.9, 17.4);
        a *= 0.49;
    }
    return v;
}

fn vortex_billow3(p: vec3f) -> f32 {
    var v = 0.0;
    var a = 0.54;
    var q = p;
    for (var i = 0; i < 4; i++) {
        let n = 1.0 - abs(vortex_noise3(q) * 2.0 - 1.0);
        v += a * (n * n);
        q = vec3f(q.x * 1.72 - q.z * 1.15, q.y * 2.08 + 3.1, q.x * 1.15 + q.z * 1.72) + vec3f(6.7, 2.3, 12.1);
        a *= 0.46;
    }
    return v;
}

fn vortex_hg(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (12.5663706 * pow(max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4), 1.5));
}

fn vortex_bound_radius(payload: u32, stepped: u32) -> f32 {
    let p1 = post_value(payload, stepped, 1u);
    let top_r = p1.x;
    let sway_amp = p1.w;
    let dust_r = post_value(payload, stepped, 4u).w;
    let wall_r = post_value(payload, stepped, 6u).y;
    return max(max(top_r + sway_amp + 26.0, dust_r * 1.16), wall_r * 1.05);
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
    // Powerful sinuous supercell funnel leaning slightly left toward upper mesocyclone!
    let bend_x = -sin(y_norm * 3.14159265 * 0.88) * sway_amp * (0.22 + 0.78 * y_norm)
        + sin(y_norm * 5.0 - time_s * 0.42) * sway_amp * 0.14 * y_norm;
    let bend_z = cos(y_norm * 3.6 - time_s * 0.35) * sway_amp * 0.14 * y_norm;
    return vec2f(bend_x, bend_z);
}

// Evaluates `(total_density, dust_fraction, wall_fraction)` at world point `pos`.
fn vortex_sample(pos: vec3f, payload: u32, stepped: u32, time_s: f32) -> vec3f {
    let p0 = post_value(payload, stepped, 0u);
    let p1 = post_value(payload, stepped, 1u);
    let origin = p0.xyz;
    let base_r = max(p0.w, 1.0);
    let top_r = max(p1.x, base_r);
    let height = max(p1.y, 10.0);
    let twist = p1.z;
    let sway_amp = p1.w;
    let base_density = max(post_value(payload, stepped, 2u).w, 0.0);
    let dust_r = max(post_value(payload, stepped, 4u).w, 1.0);
    let dust_h = max(post_value(payload, stepped, 5u).w, 1.0);
    let p6 = post_value(payload, stepped, 6u);
    let wall_h = p6.x;
    let wall_r = max(p6.y, top_r);

    let y = pos.y - origin.y;
    if (y < -4.0 || y > height * 1.48) {
        return vec3f(0.0);
    }
    let y_norm = clamp(y / height, 0.0, 1.38);
    let spine = vortex_spine_xz(min(y_norm, 1.0), sway_amp, time_s);
    let rel = pos.xz - (origin.xz + spine);
    let dist = length(rel);
    let ang = atan2(rel.y, rel.x);

    // Helical spinning coordinates for dramatic sculpted cauliflower cloud rolls & diagonal vortex ribs!
    let spin = time_s * 0.75;
    let helix_ang = ang + y_norm * twist - spin;
    let swirl_p = vec3f(
        cos(helix_ang) * (dist * 0.082),
        y * 0.064 - time_s * 0.24,
        sin(helix_ang) * (dist * 0.082),
    );
    let billow = vortex_billow3(swirl_p * 1.15 + vec3f(0.0, y_norm * 2.2, 0.0));
    let fbm = vortex_fbm3(swirl_p * 1.85 + vec3f(4.2, -time_s * 0.18, 9.1));
    let fine_wisps = vortex_noise3(swirl_p * 4.5 + vec3f(time_s * 0.3, -y * 0.12, 2.7));
    let ribs = 0.5 + 0.5 * sin(helix_ang * 2.5 + billow * 4.8 + y_norm * 11.5);

    // Iconic supercell profile: dark wide grounding base, muscular tapering mid-column,
    // billowing dramatic flare upward into the parent mesocyclone wall cloud!
    let flare = pow(clamp(y_norm, 0.0, 1.0), 1.65);
    let base_flare = exp(-y_norm * 8.5) * (base_r * 0.42);
    let upper_flare = pow(max(y_norm - 0.54, 0.0) / 0.46, 2.1) * (wall_r * 0.44);
    let puff_disp = (billow - 0.42) * mix(8.5, 22.0, flare) + (fbm - 0.5) * mix(5.5, 14.0, flare);
    let funnel_r = mix(base_r, top_r, flare) + base_flare + upper_flare + puff_disp;

    // Dense solid turbulent storm core + ragged backlit swirling cauliflower outer clouds!
    let core_solid = 1.0 - smoothstep(funnel_r * 0.46, funnel_r * 0.94, dist);
    let outer_billows = (1.0 - smoothstep(funnel_r * 0.72, funnel_r * 1.28, dist))
        * smoothstep(0.32, 0.84, billow * 0.7 + fine_wisps * 0.3);
    // Keep dense ALL THE WAY down into the road horizon (`y >= -4`) so the base is dark & massive!
    let funnel_v_env = smoothstep(-4.0, 0.5, y) * smoothstep(height * 1.42, height * 0.90, y);
    let funnel_d = (core_solid * (1.05 + 0.60 * billow) + outer_billows * 0.75)
        * (0.76 + 0.44 * ribs)
        * funnel_v_env;

    // Sculpted overhead mesocyclone wall cloud seamlessly tying the funnel into the sky deck.
    let wall_rel = pos.xz - (origin.xz + vortex_spine_xz(0.95, sway_amp, time_s));
    let wall_dist = length(wall_rel);
    let wall_p = vec3f(wall_rel.x * 0.026 - time_s * 0.05, y * 0.042, wall_rel.y * 0.026 + time_s * 0.03);
    let wall_b = vortex_billow3(wall_p);
    let wall_r_eff = wall_r * (0.68 + 0.48 * wall_b);
    let wall_rad_env = 1.0 - smoothstep(wall_r_eff * 0.28, wall_r_eff, wall_dist);
    let wall_v_env = smoothstep(wall_h - 22.0, wall_h + 18.0, y) * smoothstep(height * 1.46, wall_h + 44.0, y);
    let wall_d = wall_rad_env * wall_v_env * (0.58 + 0.95 * wall_b) * 0.82;

    // Wide churning dark-brown & warm-ochre ground debris/dust collar hugging the horizon!
    let dust_rel = pos.xz - origin.xz;
    let dust_dist = length(dust_rel);
    let dust_ang = atan2(dust_rel.y, dust_rel.x) - time_s * 0.65;
    let dust_p = vec3f(cos(dust_ang) * dust_dist * 0.062, y * 0.095 - time_s * 0.28, sin(dust_ang) * dust_dist * 0.062);
    let dust_b = vortex_billow3(dust_p);
    let dust_r_eff = dust_r * (0.72 + 0.48 * dust_b) * (1.0 - clamp(y / dust_h, 0.0, 1.0) * 0.48);
    let dust_rad_env = 1.0 - smoothstep(dust_r_eff * 0.25, dust_r_eff, dust_dist);
    let dust_v_env = smoothstep(-3.0, 1.0, y) * smoothstep(dust_h * 1.18, dust_h * 0.14, y);
    let dust_d = dust_rad_env * dust_v_env * (0.55 + 0.95 * dust_b) * 0.95;

    let total = (funnel_d + wall_d + dust_d) * base_density;
    if (total <= 1e-6) {
        return vec3f(0.0);
    }
    let inv_sum = 1.0 / max(funnel_d + wall_d + dust_d, 1e-5);
    return vec3f(total, dust_d * inv_sum, wall_d * inv_sum);
}

fn vortex_march(ro: vec3f, rd: vec3f, scene_dist: f32, px_f: vec2f, payload: u32, stepped: u32) -> vec4f {
    let p2 = post_value(payload, stepped, 2u);
    let p7 = post_value(payload, stepped, 7u);
    if (p7.w <= 0.5 || p2.w <= 0.0) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let p0 = post_value(payload, stepped, 0u);
    let origin = p0.xyz;
    let height = post_value(payload, stepped, 1u).y;
    let bound_r = vortex_bound_radius(payload, stepped);

    let hit = vortex_bound_hit(ro, rd, origin, bound_r, origin.y - 4.0, origin.y + height * 1.48);
    if (hit.y <= hit.x || hit.x >= scene_dist) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let t_start = max(hit.x, 0.1);
    let t_end = min(hit.y, scene_dist);
    if (t_end <= t_start + 0.05) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }

    let sun_raw = p2.xyz;
    let sun_dir = normalize(sun_raw + vec3f(0.0, select(0.0, 1.0, dot(sun_raw, sun_raw) < 1e-8), 0.0));
    let p3 = post_value(payload, stepped, 3u);
    let sun_rgb = max(p3.xyz, vec3f(0.0));
    let silver = max(p3.w, 0.0);
    let core_rgb = max(post_value(payload, stepped, 4u).xyz, vec3f(0.0));
    let dust_rgb = max(post_value(payload, stepped, 5u).xyz, vec3f(0.0));
    let p6 = post_value(payload, stepped, 6u);
    let haze_density = max(p6.z, 0.0);
    let tick_hz = max(p6.w, 1.0);
    let haze_rgb = max(p7.xyz, vec3f(0.0));
    let time_s = (f32(exact_globals.time.x) + f32(exact_globals.time.z) / 256.0) / tick_hz;

    let steps = 72;
    let dt = (t_end - t_start) / f32(steps);
    let jitter = vortex_px_jitter(px_f);
    let cos_theta = dot(rd, sun_dir);
    let hg = mix(0.22 + vortex_hg(cos_theta, -0.25) * 0.50, vortex_hg(cos_theta, 0.68) * silver * 2.2, 0.58);

    var trans = 1.0;
    var scatter = vec3f(0.0);
    let sun_step = max(p0.w * 0.55, 7.0);

    for (var i = 0; i < steps; i++) {
        if (trans < 0.008) {
            break;
        }
        let t = t_start + (f32(i) + jitter) * dt;
        let pos = ro + rd * t;
        let smp = vortex_sample(pos, payload, stepped, time_s);
        let dens = smp.x;
        if (dens > 1e-5) {
            let dust_w = smp.y;
            let wall_w = smp.z;

            // 4-step sun optical-depth self-shadowing + crisp finite-diff billowing relief!
            var tau_sun = 0.0;
            let d_sun1 = vortex_sample(pos + sun_dir * (sun_step * 0.28), payload, stepped, time_s).x;
            tau_sun += d_sun1 * (sun_step * 0.32);
            for (var j = 1; j <= 3; j++) {
                let sp = pos + sun_dir * (sun_step * f32(j) * 0.72);
                tau_sun += vortex_sample(sp, payload, stepped, time_s).x * (sun_step * 0.72);
            }
            let sun_trans = exp(-tau_sun * 2.95);
            let multi = 0.12 * exp(-tau_sun * 0.52);
            let slope_lit = clamp((dens - d_sun1) / max(dens, 1e-4) * 1.65 + 0.30, 0.0, 1.45);
            let powder = mix(0.24, 1.0, 1.0 - exp(-dens * dt * 3.0));

            let y_frac = clamp((pos.y - origin.y) / max(height, 1.0), 0.0, 1.0);
            // Deep ominous dark charcoal-umber funnel core vs turbulent dusty base!
            let core_shade = mix(core_rgb * 0.65, core_rgb * 1.08, y_frac);
            let ambient_col = mix(
                mix(core_shade, dust_rgb * 0.45, dust_w),
                core_rgb * 1.15,
                wall_w * 0.40,
            );
            let lit_direct = sun_rgb * ((sun_trans * powder * slope_lit + multi) * hg * mix(1.0, 1.22, dust_w));
            let right_fill = vec3f(core_rgb.x * 0.5, core_rgb.y * 0.65, core_rgb.z * 0.95) * (0.24 * (1.0 - sun_trans));
            var col = ambient_col + lit_direct + right_fill;

            if (haze_density > 1e-6) {
                let fog_t = clamp(1.0 - exp(-haze_density * t * exp(-max(pos.y, 0.0) * 0.012)), 0.0, 0.22);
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
    let stepped = post_payloads[in.payload].stepped.x;
    if (post_value(in.payload, stepped, 7u).w <= 0.5 || post_value(in.payload, stepped, 2u).w <= 0.0) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let uv = clamp(in.uv, vec2f(0.0), vec2f(1.0));
    let full_dim = vec2i(textureDimensions(post_depth));
    let limit = max(full_dim - vec2i(1), vec2i(0));
    let base_px = clamp(vec2i(uv * vec2f(full_dim)), vec2i(0), limit);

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

    return vortex_march(ro, rd, scene_dist, floor(in.position.xy), in.payload, stepped);
}

@fragment
fn vortex_composite(in: VortexVertex) -> @location(0) vec4f {
    let stepped = post_payloads[in.payload].stepped;
    let full_dim = vec2i(textureDimensions(post_colour));
    let limit = max(full_dim - vec2i(1), vec2i(0));
    let px = clamp(vec2i(in.position.xy), vec2i(0), limit);
    let sampled = textureLoad(post_colour, px, 0);
    let lin = select(sampled.rgb, post_srgb_to_linear(sampled.rgb), stepped.y != 0u);

    if (post_value(in.payload, stepped.x, 7u).w <= 0.5 || post_value(in.payload, stepped.x, 2u).w <= 0.0) {
        return vec4f(select(lin, post_linear_to_srgb(lin), stepped.z != 0u), sampled.a);
    }

    let depth = textureLoad(post_depth, px, 0);
    let uv = clamp(in.uv, vec2f(0.0), vec2f(1.0));
    let m = transpose(exact_globals.view_proj);
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = vortex_point(m, ndc, 1.0);
    let far = vortex_point(m, ndc, 0.0);
    let ro = near.xyz / max(abs(near.w), 1e-6) * select(1.0, -1.0, near.w < 0.0);
    let rd = normalize(far.xyz * near.w - near.xyz * far.w);

    let origin = post_value(in.payload, stepped.x, 0u).xyz;
    let bound_r = vortex_bound_radius(in.payload, stepped.x);
    let bhit = vortex_bound_hit(ro, rd, origin, bound_r, origin.y - 4.0, origin.y + post_value(in.payload, stepped.x, 1u).y * 1.48);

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
        let half_dim = vec2i(textureDimensions(vortex_half));
        let half_max = max(half_dim - vec2i(1), vec2i(0));
        let fcoord = uv * vec2f(half_dim) - vec2f(0.5);
        let ic = clamp(vec2i(round(fcoord)), vec2i(0), half_max);
        // Smooth 3x3 Gaussian reconstruction filter on half-res volumetric scatter/transmittance
        // removes all sub-pixel raymarch noise while full-res `occluded` keeps foreground edges crisp!
        var acc = vec4f(0.0);
        var wsum = 0.0;
        let sub = fcoord - vec2f(ic);
        for (var oy = -1; oy <= 1; oy++) {
            for (var ox = -1; ox <= 1; ox++) {
                let sp = clamp(ic + vec2i(ox, oy), vec2i(0), half_max);
                let delta = vec2f(f32(ox), f32(oy)) - sub;
                let w = exp(-dot(delta, delta) * 0.68);
                acc += textureLoad(vortex_half, sp, 0) * w;
                wsum += w;
            }
        }
        vol = acc / max(wsum, 1e-5);
    }

    let out_rgb = lin * clamp(vol.a, 0.0, 1.0) + vol.rgb;
    return vec4f(select(out_rgb, post_linear_to_srgb(out_rgb), stepped.z != 0u), sampled.a);
}

@fragment
fn vortex_single(in: VortexVertex) -> @location(0) vec4f {
    let stepped = post_payloads[in.payload].stepped;
    let full_dim = vec2i(textureDimensions(post_colour));
    let limit = max(full_dim - vec2i(1), vec2i(0));
    let px = clamp(vec2i(in.position.xy), vec2i(0), limit);
    let sampled = textureLoad(post_colour, px, 0);
    let lin = select(sampled.rgb, post_srgb_to_linear(sampled.rgb), stepped.y != 0u);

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
    let vol = vortex_march(ro, rd, scene_dist, floor(in.position.xy), in.payload, stepped.x);
    let out_rgb = lin * clamp(vol.a, 0.0, 1.0) + vol.rgb;
    return vec4f(select(out_rgb, post_linear_to_srgb(out_rgb), stepped.z != 0u), sampled.a);
}
