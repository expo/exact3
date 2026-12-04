// 6-way directional lit fireball & billowing smoke overlay pass (LLP 1208.007 §2).
// Reads post.depth via textureLoad (no sampler) for smooth volumetric soft-particle fading.

struct PlumeLightData {
    sun_dir_int: vec4f,
    sun_col_fire: vec4f,
    sky: vec4f,
    ground: vec4f,
}

struct PlumePuff {
    pos_rad: vec4f,
    fire_light: vec4f,
    params: vec4f,
    extra: vec4f,
}

@group(1) @binding(0) var<storage, read> plume_lights: array<PlumeLightData>;
@group(1) @binding(1) var<storage, read> plume_puffs: array<PlumePuff>;
@group(2) @binding(0) var plume_depth: texture_depth_2d;

struct PlumeOut {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) world_pos: vec3f,
    @location(2) @interpolate(flat) center_rad: vec4f,
    @location(3) @interpolate(flat) fire_light: vec4f,
    @location(4) @interpolate(flat) params: vec4f,
    @location(5) @interpolate(flat) extra: vec4f,
    @location(6) @interpolate(flat) light_idx: u32,
}

fn plm_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn plm_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        plm_det(a.yzw, b.yzw, c.yzw),
        -plm_det(a.xzw, b.xzw, c.xzw),
        plm_det(a.xyw, b.xyw, c.xyw),
        -plm_det(a.xyz, b.xyz, c.xyz),
    );
}

fn plm_eye(m: mat4x4f) -> vec4f {
    let e = plm_cross4(m[0], m[1], m[3]);
    return select(e, -e, dot(m[2], e) < 0.0);
}

fn plm_world(m: mat4x4f, uv: vec2f, z: f32) -> vec3f {
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let p = plm_cross4(m[0] - ndc.x * m[3], m[1] - ndc.y * m[3], m[2] - z * m[3]);
    let q = select(p, -p, dot(m[3], p) < 0.0);
    return q.xyz / max(abs(q.w), 1e-6) * select(1.0, -1.0, q.w < 0.0);
}

fn plm_hash2(p: vec2f) -> f32 {
    let q = fract(p * vec2f(123.34, 456.21));
    let d = dot(q, q + vec2f(45.32));
    return fract(d * (q.x + q.y));
}

// Fast value noise with analytical 2D gradient (returns vec3f(val, dval/dx, dval/dy)).
fn plm_noise_grad(p: vec2f) -> vec3f {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);

    let a = plm_hash2(i);
    let b = plm_hash2(i + vec2f(1.0, 0.0));
    let c = plm_hash2(i + vec2f(0.0, 1.0));
    let d = plm_hash2(i + vec2f(1.0, 1.0));

    let k0 = a;
    let k1 = b - a;
    let k2 = c - a;
    let k3 = a - b - c + d;

    let val = k0 + k1 * u.x + k2 * u.y + k3 * u.x * u.y;
    let gx = du.x * (k1 + k3 * u.y);
    let gy = du.y * (k2 + k3 * u.x);
    return vec3f(val, gx, gy);
}

@vertex
fn plume_vertex(
    @location(0) corner: vec2f,
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) instance: u32,
) -> PlumeOut {
    var out: PlumeOut;
    out.position = vec4f(0.0, 0.0, 0.0, 1.0);
    out.uv = vec2f(0.0);
    out.world_pos = vec3f(0.0);
    out.center_rad = vec4f(0.0);
    out.fire_light = vec4f(0.0);
    out.params = vec4f(0.0);
    out.extra = vec4f(0.0);
    out.light_idx = 0u;

    let puff_idx = vid / 4u;
    let puff = plume_puffs[puff_idx];
    let radius = puff.pos_rad.w;
    if (radius <= 0.0001 || puff.params.z <= 0.001) {
        return out;
    }

    let record = exact_record(instance);
    let vp = exact_globals.view_proj;
    let cam_right = normalize(vec3f(vp[0].x, vp[1].x, vp[2].x));
    let cam_up = normalize(vec3f(vp[0].y, vp[1].y, vp[2].y));
    let cam_fwd = normalize(cross(cam_up, cam_right));

    let world = puff.pos_rad.xyz - cam_fwd * (radius * 0.42) + (cam_right * corner.x + cam_up * corner.y) * radius;
    out.position = exact_clip(world);
    out.uv = corner;
    out.world_pos = world;
    out.center_rad = puff.pos_rad;
    out.fire_light = puff.fire_light;
    out.params = puff.params;
    out.extra = puff.extra;
    out.light_idx = record.payload;
    return out;
}

@fragment
fn plume_fragment(in: PlumeOut) -> @location(0) vec4f {
    let r2 = dot(in.uv, in.uv);
    if (r2 >= 1.0) {
        discard;
    }

    let vp = exact_globals.view_proj;
    let m = transpose(vp);
    let cam_right = normalize(vec3f(vp[0].x, vp[1].x, vp[2].x));
    let cam_up = normalize(vec3f(vp[0].y, vp[1].y, vp[2].y));
    let cam_fwd = normalize(cross(cam_up, cam_right));
    let eye = plm_eye(m);
    let safe_eye_w = select(1.0, eye.w, abs(eye.w) > 1e-6);
    let cam_pos = select(in.world_pos - cam_fwd * 500.0, eye.xyz / safe_eye_w, abs(eye.w) > 1e-6);

    let limit = vec2i(exact_globals.viewport) - vec2i(1);
    let px = clamp(vec2i(in.position.xy), vec2i(0), limit);
    let scene_z = textureLoad(plume_depth, px, 0);

    let sphere_z = sqrt(max(1.0 - r2, 0.0));
    let radius = max(in.center_rad.w, 0.01);
    let dz = sphere_z * radius;
    var depth_fade = 1.0;
    if (scene_z > 1e-5) {
        let screen_uv = in.position.xy / max(exact_globals.viewport, vec2f(1.0));
        let scene_world = plm_world(m, screen_uv, scene_z);
        let dist_scene = dot(scene_world - cam_pos, cam_fwd);
        let dist_center = dot(in.center_rad.xyz - cam_pos, cam_fwd);
        let penetration = dist_scene - (dist_center - dz);
        depth_fade = smoothstep(0.0, max(dz * 1.4, 0.12), penetration);
        if (depth_fade <= 0.003) {
            discard;
        }
    }

    let light = plume_lights[in.light_idx];
    let age_u = in.params.x;
    let temp = in.params.y;
    let opacity = in.params.z;
    let rot = in.params.w;
    let seed = in.extra.x;
    let kind = u32(in.extra.y + 0.5);
    let density_gain = in.extra.z;
    let intensity_scale = in.extra.w;

    // Kind 3: hot incandescent spark / ember streak.
    if (kind == 3u) {
        let spark_core = exp(-r2 * 5.2) * (1.0 - smoothstep(0.1, 1.0, r2));
        let alpha = clamp(spark_core * opacity * depth_fade, 0.0, 1.0);
        if (alpha <= 0.004) {
            discard;
        }
        let col = mix(vec3f(1.0, 0.36, 0.05), vec3f(1.0, 0.92, 0.65), spark_core);
        let lum = light.sun_col_fire.w * 0.72 * intensity_scale;
        return vec4f(min(col * lum, vec3f(60000.0)), alpha);
    }

    // Rotate billboard UVs for turbulent FBM while keeping sphere normals camera-aligned.
    let cr = cos(rot);
    let sr = sin(rot);
    let ruv = vec2f(in.uv.x * cr - in.uv.y * sr, in.uv.x * sr + in.uv.y * cr);
    let seed_off = vec2f(seed * 17.3, seed * 29.1);
    let p_base = ruv * 3.1 + seed_off + vec2f(0.0, -age_u * 1.35);

    // Three octaves of domain-warped noise with analytical gradients: billows a
    // few to a puff, and curls on them.
    let n1 = plm_noise_grad(p_base);
    let p_warp = p_base * 2.08 + n1.yz * 0.42 + vec2f(age_u * 0.65, -age_u * 1.15);
    let n2 = plm_noise_grad(p_warp);
    let n3 = plm_noise_grad(p_warp * 2.31 + n2.yz * 0.3 + vec2f(-age_u * 0.9, age_u * 0.4));
    let fbm = clamp(n1.x * 0.52 + n2.x * 0.31 + n3.x * 0.17, 0.0, 1.0);
    let grad_rot = n1.yz * 0.45 + n2.yz * 0.35 + n3.yz * 0.2;
    let grad = vec2f(grad_rot.x * cr + grad_rot.y * sr, -grad_rot.x * sr + grad_rot.y * cr);

    // Billowy cloud silhouette mask.
    let edge = 1.0 - smoothstep(0.16, 1.0, r2 + (0.48 - fbm) * 0.44);
    let alpha = clamp(edge * opacity * density_gain * depth_fade, 0.0, 0.9);
    if (alpha <= 0.035) {
        discard;
    }

    // Analytical 6-way spherical billboard normal in world space.
    let n_local = normalize(vec3f(in.uv.x + grad.x * 0.55, in.uv.y + grad.y * 0.55, sphere_z));
    let normal = normalize(cam_right * n_local.x + cam_up * n_local.y - cam_fwd * n_local.z);
    let surf_world = in.center_rad.xyz + (cam_right * in.uv.x + cam_up * in.uv.y - cam_fwd * sphere_z) * radius;

    let view_dir = normalize(cam_pos - surf_world);
    let sun_dir = normalize(-light.sun_dir_int.xyz);
    let thickness = clamp(sphere_z * (0.62 + 0.68 * fbm), 0.0, 1.0);

    // Wrap diffuse sun lighting + Henyey-Greenstein forward scattering silver lining.
    let ndl = clamp((dot(normal, sun_dir) + 0.45) / 1.45, 0.0, 1.0);
    let cos_theta = dot(-view_dir, sun_dir);
    let g = 0.52;
    let hg_den = max(1.0 + g * g - 2.0 * g * cos_theta, 0.08);
    let hg = (1.0 - g * g) / (12.5663706 * hg_den * sqrt(hg_den));
    let sun_scatter = light.sun_col_fire.rgb * light.sun_dir_int.w
        * (0.24 * ndl * (1.0 - 0.38 * thickness) + 0.44 * min(hg, 2.4) * (1.0 - 0.62 * thickness));

    // Sky/ground hemisphere ambient.
    let hemi = mix(light.ground.rgb, light.sky.rgb, 0.5 + 0.5 * normal.y);

    // Internal decaying central fireball point light illuminating surrounding smoke.
    let to_fire = in.fire_light.xyz - surf_world;
    let fire_dist = length(to_fire);
    let fire_dir = to_fire / max(fire_dist, 0.05);
    let fire_wrap = clamp((dot(normal, fire_dir) + 0.58) / 1.58, 0.0, 1.0);
    let fire_atten = 1.0 / (1.0 + fire_dist * fire_dist * 0.42);
    let internal_fire = vec3f(1.0, 0.42, 0.08) * in.fire_light.w * fire_wrap * fire_atten
        * (0.52 + 0.48 * (1.0 - thickness));

    // Dark curling soot for smoke column vs warm ochre dust for ground shock ring.
    let soot_albedo = select(vec3f(0.16, 0.148, 0.135), vec3f(0.26, 0.21, 0.155), kind == 2u);
    let lit_smoke = soot_albedo * (sun_scatter + hemi) + internal_fire * 0.48;

    // Blackbody emissive fireball core: 45,000 cd/m^2 white-yellow -> fiery orange -> crimson.
    // The billows set the temperature as much as the puff does, so the fireball
    // is orange with dark-red crevices and white only at its hottest knots.
    let eff_t = clamp(temp * (0.38 + 1.05 * fbm * fbm) * (0.48 + 0.52 * sphere_z), 0.0, 1.35);
    let warm = mix(vec3f(0.88, 0.14, 0.015), vec3f(1.0, 0.52, 0.10), smoothstep(0.2, 0.8, eff_t));
    let bb_col = mix(warm, vec3f(1.0, 0.92, 0.72), smoothstep(0.9, 1.25, eff_t));
    let bb_mask = smoothstep(0.06, 0.24, eff_t);
    let fire_emissive = bb_col * light.sun_col_fire.w * intensity_scale * (eff_t * eff_t * 0.6) * bb_mask;

    let final_rgb = min(lit_smoke + fire_emissive, vec3f(60000.0));
    return vec4f(final_rgb, alpha);
}
