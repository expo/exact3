fn aerial_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn aerial_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        aerial_det(a.yzw, b.yzw, c.yzw),
        -aerial_det(a.xzw, b.xzw, c.xzw),
        aerial_det(a.xyw, b.xyw, c.xyw),
        -aerial_det(a.xyz, b.xyz, c.xyz),
    );
}

fn aerial_point(m: mat4x4f, ndc: vec2f, z: f32) -> vec4f {
    let p = aerial_cross4(m[0] - ndc.x * m[3], m[1] - ndc.y * m[3], m[2] - z * m[3]);
    return select(p, -p, dot(m[3], p) < 0.0);
}

fn aerial_hg(cos_theta: f32, g: f32) -> f32 {
    let gc = clamp(g, -0.95, 0.95);
    let g2 = gc * gc;
    let denom = max(1.0 + g2 - 2.0 * gc * cos_theta, 1e-4);
    return (1.0 - g2) / (12.5663706 * pow(denom, 1.5));
}

fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let density = max(p[2].w, 0.0);
    let shaft_strength = max(p[5].x, 0.0);
    let shaft_samples = clamp(i32(round(p[6].x)), 0, 24);
    if (density <= 0.0 && (shaft_strength <= 0.0 || shaft_samples <= 0)) {
        return colour;
    }

    let m = transpose(exact_globals.view_proj);
    let ndc = vec2f(point.x * 2.0 - 1.0, 1.0 - point.y * 2.0);
    let near = aerial_point(m, ndc, 1.0);
    let far = aerial_point(m, ndc, 0.0);
    let cam_pos = near.xyz / max(abs(near.w), 1e-6) * select(1.0, -1.0, near.w < 0.0);
    let raw_dir = far.xyz * near.w - near.xyz * far.w;
    let rd = normalize(raw_dir + vec3f(0.0, 0.0, select(0.0, 1e-6, dot(raw_dir, raw_dir) < 1e-12)));

    let sun_raw = p[0].xyz;
    let sun_dir = normalize(sun_raw + vec3f(0.0, select(0.0, 1.0, dot(sun_raw, sun_raw) < 1e-8), 0.0));
    let mie_g = p[0].w;
    let sun_colour = max(p[1].xyz, vec3f(0.0));
    let mie_strength = max(p[1].w, 0.0);
    let sunward_haze = max(p[2].xyz, vec3f(0.0));
    let anti_sun_haze = max(p[3].xyz, vec3f(0.0));
    let height_falloff = max(p[3].w, 0.0);
    let base_height = p[4].x;
    let start_distance = max(p[4].y, 0.0);
    let max_opacity = clamp(p[4].z, 0.0, 1.0);
    let horizon_blend = clamp(p[4].w, 0.0, 1.0);

    var rgb = colour.rgb;
    let cos_theta = dot(rd, sun_dir);

    // Distance height fog applies strictly to finite geometry (sky stays at depth <= 1e-5).
    if (density > 0.0 && depth.x > 1e-5) {
        let hit = aerial_point(m, ndc, depth.x);
        let world_pos = hit.xyz / max(abs(hit.w), 1e-6) * select(1.0, -1.0, hit.w < 0.0);
        let dist = length(world_pos - cam_pos);
        let eff_dist = max(dist - start_distance, 0.0);
        if (eff_dist > 0.0) {
            let h0 = cam_pos.y + rd.y * min(start_distance, dist) - base_height;
            var factor = 1.0;
            if (height_falloff > 1e-4) {
                let a = height_falloff * rd.y * eff_dist;
                if (abs(a) < 1e-3) {
                    factor = 1.0 - 0.5 * a + (a * a) * 0.16666667;
                } else {
                    factor = (1.0 - exp(-clamp(a, -20.0, 20.0))) / a;
                }
            }
            let h_scale = exp(-clamp(height_falloff * h0, -12.0, 20.0));
            let optical = density * h_scale * eff_dist * max(factor, 0.0);
            let fog_amt = clamp(1.0 - exp(-max(optical, 0.0)), 0.0, max_opacity);

            let horiz_sun = normalize(vec2f(sun_dir.x, sun_dir.z) + vec2f(1e-5, 0.0));
            let horiz_rd = normalize(vec2f(rd.x, rd.z) + vec2f(1e-5, 0.0));
            let azim = clamp(0.5 + 0.5 * dot(horiz_rd, horiz_sun), 0.0, 1.0);
            let azim_t = smoothstep(0.0, 1.0, mix(0.5, azim, horizon_blend));
            let ambient_haze = mix(anti_sun_haze, sunward_haze, azim_t);
            let mie = sun_colour * (aerial_hg(cos_theta, mie_g) * mie_strength);
            rgb = mix(rgb, ambient_haze + mie, fog_amt);
        }
    }

    // Guarded depth-gated crepuscular sun shafts.
    if (shaft_strength > 1e-4 && shaft_samples > 0) {
        let sun_world = cam_pos + sun_dir * 1000.0;
        let sun_clip = exact_globals.view_proj * vec4f(sun_world, 1.0);
        if (sun_clip.w > 0.001) {
            let sun_ndc = sun_clip.xy / sun_clip.w;
            let sun_uv = vec2f(sun_ndc.x * 0.5 + 0.5, 0.5 - sun_ndc.y * 0.5);
            let off = max(max(-sun_uv.x, sun_uv.x - 1.0), max(-sun_uv.y, sun_uv.y - 1.0));
            let screen_fade = 1.0 - smoothstep(0.0, 0.45, off);
            let dir_fade = smoothstep(-0.15, 0.35, cos_theta);
            if (screen_fade > 1e-4 && dir_fade > 1e-4) {
                let shaft_density = clamp(p[5].y, 0.05, 1.5);
                let shaft_decay = clamp(p[5].z, 0.5, 0.995);
                let max_radius = clamp(p[5].w, 0.05, 1.5);
                var delta = sun_uv - point;
                let dist_uv = length(delta);
                if (dist_uv > max_radius) {
                    delta = delta * (max_radius / dist_uv);
                }
                let step_uv = (delta * shaft_density) / f32(shaft_samples);
                let limit = vec2i(size) - vec2i(1);
                let px_f = floor(point * size);
                let jitter = fract(52.9829189 * fract(dot(px_f, vec2f(0.06711056, 0.00583715))));
                var cur = point + step_uv * jitter;
                var decay = 1.0;
                var acc = 0.0;
                for (var i = 0; i < shaft_samples; i++) {
                    if (cur.x >= 0.0 && cur.x <= 1.0 && cur.y >= 0.0 && cur.y <= 1.0) {
                        let spx = clamp(vec2i(cur * size), vec2i(0), limit);
                        let sd = textureLoad(post_depth, spx, 0);
                        acc += select(0.0, decay, sd <= 1e-5);
                    }
                    cur += step_uv;
                    decay *= shaft_decay;
                }
                let hg_soft = aerial_hg(cos_theta, min(mie_g, 0.65));
                rgb += sun_colour
                    * ((acc / f32(shaft_samples)) * shaft_strength * screen_fade * dir_fade * (0.35 + 0.65 * hg_soft));
            }
        }
    }

    return vec4f(rgb, colour.a);
}
