const FOG_PI: f32 = 3.14159265;
const FOG_MAX: f32 = 60000.0;

fn fog_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn fog_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        fog_det(a.yzw, b.yzw, c.yzw),
        -fog_det(a.xzw, b.xzw, c.xzw),
        fog_det(a.xyw, b.xyw, c.xyw),
        -fog_det(a.xyz, b.xyz, c.xyz),
    );
}

fn fog_point(m: mat4x4f, nx: f32, ny: f32, nz: f32) -> vec4f {
    let fp = fog_cross4(m[0] - nx * m[3], m[1] - ny * m[3], m[2] - nz * m[3]);
    return select(fp, -fp, dot(m[3], fp) < 0.0);
}

fn fog_eye(m: mat4x4f) -> vec4f {
    let fe = fog_cross4(m[0], m[1], m[3]);
    return select(fe, -fe, dot(m[2], fe) < 0.0);
}

fn fog_world(m: mat4x4f, uv: vec2f, z: f32) -> vec3f {
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let q = fog_point(m, ndc.x, ndc.y, z);
    return q.xyz / max(abs(q.w), 1e-6) * select(1.0, -1.0, q.w < 0.0);
}

fn fog_hg(cos_theta: f32, g: f32) -> f32 {
    let gg = clamp(g, 0.0, 0.96);
    let g2 = gg * gg;
    let denom = max(1.0 + g2 - 2.0 * gg * cos_theta, 0.006);
    return (1.0 - g2) / (4.0 * FOG_PI * pow(denom, 1.5));
}

fn fog_stars(dir: vec3f, star_strength: f32, sun_y: f32, tod: f32) -> vec3f {
    if (star_strength <= 0.001 || sun_y >= -0.02 || dir.y <= 0.0) {
        return vec3f(0.0);
    }
    let grid = dir * 165.0;
    let cell = floor(grid);
    let h = fract(sin(vec3f(
        dot(cell, vec3f(127.1, 311.7, 74.7)),
        dot(cell, vec3f(269.5, 183.3, 246.1)),
        dot(cell, vec3f(113.5, 271.9, 124.6)),
    )) * 43758.5453);
    let star_dir = normalize(cell + vec3f(0.18) + h * 0.64);
    let angular = length(dir - star_dir) * 165.0;
    let seed = fract(h.x * 17.3 + h.y * 41.7 + h.z * 13.1);
    let disc = (1.0 - smoothstep(0.03, 0.22, angular)) * step(0.955, seed);
    let twinkle = 0.68 + 0.32 * sin(tod * 6.2831853 + seed * 62.83185);
    let vis = (1.0 - smoothstep(-0.14, -0.02, sun_y)) * smoothstep(0.0, 0.22, dir.y);
    let tint = mix(vec3f(0.78, 0.88, 1.0), vec3f(1.0, 0.92, 0.8), fract(seed * 7.13));
    return tint * disc * twinkle * star_strength * vis * 1.8;
}

fn fog_cloud_hash(p: vec2f) -> f32 {
    let q = fract(p * vec2f(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}

fn fog_cloud_noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = fog_cloud_hash(i);
    let b = fog_cloud_hash(i + vec2f(1.0, 0.0));
    let c = fog_cloud_hash(i + vec2f(0.0, 1.0));
    let d = fog_cloud_hash(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Billowed octaves: each folds its noise about one half, so edges round into
// heaped cells instead of dissolving into haze.
fn fog_cloud_fbm(p: vec2f, octaves: i32) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var q = p;
    for (var i = 0; i < octaves; i++) {
        let n = fog_cloud_noise(q);
        sum += amp * mix(n, 1.0 - abs(2.0 * n - 1.0), 0.55);
        q = vec2f(q.x * 1.6 - q.y * 1.2, q.x * 1.2 + q.y * 1.6) + vec2f(1.7, 9.2);
        amp *= 0.5;
    }
    return sum;
}

fn fog_cloud_density(uv: vec2f, cover: f32, octaves: i32) -> f32 {
    let warp = vec2f(
        fog_cloud_noise(uv * 0.35 + vec2f(3.1, 7.7)),
        fog_cloud_noise(uv * 0.35 + vec2f(8.3, 2.9)),
    );
    // Banks: a slow field raises and lowers the cover so cells gather in ranks
    // with clear sky between them.
    let bank = fog_cloud_noise(uv * 0.16 + vec2f(5.0, 1.3));
    let local = clamp(cover + (bank - 0.5) * 0.55, 0.0, 1.0);
    let n = fog_cloud_fbm(uv + (warp - 0.5) * 1.3, octaves);
    let edge = 1.0 - local;
    return smoothstep(edge * 0.82, edge * 0.82 + 0.26, n);
}

// A cumulus slab above the eye, marched from its base to its top: a cell's
// coverage is how high its column reaches, so seen near the horizon the heaps
// stand up instead of smearing flat. Each step is lit by the sun through the
// columns toward it, brighter toward the crowns. Returns colour and cover.
fn fog_clouds(
    dir: vec3f,
    sun_dir: vec3f,
    sun_col: vec3f,
    sun_int: f32,
    zenith: vec3f,
    horizon: vec3f,
    mie_g: f32,
    clouds: vec3f,
) -> vec4f {
    let cover = clouds.x;
    if (cover <= 1e-3 || dir.y <= 0.0) {
        return vec4f(0.0);
    }
    let scale = max(clouds.y, 0.05);
    let drift = vec2f(clouds.z, clouds.z * 0.37);
    // Lifted so far cells near the horizon do not crush into thin bands.
    let lift = dir.y + 0.14;
    let sun_flat = sun_dir.xz;
    let sun_len = length(sun_flat);
    let toward = select(vec2f(0.0, -1.0), sun_flat / max(sun_len, 1e-4), sun_len > 1e-3);
    let day = smoothstep(-0.12, 0.10, sun_dir.y);
    let sun_dot = clamp(dot(dir, sun_dir), -1.0, 1.0);
    let forward = fog_hg(sun_dot, clamp(mie_g, 0.0, 0.8));
    let base_sky = mix(horizon, zenith, 0.4);
    let shade = base_sky * 0.5 + vec3f(0.012, 0.016, 0.026);
    let sunlight = sun_col * sun_int * day;

    var rgb = vec3f(0.0);
    var alpha = 0.0;
    let steps = 8;
    // The march starts at a fraction of a step that wanders smoothly across
    // the sky, so the slab's layers blend instead of banding, without grain.
    let jitter = fog_cloud_noise(dir.xz / lift * scale * 9.0 + vec2f(dir.y * 40.0, 0.0));
    for (var i = 0; i < steps; i++) {
        let h = (f32(i) + jitter) / f32(steps);
        // The slab spans 1.0 to 2.2 of its base height.
        let uv = dir.xz / lift * (1.0 + 1.2 * h) * scale + drift;
        let column = fog_cloud_density(uv, cover, 5);
        let occupied = smoothstep(0.1 + h * 0.75, 0.24 + h * 0.75, column);
        if (occupied <= 1e-3) {
            continue;
        }
        let ahead = fog_cloud_density(uv + toward * (0.14 + 0.1 * h), cover, 3);
        let through = exp(-max(ahead - h * 0.7, 0.0) * 3.2);
        let crown = pow(h, 0.6);
        let edge = 1.0 - smoothstep(0.0, 0.35, column - 0.1 - h * 0.75);
        let lit = sunlight * (0.62 * through * (0.2 + 0.8 * crown * crown) + 0.24 * forward * edge * through);
        let c = shade * (0.55 + 0.45 * crown) + lit;
        let a = occupied * 0.5;
        rgb += (1.0 - alpha) * a * c;
        alpha += (1.0 - alpha) * a;
    }
    if (alpha <= 1e-4) {
        return vec4f(0.0);
    }
    rgb = rgb / alpha;
    // Far cells sink into the horizon's haze.
    let haze = exp(-dir.y * 7.0);
    rgb = mix(rgb, horizon, haze * 0.55);
    return vec4f(rgb, alpha * smoothstep(0.0, 0.06, dir.y));
}

fn fog_sky(
    dir: vec3f,
    sun_dir: vec3f,
    sun_col: vec3f,
    sun_int: f32,
    disc_rad: f32,
    zenith: vec3f,
    horizon: vec3f,
    ground: vec3f,
    mie_g: f32,
    warmth: f32,
    stars: f32,
    h_pow: f32,
    tod: f32,
    clouds: vec3f,
) -> vec3f {
    let up_t = pow(clamp(dir.y, 0.0, 1.0), clamp(h_pow, 0.2, 2.0));
    let down_t = pow(clamp(-dir.y, 0.0, 1.0), 0.55);
    var sky = select(
        mix(horizon, ground, down_t),
        mix(horizon, zenith, up_t),
        dir.y >= 0.0,
    );

    let sun_dot = clamp(dot(dir, sun_dir), -1.0, 1.0);
    let band = exp(-abs(dir.y) * 5.2);
    let az_align = pow(max(sun_dot, 0.0) * 0.5 + 0.5, 2.5);
    let sunset_tint = sun_col * vec3f(1.25, 0.62, 0.3);
    sky += sunset_tint * max(warmth, 0.0) * band * az_align * 0.45;

    let day_vis = smoothstep(-0.18, 0.14, sun_dir.y);
    let hg = fog_hg(sun_dot, mie_g);
    sky += sun_col * sun_int * hg * 0.14 * day_vis;

    let r = clamp(disc_rad, 0.003, 0.5);
    let disc = smoothstep(cos(r * 2.4), cos(r), sun_dot);
    let above = smoothstep(-0.04, 0.03, dir.y) * smoothstep(-0.05, 0.02, sun_dir.y);
    sky += sun_col * sun_int * 2.8 * disc * above;

    sky += fog_stars(dir, stars, sun_dir.y, tod);
    let cloud = fog_clouds(dir, sun_dir, sun_col, sun_int, zenith, horizon, mie_g, clouds);
    sky = mix(sky, cloud.rgb, cloud.a);
    return sky;
}

fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let raw_sun = p[0].xyz;
    let sun_dir = normalize(select(vec3f(0.0, 0.5, -0.866), raw_sun, dot(raw_sun, raw_sun) > 1e-8));
    let sun_int = max(p[0].w, 0.0);
    let sun_col = max(p[1].xyz, vec3f(0.0));
    let disc_rad = max(p[1].w, 0.002);

    let zenith = max(p[2].xyz, vec3f(0.0));
    let density = max(p[2].w, 0.0);
    let horizon = max(p[3].xyz, vec3f(0.0));
    let fog_height = p[3].w;
    let ground = max(p[4].xyz, vec3f(0.0));
    let falloff = max(p[4].w, 0.0);

    let shaft_int = max(p[5].x, 0.0);
    let shaft_decay = clamp(p[5].y, 0.5, 0.99);
    let mie_g = clamp(p[5].z, 0.0, 0.96);
    let max_opacity = clamp(p[5].w, 0.0, 1.0);

    let warmth = max(p[6].x, 0.0);
    let stars = max(p[6].y, 0.0);
    let aerial = max(p[6].z, 0.0);
    let h_pow = max(p[6].w, 0.2);
    let tod = p[7].x;
    let clouds = p[7].yzw;

    let m = transpose(exact_globals.view_proj);
    let ndc = vec2f(point.x * 2.0 - 1.0, 1.0 - point.y * 2.0);
    let near_p = fog_point(m, ndc.x, ndc.y, 1.0);
    let far_p = fog_point(m, ndc.x, ndc.y, 0.0);
    let raw_ray = far_p.xyz * near_p.w - near_p.xyz * far_p.w;
    let ray_dir = normalize(select(vec3f(0.0, 0.0, -1.0), raw_ray, dot(raw_ray, raw_ray) > 1e-12));

    let c_near = fog_point(m, 0.0, 0.0, 1.0);
    let c_far = fog_point(m, 0.0, 0.0, 0.0);
    let c_raw = c_far.xyz * c_near.w - c_near.xyz * c_far.w;
    let view_fwd = normalize(select(vec3f(0.0, 0.0, -1.0), c_raw, dot(c_raw, c_raw) > 1e-12));

    let e = fog_eye(m);
    let eye_pos = select(
        near_p.xyz / max(abs(near_p.w), 1e-6) * select(1.0, -1.0, near_p.w < 0.0),
        e.xyz / max(e.w, 1e-6),
        e.w > 1e-5,
    );

    let sun_dot = clamp(dot(ray_dir, sun_dir), -1.0, 1.0);
    let hg = fog_hg(sun_dot, mie_g);

    var out_rgb = colour.rgb;
    let is_sky = depth.x <= 1e-5;
    // How much of the pixel the view drew. A view that leaves the sky clear
    // (`Solids::leave_sky`) has drawn panes, particles and edges premultiplied over
    // nothing, and the sky is laid under them; one that does not is opaque.
    let cover = clamp(colour.a, 0.0, 1.0);
    let open = 1.0 - cover;
    var surface_dist = 0.0;
    if (!is_sky) {
        surface_dist = distance(fog_world(m, point, depth.x), eye_pos);
    }
    var sky = vec3f(0.0);
    if (is_sky || open > 1e-3) {
        sky = fog_sky(
            ray_dir, sun_dir, sun_col, sun_int, disc_rad,
            zenith, horizon, ground, mie_g, warmth, stars, h_pow, tod, clouds,
        );
    }
    if (is_sky) {
        out_rgb = colour.rgb + open * sky;
    } else if (density > 1e-6 && max_opacity > 1e-5) {
        let world_pos = fog_world(m, point, depth.x);
        let dist = distance(world_pos, eye_pos);
        var optical = density * dist;
        if (falloff > 1e-5) {
            let k = clamp(falloff * (world_pos.y - eye_pos.y), -40.0, 40.0);
            let safe_k = select(1.0, k, abs(k) > 1e-4);
            let spread = select(1.0, (1.0 - exp(-k)) / safe_k, abs(k) > 1e-4);
            let h_base = exp(-clamp(falloff * (eye_pos.y - fog_height), -40.0, 40.0));
            optical = density * h_base * dist * spread;
        }
        let fog_amt = min(1.0 - exp(-max(optical, 0.0)), max_opacity);
        let day_vis = smoothstep(-0.14, 0.14, sun_dir.y);
        let inscatter = horizon
            + sun_col * sun_int * (hg * 0.12 * aerial * day_vis + warmth * 0.18 * pow(max(sun_dot, 0.0), 3.0));
        out_rgb = mix(out_rgb, inscatter * cover, fog_amt);
    }
    if (!is_sky && open > 1e-3) {
        out_rgb += open * sky;
    }

    let facing = max(dot(view_fwd, sun_dir), 0.0);
    let forward_fade = facing * facing;
    if (shaft_int > 1e-4 && forward_fade > 1e-4 && sun_dir.y > -0.06) {
        let sun_clip = exact_globals.view_proj * vec4f(eye_pos + sun_dir * 500.0, 1.0);
        if (sun_clip.w > 1e-3) {
            let sun_ndc = sun_clip.xy / sun_clip.w;
            let sun_uv = vec2f(sun_ndc.x * 0.5 + 0.5, 0.5 - sun_ndc.y * 0.5);
            let delta = sun_uv - point;
            let uv_len = length(delta);
            let march = delta * (min(uv_len, 0.85) / max(uv_len, 1e-5));
            let step_uv = march / 32.0;
            let limit = vec2i(size) - vec2i(1);
            let px = clamp(vec2i(point * size), vec2i(0), limit);
            let ign = fract(52.9829189 * fract(dot(vec2f(px), vec2f(0.06711056, 0.00583715))));
            var tap_uv = point + step_uv * ign;
            var decay = 1.0;
            var shaft_sum = 0.0;
            var weight_sum = 0.0;
            for (var i = 0; i < 32; i++) {
                if (tap_uv.x >= 0.0 && tap_uv.x <= 1.0 && tap_uv.y >= 0.0 && tap_uv.y <= 1.0) {
                    let tap_px = clamp(vec2i(tap_uv * size), vec2i(0), limit);
                    let tap_d = textureLoad(post_depth, tap_px, 0);
                    let open = select(0.0, 1.0, tap_d <= 1e-5);
                    shaft_sum += open * decay;
                    weight_sum += decay;
                }
                decay *= shaft_decay;
                tap_uv += step_uv;
            }
            if (weight_sum > 1e-4) {
                // Squared, so the light reads as beams between the occluders'
                // shadows rather than as a wash over everything open to the sun.
                let open_frac = shaft_sum / weight_sum;
                let shaft = open_frac * open_frac;
                let radial = 1.0 / (1.0 + uv_len * uv_len * 2.5);
                let elev_vis = smoothstep(-0.06, 0.08, sun_dir.y);
                // Shafts are light scattered by the air in front of what the pixel
                // shows: a near wall has little, the sky a whole sightline.
                let air = 1.0 - exp(-surface_dist * 0.045);
                let surface_scale = select(0.38 * air, 0.12, is_sky);
                let shaft_light = sun_col * sun_int * shaft_int * forward_fade * radial * elev_vis * surface_scale * shaft;
                out_rgb += shaft_light;
            }
        }
    }

    return vec4f(min(max(out_rgb, vec3f(0.0)), vec3f(FOG_MAX)), select(colour.a, 1.0, open > 1e-3));
}
